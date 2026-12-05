//! Uma sessão de compartilhamento: captura + som + servidor + túnel.
//! `Session::start` liga tudo; soltar (`drop`) a sessão desliga tudo e derruba o link.
//!
//! O link (servidor + túnel) e a mídia (captura + som) são independentes: dá para
//! trocar a tela, o som ou a qualidade com [`MediaStarter`] + [`Session::swap_media`]
//! sem derrubar o link nem desconectar quem está assistindo.
use crate::audio::{self, AudioControl, AudioHandle, AudioInfo, AudioSource};
use crate::capture::{self, CaptureHandle, FrameCache, SourceSpec};
use crate::server::{self, AppState, Hello};
use crate::tunnel::{self, Tunnel};
use crate::logln;
use anyhow::{Context, Result};
use bytes::Bytes;
use rand::{distributions::Alphanumeric, Rng};
use crate::roster::Roster;
use std::sync::Arc;
use tokio::sync::{broadcast, watch};

#[derive(Clone, Debug)]
pub struct SessionConfig {
    pub source: SourceSpec,
    /// `None` = sem som.
    pub audio: Option<AudioSource>,
    /// Volume/mudo/medidor, ajustáveis ao vivo.
    pub audio_control: Arc<AudioControl>,
    pub fps: u32,
    pub quality: u8,
    pub max_width: u32,
    pub port: u16,
    pub tunnel: bool,
    pub cloudflared: String,
}

/// O que pode ser trocado com o link no ar.
#[derive(Clone, Debug)]
pub struct MediaConfig {
    pub source: SourceSpec,
    pub audio: Option<AudioSource>,
    pub fps: u32,
    pub quality: u8,
    pub max_width: u32,
}

impl SessionConfig {
    fn media(&self) -> MediaConfig {
        MediaConfig {
            source: self.source.clone(),
            audio: self.audio.clone(),
            fps: self.fps,
            quality: self.quality,
            max_width: self.max_width,
        }
    }
}

/// Captura + som rodando. Soltar para parar.
pub struct Media {
    source_name: String,
    audio_info: Option<AudioInfo>,
    capture: Option<CaptureHandle>,
    audio: Option<AudioHandle>,
}

impl Drop for Media {
    fn drop(&mut self) {
        if let Some(c) = self.capture.take() {
            c.stop();
        }
        self.audio.take();
    }
}

/// Liga captura + som ligados às filas de uma sessão. Pode ser levado para outra
/// thread (ligar o som pode demorar um pouco).
#[derive(Clone)]
pub struct MediaStarter {
    video_tx: broadcast::Sender<Bytes>,
    audio_tx: broadcast::Sender<Bytes>,
    last_frame: FrameCache,
    audio_control: Arc<AudioControl>,
}

impl MediaStarter {
    pub fn start(&self, cfg: MediaConfig) -> Result<Media> {
        let capture = capture::spawn(
            cfg.source.clone(),
            capture::Config {
                fps: cfg.fps.clamp(1, 60),
                quality: cfg.quality.clamp(1, 100),
                max_width: cfg.max_width.max(160),
            },
            self.video_tx.clone(),
            self.last_frame.clone(),
        )?;
        logln!("Compartilhando: {}", cfg.source.name);

        let mut media =
            Media { source_name: cfg.source.name.clone(), audio_info: None, capture: Some(capture), audio: None };

        if let Some(source) = cfg.audio {
            let what = describe_audio(&source);
            match audio::start(source, self.audio_tx.clone(), self.audio_control.clone()) {
                Ok((info, handle)) => {
                    logln!("Som ({what}): {} Hz, {} canal(is)", info.sample_rate, info.channels);
                    media.audio_info = Some(info);
                    media.audio = Some(handle);
                }
                Err(e) => logln!("Não consegui capturar o som ({e:#}). Seguindo sem áudio."),
            }
        }
        Ok(media)
    }
}

fn describe_audio(source: &AudioSource) -> String {
    match source {
        AudioSource::System => "todo o som do PC".to_string(),
        AudioSource::Processes { pids } => {
            let mut names: Vec<String> = pids.iter().filter_map(|p| audio::process_name(*p)).collect();
            names.sort();
            names.dedup();
            names.join(", ")
        }
        AudioSource::ExcludeApps { names } => {
            if names.is_empty() {
                "todo o som do PC".to_string()
            } else {
                format!("todo o PC, mutando {}", names.join(", "))
            }
        }
    }
}

fn hello_for(media: &Media) -> Arc<Hello> {
    let json = serde_json::json!({
        "name": media.source_name,
        "audio": media.audio_info.as_ref().map(|i| serde_json::json!({
            "sampleRate": i.sample_rate,
            "channels": i.channels,
        })),
    })
    .to_string();
    Arc::new(Hello { json, audio_info: media.audio_info.clone() })
}

pub struct Session {
    pub source_name: String,
    pub local_url: String,
    pub public_url: Option<String>,
    pub audio_info: Option<AudioInfo>,
    pub audio_control: Arc<AudioControl>,
    /// Quem está assistindo (com o nome, se a pessoa se identificou).
    pub roster: Roster,
    pub last_frame: FrameCache,
    starter: MediaStarter,
    media: Option<Media>,
    hello: watch::Sender<Arc<Hello>>,
    server: Option<tokio::task::JoinHandle<()>>,
    shutdown: watch::Sender<bool>,
    tunnel: Option<Tunnel>,
}

impl Session {
    /// Liga tudo. Bloqueia até o túnel devolver o link (pode levar alguns segundos),
    /// então chame fora da thread da interface.
    pub fn start(cfg: SessionConfig, rt: &tokio::runtime::Handle) -> Result<Session> {
        // Porta primeiro: se estiver ocupada, falha antes de ligar o resto.
        let listener = rt
            .block_on(tokio::net::TcpListener::bind(("127.0.0.1", cfg.port)))
            .with_context(|| format!("a porta {} está ocupada; escolha outra", cfg.port))?;

        let (video_tx, _) = broadcast::channel::<Bytes>(8);
        let (audio_tx, _) = broadcast::channel::<Bytes>(64);
        let (shutdown, shutdown_rx) = watch::channel(false);
        let last_frame: FrameCache = Default::default();
        let starter = MediaStarter {
            video_tx: video_tx.clone(),
            audio_tx: audio_tx.clone(),
            last_frame: last_frame.clone(),
            audio_control: cfg.audio_control.clone(),
        };

        let media = starter.start(cfg.media())?;
        let (hello, hello_rx) = watch::channel(hello_for(&media));

        let mut session = Session {
            source_name: media.source_name.clone(),
            local_url: String::new(),
            public_url: None,
            audio_info: media.audio_info.clone(),
            audio_control: cfg.audio_control.clone(),
            roster: Roster::default(),
            last_frame: last_frame.clone(),
            starter,
            media: Some(media),
            hello,
            server: None,
            shutdown,
            tunnel: None,
        };

        let token: String = rand::thread_rng().sample_iter(&Alphanumeric).take(20).map(char::from).collect();
        let state = AppState {
            video: video_tx,
            audio: audio_tx,
            last_frame,
            token: Arc::new(token.clone()),
            hello: hello_rx,
            roster: session.roster.clone(),
            shutdown: shutdown_rx,
        };
        let app = server::router(state);
        session.server = Some(rt.spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                logln!("Servidor caiu: {e}");
            }
        }));
        session.local_url = format!("http://127.0.0.1:{}/?t={}", cfg.port, token);

        if cfg.tunnel {
            logln!("Abrindo túnel no Cloudflare...");
            let (t, url) = tunnel::start(&cfg.cloudflared, cfg.port)?; // em erro, o drop limpa o resto
            session.tunnel = Some(t);
            session.public_url = Some(format!("{url}/?t={token}"));
            logln!("Link pronto.");
        }
        Ok(session)
    }

    /// Para ligar uma mídia nova (em outra thread) e depois trocar com [`swap_media`](Self::swap_media).
    pub fn media_starter(&self) -> MediaStarter {
        self.starter.clone()
    }

    /// Troca captura/som pelos novos, mantendo o link e quem está assistindo.
    pub fn swap_media(&mut self, media: Media) {
        self.source_name = media.source_name.clone();
        self.audio_info = media.audio_info.clone();
        self.hello.send_replace(hello_for(&media)); // avisa os espectadores (formato do som etc.)
        let old = self.media.replace(media);
        drop(old); // só para a antiga depois que a nova já está rodando
        logln!("Configurações aplicadas; o link continua o mesmo.");
    }

    /// O link para mandar às pessoas (o público, se houver túnel).
    pub fn share_url(&self) -> &str {
        self.public_url.as_deref().unwrap_or(&self.local_url)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(t) = self.tunnel.take() {
            drop(t);
            logln!("Link derrubado.");
        }
        let _ = self.shutdown.send(true); // fecha os WebSockets abertos
        if let Some(s) = self.server.take() {
            s.abort(); // libera a porta
        }
        self.media.take();
        logln!("Compartilhamento encerrado.");
    }
}
