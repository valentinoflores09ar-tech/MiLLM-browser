//! Estado global de la aplicación: pestañas, pestaña activa, modo privado y
//! Tab Sleeping (suspensión de pestañas inactivas para liberar RAM).

use serde::{Deserialize, Serialize};

/// Segundos por defecto antes de descartar una pestaña inactiva (2 min: perfil Eco 4 GB RAM).
pub const DEFAULT_SLEEP_AFTER_SECS: u64 = 120;
/// Límite por defecto de pestañas web vivas simultáneas en RAM (Activa + Congeladas).
pub const DEFAULT_MAX_LIVE_TABS: usize = 3;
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

/// Ciclo de vida de pestañas en 3 estados (estilo LiteBrowser):
/// - `Active`: visible y en primer plano.
/// - `Frozen`: oculta (`put_IsVisible(FALSE)`) y en bajo consumo / suspendida.
/// - `Discarded`: WebView2 destruido (`Close()`, 0 MB RAM); conserva metadatos para restaurar.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TabLifecycle {
    Active,
    Frozen,
    Discarded,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Tab {
    pub id: String,
    pub url: String,
    pub title: String,
    pub sleeping: bool,
    pub lifecycle: TabLifecycle,
    pub pinned: bool,
    pub has_audio: bool,
    pub has_unsaved_form: bool,
    pub scroll_y: u32,
    #[serde(default)]
    pub favicon: Option<String>,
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
    pub lifecycle: TabLifecycle,
    pub pinned: bool,
    pub has_audio: bool,
    pub has_unsaved_form: bool,
    #[serde(default)]
    pub favicon: Option<String>,
    pub private: bool,
}

impl From<&Tab> for TabView {
    fn from(tab: &Tab) -> Self {
        Self {
            id: tab.id.clone(),
            url: tab.url.clone(),
            title: tab.title.clone(),
            sleeping: tab.sleeping,
            lifecycle: tab.lifecycle,
            pinned: tab.pinned,
            has_audio: tab.has_audio,
            has_unsaved_form: tab.has_unsaved_form,
            favicon: tab.favicon.clone(),
            private: tab.private,
        }
    }
}

fn is_discard_eligible(tab: &Tab, active_id: Option<&str>) -> bool {
    active_id != Some(tab.id.as_str())
        && tab.lifecycle != TabLifecycle::Discarded
        && tab.url != NEW_TAB_URL
        && !tab.pinned
        && !tab.has_audio
        && !tab.has_unsaved_form
}

#[derive(Debug, Clone)]
pub struct AppState {
    tabs: Vec<Tab>,
    closed_tabs: Vec<(String, String)>,
    active_tab: Option<String>,
    private_mode: bool,
    next_tab_number: u64,
    /// Segundos de inactividad tras los cuales una pestaña no activa se descarta (0 MB).
    pub sleep_after_secs: u64,
    /// Límite de pestañas web vivas simultáneas en RAM (Activa + Congeladas).
    pub max_live_tabs: usize,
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
            max_live_tabs: DEFAULT_MAX_LIVE_TABS,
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

    fn freeze_current_active(&mut self) {
        if let Some(prev_id) = self.active_tab.clone() {
            if let Some(prev) = self.tabs.iter_mut().find(|t| t.id == prev_id) {
                if prev.lifecycle == TabLifecycle::Active && prev.url != NEW_TAB_URL {
                    prev.lifecycle = TabLifecycle::Frozen;
                }
            }
        }
    }

    /// Crea una pestaña, congela la anterior, la marca como activa y la devuelve.
    pub fn new_tab(&mut self, url: impl Into<String>, now: u64) -> Tab {
        self.freeze_current_active();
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
            lifecycle: TabLifecycle::Active,
            pinned: false,
            has_audio: false,
            has_unsaved_form: false,
            scroll_y: 0,
            favicon: None,
            private: self.private_mode,
            last_active_unix: now,
        };
        self.tabs.push(tab.clone());
        self.active_tab = Some(id);
        tab
    }

    /// Crea una pestaña perezosa en segundo plano (estado `Discarded`, 0 MB de WebView2)
    /// sin cambiar la pestaña activa actual.
    pub fn new_background_tab(&mut self, url: impl Into<String>, now: u64) -> Tab {
        let raw = url.into();
        let url = if raw.trim().is_empty() {
            NEW_TAB_URL.to_string()
        } else {
            raw.trim().to_string()
        };
        let id = self.next_id();
        let title = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .unwrap_or(&url)
            .split('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("En segundo plano")
            .to_string();
        let tab = Tab {
            id,
            url,
            title,
            sleeping: true,
            lifecycle: TabLifecycle::Discarded,
            pinned: false,
            has_audio: false,
            has_unsaved_form: false,
            scroll_y: 0,
            favicon: None,
            private: self.private_mode,
            last_active_unix: now,
        };
        self.tabs.push(tab.clone());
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
                neighbour.lifecycle = TabLifecycle::Active;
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

    /// Activa una pestaña existente, congela la anterior y despierta la destino.
    pub fn activate(&mut self, id: &str, now: u64) -> bool {
        if !self.tabs.iter().any(|t| t.id == id) {
            return false;
        }
        if self.active_tab.as_deref() != Some(id) {
            self.freeze_current_active();
        }
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        tab.sleeping = false;
        tab.lifecycle = TabLifecycle::Active;
        tab.last_active_unix = now;
        self.active_tab = Some(id.to_string());
        true
    }

    pub fn toggle_pin(&mut self, id: &str) -> Option<bool> {
        let tab = self.tabs.iter_mut().find(|t| t.id == id)?;
        tab.pinned = !tab.pinned;
        Some(tab.pinned)
    }

    pub fn set_tab_audio(&mut self, id: &str, playing: bool) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.has_audio = playing;
        }
    }

    pub fn set_tab_unsaved_form(&mut self, id: &str, dirty: bool) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.has_unsaved_form = dirty;
        }
    }

    pub fn set_tab_scroll_y(&mut self, id: &str, scroll_y: u32) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.scroll_y = scroll_y;
        }
    }

    #[allow(dead_code)]
    pub fn set_tab_favicon(&mut self, id: &str, favicon: Option<String>) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.favicon = favicon.filter(|s| !s.trim().is_empty());
        }
    }

    /// Actualiza URL (y opcionalmente título) de una pestaña.
    pub fn set_url(&mut self, id: &str, url: &str, title: Option<&str>) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        if tab.url != url {
            tab.has_unsaved_form = false;
            tab.scroll_y = 0;
            tab.favicon = None;
        }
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

    /// Descarta manualmente una pestaña inactiva (no permite descartar la activa ni protegidas).
    pub fn sleep_tab(&mut self, id: &str) -> bool {
        let active = self.active_tab.clone();
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        if !is_discard_eligible(tab, active.as_deref()) {
            return false;
        }
        tab.sleeping = true;
        tab.lifecycle = TabLifecycle::Discarded;
        true
    }

    /// Despierta una pestaña descartada y la deja congelada/lista con marca reciente.
    pub fn wake_tab(&mut self, id: &str, now: u64) -> bool {
        let active = self.active_tab.as_deref() == Some(id);
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        if tab.lifecycle != TabLifecycle::Discarded && !tab.sleeping {
            return false;
        }
        tab.sleeping = false;
        tab.lifecycle = if active {
            TabLifecycle::Active
        } else {
            TabLifecycle::Frozen
        };
        tab.last_active_unix = now;
        true
    }

    /// Descarta todas las pestañas elegibles no activas que superaron el umbral de
    /// inactividad (respeta fijadas, audio activo y formularios sin enviar).
    pub fn sleep_inactive(&mut self, now: u64) -> Vec<String> {
        let active = self.active_tab.clone();
        let threshold = self.sleep_after_secs;
        let mut slept = Vec::new();
        for tab in &mut self.tabs {
            if !is_discard_eligible(tab, active.as_deref()) {
                continue;
            }
            if now.saturating_sub(tab.last_active_unix) >= threshold {
                tab.sleeping = true;
                tab.lifecycle = TabLifecycle::Discarded;
                slept.push(tab.id.clone());
            }
        }
        slept
    }

    /// Hace cumplir el límite `max_live_tabs` descartando las pestañas inactivas más
    /// antiguas (LRU) que no estén fijadas, ni reproduciendo audio, ni con formularios sucios.
    pub fn enforce_live_tab_limit(&mut self) -> Vec<String> {
        let limit = self.max_live_tabs.max(1);
        let active = self.active_tab.clone();
        let mut evicted = Vec::new();
        loop {
            let live_count = self
                .tabs
                .iter()
                .filter(|t| t.lifecycle != TabLifecycle::Discarded && t.url != NEW_TAB_URL)
                .count();
            if live_count <= limit {
                break;
            }
            let oldest_idx = self
                .tabs
                .iter()
                .enumerate()
                .filter(|(_, t)| is_discard_eligible(t, active.as_deref()))
                .min_by_key(|(_, t)| t.last_active_unix)
                .map(|(i, _)| i);
            let Some(idx) = oldest_idx else {
                break;
            };
            let tab = &mut self.tabs[idx];
            tab.sleeping = true;
            tab.lifecycle = TabLifecycle::Discarded;
            evicted.push(tab.id.clone());
        }
        evicted
    }

    /// Bajo presión de RAM (p. ej. > 185 MB con YouTube activo), descarta la pestaña
    /// inactiva elegible más antigua para acercar el consumo total a ≤ 200 MB.
    pub fn enforce_ram_pressure_discard(&mut self) -> Vec<String> {
        let active = self.active_tab.clone();
        let oldest_idx = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| is_discard_eligible(t, active.as_deref()))
            .min_by_key(|(_, t)| t.last_active_unix)
            .map(|(i, _)| i);
        let Some(idx) = oldest_idx else {
            return Vec::new();
        };
        let tab = &mut self.tabs[idx];
        tab.sleeping = true;
        tab.lifecycle = TabLifecycle::Discarded;
        vec![tab.id.clone()]
    }

    /// Devuelve `(vivas, congeladas, descartadas)` sobre todas las pestañas.
    pub fn lifecycle_counts(&self) -> (usize, usize, usize) {
        let mut live = 0;
        let mut frozen = 0;
        let mut discarded = 0;
        for t in &self.tabs {
            match t.lifecycle {
                TabLifecycle::Active => {
                    if t.url != NEW_TAB_URL {
                        live += 1;
                    }
                }
                TabLifecycle::Frozen => {
                    if t.url != NEW_TAB_URL {
                        live += 1;
                        frozen += 1;
                    }
                }
                TabLifecycle::Discarded => discarded += 1,
            }
        }
        (live, frozen, discarded)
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

/// Parsea un timestamp de YouTube (`"90"`, `"1m30s"`, `"1h2m3s"`) a segundos.
fn parse_yt_seconds(raw: &str) -> Option<u64> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if let Ok(secs) = s.trim_end_matches('s').parse::<u64>() {
        return Some(secs);
    }
    let mut total = 0u64;
    let mut num = 0u64;
    let mut saw_unit = false;
    for ch in s.chars() {
        if let Some(d) = ch.to_digit(10) {
            num = num.saturating_mul(10).saturating_add(u64::from(d));
        } else {
            match ch {
                'h' => {
                    total = total.saturating_add(num.saturating_mul(3600));
                    saw_unit = true;
                }
                'm' => {
                    total = total.saturating_add(num.saturating_mul(60));
                    saw_unit = true;
                }
                's' => {
                    total = total.saturating_add(num);
                    saw_unit = true;
                }
                _ => return None,
            }
            num = 0;
        }
    }
    if saw_unit {
        Some(total.saturating_add(num))
    } else {
        None
    }
}

fn valid_yt_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 20
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Extrae `(video_id, start_secs)` de URLs de YouTube (`watch?v=`, `youtu.be/`, `embed/`).
pub fn extract_youtube_video_id(url: &str) -> Option<(String, Option<u64>)> {
    let (_, rest) = url.split_once("://")?;
    let (authority, path_and_query) = match rest.split_once('/') {
        Some((a, pq)) => (a, pq),
        None => return None,
    };
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let (path, query) = match path_and_query.split_once('?') {
        Some((p, q)) => (p, q.split('#').next().unwrap_or("")),
        None => (path_and_query.split('#').next().unwrap_or(""), ""),
    };

    let mut start_secs = None;
    let mut query_v = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "v" && valid_yt_id(v) {
                query_v = Some(v.to_string());
            } else if k == "t" || k == "start" {
                start_secs = parse_yt_seconds(v);
            }
        }
    }

    if host == "youtu.be" {
        let id = path.split('/').next().unwrap_or("");
        return valid_yt_id(id).then(|| (id.to_string(), start_secs));
    }
    if host.ends_with("youtube.com") || host.ends_with("youtube-nocookie.com") {
        if path == "watch" {
            return query_v.map(|id| (id, start_secs));
        }
        if let Some(id) = path.strip_prefix("embed/") {
            let id = id.split('/').next().unwrap_or("");
            return valid_yt_id(id).then(|| (id.to_string(), start_secs));
        }
        if let Some(id) = path.strip_prefix("shorts/") {
            let id = id.split('/').next().unwrap_or("");
            return valid_yt_id(id).then(|| (id.to_string(), start_secs));
        }
    }
    None
}

/// Indica si la URL actual está usando el reproductor aislado **Modo Cine 200M**.
pub fn is_youtube_cine_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("youtube-nocookie.com/embed/")
}

/// Alterna entre la página completa de YouTube y **Modo Cine 200M** (embed aislado
/// sin SPA Polymer ni barras laterales, preservando calidad máxima y timestamp).
pub fn toggle_youtube_cine_url(url: &str) -> Option<String> {
    let (id, start) = extract_youtube_video_id(url)?;
    if is_youtube_cine_url(url) {
        let mut watch = format!("https://www.youtube.com/watch?v={id}");
        if let Some(secs) = start.filter(|&s| s > 0) {
            watch.push_str(&format!("&t={secs}s"));
        }
        Some(watch)
    } else {
        let mut embed = format!(
            "https://www.youtube-nocookie.com/embed/{id}?autoplay=1&rel=0&modestbranding=1"
        );
        if let Some(secs) = start.filter(|&s| s > 0) {
            embed.push_str(&format!("&start={secs}"));
        }
        Some(embed)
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

    #[test]
    fn ciclo_vida_3_estados_lazy_lru_y_excepciones() {
        let mut st = AppState::new();
        st.max_live_tabs = 2;
        st.sleep_after_secs = 120;

        let t1 = st.new_tab("https://uno.test", 10);
        assert_eq!(st.tab(&t1.id).unwrap().lifecycle, TabLifecycle::Active);

        // Lazy tab: arranca descartada (0 MB) y no roba el foco.
        let bg = st.new_background_tab("https://lazy.test", 11);
        assert_eq!(st.tab(&bg.id).unwrap().lifecycle, TabLifecycle::Discarded);
        assert!(st.tab(&bg.id).unwrap().sleeping);
        assert_eq!(st.active_tab_id(), Some(t1.id.as_str()));

        // Abrir t2 congela t1.
        let t2 = st.new_tab("https://dos.test", 20);
        assert_eq!(st.tab(&t1.id).unwrap().lifecycle, TabLifecycle::Frozen);
        assert_eq!(st.tab(&t2.id).unwrap().lifecycle, TabLifecycle::Active);

        // Abrir t3 supera max_live_tabs=2 -> descarta t1 (LRU).
        let t3 = st.new_tab("https://tres.test", 30);
        let evicted = st.enforce_live_tab_limit();
        assert_eq!(evicted, vec![t1.id.clone()]);
        assert_eq!(st.tab(&t1.id).unwrap().lifecycle, TabLifecycle::Discarded);
        assert_eq!(st.tab(&t3.id).unwrap().lifecycle, TabLifecycle::Active);

        // Protecciones obligatorias: pinned, audio y form sucio nunca se descartan.
        st.toggle_pin(&t2.id);
        let t4 = st.new_tab("https://cuatro.test", 40);
        st.set_tab_audio(&t3.id, true);
        let t5 = st.new_tab("https://cinco.test", 50);
        st.set_tab_unsaved_form(&t4.id, true);
        let slept = st.sleep_inactive(500);
        assert!(slept.is_empty(), "fijada/audio/form no deben descartarse: {slept:?}");
        assert_eq!(st.active_tab_id(), Some(t5.id.as_str()));
    }

    #[test]
    fn youtube_cine_200m_extrae_y_alterna_urls() {
        let watch = "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=1m30s";
        let (id, t) = extract_youtube_video_id(watch).expect("watch");
        assert_eq!(id, "dQw4w9WgXcQ");
        assert_eq!(t, Some(90));
        assert!(!is_youtube_cine_url(watch));

        let cine = toggle_youtube_cine_url(watch).expect("toggle to cine");
        assert_eq!(
            cine,
            "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ?autoplay=1&rel=0&modestbranding=1&start=90"
        );
        assert!(is_youtube_cine_url(&cine));

        let back = toggle_youtube_cine_url(&cine).expect("toggle back");
        assert_eq!(back, "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=90s");

        let short = "https://youtu.be/abcDEF12345?t=42";
        assert_eq!(
            extract_youtube_video_id(short),
            Some(("abcDEF12345".to_string(), Some(42)))
        );
        assert!(extract_youtube_video_id("https://github.com/rust-lang").is_none());
    }
}
