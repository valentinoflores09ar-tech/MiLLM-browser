//! Estado global de la aplicación: pestañas, pestaña activa, modo privado y
//! Tab Sleeping (suspensión de pestañas inactivas para liberar RAM).

use serde::{Deserialize, Serialize};

/// Segundos por defecto antes de dormir una pestaña inactiva (2 min: perfil Eco 4 GB RAM).
pub const DEFAULT_SLEEP_AFTER_SECS: u64 = 120;
const MAX_CLOSED_TABS: usize = 15;

pub const NEW_TAB_URL: &str = "millm://newtab";
pub const DEFAULT_SEARCH_ENGINE: &str = "google";

pub fn normalize_search_engine(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "duckduckgo" | "ddg" => "duckduckgo",
        "bing" => "bing",
        "youtube" | "yt" => "youtube",
        "github" | "gh" => "github",
        "wikipedia" | "wiki" => "wikipedia",
        _ => "google",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Tab {
    pub id: String,
    pub url: String,
    pub title: String,
    pub sleeping: bool,
    pub private: bool,
    pub last_active_unix: u64,
}

/// Vista serializable de una pestaña para el contrato IPC.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TabView {
    pub id: String,
    pub url: String,
    pub title: String,
    pub sleeping: bool,
    pub private: bool,
}

impl From<&Tab> for TabView {
    fn from(tab: &Tab) -> Self {
        Self {
            id: tab.id.clone(),
            url: tab.url.clone(),
            title: tab.title.clone(),
            sleeping: tab.sleeping,
            private: tab.private,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppState {
    tabs: Vec<Tab>,
    closed_tabs: Vec<(String, String)>,
    active_tab: Option<String>,
    private_mode: bool,
    next_tab_number: u64,
    /// Segundos de inactividad tras los cuales una pestaña no activa se duerme.
    pub sleep_after_secs: u64,
    /// Motor de búsqueda predeterminado (`google`, `duckduckgo`, `bing`, `youtube`, `github`, `wikipedia`).
    pub search_engine: String,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            closed_tabs: Vec::new(),
            active_tab: None,
            private_mode: false,
            next_tab_number: 0,
            sleep_after_secs: DEFAULT_SLEEP_AFTER_SECS,
            search_engine: DEFAULT_SEARCH_ENGINE.to_string(),
        }
    }

    pub fn search_engine(&self) -> &str {
        &self.search_engine
    }

    pub fn set_search_engine(&mut self, engine: &str) -> &'static str {
        let norm = normalize_search_engine(engine);
        self.search_engine = norm.to_string();
        norm
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_tab_id(&self) -> Option<&str> {
        self.active_tab.as_deref()
    }

    #[cfg(test)]
    pub fn active_tab(&self) -> Option<&Tab> {
        let id = self.active_tab.as_deref()?;
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn tab(&self, id: &str) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn is_tab_private(&self, id: &str) -> bool {
        self.tab(id).map(|t| t.private).unwrap_or(self.private_mode)
    }

    pub fn private_mode(&self) -> bool {
        self.private_mode
    }

    fn next_id(&mut self) -> String {
        self.next_tab_number = self.next_tab_number.saturating_add(1);
        format!("tab-{}", self.next_tab_number)
    }

    /// Crea una pestaña, la marca como activa y la devuelve.
    pub fn new_tab(&mut self, url: impl Into<String>, now: u64) -> Tab {
        let raw = url.into();
        let url = if raw.trim().is_empty() {
            NEW_TAB_URL.to_string()
        } else {
            raw.trim().to_string()
        };
        let id = self.next_id();
        let tab = Tab {
            id: id.clone(),
            url,
            title: "Nueva pestaña".to_string(),
            sleeping: false,
            private: self.private_mode,
            last_active_unix: now,
        };
        self.tabs.push(tab.clone());
        self.active_tab = Some(id);
        tab
    }

    /// Cierra una pestaña. Si era la activa, activa la vecina; si no queda
    /// ninguna, crea una pestaña nueva vacía. Devuelve `false` si no existe.
    pub fn close_tab(&mut self, id: &str, now: u64) -> bool {
        let Some(pos) = self.tabs.iter().position(|t| t.id == id) else {
            return false;
        };
        let removed = self.tabs.remove(pos);
        if !removed.private && removed.url != NEW_TAB_URL && !removed.url.trim().is_empty() {
            if self.closed_tabs.len() >= MAX_CLOSED_TABS {
                self.closed_tabs.remove(0);
            }
            self.closed_tabs.push((removed.url, removed.title));
        }
        if self.active_tab.as_deref() == Some(id) {
            if self.tabs.is_empty() {
                let tab = self.new_tab(NEW_TAB_URL, now);
                self.active_tab = Some(tab.id);
            } else {
                let idx = pos.min(self.tabs.len() - 1);
                let neighbour = &mut self.tabs[idx];
                neighbour.sleeping = false;
                neighbour.last_active_unix = now;
                self.active_tab = Some(neighbour.id.clone());
            }
        }
        true
    }

    /// Reabre la última pestaña cerrada no privada (`Ctrl+Shift+T`).
    pub fn reopen_last_closed(&mut self, now: u64) -> Option<Tab> {
        let (url, title) = self.closed_tabs.pop()?;
        let saved_priv = self.private_mode;
        self.private_mode = false;
        let mut tab = self.new_tab(url, now);
        self.private_mode = saved_priv;
        if !title.trim().is_empty() {
            self.set_title(&tab.id, &title);
            tab.title = title;
        }
        Some(tab)
    }

    /// Activa una pestaña existente y la despierta si estaba dormida.
    pub fn activate(&mut self, id: &str, now: u64) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        tab.sleeping = false;
        tab.last_active_unix = now;
        self.active_tab = Some(id.to_string());
        true
    }

    /// Actualiza URL (y opcionalmente título) de una pestaña.
    pub fn set_url(&mut self, id: &str, url: &str, title: Option<&str>) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        tab.url = url.to_string();
        if let Some(t) = title {
            if !t.trim().is_empty() {
                tab.title = t.to_string();
            }
        }
        true
    }

    /// Actualiza solo el título de una pestaña.
    pub fn set_title(&mut self, id: &str, title: &str) -> bool {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return false;
        }
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        tab.title = trimmed.to_string();
        true
    }

    /// Duerme una pestaña inactiva (no permite dormir la pestaña activa ni una ya dormida).
    pub fn sleep_tab(&mut self, id: &str) -> bool {
        if self.active_tab.as_deref() == Some(id) {
            return false;
        }
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        if tab.sleeping || tab.url == NEW_TAB_URL {
            return false;
        }
        tab.sleeping = true;
        true
    }

    /// Despierta una pestaña dormida y la marca como recién usada.
    pub fn wake_tab(&mut self, id: &str, now: u64) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        if !tab.sleeping {
            return false;
        }
        tab.sleeping = false;
        tab.last_active_unix = now;
        true
    }

    /// Duerme todas las pestañas no activas que superaron el umbral de
    /// inactividad. Devuelve los IDs de las pestañas que pasaron a dormir.
    pub fn sleep_inactive(&mut self, now: u64) -> Vec<String> {
        let active = self.active_tab.clone();
        let threshold = self.sleep_after_secs;
        let mut slept = Vec::new();
        for tab in &mut self.tabs {
            if Some(&tab.id) == active.as_ref() || tab.sleeping || tab.url == NEW_TAB_URL {
                continue;
            }
            if now.saturating_sub(tab.last_active_unix) >= threshold {
                tab.sleeping = true;
                slept.push(tab.id.clone());
            }
        }
        slept
    }

    /// Alterna el modo privado para las próximas pestañas. Devuelve el nuevo estado.
    pub fn toggle_private(&mut self) -> bool {
        self.private_mode = !self.private_mode;
        self.private_mode
    }

    pub fn snapshot(&self) -> Vec<TabView> {
        self.tabs.iter().map(TabView::from).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_tab_crea_y_activa() {
        let mut st = AppState::new();
        let t1 = st.new_tab("https://example.com", 100);
        let t2 = st.new_tab("", 101);
        assert_eq!(t1.id, "tab-1");
        assert_eq!(t2.id, "tab-2");
        assert_eq!(t2.url, NEW_TAB_URL);
        assert_eq!(st.active_tab_id(), Some("tab-2"));
        assert_eq!(st.tabs().len(), 2);
    }

    #[test]
    fn close_tab_activa_vecina_y_recrea_si_vacia() {
        let mut st = AppState::new();
        st.new_tab("https://a.cl", 10);
        st.new_tab("https://b.cl", 11);
        st.activate("tab-1", 12);
        assert!(st.close_tab("tab-1", 13));
        assert_eq!(st.tabs().len(), 1);
        assert_eq!(st.active_tab_id(), Some("tab-2"));
        assert!(st.close_tab("tab-2", 14));
        assert_eq!(st.tabs().len(), 1);
        assert_eq!(st.active_tab().map(|t| t.url.as_str()), Some(NEW_TAB_URL));
        assert!(!st.close_tab("no-existe", 15));
    }

    #[test]
    fn sleep_inactive_duerme_solo_inactivas_vencidas() {
        let mut st = AppState::new();
        st.sleep_after_secs = 300;
        st.new_tab("https://a.cl", 0);
        st.new_tab("https://b.cl", 100);
        st.new_tab("https://c.cl", 900);
        // A: inactiva desde 0; B: inactiva desde 100; C: activa.
        let slept = st.sleep_inactive(1000);
        assert_eq!(slept, vec!["tab-1".to_string(), "tab-2".to_string()]);
        assert!(!st.sleep_tab("tab-3"), "la activa no se duerme");
        assert!(!st.sleep_tab("tab-1"), "ya estaba dormida");
        assert!(st.wake_tab("tab-1", 1001));
        assert!(!st.tabs()[0].sleeping);
    }

    #[test]
    fn pestaña_privada_hereda_modo() {
        let mut st = AppState::new();
        assert!(st.toggle_private());
        let t = st.new_tab("https://example.com", 5);
        assert!(t.private);
        assert!(st.is_tab_private(&t.id));
        assert!(!st.toggle_private());
    }

    #[test]
    fn reabrir_pestana_cerrada_ignora_privadas_y_newtab() {
        let mut st = AppState::new();
        let t1 = st.new_tab("https://github.com", 10);
        st.set_title(&t1.id, "GitHub");
        st.new_tab(NEW_TAB_URL, 11);
        st.toggle_private();
        let tp = st.new_tab("https://secret.example", 12);
        st.toggle_private();

        assert!(st.close_tab(&tp.id, 13));
        assert!(st.close_tab(&t1.id, 14));
        let reopened = st.reopen_last_closed(15).expect("reopen");
        assert_eq!(reopened.url, "https://github.com");
        assert_eq!(reopened.title, "GitHub");
        assert!(!reopened.private);
        assert!(st.reopen_last_closed(16).is_none());
    }
}
