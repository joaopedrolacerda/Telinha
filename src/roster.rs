//! Quem está assistindo: um registro por WebSocket aberto, com o nome que o
//! espectador escolheu (opcional), desde quando está conectado e a qualidade atual.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Tamanho máximo do nome (em caracteres).
pub const MAX_NAME: usize = 32;

#[derive(Clone, Debug)]
pub struct Viewer {
    /// `None` = não se identificou.
    pub name: Option<String>,
    pub since: Instant,
    /// Rótulo do nível de qualidade atual ("alta", "média"...).
    pub quality: &'static str,
}

#[derive(Clone, Default)]
pub struct Roster {
    viewers: Arc<Mutex<BTreeMap<u64, Viewer>>>,
    next_id: Arc<AtomicU64>,
}

impl Roster {
    /// Registra um espectador; ele sai do registro quando o guarda é solto.
    pub fn join(&self, quality: &'static str) -> RosterEntry {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.viewers.lock().unwrap().insert(id, Viewer { name: None, since: Instant::now(), quality });
        RosterEntry { roster: self.clone(), id }
    }

    pub fn count(&self) -> usize {
        self.viewers.lock().unwrap().len()
    }

    /// Espectadores, do mais antigo para o mais novo.
    pub fn snapshot(&self) -> Vec<Viewer> {
        self.viewers.lock().unwrap().values().cloned().collect()
    }
}

/// Um espectador no registro. Soltar = saiu.
pub struct RosterEntry {
    roster: Roster,
    id: u64,
}

impl RosterEntry {
    /// Troca o nome (já limpo com [`clean_name`]). Devolve o nome anterior.
    pub fn set_name(&self, name: Option<String>) -> Option<String> {
        let mut v = self.roster.viewers.lock().unwrap();
        v.get_mut(&self.id).and_then(|e| std::mem::replace(&mut e.name, name))
    }

    pub fn set_quality(&self, quality: &'static str) {
        if let Some(e) = self.roster.viewers.lock().unwrap().get_mut(&self.id) {
            e.quality = quality;
        }
    }

    pub fn name(&self) -> Option<String> {
        self.roster.viewers.lock().unwrap().get(&self.id).and_then(|e| e.name.clone())
    }
}

impl Drop for RosterEntry {
    fn drop(&mut self) {
        self.roster.viewers.lock().unwrap().remove(&self.id);
    }
}

/// Nome digitado no navegador → nome para mostrar: sem caracteres de controle,
/// espaços colapsados, no máximo [`MAX_NAME`] caracteres. Vazio vira `None`.
pub fn clean_name(raw: &str) -> Option<String> {
    let name: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_NAME)
        .collect();
    let name = name.trim().to_string();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_names() {
        assert_eq!(clean_name("  Ana   Maria \n"), Some("Ana Maria".into()));
        assert_eq!(clean_name("a\u{0}b\tc"), Some("a b c".into()));
        assert_eq!(clean_name("   "), None);
        assert_eq!(clean_name(&"x".repeat(100)).unwrap().chars().count(), MAX_NAME);
    }

    #[test]
    fn entries_leave_when_dropped() {
        let r = Roster::default();
        let a = r.join("alta");
        let b = r.join("alta");
        b.set_name(Some("Bia".into()));
        assert_eq!(r.count(), 2);
        drop(a);
        let snap = r.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].name.as_deref(), Some("Bia"));
    }
}
