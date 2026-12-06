//! Versão atual e aviso de versão nova (Releases do GitHub).
//!
//! A versão de cada release é lida do nome do instalador anexado
//! (`telinha-0.2.5-x64.msi`), não da tag: uma tag digitada errado (ex.: `v2.0.5`
//! para a 0.2.5) faria o app avisar de uma "versão nova" para sempre.
use anyhow::{Context, Result};
use std::sync::Arc;
use std::time::Duration;

/// Versão deste executável (do Cargo.toml).
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

const RELEASES_API: &str = "https://api.github.com/repos/joaopedrolacerda/Telinha/releases?per_page=20";
pub const RELEASES_PAGE: &str = "https://github.com/joaopedrolacerda/Telinha/releases";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// "0.2.5", "v0.2.5" → Some(Version(0, 2, 5)).
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim().trim_start_matches(['v', 'V']);
        let mut it = s.split('.').map(|p| p.parse::<u32>().ok());
        let v = Version(it.next()??, it.next()??, it.next()??);
        it.next().is_none().then_some(v)
    }
    pub fn current() -> Version {
        Version::parse(CURRENT).expect("versão do Cargo.toml no formato X.Y.Z")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Clone, Debug)]
pub struct Release {
    pub version: Version,
    /// Página da release (novidades).
    pub page_url: String,
    /// Link direto do instalador, se a release tiver um.
    pub msi_url: Option<String>,
    /// O que mudou (trecho "Novidades" da descrição da release), já sem Markdown.
    pub notes: Vec<NoteLine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoteLine {
    /// Título de seção (`## …` ou uma linha inteira em negrito).
    Heading(String),
    /// Item de lista (`- …`).
    Bullet(String),
    Text(String),
}

/// Tira a marcação simples do Markdown (`**`, `*`, `` ` ``).
fn plain(s: &str) -> String {
    s.replace("**", "").replace('`', "").replace('*', "").trim().to_string()
}

/// Extrai da descrição da release o trecho de novidades: a seção cujo título fala
/// em "novidades" ou "o que mudou" (até o próximo título de mesmo nível). Sem essa
/// seção, usa a descrição inteira. No máximo 40 linhas.
pub fn whats_new(body: &str) -> Vec<NoteLine> {
    let lines: Vec<&str> = body.lines().map(str::trim_end).collect();
    let is_news = |l: &str| {
        let l = l.to_lowercase();
        l.starts_with('#') && (l.contains("novidade") || l.contains("o que mudou"))
    };
    let level = |l: &str| l.chars().take_while(|c| *c == '#').count();
    let section: Vec<&str> = match lines.iter().position(|l| is_news(l)) {
        Some(start) => {
            let lvl = level(lines[start]);
            lines[start + 1..]
                .iter()
                .take_while(|l| !(l.starts_with('#') && level(l) <= lvl))
                .copied()
                .collect()
        }
        None => lines,
    };
    section
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(|l| {
            if let Some(h) = l.strip_prefix('#') {
                NoteLine::Heading(plain(h.trim_start_matches('#')))
            } else if let Some(b) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
                NoteLine::Bullet(plain(b))
            } else if l.starts_with("**") && l.ends_with("**") && l.len() > 4 {
                NoteLine::Heading(plain(l))
            } else {
                NoteLine::Text(plain(l))
            }
        })
        .take(40)
        .collect()
}

/// "telinha-0.2.5-x64.msi" → Some(Version(0, 2, 5)).
fn version_from_asset(name: &str) -> Option<Version> {
    let lower = name.to_ascii_lowercase();
    let rest = lower.strip_prefix("telinha-")?.strip_suffix(".msi")?;
    Version::parse(rest.split('-').next()?)
}

/// Escolhe a release mais nova (ignora rascunhos e pré-lançamentos) a partir do JSON da API.
fn newest_release(json: &str) -> Result<Option<Release>> {
    let list: Vec<serde_json::Value> = serde_json::from_str(json).context("resposta inesperada do GitHub")?;
    let mut best: Option<Release> = None;
    for r in &list {
        let flag = |k: &str| r.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
        if flag("draft") || flag("prerelease") {
            continue;
        }
        let msi = r
            .get("assets")
            .and_then(|a| a.as_array())
            .into_iter()
            .flatten()
            .find_map(|a| {
                let name = a.get("name")?.as_str()?;
                let url = a.get("browser_download_url")?.as_str()?;
                Some((version_from_asset(name)?, url.to_string()))
            });
        let tag_version = r.get("tag_name").and_then(|t| t.as_str()).and_then(Version::parse);
        let Some(version) = msi.as_ref().map(|(v, _)| *v).or(tag_version) else { continue };
        let page_url = r.get("html_url").and_then(|u| u.as_str()).unwrap_or(RELEASES_PAGE).to_string();
        if best.as_ref().map_or(true, |b| version > b.version) {
            let notes = whats_new(r.get("body").and_then(|b| b.as_str()).unwrap_or(""));
            best = Some(Release { version, page_url, msi_url: msi.map(|(_, u)| u), notes });
        }
    }
    Ok(best)
}

/// Consulta o GitHub. `Some(release)` se houver uma versão mais nova que esta.
/// Bloqueia (até ~10 s): chame fora da thread da interface.
pub fn check() -> Result<Option<Release>> {
    let tls = native_tls::TlsConnector::new().context("TLS indisponível")?;
    let agent = ureq::AgentBuilder::new().tls_connector(Arc::new(tls)).timeout(Duration::from_secs(10)).build();
    let body = agent
        .get(RELEASES_API)
        .set("User-Agent", &format!("telinha/{CURRENT}"))
        .set("Accept", "application/vnd.github+json")
        .call()
        .context("não consegui falar com o GitHub")?
        .into_string()?;
    Ok(newest_release(&body)?.filter(|r| r.version > Version::current()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions() {
        assert_eq!(Version::parse("v0.2.5"), Some(Version(0, 2, 5)));
        assert_eq!(Version::parse("0.10.0"), Some(Version(0, 10, 0)));
        assert_eq!(Version::parse("0.2"), None);
        assert_eq!(Version::parse("0.2.5.1"), None);
        assert!(Version(0, 10, 0) > Version(0, 9, 9));
        assert_eq!(version_from_asset("telinha-0.2.5-x64.msi"), Some(Version(0, 2, 5)));
        assert_eq!(version_from_asset("cloudflared.exe"), None);
    }

    #[test]
    fn prefers_installer_name_over_mistyped_tag() {
        let json = r#"[
          {"tag_name":"v2.0.5","html_url":"https://x/r/v2.0.5","draft":false,"prerelease":false,
           "assets":[{"name":"telinha-0.2.5-x64.msi","browser_download_url":"https://x/0.2.5.msi"}]},
          {"tag_name":"v0.3.0","html_url":"https://x/r/v0.3.0","draft":true,"prerelease":false,"assets":[]},
          {"tag_name":"v0.2.2","html_url":"https://x/r/v0.2.2","draft":false,"prerelease":false,
           "assets":[{"name":"telinha-0.2.2-x64.msi","browser_download_url":"https://x/0.2.2.msi"}]}
        ]"#;
        let r = newest_release(json).unwrap().unwrap();
        assert_eq!(r.version, Version(0, 2, 5)); // não 2.0.5, e ignora o rascunho 0.3.0
        assert_eq!(r.msi_url.as_deref(), Some("https://x/0.2.5.msi"));
        assert!(r.notes.is_empty()); // release sem descrição
    }

    #[test]
    fn extracts_only_the_news_section() {
        let body = "## Novidades da 0.2.5\n\n**Som mais estável**\n- A qualidade se **ajusta** sozinha.\n\n\
                    Texto solto com `código`.\n\n## Como instalar\n\n1. Baixe o MSI.";
        assert_eq!(
            whats_new(body),
            vec![
                NoteLine::Heading("Som mais estável".into()),
                NoteLine::Bullet("A qualidade se ajusta sozinha.".into()),
                NoteLine::Text("Texto solto com código.".into()),
            ]
        );
        // Sem seção de novidades: usa tudo.
        assert_eq!(whats_new("- só um item"), vec![NoteLine::Bullet("só um item".into())]);
    }

    #[test]
    fn real_notes_file_has_news() {
        let notes = whats_new(include_str!("../installer/release-notes-0.2.6.md"));
        assert!(notes.len() > 5);
        assert!(!notes.iter().any(|n| matches!(n, NoteLine::Text(t) | NoteLine::Bullet(t) if t.contains("Baixe o"))));
    }
}
