//! Ventana principal Multi-WebView de MiLLM Browser (Fases 1–5).
//!
//! Arquitectura:
//! - Ventana nativa `tao` + `WebViewHost` multiplataforma:
//!   - Windows/macOS: `WebViewBuilder::build_as_child(&window)` con `wry::Rect`.
//!   - Linux (X11 + Wayland): `gtk::Fixed` dentro de `window.default_vbox()` + `build_gtk(&fixed)`.
//! - Un WebView base para la Chrome UI (`ui/chrome.html`) + un WebView hijo por
//!   pestaña activa con contenido web (`http://`, `https://`, `file://`, `about:`).
//! - Tab Sleeping real (`ControlFlow::WaitUntil` + `StartCause::ResumeTimeReached`):
//!   destruye los WebViews de pestañas inactivas para liberar RAM en PCs de 2–4 GB
//!   y los recrea al despertar/activar.
//! - SDK `window.MiLLM` (`ui/sdk.js`) + `dom_script` inyectados **solo** en WebViews
//!   de contenido (nunca en el Chrome UI), con tokens por sesión para `MiLLM.storage.*`.
//! - Runtime Tokio compartido (2 worker threads) para Proxy local, Cliente IA y WASM Sandbox.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, RwLock};
use std::time::{Duration, Instant};

use anyhow::Context;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde::Deserialize;
use tao::dpi::{LogicalPosition as TaoLogicalPosition, LogicalSize as TaoLogicalSize};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Window, WindowBuilder};
use tokio::sync::oneshot;
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{PageLoadEvent, ProxyConfig, ProxyEndpoint, Rect, WebContext, WebView, WebViewBuilder};

use crate::ai_client::{
    self, AiChatResult, AiRequestConfig, CanvasPatch, GeneratedModule, PageContextInput,
};
use crate::core::app_state::AppState;
use crate::core::console::Console;
use crate::core::ipc::{
    self, BookmarkItemView, CoreEvent, DispatchContext, DownloadItemView, HistoryItemView,
    PerfSettingsView, ShellAction, UiMessage,
};
use crate::core::safe_mode::{self, CrashState};
use crate::modules::{self, ModuleHandleCtx, ModuleManager};
use crate::proxy::rules_engine::{builtin_shield_rules, load_blocklist_file};
use crate::proxy::{self, ProxyEvent, RulesEngine};
use crate::sandbox::{self, SandboxRegistry, SandboxRunReport, SandboxVerdict};
use crate::shell::slint_chrome::{self, SlintAction, SlintChromeHost};
use crate::shell::win_webview2;
use crate::storage::{backup, migration};
use crate::storage::db::Db;
use crate::telemetry::{self, TelemetryStatus, DEFAULT_GITHUB_REPO};
use crate::vault::{QuickAiStore, Vault};

const CHROME_HTML: &str = include_str!("../../ui/chrome.html");
const CHROME_CSS: &str = include_str!("../../ui/styles.css");
const CHROME_JS: &str = include_str!("../../ui/app.js");
/// SDK de página (`window.MiLLM`) inyectado SOLO en WebViews de contenido.
const PAGE_SDK: &str = include_str!("../../ui/sdk.js");

const STYLES_MARKER: &str = "/*{{MILLM_STYLES}}*/";
const SCRIPT_MARKER: &str = "/*{{MILLM_SCRIPT}}*/";

const SLEEP_CHECK_INTERVAL: Duration = Duration::from_secs(15);
const MEMORY_POLL_INTERVAL_ACTIVE: Duration = Duration::from_secs(4);
const MEMORY_POLL_INTERVAL_IDLE: Duration = Duration::from_secs(15);
const SUGGEST_DEBOUNCE: Duration = Duration::from_millis(120);
const MAX_SDK_KEY_BYTES: usize = 128;
const MAX_SDK_VAL_BYTES: usize = 64 * 1024;
const MAX_SDK_LOG_CHARS: usize = 500;

/// Señales ligeras para despertar el bucle de eventos `tao`.
#[derive(Debug, Clone, Copy)]
enum UserEvent {
    ChromeIpc,
    SlintAction,
    ContentIpc,
    ContentNav,
    Proxy,
    AiResult,
    AiChatResult,
    WasmResult,
    FilePicked,
}

enum ContentNavEvent {
    Navigating {
        tab_id: String,
        url: String,
    },
    PageLoad {
        tab_id: String,
        finished: bool,
        url: String,
    },
    TitleChanged {
        tab_id: String,
        title: String,
    },
    NewTab {
        url: String,
    },
    Blocked {
        host: String,
        rule: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::enum_variant_names)]
enum ContentSdkMessage {
    SdkLog {
        #[serde(default)]
        module_id: Option<String>,
        message: String,
    },
    SdkShieldBlocked {
        host: String,
        rule: String,
    },
    SdkOpenBackground {
        url: String,
    },
    SdkFormDirty {
        dirty: bool,
    },
    SdkScrollPos {
        scroll_y: u32,
    },
    SdkPageContext {
        req_id: String,
        #[serde(default)]
        url: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        text: String,
    },
    SdkStorageGet {
        req_id: String,
        module_id: String,
        token: String,
        key: String,
    },
    SdkStorageSet {
        req_id: String,
        module_id: String,
        token: String,
        key: String,
        value: String,
    },
    SdkStorageRemove {
        req_id: String,
        module_id: String,
        token: String,
        key: String,
    },
}

#[derive(Debug, Clone, Copy)]
struct ChromeLayout {
    top: f64,
    bottom: f64,
    content_visible: bool,
}

impl Default for ChromeLayout {
    fn default() -> Self {
        Self {
            top: 84.0,
            bottom: 0.0,
            content_visible: true,
        }
    }
}

/// Datos que `main` entrega al shell para arrancar.
pub struct InitialPayload {
    pub state: AppState,
    pub console: Console,
    pub db: Db,
    pub data_dir: PathBuf,
    pub crash_state: CrashState,
    pub safe_mode: bool,
    pub start_url: Option<String>,
}

/// Punto de extensión para el atajo Shift del Modo Seguro.
pub fn is_shift_held() -> bool {
    false
}

pub fn normalize_gpu_mode(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "software" | "cpu" | "zero_gpu" => "software",
        "normal" | "high" | "performance" => "normal",
        _ => "eco",
    }
}

pub fn normalize_network_mode(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "proxy" | "tcp" | "loopback" => "proxy",
        _ => "direct",
    }
}

/// Argumentos de motor Chromium/WebView2 optimizados para cada perfil de hardware.
pub fn webview2_args_for_mode(mode: &str) -> &'static str {
    match normalize_gpu_mode(mode) {
        "software" => {
            "--disable-gpu --disable-gpu-compositing --process-per-site --renderer-process-limit=2 \
             --disk-cache-size=33554432 --media-cache-size=16777216 \
             --js-flags=\"--max-old-space-size=160 --optimize-for-size\" --disable-gpu-shader-disk-cache --enable-quic \
             --disable-background-networking --disable-component-update --disable-domain-reliability \
             --disable-speech-api --no-pings --disable-sync \
             --enable-features=UseEcoQoSForBackgroundProcess,ThrottleDisplayNoneAndVisibilityHiddenCrossOriginIframes \
             --disable-features=msEdgeSidebarV2,msHub,Translate,OptimizationHints,MediaRouter,HardwareMediaKeyHandling,CalculateNativeWinOcclusion"
        }
        "normal" => {
            "--disk-cache-size=134217728 --enable-quic \
             --disable-features=msEdgeSidebarV2,msHub,Translate,OptimizationHints,MediaRouter"
        }
        _ => {
            "--process-per-site --renderer-process-limit=2 --disk-cache-size=33554432 \
             --media-cache-size=16777216 --js-flags=\"--max-old-space-size=160 --optimize-for-size\" \
             --disable-gpu-shader-disk-cache --enable-quic --enable-zero-copy \
             --disable-background-networking --disable-component-update --disable-domain-reliability \
             --disable-speech-api --no-pings --disable-sync \
             --enable-features=UseEcoQoSForBackgroundProcess,ThrottleDisplayNoneAndVisibilityHiddenCrossOriginIframes \
             --disable-features=msEdgeSidebarV2,msHub,Translate,OptimizationHints,MediaRouter,HardwareMediaKeyHandling,CalculateNativeWinOcclusion"
        }
    }
}

/// Configura las variables de entorno del motor WebView antes de crear hilos o ventanas.
pub fn apply_startup_webview_flags(mode: &str) {
    let norm = normalize_gpu_mode(mode);
    let flags = webview2_args_for_mode(norm);
    let _ = flags;
    #[cfg(windows)]
    if std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none() {
        std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", flags);
    }
    #[cfg(target_os = "linux")]
    if norm == "software" && std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_none() {
        std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
    }
}

fn chrome_html() -> String {
    CHROME_HTML
        .replace(STYLES_MARKER, CHROME_CSS)
        .replace(SCRIPT_MARKER, CHROME_JS)
}

fn is_web_url(url: &str) -> bool {
    url.starts_with("http://")
        || url.starts_with("https://")
        || url.starts_with("file://")
        || url.starts_with("about:")
}

fn is_history_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

fn content_rect(win_w: f64, win_h: f64, layout: &ChromeLayout) -> Rect {
    let top = layout.top.clamp(0.0, win_h);
    let bottom = layout.bottom.clamp(0.0, (win_h - top).max(0.0));
    let height = (win_h - top - bottom).max(0.0);
    Rect {
        position: LogicalPosition::new(0.0, top).into(),
        size: LogicalSize::new(win_w.max(1.0), height).into(),
    }
}

fn rules_len(rules: &RwLock<RulesEngine>) -> usize {
    match rules.read() {
        Ok(guard) => guard.len(),
        Err(poisoned) => poisoned.into_inner().len(),
    }
}

fn proxy_event_to_log(event: ProxyEvent, now: u64, console: &mut Console) -> CoreEvent {
    let entry = match event {
        ProxyEvent::Info(message) => console.info(message, now),
        ProxyEvent::Blocked { host, rule } => console.warn(
            format!("Bloqueado {host} por regla net_rules «{rule}»"),
            now,
        ),
        ProxyEvent::Error(message) => console.error(format!("Proxy: {message}"), now),
    };
    CoreEvent::Log { entry }
}

/// Abstrae la creación de WebViews hijos en Windows/macOS y Linux (X11 + Wayland).
struct WebViewHost {
    window: Window,
    #[cfg(target_os = "linux")]
    fixed: gtk::Fixed,
    #[cfg(target_os = "linux")]
    slint_area: gtk::DrawingArea,
    #[cfg(target_os = "linux")]
    slint_buf: Arc<std::sync::Mutex<(u32, u32, Vec<u8>)>>,
}

impl WebViewHost {
    fn new(window: Window) -> anyhow::Result<Self> {
        #[cfg(target_os = "linux")]
        let (fixed, slint_area, slint_buf) = {
            use gtk::prelude::{BoxExt, FixedExt, WidgetExt};
            use tao::platform::unix::WindowExtUnix;
            let vbox = window
                .default_vbox()
                .ok_or_else(|| anyhow::anyhow!("la ventana GTK no expone default_vbox"))?;
            let fixed = gtk::Fixed::new();
            let slint_area = gtk::DrawingArea::new();
            let slint_buf = Arc::new(std::sync::Mutex::new((0u32, 0u32, Vec::<u8>::new())));
            let buf_for_draw = Arc::clone(&slint_buf);
            slint_area.connect_draw(move |_, cr| {
                if let Ok(guard) = buf_for_draw.lock() {
                    let (w, h, ref pixels) = *guard;
                    if w > 0 && h > 0 && pixels.len() >= (w as usize) * (h as usize) * 4 {
                        let bytes = pixels.clone();
                        let stride = (w as i32) * 4;
                        if let Ok(surface) = gtk::cairo::ImageSurface::create_for_data(
                            bytes,
                            gtk::cairo::Format::ARgb32,
                            w as i32,
                            h as i32,
                            stride,
                        ) {
                            let _ = cr.set_source_surface(&surface, 0.0, 0.0);
                            let _ = cr.paint();
                        }
                    }
                }
                gtk::glib::Propagation::Stop
            });
            fixed.put(&slint_area, 0, 0);
            fixed.show_all();
            vbox.pack_start(&fixed, true, true, 0);
            (fixed, slint_area, slint_buf)
        };
        Ok(Self {
            window,
            #[cfg(target_os = "linux")]
            fixed,
            #[cfg(target_os = "linux")]
            slint_area,
            #[cfg(target_os = "linux")]
            slint_buf,
        })
    }

    fn build_child(&self, builder: WebViewBuilder<'_>) -> wry::Result<WebView> {
        #[cfg(target_os = "linux")]
        {
            use wry::WebViewBuilderExtUnix;
            builder.build_gtk(&self.fixed)
        }
        #[cfg(not(target_os = "linux"))]
        {
            builder.build_as_child(&self.window)
        }
    }

    fn logical_size(&self) -> (f64, f64) {
        let scale = self.window.scale_factor().max(0.5);
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return (1200.0, 820.0);
        }
        (f64::from(size.width) / scale, f64::from(size.height) / scale)
    }

    fn logical_from_physical(&self, width: u32, height: u32) -> (f64, f64) {
        let scale = self.window.scale_factor().max(0.5);
        (f64::from(width) / scale, f64::from(height) / scale)
    }
}

struct BrowserShell {
    host: WebViewHost,
    /// Contexto WebView2 unificado **perezoso**: inicia en `None` (0 MB WebView2 al arrancar)
    /// y se crea recién al abrir la primera URL real o un panel avanzado.
    profile_ctx: Option<WebContext>,
    /// Contextos creados perezosamente (0 MB si el usuario no abre modo privado ni proxy TCP).
    private_ctx: Option<WebContext>,
    proxy_content_ctx: Option<WebContext>,
    proxy_private_ctx: Option<WebContext>,
    /// UI nativa en Slint (`renderer-software`, 0 GPU extra).
    slint_chrome: SlintChromeHost,
    /// WebView bajo demanda para Ajustes, IA · Lienzo, Migración/Cookies y Consola.
    panel_webview: Option<WebView>,
    pending_panel: Option<(String, Option<String>)>,
    panel_ipc_tx: mpsc::Sender<String>,
    tab_views: HashMap<String, WebView>,
    layout: ChromeLayout,
    win_size: (f64, f64),
    should_exit: bool,

    state: AppState,
    console: Console,
    db: Option<Db>,
    data_dir: PathBuf,
    crash_state: CrashState,
    safe_mode: bool,

    startup_gpu_mode: String,
    gpu_mode: String,
    network_mode: String,
    builtin_shield: bool,
    youtube_h264: bool,
    youtube_lite: bool,
    zoom_percent: u32,
    blocked_requests: Arc<AtomicU64>,
    host_focused: bool,
    was_minimized: bool,
    last_auto_trim_unix: u64,
    pending_suggest: Option<(Instant, String)>,

    base_rules: RulesEngine,
    rules: Arc<RwLock<RulesEngine>>,
    proxy_addr: Option<SocketAddr>,
    proxy_addr_str: Option<String>,
    proxy_tx: mpsc::Sender<ProxyEvent>,

    modules: ModuleManager,
    module_tokens: HashMap<String, String>,
    vault: Vault,
    quick_ai: QuickAiStore,
    wasm_registry: SandboxRegistry,

    runtime: Option<tokio::runtime::Runtime>,
    event_proxy: EventLoopProxy<UserEvent>,
    last_history: HashMap<String, (String, u64)>,

    content_ipc_tx: mpsc::Sender<(String, String)>,
    content_nav_tx: mpsc::Sender<ContentNavEvent>,
    ai_tx: mpsc::Sender<Result<GeneratedModule, String>>,
    ai_chat_tx: mpsc::Sender<Result<AiChatResult, String>>,
    wasm_tx: mpsc::Sender<SandboxRunReport>,
    file_pick_tx: mpsc::Sender<(String, String)>,
    pending_page_ctx: HashMap<String, oneshot::Sender<PageContextInput>>,
    page_ctx_seq: u64,
}

impl BrowserShell {
    fn focus_slint_window(&mut self) {
        slint_chrome::focus_host_window(&self.host.window);
        self.slint_chrome.notify_host_focused(true);
    }

    fn sync_slint_chrome(&mut self) {
        self.sync_slint_chrome_inner(false);
    }

    fn sync_slint_chrome_force(&mut self) {
        self.sync_slint_chrome_inner(true);
    }

    fn sync_slint_chrome_inner(&mut self, force_omnibox: bool) {
        let panel_open = self.panel_webview.is_some();
        let active_id = self.state.active_tab_id();
        let showing_web = !panel_open
            && active_id.is_some_and(|id| {
                self.state
                    .tab(id)
                    .is_some_and(|t| !t.sleeping && is_web_url(&t.url))
            });
        self.slint_chrome
            .sync_state(&self.state, showing_web, panel_open, force_omnibox);
        self.layout.top = self.slint_chrome.chrome_top_height();
    }

    fn present_slint(&mut self, force: bool) {
        let panel_open = self.panel_webview.is_some();
        let active_id = self.state.active_tab_id();
        let child_visible = panel_open
            || active_id.is_some_and(|id| self.tab_views.contains_key(id));
        let scale = self.host.window.scale_factor().max(0.5);
        let clip_h = child_visible.then(|| (self.layout.top * scale).ceil().max(1.0) as u32);
        #[cfg(windows)]
        self.slint_chrome
            .render_and_present_win(&self.host.window, clip_h, force);
        #[cfg(target_os = "linux")]
        self.slint_chrome.render_and_present_gtk(
            &self.host.slint_area,
            &self.host.slint_buf,
            clip_h,
            force,
        );
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = (clip_h, force);
    }

    fn open_panel(&mut self, panel: &str, tab: Option<&str>, now: u64) {
        let top = self.slint_chrome.chrome_top_height();
        self.layout.top = top;
        if self.panel_webview.is_some() {
            self.push_event(
                &CoreEvent::OpenPanel {
                    panel: panel.to_string(),
                    tab: tab.map(str::to_string),
                },
                now,
            );
            self.sync_tab_views();
            return;
        }
        self.pending_panel = Some((panel.to_string(), tab.map(str::to_string)));
        let rect = Rect {
            position: LogicalPosition::new(0.0, top).into(),
            size: LogicalSize::new(
                self.win_size.0.max(1.0),
                (self.win_size.1 - top).max(1.0),
            )
            .into(),
        };
        let data_dir = self.data_dir.clone();
        let ipc_tx = self.panel_ipc_tx.clone();
        let wake = self.event_proxy.clone();
        let ctx = self
            .profile_ctx
            .get_or_insert_with(|| WebContext::new(Some(data_dir.join("wv_profile"))));
        let builder = WebViewBuilder::with_web_context(ctx)
            .with_html(chrome_html())
            .with_bounds(rect)
            .with_visible(true)
            .with_background_color((9, 11, 16, 255))
            .with_devtools(cfg!(debug_assertions))
            .with_clipboard(true)
            .with_ipc_handler(move |req| {
                let body = req.body().clone();
                if ipc_tx.send(body).is_ok() {
                    let _ = wake.send_event(UserEvent::ChromeIpc);
                }
            });
        match self.host.build_child(builder) {
            Ok(wv) => {
                self.panel_webview = Some(wv);
                self.sync_tab_views();
                self.emit_memory_stats(now);
            }
            Err(err) => {
                self.pending_panel = None;
                self.slint_chrome
                    .show_toast(&format!("No se pudo abrir panel: {err}"), true);
            }
        }
    }

    fn close_panel(&mut self, now: u64) {
        self.pending_panel = None;
        self.clear_omnibox_suggestions(false);
        if let Some(wv) = self.panel_webview.take() {
            win_webview2::close_webview(wv);
            let _ = self.trim_all_working_sets();
        }
        self.sync_tab_views();
        let showing_web = self
            .state
            .active_tab_id()
            .is_some_and(|id| self.tab_views.contains_key(id));
        if !showing_web {
            self.focus_slint_window();
            self.slint_chrome.focus_hero();
        }
        self.present_slint(true);
        self.emit_memory_stats(now);
    }

    fn push_event(&mut self, event: &CoreEvent, now: u64) {
        match event {
            CoreEvent::StateSnapshot { .. } => self.sync_slint_chrome(),
            CoreEvent::BookmarksList { items } => {
                self.slint_chrome.sync_bookmarks(items, !items.is_empty());
                self.layout.top = self.slint_chrome.chrome_top_height();
            }
            CoreEvent::ProxyInfo { rules, .. } => self.slint_chrome.set_shield_count(*rules),
            CoreEvent::ZoomChanged { percent } => self.slint_chrome.set_zoom_percent(*percent),
            CoreEvent::Error { message } => self.slint_chrome.show_toast(message, true),
            CoreEvent::CanvasState { canvas_json: Some(raw) } => {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) {
                    if let Some(t) = v.get("brand_title").and_then(|x| x.as_str()) {
                        self.slint_chrome.set_brand_title(t);
                    }
                }
            }
            _ => {}
        }

        if let Some(ref panel_wv) = self.panel_webview {
            match serde_json::to_string(event) {
                Ok(json) => {
                    let js = format!("window.__millmRecv && window.__millmRecv({json});");
                    if let Err(err) = panel_wv.evaluate_script(&js) {
                        self.console
                            .error(format!("No se pudo evaluar JS en el panel: {err}"), now);
                    }
                }
                Err(err) => {
                    self.console
                        .error(format!("No se pudo serializar un evento: {err}"), now);
                }
            }
        }
    }

    fn log_and_push_info(&mut self, msg: impl Into<String>, now: u64) {
        let entry = self.console.info(msg, now);
        self.push_event(&CoreEvent::Log { entry }, now);
    }

    fn log_and_push_warn(&mut self, msg: impl Into<String>, now: u64) {
        let entry = self.console.warn(msg, now);
        self.push_event(&CoreEvent::Log { entry }, now);
    }

    fn log_and_push_error(&mut self, msg: impl Into<String>, now: u64) {
        let entry = self.console.error(msg, now);
        self.push_event(&CoreEvent::Log { entry }, now);
    }

    fn current_content_rect(&self) -> Rect {
        content_rect(self.win_size.0, self.win_size.1, &self.layout)
    }

    fn content_area_visible(&self) -> bool {
        let h = self.win_size.1 - self.layout.top - self.layout.bottom;
        self.layout.content_visible && h > 10.0
    }

    fn sync_window_title(&self) {
        let title = self
            .state
            .active_tab_id()
            .and_then(|id| self.state.tab(id))
            .map(|tab| {
                let t = tab.title.trim();
                if tab.url == crate::core::app_state::NEW_TAB_URL
                    || t.is_empty()
                    || t == "Nueva pestaña"
                {
                    "MiLLM Browser".to_string()
                } else {
                    format!("{t} — MiLLM Browser")
                }
            })
            .unwrap_or_else(|| "MiLLM Browser".to_string());
        self.host.window.set_title(&title);
    }

    fn resize_all(&mut self, win_w: f64, win_h: f64) {
        self.win_size = (win_w.max(1.0), win_h.max(1.0));
        let scale = self.host.window.scale_factor().max(0.5);
        let phys_w = (self.win_size.0 * scale).round().max(1.0) as u32;
        let phys_h = (self.win_size.1 * scale).round().max(1.0) as u32;
        self.slint_chrome.resize(phys_w, phys_h, scale);
        self.sync_tab_views();
        self.present_slint(true);
    }

    fn collect_all_webview_pids(&self) -> Vec<u32> {
        let mut pids = Vec::new();
        if let Some(ref panel_wv) = self.panel_webview {
            pids.extend(win_webview2::collect_webview_pids(panel_wv));
        }
        for wv in self.tab_views.values() {
            pids.extend(win_webview2::collect_webview_pids(wv));
        }
        pids.sort_unstable();
        pids.dedup();
        pids
    }

    fn trim_all_working_sets(&self) -> usize {
        let pids = self.collect_all_webview_pids();
        win_webview2::trim_working_sets(&pids)
    }

    fn refresh_background_audio_flags(&mut self) {
        let active_id = self.state.active_tab_id().map(str::to_string);
        let bg_audio: Vec<(String, bool)> = self
            .tab_views
            .iter()
            .filter(|(id, _)| active_id.as_deref() != Some(id.as_str()))
            .map(|(id, wv)| (id.clone(), win_webview2::is_playing_audio(wv)))
            .collect();
        for (id, playing) in bg_audio {
            self.state.set_tab_audio(&id, playing);
        }
    }

    fn has_live_webviews(&self) -> bool {
        self.panel_webview.is_some() || !self.tab_views.is_empty()
    }

    fn memory_poll_interval(&self) -> Duration {
        if self.was_minimized || !self.host_focused || !self.has_live_webviews() {
            MEMORY_POLL_INTERVAL_IDLE
        } else {
            MEMORY_POLL_INTERVAL_ACTIVE
        }
    }

    fn emit_memory_stats(&mut self, now: u64) {
        let has_webviews = self.has_live_webviews();
        let (mut total_ram_mb, process_count) = if has_webviews {
            self.refresh_background_audio_flags();
            let pids = self.collect_all_webview_pids();
            win_webview2::measure_total_ram_mb(&pids)
        } else {
            // Sin instancias WebView2: evita polling PID/COM de WebView2 en reposo.
            win_webview2::measure_total_ram_mb(&[])
        };

        // Presupuesto automático ≤ 200 MB: si se supera 185 MB, descarta la pestaña inactiva
        // más antigua (respetando fijadas/audio/form) y recorta working set.
        if has_webviews
            && total_ram_mb > 185.0
            && now.saturating_sub(self.last_auto_trim_unix) >= 20
        {
            self.last_auto_trim_unix = now;
            let evicted = self.state.enforce_ram_pressure_discard();
            for id in &evicted {
                if let Some(wv) = self.tab_views.remove(id) {
                    win_webview2::close_webview(wv);
                }
            }
            let _ = self.trim_all_working_sets();
            if !evicted.is_empty() {
                let updated_pids = self.collect_all_webview_pids();
                let (re_mb, _) = win_webview2::measure_total_ram_mb(&updated_pids);
                total_ram_mb = re_mb;
                self.sync_slint_chrome();
            }
        }

        let (live_tabs, frozen_tabs, discarded_tabs) = self.state.lifecycle_counts();
        let blocked_requests = self.blocked_requests.load(Ordering::Relaxed);
        self.slint_chrome
            .set_ram_stats(total_ram_mb, live_tabs, self.state.max_live_tabs);
        self.push_event(
            &CoreEvent::MemoryStats {
                total_ram_mb,
                process_count,
                live_tabs,
                frozen_tabs,
                discarded_tabs,
                blocked_requests,
            },
            now,
        );
    }

    fn sync_tab_views(&mut self) {
        self.layout.top = self.slint_chrome.chrome_top_height();
        let rect = self.current_content_rect();
        let panel_open = self.panel_webview.is_some();
        let can_show = !panel_open && self.content_area_visible();
        let active_id = self.state.active_tab_id().map(str::to_string);
        let now = crate::core::now_unix();

        // Actualizar audio activo antes de evaluar descartes LRU.
        self.refresh_background_audio_flags();

        // Hacer cumplir límite de pestañas vivas en RAM (LRU, respetando fijadas/audio/form).
        let evicted = self.state.enforce_live_tab_limit();
        let mut closed_any = false;
        for id in &evicted {
            if let Some(wv) = self.tab_views.remove(id) {
                win_webview2::close_webview(wv);
                closed_any = true;
                self.log_and_push_info(
                    format!("Límite RAM: pestaña {id} descartada (0 MB). Se recargará al volver."),
                    now,
                );
            }
        }

        // Cerrar explícitamente WebViews de pestañas eliminadas o descartadas.
        let alive_tabs: HashMap<String, bool> = self
            .state
            .tabs()
            .iter()
            .map(|t| (t.id.clone(), !t.sleeping && is_web_url(&t.url)))
            .collect();
        let stale_ids: Vec<String> = self
            .tab_views
            .keys()
            .filter(|id| !alive_tabs.get(*id).copied().unwrap_or(false))
            .cloned()
            .collect();
        for id in stale_ids {
            if let Some(wv) = self.tab_views.remove(&id) {
                win_webview2::close_webview(wv);
                closed_any = true;
            }
        }

        // Asegurar WebView para la pestaña activa si tiene URL web, no está descartada y no hay panel encima.
        if !panel_open {
            if let Some(ref aid) = active_id {
                if let Some(tab) = self.state.tab(aid).cloned() {
                    if !tab.sleeping
                        && is_web_url(&tab.url)
                        && !self.tab_views.contains_key(&tab.id)
                    {
                        self.create_tab_webview(&tab.id, &tab.url, tab.private, now);
                    }
                }
            }
        }

        // Geometría SIN solapamiento: la barra nativa Slint ocupa 0..layout.top; el panel o pestaña ocupa el resto.
        if let Some(ref panel_wv) = self.panel_webview {
            for (id, wv) in &self.tab_views {
                let playing = self.state.tab(id).is_some_and(|t| t.has_audio);
                win_webview2::freeze_webview(wv, playing);
            }
            let _ = panel_wv.set_bounds(rect);
            let _ = panel_wv.set_visible(true);
        } else {
            let showing_web = can_show
                && active_id
                    .as_deref()
                    .is_some_and(|id| self.tab_views.contains_key(id));
            if showing_web {
                for (id, wv) in &self.tab_views {
                    if active_id.as_deref() == Some(id.as_str()) {
                        let _ = wv.set_bounds(rect);
                        win_webview2::unfreeze_webview(wv);
                    } else {
                        let playing = self.state.tab(id).is_some_and(|t| t.has_audio);
                        win_webview2::freeze_webview(wv, playing);
                    }
                }
            } else {
                for (id, wv) in &self.tab_views {
                    let playing = self.state.tab(id).is_some_and(|t| t.has_audio);
                    win_webview2::freeze_webview(wv, playing);
                }
            }
        }

        self.sync_slint_chrome();
        if closed_any {
            let _ = self.trim_all_working_sets();
        }
        if !evicted.is_empty() {
            let snap = ipc::snapshot_event(&self.state, self.safe_mode);
            self.push_event(&snap, now);
        }
    }

    fn create_tab_webview(&mut self, tab_id: &str, url: &str, private: bool, now: u64) {
        let rect = self.current_content_rect();
        let visible = self.content_area_visible() && self.state.active_tab_id() == Some(tab_id);
        let use_proxy = self.network_mode == "proxy" && self.proxy_addr.is_some();
        let proxy_addr = if use_proxy { self.proxy_addr } else { None };
        let init_script = self.build_page_init_script();
        let nav_rules = Arc::clone(&self.rules);
        let data_dir = self.data_dir.clone();

        let ipc_tx = self.content_ipc_tx.clone();
        let ipc_wake = self.event_proxy.clone();
        let ipc_tab = tab_id.to_string();

        let nav_tx_policy = self.content_nav_tx.clone();
        let nav_wake_policy = self.event_proxy.clone();
        let nav_tab_policy = tab_id.to_string();

        let nav_tx_load = self.content_nav_tx.clone();
        let nav_wake_load = self.event_proxy.clone();
        let nav_tab_load = tab_id.to_string();

        let nav_tx_title = self.content_nav_tx.clone();
        let nav_wake_title = self.event_proxy.clone();
        let nav_tab_title = tab_id.to_string();

        let nav_tx_new = self.content_nav_tx.clone();
        let nav_wake_new = self.event_proxy.clone();
        let nav_rules_new = Arc::clone(&self.rules);

        let ctx: &mut WebContext = match (private, use_proxy) {
            (false, false) => self
                .profile_ctx
                .get_or_insert_with(|| WebContext::new(Some(data_dir.join("wv_profile")))),
            (true, false) => self
                .private_ctx
                .get_or_insert_with(|| WebContext::new(Some(data_dir.join("wv_private")))),
            (false, true) => self
                .proxy_content_ctx
                .get_or_insert_with(|| WebContext::new(Some(data_dir.join("wv_content_proxy")))),
            (true, true) => self
                .proxy_private_ctx
                .get_or_insert_with(|| WebContext::new(Some(data_dir.join("wv_private_proxy")))),
        };
        let mut builder = WebViewBuilder::with_web_context(ctx)
            .with_url(url)
            .with_bounds(rect)
            .with_visible(visible)
            .with_background_color((9, 11, 16, 255))
            .with_incognito(private)
            .with_clipboard(true)
            .with_devtools(cfg!(debug_assertions))
            .with_initialization_script(&init_script)
            .with_ipc_handler(move |req| {
                let body = req.body().clone();
                if ipc_tx.send((ipc_tab.clone(), body)).is_ok() {
                    let _ = ipc_wake.send_event(UserEvent::ContentIpc);
                }
            })
            .with_navigation_handler(move |target_url| {
                let allowed = target_url.starts_with("http://")
                    || target_url.starts_with("https://")
                    || target_url.starts_with("about:")
                    || target_url.starts_with("blob:")
                    || target_url.starts_with("data:");
                if !allowed {
                    return false;
                }
                if target_url.starts_with("http://") || target_url.starts_with("https://") {
                    let blocked = match nav_rules.read() {
                        Ok(g) => g.match_url(&target_url),
                        Err(p) => p.into_inner().match_url(&target_url),
                    };
                    if let Some((host, rule)) = blocked {
                        if nav_tx_policy
                            .send(ContentNavEvent::Blocked { host, rule })
                            .is_ok()
                        {
                            let _ = nav_wake_policy.send_event(UserEvent::ContentNav);
                        }
                        return false;
                    }
                }
                if nav_tx_policy
                    .send(ContentNavEvent::Navigating {
                        tab_id: nav_tab_policy.clone(),
                        url: target_url,
                    })
                    .is_ok()
                {
                    let _ = nav_wake_policy.send_event(UserEvent::ContentNav);
                }
                true
            })
            .with_on_page_load_handler(move |event, loaded_url| {
                let finished = matches!(event, PageLoadEvent::Finished);
                if nav_tx_load
                    .send(ContentNavEvent::PageLoad {
                        tab_id: nav_tab_load.clone(),
                        finished,
                        url: loaded_url,
                    })
                    .is_ok()
                {
                    let _ = nav_wake_load.send_event(UserEvent::ContentNav);
                }
            })
            .with_document_title_changed_handler(move |title| {
                if nav_tx_title
                    .send(ContentNavEvent::TitleChanged {
                        tab_id: nav_tab_title.clone(),
                        title,
                    })
                    .is_ok()
                {
                    let _ = nav_wake_title.send_event(UserEvent::ContentNav);
                }
            })
            .with_new_window_req_handler(move |target_url| {
                if target_url.starts_with("http://") || target_url.starts_with("https://") {
                    let blocked = match nav_rules_new.read() {
                        Ok(g) => g.match_url(&target_url),
                        Err(p) => p.into_inner().match_url(&target_url),
                    };
                    if let Some((host, rule)) = blocked {
                        if nav_tx_new
                            .send(ContentNavEvent::Blocked { host, rule })
                            .is_ok()
                        {
                            let _ = nav_wake_new.send_event(UserEvent::ContentNav);
                        }
                        return false;
                    }
                    if nav_tx_new
                        .send(ContentNavEvent::NewTab { url: target_url })
                        .is_ok()
                    {
                        let _ = nav_wake_new.send_event(UserEvent::ContentNav);
                    }
                }
                false
            });

        if let Some(addr) = proxy_addr {
            builder = builder.with_proxy_config(ProxyConfig::Http(ProxyEndpoint {
                host: "127.0.0.1".to_string(),
                port: addr.port().to_string(),
            }));
        }

        match self.host.build_child(builder) {
            Ok(wv) => {
                // Bloqueo nativo en capa de red (WebResourceRequested) antes de descargar trackers/ads.
                if self.builtin_shield || !self.safe_mode {
                    let _ = win_webview2::attach_network_blocker(
                        &wv,
                        Arc::clone(&self.rules),
                        Arc::clone(&self.blocked_requests),
                    );
                }
                self.tab_views.insert(tab_id.to_string(), wv);
            }
            Err(err) => {
                let msg = format!("No se pudo abrir la página en WebView2: {err}");
                self.log_and_push_error(msg.clone(), now);
                self.push_event(&CoreEvent::Error { message: msg }, now);
            }
        }
    }

    fn navigate_tab_webview(&mut self, tab_id: &str, url: &str, now: u64) {
        if !is_web_url(url) {
            if let Some(wv) = self.tab_views.remove(tab_id) {
                win_webview2::close_webview(wv);
            }
            self.sync_tab_views();
            return;
        }
        let private = self.state.is_tab_private(tab_id);
        if let Some(wv) = self.tab_views.get(tab_id) {
            if let Err(err) = wv.load_url(url) {
                self.log_and_push_error(format!("Error navegando {tab_id} a {url}: {err}"), now);
            }
        } else {
            self.create_tab_webview(tab_id, url, private, now);
        }
        self.sync_tab_views();
    }

    fn run_shell_action(&mut self, tab_id: Option<&str>, action: &ShellAction, now: u64) {
        let Some(id) = tab_id else {
            return;
        };
        let tab_url = self.state.tab(id).map(|t| t.url.clone());
        let Some(wv) = self.tab_views.get(id) else {
            if matches!(action, ShellAction::Reload) {
                if let Some(url) = tab_url.filter(|u| is_web_url(u)) {
                    self.navigate_tab_webview(id, &url, now);
                }
            }
            return;
        };
        match action {
            ShellAction::Back => {
                if !win_webview2::go_back_webview(wv) {
                    self.log_and_push_warn(
                        format!("Acción Back en {id}: sin historial previo"),
                        now,
                    );
                }
            }
            ShellAction::Forward => {
                if !win_webview2::go_forward_webview(wv) {
                    self.log_and_push_warn(
                        format!("Acción Forward en {id}: sin historial siguiente"),
                        now,
                    );
                }
            }
            ShellAction::Reload => {
                let src = win_webview2::current_url(wv);
                let is_error_or_empty = src.as_deref().is_none_or(|s| {
                    let low = s.to_ascii_lowercase();
                    low.is_empty()
                        || low.starts_with("chrome-error://")
                        || low.starts_with("edge://")
                        || low.starts_with("about:")
                });
                if is_error_or_empty {
                    if let Some(url) = tab_url.as_deref().filter(|u| is_web_url(u)) {
                        if let Err(err) = wv.load_url(url) {
                            self.log_and_push_warn(format!("Reload load_url en {id}: {err}"), now);
                        }
                        return;
                    }
                }
                if !win_webview2::reload_webview(wv) {
                    if let Some(url) = tab_url.as_deref().filter(|u| is_web_url(u)) {
                        if let Err(err) = wv.load_url(url) {
                            self.log_and_push_warn(format!("Reload fallback en {id}: {err}"), now);
                        }
                    }
                }
            }
        }
    }

    fn token_for_module(&mut self, module_id: &str) -> String {
        if let Some(existing) = self.module_tokens.get(module_id) {
            return existing.clone();
        }
        let tok = crate::vault::crypto::random_token_hex(16);
        self.module_tokens.insert(module_id.to_string(), tok.clone());
        tok
    }

    fn inject_dom_scripts_for_tab(&mut self, tab_id: &str, url: &str, now: u64) {
        if self.safe_mode {
            return;
        }
        let injections = self.modules.dom_scripts_for_url(url);
        if injections.is_empty() {
            return;
        }
        for inj in injections {
            let token = self.token_for_module(&inj.module_id);
            let Ok(id_json) = serde_json::to_string(&inj.module_id) else {
                continue;
            };
            let Ok(tok_json) = serde_json::to_string(&token) else {
                continue;
            };
            let Ok(css_json) = serde_json::to_string(&inj.css) else {
                continue;
            };
            let wrapper = format!(
                "(function(){{\n\
                  try{{\n\
                    var __id={id_json};\n\
                    var __tok={tok_json};\n\
                    var __css={css_json};\n\
                    var __key=__id+'@'+location.href;\n\
                    window.__millmInjected=window.__millmInjected||Object.create(null);\n\
                    if(window.__millmInjected[__key])return;\n\
                    window.__millmInjected[__key]=true;\n\
                    var MiLLM=(window.MiLLM&&typeof window.MiLLM.__forModule==='function')\n\
                      ?window.MiLLM.__forModule(__id,__tok):window.MiLLM;\n\
                    if(__css&&MiLLM&&typeof MiLLM.css==='function'){{MiLLM.css(__css,__id);}}\n\
                    (function(MiLLM){{\n{js}\n}})(MiLLM);\n\
                  }}catch(err){{\n\
                    try{{if(window.MiLLM&&typeof window.MiLLM.log==='function'){{window.MiLLM.log('Error en módulo '+{id_json}+': '+String(err));}}}}catch(_){{}}\n\
                  }}\n\
                }})();",
                js = inj.js
            );
            let eval_res = self
                .tab_views
                .get(tab_id)
                .map(|wv| wv.evaluate_script(&wrapper));
            if let Some(Err(err)) = eval_res {
                self.log_and_push_warn(
                    format!("Inyección dom_script «{}» falló: {err}", inj.module_id),
                    now,
                );
            }
        }
    }

    fn handle_content_nav(&mut self, ev: ContentNavEvent, now: u64) {
        match ev {
            ContentNavEvent::Navigating { tab_id, url } => {
                if (is_history_url(&url) || url.starts_with("file://"))
                    && self.state.set_url(&tab_id, &url, None)
                {
                    let snap = ipc::snapshot_event(&self.state, self.safe_mode);
                    self.push_event(&snap, now);
                }
            }
            ContentNavEvent::PageLoad {
                tab_id,
                finished,
                url,
            } => {
                if is_history_url(&url) || url.starts_with("file://") {
                    self.state.set_url(&tab_id, &url, None);
                }
                if finished {
                    // Historial SQLite: omitir siempre en modo privado.
                    let is_private = self.state.is_tab_private(&tab_id);
                    if !is_private && is_history_url(&url) {
                        let duplicate = self
                            .last_history
                            .get(&tab_id)
                            .is_some_and(|(prev_url, prev_ts)| {
                                prev_url == &url && now.saturating_sub(*prev_ts) < 5
                            });
                        if !duplicate {
                            let title = self
                                .state
                                .tab(&tab_id)
                                .map(|t| t.title.clone())
                                .unwrap_or_default();
                            if let Some(db) = self.db.as_ref() {
                                if let Err(err) = db.add_history(&url, &title, now as i64) {
                                    self.log_and_push_error(
                                        format!("No se pudo guardar historial: {err}"),
                                        now,
                                    );
                                } else {
                                    self.last_history.insert(tab_id.clone(), (url.clone(), now));
                                }
                            }
                        }
                    }
                    self.inject_dom_scripts_for_tab(&tab_id, &url, now);
                    if self.zoom_percent != 100 {
                        self.apply_zoom_to_tab(&tab_id);
                    }
                    if let Some(scroll_y) = self.state.tab(&tab_id).map(|t| t.scroll_y).filter(|&y| y > 0) {
                        if let Some(wv) = self.tab_views.get(&tab_id) {
                            let _ = wv.evaluate_script(&format!(
                                "try{{window.scrollTo(0,{scroll_y});}}catch(_){{}}"
                            ));
                        }
                    }
                }
                let snap = ipc::snapshot_event(&self.state, self.safe_mode);
                self.push_event(&snap, now);
                self.sync_window_title();
            }
            ContentNavEvent::TitleChanged { tab_id, title } => {
                let low = title.trim().to_ascii_lowercase();
                if low.is_empty()
                    || low.starts_with("chrome-error://")
                    || low.starts_with("edge://")
                {
                    return;
                }
                if self.state.set_title(&tab_id, &title) {
                    let snap = ipc::snapshot_event(&self.state, self.safe_mode);
                    self.push_event(&snap, now);
                    self.sync_window_title();
                }
            }
            ContentNavEvent::NewTab { url } => {
                let tab = self.state.new_tab(url.clone(), now);
                self.push_event(
                    &CoreEvent::Navigate {
                        tab_id: tab.id.clone(),
                        url: url.clone(),
                    },
                    now,
                );
                let snap = ipc::snapshot_event(&self.state, self.safe_mode);
                self.push_event(&snap, now);
                self.navigate_tab_webview(&tab.id, &url, now);
                self.sync_window_title();
            }
            ContentNavEvent::Blocked { host, rule } => {
                self.blocked_requests.fetch_add(1, Ordering::Relaxed);
                self.log_and_push_warn(
                    format!("Escudo nativo bloqueó {host} («{rule}»)"),
                    now,
                );
            }
        }
    }

    fn shutdown_cleanly(&mut self) {
        if let Some(panel_wv) = self.panel_webview.take() {
            win_webview2::close_webview(panel_wv);
        }
        let views: Vec<WebView> = self.tab_views.drain().map(|(_, wv)| wv).collect();
        for wv in views {
            win_webview2::close_webview(wv);
        }
        self.vault.lock();
        save_clean_exit(&self.data_dir, &self.crash_state);
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background();
        }
    }

    fn reply_sdk(&mut self, tab_id: &str, payload: serde_json::Value, now: u64) {
        let Ok(json) = serde_json::to_string(&payload) else {
            return;
        };
        let js = format!("window.__millmSdkRecv && window.__millmSdkRecv({json});");
        let eval_res = self.tab_views.get(tab_id).map(|wv| wv.evaluate_script(&js));
        if let Some(Err(err)) = eval_res {
            self.log_and_push_warn(format!("Respuesta SDK a {tab_id} falló: {err}"), now);
        }
    }

    fn verify_sdk_storage_access(&self, module_id: &str, token: &str, key: &str) -> Result<(), String> {
        if self.safe_mode {
            return Err("Modo Seguro activo: storage de módulos bloqueado.".to_string());
        }
        let expected = self.module_tokens.get(module_id).map(String::as_str);
        if expected != Some(token) {
            return Err("Token de capacidad de módulo inválido.".to_string());
        }
        if !self.modules.has_storage_permission(module_id) {
            return Err(format!(
                "El módulo «{module_id}» no tiene permiso activo storage:local."
            ));
        }
        if key.is_empty() || key.len() > MAX_SDK_KEY_BYTES {
            return Err(format!(
                "La clave de storage debe medir entre 1 y {MAX_SDK_KEY_BYTES} bytes."
            ));
        }
        Ok(())
    }

    fn handle_content_ipc(&mut self, tab_id: &str, raw: &str, now: u64) {
        let Ok(msg) = serde_json::from_str::<ContentSdkMessage>(raw) else {
            return;
        };
        match msg {
            ContentSdkMessage::SdkLog { module_id, message } => {
                let clean: String = message.chars().take(MAX_SDK_LOG_CHARS).collect();
                let prefix = module_id.as_deref().unwrap_or(tab_id);
                self.log_and_push_info(format!("[SDK:{prefix}] {clean}"), now);
            }
            ContentSdkMessage::SdkShieldBlocked { host, rule } => {
                self.blocked_requests.fetch_add(1, Ordering::Relaxed);
                let clean_host: String = host.chars().take(120).collect();
                let clean_rule: String = rule.chars().take(120).collect();
                self.log_and_push_warn(
                    format!("Escudo JS bloqueó {clean_host} («{clean_rule}»)"),
                    now,
                );
            }
            ContentSdkMessage::SdkOpenBackground { url } => {
                let target = url.trim();
                if target.starts_with("http://") || target.starts_with("https://") {
                    let tab = self.state.new_background_tab(target, now);
                    self.log_and_push_info(
                        format!(
                            "Pestaña perezosa en segundo plano: {} ({}) [0 MB]",
                            tab.id, tab.title
                        ),
                        now,
                    );
                    let snap = ipc::snapshot_event(&self.state, self.safe_mode);
                    self.push_event(&snap, now);
                }
            }
            ContentSdkMessage::SdkFormDirty { dirty } => {
                self.state.set_tab_unsaved_form(tab_id, dirty);
            }
            ContentSdkMessage::SdkScrollPos { scroll_y } => {
                self.state.set_tab_scroll_y(tab_id, scroll_y);
            }
            ContentSdkMessage::SdkPageContext {
                req_id,
                url,
                title,
                text,
            } => {
                if let Some(tx) = self.pending_page_ctx.remove(&req_id) {
                    let _ = tx.send(PageContextInput { url, title, text });
                }
            }
            ContentSdkMessage::SdkStorageGet {
                req_id,
                module_id,
                token,
                key,
            } => match self.verify_sdk_storage_access(&module_id, &token, &key) {
                Ok(()) => {
                    let res = self
                        .db
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("base de datos no disponible"))
                        .and_then(|db| db.module_kv_get(&module_id, &key));
                    let payload = match res {
                        Ok(val) => serde_json::json!({ "req_id": req_id, "ok": true, "value": val }),
                        Err(err) => {
                            serde_json::json!({ "req_id": req_id, "ok": false, "error": err.to_string() })
                        }
                    };
                    self.reply_sdk(tab_id, payload, now);
                }
                Err(err) => {
                    self.log_and_push_warn(format!("[SDK] storage.get denegado: {err}"), now);
                    self.reply_sdk(
                        tab_id,
                        serde_json::json!({ "req_id": req_id, "ok": false, "error": err }),
                        now,
                    );
                }
            },
            ContentSdkMessage::SdkStorageSet {
                req_id,
                module_id,
                token,
                key,
                value,
            } => {
                if value.len() > MAX_SDK_VAL_BYTES {
                    let err = format!(
                        "El valor supera el límite de {} KB.",
                        MAX_SDK_VAL_BYTES / 1024
                    );
                    self.reply_sdk(
                        tab_id,
                        serde_json::json!({ "req_id": req_id, "ok": false, "error": err }),
                        now,
                    );
                    return;
                }
                match self.verify_sdk_storage_access(&module_id, &token, &key) {
                    Ok(()) => {
                        let res = self
                            .db
                            .as_ref()
                            .ok_or_else(|| anyhow::anyhow!("base de datos no disponible"))
                            .and_then(|db| db.module_kv_set(&module_id, &key, &value));
                        let payload = match res {
                            Ok(()) => serde_json::json!({ "req_id": req_id, "ok": true }),
                            Err(err) => {
                                serde_json::json!({ "req_id": req_id, "ok": false, "error": err.to_string() })
                            }
                        };
                        self.reply_sdk(tab_id, payload, now);
                    }
                    Err(err) => {
                        self.log_and_push_warn(format!("[SDK] storage.set denegado: {err}"), now);
                        self.reply_sdk(
                            tab_id,
                            serde_json::json!({ "req_id": req_id, "ok": false, "error": err }),
                            now,
                        );
                    }
                }
            }
            ContentSdkMessage::SdkStorageRemove {
                req_id,
                module_id,
                token,
                key,
            } => match self.verify_sdk_storage_access(&module_id, &token, &key) {
                Ok(()) => {
                    let res = self
                        .db
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("base de datos no disponible"))
                        .and_then(|db| db.module_kv_remove(&module_id, &key));
                    let payload = match res {
                        Ok(removed) => {
                            serde_json::json!({ "req_id": req_id, "ok": true, "removed": removed })
                        }
                        Err(err) => {
                            serde_json::json!({ "req_id": req_id, "ok": false, "error": err.to_string() })
                        }
                    };
                    self.reply_sdk(tab_id, payload, now);
                }
                Err(err) => {
                    self.log_and_push_warn(format!("[SDK] storage.remove denegado: {err}"), now);
                    self.reply_sdk(
                        tab_id,
                        serde_json::json!({ "req_id": req_id, "ok": false, "error": err }),
                        now,
                    );
                }
            },
        }
    }

    fn handle_sleep_tick(&mut self, now: u64) {
        self.refresh_background_audio_flags();
        let slept = self.state.sleep_inactive(now);
        if slept.is_empty() {
            return;
        }
        let mut closed_any = false;
        for tab_id in &slept {
            if let Some(wv) = self.tab_views.remove(tab_id) {
                win_webview2::close_webview(wv);
                closed_any = true;
            }
            self.log_and_push_info(
                format!("Descarte real (0 MB): pestaña {tab_id} descargada tras inactividad."),
                now,
            );
        }
        if closed_any {
            let trimmed = self.trim_all_working_sets();
            if trimmed > 0 {
                self.log_and_push_info(
                    format!("Working Set recortado en {trimmed} proceso(s)."),
                    now,
                );
            }
        }
        let snap = ipc::snapshot_event(&self.state, self.safe_mode);
        self.push_event(&snap, now);
    }

    fn telemetry_status(&self, now: u64) -> TelemetryStatus {
        let enabled = self
            .db
            .as_ref()
            .is_some_and(telemetry::is_telemetry_enabled);
        let preview = telemetry::build_sanitized_report(
            self.safe_mode,
            self.crash_state.rapid_exits,
            self.modules.active_count(),
            "engine_health_preview",
            "Vista previa sanitizada (sin URLs, sin cookies, sin API keys).",
            now,
        );
        TelemetryStatus {
            enabled,
            github_repo: DEFAULT_GITHUB_REPO.to_string(),
            preview_report: preview,
        }
    }

    fn effective_base_rules(&self) -> RulesEngine {
        if self.builtin_shield {
            let mut extra = builtin_shield_rules();
            extra.extend(load_blocklist_file(&self.data_dir));
            self.base_rules.extended_with(&extra)
        } else {
            self.base_rules.clone()
        }
    }

    fn proxy_label(&self) -> String {
        if self.network_mode == "proxy" {
            self.proxy_addr_str
                .clone()
                .unwrap_or_else(|| "desactivado".to_string())
        } else {
            "nativo-quic".to_string()
        }
    }

    fn build_page_init_script(&self) -> String {
        let patterns = match self.rules.read() {
            Ok(g) => g.patterns(),
            Err(p) => p.into_inner().patterns(),
        };
        let eco_gpu = self.gpu_mode != "normal";
        let cfg_json = serde_json::to_string(&serde_json::json!({
            "eco_gpu": eco_gpu,
            "youtube_h264": self.youtube_h264,
            "youtube_lite": self.youtube_lite,
            "rules": patterns,
        }))
        .unwrap_or_else(|_| {
            "{\"eco_gpu\":true,\"youtube_h264\":false,\"youtube_lite\":true,\"rules\":[]}"
                .to_string()
        });
        format!("window.__MILLM_BOOT_CFG = {cfg_json};\n{PAGE_SDK}")
    }

    fn ensure_proxy_started(&mut self, now: u64) {
        if self.network_mode != "proxy" || self.proxy_addr.is_some() {
            return;
        }
        let Some(rt) = self.runtime.as_ref() else {
            return;
        };
        match proxy::bind(SocketAddr::from(([127, 0, 0, 1], 0))) {
            Ok(std_listener) => {
                let local = std_listener.local_addr().ok();
                let rules_for_proxy = Arc::clone(&self.rules);
                let wake = self.event_proxy.clone();
                let proxy_tx = self.proxy_tx.clone();
                rt.handle().spawn(async move {
                    let (tok_tx, mut tok_rx) = tokio::sync::mpsc::unbounded_channel::<ProxyEvent>();
                    let forward = tokio::spawn(async move {
                        while let Some(ev) = tok_rx.recv().await {
                            if proxy_tx.send(ev).is_err() {
                                break;
                            }
                            let _ = wake.send_event(UserEvent::Proxy);
                        }
                    });
                    proxy::serve(std_listener, rules_for_proxy, tok_tx).await;
                    forward.abort();
                });
                self.proxy_addr = local;
                self.proxy_addr_str = local.map(|a| a.to_string());
                if let Some(ref addr) = self.proxy_addr_str {
                    self.log_and_push_info(
                        format!("Proxy TCP local iniciado bajo demanda en {addr}."),
                        now,
                    );
                }
            }
            Err(err) => {
                self.log_and_push_warn(format!("No se pudo abrir proxy TCP local: {err}"), now);
            }
        }
    }

    fn bookmarks_snapshot(&self) -> Vec<BookmarkItemView> {
        self.db
            .as_ref()
            .and_then(|db| db.list_bookmarks(120).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|(url, title, created_at)| BookmarkItemView {
                url,
                title,
                created_at,
            })
            .collect()
    }

    fn perf_settings_view(&self) -> PerfSettingsView {
        PerfSettingsView {
            gpu_mode: self.gpu_mode.clone(),
            network_mode: self.network_mode.clone(),
            builtin_shield: self.builtin_shield,
            youtube_h264: self.youtube_h264,
            youtube_lite: self.youtube_lite,
            max_live_tabs: self.state.max_live_tabs,
            restart_needed: self.gpu_mode != self.startup_gpu_mode,
        }
    }

    fn export_cookies_from_live_webview(&self) -> anyhow::Result<Vec<migration::StoredCookie>> {
        if let Some(ref panel_wv) = self.panel_webview {
            return win_webview2::export_all_cookies(panel_wv);
        }
        if let Some(wv) = self.tab_views.values().next() {
            return win_webview2::export_all_cookies(wv);
        }
        anyhow::bail!("no hay ningún WebView2 activo para leer cookies");
    }

    fn import_cookies_into_live_webview(&self, cookies: &[migration::StoredCookie]) -> usize {
        if let Some(ref panel_wv) = self.panel_webview {
            return win_webview2::import_cookies(panel_wv, cookies);
        }
        if let Some(wv) = self.tab_views.values().next() {
            return win_webview2::import_cookies(wv, cookies);
        }
        0
    }

    fn find_in_active_tab(&self, query: &str, backwards: bool) {
        let trimmed = query.trim();
        let active_id = self.state.active_tab_id().map(str::to_string);
        if let Some((wv, q_json)) = active_id
            .filter(|_| !trimmed.is_empty())
            .and_then(|aid| self.tab_views.get(&aid))
            .zip(serde_json::to_string(trimmed).ok())
        {
            let back = if backwards { "true" } else { "false" };
            let js = format!("try{{window.find({q_json},false,{back},true);}}catch(_){{}}");
            let _ = wv.evaluate_script(&js);
        }
    }

    fn clear_find_highlight(&self) {
        if let Some(wv) = self
            .state
            .active_tab_id()
            .and_then(|aid| self.tab_views.get(aid))
        {
            let _ = wv.evaluate_script(
                "try{window.getSelection&&window.getSelection().removeAllRanges();}catch(_){}",
            );
        }
    }

    fn clear_omnibox_suggestions(&mut self, sync_if_changed: bool) {
        self.pending_suggest = None;
        if self.slint_chrome.clear_suggestions() {
            self.layout.top = self.slint_chrome.chrome_top_height();
            if sync_if_changed {
                self.sync_tab_views();
            }
        }
    }

    fn flush_pending_suggestions(&mut self) {
        let Some((due, query)) = self.pending_suggest.as_ref() else {
            return;
        };
        if Instant::now() < *due {
            return;
        }
        let query = query.clone();
        self.pending_suggest = None;
        let trimmed = query.trim();
        if trimmed.chars().count() < 2 {
            self.clear_omnibox_suggestions(true);
            return;
        }
        let rows = self
            .db
            .as_ref()
            .and_then(|db| db.search_suggestions(trimmed, 5).ok())
            .unwrap_or_default();
        let old_top = self.layout.top;
        self.slint_chrome.set_suggestions(&rows);
        self.layout.top = self.slint_chrome.chrome_top_height();
        if (self.layout.top - old_top).abs() > 0.5 {
            self.sync_tab_views();
        }
    }

    fn handle_slint_action(&mut self, action: SlintAction, now: u64) {
        match action {
            SlintAction::ActivateTab(id) => {
                self.clear_omnibox_suggestions(false);
                if self.panel_webview.is_some() {
                    self.close_panel(now);
                }
                if self.state.activate(&id, now) {
                    self.sync_tab_views();
                    self.sync_slint_chrome_force();
                    self.sync_window_title();
                    let is_web = self
                        .state
                        .tab(&id)
                        .is_some_and(|t| is_web_url(&t.url));
                    if !is_web {
                        self.focus_slint_window();
                        self.slint_chrome.focus_hero();
                        self.present_slint(true);
                    }
                }
            }
            SlintAction::CloseTab(id) => {
                self.clear_omnibox_suggestions(false);
                if self.state.tabs().len() <= 1 && self.state.tab(&id).is_some() {
                    self.should_exit = true;
                    return;
                }
                if self.state.close_tab(&id, now) {
                    if let Some(wv) = self.tab_views.remove(&id) {
                        win_webview2::close_webview(wv);
                        let _ = self.trim_all_working_sets();
                    }
                    self.sync_tab_views();
                    self.sync_slint_chrome_force();
                    self.sync_window_title();
                    self.emit_memory_stats(now);
                }
            }
            SlintAction::CloseActiveTab => {
                if let Some(aid) = self.state.active_tab_id().map(str::to_string) {
                    self.handle_slint_action(SlintAction::CloseTab(aid), now);
                }
            }
            SlintAction::TogglePinTab(id) => {
                if let Some(pinned) = self.state.toggle_pin(&id) {
                    self.slint_chrome.show_toast(
                        if pinned {
                            "Pestaña fijada (protegida contra descarte)"
                        } else {
                            "Pestaña desfijada"
                        },
                        false,
                    );
                    self.sync_slint_chrome();
                }
            }
            SlintAction::NewTab => {
                self.clear_omnibox_suggestions(false);
                if self.panel_webview.is_some() {
                    self.close_panel(now);
                }
                let _ = self.state.new_tab(crate::core::app_state::NEW_TAB_URL, now);
                self.sync_tab_views();
                self.sync_slint_chrome_force();
                self.sync_window_title();
                self.focus_slint_window();
                self.slint_chrome.focus_hero();
                self.present_slint(true);
            }
            SlintAction::Navigate(raw) => {
                self.clear_omnibox_suggestions(false);
                if self.panel_webview.is_some() {
                    self.close_panel(now);
                }
                let Some(target) =
                    ipc::normalize_navigation_with_engine(&raw, self.state.search_engine())
                else {
                    self.sync_tab_views();
                    return;
                };
                if let Some(aid) = self.state.active_tab_id().map(str::to_string) {
                    self.state.set_url(&aid, &target, None);
                    self.navigate_tab_webview(&aid, &target, now);
                } else {
                    let tab = self.state.new_tab(target.clone(), now);
                    self.navigate_tab_webview(&tab.id, &target, now);
                }
                self.sync_window_title();
                self.sync_slint_chrome_force();
            }
            SlintAction::OmniboxEdited(raw) => {
                if raw.trim().chars().count() < 2 {
                    self.clear_omnibox_suggestions(true);
                } else {
                    self.pending_suggest = Some((Instant::now() + SUGGEST_DEBOUNCE, raw));
                }
            }
            SlintAction::FindOpen => {
                self.clear_omnibox_suggestions(false);
                self.focus_slint_window();
                self.slint_chrome.open_find();
                self.sync_tab_views();
                self.present_slint(true);
            }
            SlintAction::FindNext(query) => {
                self.find_in_active_tab(&query, false);
            }
            SlintAction::FindPrev(query) => {
                self.find_in_active_tab(&query, true);
            }
            SlintAction::FindClose => {
                self.slint_chrome.close_find();
                self.clear_find_highlight();
                self.sync_tab_views();
                self.present_slint(true);
            }
            SlintAction::Back => {
                let aid = self.state.active_tab_id().map(str::to_string);
                self.run_shell_action(aid.as_deref(), &ShellAction::Back, now);
            }
            SlintAction::Forward => {
                let aid = self.state.active_tab_id().map(str::to_string);
                self.run_shell_action(aid.as_deref(), &ShellAction::Forward, now);
            }
            SlintAction::Reload => {
                let aid = self.state.active_tab_id().map(str::to_string);
                self.run_shell_action(aid.as_deref(), &ShellAction::Reload, now);
            }
            SlintAction::Home => {
                self.handle_slint_action(
                    SlintAction::Navigate(crate::core::app_state::NEW_TAB_URL.to_string()),
                    now,
                );
                self.focus_slint_window();
                self.slint_chrome.focus_hero();
                self.present_slint(true);
            }
            SlintAction::CycleEngine => {
                let order = ["google", "youtube", "duckduckgo", "github", "wikipedia", "bing"];
                let idx = order
                    .iter()
                    .position(|&e| e == self.state.search_engine())
                    .unwrap_or(0);
                let next = order[(idx + 1) % order.len()];
                self.handle_slint_action(SlintAction::SelectEngine(next.to_string()), now);
            }
            SlintAction::SelectEngine(engine) => {
                let norm = self.state.set_search_engine(&engine);
                if let Some(db) = self.db.as_ref() {
                    let _ = db.set_setting("search_engine", norm);
                }
                self.sync_slint_chrome();
            }
            SlintAction::ToggleBookmark => {
                if let Some(tab) = self
                    .state
                    .active_tab_id()
                    .and_then(|id| self.state.tab(id))
                    .cloned()
                {
                    if is_history_url(&tab.url) {
                        if let Some(db) = self.db.as_ref() {
                            let already = db.is_bookmarked(&tab.url).unwrap_or(false);
                            if already {
                                let _ = db.remove_bookmark(&tab.url);
                                self.slint_chrome.show_toast("Marcador quitado", false);
                            } else {
                                let title = if tab.title.trim().is_empty() {
                                    tab.url.clone()
                                } else {
                                    tab.title.chars().take(120).collect()
                                };
                                let _ = db.upsert_bookmark(&tab.url, &title, now as i64);
                                self.slint_chrome.show_toast("Guardado en marcadores", false);
                            }
                        }
                        let items = self.bookmarks_snapshot();
                        self.slint_chrome.sync_bookmarks(&items, !items.is_empty());
                        self.sync_tab_views();
                    } else {
                        self.slint_chrome
                            .show_toast("Abrí una página web para guardarla", false);
                    }
                }
            }
            SlintAction::RemoveBookmark(url) => {
                if let Some(db) = self.db.as_ref() {
                    let _ = db.remove_bookmark(&url);
                }
                let items = self.bookmarks_snapshot();
                self.slint_chrome.sync_bookmarks(&items, !items.is_empty());
                self.sync_tab_views();
            }
            SlintAction::TogglePrivate => {
                let on = self.state.toggle_private();
                self.slint_chrome.show_toast(
                    if on {
                        "Modo privado activado para nuevas pestañas"
                    } else {
                        "Modo privado desactivado"
                    },
                    false,
                );
                self.sync_slint_chrome();
            }
            SlintAction::ToggleYoutubeCine => {
                let Some(tab) = self
                    .state
                    .active_tab_id()
                    .and_then(|id| self.state.tab(id))
                    .cloned()
                else {
                    return;
                };
                if let Some(next_url) = crate::core::app_state::toggle_youtube_cine_url(&tab.url) {
                    let entering_cine = crate::core::app_state::is_youtube_cine_url(&next_url);
                    self.state.set_url(&tab.id, &next_url, None);
                    if let Some(wv) = self.tab_views.remove(&tab.id) {
                        win_webview2::close_webview(wv);
                    }
                    self.navigate_tab_webview(&tab.id, &next_url, now);
                    let _ = self.trim_all_working_sets();
                    self.slint_chrome.show_toast(
                        if entering_cine {
                            "Modo Cine 200M activado (video aislado, máxima calidad)"
                        } else {
                            "Volviendo a YouTube normal"
                        },
                        false,
                    );
                    self.sync_slint_chrome();
                    self.emit_memory_stats(now);
                }
            }
            SlintAction::TrimMemory => {
                let trimmed = self.trim_all_working_sets();
                self.slint_chrome.show_toast(
                    &format!("RAM recortada ({trimmed} proceso/s)"),
                    false,
                );
                self.emit_memory_stats(now);
            }
            SlintAction::ReopenClosedTab => {
                if let Some(tab) = self.state.reopen_last_closed(now) {
                    if self.panel_webview.is_some() {
                        self.close_panel(now);
                    }
                    self.navigate_tab_webview(&tab.id, &tab.url, now);
                    self.sync_window_title();
                    self.sync_slint_chrome();
                } else {
                    self.slint_chrome
                        .show_toast("No hay pestañas cerradas recientes", false);
                }
            }
            SlintAction::Zoom(direction) => {
                self.zoom_percent = match direction.trim().to_ascii_lowercase().as_str() {
                    "in" | "up" | "+" => (self.zoom_percent + 10).min(200),
                    "out" | "down" | "-" => self.zoom_percent.saturating_sub(10).max(50),
                    _ => 100,
                };
                if let Some(aid) = self.state.active_tab_id().map(str::to_string) {
                    self.apply_zoom_to_tab(&aid);
                }
                self.slint_chrome.set_zoom_percent(self.zoom_percent);
            }
            SlintAction::OpenPanel { panel, tab } => {
                self.clear_omnibox_suggestions(false);
                self.open_panel(&panel, tab.as_deref(), now);
            }
            SlintAction::DismissToast => self.slint_chrome.dismiss_toast(),
            SlintAction::FocusOmnibox => {
                self.focus_slint_window();
                self.slint_chrome.focus_omnibox();
                self.present_slint(true);
            }
            SlintAction::Escape => {
                if self.panel_webview.is_some() {
                    self.close_panel(now);
                } else if self.slint_chrome.suggestions_visible()
                    || self.pending_suggest.is_some()
                {
                    self.clear_omnibox_suggestions(true);
                    self.present_slint(true);
                } else if self.slint_chrome.is_find_open() {
                    self.handle_slint_action(SlintAction::FindClose, now);
                }
            }
        }
    }

    fn apply_zoom_to_tab(&self, tab_id: &str) {
        if let Some(wv) = self.tab_views.get(tab_id) {
            let js = format!(
                "try{{if(document&&document.documentElement){{document.documentElement.style.zoom='{}%';}}}}catch(_){{}}",
                self.zoom_percent
            );
            let _ = wv.evaluate_script(&js);
        }
    }

    fn inject_active_tab_scripts(&mut self, now: u64) {
        let active_pair = self
            .state
            .active_tab_id()
            .and_then(|id| self.state.tab(id))
            .map(|t| (t.id.clone(), t.url.clone()));
        if let Some((tid, url)) = active_pair.filter(|(_, u)| is_web_url(u)) {
            self.inject_dom_scripts_for_tab(&tid, &url, now);
        }
    }

    fn request_active_page_context(&mut self) -> Option<oneshot::Receiver<PageContextInput>> {
        let active_id = self.state.active_tab_id()?.to_string();
        let wv = self.tab_views.get(&active_id)?;
        self.page_ctx_seq = self.page_ctx_seq.saturating_add(1);
        let req_id = format!("pctx-{}", self.page_ctx_seq);
        let req_json = serde_json::to_string(&req_id).ok()?;
        let (tx, rx) = oneshot::channel();
        let js = format!(
            "(function(){{\n\
              try{{\n\
                var txt=(document.body&&document.body.innerText)?String(document.body.innerText).slice(0,6000):'';\n\
                if(window.ipc&&typeof window.ipc.postMessage==='function'){{\n\
                  window.ipc.postMessage(JSON.stringify({{type:'sdk_page_context',req_id:{req_json},url:String(location.href||''),title:String(document.title||''),text:txt}}));\n\
                }}\n\
              }}catch(_){{\n\
                try{{window.ipc.postMessage(JSON.stringify({{type:'sdk_page_context',req_id:{req_json},url:'',title:'',text:''}}));}}catch(__){{}}\n\
              }}\n\
            }})();"
        );
        if wv.evaluate_script(&js).is_ok() {
            self.pending_page_ctx.insert(req_id, tx);
            Some(rx)
        } else {
            None
        }
    }

    fn recompose_proxy_rules(&self) -> usize {
        let base = self.effective_base_rules();
        let composed = if self.safe_mode {
            base
        } else {
            base.extended_with(&self.modules.active_net_rules())
        };
        let total = composed.len();
        match self.rules.write() {
            Ok(mut guard) => *guard = composed,
            Err(poisoned) => *poisoned.into_inner() = composed,
        }
        total
    }

    fn handle_chrome_ipc(&mut self, raw: &str, now: u64) {
        let message: UiMessage = match ipc::parse(raw) {
            Ok(message) => message,
            Err(err) => {
                self.push_event(
                    &CoreEvent::Error {
                        message: format!("Mensaje IPC inválido: {err}"),
                    },
                    now,
                );
                return;
            }
        };

        // 1) Layout multi-WebView (Slint controla la altura superior nativa; ignoramos SetLayout HTML)
        if matches!(message, UiMessage::SetLayout { .. }) {
            return;
        }
        if matches!(message, UiMessage::ClosePanel) {
            self.close_panel(now);
            return;
        }
        if matches!(message, UiMessage::ToggleYoutubeCine) {
            self.handle_slint_action(SlintAction::ToggleYoutubeCine, now);
            return;
        }
        if matches!(message, UiMessage::GetState) {
            if let Some((panel, tab)) = self.pending_panel.take() {
                self.push_event(&CoreEvent::OpenPanel { panel, tab }, now);
            }
        }

        // 2) Motor de módulos (Fase 3)
        if modules::is_module_message(&message) {
            let inject_now = matches!(
                &message,
                UiMessage::InstallAndActivateModule { .. }
                    | UiMessage::PromoteModule { .. }
                    | UiMessage::SetModuleEnabled { enabled: true, .. }
            );
            let blocked_by_safe_mode = self.safe_mode
                && matches!(
                    &message,
                    UiMessage::InstallModule { .. }
                        | UiMessage::InstallAndActivateModule { .. }
                        | UiMessage::PromoteModule { .. }
                        | UiMessage::RollbackModule { .. }
                        | UiMessage::SetModuleEnabled { enabled: true, .. }
                );
            let effective_base = self.effective_base_rules();
            let proxy_label = self.proxy_label();
            let events = if blocked_by_safe_mode {
                let entry = self.console.warn(
                    "Modo Seguro activo: no se pueden instalar ni activar módulos en esta sesión.",
                    now,
                );
                vec![
                    CoreEvent::Log { entry },
                    CoreEvent::ModuleError {
                        message: "Modo Seguro activo: reiniciá el navegador normalmente para instalar o activar módulos.".to_string(),
                    },
                    CoreEvent::ModulesSnapshot {
                        modules: self.modules.views(),
                    },
                ]
            } else if let Some(db) = self.db.as_ref() {
                let mut mctx = ModuleHandleCtx {
                    db,
                    console: &mut self.console,
                    now,
                    rules: &self.rules,
                    base: &effective_base,
                    proxy_addr: Some(proxy_label.as_str()),
                };
                modules::handle(message, &mut self.modules, &mut mctx)
            } else {
                vec![CoreEvent::ModuleError {
                    message: "Base SQLite no disponible.".to_string(),
                }]
            };
            for ev in &events {
                self.push_event(ev, now);
            }
            if inject_now && !self.safe_mode {
                self.inject_active_tab_scripts(now);
            }
            return;
        }

        // 3) Fases 4 y 5 + historial/descargas
        match message {
            UiMessage::GetHistory => {
                let items = self
                    .db
                    .as_ref()
                    .and_then(|db| db.recent_history(50).ok())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(url, title, visited_at)| HistoryItemView {
                        url,
                        title,
                        visited_at,
                    })
                    .collect();
                self.push_event(&CoreEvent::HistoryList { items }, now);
            }
            UiMessage::ClearHistory => {
                if let Some(db) = self.db.as_ref() {
                    match db.clear_history() {
                        Ok(n) => {
                            self.log_and_push_info(
                                format!("Historial limpiado ({n} entradas eliminadas)."),
                                now,
                            );
                            self.push_event(&CoreEvent::HistoryList { items: Vec::new() }, now);
                        }
                        Err(err) => {
                            self.log_and_push_error(
                                format!("Error limpiando historial: {err}"),
                                now,
                            );
                        }
                    }
                }
            }
            UiMessage::ListDownloads => {
                let items = self
                    .db
                    .as_ref()
                    .and_then(|db| db.list_downloads(50).ok())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(id, url, file_path, state)| DownloadItemView {
                        id,
                        url,
                        file_path,
                        state,
                    })
                    .collect();
                self.push_event(&CoreEvent::DownloadsList { items }, now);
            }
            UiMessage::ListBookmarks => {
                let items = self.bookmarks_snapshot();
                self.push_event(&CoreEvent::BookmarksList { items }, now);
            }
            UiMessage::ToggleBookmark { url, title } => {
                let clean_url = url.trim().to_string();
                if let Some(db) = self.db.as_ref().filter(|_| is_history_url(&clean_url)) {
                    let already = db.is_bookmarked(&clean_url).unwrap_or(false);
                    if already {
                        let _ = db.remove_bookmark(&clean_url);
                        self.log_and_push_info(
                            format!("Marcador eliminado: {clean_url}"),
                            now,
                        );
                    } else {
                        let clean_title = if title.trim().is_empty() {
                            clean_url.clone()
                        } else {
                            title.trim().chars().take(120).collect()
                        };
                        let _ = db.upsert_bookmark(&clean_url, &clean_title, now as i64);
                        self.log_and_push_info(
                            format!("Marcador guardado: {clean_title}"),
                            now,
                        );
                    }
                }
                let items = self.bookmarks_snapshot();
                self.push_event(&CoreEvent::BookmarksList { items }, now);
            }
            UiMessage::RemoveBookmark { url } => {
                if let Some(db) = self.db.as_ref() {
                    let _ = db.remove_bookmark(url.trim());
                }
                let items = self.bookmarks_snapshot();
                self.push_event(&CoreEvent::BookmarksList { items }, now);
            }
            UiMessage::ZoomTab { direction } => {
                self.zoom_percent = match direction.trim().to_ascii_lowercase().as_str() {
                    "in" | "up" | "+" => (self.zoom_percent + 10).min(200),
                    "out" | "down" | "-" => self.zoom_percent.saturating_sub(10).max(50),
                    _ => 100,
                };
                if let Some(aid) = self.state.active_tab_id().map(str::to_string) {
                    self.apply_zoom_to_tab(&aid);
                }
                self.push_event(
                    &CoreEvent::ZoomChanged {
                        percent: self.zoom_percent,
                    },
                    now,
                );
            }
            UiMessage::FindInPage { query, backwards } => {
                self.find_in_active_tab(&query, backwards);
            }
            UiMessage::NewBackgroundTab { url } => {
                let target = ipc::normalize_navigation_with_engine(&url, self.state.search_engine())
                    .unwrap_or_else(|| crate::core::app_state::NEW_TAB_URL.to_string());
                let tab = self.state.new_background_tab(target, now);
                self.log_and_push_info(
                    format!("Pestaña perezosa creada: {} ({}) [0 MB]", tab.id, tab.title),
                    now,
                );
                let snap = ipc::snapshot_event(&self.state, self.safe_mode);
                self.push_event(&snap, now);
            }
            UiMessage::TogglePinTab { tab_id } => {
                if let Some(pinned) = self.state.toggle_pin(&tab_id) {
                    self.log_and_push_info(
                        format!(
                            "Pestaña {tab_id} {}",
                            if pinned { "fijada (protegida contra descarte)." } else { "desfijada." }
                        ),
                        now,
                    );
                    let snap = ipc::snapshot_event(&self.state, self.safe_mode);
                    self.push_event(&snap, now);
                }
            }
            UiMessage::SetMaxLiveTabs { limit } => {
                let clamped = limit.clamp(1, 12);
                self.state.max_live_tabs = clamped;
                if let Some(db) = self.db.as_ref() {
                    let _ = db.set_setting("max_live_tabs", &clamped.to_string());
                }
                self.sync_tab_views();
                let snap = ipc::snapshot_event(&self.state, self.safe_mode);
                self.push_event(&snap, now);
                self.emit_memory_stats(now);
            }
            UiMessage::TrimMemoryNow => {
                let trimmed = self.trim_all_working_sets();
                self.log_and_push_info(
                    format!("Recorte manual de Working Set completado ({trimmed} proceso(s))."),
                    now,
                );
                self.emit_memory_stats(now);
            }
            UiMessage::GetPerfSettings => {
                let settings = self.perf_settings_view();
                self.push_event(&CoreEvent::PerfSettings { settings }, now);
            }
            UiMessage::SetPerfSettings {
                gpu_mode,
                network_mode,
                builtin_shield,
                youtube_h264,
                youtube_lite,
                max_live_tabs,
            } => {
                let next_gpu = normalize_gpu_mode(&gpu_mode).to_string();
                let next_net = normalize_network_mode(&network_mode).to_string();
                let net_changed = self.network_mode != next_net;
                let shield_changed = self.builtin_shield != builtin_shield;
                let h264_changed = self.youtube_h264 != youtube_h264;
                let lite_changed = self.youtube_lite != youtube_lite;
                self.gpu_mode = next_gpu;
                self.network_mode = next_net;
                self.builtin_shield = builtin_shield;
                self.youtube_h264 = youtube_h264;
                self.youtube_lite = youtube_lite;
                if let Some(limit) = max_live_tabs {
                    self.state.max_live_tabs = limit.clamp(1, 12);
                }
                if let Some(db) = self.db.as_ref() {
                    let _ = db.set_setting("gpu_mode", &self.gpu_mode);
                    let _ = db.set_setting("network_mode", &self.network_mode);
                    let _ = db.set_setting(
                        "builtin_shield",
                        if self.builtin_shield { "1" } else { "0" },
                    );
                    let _ = db.set_setting(
                        "youtube_h264",
                        if self.youtube_h264 { "1" } else { "0" },
                    );
                    let _ = db.set_setting(
                        "youtube_lite",
                        if self.youtube_lite { "1" } else { "0" },
                    );
                    let _ = db.set_setting(
                        "max_live_tabs",
                        &self.state.max_live_tabs.to_string(),
                    );
                }
                let total_rules = self.recompose_proxy_rules();
                if self.network_mode == "proxy" {
                    self.ensure_proxy_started(now);
                }
                if net_changed || shield_changed || h264_changed || lite_changed {
                    let old_views: Vec<WebView> = self.tab_views.drain().map(|(_, wv)| wv).collect();
                    for wv in old_views {
                        win_webview2::close_webview(wv);
                    }
                    self.sync_tab_views();
                } else {
                    self.sync_tab_views();
                }
                let settings = self.perf_settings_view();
                self.push_event(&CoreEvent::PerfSettings { settings }, now);
                self.push_event(
                    &CoreEvent::ProxyInfo {
                        address: self.proxy_label(),
                        rules: total_rules,
                    },
                    now,
                );
                let snap = ipc::snapshot_event(&self.state, self.safe_mode);
                self.push_event(&snap, now);
                self.emit_memory_stats(now);
                self.log_and_push_info(
                    format!(
                        "Rendimiento actualizado · GPU={} · Red={} · Escudo={} ({total_rules} reglas) · YT-Lite={} · H264={} · Máx vivas={}",
                        self.gpu_mode, self.network_mode, self.builtin_shield, self.youtube_lite, self.youtube_h264, self.state.max_live_tabs
                    ),
                    now,
                );
            }
            UiMessage::QuickAiGet => {
                let status = self.quick_ai.status_view();
                self.push_event(
                    &CoreEvent::QuickAiStatus {
                        status: Box::new(status),
                    },
                    now,
                );
            }
            UiMessage::QuickAiSave {
                provider,
                endpoint,
                model,
                api_key,
            } => {
                match self.quick_ai.save_provider(
                    &provider,
                    endpoint.as_deref(),
                    model.as_deref(),
                    api_key.as_deref(),
                ) {
                    Ok(status) => {
                        self.log_and_push_info(
                            format!(
                                "Proveedor IA «{}» configurado y cifrado localmente.",
                                status.active_provider
                            ),
                            now,
                        );
                        self.push_event(
                            &CoreEvent::QuickAiStatus {
                                status: Box::new(status),
                            },
                            now,
                        );
                    }
                    Err(err) => {
                        self.push_event(
                            &CoreEvent::Error {
                                message: format!("Configuración IA: {err}"),
                            },
                            now,
                        );
                    }
                }
            }
            UiMessage::QuickAiSetActive { provider } => {
                match self.quick_ai.set_active(&provider) {
                    Ok(status) => {
                        self.push_event(
                            &CoreEvent::QuickAiStatus {
                                status: Box::new(status),
                            },
                            now,
                        );
                    }
                    Err(err) => {
                        self.push_event(
                            &CoreEvent::Error {
                                message: err.to_string(),
                            },
                            now,
                        );
                    }
                }
            }
            UiMessage::QuickAiClearKey { provider } => {
                match self.quick_ai.clear_provider_key(&provider) {
                    Ok(status) => {
                        self.log_and_push_info(
                            format!("API Key eliminada para «{provider}»."),
                            now,
                        );
                        self.push_event(
                            &CoreEvent::QuickAiStatus {
                                status: Box::new(status),
                            },
                            now,
                        );
                    }
                    Err(err) => {
                        self.push_event(
                            &CoreEvent::Error {
                                message: err.to_string(),
                            },
                            now,
                        );
                    }
                }
            }
            UiMessage::AiChatSend {
                provider,
                profile_id,
                history,
                include_page,
            } => {
                let resolved_cfg: Result<AiRequestConfig, String> =
                    if let Some(pid) = profile_id.filter(|s| !s.trim().is_empty()) {
                        self.vault
                            .resolve_profile(pid.trim())
                            .map(|p| AiRequestConfig {
                                provider: p.provider.clone(),
                                endpoint: p.endpoint.clone(),
                                model: p.model.clone(),
                                api_key: p.api_key.clone(),
                            })
                            .map_err(|e| e.to_string())
                    } else {
                        let p = self.quick_ai.resolve(provider.as_deref());
                        Ok(AiRequestConfig {
                            provider: p.provider.clone(),
                            endpoint: p.endpoint.clone(),
                            model: p.model.clone(),
                            api_key: p.api_key.clone(),
                        })
                    };

                match resolved_cfg {
                    Ok(cfg) => {
                        let page_rx = if include_page {
                            self.request_active_page_context()
                        } else {
                            None
                        };
                        let fallback_page = if include_page && page_rx.is_none() {
                            self.state
                                .active_tab_id()
                                .and_then(|id| self.state.tab(id))
                                .filter(|t| is_web_url(&t.url))
                                .map(|t| PageContextInput {
                                    url: t.url.clone(),
                                    title: t.title.clone(),
                                    text: String::new(),
                                })
                        } else {
                            None
                        };
                        let tx = self.ai_chat_tx.clone();
                        let wake = self.event_proxy.clone();
                        if let Some(rt) = self.runtime.as_ref() {
                            rt.handle().spawn(async move {
                                let page_ctx = match page_rx {
                                    Some(rx) => tokio::time::timeout(
                                        Duration::from_millis(750),
                                        rx,
                                    )
                                    .await
                                    .ok()
                                    .and_then(Result::ok)
                                    .or(fallback_page),
                                    None => fallback_page,
                                };
                                let res = ai_client::chat_assistant(&cfg, &history, page_ctx)
                                    .await
                                    .map_err(|e| e.to_string());
                                if tx.send(res).is_ok() {
                                    let _ = wake.send_event(UserEvent::AiChatResult);
                                }
                            });
                        }
                    }
                    Err(err) => {
                        self.push_event(
                            &CoreEvent::AiChatResponse {
                                ok: false,
                                result: None,
                                error: Some(err),
                            },
                            now,
                        );
                    }
                }
            }
            UiMessage::CanvasGet => {
                let canvas_json = self
                    .db
                    .as_ref()
                    .and_then(|db| db.get_setting("custom_canvas_json").ok().flatten())
                    .filter(|s| !s.trim().is_empty());
                self.push_event(&CoreEvent::CanvasState { canvas_json }, now);
            }
            UiMessage::CanvasSave { canvas_json } => {
                let sanitized = serde_json::from_str::<CanvasPatch>(&canvas_json)
                    .ok()
                    .and_then(ai_client::sanitize_canvas_patch)
                    .and_then(|p| serde_json::to_string(&p).ok());
                if let Some(clean_json) = sanitized {
                    if let Some(db) = self.db.as_ref() {
                        let _ = db.set_setting("custom_canvas_json", &clean_json);
                    }
                    self.push_event(
                        &CoreEvent::CanvasState {
                            canvas_json: Some(clean_json),
                        },
                        now,
                    );
                } else {
                    self.push_event(
                        &CoreEvent::Error {
                            message: "Configuración de Lienzo inválida o rechazada por seguridad."
                                .to_string(),
                        },
                        now,
                    );
                }
            }
            UiMessage::CanvasReset => {
                if let Some(db) = self.db.as_ref() {
                    let _ = db.set_setting("custom_canvas_json", "");
                }
                self.log_and_push_info("Lienzo visual restaurado al diseño original.", now);
                self.push_event(&CoreEvent::CanvasState { canvas_json: None }, now);
            }
            UiMessage::VaultStatus => {
                let status = self.vault.status_view();
                self.push_event(&CoreEvent::VaultStatus { status }, now);
            }
            UiMessage::VaultUnlock { passphrase } => match self.vault.unlock_or_create(&passphrase) {
                Ok(status) => {
                    self.log_and_push_info("Bóveda desbloqueada (AES-256-GCM + Argon2id).", now);
                    self.push_event(&CoreEvent::VaultStatus { status }, now);
                }
                Err(err) => {
                    self.log_and_push_warn(format!("Bóveda: {err}"), now);
                    self.push_event(
                        &CoreEvent::VaultError {
                            message: err.to_string(),
                        },
                        now,
                    );
                }
            },
            UiMessage::VaultLock => {
                self.vault.lock();
                let status = self.vault.status_view();
                self.log_and_push_info("Bóveda bloqueada (claves limpiadas de RAM).", now);
                self.push_event(&CoreEvent::VaultStatus { status }, now);
            }
            UiMessage::VaultSaveProfile {
                id,
                provider,
                endpoint,
                model,
                api_key,
            } => {
                match self
                    .vault
                    .upsert_profile(&id, &provider, &endpoint, &model, api_key.as_deref())
                {
                    Ok(status) => {
                        self.log_and_push_info(
                            format!("Perfil IA «{id}» guardado en la bóveda cifrada."),
                            now,
                        );
                        self.push_event(&CoreEvent::VaultStatus { status }, now);
                    }
                    Err(err) => {
                        self.log_and_push_warn(format!("Bóveda: {err}"), now);
                        self.push_event(
                            &CoreEvent::VaultError {
                                message: err.to_string(),
                            },
                            now,
                        );
                    }
                }
            }
            UiMessage::VaultDeleteProfile { id } => match self.vault.delete_profile(&id) {
                Ok(status) => {
                    self.log_and_push_info(format!("Perfil IA «{id}» eliminado de la bóveda."), now);
                    self.push_event(&CoreEvent::VaultStatus { status }, now);
                }
                Err(err) => {
                    self.push_event(
                        &CoreEvent::VaultError {
                            message: err.to_string(),
                        },
                        now,
                    );
                }
            },
            UiMessage::AiGenerateModule {
                profile_id,
                quick_provider,
                endpoint,
                model,
                prompt,
            } => {
                if self.safe_mode {
                    self.push_event(
                        &CoreEvent::AiGenerateStatus {
                            ok: false,
                            message: "Modo Seguro activo: generador de módulos deshabilitado.".to_string(),
                            manifest_json: None,
                        },
                        now,
                    );
                    return;
                }
                let resolved_cfg: Result<AiRequestConfig, String> =
                    if let Some(pid) = profile_id.filter(|s| !s.trim().is_empty()) {
                        self.vault
                            .resolve_profile(pid.trim())
                            .map(|p| AiRequestConfig {
                                provider: p.provider.clone(),
                                endpoint: p.endpoint.clone(),
                                model: p.model.clone(),
                                api_key: p.api_key.clone(),
                            })
                            .map_err(|e| e.to_string())
                    } else if let Some(qp) = quick_provider.filter(|s| !s.trim().is_empty()) {
                        let p = self.quick_ai.resolve(Some(qp.trim()));
                        Ok(AiRequestConfig {
                            provider: p.provider.clone(),
                            endpoint: p.endpoint.clone(),
                            model: p.model.clone(),
                            api_key: p.api_key.clone(),
                        })
                    } else if let (Some(ep), Some(m)) = (endpoint, model) {
                        Ok(AiRequestConfig {
                            provider: "local".to_string(),
                            endpoint: ep,
                            model: m,
                            api_key: None,
                        })
                    } else {
                        Err("Seleccioná un proveedor en IA · Lienzo, un perfil de Bóveda o un servidor local.".to_string())
                    };

                match resolved_cfg {
                    Ok(cfg) => {
                        self.log_and_push_info(
                            format!("Generando módulo con IA ({} · {})...", cfg.model, cfg.endpoint),
                            now,
                        );
                        let tx = self.ai_tx.clone();
                        let wake = self.event_proxy.clone();
                        if let Some(rt) = self.runtime.as_ref() {
                            rt.handle().spawn(async move {
                                let res = ai_client::generate_module(&cfg, &prompt)
                                    .await
                                    .map_err(|e| e.to_string());
                                if tx.send(res).is_ok() {
                                    let _ = wake.send_event(UserEvent::AiResult);
                                }
                            });
                        }
                    }
                    Err(err) => {
                        self.push_event(
                            &CoreEvent::AiGenerateStatus {
                                ok: false,
                                message: err,
                                manifest_json: None,
                            },
                            now,
                        );
                    }
                }
            }
            UiMessage::DetectBrowsers => {
                let browsers = migration::detect_installed_browsers();
                self.push_event(&CoreEvent::DetectedBrowsers { browsers }, now);
            }
            UiMessage::ImportFromBrowser {
                browser_id,
                bookmarks,
                history,
                cookies,
            } => {
                let res = self
                    .db
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("base SQLite no disponible"))
                    .and_then(|db| {
                        migration::import_from_detected_browser(
                            &browser_id,
                            db,
                            bookmarks,
                            history,
                            cookies,
                            now as i64,
                        )
                    });
                match res {
                    Ok((browser, bm, hist, parsed_cookies)) => {
                        let injected = if !parsed_cookies.is_empty() {
                            self.import_cookies_into_live_webview(&parsed_cookies)
                        } else {
                            0
                        };
                        let items = self.bookmarks_snapshot();
                        self.push_event(&CoreEvent::BookmarksList { items }, now);
                        let msg = format!(
                            "Importado de {}: {bm} marcadores, {hist} historial, {injected} cookies.",
                            browser.name
                        );
                        self.log_and_push_info(msg.clone(), now);
                        self.push_event(
                            &CoreEvent::MigrationStatus {
                                ok: true,
                                message: msg,
                                bookmarks: bm,
                                history: hist,
                                cookies: injected,
                            },
                            now,
                        );
                    }
                    Err(err) => {
                        let msg = format!("Error importando de {browser_id}: {err}");
                        self.log_and_push_error(msg.clone(), now);
                        self.push_event(
                            &CoreEvent::MigrationStatus {
                                ok: false,
                                message: msg,
                                bookmarks: 0,
                                history: 0,
                                cookies: 0,
                            },
                            now,
                        );
                    }
                }
            }
            UiMessage::ImportCookiesFile { path, passphrase } => {
                let src = PathBuf::from(path.trim());
                match migration::load_cookies_from_file(&src, passphrase.as_deref()) {
                    Ok(cookies) => {
                        let injected = self.import_cookies_into_live_webview(&cookies);
                        let msg = format!(
                            "Cookies importadas desde {}: {injected}/{} aplicadas en WebView2.",
                            src.display(),
                            cookies.len()
                        );
                        self.log_and_push_info(msg.clone(), now);
                        self.push_event(
                            &CoreEvent::MigrationStatus {
                                ok: true,
                                message: msg,
                                bookmarks: 0,
                                history: 0,
                                cookies: injected,
                            },
                            now,
                        );
                    }
                    Err(err) => {
                        let msg = format!("No se pudieron importar cookies: {err}");
                        self.log_and_push_error(msg.clone(), now);
                        self.push_event(
                            &CoreEvent::MigrationStatus {
                                ok: false,
                                message: msg,
                                bookmarks: 0,
                                history: 0,
                                cookies: 0,
                            },
                            now,
                        );
                    }
                }
            }
            UiMessage::ExportCookiesEncrypted { path, passphrase } => {
                let target = if path.trim().is_empty() {
                    self.data_dir
                        .join(format!("millm-cookies-{now}.millm-cookies.enc"))
                } else {
                    PathBuf::from(path.trim())
                };
                match self
                    .export_cookies_from_live_webview()
                    .and_then(|cookies| {
                        migration::export_cookies_encrypted(&cookies, &target, &passphrase, now)
                    }) {
                    Ok(n) => {
                        let msg = format!("Exportadas {n} cookies cifradas en {}", target.display());
                        self.log_and_push_info(msg.clone(), now);
                        self.push_event(
                            &CoreEvent::MigrationStatus {
                                ok: true,
                                message: msg,
                                bookmarks: 0,
                                history: 0,
                                cookies: n,
                            },
                            now,
                        );
                    }
                    Err(err) => {
                        let msg = format!("No se pudieron exportar cookies: {err}");
                        self.log_and_push_error(msg.clone(), now);
                        self.push_event(
                            &CoreEvent::MigrationStatus {
                                ok: false,
                                message: msg,
                                bookmarks: 0,
                                history: 0,
                                cookies: 0,
                            },
                            now,
                        );
                    }
                }
            }
            UiMessage::BackupExport {
                path,
                passphrase,
                include_cookies,
            } => {
                let target = if path.trim().is_empty() {
                    self.data_dir
                        .join(format!("millm-backup-{now}.millm-backup.enc"))
                } else {
                    PathBuf::from(path.trim())
                };
                let cookies = if include_cookies {
                    self.export_cookies_from_live_webview().unwrap_or_default()
                } else {
                    Vec::new()
                };
                let res = self
                    .db
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("base SQLite no disponible"))
                    .and_then(|db| {
                        backup::export_encrypted_with_cookies(
                            db,
                            &self.data_dir,
                            &target,
                            &passphrase,
                            now,
                            cookies,
                        )
                    });
                match res {
                    Ok(summary) => {
                        self.log_and_push_info(
                            format!(
                                "Backup cifrado v2 exportado en {} ({} módulos, {} cookies, {} bytes DB).",
                                summary.path, summary.modules_count, summary.cookies_count, summary.db_bytes
                            ),
                            now,
                        );
                        self.push_event(
                            &CoreEvent::BackupStatus {
                                ok: true,
                                message: format!(
                                    "Respaldo cifrado guardado en {} ({} cookies).",
                                    summary.path, summary.cookies_count
                                ),
                                summary: Some(Box::new(summary)),
                            },
                            now,
                        );
                    }
                    Err(err) => {
                        self.log_and_push_error(format!("Error exportando backup: {err}"), now);
                        self.push_event(
                            &CoreEvent::BackupStatus {
                                ok: false,
                                message: format!("No se pudo exportar: {err}"),
                                summary: None,
                            },
                            now,
                        );
                    }
                }
            }
            UiMessage::PickFile {
                target_id,
                mode,
                title,
                default_name,
                filters,
            } => {
                let tx = self.file_pick_tx.clone();
                let wake = self.event_proxy.clone();
                std::thread::spawn(move || {
                    let mut dlg = rfd::FileDialog::new();
                    if !title.trim().is_empty() {
                        dlg = dlg.set_title(&title);
                    }
                    if let Some(dn) = default_name.as_deref().filter(|s| !s.trim().is_empty()) {
                        dlg = dlg.set_file_name(dn);
                    }
                    for (label, exts) in &filters {
                        let ext_refs: Vec<&str> = exts.iter().map(String::as_str).collect();
                        if !ext_refs.is_empty() {
                            dlg = dlg.add_filter(label, &ext_refs);
                        }
                    }
                    let chosen = if mode == "save" {
                        dlg.save_file()
                    } else {
                        dlg.pick_file()
                    };
                    if let Some(p) = chosen {
                        let _ = tx.send((target_id, p.display().to_string()));
                        let _ = wake.send_event(UserEvent::FilePicked);
                    }
                });
            }
            UiMessage::BackupImport { path, passphrase } => {
                let src = PathBuf::from(path.trim());
                let db_path = self.data_dir.join("millm-browser.sqlite3");
                // Cerrar conexión SQLite antes de reemplazar el archivo (crítico en Windows).
                self.db = None;
                let import_res =
                    backup::import_encrypted_with_cookies(&src, &self.data_dir, &passphrase);
                match Db::open(&db_path) {
                    Ok(reopened) => self.db = Some(reopened),
                    Err(err) => {
                        self.log_and_push_error(
                            format!("Error reabriendo SQLite tras importación: {err}"),
                            now,
                        );
                    }
                }
                match import_res {
                    Ok((summary, imported_cookies)) => {
                        let applied_cookies = if !imported_cookies.is_empty() {
                            self.import_cookies_into_live_webview(&imported_cookies)
                        } else {
                            0
                        };
                        let (new_base, rules_err) = RulesEngine::load(&self.data_dir);
                        if let Some(w) = rules_err {
                            self.log_and_push_warn(w, now);
                        }
                        self.base_rules = new_base;
                        if let Some(db) = self.db.as_ref() {
                            let warns = self.modules.reload_from_disk(db);
                            for w in warns {
                                self.log_and_push_warn(w, now);
                            }
                            if self.safe_mode {
                                self.modules.disable_all_in_memory();
                            }
                        }
                        let total_rules = self.recompose_proxy_rules();
                        let bm_items = self.bookmarks_snapshot();
                        self.push_event(&CoreEvent::BookmarksList { items: bm_items }, now);
                        self.log_and_push_info(
                            format!(
                                "Perfil restaurado desde {} ({} módulos, {applied_cookies} cookies).",
                                summary.path, summary.modules_count
                            ),
                            now,
                        );
                        self.push_event(
                            &CoreEvent::BackupStatus {
                                ok: true,
                                message: format!(
                                    "Perfil restaurado correctamente ({} módulos, {applied_cookies} cookies).",
                                    summary.modules_count
                                ),
                                summary: Some(Box::new(summary)),
                            },
                            now,
                        );
                        self.push_event(
                            &CoreEvent::ModulesSnapshot {
                                modules: self.modules.views(),
                            },
                            now,
                        );
                        self.push_event(
                            &CoreEvent::UiWidgets {
                                widgets: self.modules.active_widgets(),
                            },
                            now,
                        );
                        self.push_event(
                            &CoreEvent::ProxyInfo {
                                address: self.proxy_label(),
                                rules: total_rules,
                            },
                            now,
                        );
                        let tstat = self.telemetry_status(now);
                        self.push_event(
                            &CoreEvent::TelemetryStatus {
                                status: Box::new(tstat),
                            },
                            now,
                        );
                    }
                    Err(err) => {
                        self.log_and_push_error(format!("Error importando backup: {err}"), now);
                        self.push_event(
                            &CoreEvent::BackupStatus {
                                ok: false,
                                message: format!("No se pudo restaurar: {err}"),
                                summary: None,
                            },
                            now,
                        );
                    }
                }
            }
            UiMessage::WasmList => {
                self.push_event(
                    &CoreEvent::WasmSnapshot {
                        modules: self.wasm_registry.views(),
                    },
                    now,
                );
            }
            UiMessage::WasmRegister {
                module_id,
                source,
                is_base64,
            } => {
                if self.safe_mode {
                    self.push_event(
                        &CoreEvent::WasmError {
                            message: "Modo Seguro activo: registro WASM deshabilitado.".to_string(),
                        },
                        now,
                    );
                    return;
                }
                let bytes_res: Result<Vec<u8>, String> = if is_base64 {
                    STANDARD
                        .decode(source.trim())
                        .map_err(|e| format!("Base64 WASM inválido: {e}"))
                } else {
                    Ok(source.into_bytes())
                };
                match bytes_res.and_then(|b| self.wasm_registry.register_source(module_id.trim(), &b)) {
                    Ok(view) => {
                        self.log_and_push_info(
                            format!(
                                "Módulo WASM «{}» registrado en cuarentena (Trial · {} bytes).",
                                view.id, view.source_bytes
                            ),
                            now,
                        );
                        self.push_event(
                            &CoreEvent::WasmSnapshot {
                                modules: self.wasm_registry.views(),
                            },
                            now,
                        );
                    }
                    Err(err) => {
                        self.log_and_push_warn(format!("[WASM] {err}"), now);
                        self.push_event(&CoreEvent::WasmError { message: err }, now);
                    }
                }
            }
            UiMessage::WasmRun {
                module_id,
                max_fuel,
                max_memory_mb,
                timeout_ms,
            } => {
                if self.safe_mode {
                    self.push_event(
                        &CoreEvent::WasmError {
                            message: "Modo Seguro activo: ejecución WASM bloqueada.".to_string(),
                        },
                        now,
                    );
                    return;
                }
                let source = match self.wasm_registry.read_source(&module_id) {
                    Ok(s) => s,
                    Err(err) => {
                        self.push_event(&CoreEvent::WasmError { message: err }, now);
                        return;
                    }
                };
                let mut limits = self.wasm_registry.limits_for(&module_id, None);
                if let Some(f) = max_fuel {
                    limits.max_fuel = f;
                }
                if let Some(mb) = max_memory_mb {
                    limits.max_memory_bytes = (mb as usize).saturating_mul(1024 * 1024);
                }
                if let Some(ms) = timeout_ms {
                    limits.timeout_ms = ms;
                }
                let limits = limits.clamped();
                self.log_and_push_info(
                    format!(
                        "[Watchdog] Ejecutando WASM «{module_id}» (fuel={}, RAM={} KiB, timeout={} ms)...",
                        limits.max_fuel,
                        limits.max_memory_bytes / 1024,
                        limits.timeout_ms
                    ),
                    now,
                );
                let tx = self.wasm_tx.clone();
                let wake = self.event_proxy.clone();
                if let Some(rt) = self.runtime.as_ref() {
                    rt.handle().spawn_blocking(move || {
                        let report = sandbox::run_sandboxed(&module_id, &source, limits);
                        if tx.send(report).is_ok() {
                            let _ = wake.send_event(UserEvent::WasmResult);
                        }
                    });
                }
            }
            UiMessage::WasmPromote { module_id } => match self.wasm_registry.promote(&module_id) {
                Ok(_) => {
                    self.log_and_push_info(
                        format!("Módulo WASM «{module_id}» promovido a Trusted."),
                        now,
                    );
                    self.push_event(
                        &CoreEvent::WasmSnapshot {
                            modules: self.wasm_registry.views(),
                        },
                        now,
                    );
                }
                Err(err) => {
                    self.log_and_push_warn(format!("[WASM] {err}"), now);
                    self.push_event(&CoreEvent::WasmError { message: err }, now);
                }
            },
            UiMessage::WasmRemove { module_id } => match self.wasm_registry.remove(&module_id) {
                Ok(()) => {
                    self.log_and_push_info(format!("Módulo WASM «{module_id}» eliminado."), now);
                    self.push_event(
                        &CoreEvent::WasmSnapshot {
                            modules: self.wasm_registry.views(),
                        },
                        now,
                    );
                }
                Err(err) => {
                    self.push_event(&CoreEvent::WasmError { message: err }, now);
                }
            },
            UiMessage::TelemetryGet => {
                let status = self.telemetry_status(now);
                self.push_event(
                    &CoreEvent::TelemetryStatus {
                        status: Box::new(status),
                    },
                    now,
                );
            }
            UiMessage::TelemetrySet { enabled } => {
                if let Some(db) = self.db.as_ref() {
                    if let Err(err) = telemetry::set_telemetry_enabled(db, enabled) {
                        self.log_and_push_error(
                            format!("No se pudo guardar telemetría: {err}"),
                            now,
                        );
                    } else {
                        self.log_and_push_info(
                            format!(
                                "Telemetría sanitizada opt-in: {}",
                                if enabled { "ACTIVADA" } else { "DESACTIVADA" }
                            ),
                            now,
                        );
                    }
                }
                let status = self.telemetry_status(now);
                self.push_event(
                    &CoreEvent::TelemetryStatus {
                        status: Box::new(status),
                    },
                    now,
                );
            }
            UiMessage::SuggestFeature {
                title,
                description,
                open_tab,
            } => {
                let link =
                    telemetry::build_feature_suggestion(DEFAULT_GITHUB_REPO, &title, &description);
                if open_tab {
                    let tab = self.state.new_tab(link.url.clone(), now);
                    self.navigate_tab_webview(&tab.id, &link.url, now);
                    let snap = ipc::snapshot_event(&self.state, self.safe_mode);
                    self.push_event(&snap, now);
                }
                self.log_and_push_info(
                    "Sugerencia de función lista (GitHub Issue prellenado).",
                    now,
                );
                self.push_event(
                    &CoreEvent::FeedbackReady {
                        link: Box::new(link),
                    },
                    now,
                );
            }
            UiMessage::OpenCrashReport => {
                let status = self.telemetry_status(now);
                if !status.enabled {
                    self.log_and_push_warn(
                        "La telemetría opt-in está desactivada. Activala primero si deseás preparar un reporte sanitizado.",
                        now,
                    );
                    self.push_event(
                        &CoreEvent::TelemetryStatus {
                            status: Box::new(status),
                        },
                        now,
                    );
                    return;
                }
                let link =
                    telemetry::build_crash_report_link(&status.github_repo, &status.preview_report);
                let tab = self.state.new_tab(link.url.clone(), now);
                self.navigate_tab_webview(&tab.id, &link.url, now);
                let snap = ipc::snapshot_event(&self.state, self.safe_mode);
                self.push_event(&snap, now);
                self.push_event(
                    &CoreEvent::FeedbackReady {
                        link: Box::new(link),
                    },
                    now,
                );
            }
            // 4) Core Shell (pestañas, navegación, Tab Sleeping, modo privado, buscador)
            other => {
                if let UiMessage::CloseTab { ref tab_id } = other {
                    if self.state.tabs().len() <= 1 && self.state.tab(tab_id).is_some() {
                        self.should_exit = true;
                        return;
                    }
                }
                let closed_tab_id = match &other {
                    UiMessage::CloseTab { tab_id } => Some(tab_id.clone()),
                    UiMessage::SleepTab { tab_id } => Some(tab_id.clone()),
                    _ => None,
                };
                let persist_sleep = match &other {
                    UiMessage::SetSleepTimeout { seconds } => Some((*seconds).clamp(30, 7_200)),
                    _ => None,
                };
                let persist_engine = match &other {
                    UiMessage::SetSearchEngine { engine } => {
                        Some(crate::core::app_state::normalize_search_engine(engine).to_string())
                    }
                    _ => None,
                };

                let proxy_label = self.proxy_label();
                let ctx = DispatchContext {
                    safe_mode: self.safe_mode,
                    version: env!("CARGO_PKG_VERSION"),
                    now,
                    proxy_addr: Some(proxy_label.as_str()),
                    proxy_rules: rules_len(&self.rules),
                };
                let events = ipc::dispatch(other, &mut self.state, &mut self.console, ctx);

                if let Some(secs) = persist_sleep {
                    if let Some(db) = self.db.as_ref() {
                        let _ = db.set_setting("sleep_after_secs", &secs.to_string());
                    }
                }
                if let Some(eng) = persist_engine {
                    if let Some(db) = self.db.as_ref() {
                        let _ = db.set_setting("search_engine", &eng);
                    }
                }
                if let Some(tid) = closed_tab_id {
                    self.tab_views.remove(&tid);
                }

                // Push state/navigate events to Chrome UI BEFORE spawning child WebViews
                // so the omnibox, tab title, and loading bar update instantaneously.
                for ev in &events {
                    self.push_event(ev, now);
                }
                for ev in &events {
                    match ev {
                        CoreEvent::Navigate { tab_id, url } => {
                            self.navigate_tab_webview(tab_id, url, now);
                        }
                        CoreEvent::ShellAction { tab_id, action } => {
                            self.run_shell_action(tab_id.as_deref(), action, now);
                        }
                        _ => {}
                    }
                }
                self.sync_tab_views();
                self.sync_window_title();
            }
        }
    }

    fn handle_ai_result(&mut self, res: Result<GeneratedModule, String>, now: u64) {
        match res {
            Ok(generated) => {
                let install_res = self
                    .db
                    .as_ref()
                    .ok_or_else(|| "Base SQLite no disponible.".to_string())
                    .and_then(|db| self.modules.install(db, &generated.pretty_json, now));
                match install_res {
                    Ok(view) => {
                        self.log_and_push_info(
                            format!(
                                "IA generó e instaló «{}» {} en cuarentena (Trial). Revisá y confirmá permisos para activarlo.",
                                view.name, view.version
                            ),
                            now,
                        );
                        self.push_event(
                            &CoreEvent::AiGenerateStatus {
                                ok: true,
                                message: format!(
                                    "Módulo «{}» instalado en cuarentena (Trial).",
                                    view.name
                                ),
                                manifest_json: Some(generated.pretty_json),
                            },
                            now,
                        );
                        self.push_event(
                            &CoreEvent::ModulesSnapshot {
                                modules: self.modules.views(),
                            },
                            now,
                        );
                        self.push_event(
                            &CoreEvent::UiWidgets {
                                widgets: self.modules.active_widgets(),
                            },
                            now,
                        );
                    }
                    Err(err) => {
                        self.log_and_push_warn(
                            format!(
                                "Módulo «{}» ({}) generado por IA pero no instalado: {err}",
                                generated.manifest.id, generated.manifest.version
                            ),
                            now,
                        );
                        self.push_event(
                            &CoreEvent::AiGenerateStatus {
                                ok: false,
                                message: err,
                                manifest_json: Some(generated.pretty_json),
                            },
                            now,
                        );
                    }
                }
            }
            Err(err) => {
                self.log_and_push_error(format!("Generador IA: {err}"), now);
                self.push_event(
                    &CoreEvent::AiGenerateStatus {
                        ok: false,
                        message: err,
                        manifest_json: None,
                    },
                    now,
                );
            }
        }
    }

    fn handle_ai_chat_result(&mut self, res: Result<AiChatResult, String>, now: u64) {
        match res {
            Ok(chat_res) => {
                if chat_res.canvas_patch.is_some() {
                    self.log_and_push_info(
                        "Copiloto IA preparó una personalización del Lienzo Vivo.",
                        now,
                    );
                }
                if let Some(ref mod_name) = chat_res.module_name {
                    self.log_and_push_info(
                        format!("Copiloto IA preparó el módulo «{mod_name}»."),
                        now,
                    );
                }
                self.push_event(
                    &CoreEvent::AiChatResponse {
                        ok: true,
                        result: Some(Box::new(chat_res)),
                        error: None,
                    },
                    now,
                );
            }
            Err(err) => {
                self.log_and_push_warn(format!("Chat IA: {err}"), now);
                self.push_event(
                    &CoreEvent::AiChatResponse {
                        ok: false,
                        result: None,
                        error: Some(err),
                    },
                    now,
                );
            }
        }
    }

    fn handle_wasm_result(&mut self, report: SandboxRunReport, now: u64) {
        if let Err(err) = self.wasm_registry.record_report(&report) {
            self.log_and_push_warn(format!("[WASM] Error guardando reporte: {err}"), now);
        }
        for line in &report.logs {
            self.log_and_push_info(format!("[WASM:{}] {line}", report.module_id), now);
        }
        match report.verdict {
            SandboxVerdict::Passed => {
                self.log_and_push_info(
                    format!(
                        "[Watchdog] WASM «{}» OK (ret={:?}, fuel={}/{}, {} ms). Listo para Trusted.",
                        report.module_id,
                        report.return_code,
                        report.fuel_consumed,
                        report.fuel_limit,
                        report.elapsed_ms
                    ),
                    now,
                );
            }
            SandboxVerdict::Killed => {
                let reason = report
                    .kill_summary
                    .as_deref()
                    .unwrap_or("violación de sandbox");
                self.log_and_push_warn(
                    format!(
                        "[Watchdog] WASM «{}» DETENIDO: {reason} (fuel={}/{}, {} ms). El navegador sigue intacto.",
                        report.module_id,
                        report.fuel_consumed,
                        report.fuel_limit,
                        report.elapsed_ms
                    ),
                    now,
                );
            }
        }
        self.push_event(
            &CoreEvent::WasmRunReport {
                report: Box::new(report),
            },
            now,
        );
        self.push_event(
            &CoreEvent::WasmSnapshot {
                modules: self.wasm_registry.views(),
            },
            now,
        );
    }
}

fn save_clean_exit(data_dir: &Path, crash_state: &CrashState) {
    let now = crate::core::now_unix();
    let final_state = safe_mode::mark_clean_exit(crash_state, now);
    if let Err(err) = safe_mode::save_state(data_dir, &final_state) {
        eprintln!("MiLLM Browser: no se pudo guardar el estado de salida: {err}");
    }
}

/// Crea la ventana + Chrome WebView + subsistemas Fases 1–5 y corre el event loop.
pub fn run(payload: InitialPayload) -> anyhow::Result<()> {
    let InitialPayload {
        mut state,
        mut console,
        db,
        data_dir,
        crash_state,
        safe_mode,
        start_url,
    } = payload;

    let now = crate::core::now_unix();
    if state.tabs().is_empty() {
        let initial = start_url
            .as_deref()
            .and_then(ipc::normalize_navigation)
            .unwrap_or_default();
        state.new_tab(initial, now);
    }

    // --- Preferencias de rendimiento (GPU Eco / Red QUIC / Escudo integrado) ---
    let gpu_mode = db
        .get_setting("gpu_mode")
        .ok()
        .flatten()
        .map(|s| normalize_gpu_mode(&s).to_string())
        .unwrap_or_else(|| "eco".to_string());
    let network_mode = db
        .get_setting("network_mode")
        .ok()
        .flatten()
        .map(|s| normalize_network_mode(&s).to_string())
        .unwrap_or_else(|| "direct".to_string());
    let builtin_shield = db
        .get_setting("builtin_shield")
        .ok()
        .flatten()
        .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
        .unwrap_or(true);
    let youtube_h264 = db
        .get_setting("youtube_h264")
        .ok()
        .flatten()
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let youtube_lite = db
        .get_setting("youtube_lite")
        .ok()
        .flatten()
        .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
        .unwrap_or(true);

    // --- Reglas base + Escudo integrado (assets/blocklist.txt) + blocklist de usuario + Módulos ---
    let (base_rules, rules_err) = RulesEngine::load(&data_dir);
    if let Some(err) = rules_err {
        console.warn(err, now);
    }
    let effective_base = if builtin_shield {
        let mut extra = builtin_shield_rules();
        extra.extend(load_blocklist_file(&data_dir));
        base_rules.extended_with(&extra)
    } else {
        base_rules.clone()
    };

    let (mut modules, mod_warnings) = ModuleManager::new(data_dir.clone(), &db);
    for warning in mod_warnings {
        console.warn(warning, now);
    }
    if safe_mode {
        modules.disable_all_in_memory();
        console.warn(
            "Modo Seguro: los módulos no se aplican en esta sesión. Podés desactivarlos o quitarlos desde Ajustes → Módulos.",
            now,
        );
    }
    let installed = modules.views().len();
    let module_rules = modules.active_net_rules().len();
    let module_widgets = modules.active_widgets().len();
    let initial_rules = if safe_mode {
        effective_base
    } else {
        effective_base.extended_with(&modules.active_net_rules())
    };
    let rules = Arc::new(RwLock::new(initial_rules));
    console.info(
        format!(
            "Motor listo · GPU={gpu_mode} · Red={network_mode} · Módulos: {installed} (reglas {module_rules}, widgets {module_widgets}) · Escudo total: {} reglas",
            rules_len(&rules)
        ),
        now,
    );

    // --- Runtime Tokio liviano compartido (2 workers para PCs de 2–4 GB RAM) ---
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .context("no se pudo crear el runtime Tokio")?;

    // --- Event loop con eventos de usuario ---
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let event_proxy = event_loop.create_proxy();

    // --- Proxy TCP loopback solo cuando el usuario elige network_mode == "proxy" ---
    // Por defecto ("direct") usa HTTP/3 QUIC nativo + Caché de 256 MB + Escudo Nativo sin doble copia TCP.
    let (proxy_tx, proxy_rx) = mpsc::channel::<ProxyEvent>();
    let proxy_addr: Option<SocketAddr> = if network_mode == "proxy" {
        match proxy::bind(SocketAddr::from(([127, 0, 0, 1], 0))) {
            Ok(std_listener) => {
                let local = std_listener.local_addr().ok();
                let rules_for_proxy = Arc::clone(&rules);
                let wake = event_proxy.clone();
                let proxy_tx_worker = proxy_tx.clone();
                runtime.handle().spawn(async move {
                    let (tok_tx, mut tok_rx) = tokio::sync::mpsc::unbounded_channel::<ProxyEvent>();
                    let forward = tokio::spawn(async move {
                        while let Some(ev) = tok_rx.recv().await {
                            if proxy_tx_worker.send(ev).is_err() {
                                break;
                            }
                            let _ = wake.send_event(UserEvent::Proxy);
                        }
                    });
                    proxy::serve(std_listener, rules_for_proxy, tok_tx).await;
                    forward.abort();
                });
                local
            }
            Err(err) => {
                console.warn(format!("Proxy TCP local no disponible: {err}"), now);
                None
            }
        }
    } else {
        None
    };
    let proxy_addr_str = proxy_addr.map(|addr| addr.to_string());
    if network_mode == "proxy" {
        match &proxy_addr_str {
            Some(addr) => console.info(
                format!(
                    "Proxy TCP local en {addr} · reglas activas: {}",
                    rules_len(&rules)
                ),
                now,
            ),
            None => console.warn(
                "Proxy TCP local no disponible; operando con Escudo Nativo.",
                now,
            ),
        };
    } else {
        console.info(
            format!(
                "Red directa HTTP/3 QUIC + Caché 256 MB activa · Escudo Nativo con {} reglas.",
                rules_len(&rules)
            ),
            now,
        );
    }

    // --- Ventana nativa ajustada y centrada según el monitor real (1600×900 / 1366×768) ---
    let monitor_opt = event_loop
        .primary_monitor()
        .or_else(|| event_loop.available_monitors().next());
    let mut win_builder = WindowBuilder::new()
        .with_title("MiLLM Browser")
        .with_min_inner_size(TaoLogicalSize::new(720.0, 480.0));
    if let Some(mon) = monitor_opt {
        let scale = mon.scale_factor();
        let mon_size = mon.size().to_logical::<f64>(scale);
        let mon_pos = mon.position().to_logical::<f64>(scale);
        let safe_max_w = (mon_size.width - 64.0).max(720.0);
        let safe_max_h = (mon_size.height - 112.0).max(480.0);
        let target_w = 1240.0_f64.min(safe_max_w);
        let target_h = 760.0_f64.min(safe_max_h);
        let usable_h = (mon_size.height - 48.0).max(target_h + 32.0);
        let pos_x = mon_pos.x + ((mon_size.width - target_w) / 2.0).max(10.0);
        let pos_y = mon_pos.y + ((usable_h - target_h - 32.0) / 2.0).max(10.0);
        win_builder = win_builder
            .with_inner_size(TaoLogicalSize::new(target_w, target_h))
            .with_position(TaoLogicalPosition::new(pos_x, pos_y));
    } else {
        win_builder = win_builder.with_inner_size(TaoLogicalSize::new(1180.0, 720.0));
    }

    let window = win_builder
        .build(&event_loop)
        .context("no se pudo crear la ventana nativa (tao)")?;
    let host = WebViewHost::new(window)?;
    let initial_size = host.logical_size();
    let initial_scale = host.window.scale_factor().max(0.5);
    let init_phys = host.window.inner_size();

    // --- UI nativa Slint (`renderer-software`): 0 MB de WebView2 al arrancar ---
    let (chrome_ipc_tx, chrome_ipc_rx) = mpsc::channel::<String>();
    let (slint_action_tx, slint_action_rx) = mpsc::channel::<SlintAction>();
    let slint_wake = event_proxy.clone();
    let mut slint_chrome = SlintChromeHost::init(
        init_phys.width,
        init_phys.height,
        initial_scale,
        slint_action_tx,
        move || {
            let _ = slint_wake.send_event(UserEvent::SlintAction);
        },
    )?;
    slint_chrome.set_shield_count(rules_len(&rules));
    if let Ok(Some(canvas_raw)) = db.get_setting("custom_canvas_json") {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&canvas_raw) {
            if let Some(title) = v.get("brand_title").and_then(|x| x.as_str()) {
                slint_chrome.set_brand_title(title);
            }
        }
    }
    let init_bookmarks: Vec<BookmarkItemView> = db
        .list_bookmarks(120)
        .unwrap_or_default()
        .into_iter()
        .map(|(url, title, created_at)| BookmarkItemView {
            url,
            title,
            created_at,
        })
        .collect();
    slint_chrome.sync_bookmarks(&init_bookmarks, !init_bookmarks.is_empty());

    let (content_ipc_tx, content_ipc_rx) = mpsc::channel::<(String, String)>();
    let (content_nav_tx, content_nav_rx) = mpsc::channel::<ContentNavEvent>();
    let (ai_tx, ai_rx) = mpsc::channel::<Result<GeneratedModule, String>>();
    let (ai_chat_tx, ai_chat_rx) = mpsc::channel::<Result<AiChatResult, String>>();
    let (wasm_tx, wasm_rx) = mpsc::channel::<SandboxRunReport>();
    let (file_pick_tx, file_pick_rx) = mpsc::channel::<(String, String)>();

    let vault = Vault::new(data_dir.clone());
    let quick_ai = QuickAiStore::load(data_dir.clone());
    let wasm_registry = SandboxRegistry::load(data_dir.clone());

    console.info(
        "MiLLM Browser v2.1.0 listo: UI nativa Slint (blit bajo demanda + iconos Path), FindBar Ctrl+F, autocompletado SQLite, polling RAM adaptativo y migración de datos/cookies.",
        now,
    );

    let initial_top = slint_chrome.chrome_top_height();
    let mut shell = BrowserShell {
        host,
        profile_ctx: None,
        private_ctx: None,
        proxy_content_ctx: None,
        proxy_private_ctx: None,
        slint_chrome,
        panel_webview: None,
        pending_panel: None,
        panel_ipc_tx: chrome_ipc_tx,
        tab_views: HashMap::new(),
        layout: ChromeLayout {
            top: initial_top,
            bottom: 0.0,
            content_visible: true,
        },
        win_size: initial_size,
        should_exit: false,
        state,
        console,
        db: Some(db),
        data_dir,
        crash_state,
        safe_mode,
        startup_gpu_mode: gpu_mode.clone(),
        gpu_mode,
        network_mode,
        builtin_shield,
        youtube_h264,
        youtube_lite,
        zoom_percent: 100,
        blocked_requests: Arc::new(AtomicU64::new(0)),
        host_focused: true,
        was_minimized: false,
        last_auto_trim_unix: 0,
        pending_suggest: None,
        base_rules,
        rules,
        proxy_addr,
        proxy_addr_str,
        proxy_tx,
        modules,
        module_tokens: HashMap::new(),
        vault,
        quick_ai,
        wasm_registry,
        runtime: Some(runtime),
        event_proxy,
        last_history: HashMap::new(),
        content_ipc_tx,
        content_nav_tx,
        ai_tx,
        ai_chat_tx,
        wasm_tx,
        file_pick_tx,
        pending_page_ctx: HashMap::new(),
        page_ctx_seq: 0,
    };

    // Si vino una URL por CLI, cargar WebView2 recién ahora; si no, queda en 0 procesos WebView2.
    shell.sync_tab_views();
    shell.emit_memory_stats(now);
    if shell.tab_views.is_empty() && shell.panel_webview.is_none() {
        shell.focus_slint_window();
        shell.slint_chrome.focus_hero();
    }
    shell.present_slint(true);

    let mut next_sleep_check = Instant::now() + SLEEP_CHECK_INTERVAL;
    let mut next_mem_check = Instant::now() + shell.memory_poll_interval();

    // `run` no retorna: el bucle termina con ControlFlow::Exit al cerrar la ventana.
    event_loop.run(move |event, _target, control_flow| {
        match event {
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                let now_inst = Instant::now();
                let now = crate::core::now_unix();
                shell.slint_chrome.tick_toast();
                shell.flush_pending_suggestions();
                if now_inst >= next_sleep_check {
                    shell.handle_sleep_tick(now);
                    next_sleep_check = now_inst + SLEEP_CHECK_INTERVAL;
                }
                if now_inst >= next_mem_check {
                    if shell.has_live_webviews() {
                        shell.emit_memory_stats(now);
                    }
                    next_mem_check = now_inst + shell.memory_poll_interval();
                }
                shell.present_slint(false);
            }
            Event::UserEvent(UserEvent::SlintAction) => {
                while let Ok(action) = slint_action_rx.try_recv() {
                    let now = crate::core::now_unix();
                    shell.handle_slint_action(action, now);
                    if shell.should_exit {
                        shell.shutdown_cleanly();
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                }
                shell.present_slint(false);
            }
            Event::UserEvent(UserEvent::ChromeIpc) => {
                while let Ok(raw) = chrome_ipc_rx.try_recv() {
                    let now = crate::core::now_unix();
                    shell.handle_chrome_ipc(&raw, now);
                    if shell.should_exit {
                        shell.shutdown_cleanly();
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                }
                shell.present_slint(false);
            }
            Event::UserEvent(UserEvent::ContentIpc) => {
                while let Ok((tab_id, raw)) = content_ipc_rx.try_recv() {
                    let now = crate::core::now_unix();
                    shell.handle_content_ipc(&tab_id, &raw, now);
                }
                shell.present_slint(false);
            }
            Event::UserEvent(UserEvent::ContentNav) => {
                while let Ok(nav_ev) = content_nav_rx.try_recv() {
                    let now = crate::core::now_unix();
                    shell.handle_content_nav(nav_ev, now);
                }
                shell.present_slint(false);
            }
            Event::UserEvent(UserEvent::Proxy) => {
                while let Ok(ev) = proxy_rx.try_recv() {
                    let now = crate::core::now_unix();
                    let core_ev = proxy_event_to_log(ev, now, &mut shell.console);
                    shell.push_event(&core_ev, now);
                }
            }
            Event::UserEvent(UserEvent::AiResult) => {
                while let Ok(res) = ai_rx.try_recv() {
                    let now = crate::core::now_unix();
                    shell.handle_ai_result(res, now);
                }
            }
            Event::UserEvent(UserEvent::AiChatResult) => {
                while let Ok(res) = ai_chat_rx.try_recv() {
                    let now = crate::core::now_unix();
                    shell.handle_ai_chat_result(res, now);
                }
            }
            Event::UserEvent(UserEvent::WasmResult) => {
                while let Ok(report) = wasm_rx.try_recv() {
                    let now = crate::core::now_unix();
                    shell.handle_wasm_result(report, now);
                }
            }
            Event::UserEvent(UserEvent::FilePicked) => {
                while let Ok((target_id, path)) = file_pick_rx.try_recv() {
                    let now = crate::core::now_unix();
                    shell.push_event(&CoreEvent::FilePicked { target_id, path }, now);
                }
            }
            Event::RedrawRequested(_) => {
                shell.present_slint(true);
            }
            Event::MainEventsCleared => {
                shell.present_slint(false);
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(new_size),
                ..
            } => {
                let minimized = new_size.width == 0
                    || new_size.height == 0
                    || shell.host.window.is_minimized();
                if minimized {
                    if !shell.was_minimized {
                        shell.was_minimized = true;
                        let now = crate::core::now_unix();
                        let trimmed = shell.trim_all_working_sets();
                        if trimmed > 0 {
                            shell.log_and_push_info(
                                format!(
                                    "Ventana minimizada: Working Set recortado en {trimmed} proceso(s)."
                                ),
                                now,
                            );
                        }
                        shell.emit_memory_stats(now);
                    }
                } else {
                    shell.was_minimized = false;
                    let (w, h) = shell
                        .host
                        .logical_from_physical(new_size.width, new_size.height);
                    shell.resize_all(w, h);
                }
            }
            Event::WindowEvent {
                event: WindowEvent::ScaleFactorChanged { .. },
                ..
            } => {
                let (w, h) = shell.host.logical_size();
                shell.resize_all(w, h);
            }
            Event::WindowEvent {
                event: WindowEvent::Focused(focused),
                ..
            } => {
                shell.host_focused = focused;
                shell.slint_chrome.notify_host_focused(focused);
                if focused && shell.has_live_webviews() {
                    let soon = Instant::now() + MEMORY_POLL_INTERVAL_ACTIVE;
                    if soon < next_mem_check {
                        next_mem_check = soon;
                    }
                }
                shell.present_slint(false);
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                shell.shutdown_cleanly();
                *control_flow = ControlFlow::Exit;
                return;
            }
            Event::WindowEvent { ref event, .. } => {
                if let Some(action) = shell.slint_chrome.handle_tao_event(event, &shell.host.window) {
                    let now = crate::core::now_unix();
                    shell.handle_slint_action(action, now);
                    if shell.should_exit {
                        shell.shutdown_cleanly();
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                }
                shell.present_slint(false);
            }
            _ => {}
        }

        if !matches!(*control_flow, ControlFlow::Exit) {
            let mut wake_after = next_sleep_check.min(next_mem_check);
            if let Some((suggest_due, _)) = shell.pending_suggest.as_ref() {
                wake_after = wake_after.min(*suggest_due);
            }
            if let Some(slint_dur) = slint::platform::duration_until_next_timer_update() {
                let clamped = slint_dur.max(Duration::from_millis(16));
                wake_after = wake_after.min(Instant::now() + clamped);
            }
            *control_flow = ControlFlow::WaitUntil(wake_after);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_webview2_cubren_eco_software_y_normal() {
        assert_eq!(normalize_gpu_mode("ECO"), "eco");
        assert_eq!(normalize_gpu_mode("software"), "software");
        assert_eq!(normalize_gpu_mode("normal"), "normal");
        assert_eq!(normalize_network_mode("proxy"), "proxy");
        assert_eq!(normalize_network_mode("direct"), "direct");

        let eco = webview2_args_for_mode("eco");
        assert!(eco.contains("--process-per-site"));
        assert!(eco.contains("--renderer-process-limit=2"));
        assert!(eco.contains("--disk-cache-size=33554432"));
        assert!(eco.contains("--max-old-space-size=160"));
        assert!(eco.contains("--disable-gpu-shader-disk-cache"));
        assert!(eco.contains("--enable-quic"));
        assert!(!eco.contains("--disable-gpu "));

        let sw = webview2_args_for_mode("software");
        assert!(sw.contains("--disable-gpu"));
        assert!(sw.contains("--disable-gpu-compositing"));
    }
}
