//! Versão de linha de comando do telinha.
use anyhow::Result;
use clap::Parser;
use dialoguer::{theme::ColorfulTheme, Confirm};
use std::time::Duration;
use telinha::audio::{self, AudioControl, AudioSource};
use telinha::capture;
use telinha::session::{Session, SessionConfig};
use telinha::update;

/// Compartilhamento de tela simples: escolhe uma tela ou janela, gera um link
/// temporário via Cloudflare Tunnel e derruba o link quando você encerra.
#[derive(Parser, Debug)]
#[command(name = "telinha-cli", version)]
struct Args {
    /// Porta local do servidor (o túnel aponta para ela)
    #[arg(short, long, default_value_t = 8080)]
    port: u16,

    /// Quadros por segundo (máx. 60)
    #[arg(long, default_value_t = 60)]
    fps: u32,

    /// Qualidade do JPEG (1-100)
    #[arg(long, default_value_t = 60)]
    quality: u8,

    /// Largura máxima da imagem enviada (reduz banda)
    #[arg(long, default_value_t = 1280)]
    max_width: u32,

    /// Derruba o link automaticamente depois de N minutos
    #[arg(long)]
    minutes: Option<u64>,

    /// Não abre túnel; só serve em http://127.0.0.1:<porta> (para testar)
    #[arg(long)]
    no_tunnel: bool,

    /// Compartilhar a tela N direto, sem menu (1 = primeira)
    #[arg(long, conflicts_with = "app")]
    screen: Option<usize>,

    /// Compartilhar a primeira janela cujo nome/título contém este texto, sem menu
    #[arg(long)]
    app: Option<String>,

    /// Compartilhar o som sem perguntar
    #[arg(long, conflicts_with = "no_audio")]
    audio: bool,

    /// Não compartilhar o som (sem perguntar)
    #[arg(long)]
    no_audio: bool,

    /// Com --app: transmitir só o som do aplicativo compartilhado
    #[arg(long, requires = "app", conflicts_with_all = ["no_audio", "audio_from", "mute_app"])]
    app_audio: bool,

    /// Transmitir só o som destes aplicativos (nome do .exe, ex.: chrome.exe). Pode repetir.
    #[arg(long, value_name = "EXE", conflicts_with_all = ["no_audio", "mute_app"])]
    audio_from: Vec<String>,

    /// Transmitir todo o som do PC, mutando estes aplicativos (ex.: discord.exe). Pode repetir.
    #[arg(long, value_name = "EXE", conflicts_with = "no_audio")]
    mute_app: Vec<String>,

    /// Volume da transmissão em % (0-200)
    #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u16).range(0..=200))]
    volume: u16,

    /// Lista os aplicativos com áudio aberto e sai
    #[arg(long)]
    list_audio_apps: bool,

    /// Caminho do executável do cloudflared
    #[arg(long, default_value = "cloudflared")]
    cloudflared: String,
}

fn main() -> Result<()> {
    let args = Args::parse();

    if args.list_audio_apps {
        for app in audio::list_audio_apps() {
            println!("{}{}", app.name, if app.playing { "  (tocando)" } else { "" });
        }
        return Ok(());
    }
    println!("\n=== telinha {} — compartilhamento de tela ===\n", update::CURRENT);
    // Procura versão nova em segundo plano; só fala algo se houver.
    std::thread::spawn(|| {
        if let Ok(Some(r)) = update::check() {
            let mut msg = format!(
                "\n⬆  Versão nova disponível: {} (esta é a {}). Baixe em: {}\n",
                r.version,
                update::CURRENT,
                r.msi_url.as_deref().unwrap_or(&r.page_url)
            );
            if !r.notes.is_empty() {
                msg.push_str("\n   O que mudou:\n");
                for n in r.notes.iter().take(15) {
                    match n {
                        update::NoteLine::Heading(t) => msg.push_str(&format!("\n   {t}\n")),
                        update::NoteLine::Bullet(t) => msg.push_str(&format!("     • {t}\n")),
                        update::NoteLine::Text(t) => msg.push_str(&format!("     {t}\n")),
                    }
                }
            }
            println!("{msg}");
        }
    });

    let source = match capture::source_from_args(args.screen, args.app.as_deref())? {
        Some(s) => s,
        None => capture::choose_source()?,
    };

    let audio = if args.no_audio {
        None
    } else if !args.mute_app.is_empty() {
        Some(AudioSource::ExcludeApps { names: args.mute_app.clone() })
    } else if !args.audio_from.is_empty() {
        let apps = audio::list_audio_apps();
        let mut pids = Vec::new();
        for want in &args.audio_from {
            match apps.iter().find(|a| a.name.eq_ignore_ascii_case(want)) {
                Some(a) => pids.extend(&a.pids),
                None => anyhow::bail!("\"{want}\" não tem áudio aberto agora (veja --list-audio-apps)"),
            }
        }
        Some(AudioSource::Processes { pids })
    } else if args.app_audio {
        let pid = source.pid.ok_or_else(|| anyhow::anyhow!("não achei o processo da janela"))?;
        Some(AudioSource::Processes { pids: vec![pid] })
    } else if args.audio
        || Confirm::with_theme(&ColorfulTheme::default())
            .with_prompt("Compartilhar o som do PC também?")
            .default(true)
            .interact()?
    {
        Some(AudioSource::System)
    } else {
        None
    };

    let rt = tokio::runtime::Runtime::new()?;
    let session = Session::start(
        SessionConfig {
            source,
            audio,
            audio_control: AudioControl::new(args.volume as f32 / 100.0),
            fps: args.fps,
            quality: args.quality,
            max_width: args.max_width,
            port: args.port,
            tunnel: !args.no_tunnel,
            cloudflared: args.cloudflared,
        },
        rt.handle(),
    )?;

    println!("\n   Local: {}", session.local_url);
    if let Some(url) = &session.public_url {
        println!("\n🔗 Link para compartilhar:\n\n   {url}\n");
    }
    match args.minutes {
        Some(m) => println!("O link será derrubado em {m} minuto(s) ou ao apertar Ctrl+C."),
        None => println!("Aperte Ctrl+C para encerrar e derrubar o link."),
    }

    rt.block_on(async {
        let timeout = async {
            match args.minutes {
                Some(m) => tokio::time::sleep(Duration::from_secs(m * 60)).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = timeout => {}
        }
    });

    println!("\n🛑 Encerrando...");
    drop(session);
    std::process::exit(0);
}
