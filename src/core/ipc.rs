//! Contrato IPC entre la Chrome UI (HTML/JS) y el núcleo en Rust (Fases 1–5).
//!
//! - UI -> Rust: [`UiMessage`] (JSON con `"type"`).
//! - Rust -> UI: [`CoreEvent`] (JSON con `"event"`), enviado con
//!   `window.__millmRecv(json)` mediante `WebView::evaluate_script`.

use serde::{Deserialize, Serialize};

use crate::ai_client::{AiChatResult, AiChatTurn};
use crate::core::app_state::{AppState, TabView, NEW_TAB_URL};
use crate::core::console::{Console, LogEntry};
use crate::modules::manager::{ModuleView, WidgetView};
use crate::sandbox::{SandboxRunReport, WasmModuleView};
use crate::storage::backup::BackupSummary;
use crate::storage::migration::DetectedBrowser;
use crate::telemetry::{FeedbackLink, TelemetryStatus};
use crate::vault::{QuickAiStatusView, VaultStatusView};

fn default_true() -> bool {
    true
}

fn default_false() -> bool {
    false
}

/// Mensajes que la interfaz del Chrome envía al núcleo.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiMessage {
    GetState,
    Ping,
    GetProxyInfo,
    /// Sincroniza el rectángulo disponible para el WebView de contenido hijo.
    SetLayout {
        top: f64,
        bottom: f64,
        content_visible: bool,
    },
    // --- Pestañas y navegación (Fase 1) ---
    NewTab {
        #[serde(default)]
        url: Option<String>,
    },
    NewBackgroundTab {
        url: String,
    },
    CloseTab {
        tab_id: String,
    },
    ActivateTab {
        tab_id: String,
    },
    TogglePinTab {
        tab_id: String,
    },
    SetMaxLiveTabs {
        limit: usize,
    },
    TrimMemoryNow,
    ToggleYoutubeCine,
    ClosePanel,
    Navigate {
        url: String,
    },
    Back,
    Forward,
    Reload,
    SleepTab {
        tab_id: String,
    },
    WakeTab {
        tab_id: String,
    },
    TogglePrivate,
    SetSleepTimeout {
        seconds: u64,
    },
    SetSearchEngine {
        engine: String,
    },
    ReopenClosedTab,
    ZoomTab {
        direction: String,
    },
    FindInPage {
        query: String,
        #[serde(default)]
        backwards: bool,
    },
    Log {
        message: String,
    },
    // --- Historial, marcadores y descargas (SQLite) ---
    GetHistory,
    ClearHistory,
    ListDownloads,
    ListBookmarks,
    ToggleBookmark {
        url: String,
        #[serde(default)]
        title: String,
    },
    RemoveBookmark {
        url: String,
    },
    // --- Rendimiento GPU / Red QUIC / Escudo ---
    GetPerfSettings,
    SetPerfSettings {
        gpu_mode: String,
        network_mode: String,
        builtin_shield: bool,
        #[serde(default = "default_false")]
        youtube_h264: bool,
        #[serde(default = "default_true")]
        youtube_lite: bool,
        #[serde(default)]
        max_live_tabs: Option<usize>,
    },
    // --- Módulos (Fase 3) ---
    ListModules,
    InstallModule {
        manifest_json: String,
    },
    InstallAndActivateModule {
        manifest_json: String,
    },
    SetModuleEnabled {
        module_id: String,
        enabled: bool,
    },
    PromoteModule {
        module_id: String,
    },
    RollbackModule {
        module_id: String,
    },
    RemoveModule {
        module_id: String,
    },
    GetPromptGuide,
    // --- Bóveda cifrada (Fase 4) ---
    VaultStatus,
    VaultUnlock {
        passphrase: String,
    },
    VaultLock,
    VaultSaveProfile {
        id: String,
        provider: String,
        endpoint: String,
        model: String,
        #[serde(default)]
        api_key: Option<String>,
    },
    VaultDeleteProfile {
        id: String,
    },
    // --- Generador de módulos con IA + Copiloto Multi-IA & Lienzo Vivo ---
    AiGenerateModule {
        #[serde(default)]
        profile_id: Option<String>,
        #[serde(default)]
        quick_provider: Option<String>,
        #[serde(default)]
        endpoint: Option<String>,
        #[serde(default)]
        model: Option<String>,
        prompt: String,
    },
    QuickAiGet,
    QuickAiSave {
        provider: String,
        #[serde(default)]
        endpoint: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        api_key: Option<String>,
    },
    QuickAiSetActive {
        provider: String,
    },
    QuickAiClearKey {
        provider: String,
    },
    AiChatSend {
        #[serde(default)]
        provider: Option<String>,
        #[serde(default)]
        profile_id: Option<String>,
        history: Vec<AiChatTurn>,
        #[serde(default)]
        include_page: bool,
    },
    CanvasGet,
    CanvasSave {
        canvas_json: String,
    },
    CanvasReset,
    // --- Backup cifrado del perfil (Fase 4) y Migración de datos/cookies (Fase 2.1) ---
    BackupExport {
        path: String,
        passphrase: String,
        #[serde(default)]
        include_cookies: bool,
    },
    BackupImport {
        path: String,
        passphrase: String,
    },
    DetectBrowsers,
    ImportFromBrowser {
        browser_id: String,
        #[serde(default = "default_true")]
        bookmarks: bool,
        #[serde(default = "default_true")]
        history: bool,
        #[serde(default)]
        cookies: bool,
    },
    ImportCookiesFile {
        path: String,
        #[serde(default)]
        passphrase: Option<String>,
    },
    ExportCookiesEncrypted {
        path: String,
        passphrase: String,
    },
    PickFile {
        target_id: String,
        mode: String,
        title: String,
        #[serde(default)]
        default_name: Option<String>,
        #[serde(default)]
        filters: Vec<(String, Vec<String>)>,
    },
    // --- Sandbox WASM + Watchdog (Fase 5) ---
    WasmList,
    WasmRegister {
        module_id: String,
        /// Código `.wat` en texto o `.wasm` en Base64 (`is_base64: true`).
        source: String,
        #[serde(default)]
        is_base64: bool,
    },
    WasmRun {
        module_id: String,
        #[serde(default)]
        max_fuel: Option<u64>,
        #[serde(default)]
        max_memory_mb: Option<u32>,
        #[serde(default)]
        timeout_ms: Option<u64>,
    },
    WasmPromote {
        module_id: String,
    },
    WasmRemove {
        module_id: String,
    },
    // --- Telemetría opt-in y feedback (Fase 5) ---
    TelemetryGet,
    TelemetrySet {
        enabled: bool,
    },
    SuggestFeature {
        #[serde(default)]
        title: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        open_tab: bool,
    },
    OpenCrashReport,
}

/// Acciones que el shell (WebViews de contenido) ejecuta sobre la pestaña activa.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ShellAction {
    Back,
    Forward,
    Reload,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoryItemView {
    pub url: String,
    pub title: String,
    pub visited_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DownloadItemView {
    pub id: i64,
    pub url: String,
    pub file_path: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BookmarkItemView {
    pub url: String,
    pub title: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PerfSettingsView {
    pub gpu_mode: String,
    pub network_mode: String,
    pub builtin_shield: bool,
    pub youtube_h264: bool,
    pub youtube_lite: bool,
    pub max_live_tabs: usize,
    pub restart_needed: bool,
}

/// Eventos que el núcleo envía a la interfaz del Chrome.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum CoreEvent {
    StateSnapshot {
        tabs: Vec<TabView>,
        active_tab: Option<String>,
        private_mode: bool,
        safe_mode: bool,
        sleep_after_secs: u64,
        max_live_tabs: usize,
        search_engine: String,
    },
    MemoryStats {
        total_ram_mb: f64,
        process_count: usize,
        live_tabs: usize,
        frozen_tabs: usize,
        discarded_tabs: usize,
        blocked_requests: u64,
    },
    Navigate {
        tab_id: String,
        url: String,
    },
    ShellAction {
        tab_id: Option<String>,
        action: ShellAction,
    },
    Log {
        entry: LogEntry,
    },
    Logs {
        entries: Vec<LogEntry>,
    },
    Pong {
        version: String,
    },
    ProxyInfo {
        address: String,
        rules: usize,
    },
    HistoryList {
        items: Vec<HistoryItemView>,
    },
    DownloadsList {
        items: Vec<DownloadItemView>,
    },
    BookmarksList {
        items: Vec<BookmarkItemView>,
    },
    PerfSettings {
        settings: PerfSettingsView,
    },
    ZoomChanged {
        percent: u32,
    },
    ModulesSnapshot {
        modules: Vec<ModuleView>,
    },
    UiWidgets {
        widgets: Vec<WidgetView>,
    },
    ModuleError {
        message: String,
    },
    PromptGuide {
        text: String,
    },
    VaultStatus {
        status: VaultStatusView,
    },
    VaultError {
        message: String,
    },
    AiGenerateStatus {
        ok: bool,
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        manifest_json: Option<String>,
    },
    QuickAiStatus {
        status: Box<QuickAiStatusView>,
    },
    AiChatResponse {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        result: Option<Box<AiChatResult>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    CanvasState {
        canvas_json: Option<String>,
    },
    BackupStatus {
        ok: bool,
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        summary: Option<Box<BackupSummary>>,
    },
    OpenPanel {
        panel: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        tab: Option<String>,
    },
    DetectedBrowsers {
        browsers: Vec<DetectedBrowser>,
    },
    MigrationStatus {
        ok: bool,
        message: String,
        bookmarks: usize,
        history: usize,
        cookies: usize,
    },
    WasmSnapshot {
        modules: Vec<WasmModuleView>,
    },
    WasmRunReport {
        report: Box<SandboxRunReport>,
    },
    WasmError {
        message: String,
    },
    TelemetryStatus {
        status: Box<TelemetryStatus>,
    },
    FeedbackReady {
        link: Box<FeedbackLink>,
    },
    FilePicked {
        target_id: String,
        path: String,
    },
    Error {
        message: String,
    },
}

pub struct DispatchContext<'a> {
    pub safe_mode: bool,
    pub version: &'a str,
    pub now: u64,
    /// Dirección del proxy local (`None` si no se pudo iniciar).
    pub proxy_addr: Option<&'a str>,
    /// Cantidad de reglas `net_rules` activas.
    pub proxy_rules: usize,
}

pub fn parse(raw: &str) -> Result<UiMessage, serde_json::Error> {
    serde_json::from_str(raw)
}

pub fn snapshot_event(state: &AppState, safe_mode: bool) -> CoreEvent {
    CoreEvent::StateSnapshot {
        tabs: state.snapshot(),
        active_tab: state.active_tab_id().map(str::to_string),
        private_mode: state.private_mode(),
        safe_mode,
        sleep_after_secs: state.sleep_after_secs,
        max_live_tabs: state.max_live_tabs,
        search_engine: state.search_engine().to_string(),
    }
}

fn search_url_for_engine(query: &str, engine: &str) -> String {
    let encoded = encode_query(query);
    match crate::core::app_state::normalize_search_engine(engine) {
        "duckduckgo" => format!("https://duckduckgo.com/?q={encoded}"),
        "bing" => format!("https://www.bing.com/search?q={encoded}"),
        "youtube" => format!("https://www.youtube.com/results?search_query={encoded}"),
        "github" => format!("https://github.com/search?q={encoded}"),
        "wikipedia" => format!("https://es.wikipedia.org/w/index.php?search={encoded}"),
        _ => format!("https://www.google.com/search?q={encoded}"),
    }
}

fn bang_engine(token: &str) -> Option<&'static str> {
    match token.to_ascii_lowercase().as_str() {
        "!g" | "!google" => Some("google"),
        "!yt" | "!youtube" => Some("youtube"),
        "!ddg" | "!duck" => Some("duckduckgo"),
        "!gh" | "!github" => Some("github"),
        "!w" | "!wiki" => Some("wikipedia"),
        "!b" | "!bing" => Some("bing"),
        _ => None,
    }
}

/// Normaliza lo escrito en la barra unificada usando Google por defecto.
pub fn normalize_navigation(raw: &str) -> Option<String> {
    normalize_navigation_with_engine(raw, crate::core::app_state::DEFAULT_SEARCH_ENGINE)
}

fn is_local_or_lan_host(host: &str) -> bool {
    if host == "[::1]" || host.starts_with("[::1]:") {
        return true;
    }
    let bare = host.split(':').next().unwrap_or(host);
    if bare.eq_ignore_ascii_case("localhost")
        || bare == "127.0.0.1"
        || bare == "0.0.0.0"
        || bare.starts_with("192.168.")
        || bare.starts_with("10.")
    {
        return true;
    }
    bare.strip_prefix("172.")
        .and_then(|rest| rest.split('.').next())
        .and_then(|octet| octet.parse::<u8>().ok())
        .is_some_and(|octet| (16..=31).contains(&octet))
}

/// Normaliza lo escrito en la barra unificada:
/// - URL con esquema -> tal cual;
/// - `localhost` / `127.0.0.1` / `0.0.0.0` / `[::1]` / IP LAN -> `http://`;
/// - dominio con punto -> `https://`;
/// - cualquier otra cosa -> búsqueda en el motor elegido (`google` por defecto).
pub fn normalize_navigation_with_engine(raw: &str, engine: &str) -> Option<String> {
    let input = raw.trim();
    if input.is_empty() {
        return None;
    }
    if input.starts_with("millm://") || input.starts_with("about:") {
        return Some(input.to_string());
    }
    if let Some(target_url) = input
        .strip_prefix('!')
        .and_then(|s| s.split_once(char::is_whitespace))
        .and_then(|(tok, rest)| {
            let q = rest.trim();
            (!q.is_empty())
                .then(|| bang_engine(&format!("!{tok}")))
                .flatten()
                .map(|eng| search_url_for_engine(q, eng))
        })
    {
        return Some(target_url);
    }
    if let Some((scheme, _)) = input.split_once("://") {
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            return Some(input.to_string());
        }
        return Some(search_url_for_engine(input, engine));
    }
    if input.contains(char::is_whitespace) {
        return Some(search_url_for_engine(input, engine));
    }
    let host = input.split('/').next().unwrap_or(input);
    if is_local_or_lan_host(host) {
        return Some(format!("http://{input}"));
    }
    if host.contains('.') && !host.starts_with('.') && !host.ends_with('.') {
        return Some(format!("https://{input}"));
    }
    Some(search_url_for_engine(input, engine))
}

fn encode_query(input: &str) -> String {
    let mut out = String::new();
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Procesa mensajes del Core Shell (sin tocar ventanas ni red).
pub fn dispatch(
    msg: UiMessage,
    state: &mut AppState,
    console: &mut Console,
    ctx: DispatchContext<'_>,
) -> Vec<CoreEvent> {
    let mut events = Vec::new();
    match msg {
        UiMessage::GetState => {
            let entries = console.entries();
            if !entries.is_empty() {
                events.push(CoreEvent::Logs { entries });
            }
            events.push(snapshot_event(state, ctx.safe_mode));
        }
        UiMessage::Ping => events.push(CoreEvent::Pong {
            version: ctx.version.to_string(),
        }),
        UiMessage::GetProxyInfo => events.push(CoreEvent::ProxyInfo {
            address: ctx.proxy_addr.unwrap_or("desactivado").to_string(),
            rules: ctx.proxy_rules,
        }),
        UiMessage::NewTab { url } => {
            let requested = url.unwrap_or_default();
            let target = if requested.trim().is_empty() || requested.trim() == NEW_TAB_URL {
                NEW_TAB_URL.to_string()
            } else {
                normalize_navigation_with_engine(&requested, state.search_engine())
                    .unwrap_or_else(|| NEW_TAB_URL.to_string())
            };
            let tab = state.new_tab(target.clone(), ctx.now);
            let entry = console.info(format!("Nueva pestaña {} -> {}", tab.id, target), ctx.now);
            events.push(CoreEvent::Log { entry });
            events.push(CoreEvent::Navigate {
                tab_id: tab.id.clone(),
                url: target,
            });
            events.push(snapshot_event(state, ctx.safe_mode));
        }
        UiMessage::CloseTab { tab_id } => {
            if state.close_tab(&tab_id, ctx.now) {
                let entry = console.info(format!("Pestaña cerrada: {tab_id}"), ctx.now);
                events.push(CoreEvent::Log { entry });
                events.push(snapshot_event(state, ctx.safe_mode));
            } else {
                events.push(CoreEvent::Error {
                    message: format!("No existe la pestaña {tab_id}"),
                });
            }
        }
        UiMessage::ActivateTab { tab_id } => {
            if state.activate(&tab_id, ctx.now) {
                events.push(snapshot_event(state, ctx.safe_mode));
            } else {
                events.push(CoreEvent::Error {
                    message: format!("No existe la pestaña {tab_id}"),
                });
            }
        }
        UiMessage::TogglePinTab { tab_id } => {
            if let Some(pinned) = state.toggle_pin(&tab_id) {
                let entry = console.info(
                    format!(
                        "Pestaña {tab_id} {}",
                        if pinned { "fijada (protegida contra descarte)." } else { "desfijada." }
                    ),
                    ctx.now,
                );
                events.push(CoreEvent::Log { entry });
                events.push(snapshot_event(state, ctx.safe_mode));
            } else {
                events.push(CoreEvent::Error {
                    message: format!("No existe la pestaña {tab_id}"),
                });
            }
        }
        UiMessage::SetMaxLiveTabs { limit } => {
            let clamped = limit.clamp(1, 12);
            state.max_live_tabs = clamped;
            let entry = console.info(
                format!("Límite de pestañas vivas en RAM: {clamped}."),
                ctx.now,
            );
            events.push(CoreEvent::Log { entry });
            events.push(snapshot_event(state, ctx.safe_mode));
        }
        UiMessage::Navigate { url } => {
            let Some(tab_id) = state.active_tab_id().map(str::to_string) else {
                events.push(CoreEvent::Error {
                    message: "No hay pestaña activa".to_string(),
                });
                return events;
            };
            let Some(target) = normalize_navigation_with_engine(&url, state.search_engine())
            else {
                events.push(CoreEvent::Error {
                    message: "La URL está vacía".to_string(),
                });
                return events;
            };
            state.set_url(&tab_id, &target, None);
            let entry = console.info(format!("Navegar {tab_id} -> {target}"), ctx.now);
            events.push(CoreEvent::Log { entry });
            events.push(CoreEvent::Navigate {
                tab_id,
                url: target,
            });
            events.push(snapshot_event(state, ctx.safe_mode));
        }
        UiMessage::Back => events.push(CoreEvent::ShellAction {
            tab_id: state.active_tab_id().map(str::to_string),
            action: ShellAction::Back,
        }),
        UiMessage::Forward => events.push(CoreEvent::ShellAction {
            tab_id: state.active_tab_id().map(str::to_string),
            action: ShellAction::Forward,
        }),
        UiMessage::Reload => events.push(CoreEvent::ShellAction {
            tab_id: state.active_tab_id().map(str::to_string),
            action: ShellAction::Reload,
        }),
        UiMessage::SleepTab { tab_id } => {
            if state.sleep_tab(&tab_id) {
                let entry =
                    console.info(format!("Pestaña dormida: {tab_id} (Tab Sleeping)"), ctx.now);
                events.push(CoreEvent::Log { entry });
                events.push(snapshot_event(state, ctx.safe_mode));
            } else {
                events.push(CoreEvent::Error {
                    message: format!("No se puede dormir la pestaña {tab_id}"),
                });
            }
        }
        UiMessage::WakeTab { tab_id } => {
            if state.wake_tab(&tab_id, ctx.now) {
                let entry = console.info(format!("Pestaña despierta: {tab_id}"), ctx.now);
                events.push(CoreEvent::Log { entry });
                events.push(snapshot_event(state, ctx.safe_mode));
            } else {
                events.push(CoreEvent::Error {
                    message: format!("La pestaña {tab_id} no estaba dormida"),
                });
            }
        }
        UiMessage::TogglePrivate => {
            let on = state.toggle_private();
            let entry = console.info(
                format!(
                    "Modo privado: {}",
                    if on { "activado" } else { "desactivado" }
                ),
                ctx.now,
            );
            events.push(CoreEvent::Log { entry });
            events.push(snapshot_event(state, ctx.safe_mode));
        }
        UiMessage::SetSleepTimeout { seconds } => {
            let clamped = seconds.clamp(30, 7_200);
            state.sleep_after_secs = clamped;
            let entry = console.info(
                format!("Tab Sleeping configurado en {clamped} segundos."),
                ctx.now,
            );
            events.push(CoreEvent::Log { entry });
            events.push(snapshot_event(state, ctx.safe_mode));
        }
        UiMessage::SetSearchEngine { engine } => {
            let norm = state.set_search_engine(&engine);
            let entry = console.info(
                format!("Buscador predeterminado: {norm}"),
                ctx.now,
            );
            events.push(CoreEvent::Log { entry });
            events.push(snapshot_event(state, ctx.safe_mode));
        }
        UiMessage::ReopenClosedTab => {
            if let Some(tab) = state.reopen_last_closed(ctx.now) {
                let entry = console.info(
                    format!("Pestaña reabierta: {} -> {}", tab.id, tab.url),
                    ctx.now,
                );
                events.push(CoreEvent::Log { entry });
                events.push(CoreEvent::Navigate {
                    tab_id: tab.id.clone(),
                    url: tab.url,
                });
                events.push(snapshot_event(state, ctx.safe_mode));
            } else {
                events.push(CoreEvent::Error {
                    message: "No hay pestañas cerradas recientes para reabrir.".to_string(),
                });
            }
        }
        UiMessage::Log { message } => {
            let entry = console.info(message, ctx.now);
            events.push(CoreEvent::Log { entry });
        }
        // Mensajes interceptados directamente por el shell (módulos, bóveda, IA, backup, WASM, telemetría, layout).
        _ => {
            events.push(CoreEvent::Error {
                message: "Subsistema no conectado en este contexto.".to_string(),
            });
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::app_state::AppState;
    use crate::core::console::Console;

    fn ctx(now: u64) -> DispatchContext<'static> {
        DispatchContext {
            safe_mode: false,
            version: "0.1.0",
            now,
            proxy_addr: Some("127.0.0.1:12345"),
            proxy_rules: 3,
        }
    }

    #[test]
    fn get_proxy_info_devuelve_direccion_y_reglas() {
        let mut state = AppState::new();
        let mut console = Console::new();
        let events = dispatch(UiMessage::GetProxyInfo, &mut state, &mut console, ctx(1));
        assert_eq!(
            events,
            vec![CoreEvent::ProxyInfo {
                address: "127.0.0.1:12345".to_string(),
                rules: 3
            }]
        );
    }

    #[test]
    fn parsea_mensajes_json() {
        let m = parse(r#"{"type":"new_tab","url":"example.com"}"#).expect("json");
        assert_eq!(
            m,
            UiMessage::NewTab {
                url: Some("example.com".to_string())
            }
        );
        let m = parse(r#"{"type":"new_tab"}"#).expect("json");
        assert_eq!(m, UiMessage::NewTab { url: None });
        let m = parse(r#"{"type":"get_state"}"#).expect("json");
        assert_eq!(m, UiMessage::GetState);
        let m = parse(r#"{"type":"set_layout","top":88.0,"bottom":26.0,"content_visible":true}"#)
            .expect("layout");
        assert_eq!(
            m,
            UiMessage::SetLayout {
                top: 88.0,
                bottom: 26.0,
                content_visible: true
            }
        );
    }

    #[test]
    fn normaliza_urls_y_busquedas() {
        assert_eq!(
            normalize_navigation("https://example.com/a").as_deref(),
            Some("https://example.com/a")
        );
        assert_eq!(
            normalize_navigation("example.com").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            normalize_navigation("localhost:7860").as_deref(),
            Some("http://localhost:7860")
        );
        assert_eq!(
            normalize_navigation("modelos de lenguaje").as_deref(),
            Some("https://www.google.com/search?q=modelos+de+lenguaje")
        );
        assert_eq!(
            normalize_navigation_with_engine("youtube", "google").as_deref(),
            Some("https://www.google.com/search?q=youtube")
        );
        assert_eq!(
            normalize_navigation_with_engine("rust", "duckduckgo").as_deref(),
            Some("https://duckduckgo.com/?q=rust")
        );
        assert_eq!(
            normalize_navigation_with_engine("rust", "bing").as_deref(),
            Some("https://www.bing.com/search?q=rust")
        );
        assert_eq!(
            normalize_navigation_with_engine("lofi", "youtube").as_deref(),
            Some("https://www.youtube.com/results?search_query=lofi")
        );
        assert_eq!(
            normalize_navigation_with_engine("tokio", "github").as_deref(),
            Some("https://github.com/search?q=tokio")
        );
        assert_eq!(
            normalize_navigation_with_engine("!yt rust tutorial", "google").as_deref(),
            Some("https://www.youtube.com/results?search_query=rust+tutorial")
        );
        assert_eq!(
            normalize_navigation_with_engine("!gh wry webview", "google").as_deref(),
            Some("https://github.com/search?q=wry+webview")
        );
        assert_eq!(
            normalize_navigation("millm://newtab").as_deref(),
            Some("millm://newtab")
        );
        assert_eq!(
            normalize_navigation("ftp://example.com").as_deref(),
            Some("https://www.google.com/search?q=ftp%3A%2F%2Fexample.com")
        );
        assert_eq!(
            normalize_navigation("javascript://alert(1)").as_deref(),
            Some("https://www.google.com/search?q=javascript%3A%2F%2Falert%281%29")
        );
        assert_eq!(
            normalize_navigation("file:///etc/passwd").as_deref(),
            Some("https://www.google.com/search?q=file%3A%2F%2F%2Fetc%2Fpasswd")
        );
        assert_eq!(normalize_navigation("   "), None);
    }

    #[test]
    fn new_tab_y_navigate_emiten_eventos() {
        let mut state = AppState::new();
        let mut console = Console::new();
        let events = dispatch(
            UiMessage::NewTab { url: None },
            &mut state,
            &mut console,
            ctx(10),
        );
        assert!(events
            .iter()
            .any(|e| matches!(e, CoreEvent::Navigate { .. })));
        assert_eq!(state.tabs().len(), 1);

        let events = dispatch(
            UiMessage::Navigate {
                url: "hola mundo".to_string(),
            },
            &mut state,
            &mut console,
            ctx(11),
        );
        let nav = events.iter().find_map(|e| match e {
            CoreEvent::Navigate { url, .. } => Some(url.clone()),
            _ => None,
        });
        assert_eq!(
            nav.as_deref(),
            Some("https://www.google.com/search?q=hola+mundo")
        );
    }

    #[test]
    fn cerrar_pestana_inexistente_da_error() {
        let mut state = AppState::new();
        let mut console = Console::new();
        let events = dispatch(
            UiMessage::CloseTab {
                tab_id: "nope".to_string(),
            },
            &mut state,
            &mut console,
            ctx(1),
        );
        assert!(matches!(events.first(), Some(CoreEvent::Error { .. })));
    }

    #[test]
    fn normalize_navigation_maneja_urls_locales_lan_y_https() {
        assert_eq!(
            normalize_navigation("https://127.0.0.1:8000").as_deref(),
            Some("https://127.0.0.1:8000")
        );
        assert_eq!(
            normalize_navigation("127.0.0.1:8000").as_deref(),
            Some("http://127.0.0.1:8000")
        );
        assert_eq!(
            normalize_navigation("192.168.1.50:8000").as_deref(),
            Some("http://192.168.1.50:8000")
        );
        assert_eq!(
            normalize_navigation("localhost:8000").as_deref(),
            Some("http://localhost:8000")
        );
        assert_eq!(
            normalize_navigation("10.0.0.5:8000").as_deref(),
            Some("http://10.0.0.5:8000")
        );
        assert_eq!(
            normalize_navigation("172.16.0.10:8000").as_deref(),
            Some("http://172.16.0.10:8000")
        );
        assert_eq!(
            normalize_navigation("[::1]:8000").as_deref(),
            Some("http://[::1]:8000")
        );
    }

    #[test]
    fn back_devuelve_shell_action() {
        let mut state = AppState::new();
        let mut console = Console::new();
        state.new_tab("https://example.com", 1);
        let events = dispatch(UiMessage::Back, &mut state, &mut console, ctx(2));
        assert_eq!(
            events,
            vec![CoreEvent::ShellAction {
                tab_id: Some("tab-1".to_string()),
                action: ShellAction::Back
            }]
        );
    }
}
