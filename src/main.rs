//! telinha — interface gráfica (modo escuro).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, RichText, Stroke, TextStyle, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use telinha::audio::{self, AudioApp, AudioControl, AudioSource};
use telinha::capture::{self, SourceSpec};
use telinha::roster::Viewer;
use telinha::update::{self, NoteLine, Release};
use telinha::session::{Media, MediaConfig, Session, SessionConfig};

// ---------------------------------------------------------------- tema

const BG: Color32 = Color32::from_rgb(0x0f, 0x11, 0x15);
const CARD: Color32 = Color32::from_rgb(0x17, 0x1a, 0x20);
const BORDER: Color32 = Color32::from_rgb(0x26, 0x2a, 0x33);
const FIELD: Color32 = Color32::from_rgb(0x0b, 0x0d, 0x10);
const TEXT: Color32 = Color32::from_rgb(0xe6, 0xe8, 0xeb);
const MUTED: Color32 = Color32::from_rgb(0x8b, 0x93, 0xa1);
const ACCENT: Color32 = Color32::from_rgb(0x63, 0x66, 0xf1);
const DANGER: Color32 = Color32::from_rgb(0xdc, 0x3a, 0x3a);
const LIVE: Color32 = Color32::from_rgb(0x22, 0xc5, 0x5e);
const WARN: Color32 = Color32::from_rgb(0xf5, 0x9e, 0x0b);

fn setup_style(ctx: &egui::Context) {
    // Fonte do Windows (Segoe UI), se existir; senão fica a padrão do egui.
    let mut fonts = egui::FontDefinitions::default();
    for (name, file) in [("segoe", "segoeui.ttf"), ("segoe-bold", "seguisb.ttf")] {
        if let Ok(bytes) = std::fs::read(format!("C:\\Windows\\Fonts\\{file}")) {
            fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
        }
    }
    if fonts.font_data.contains_key("segoe") {
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "segoe".into());
    }
    if fonts.font_data.contains_key("segoe-bold") {
        fonts.families.insert(FontFamily::Name("bold".into()), vec!["segoe-bold".into(), "segoe".into()]);
    } else {
        fonts.families.insert(FontFamily::Name("bold".into()), fonts.families[&FontFamily::Proportional].clone());
    }
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = FIELD;
    v.faint_bg_color = CARD;
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = ACCENT;
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    let radius = CornerRadius::same(8);
    for (w, fill) in [
        (&mut v.widgets.noninteractive, CARD),
        (&mut v.widgets.inactive, Color32::from_rgb(0x22, 0x26, 0x2e)),
        (&mut v.widgets.hovered, Color32::from_rgb(0x2b, 0x30, 0x3a)),
        (&mut v.widgets.active, Color32::from_rgb(0x34, 0x3a, 0x46)),
        (&mut v.widgets.open, Color32::from_rgb(0x22, 0x26, 0x2e)),
    ] {
        w.corner_radius = radius;
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x3a, 0x40, 0x4c));
    ctx.set_visuals_of(egui::Theme::Dark, v);

    ctx.style_mut_of(egui::Theme::Dark, |s| {
        s.spacing.item_spacing = Vec2::new(8.0, 8.0);
        s.spacing.button_padding = Vec2::new(12.0, 6.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.slider_width = 200.0;
        s.text_styles.insert(TextStyle::Body, FontId::proportional(15.0));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(15.0));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(12.5));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(13.5));
        s.text_styles.insert(TextStyle::Heading, FontId::new(26.0, FontFamily::Name("bold".into())));
    });
}

fn bold(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).family(FontFamily::Name("bold".into())).size(size)
}

fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).color(MUTED).size(13.0)
}

fn card<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(12)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(bold(title.to_uppercase(), 12.0).color(MUTED));
            ui.add_space(4.0);
            add(ui)
        })
        .inner
}

// ---------------------------------------------------------------- opções salvas

const RESOLUTIONS: &[(u32, &str)] = &[
    (854, "480p  (854 px)"),
    (1280, "720p  (1280 px)"),
    (1600, "900p  (1600 px)"),
    (1920, "1080p (1920 px)"),
    (2560, "1440p (2560 px)"),
    (7680, "Original"),
];

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
struct Settings {
    share_window: bool,
    monitor_name: String,
    window_name: String,
    audio: bool,
    audio_mode: AudioMode,
    /// Aplicativos marcados no modo "Escolher aplicativos" (nome do .exe).
    audio_apps: Vec<String>,
    /// Aplicativos mutados no modo "Mutar aplicativos (resto do PC)" (nome do .exe).
    muted_apps: Vec<String>,
    /// Volume da transmissão em % (0-200).
    volume: u16,
    fps: u32,
    quality: u8,
    max_width: u32,
    tunnel: bool,
    auto_stop: bool,
    minutes: u32,
    /// Versão nova cujo aviso foi dispensado (volta a avisar quando sair outra).
    dismissed_update: String,
    port: u16,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
enum AudioMode {
    /// Tudo que toca no PC.
    System,
    /// Só o aplicativo compartilhado (na tela inteira, vira System).
    SharedApp,
    /// Só os aplicativos marcados na lista.
    Apps,
    /// Todo o som do PC, exceto os aplicativos marcados para mutar.
    MuteApps,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            share_window: false,
            monitor_name: String::new(),
            window_name: String::new(),
            audio: true,
            audio_mode: AudioMode::SharedApp,
            audio_apps: vec![],
            muted_apps: vec![],
            volume: 100,
            fps: 60,
            quality: 60,
            max_width: 1280,
            tunnel: true,
            auto_stop: false,
            minutes: 60,
            port: 8080,
            dismissed_update: String::new(),
        }
    }
}

/// Estimativa grosseira de banda por espectador (JPEG de conteúdo de tela).
fn estimate_mbps(s: &Settings, source_w: u32) -> f32 {
    let w = s.max_width.min(source_w.max(640)) as f32;
    let pixels = w * w * 9.0 / 16.0;
    let bits_per_pixel = 0.7 * 2f32.powf((s.quality as f32 - 60.0) / 15.0);
    pixels * bits_per_pixel * s.fps as f32 / 1_000_000.0
}

// ---------------------------------------------------------------- app

enum State {
    Idle,
    Starting(mpsc::Receiver<anyhow::Result<Session>>),
    Running {
        session: Session,
        since: Instant,
        /// Mexendo nas configurações com o link no ar.
        editing: bool,
        /// Ligando a captura/som novos (em outra thread) para trocar sem derrubar o link.
        applying: Option<mpsc::Receiver<anyhow::Result<Media>>>,
    },
}

struct App {
    rt: tokio::runtime::Runtime,
    s: Settings,
    monitors: Vec<SourceSpec>,
    windows: Vec<SourceSpec>,
    sel_monitor: usize,
    sel_window: usize,
    state: State,
    log: Arc<Mutex<VecDeque<String>>>,
    error: Option<String>,
    preview: Option<egui::TextureHandle>,
    preview_key: usize,
    preview_at: Instant,
    copied_at: Option<Instant>,
    title_bar_done: bool,
    audio_apps: Vec<AudioApp>,
    audio_control: Arc<AudioControl>,
    /// Configurações em uso na transmissão (para desfazer ao cancelar uma edição ao vivo).
    live_settings: Option<Settings>,
    /// Versão nova encontrada no GitHub (se houver).
    update: Option<Release>,
    update_rx: Option<mpsc::Receiver<anyhow::Result<Option<Release>>>>,
    update_checked_at: Instant,
    /// Para redesenhar quando a resposta do GitHub chegar.
    ctx: egui::Context,
}

/// De quanto em quanto tempo procurar versão nova enquanto o app está aberto.
const UPDATE_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_style(&cc.egui_ctx);

        let s: Settings = cc.storage.and_then(|st| eframe::get_value(st, eframe::APP_KEY)).unwrap_or_default();

        let log: Arc<Mutex<VecDeque<String>>> = Default::default();
        let (sink, ctx, t0) = (log.clone(), cc.egui_ctx.clone(), Instant::now());
        telinha::log::set_sink(move |msg| {
            let t = t0.elapsed().as_secs();
            let mut l = sink.lock().unwrap();
            l.push_back(format!("{:02}:{:02}  {msg}", t / 60, t % 60));
            while l.len() > 200 {
                l.pop_front();
            }
            ctx.request_repaint();
        });

        let audio_control = AudioControl::new(s.volume as f32 / 100.0);
        let mut app = Self {
            rt: tokio::runtime::Runtime::new().expect("runtime tokio"),
            s,
            audio_apps: vec![],
            audio_control,
            monitors: vec![],
            windows: vec![],
            sel_monitor: 0,
            sel_window: 0,
            state: State::Idle,
            log,
            error: None,
            preview: None,
            preview_key: 0,
            preview_at: Instant::now(),
            copied_at: None,
            title_bar_done: false,
            live_settings: None,
            update: None,
            update_rx: None,
            update_checked_at: Instant::now(),
            ctx: cc.egui_ctx.clone(),
        };
        app.refresh_sources();
        app.check_update();
        app
    }

    /// Procura versão nova em segundo plano (o resultado chega em `poll`).
    fn check_update(&mut self) {
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(update::check());
            ctx.request_repaint();
        });
        self.update_rx = Some(rx);
        self.update_checked_at = Instant::now();
    }

    fn refresh_sources(&mut self) {
        self.monitors = capture::list_monitors();
        self.windows = capture::list_windows();
        self.audio_apps = audio::list_audio_apps();
        let find = |list: &[SourceSpec], name: &str| list.iter().position(|x| x.name == name).unwrap_or(0);
        self.sel_monitor = find(&self.monitors, &self.s.monitor_name);
        self.sel_window = find(&self.windows, &self.s.window_name);
    }

    fn selected(&self) -> Option<&SourceSpec> {
        if self.s.share_window {
            self.windows.get(self.sel_window)
        } else {
            self.monitors.get(self.sel_monitor)
        }
    }

    /// Tela/janela + som escolhidos na interface. `None` (com `self.error`) se faltar algo.
    fn media_config(&mut self) -> Option<MediaConfig> {
        let Some(mut source) = self.selected().cloned() else {
            self.error = Some("Escolha uma tela ou um aplicativo.".into());
            return None;
        };
        self.error = None;

        // A lista de janelas pode estar velha (ex.: o jogo foi fechado e reaberto):
        // procura de novo a janela com o mesmo nome antes de desistir.
        if self.s.share_window && !capture::window_alive(source.handle) {
            self.refresh_sources();
            match self.windows.iter().find(|w| w.name == source.name) {
                Some(w) => source = w.clone(),
                None => {
                    self.error = Some(format!(
                        "A janela \"{}\" foi fechada. Escolha outra na lista (ela já foi atualizada).",
                        source.name
                    ));
                    return None;
                }
            }
        }

        let audio = if !self.s.audio {
            None
        } else {
            match self.s.audio_mode {
                AudioMode::System => Some(AudioSource::System),
                AudioMode::SharedApp => match (self.s.share_window, source.pid) {
                    (true, Some(pid)) => Some(AudioSource::Processes { pids: vec![pid] }),
                    _ => Some(AudioSource::System),
                },
                AudioMode::Apps => {
                    self.audio_apps = audio::list_audio_apps(); // processos atuais
                    let pids: Vec<u32> = self
                        .audio_apps
                        .iter()
                        .filter(|a| self.s.audio_apps.iter().any(|n| n.eq_ignore_ascii_case(&a.name)))
                        .flat_map(|a| a.pids.iter().copied())
                        .collect();
                    if pids.is_empty() {
                        self.error = Some(
                            "Marque pelo menos um aplicativo com som aberto (ou escolha outro modo de som).".into(),
                        );
                        return None;
                    }
                    Some(AudioSource::Processes { pids })
                }
                AudioMode::MuteApps => {
                    self.audio_apps = audio::list_audio_apps();
                    Some(AudioSource::ExcludeApps { names: self.s.muted_apps.clone() })
                }
            }
        };

        Some(MediaConfig { source, audio, fps: self.s.fps, quality: self.s.quality, max_width: self.s.max_width })
    }

    fn start(&mut self) {
        let Some(m) = self.media_config() else { return };
        self.live_settings = Some(self.s.clone());
        let cfg = SessionConfig {
            source: m.source,
            audio: m.audio,
            audio_control: self.audio_control.clone(),
            fps: m.fps,
            quality: m.quality,
            max_width: m.max_width,
            port: self.s.port,
            tunnel: self.s.tunnel,
            cloudflared: "cloudflared".into(),
        };
        let (tx, rx) = mpsc::channel();
        let handle = self.rt.handle().clone();
        std::thread::spawn(move || {
            // Se a janela fechou no meio do caminho, o envio falha e a sessão é solta (desligada).
            let _ = tx.send(Session::start(cfg, &handle));
        });
        self.state = State::Starting(rx);
    }

    fn stop(&mut self) {
        self.cancel_edit(); // parar no meio de uma edição: volta às opções em uso
        self.state = State::Idle; // soltar a sessão desliga tudo e derruba o link
        self.preview = None;
        self.live_settings = None;
    }

    /// Libera as opções para edição, sem derrubar o link.
    fn begin_edit(&mut self) {
        if let State::Running { editing, .. } = &mut self.state {
            *editing = true;
            self.refresh_sources();
        }
    }

    /// Desfaz o que foi mexido e volta a mostrar a transmissão como está.
    fn cancel_edit(&mut self) {
        if let State::Running { editing, applying, .. } = &mut self.state {
            if *editing {
                *editing = false;
                *applying = None; // se estava ligando a mídia nova, ela é solta (parada)
                if let Some(s) = &self.live_settings {
                    let volume = self.s.volume; // o volume já vale ao vivo: não desfaz
                    self.s = s.clone();
                    self.s.volume = volume;
                    self.refresh_sources();
                }
                self.error = None;
            }
        }
    }

    /// Liga a captura/som com as opções novas e troca quando estiver pronto.
    fn apply_edit(&mut self) {
        let Some(cfg) = self.media_config() else { return };
        let State::Running { session, applying, .. } = &mut self.state else { return };
        let starter = session.media_starter();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(starter.start(cfg));
        });
        *applying = Some(rx);
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.update_rx {
            match rx.try_recv() {
                Ok(Ok(found)) => {
                    if let Some(r) = &found {
                        telinha::logln!("Versão nova disponível: {} (esta é a {})", r.version, update::CURRENT);
                    }
                    self.update = found;
                    self.update_rx = None;
                }
                Ok(Err(e)) => {
                    telinha::logln!("Não consegui procurar versão nova: {e:#}");
                    self.update_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.update_rx = None,
            }
        } else if self.update_checked_at.elapsed() >= UPDATE_EVERY {
            self.check_update();
        }
        if let State::Running { session, editing, applying: applying @ Some(_), .. } = &mut self.state {
            match applying.as_ref().unwrap().try_recv() {
                Ok(Ok(media)) => {
                    session.swap_media(media);
                    *applying = None;
                    *editing = false;
                    self.live_settings = Some(self.s.clone());
                    self.error = None;
                }
                Ok(Err(e)) => {
                    *applying = None;
                    self.error = Some(format!("Não deu para aplicar (a transmissão continua como estava): {e:#}"));
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => *applying = None,
            }
        }
        if let State::Starting(rx) = &self.state {
            match rx.try_recv() {
                Ok(Ok(session)) => {
                    self.state = State::Running { session, since: Instant::now(), editing: false, applying: None }
                }
                Ok(Err(e)) => {
                    self.error = Some(format!("{e:#}"));
                    self.state = State::Idle;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.state = State::Idle,
            }
        }
        if let State::Running { since, .. } = &self.state {
            if self.s.auto_stop && since.elapsed() >= Duration::from_secs(self.s.minutes as u64 * 60) {
                telinha::logln!("Tempo esgotado: derrubando o link.");
                self.stop();
            }
        }
    }

    fn update_preview(&mut self, ctx: &egui::Context) {
        let State::Running { session, .. } = &self.state else { return };
        if self.preview_at.elapsed() < Duration::from_millis(200) {
            return;
        }
        self.preview_at = Instant::now();
        let Some(frame) = session.last_frame.lock().unwrap().clone() else { return };
        let key = frame.as_ptr() as usize;
        if key == self.preview_key {
            return;
        }
        self.preview_key = key;
        let Ok(img) = image::load_from_memory_with_format(&frame[1..], image::ImageFormat::Jpeg) else { return };
        let rgba = img.to_rgba8();
        let ci = egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
        match &mut self.preview {
            Some(t) => t.set(ci, egui::TextureOptions::LINEAR),
            None => self.preview = Some(ctx.load_texture("preview", ci, egui::TextureOptions::LINEAR)),
        }
    }

    // ------------------------------------------------------------ desenho

    fn header(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(bold("telinha", 26.0));
            ui.label(muted(format!("v{}", update::CURRENT)).size(12.0))
                .on_hover_text("Versão instalada");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (text, color) = match &self.state {
                    State::Idle => ("PARADO", MUTED),
                    State::Starting(_) => ("INICIANDO", WARN),
                    State::Running { .. } => ("AO VIVO", LIVE),
                };
                egui::Frame::new()
                    .fill(color.gamma_multiply(0.15))
                    .stroke(Stroke::new(1.0, color.gamma_multiply(0.6)))
                    .corner_radius(20)
                    .inner_margin(egui::Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.label(bold(format!("●  {text}"), 12.0).color(color));
                    });
            });
        });
        ui.add(egui::Label::new(muted("Compartilhe sua tela por um link temporário")).wrap());
    }

    /// Aviso de versão nova, com botão para baixar o instalador.
    fn update_banner(&mut self, ui: &mut egui::Ui) {
        let Some(r) = self.update.clone() else { return };
        let version = r.version.to_string();
        if self.s.dismissed_update == version {
            return;
        }
        let (mut download, mut notes, mut dismiss) = (false, false, false);
        egui::Frame::new()
            .fill(ACCENT.gamma_multiply(0.14))
            .stroke(Stroke::new(1.0, ACCENT.gamma_multiply(0.6)))
            .corner_radius(10)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    dismiss = ui.small_button("✕").on_hover_text("Avisar só na próxima versão").clicked();
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.label(bold(format!("Versão nova disponível: {version}"), 15.0).color(TEXT));
                        ui.add(
                            egui::Label::new(muted(format!(
                                "Você está com a {}. Baixe o instalador e abra para atualizar \
                                 (feche o telinha antes, se estiver transmitindo).",
                                update::CURRENT
                            )))
                            .wrap(),
                        );
                        if !r.notes.is_empty() {
                            egui::CollapsingHeader::new(bold(format!("O que mudou na {version}"), 13.0).color(TEXT))
                                .id_salt("update_notes")
                                .default_open(true)
                                .show(ui, |ui| {
                                    egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                                        release_notes(ui, &r.notes);
                                    });
                                });
                        }
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            download = ui
                                .add(egui::Button::new(bold("Baixar instalador", 14.0).color(Color32::WHITE)).fill(ACCENT))
                                .clicked();
                            notes = ui.button("Abrir no GitHub").clicked();
                        });
                    });
                });
            });
        ui.add_space(4.0);
        if download {
            let url = r.msi_url.as_deref().unwrap_or(&r.page_url);
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
        if notes {
            ui.ctx().open_url(egui::OpenUrl::new_tab(&r.page_url));
        }
        if dismiss {
            self.s.dismissed_update = version;
        }
    }

    fn source_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "O que compartilhar", |ui| {
            row_right_to_left(ui, |ui| {
                if ui.button("⟳").on_hover_text("Atualizar lista").clicked() {
                    self.refresh_sources();
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true), |ui| {
                    ui.selectable_value(&mut self.s.share_window, false, "Tela inteira");
                    ui.selectable_value(&mut self.s.share_window, true, "Aplicativo");
                });
            });

            let (list, sel) = if self.s.share_window {
                (&self.windows, &mut self.sel_window)
            } else {
                (&self.monitors, &mut self.sel_monitor)
            };
            if list.is_empty() {
                ui.add(
                    egui::Label::new(muted(if self.s.share_window {
                        "Nenhuma janela visível. Abra o aplicativo (não minimizado) e clique em ⟳."
                    } else {
                        "Nenhuma tela encontrada."
                    }))
                    .wrap(),
                );
                return;
            }
            *sel = (*sel).min(list.len() - 1);
            egui::ComboBox::from_id_salt(("fonte", self.s.share_window))
                .width(ui.available_width().max(120.0))
                .truncate()
                .selected_text(&list[*sel].name)
                .show_ui(ui, |ui| {
                    for (i, item) in list.iter().enumerate() {
                        ui.selectable_value(sel, i, &item.name);
                    }
                });
            let name = list[*sel].name.clone();
            if self.s.share_window {
                self.s.window_name = name;
            } else {
                self.s.monitor_name = name;
            }
        });
    }

    /// `idle`: dá para mudar a origem do som. O volume e o mudo funcionam sempre, inclusive ao vivo.
    fn audio_card(&mut self, ui: &mut egui::Ui, idle: bool) {
        let live_audio = matches!(&self.state, State::Running { session, .. } if session.audio_info.is_some());
        card(ui, "Som", |ui| {
            ui.add_enabled_ui(idle, |ui| {
                ui.checkbox(&mut self.s.audio, "Transmitir som");
                if !self.s.audio {
                    return;
                }
                ui.radio_value(&mut self.s.audio_mode, AudioMode::System, "Todo o som do PC");
                ui.radio_value(&mut self.s.audio_mode, AudioMode::SharedApp, "Só o som do aplicativo compartilhado");
                if self.s.audio_mode == AudioMode::SharedApp && !self.s.share_window {
                    ui.indent("sharedapp", |ui| {
                        ui.add(egui::Label::new(muted("Compartilhando a tela inteira: vai todo o som do PC.")).wrap());
                    });
                }
                row_right_to_left(ui, |ui| {
                    if self.s.audio_mode == AudioMode::Apps
                        && ui.button("⟳").on_hover_text("Atualizar lista de aplicativos com som").clicked()
                    {
                        self.audio_apps = audio::list_audio_apps();
                    }
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        if ui.radio_value(&mut self.s.audio_mode, AudioMode::Apps, "Escolher aplicativos").changed() {
                            self.audio_apps = audio::list_audio_apps();
                        }
                    });
                });
                if self.s.audio_mode == AudioMode::Apps {
                    egui::Frame::new().fill(FIELD).corner_radius(8).inner_margin(10).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if self.audio_apps.is_empty() {
                            ui.add(
                                egui::Label::new(muted(
                                    "Nenhum aplicativo com som aberto. Toque algo e clique em ⟳.",
                                ))
                                .wrap(),
                            );
                        }
                        for app in &self.audio_apps {
                            let mut on = self.s.audio_apps.iter().any(|n| n.eq_ignore_ascii_case(&app.name));
                            ui.horizontal_wrapped(|ui| {
                                if ui.checkbox(&mut on, &app.name).changed() {
                                    self.s.audio_apps.retain(|n| !n.eq_ignore_ascii_case(&app.name));
                                    if on {
                                        self.s.audio_apps.push(app.name.clone());
                                    }
                                }
                                if app.playing {
                                    ui.label(RichText::new("● tocando").color(LIVE).size(12.0));
                                }
                            });
                        }
                    });
                }

                row_right_to_left(ui, |ui| {
                    if self.s.audio_mode == AudioMode::MuteApps
                        && ui.button("⟳").on_hover_text("Atualizar lista de aplicativos com som").clicked()
                    {
                        self.audio_apps = audio::list_audio_apps();
                    }
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        if ui
                            .radio_value(&mut self.s.audio_mode, AudioMode::MuteApps, "Mutar aplicativos (resto do PC)")
                            .changed()
                        {
                            self.audio_apps = audio::list_audio_apps();
                        }
                    });
                });
                if self.s.audio_mode == AudioMode::MuteApps {
                    egui::Frame::new().fill(FIELD).corner_radius(8).inner_margin(10).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let mut extra_closed: Vec<String> = self
                            .s
                            .muted_apps
                            .iter()
                            .filter(|m| !self.audio_apps.iter().any(|a| a.name.eq_ignore_ascii_case(m)))
                            .cloned()
                            .collect();
                        extra_closed.sort_by_key(|s| s.to_lowercase());

                        if self.audio_apps.is_empty() && extra_closed.is_empty() {
                            ui.add(
                                egui::Label::new(muted(
                                    "Nenhum aplicativo com som aberto. Toque algo e clique em ⟳.",
                                ))
                                .wrap(),
                            );
                        }
                        for app in &self.audio_apps {
                            let mut is_muted = self.s.muted_apps.iter().any(|n| n.eq_ignore_ascii_case(&app.name));
                            ui.horizontal_wrapped(|ui| {
                                if ui.checkbox(&mut is_muted, &app.name).changed() {
                                    self.s.muted_apps.retain(|n| !n.eq_ignore_ascii_case(&app.name));
                                    if is_muted {
                                        self.s.muted_apps.push(app.name.clone());
                                    }
                                }
                                if is_muted {
                                    ui.label(RichText::new("🔇 mutado").color(DANGER).size(12.0));
                                } else if app.playing {
                                    ui.label(RichText::new("● tocando").color(LIVE).size(12.0));
                                }
                            });
                        }
                        for closed_name in extra_closed {
                            let mut is_muted = true;
                            ui.horizontal_wrapped(|ui| {
                                if ui.checkbox(&mut is_muted, &closed_name).changed() && !is_muted {
                                    self.s.muted_apps.retain(|n| !n.eq_ignore_ascii_case(&closed_name));
                                }
                                ui.label(RichText::new("🔇 mutado (fechado)").color(MUTED).size(12.0));
                            });
                        }
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(muted(if self.s.muted_apps.is_empty() {
                                "Marque os aplicativos que você NÃO quer transmitir (nenhum marcado = todo o PC)."
                            } else {
                                "Todo o restante do PC será transmitido normalmente."
                            }))
                            .wrap(),
                        );
                    });
                }
            });

            if !self.s.audio {
                return;
            }
            ui.add_space(2.0);
            let slider_w = (ui.available_width() - 175.0).clamp(70.0, 260.0);
            ui.scope(|ui| {
                ui.spacing_mut().slider_width = slider_w;
                ui.horizontal_wrapped(|ui| {
                    let muted_now = self.audio_control.muted();
                    let (icon, tip) = if muted_now { ("🔇", "Ativar o som") } else { ("🔊", "Silenciar a transmissão") };
                    if ui
                        .add(egui::Button::new(RichText::new(icon).size(16.0)).min_size(Vec2::new(36.0, 30.0)))
                        .on_hover_text(tip)
                        .clicked()
                    {
                        self.audio_control.set_muted(!muted_now);
                    }
                    ui.label("Volume");
                    if ui.add(egui::Slider::new(&mut self.s.volume, 0..=200).suffix("%")).changed() {
                        self.audio_control.set_gain(self.s.volume as f32 / 100.0);
                    }
                });
            });
            if live_audio {
                let peak = self.audio_control.take_peak();
                let color = if self.audio_control.muted() {
                    MUTED
                } else if peak >= 0.99 {
                    DANGER // estourando: abaixe o volume
                } else {
                    LIVE
                };
                ui.add(egui::ProgressBar::new(peak.sqrt()).desired_height(6.0).fill(color));
            }
            ui.add(egui::Label::new(muted("O volume vale para quem assiste e pode ser mudado ao vivo.")).wrap());
            // Modos que gravam o PC inteiro: o som do player tocando neste PC volta na transmissão.
            let whole_pc = matches!(self.s.audio_mode, AudioMode::System | AudioMode::MuteApps)
                || (self.s.audio_mode == AudioMode::SharedApp && !self.s.share_window);
            if whole_pc {
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Vai assistir neste mesmo PC? Use \"Abrir no navegador\" (abre sem som) ou deixe o \
                             player mudo: o som dele seria gravado de novo e viraria eco, que explode com volume \
                             acima de 100%.",
                        )
                        .color(WARN)
                        .size(12.5),
                    )
                    .wrap(),
                );
            }
        });
    }

    fn video_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "Vídeo", |ui| {
            let avail = ui.available_width();
            let current = RESOLUTIONS
                .iter()
                .find(|(w, _)| *w == self.s.max_width)
                .map(|(_, l)| *l)
                .unwrap_or("Personalizada");

            if avail < 310.0 {
                ui.label("Quadros/s");
                ui.horizontal_wrapped(|ui| {
                    for fps in [15, 30, 60] {
                        ui.selectable_value(&mut self.s.fps, fps, format!("{fps}"));
                    }
                });

                ui.label("Resolução");
                egui::ComboBox::from_id_salt("res")
                    .selected_text(current)
                    .width(ui.available_width().max(120.0))
                    .show_ui(ui, |ui| {
                        for (w, label) in RESOLUTIONS {
                            ui.selectable_value(&mut self.s.max_width, *w, *label);
                        }
                    });

                ui.label("Qualidade");
                ui.scope(|ui| {
                    ui.spacing_mut().slider_width = (avail - 75.0).clamp(80.0, 220.0);
                    ui.add(egui::Slider::new(&mut self.s.quality, 20..=95).suffix("%"));
                });
            } else {
                let combo_w = (avail - 105.0).clamp(140.0, 240.0);
                let slider_w = (avail - 175.0).clamp(90.0, 240.0);
                ui.scope(|ui| {
                    ui.spacing_mut().slider_width = slider_w;
                    egui::Grid::new("video").num_columns(2).spacing([14.0, 10.0]).show(ui, |ui| {
                        ui.label("Quadros/s");
                        ui.horizontal(|ui| {
                            for fps in [15, 30, 60] {
                                ui.selectable_value(&mut self.s.fps, fps, format!("{fps}"));
                            }
                        });
                        ui.end_row();

                        ui.label("Resolução");
                        egui::ComboBox::from_id_salt("res").selected_text(current).width(combo_w).show_ui(ui, |ui| {
                            for (w, label) in RESOLUTIONS {
                                ui.selectable_value(&mut self.s.max_width, *w, *label);
                            }
                        });
                        ui.end_row();

                        ui.label("Qualidade");
                        ui.add(egui::Slider::new(&mut self.s.quality, 20..=95).suffix("%"));
                        ui.end_row();
                    });
                });
            }

            let source_w = self.selected().map(|s| s.width).unwrap_or(1920);
            let mbps = estimate_mbps(&self.s, source_w);
            let color = if mbps > 40.0 { WARN } else { MUTED };
            ui.add(
                egui::Label::new(
                    RichText::new(format!("≈ {mbps:.0} Mbit/s por espectador (estimativa, sai do seu upload)"))
                        .color(color)
                        .size(13.0),
                )
                .wrap(),
            );
        });
    }

    fn link_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "Link", |ui| {
            ui.checkbox(&mut self.s.tunnel, "Link público pelo Cloudflare");
            ui.add(
                egui::Label::new(muted(if self.s.tunnel {
                    "Gera um endereço https://….trycloudflare.com que some quando você parar."
                } else {
                    "Só neste PC (http://127.0.0.1), útil para testar."
                }))
                .wrap(),
            );
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.s.auto_stop, "Derrubar sozinho após");
                ui.add_enabled(
                    self.s.auto_stop,
                    egui::DragValue::new(&mut self.s.minutes).range(1..=600).suffix(" min"),
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Porta local");
                ui.add(egui::DragValue::new(&mut self.s.port).range(1024..=65535));
            });
        });
    }

    fn live_card(&mut self, ui: &mut egui::Ui, max_preview_h: f32) {
        let State::Running { session, since, editing, .. } = &self.state else { return };
        let (url, elapsed) = (session.share_url().to_string(), since.elapsed());
        let audience = session.roster.snapshot();
        let viewers = audience.len();
        let is_public = session.public_url.is_some();
        let editing = *editing;
        let (mut stop, mut edit) = (false, false);

        egui::Frame::new()
            .fill(Color32::from_rgb(0x12, 0x1c, 0x17))
            .stroke(Stroke::new(1.0, LIVE.gamma_multiply(0.45)))
            .corner_radius(12)
            .inner_margin(16)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(bold("● AO VIVO", 14.0).color(LIVE));
                    let count = ui.label(muted(format!(
                        "{} assistindo  ·  {:02}:{:02}",
                        viewers,
                        elapsed.as_secs() / 60,
                        elapsed.as_secs() % 60
                    )));
                    if viewers > 0 {
                        count.on_hover_text(audience_summary(&audience));
                    }
                });
                if viewers > 0 {
                    // Discreto: recolhido por padrão, só abre se quiser.
                    egui::CollapsingHeader::new(muted("Quem está assistindo"))
                        .id_salt("audience")
                        .default_open(false)
                        .show(ui, |ui| audience_list(ui, &audience));
                }
                ui.add(egui::Label::new(muted(&session.source_name)).wrap());
                if self.s.auto_stop {
                    let left = (self.s.minutes as u64 * 60).saturating_sub(elapsed.as_secs());
                    ui.label(muted(format!("O link cai em {:02}:{:02}", left / 60, left % 60)));
                }

                ui.add_space(4.0);
                ui.label(muted(if is_public { "Link para compartilhar" } else { "Link local (só neste PC)" }));
                egui::Frame::new().fill(FIELD).corner_radius(8).inner_margin(10).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    // Layout não justificado: nas colunas (modo largo) o egui justifica o texto
                    // que quebra linha, e a URL, com poucos pontos de quebra, ficava com as
                    // letras todas espaçadas.
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.add(egui::Label::new(RichText::new(&url).monospace().color(TEXT)).wrap().selectable(true));
                    });
                });

                ui.horizontal_wrapped(|ui| {
                    let copied = self.copied_at.is_some_and(|t| t.elapsed() < Duration::from_millis(1500));
                    let label = if copied { "Copiado!" } else { "Copiar link" };
                    if ui.add(egui::Button::new(bold(label, 14.0)).fill(ACCENT).min_size(Vec2::new(130.0, 32.0))).clicked() {
                        ui.ctx().copy_text(url.clone());
                        self.copied_at = Some(Instant::now());
                    }
                    if ui
                        .add(egui::Button::new("Abrir no navegador").min_size(Vec2::new(0.0, 32.0)))
                        .on_hover_text("Abre o player neste PC, sem som (o som daqui voltaria em eco na transmissão)")
                        .clicked()
                    {
                        // `host=1`: o player sabe que está no PC que transmite e não toca o som.
                        ui.ctx().open_url(egui::OpenUrl::new_tab(format!("{url}&host=1")));
                    }
                });

                if let Some(tex) = &self.preview {
                    ui.add_space(6.0);
                    ui.label(muted("Prévia"));
                    let size = tex.size_vec2();
                    let aspect = size.x.max(1.0) / size.y.max(1.0);
                    let max_w = ui.available_width();
                    let (mut w, mut h) = (max_w, max_w / aspect);
                    if h > max_preview_h {
                        h = max_preview_h;
                        w = (h * aspect).min(max_w);
                    }
                    ui.vertical_centered(|ui| {
                        ui.add(
                            egui::Image::new(egui::load::SizedTexture::from_handle(tex))
                                .fit_to_exact_size(Vec2::new(w, h))
                                .corner_radius(8),
                        );
                    });
                }

                ui.add_space(6.0);
                if !editing
                    && ui
                        .add_sized([ui.available_width(), 38.0], egui::Button::new(bold("⚙  Mudar configurações", 15.0)))
                        .on_hover_text("Trocar tela, som ou qualidade sem mudar o link nem desconectar ninguém")
                        .clicked()
                {
                    edit = true;
                }
                if ui
                    .add_sized(
                        [ui.available_width(), 42.0],
                        egui::Button::new(bold("Parar e derrubar o link", 16.0).color(Color32::WHITE)).fill(DANGER),
                    )
                    .clicked()
                {
                    stop = true;
                }
            });
        if stop {
            self.stop();
        } else if edit {
            self.begin_edit();
        }
    }

    fn action_bar(&mut self, ui: &mut egui::Ui) {
        match &self.state {
            State::Idle => {
                ui.add_space(4.0);
                if ui
                    .add_sized(
                        [ui.available_width(), 46.0],
                        egui::Button::new(bold("Iniciar compartilhamento", 17.0).color(Color32::WHITE)).fill(ACCENT),
                    )
                    .clicked()
                {
                    self.start();
                }
            }
            State::Starting(_) => {
                ui.add_space(4.0);
                let mut cancel = false;
                egui::Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(10)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        row_right_to_left(ui, |ui| {
                            if ui.button("Cancelar").clicked() {
                                cancel = true;
                            }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true), |ui| {
                                ui.spinner();
                                ui.add(
                                    egui::Label::new(if self.s.tunnel {
                                        "Abrindo túnel no Cloudflare…"
                                    } else {
                                        "Iniciando…"
                                    })
                                    .wrap(),
                                );
                            });
                        });
                    });
                if cancel {
                    self.stop();
                }
            }
            State::Running { editing: false, .. } => {}
            State::Running { applying, .. } => {
                let busy = applying.is_some();
                let (mut apply, mut cancel) = (false, false);
                ui.add_space(4.0);
                egui::Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, ACCENT.gamma_multiply(0.6)))
                    .corner_radius(10)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(muted(
                                "Editando com o link no ar. Quem está assistindo continua conectado \
                                 e passa a ver a nova configuração ao aplicar.",
                            ))
                            .wrap(),
                        );
                        ui.add_space(6.0);
                        if busy {
                            ui.horizontal_wrapped(|ui| {
                                ui.spinner();
                                ui.label("Aplicando…");
                            });
                        } else {
                            ui.horizontal(|ui| {
                                let w = ((ui.available_width() - 8.0) * 0.5).max(60.0);
                                apply = ui
                                    .add_sized(
                                        [w, 40.0],
                                        egui::Button::new(bold("Aplicar (mesmo link)", 15.0).color(Color32::WHITE))
                                            .fill(ACCENT),
                                    )
                                    .clicked();
                                cancel = ui.add_sized([w, 40.0], egui::Button::new("Cancelar")).clicked();
                            });
                        }
                    });
                if apply {
                    self.apply_edit();
                } else if cancel {
                    self.cancel_edit();
                }
            }
        }
    }

    fn content(&mut self, ui: &mut egui::Ui, viewport_h: f32) {
        self.header(ui);
        ui.add_space(8.0);
        self.update_banner(ui);

        if let Some(err) = self.error.clone() {
            egui::Frame::new()
                .fill(DANGER.gamma_multiply(0.15))
                .stroke(Stroke::new(1.0, DANGER.gamma_multiply(0.6)))
                .corner_radius(10)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        if ui.small_button("✕").clicked() {
                            self.error = None;
                        }
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.add(egui::Label::new(RichText::new(format!("⚠  {err}")).color(TEXT)).wrap());
                        });
                    });
                });
        }

        let idle = matches!(self.state, State::Idle);
        let running = matches!(self.state, State::Running { .. });
        // Ao vivo, tela/som/vídeo só ficam editáveis depois de "Mudar configurações"
        // (e travam enquanto aplica). O link (túnel/porta) só muda parado.
        let editable = idle || matches!(self.state, State::Running { editing: true, applying: None, .. });
        let wide = ui.available_width() >= 740.0;
        let max_preview_h = (viewport_h * 0.36).clamp(160.0, 360.0);

        if wide {
            ui.columns(2, |cols| {
                if running {
                    self.live_card(&mut cols[0], max_preview_h);
                    cols[1].add_enabled_ui(editable, |ui| self.source_card(ui));
                    self.audio_card(&mut cols[1], editable);
                    cols[1].add_enabled_ui(editable, |ui| self.video_card(ui));
                    cols[1].add_enabled_ui(idle, |ui| self.link_card(ui));
                    self.action_bar(&mut cols[1]);
                } else {
                    cols[0].add_enabled_ui(idle, |ui| self.source_card(ui));
                    self.audio_card(&mut cols[0], idle);
                    cols[1].add_enabled_ui(idle, |ui| {
                        self.video_card(ui);
                        self.link_card(ui);
                    });
                    self.action_bar(&mut cols[1]);
                }
            });
        } else {
            self.live_card(ui, max_preview_h);
            ui.add_enabled_ui(editable, |ui| self.source_card(ui));
            self.audio_card(ui, editable); // volume fica ativo ao vivo
            ui.add_enabled_ui(editable, |ui| self.video_card(ui));
            ui.add_enabled_ui(idle, |ui| self.link_card(ui));
            self.action_bar(ui);
        }

        ui.add_space(4.0);
        egui::CollapsingHeader::new(muted("Registro")).default_open(false).show(ui, |ui| {
            egui::Frame::new().fill(FIELD).corner_radius(8).inner_margin(8).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(140.0).stick_to_bottom(true).show(ui, |ui| {
                    for line in self.log.lock().unwrap().iter() {
                        ui.add(egui::Label::new(RichText::new(line).monospace().size(12.0).color(MUTED)).wrap());
                    }
                });
            });
        });
    }
}

/// Novidades de uma versão (títulos, itens e parágrafos), com quebra de linha.
fn release_notes(ui: &mut egui::Ui, notes: &[NoteLine]) {
    // Layout não justificado (o aviso pode estar numa coluna justificada).
    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
        for (i, n) in notes.iter().enumerate() {
            match n {
                NoteLine::Heading(t) => {
                    if i > 0 {
                        ui.add_space(4.0);
                    }
                    ui.label(bold(t, 13.0).color(TEXT));
                }
                NoteLine::Bullet(t) => {
                    ui.horizontal_top(|ui| {
                        ui.label(muted("•"));
                        ui.add(egui::Label::new(RichText::new(t).color(TEXT).size(13.0)).wrap());
                    });
                }
                NoteLine::Text(t) => {
                    ui.add(egui::Label::new(muted(t).size(13.0)).wrap());
                }
            }
        }
    });
}

/// Linha com itens alinhados à direita (o primeiro fica na ponta direita).
///
/// `with_layout(right_to_left(Center))` direto numa coluna centraliza na altura *toda*
/// que sobra: dentro da rolagem isso é a altura da janela, e o cartão estica até o fim.
/// Dentro de `horizontal` a altura fica limitada à da própria linha.
fn row_right_to_left<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add).inner).inner
}

/// "Ana, Bruno e 2 sem nome" (para a dica ao passar o mouse).
fn audience_summary(audience: &[Viewer]) -> String {
    let named: Vec<&str> = audience.iter().filter_map(|v| v.name.as_deref()).collect();
    let anon = audience.len() - named.len();
    let mut parts: Vec<String> = named.iter().map(|n| n.to_string()).collect();
    if anon > 0 {
        parts.push(if anon == 1 { "1 sem nome".into() } else { format!("{anon} sem nome") });
    }
    match parts.len() {
        0 => String::new(),
        1 => parts.remove(0),
        _ => {
            let last = parts.pop().unwrap();
            format!("{} e {last}", parts.join(", "))
        }
    }
}

fn audience_list(ui: &mut egui::Ui, audience: &[Viewer]) {
    egui::Frame::new().fill(FIELD).corner_radius(8).inner_margin(8).show(ui, |ui| {
        ui.set_width(ui.available_width());
        for v in audience {
            ui.horizontal(|ui| {
                match &v.name {
                    Some(n) => ui.label(RichText::new(n).color(TEXT).size(13.0)),
                    None => ui.label(RichText::new("sem nome").italics().color(MUTED).size(13.0)),
                };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mins = v.since.elapsed().as_secs() / 60;
                    let since = if mins == 0 { "agora".to_string() } else { format!("há {mins} min") };
                    ui.label(muted(format!("{since} · {}", v.quality)).size(12.0))
                        .on_hover_text("Tempo assistindo · qualidade atual da conexão");
                });
            });
        }
        if audience.iter().any(|v| v.name.is_none()) {
            ui.add(
                egui::Label::new(muted("Quem assiste pode se identificar pela barra do player, no navegador.").size(11.0))
                    .wrap(),
            );
        }
    });
}

/// Ícone da janela (o mesmo desenho embutido no .exe).
fn app_icon() -> egui::IconData {
    egui::IconData { rgba: telinha::icon::draw_icon(64), width: 64, height: 64 }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if !self.title_bar_done {
            // Barra de título escura, mesmo com o Windows no tema claro.
            ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
            self.title_bar_done = true;
        }
        self.poll();
        self.update_preview(&ctx);
        if !matches!(self.state, State::Idle) {
            ctx.request_repaint_after(Duration::from_millis(80)); // medidor de som fluido
        }

        let margin: i8 = if ui.available_width() < 420.0 { 12 } else { 18 };
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(margin))
            .show(ui, |ui| {
                let viewport_h = ui.available_height();
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    let avail_w = ui.available_width();
                    let max_w = 980.0;
                    if avail_w > max_w {
                        let pad = (avail_w - max_w) * 0.5;
                        let spacing_x = ui.spacing().item_spacing.x;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0; // só para a margem centralizar exato
                            ui.add_space(pad);
                            ui.vertical(|ui| {
                                // Devolve o espaçamento: sem isso as colunas e o botão ficam colados.
                                ui.spacing_mut().item_spacing.x = spacing_x;
                                ui.set_width(max_w);
                                self.content(ui, viewport_h);
                            });
                        });
                    } else {
                        self.content(ui, viewport_h);
                    }
                });
            });
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.s);
    }

    /// Guarda só as opções, não o estado da interface (rolagem etc.).
    fn persist_egui_memory(&self) -> bool {
        false
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("telinha")
            .with_inner_size([520.0, 740.0])
            .with_min_inner_size([340.0, 420.0])
            .with_icon(Arc::new(app_icon())),
        ..Default::default()
    };
    eframe::run_native("telinha", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
