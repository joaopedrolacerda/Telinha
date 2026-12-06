use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use bytes::Bytes;
use std::collections::HashMap;

use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::watch;

use crate::adapt::{AudioEncoder, Controller, SLOW_SEND};
use crate::audio::{AudioInfo, TAG_AUDIO};
use crate::capture::TAG_VIDEO;
use crate::roster::{clean_name, Roster, RosterEntry};

const VIEWER_HTML: &str = include_str!("viewer.html");

/// O navegador manda isto a cada quadro de vídeo que recebe.
const ACK_MSG: &str = r#"{"t":"a"}"#;
/// Quadros de vídeo enviados e ainda não confirmados. Sem esse limite o servidor
/// mandava mais rápido do que a internet de quem assiste aguentava: os quadros se
/// acumulavam no túnel, o atraso crescia sem parar e o vídeo "travava" depois de um
/// tempo assistindo. Com o limite, quem tem conexão lenta recebe menos quadros por
/// segundo, mas sempre os mais recentes.
const MAX_IN_FLIGHT: u32 = 4;
/// Sem confirmação nenhuma por esse tempo: considera os quadros perdidos e segue.
const ACK_TIMEOUT: Duration = Duration::from_secs(3);

/// O que o navegador precisa saber da transmissão. Muda quando o host troca a
/// tela/som sem derrubar o link; os espectadores conectados recebem a versão nova.
pub struct Hello {
    /// JSON enviado ao navegador (`name`, `audio`).
    pub json: String,
    /// Formato original do som (para converter por espectador).
    pub audio_info: Option<AudioInfo>,
}

#[derive(Clone)]
pub struct AppState {
    pub video: broadcast::Sender<Bytes>,
    pub audio: broadcast::Sender<Bytes>,
    pub last_frame: crate::capture::FrameCache,
    pub token: Arc<String>,
    pub hello: watch::Receiver<Arc<Hello>>,
    pub roster: Roster,
    /// Vira `true` quando a sessão acaba: fecha os WebSockets abertos.
    pub shutdown: watch::Receiver<bool>,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/ws", get(ws_upgrade))
        .with_state(state)
}

fn authorized(state: &AppState, q: &HashMap<String, String>) -> bool {
    q.get("t").map(|t| t == state.token.as_str()).unwrap_or(false)
}

async fn index(State(state): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Response {
    if !authorized(&state, &q) {
        return (StatusCode::FORBIDDEN, "Link inválido ou expirado.").into_response();
    }
    Html(VIEWER_HTML).into_response()
}

async fn ws_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if !authorized(&state, &q) {
        return StatusCode::FORBIDDEN.into_response();
    }
    ws.on_upgrade(move |socket| handle(socket, state))
}

async fn handle(mut socket: WebSocket, state: AppState) {
    let mut video = state.video.subscribe();
    let mut audio = state.audio.subscribe();
    let mut shutdown = state.shutdown.clone();
    let me = state.roster.join(crate::adapt::LADDER[0].label);
    crate::logln!("Espectador entrou ({} assistindo)", state.roster.count());

    let mut hello = state.hello.clone();
    let mut current = hello.borrow_and_update().clone();
    let mut channels = current.audio_info.as_ref().map(|i| i.channels as usize).unwrap_or(2);
    let mut quality = Controller::default();
    me.set_quality(quality.level().label);
    let mut encoder = AudioEncoder::default();
    // O navegador começa mudo (exige um clique para tocar): só manda som quando ele pedir.
    let mut audio_on = false;
    let mut last_video = Instant::now();
    let mut held_video: Option<Bytes> = None;
    // Com o som desligado o navegador não manda relatório ("stats"), então nada fazia a
    // qualidade voltar a subir: cada engasgo descia um nível para sempre e, depois de um
    // tempo assistindo, o vídeo ficava preso em 5 quadros/s até recarregar a página.
    let mut recover = tokio::time::interval(Duration::from_secs(2));
    recover.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut in_flight: u32 = 0;
    // Última confirmação (ou quando o primeiro quadro pendente saiu).
    let mut last_ack = Instant::now();

    let first = state.last_frame.lock().unwrap().clone();
    let mut ok = socket.send(Message::Text(current.json.clone())).await.is_ok()
        && socket.send(Message::Text(quality_msg(&quality))).await.is_ok();
    if let (true, Some(f)) = (ok, first) {
        ok = socket.send(Message::Binary(f.to_vec())).await.is_ok();
        in_flight = 1;
        last_ack = Instant::now();
    }
    while ok {
        let gap = quality.level().video_gap;
        let full = in_flight >= MAX_IN_FLIGHT;
        let release_at =
            tokio::time::Instant::from_std(if full { last_ack + ACK_TIMEOUT } else { last_video + gap });
        let mut timed_out = false;
        let mut lagged = false;
        // `biased`: som antes de vídeo, para o quadro pesado não atrasar o som.
        let packet: Option<Bytes> = tokio::select! {
            biased;
            _ = shutdown.changed() => {
                let _ = socket.send(Message::Close(None)).await;
                break;
            }
            msg = socket.recv() => match msg {
                Some(Ok(Message::Text(t))) if t == ACK_MSG => {
                    in_flight = in_flight.saturating_sub(1);
                    last_ack = Instant::now();
                    None
                }
                Some(Ok(Message::Text(t))) => {
                    if handle_client_msg(&t, &me, &mut quality, &mut audio_on) {
                        ok = socket.send(Message::Text(quality_msg(&quality))).await.is_ok();
                    }
                    None
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                _ => None,
            },
            r = hello.changed() => {
                if r.is_err() {
                    break;
                }
                // O host trocou a tela/som: manda o formato novo e recomeça a conversão.
                current = hello.borrow_and_update().clone();
                channels = current.audio_info.as_ref().map(|i| i.channels as usize).unwrap_or(2);
                encoder = AudioEncoder::default();
                ok = socket.send(Message::Text(current.json.clone())).await.is_ok();
                None
            },
            _ = recover.tick() => {
                // Com som ligado quem decide é o relatório do navegador (sabe dos engasgos).
                if !audio_on && quality.report(0) {
                    log_change(&me, &quality, "subiu");
                    ok = socket.send(Message::Text(quality_msg(&quality))).await.is_ok();
                }
                None
            },
            r = audio.recv() => match r {
                Ok(p) if audio_on && p.len() > 1 => {
                    Some(Bytes::from(encoder.encode(TAG_AUDIO, &p[1..], channels, quality.level())))
                }
                Ok(_) => None,
                Err(RecvError::Lagged(_)) => { lagged = true; None }
                Err(RecvError::Closed) => break,
            },
            r = video.recv() => match r {
                Ok(frame) => {
                    if !video.is_empty() {
                        None // já chegou um quadro mais novo: pula este
                    } else if last_video.elapsed() < gap || in_flight >= MAX_IN_FLIGHT {
                        // Conexão fraca ou quadros anteriores ainda a caminho: segura o mais
                        // novo e manda assim que puder.
                        held_video = Some(frame);
                        None
                    } else {
                        held_video = None;
                        Some(frame)
                    }
                }
                Err(RecvError::Lagged(_)) => { lagged = true; None }
                Err(RecvError::Closed) => break,
            },
            _ = tokio::time::sleep_until(release_at), if held_video.is_some() => {
                if full {
                    in_flight = 0; // confirmações sumiram: não deixa o vídeo parado para sempre
                    timed_out = true;
                }
                held_video.take()
            },
        };

        if ok && (lagged || timed_out) && quality.trouble() {
            log_change(&me, &quality, "caiu");
            ok = socket.send(Message::Text(quality_msg(&quality))).await.is_ok();
        }
        if let (true, Some(p)) = (ok, packet) {
            let is_video = p.first() == Some(&TAG_VIDEO);
            let t0 = Instant::now();
            ok = socket.send(Message::Binary(p.to_vec())).await.is_ok();
            if is_video {
                last_video = Instant::now();
                if in_flight == 0 {
                    last_ack = last_video;
                }
                in_flight += 1;
            }
            if ok && t0.elapsed() > SLOW_SEND && quality.trouble() {
                log_change(&me, &quality, "caiu");
                ok = socket.send(Message::Text(quality_msg(&quality))).await.is_ok();
            }
        }
    }

    let who = me.name().unwrap_or_else(|| "Espectador".into());
    drop(me);
    crate::logln!("{who} saiu ({} assistindo)", state.roster.count());
}

/// Mensagens do navegador. Devolve `true` se o nível de qualidade mudou.
fn handle_client_msg(text: &str, me: &RosterEntry, quality: &mut Controller, audio_on: &mut bool) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return false };
    match v.get("t").and_then(|t| t.as_str()) {
        Some("audio") => {
            *audio_on = v.get("on").and_then(|b| b.as_bool()).unwrap_or(false);
            false
        }
        Some("stats") => {
            let underruns = v.get("underruns").and_then(|n| n.as_u64()).unwrap_or(0) as u32;
            let before = quality.index();
            let changed = quality.report(underruns);
            if changed {
                log_change(me, quality, if quality.index() > before { "caiu" } else { "subiu" });
            }
            changed
        }
        Some("name") => {
            // Identificação opcional: aparece só para quem transmite.
            let name = v.get("name").and_then(|n| n.as_str()).and_then(clean_name);
            let old = me.set_name(name.clone());
            if name != old {
                match (old, name) {
                    (None, Some(n)) => crate::logln!("Espectador se identificou: {n}"),
                    (Some(o), Some(n)) => crate::logln!("{o} agora é {n}"),
                    (Some(o), None) => crate::logln!("{o} ficou anônimo"),
                    (None, None) => {}
                }
            }
            false
        }
        _ => false,
    }
}

fn log_change(me: &RosterEntry, q: &Controller, dir: &str) {
    me.set_quality(q.level().label);
    let who = me.name().unwrap_or_else(|| "um espectador".into());
    crate::logln!("Qualidade de {who} {dir} para: {}", q.level().label);
}

fn quality_msg(q: &Controller) -> String {
    serde_json::json!({ "t": "quality", "level": q.index(), "label": q.level().label }).to_string()
}
