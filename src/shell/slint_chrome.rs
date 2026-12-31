//! Host nativo en Slint (`renderer-software`) para la Chrome UI y Nueva Pestaña.
//!
//! - Renderiza 100% en CPU sobre `Vec<BgraPixel>` (cero segundo contexto GPU,
//!   ~10–15 MB de RAM en reposo sin inicializar WebView2).
//! - Windows: blitting directo con Win32 `StretchDIBits` recortando a `0..clip_h`
//!   cuando hay un WebView hijo visible abajo (evita parpadeos sobre YouTube).
//! - Linux: pinta la misma superficie BGRA/ARGB32 sobre `gtk::DrawingArea` con Cairo.

use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType, TargetPixel,
};
use slint::platform::{Clipboard, Key as SlintKey, Platform, PointerEventButton, WindowAdapter, WindowEvent as SlintWinEvent};
use slint::{Color, ComponentHandle, LogicalPosition, ModelRc, PhysicalSize, SharedString, VecModel};
use tao::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent as TaoWindowEvent};
use tao::keyboard::{Key as TaoKey, ModifiersState};

use crate::core::app_state::{self, AppState, TabLifecycle, NEW_TAB_URL};
use crate::core::ipc::BookmarkItemView;

slint::include_modules!();

/// Píxel BGRA 32bpp compatible sin conversión con Win32 `BI_RGB` y Cairo `ARgb32` (x86_64 LE).
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct BgraPixel {
    pub b: u8,
    pub g: u8,
    pub r: u8,
    pub a: u8,
}

impl TargetPixel for BgraPixel {
    fn blend(&mut self, color: PremultipliedRgbaColor) {
        let a = u16::from(color.alpha);
        if a == 0 {
            return;
        }
        if a == 255 {
            self.r = color.red;
            self.g = color.green;
            self.b = color.blue;
            self.a = 255;
            return;
        }
        let inv = 255u16.saturating_sub(a);
        self.r = ((u16::from(self.r) * inv) / 255)
            .saturating_add(u16::from(color.red))
            .min(255) as u8;
        self.g = ((u16::from(self.g) * inv) / 255)
            .saturating_add(u16::from(color.green))
            .min(255) as u8;
        self.b = ((u16::from(self.b) * inv) / 255)
            .saturating_add(u16::from(color.blue))
            .min(255) as u8;
        self.a = 255;
    }

    fn from_rgb(red: u8, green: u8, blue: u8) -> Self {
        Self {
            b: blue,
            g: green,
            r: red,
            a: 255,
        }
    }
}

/// Acciones disparadas por la UI nativa Slint o por atajos de teclado globales.
#[derive(Debug, Clone)]
pub enum SlintAction {
    ActivateTab(String),
    CloseTab(String),
    TogglePinTab(String),
    NewTab,
    Navigate(String),
    OmniboxEdited(String),
    FindOpen,
    FindNext(String),
    FindPrev(String),
    FindClose,
    Back,
    Forward,
    Reload,
    Home,
    CycleEngine,
    SelectEngine(String),
    ToggleBookmark,
    RemoveBookmark(String),
    TogglePrivate,
    ToggleYoutubeCine,
    TrimMemory,
    ReopenClosedTab,
    Zoom(String),
    OpenPanel { panel: String, tab: Option<String> },
    DismissToast,
    CloseActiveTab,
    FocusOmnibox,
    Escape,
}

struct MillmSlintPlatform {
    window: Rc<MinimalSoftwareWindow>,
    start: Instant,
}

impl Platform for MillmSlintPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.start.elapsed()
    }

    fn clipboard_text(&self, clipboard: Clipboard) -> Option<String> {
        if !matches!(clipboard, Clipboard::DefaultClipboard) {
            return None;
        }
        platform_get_clipboard()
    }

    fn set_clipboard_text(&self, text: &str, clipboard: Clipboard) {
        if !matches!(clipboard, Clipboard::DefaultClipboard) {
            return;
        }
        platform_set_clipboard(text);
    }
}

#[cfg(windows)]
fn platform_get_clipboard() -> Option<String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;
    // SAFETY: Standard Win32 clipboard sequence reading null-terminated UTF-16 text.
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return None;
        }
        let result = (|| -> Option<String> {
            let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
            let hglobal = windows::Win32::Foundation::HGLOBAL(handle.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while len < 1_048_576 && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Some(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

#[cfg(windows)]
fn platform_set_clipboard(text: &str) {
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    const CF_UNICODETEXT: u32 = 13;
    let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = utf16.len() * std::mem::size_of::<u16>();
    // SAFETY: Allocates moveable global memory, copies UTF-16 NUL-terminated buffer, transfers to clipboard.
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
            let dst = GlobalLock(hmem) as *mut u16;
            if !dst.is_null() {
                std::ptr::copy_nonoverlapping(utf16.as_ptr(), dst, utf16.len());
                let _ = GlobalUnlock(hmem);
                if SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)).is_err() {
                    let _ = GlobalFree(hmem);
                }
            } else {
                let _ = GlobalFree(hmem);
            }
        }
        let _ = CloseClipboard();
    }
}

#[cfg(target_os = "linux")]
fn platform_get_clipboard() -> Option<String> {
    let cb = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
    cb.wait_for_text().map(|s| s.to_string())
}

#[cfg(target_os = "linux")]
fn platform_set_clipboard(text: &str) {
    let cb = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
    cb.set_text(text);
    cb.store();
}

#[cfg(not(any(windows, target_os = "linux")))]
fn platform_get_clipboard() -> Option<String> {
    None
}

#[cfg(not(any(windows, target_os = "linux")))]
fn platform_set_clipboard(_text: &str) {}

pub struct SlintChromeHost {
    sw_window: Rc<MinimalSoftwareWindow>,
    ui: ChromeWindow,
    buffer: Vec<BgraPixel>,
    buf_w: u32,
    buf_h: u32,
    scale_factor: f64,
    cursor_pos: (f32, f32),
    modifiers: ModifiersState,
    pending_ime_dedup: Option<(Instant, String)>,
    last_synced_url: String,
    needs_present: bool,
    pub toast_expires_at: Option<Instant>,
}

/// Recupera el foco de teclado Win32 hacia la ventana host (necesario tras mostrar WebView2 hijos).
pub fn focus_host_window(window: &tao::window::Window) {
    #[cfg(windows)]
    {
        use tao::platform::windows::WindowExtWindows;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
        let hwnd = HWND(window.hwnd() as *mut std::ffi::c_void);
        // SAFETY: Moves keyboard focus to the live top-level tao window owned by this UI thread.
        unsafe {
            let _ = SetFocus(hwnd);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
    }
}

fn engine_meta(engine: &str) -> (&'static str, &'static str) {
    match engine {
        "youtube" => ("YT", "YouTube"),
        "duckduckgo" => ("DDG", "DuckDuckGo"),
        "github" => ("GH", "GitHub"),
        "wikipedia" => ("W", "Wikipedia"),
        "bing" => ("B", "Bing"),
        _ => ("G", "Google"),
    }
}

fn default_shortcuts() -> Vec<SlintShortcut> {
    vec![
        SlintShortcut {
            label: "Google".into(),
            url: "https://www.google.com".into(),
            badge: "G".into(),
            accent: Color::from_rgb_u8(56, 189, 248),
        },
        SlintShortcut {
            label: "YouTube".into(),
            url: "https://www.youtube.com".into(),
            badge: "YT".into(),
            accent: Color::from_rgb_u8(248, 113, 113),
        },
        SlintShortcut {
            label: "GitHub".into(),
            url: "https://github.com".into(),
            badge: "GH".into(),
            accent: Color::from_rgb_u8(226, 232, 240),
        },
        SlintShortcut {
            label: "Wikipedia".into(),
            url: "https://es.wikipedia.org".into(),
            badge: "W".into(),
            accent: Color::from_rgb_u8(167, 139, 250),
        },
        SlintShortcut {
            label: "MiLLM Studio".into(),
            url: "http://127.0.0.1:7860".into(),
            badge: "M".into(),
            accent: Color::from_rgb_u8(51, 214, 230),
        },
    ]
}

fn should_blit_frame(rendered: bool, force: bool, needs_present: bool) -> bool {
    rendered || force || needs_present
}

fn should_skip_ime_text(
    pending: &mut Option<(Instant, String)>,
    txt: &str,
    now: Instant,
) -> bool {
    if txt.is_empty() || txt.chars().all(|c| c.is_control()) {
        return true;
    }
    if let Some((ts, prev)) = pending.as_ref() {
        if now.saturating_duration_since(*ts) <= Duration::from_millis(100) && prev == txt {
            *pending = None;
            return true;
        }
    }
    *pending = None;
    false
}

fn map_tao_key_to_slint(key: &TaoKey<'_>, text: Option<&str>) -> Option<SharedString> {
    match key {
        TaoKey::Backspace => Some(SlintKey::Backspace.into()),
        TaoKey::Tab => Some(SlintKey::Tab.into()),
        TaoKey::Enter => Some(SlintKey::Return.into()),
        TaoKey::Escape => Some(SlintKey::Escape.into()),
        TaoKey::Delete => Some(SlintKey::Delete.into()),
        TaoKey::Space => Some(SlintKey::Space.into()),
        TaoKey::ArrowLeft => Some(SlintKey::LeftArrow.into()),
        TaoKey::ArrowRight => Some(SlintKey::RightArrow.into()),
        TaoKey::ArrowUp => Some(SlintKey::UpArrow.into()),
        TaoKey::ArrowDown => Some(SlintKey::DownArrow.into()),
        TaoKey::Home => Some(SlintKey::Home.into()),
        TaoKey::End => Some(SlintKey::End.into()),
        TaoKey::PageUp => Some(SlintKey::PageUp.into()),
        TaoKey::PageDown => Some(SlintKey::PageDown.into()),
        TaoKey::Shift | TaoKey::Control | TaoKey::Alt | TaoKey::Super => None,
        TaoKey::Character(s) => {
            if let Some(t) = text.filter(|t| !t.is_empty() && !t.chars().all(|c| c.is_control())) {
                Some(SharedString::from(t))
            } else {
                Some(SharedString::from(*s))
            }
        }
        _ => text
            .filter(|t| !t.is_empty() && !t.chars().all(|c| c.is_control()))
            .map(SharedString::from),
    }
}

impl SlintChromeHost {
    pub fn init(
        phys_w: u32,
        phys_h: u32,
        scale_factor: f64,
        action_tx: mpsc::Sender<SlintAction>,
        wake: impl Fn() + Send + Sync + Clone + 'static,
    ) -> anyhow::Result<Self> {
        let w = phys_w.max(1);
        let h = phys_h.max(1);
        let scale = scale_factor.max(0.5);

        let sw_window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        sw_window.set_size(PhysicalSize::new(w, h));
        sw_window.dispatch_event(SlintWinEvent::ScaleFactorChanged {
            scale_factor: scale as f32,
        });

        slint::platform::set_platform(Box::new(MillmSlintPlatform {
            window: sw_window.clone(),
            start: Instant::now(),
        }))
        .map_err(|e| anyhow::anyhow!("no se pudo registrar la plataforma Slint: {e}"))?;

        let ui = ChromeWindow::new()
            .map_err(|e| anyhow::anyhow!("no se pudo inicializar ChromeWindow de Slint: {e}"))?;
        ui.set_shortcuts(ModelRc::new(VecModel::from(default_shortcuts())));

        macro_rules! wire {
            ($cb:ident, |$arg:ident| $action:expr) => {{
                let tx = action_tx.clone();
                let wk = wake.clone();
                ui.$cb(move |$arg| {
                    if tx.send($action).is_ok() {
                        wk();
                    }
                });
            }};
            ($cb:ident, || $action:expr) => {{
                let tx = action_tx.clone();
                let wk = wake.clone();
                ui.$cb(move || {
                    if tx.send($action).is_ok() {
                        wk();
                    }
                });
            }};
        }

        wire!(on_activate_tab, |id| SlintAction::ActivateTab(id.to_string()));
        wire!(on_close_tab, |id| SlintAction::CloseTab(id.to_string()));
        wire!(on_toggle_pin_tab, |id| SlintAction::TogglePinTab(id.to_string()));
        wire!(on_new_tab, || SlintAction::NewTab);
        wire!(on_navigate, |url| SlintAction::Navigate(url.to_string()));
        wire!(on_omnibox_edited, |text| SlintAction::OmniboxEdited(text.to_string()));
        wire!(on_find_next, |q| SlintAction::FindNext(q.to_string()));
        wire!(on_find_prev, |q| SlintAction::FindPrev(q.to_string()));
        wire!(on_find_close, || SlintAction::FindClose);
        wire!(on_go_back, || SlintAction::Back);
        wire!(on_go_forward, || SlintAction::Forward);
        wire!(on_reload_page, || SlintAction::Reload);
        wire!(on_go_home, || SlintAction::Home);
        wire!(on_cycle_engine, || SlintAction::CycleEngine);
        wire!(on_select_engine, |eng| SlintAction::SelectEngine(eng.to_string()));
        wire!(on_toggle_bookmark, || SlintAction::ToggleBookmark);
        wire!(on_remove_bookmark, |url| SlintAction::RemoveBookmark(url.to_string()));
        wire!(on_toggle_private, || SlintAction::TogglePrivate);
        wire!(on_toggle_youtube_cine, || SlintAction::ToggleYoutubeCine);
        wire!(on_trim_memory, || SlintAction::TrimMemory);
        wire!(on_reopen_closed_tab, || SlintAction::ReopenClosedTab);
        wire!(on_zoom_reset, || SlintAction::Zoom("reset".to_string()));
        wire!(on_dismiss_toast, || SlintAction::DismissToast);

        {
            let tx = action_tx;
            let wk = wake;
            ui.on_open_panel(move |panel, tab| {
                let tab_opt = (!tab.is_empty()).then(|| tab.to_string());
                if tx
                    .send(SlintAction::OpenPanel {
                        panel: panel.to_string(),
                        tab: tab_opt,
                    })
                    .is_ok()
                {
                    wk();
                }
            });
        }

        let _ = ui.show();
        sw_window.dispatch_event(SlintWinEvent::WindowActiveChanged(true));

        Ok(Self {
            sw_window,
            ui,
            buffer: vec![BgraPixel::from_rgb(9, 11, 16); (w as usize) * (h as usize)],
            buf_w: w,
            buf_h: h,
            scale_factor: scale,
            cursor_pos: (0.0, 0.0),
            modifiers: ModifiersState::empty(),
            pending_ime_dedup: None,
            last_synced_url: String::new(),
            needs_present: true,
            toast_expires_at: None,
        })
    }

    pub fn chrome_top_height(&self) -> f64 {
        f64::from(self.ui.get_chrome_top_height())
    }

    pub fn focus_omnibox(&mut self) {
        self.ui.invoke_focus_omnibox();
        self.sw_window.request_redraw();
        self.needs_present = true;
    }

    pub fn focus_hero(&mut self) {
        self.ui.invoke_focus_hero();
        self.sw_window.request_redraw();
        self.needs_present = true;
    }

    pub fn is_find_open(&self) -> bool {
        self.ui.get_find_open()
    }

    pub fn open_find(&mut self) {
        self.ui.set_find_open(true);
        self.ui.invoke_focus_find();
        self.sw_window.request_redraw();
        self.needs_present = true;
    }

    pub fn close_find(&mut self) {
        if self.ui.get_find_open() {
            self.ui.set_find_open(false);
            self.sw_window.request_redraw();
            self.needs_present = true;
        }
    }

    pub fn find_text(&self) -> String {
        self.ui.get_find_text().to_string()
    }

    pub fn suggestions_visible(&self) -> bool {
        self.ui.get_suggestions_visible()
    }

    pub fn set_suggestions(&mut self, items: &[(String, String, bool)]) {
        let models: Vec<SlintSuggestion> = items
            .iter()
            .take(5)
            .map(|(url, title, is_bookmark)| {
                let display_title = if title.trim().is_empty() {
                    url.strip_prefix("https://")
                        .or_else(|| url.strip_prefix("http://"))
                        .unwrap_or(url.as_str())
                } else {
                    title.as_str()
                };
                SlintSuggestion {
                    title: SharedString::from(display_title),
                    url: SharedString::from(url.as_str()),
                    is_bookmark: *is_bookmark,
                }
            })
            .collect();
        let visible = !models.is_empty();
        self.ui.set_suggestions(ModelRc::new(VecModel::from(models)));
        self.ui.set_suggestions_visible(visible);
        self.needs_present = true;
    }

    pub fn clear_suggestions(&mut self) -> bool {
        if !self.ui.get_suggestions_visible() {
            return false;
        }
        self.ui
            .set_suggestions(ModelRc::new(VecModel::from(Vec::<SlintSuggestion>::new())));
        self.ui.set_suggestions_visible(false);
        self.needs_present = true;
        true
    }

    pub fn set_brand_title(&mut self, title: &str) {
        self.ui.set_brand_title(SharedString::from(title));
        self.needs_present = true;
    }

    pub fn set_shield_count(&mut self, count: usize) {
        self.ui.set_shield_text(SharedString::from(count.to_string()));
        self.needs_present = true;
    }

    pub fn set_ram_stats(&mut self, total_ram_mb: f64, live_tabs: usize, max_live_tabs: usize) {
        let mb = total_ram_mb.round() as i64;
        let label = if live_tabs == 0 {
            format!("RAM {mb} MB")
        } else {
            format!("RAM {mb} MB · {live_tabs}/{max_live_tabs}")
        };
        let level = if total_ram_mb > 215.0 {
            2
        } else if total_ram_mb >= 180.0 {
            1
        } else {
            0
        };
        self.ui.set_ram_text(SharedString::from(label));
        self.ui.set_ram_level(level);
        self.needs_present = true;
    }

    pub fn set_zoom_percent(&mut self, percent: u32) {
        let label = if percent == 100 {
            String::new()
        } else {
            format!("{percent}%")
        };
        self.ui.set_zoom_text(SharedString::from(label));
        self.needs_present = true;
    }

    pub fn show_toast(&mut self, text: &str, is_error: bool) {
        self.ui.set_toast_text(SharedString::from(text));
        self.ui.set_toast_error(is_error);
        let secs = if is_error { 5 } else { 3 };
        self.toast_expires_at = Some(Instant::now() + Duration::from_secs(secs));
        self.needs_present = true;
    }

    pub fn dismiss_toast(&mut self) {
        self.ui.set_toast_text(SharedString::default());
        self.toast_expires_at = None;
        self.needs_present = true;
    }

    pub fn tick_toast(&mut self) {
        if let Some(exp) = self.toast_expires_at {
            if Instant::now() >= exp {
                self.dismiss_toast();
            }
        }
    }

    pub fn sync_bookmarks(&mut self, items: &[BookmarkItemView], show_bar: bool) {
        let models: Vec<SlintBookmark> = items
            .iter()
            .take(12)
            .map(|b| SlintBookmark {
                title: SharedString::from(if b.title.trim().is_empty() {
                    b.url
                        .strip_prefix("https://")
                        .or_else(|| b.url.strip_prefix("http://"))
                        .unwrap_or(&b.url)
                } else {
                    b.title.as_str()
                }),
                url: SharedString::from(b.url.as_str()),
            })
            .collect();
        self.ui.set_bookmarks(ModelRc::new(VecModel::from(models)));
        self.ui.set_bookmarks_visible(show_bar && !items.is_empty());
        self.needs_present = true;
    }

    pub fn notify_host_focused(&mut self, focused: bool) {
        if !focused {
            for (flag, skey) in [
                (ModifiersState::CONTROL, SlintKey::Control),
                (ModifiersState::SHIFT, SlintKey::Shift),
                (ModifiersState::ALT, SlintKey::Alt),
            ] {
                if self.modifiers.contains(flag) {
                    self.sw_window
                        .dispatch_event(SlintWinEvent::KeyReleased { text: skey.into() });
                }
            }
            self.modifiers = ModifiersState::empty();
            self.pending_ime_dedup = None;
        }
        self.sw_window
            .dispatch_event(SlintWinEvent::WindowActiveChanged(focused));
        self.needs_present = true;
    }

    pub fn sync_state(
        &mut self,
        state: &AppState,
        showing_web: bool,
        panel_open: bool,
        force_omnibox: bool,
    ) {
        let active_id = state.active_tab_id();
        let tab_models: Vec<SlintTab> = state
            .tabs()
            .iter()
            .map(|t| {
                let title = if t.title.trim().is_empty() || t.title == "Nueva pestaña" {
                    if t.url == NEW_TAB_URL {
                        "Nueva pestaña".to_string()
                    } else {
                        t.url
                            .strip_prefix("https://")
                            .or_else(|| t.url.strip_prefix("http://"))
                            .unwrap_or(&t.url)
                            .to_string()
                    }
                } else {
                    t.title.clone()
                };
                SlintTab {
                    id: SharedString::from(t.id.as_str()),
                    title: SharedString::from(title),
                    active: active_id == Some(t.id.as_str()),
                    pinned: t.pinned,
                    discarded: t.lifecycle == TabLifecycle::Discarded,
                    frozen: t.lifecycle == TabLifecycle::Frozen,
                    has_audio: t.has_audio,
                    is_private: t.private,
                }
            })
            .collect();
        self.ui.set_tabs(ModelRc::new(VecModel::from(tab_models)));

        let active_url = active_id
            .and_then(|id| state.tab(id))
            .map(|t| t.url.as_str())
            .unwrap_or(NEW_TAB_URL);
        let omnibox_val = if active_url == NEW_TAB_URL {
            ""
        } else {
            active_url
        };
        if force_omnibox
            || !self.ui.invoke_omnibox_has_focus()
            || self.last_synced_url != omnibox_val
        {
            self.ui.set_omnibox_text(SharedString::from(omnibox_val));
            self.last_synced_url = omnibox_val.to_string();
        }
        self.ui.set_is_https(active_url.starts_with("https://"));
        self.ui.set_showing_web(showing_web);
        self.ui.set_panel_open(panel_open);
        self.ui.set_private_mode(state.private_mode());

        let (short, name) = engine_meta(state.search_engine());
        self.ui.set_engine_id(SharedString::from(state.search_engine()));
        self.ui.set_engine_short(SharedString::from(short));
        self.ui.set_engine_name(SharedString::from(name));

        let yt_avail = app_state::extract_youtube_video_id(active_url).is_some();
        let yt_cine = app_state::is_youtube_cine_url(active_url);
        self.ui.set_youtube_available(yt_avail);
        self.ui.set_youtube_cine_active(yt_cine);

        self.needs_present = true;
    }

    pub fn resize(&mut self, phys_w: u32, phys_h: u32, scale_factor: f64) {
        let w = phys_w.max(1);
        let h = phys_h.max(1);
        let scale = scale_factor.max(0.5);
        if w == self.buf_w && h == self.buf_h && (scale - self.scale_factor).abs() < 0.001 {
            return;
        }
        self.buf_w = w;
        self.buf_h = h;
        self.scale_factor = scale;
        self.buffer
            .resize((w as usize) * (h as usize), BgraPixel::from_rgb(9, 11, 16));
        self.sw_window.set_size(PhysicalSize::new(w, h));
        self.sw_window.dispatch_event(SlintWinEvent::ScaleFactorChanged {
            scale_factor: scale as f32,
        });
        self.sw_window.request_redraw();
        self.needs_present = true;
    }

    /// Traduce eventos `tao 0.30` hacia Slint y devuelve atajos globales si aplican.
    pub fn handle_tao_event(
        &mut self,
        event: &TaoWindowEvent<'_>,
        window: &tao::window::Window,
    ) -> Option<SlintAction> {
        let scale = self.scale_factor as f32;
        match event {
            TaoWindowEvent::Focused(focused) => {
                self.notify_host_focused(*focused);
                None
            }
            TaoWindowEvent::CursorMoved { position, .. } => {
                let x = (position.x as f32) / scale;
                let y = (position.y as f32) / scale;
                self.cursor_pos = (x, y);
                self.sw_window.dispatch_event(SlintWinEvent::PointerMoved {
                    position: LogicalPosition::new(x, y),
                });
                None
            }
            TaoWindowEvent::CursorLeft { .. } => {
                self.sw_window.dispatch_event(SlintWinEvent::PointerExited);
                None
            }
            TaoWindowEvent::MouseInput { state, button, .. } => {
                let btn = match button {
                    MouseButton::Left => PointerEventButton::Left,
                    MouseButton::Right => PointerEventButton::Right,
                    MouseButton::Middle => PointerEventButton::Middle,
                    _ => PointerEventButton::Other,
                };
                let position = LogicalPosition::new(self.cursor_pos.0, self.cursor_pos.1);
                let ev = match state {
                    ElementState::Pressed => {
                        focus_host_window(window);
                        self.notify_host_focused(true);
                        SlintWinEvent::PointerPressed { position, button: btn }
                    }
                    ElementState::Released => {
                        SlintWinEvent::PointerReleased { position, button: btn }
                    }
                    _ => return None,
                };
                self.sw_window.dispatch_event(ev);
                self.needs_present = true;
                None
            }
            TaoWindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (*x * 32.0, *y * 32.0),
                    MouseScrollDelta::PixelDelta(pos) => {
                        ((pos.x as f32) / scale, (pos.y as f32) / scale)
                    }
                    _ => (0.0, 0.0),
                };
                self.sw_window.dispatch_event(SlintWinEvent::PointerScrolled {
                    position: LogicalPosition::new(self.cursor_pos.0, self.cursor_pos.1),
                    delta_x: dx,
                    delta_y: dy,
                });
                self.needs_present = true;
                None
            }
            TaoWindowEvent::ModifiersChanged(mods) => {
                let prev = self.modifiers;
                self.modifiers = *mods;
                for (flag, skey) in [
                    (ModifiersState::CONTROL, SlintKey::Control),
                    (ModifiersState::SHIFT, SlintKey::Shift),
                    (ModifiersState::ALT, SlintKey::Alt),
                ] {
                    if !prev.contains(flag) && mods.contains(flag) {
                        self.sw_window
                            .dispatch_event(SlintWinEvent::KeyPressed { text: skey.into() });
                    } else if prev.contains(flag) && !mods.contains(flag) {
                        self.sw_window
                            .dispatch_event(SlintWinEvent::KeyReleased { text: skey.into() });
                    }
                }
                None
            }
            TaoWindowEvent::KeyboardInput {
                event: key_event, ..
            } => {
                let pressed = key_event.state == ElementState::Pressed;
                let ctrl = self.modifiers.control_key() || self.modifiers.super_key();
                let shift = self.modifiers.shift_key();
                let alt = self.modifiers.alt_key();

                if pressed {
                    if matches!(key_event.logical_key, TaoKey::F5) {
                        return Some(SlintAction::Reload);
                    }
                    if matches!(key_event.logical_key, TaoKey::F3) && self.is_find_open() {
                        let q = self.find_text();
                        return Some(if shift {
                            SlintAction::FindPrev(q)
                        } else {
                            SlintAction::FindNext(q)
                        });
                    }
                    if matches!(key_event.logical_key, TaoKey::Escape) {
                        return Some(SlintAction::Escape);
                    }
                    if alt && !ctrl {
                        if matches!(key_event.logical_key, TaoKey::ArrowLeft) {
                            return Some(SlintAction::Back);
                        }
                        if matches!(key_event.logical_key, TaoKey::ArrowRight) {
                            return Some(SlintAction::Forward);
                        }
                    }
                    if ctrl && !alt {
                        if let TaoKey::Character(ch) = key_event.logical_key {
                            let lower = ch.to_ascii_lowercase();
                            if shift && lower == "t" {
                                return Some(SlintAction::ReopenClosedTab);
                            }
                            if shift && lower == "a" {
                                return Some(SlintAction::OpenPanel {
                                    panel: "ai".to_string(),
                                    tab: None,
                                });
                            }
                            match lower.as_str() {
                                "l" | "k" => return Some(SlintAction::FocusOmnibox),
                                "f" => return Some(SlintAction::FindOpen),
                                "t" => return Some(SlintAction::NewTab),
                                "w" => return Some(SlintAction::CloseActiveTab),
                                "r" => return Some(SlintAction::Reload),
                                "d" => return Some(SlintAction::ToggleBookmark),
                                "=" | "+" => return Some(SlintAction::Zoom("in".to_string())),
                                "-" => return Some(SlintAction::Zoom("out".to_string())),
                                "0" => return Some(SlintAction::Zoom("reset".to_string())),
                                "`" => {
                                    return Some(SlintAction::OpenPanel {
                                        panel: "console".to_string(),
                                        tab: None,
                                    });
                                }
                                _ => {}
                            }
                        }
                    }
                }

                if let Some(slint_text) =
                    map_tao_key_to_slint(&key_event.logical_key, key_event.text)
                {
                    if pressed && !slint_text.chars().all(|c| c.is_control()) {
                        self.pending_ime_dedup = Some((Instant::now(), slint_text.to_string()));
                    }
                    let ev = if !pressed {
                        SlintWinEvent::KeyReleased { text: slint_text }
                    } else if key_event.repeat {
                        SlintWinEvent::KeyPressRepeated { text: slint_text }
                    } else {
                        SlintWinEvent::KeyPressed { text: slint_text }
                    };
                    self.sw_window.dispatch_event(ev);
                    self.needs_present = true;
                }
                None
            }
            TaoWindowEvent::ReceivedImeText(txt) => {
                let ctrl_only = self.modifiers.control_key() && !self.modifiers.alt_key();
                if !ctrl_only
                    && !should_skip_ime_text(&mut self.pending_ime_dedup, txt, Instant::now())
                {
                    let shared = SharedString::from(txt.as_str());
                    self.sw_window.dispatch_event(SlintWinEvent::KeyPressed {
                        text: shared.clone(),
                    });
                    self.sw_window
                        .dispatch_event(SlintWinEvent::KeyReleased { text: shared });
                    self.needs_present = true;
                }
                None
            }
            _ => None,
        }
    }

    /// Renderiza si Slint marcó zonas sucias y hace blit solo de `0..clip_height_phys`
    /// cuando hay un WebView hijo visible abajo (evita parpadeo sobre YouTube).
    #[cfg(windows)]
    pub fn render_and_present_win(
        &mut self,
        window: &tao::window::Window,
        clip_height_phys: Option<u32>,
        force: bool,
    ) {
        slint::platform::update_timers_and_animations();
        let stride = self.buf_w as usize;
        let buf = &mut self.buffer;
        let rendered = self.sw_window.draw_if_needed(|renderer| {
            renderer.render(buf, stride);
        });
        if !should_blit_frame(rendered, force, self.needs_present) {
            return;
        }

        let blit_h = clip_height_phys
            .unwrap_or(self.buf_h)
            .clamp(1, self.buf_h);

        use tao::platform::windows::WindowExtWindows;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Gdi::{
            GetDC, ReleaseDC, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
            DIB_RGB_COLORS, SRCCOPY,
        };

        let hwnd = HWND(window.hwnd() as *mut std::ffi::c_void);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: self.buf_w as i32,
                // Altura negativa = top-down DIB.
                biHeight: -(self.buf_h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: Blits valid BGRA slice of dimensions buf_w x buf_h onto the window client DC.
        unsafe {
            let hdc = GetDC(hwnd);
            if !hdc.is_invalid() {
                let _ = StretchDIBits(
                    hdc,
                    0,
                    0,
                    self.buf_w as i32,
                    blit_h as i32,
                    0,
                    0,
                    self.buf_w as i32,
                    blit_h as i32,
                    Some(self.buffer.as_ptr().cast::<std::ffi::c_void>()),
                    &bmi,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
                let _ = ReleaseDC(hwnd, hdc);
                self.needs_present = false;
            }
        }
    }

    #[cfg(target_os = "linux")]
    pub fn render_and_present_gtk(
        &mut self,
        area: &gtk::DrawingArea,
        surface_buf: &std::sync::Arc<std::sync::Mutex<(u32, u32, Vec<u8>)>>,
        clip_height_phys: Option<u32>,
        force: bool,
    ) {
        use gtk::prelude::WidgetExt;
        slint::platform::update_timers_and_animations();
        let stride = self.buf_w as usize;
        let buf = &mut self.buffer;
        let rendered = self.sw_window.draw_if_needed(|renderer| {
            renderer.render(buf, stride);
        });
        if !should_blit_frame(rendered, force, self.needs_present) {
            return;
        }

        let blit_h = clip_height_phys
            .unwrap_or(self.buf_h)
            .clamp(1, self.buf_h);
        let row_bytes = (self.buf_w as usize) * 4;
        let total_bytes = row_bytes * (blit_h as usize);
        let mut copy = vec![0u8; total_bytes];
        // SAFETY: BgraPixel is #[repr(C)] with 4 u8 fields, matching raw byte slice layout.
        unsafe {
            let src = std::slice::from_raw_parts(self.buffer.as_ptr().cast::<u8>(), total_bytes);
            copy.copy_from_slice(src);
        }
        if let Ok(mut guard) = surface_buf.lock() {
            *guard = (self.buf_w, blit_h, copy);
        }
        let logical_w = ((f64::from(self.buf_w)) / self.scale_factor).round().max(1.0) as i32;
        let logical_h = ((f64::from(blit_h)) / self.scale_factor).round().max(1.0) as i32;
        area.set_size_request(logical_w, logical_h);
        area.queue_draw();
        self.needs_present = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_tao_key_maneja_caracteres_acentos_y_ctrl_sin_controles() {
        assert_eq!(
            map_tao_key_to_slint(&TaoKey::Character("h"), Some("h")),
            Some(SharedString::from("h"))
        );
        assert_eq!(
            map_tao_key_to_slint(&TaoKey::Character("á"), Some("á")),
            Some(SharedString::from("á"))
        );
        // En Windows Ctrl+V llega con text = Some("\u{16}"); no debe pisar "v".
        assert_eq!(
            map_tao_key_to_slint(&TaoKey::Character("v"), Some("\u{16}")),
            Some(SharedString::from("v"))
        );
        let space: SharedString = SlintKey::Space.into();
        assert_eq!(map_tao_key_to_slint(&TaoKey::Space, Some(" ")), Some(space));
        let bk: SharedString = SlintKey::Backspace.into();
        assert_eq!(
            map_tao_key_to_slint(&TaoKey::Backspace, Some("\u{8}")),
            Some(bk)
        );
        assert_eq!(map_tao_key_to_slint(&TaoKey::Control, None), None);
        assert_eq!(map_tao_key_to_slint(&TaoKey::Shift, None), None);
        assert_eq!(map_tao_key_to_slint(&TaoKey::Alt, None), None);
    }

    #[test]
    fn should_skip_ime_text_deduplica_wm_char_y_controles() {
        let t0 = Instant::now();
        let mut pending = Some((t0, "h".to_string()));
        assert!(should_skip_ime_text(
            &mut pending,
            "h",
            t0 + Duration::from_millis(5)
        ));
        assert!(!should_skip_ime_text(
            &mut pending,
            "h",
            t0 + Duration::from_millis(6)
        ));

        let mut pending_space = Some((t0, " ".to_string()));
        assert!(should_skip_ime_text(
            &mut pending_space,
            " ",
            t0 + Duration::from_millis(2)
        ));

        let mut pending_ctrl: Option<(Instant, String)> = None;
        assert!(should_skip_ime_text(&mut pending_ctrl, "\u{8}", t0));
        assert!(should_skip_ime_text(&mut pending_ctrl, "\r", t0));
        assert!(should_skip_ime_text(&mut pending_ctrl, "\u{16}", t0));
        assert!(!should_skip_ime_text(&mut pending_ctrl, "😀", t0));

        let mut pending_expired = Some((t0, "a".to_string()));
        assert!(!should_skip_ime_text(
            &mut pending_expired,
            "a",
            t0 + Duration::from_millis(150)
        ));
    }

    #[test]
    fn should_blit_frame_omite_frames_sin_cambios() {
        assert!(!should_blit_frame(false, false, false));
        assert!(should_blit_frame(true, false, false));
        assert!(should_blit_frame(false, true, false));
        assert!(should_blit_frame(false, false, true));
    }

    #[test]
    fn cursor_move_y_cursor_left_no_fuerzan_blit_sin_zona_sucia() {
        let sw = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        sw.set_size(PhysicalSize::new(32, 32));
        let mut buf = vec![BgraPixel::default(); 32 * 32];
        // Consumir cualquier estado sucio inicial de la ventana vacía.
        let _ = sw.draw_if_needed(|renderer| {
            renderer.render(&mut buf, 32);
        });

        let needs_present = false;
        sw.dispatch_event(SlintWinEvent::PointerMoved {
            position: LogicalPosition::new(12.0, 14.0),
        });
        let rendered_move = sw.draw_if_needed(|renderer| {
            renderer.render(&mut buf, 32);
        });
        assert!(!rendered_move);
        assert!(!should_blit_frame(rendered_move, false, needs_present));

        sw.dispatch_event(SlintWinEvent::PointerExited);
        let rendered_exit = sw.draw_if_needed(|renderer| {
            renderer.render(&mut buf, 32);
        });
        assert!(!rendered_exit);
        assert!(!should_blit_frame(rendered_exit, false, needs_present));
    }
}
