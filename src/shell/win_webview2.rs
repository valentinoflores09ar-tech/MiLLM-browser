//! Integración nativa de bajo nivel con Microsoft Edge WebView2 (Windows) y
//! fallbacks livianos para Linux (GTK/WebKitGTK).
//!
//! Implementa las optimizaciones Fase 1 (estilo LiteBrowser):
//! - Congelamiento real en segundo plano (`SetIsVisible(false)` + `TrySuspend()` o
//!   `SetMemoryUsageTargetLevel(LOW)` cuando reproduce audio).
//! - Descarte real (`ICoreWebView2Controller::Close()` -> 0 MB RAM).
//! - Detección nativa de audio activo (`ICoreWebView2_8::IsDocumentPlayingAudio`).
//! - Bloqueo en capa de red (`ICoreWebView2::WebResourceRequested`) con respuesta 403 vacía.
//! - Enumeración de PIDs (`ICoreWebView2Environment8::GetProcessInfos`), medición real
//!   de Working Set (`GetProcessMemoryInfo`) y recorte (`SetProcessWorkingSetSize`).

use std::sync::atomic::AtomicU64;
use std::sync::{Arc, RwLock};

use wry::WebView;

use crate::proxy::RulesEngine;
use crate::storage::migration::StoredCookie;

#[cfg(windows)]
mod imp {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, RwLock};

    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Cookie, ICoreWebView2_19, ICoreWebView2_2, ICoreWebView2_3, ICoreWebView2_8,
        ICoreWebView2Environment8, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
    };
    use webview2_com::{
        take_pwstr, GetCookiesCompletedHandler, TrySuspendCompletedHandler,
        WebResourceRequestedEventHandler,
    };
    use windows::Win32::Foundation::{CloseHandle, BOOL};
    use windows::Win32::System::Com::IStream;
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcessId, OpenProcess, SetProcessWorkingSetSize,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_VM_READ,
    };
    use windows::Win32::System::WinRT::EventRegistrationToken;
    use windows_core::{w, Interface, HSTRING, PWSTR};
    use wry::{WebView, WebViewExtWindows};

    use crate::proxy::RulesEngine;
    use crate::storage::migration::StoredCookie;

    pub fn freeze_webview(wv: &WebView, playing_audio: bool) {
        let controller = wv.controller();
        // SAFETY: WebView2 COM methods are called on the UI thread owning the controller.
        unsafe {
            let _ = controller.SetIsVisible(false);
            let Ok(core) = controller.CoreWebView2() else {
                return;
            };
            if playing_audio {
                // Microsoft recomienda no mezclar TrySuspend con SetMemoryUsageTargetLevel:
                // con audio activo bajamos prioridad de memoria sin congelar el pipeline multimedia.
                if let Ok(core19) = core.cast::<ICoreWebView2_19>() {
                    let _ = core19
                        .SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
                }
            } else if let Ok(core3) = core.cast::<ICoreWebView2_3>() {
                let handler = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
                let _ = core3.TrySuspend(&handler);
            } else if let Ok(core19) = core.cast::<ICoreWebView2_19>() {
                let _ =
                    core19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
            }
        }
    }

    pub fn unfreeze_webview(wv: &WebView) {
        let controller = wv.controller();
        // SAFETY: WebView2 COM methods are called on the UI thread owning the controller.
        unsafe {
            if let Ok(core) = controller.CoreWebView2() {
                if let Ok(core3) = core.cast::<ICoreWebView2_3>() {
                    let _ = core3.Resume();
                }
                if let Ok(core19) = core.cast::<ICoreWebView2_19>() {
                    let _ = core19
                        .SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
                }
            }
            let _ = controller.SetIsVisible(true);
        }
    }

    pub fn is_playing_audio(wv: &WebView) -> bool {
        let controller = wv.controller();
        // SAFETY: Queries audio playback flag on the UI thread owning the controller.
        unsafe {
            let Ok(core) = controller.CoreWebView2() else {
                return false;
            };
            let Ok(core8) = core.cast::<ICoreWebView2_8>() else {
                return false;
            };
            let mut playing = BOOL(0);
            if core8.IsDocumentPlayingAudio(&mut playing).is_ok() {
                playing.as_bool()
            } else {
                false
            }
        }
    }

    pub fn close_webview(wv: WebView) {
        let controller = wv.controller();
        // SAFETY: Explicitly closes the WebView2 controller on the UI thread before dropping.
        unsafe {
            let _ = controller.Close();
        }
        drop(wv);
    }

    pub fn reload_webview(wv: &WebView) -> bool {
        let controller = wv.controller();
        // SAFETY: Calls ICoreWebView2::Reload on the UI thread owning the controller.
        unsafe {
            let Ok(core) = controller.CoreWebView2() else {
                return false;
            };
            core.Reload().is_ok()
        }
    }

    pub fn go_back_webview(wv: &WebView) -> bool {
        let controller = wv.controller();
        // SAFETY: Checks CanGoBack and calls GoBack on the UI thread owning the controller.
        unsafe {
            let Ok(core) = controller.CoreWebView2() else {
                return false;
            };
            let mut can_go_back = BOOL(0);
            if core.CanGoBack(&mut can_go_back).is_ok() && can_go_back.as_bool() {
                core.GoBack().is_ok()
            } else {
                false
            }
        }
    }

    pub fn go_forward_webview(wv: &WebView) -> bool {
        let controller = wv.controller();
        // SAFETY: Checks CanGoForward and calls GoForward on the UI thread owning the controller.
        unsafe {
            let Ok(core) = controller.CoreWebView2() else {
                return false;
            };
            let mut can_go_forward = BOOL(0);
            if core.CanGoForward(&mut can_go_forward).is_ok() && can_go_forward.as_bool() {
                core.GoForward().is_ok()
            } else {
                false
            }
        }
    }

    pub fn current_url(wv: &WebView) -> Option<String> {
        let controller = wv.controller();
        // SAFETY: Queries ICoreWebView2::Source and frees the returned PWSTR via take_pwstr.
        unsafe {
            let core = controller.CoreWebView2().ok()?;
            let mut uri_ptr = PWSTR::null();
            if core.Source(&mut uri_ptr).is_ok() && !uri_ptr.is_null() {
                Some(take_pwstr(uri_ptr))
            } else {
                None
            }
        }
    }

    pub fn attach_network_blocker(
        wv: &WebView,
        rules: Arc<RwLock<RulesEngine>>,
        blocked_counter: Arc<AtomicU64>,
    ) -> bool {
        let controller = wv.controller();
        // SAFETY: Registers WebResourceRequested filter and handler on the UI thread.
        unsafe {
            let Ok(core) = controller.CoreWebView2() else {
                return false;
            };
            let Ok(core2) = core.cast::<ICoreWebView2_2>() else {
                return false;
            };
            let Ok(env) = core2.Environment() else {
                return false;
            };
            if core
                .AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)
                .is_err()
            {
                return false;
            }
            let mut token = EventRegistrationToken::default();
            let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let Ok(req) = args.Request() else {
                    return Ok(());
                };
                let mut uri_ptr = PWSTR::null();
                if req.Uri(&mut uri_ptr).is_err() || uri_ptr.is_null() {
                    return Ok(());
                }
                let uri = take_pwstr(uri_ptr);
                if !(uri.starts_with("http://") || uri.starts_with("https://")) {
                    return Ok(());
                }
                let is_blocked = match rules.read() {
                    Ok(guard) => guard.match_url(&uri).is_some(),
                    Err(poisoned) => poisoned.into_inner().match_url(&uri).is_some(),
                };
                if is_blocked {
                    blocked_counter.fetch_add(1, Ordering::Relaxed);
                    if let Ok(resp) = env.CreateWebResourceResponse(
                        None::<&IStream>,
                        403,
                        w!("Blocked"),
                        w!("Content-Type: text/plain\r\n"),
                    ) {
                        let _ = args.SetResponse(&resp);
                    }
                }
                Ok(())
            }));
            core.add_WebResourceRequested(&handler, &mut token).is_ok()
        }
    }

    pub fn collect_webview_pids(wv: &WebView) -> Vec<u32> {
        let controller = wv.controller();
        let mut pids = Vec::new();
        // SAFETY: Queries WebView2 environment process infos on the UI thread.
        unsafe {
            let Ok(core) = controller.CoreWebView2() else {
                return pids;
            };
            let Ok(core2) = core.cast::<ICoreWebView2_2>() else {
                return pids;
            };
            let Ok(env) = core2.Environment() else {
                return pids;
            };
            let Ok(env8) = env.cast::<ICoreWebView2Environment8>() else {
                return pids;
            };
            let Ok(collection) = env8.GetProcessInfos() else {
                return pids;
            };
            let mut count = 0u32;
            if collection.Count(&mut count).is_err() {
                return pids;
            }
            for i in 0..count {
                if let Ok(info) = collection.GetValueAtIndex(i) {
                    let mut pid = 0i32;
                    if info.ProcessId(&mut pid).is_ok() && pid > 0 {
                        pids.push(pid as u32);
                    }
                }
            }
        }
        pids
    }

    pub fn trim_working_sets(extra_pids: &[u32]) -> usize {
        let mut unique = HashSet::new();
        // SAFETY: GetCurrentProcessId has no preconditions.
        unsafe {
            unique.insert(GetCurrentProcessId());
        }
        for &pid in extra_pids {
            if pid > 0 {
                unique.insert(pid);
            }
        }

        let mut trimmed = 0usize;
        for pid in unique {
            // SAFETY: Opens process with minimal quota rights, trims its working set, then closes handle.
            unsafe {
                let Ok(handle) = OpenProcess(
                    PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION,
                    false,
                    pid,
                ) else {
                    continue;
                };
                if SetProcessWorkingSetSize(handle, usize::MAX, usize::MAX).is_ok() {
                    trimmed += 1;
                }
                let _ = CloseHandle(handle);
            }
        }
        trimmed
    }

    pub fn measure_total_ram_mb(extra_pids: &[u32]) -> (f64, usize) {
        let mut unique = HashSet::new();
        // SAFETY: GetCurrentProcessId has no preconditions.
        unsafe {
            unique.insert(GetCurrentProcessId());
        }
        for &pid in extra_pids {
            if pid > 0 {
                unique.insert(pid);
            }
        }

        let mut total_bytes: u64 = 0;
        let mut counted: usize = 0;
        for pid in unique {
            // SAFETY: Opens process read-only, queries memory counters into properly sized struct, closes handle.
            unsafe {
                let Ok(handle) =
                    OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid)
                else {
                    continue;
                };
                let mut pmc = PROCESS_MEMORY_COUNTERS_EX::default();
                let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
                pmc.cb = size;
                let ok = GetProcessMemoryInfo(
                    handle,
                    (&mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
                    size,
                )
                .is_ok();
                let _ = CloseHandle(handle);
                if ok {
                    total_bytes = total_bytes.saturating_add(pmc.WorkingSetSize as u64);
                    counted += 1;
                }
            }
        }
        let mb = (total_bytes as f64) / (1024.0 * 1024.0);
        ((mb * 10.0).round() / 10.0, counted)
    }

    pub fn export_all_cookies(wv: &WebView) -> anyhow::Result<Vec<StoredCookie>> {
        let controller = wv.controller();
        // SAFETY: Queries CookieManager on the UI thread owning the WebView2 controller.
        let cookie_manager = unsafe {
            let core = controller
                .CoreWebView2()
                .map_err(|e| anyhow::anyhow!("CoreWebView2 no disponible: {e}"))?;
            let core2 = core
                .cast::<ICoreWebView2_2>()
                .map_err(|e| anyhow::anyhow!("ICoreWebView2_2 no disponible: {e}"))?;
            core2
                .CookieManager()
                .map_err(|e| anyhow::anyhow!("CookieManager no disponible: {e}"))?
        };
        let (tx, rx) = std::sync::mpsc::channel();
        // SAFETY: Runs GetCookies async operation using webview2-com helper pumping STA messages.
        let res = GetCookiesCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| unsafe {
                cookie_manager.GetCookies(w!(""), &handler)?;
                Ok(())
            }),
            Box::new(move |hresult, list| {
                hresult?;
                let mut out = Vec::new();
                if let Some(list) = list {
                    unsafe {
                        let mut count = 0u32;
                        list.Count(&mut count)?;
                        for i in 0..count {
                            let cookie: ICoreWebView2Cookie = list.GetValueAtIndex(i)?;
                            let mut name_ptr = PWSTR::null();
                            let mut val_ptr = PWSTR::null();
                            let mut dom_ptr = PWSTR::null();
                            let mut path_ptr = PWSTR::null();
                            let _ = cookie.Name(&mut name_ptr);
                            let _ = cookie.Value(&mut val_ptr);
                            let _ = cookie.Domain(&mut dom_ptr);
                            let _ = cookie.Path(&mut path_ptr);
                            let mut expires = 0.0f64;
                            let _ = cookie.Expires(&mut expires);
                            let mut secure = BOOL(0);
                            let _ = cookie.IsSecure(&mut secure);
                            let mut http_only = BOOL(0);
                            let _ = cookie.IsHttpOnly(&mut http_only);
                            let name = if name_ptr.is_null() {
                                String::new()
                            } else {
                                take_pwstr(name_ptr)
                            };
                            let value = if val_ptr.is_null() {
                                String::new()
                            } else {
                                take_pwstr(val_ptr)
                            };
                            let domain = if dom_ptr.is_null() {
                                String::new()
                            } else {
                                take_pwstr(dom_ptr)
                            };
                            let path = if path_ptr.is_null() {
                                "/".to_string()
                            } else {
                                take_pwstr(path_ptr)
                            };
                            if !name.is_empty() && !domain.is_empty() {
                                out.push(StoredCookie {
                                    name,
                                    value,
                                    domain,
                                    path,
                                    expires_unix: (expires.is_finite() && expires > 0.0)
                                        .then_some(expires),
                                    is_secure: secure.as_bool(),
                                    is_http_only: http_only.as_bool(),
                                    same_site: None,
                                });
                            }
                        }
                    }
                }
                let _ = tx.send(out);
                Ok(())
            }),
        );
        if let Err(err) = res {
            anyhow::bail!("no se pudieron leer cookies de WebView2: {err}");
        }
        Ok(rx.try_recv().unwrap_or_default())
    }

    pub fn import_cookies(wv: &WebView, cookies: &[StoredCookie]) -> usize {
        let controller = wv.controller();
        // SAFETY: Inserts validated cookies via CookieManager on the UI thread.
        unsafe {
            let Ok(core) = controller.CoreWebView2() else {
                return 0;
            };
            let Ok(core2) = core.cast::<ICoreWebView2_2>() else {
                return 0;
            };
            let Ok(cm) = core2.CookieManager() else {
                return 0;
            };
            let mut count = 0usize;
            for c in cookies {
                if c.name.trim().is_empty() || c.domain.trim().is_empty() {
                    continue;
                }
                let path = if c.path.trim().is_empty() {
                    "/"
                } else {
                    c.path.trim()
                };
                let Ok(cookie) = cm.CreateCookie(
                    &HSTRING::from(c.name.trim()),
                    &HSTRING::from(c.value.as_str()),
                    &HSTRING::from(c.domain.trim()),
                    &HSTRING::from(path),
                ) else {
                    continue;
                };
                let _ = cookie.SetIsSecure(BOOL::from(c.is_secure));
                let _ = cookie.SetIsHttpOnly(BOOL::from(c.is_http_only));
                if let Some(exp) = c.expires_unix.filter(|v| v.is_finite() && *v > 0.0) {
                    let _ = cookie.SetExpires(exp);
                }
                if cm.AddOrUpdateCookie(&cookie).is_ok() {
                    count += 1;
                }
            }
            count
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::sync::atomic::AtomicU64;
    use std::sync::{Arc, RwLock};

    use wry::WebView;

    use crate::proxy::RulesEngine;
    use crate::storage::migration::StoredCookie;

    pub fn freeze_webview(wv: &WebView, _playing_audio: bool) {
        let _ = wv.set_visible(false);
    }

    pub fn unfreeze_webview(wv: &WebView) {
        let _ = wv.set_visible(true);
    }

    pub fn is_playing_audio(_wv: &WebView) -> bool {
        false
    }

    pub fn close_webview(wv: WebView) {
        drop(wv);
    }

    pub fn reload_webview(wv: &WebView) -> bool {
        wv.evaluate_script("window.location.reload();").is_ok()
    }

    pub fn go_back_webview(wv: &WebView) -> bool {
        wv.evaluate_script("window.history.back();").is_ok()
    }

    pub fn go_forward_webview(wv: &WebView) -> bool {
        wv.evaluate_script("window.history.forward();").is_ok()
    }

    pub fn current_url(wv: &WebView) -> Option<String> {
        wv.url().ok()
    }

    pub fn attach_network_blocker(
        _wv: &WebView,
        _rules: Arc<RwLock<RulesEngine>>,
        _blocked_counter: Arc<AtomicU64>,
    ) -> bool {
        false
    }

    pub fn collect_webview_pids(_wv: &WebView) -> Vec<u32> {
        Vec::new()
    }

    pub fn trim_working_sets(_extra_pids: &[u32]) -> usize {
        0
    }

    pub fn measure_total_ram_mb(_extra_pids: &[u32]) -> (f64, usize) {
        #[cfg(target_os = "linux")]
        {
            if let Ok(raw) = std::fs::read_to_string("/proc/self/statm") {
                if let Some(rss_pages) = raw
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.parse::<u64>().ok())
                {
                    let mb = (rss_pages as f64 * 4096.0) / (1024.0 * 1024.0);
                    return ((mb * 10.0).round() / 10.0, 1);
                }
            }
        }
        (0.0, 1)
    }

    pub fn export_all_cookies(_wv: &WebView) -> anyhow::Result<Vec<StoredCookie>> {
        Ok(Vec::new())
    }

    pub fn import_cookies(_wv: &WebView, _cookies: &[StoredCookie]) -> usize {
        0
    }
}

pub fn freeze_webview(wv: &WebView, playing_audio: bool) {
    imp::freeze_webview(wv, playing_audio);
}

pub fn unfreeze_webview(wv: &WebView) {
    imp::unfreeze_webview(wv);
}

pub fn is_playing_audio(wv: &WebView) -> bool {
    imp::is_playing_audio(wv)
}

pub fn close_webview(wv: WebView) {
    imp::close_webview(wv);
}

pub fn reload_webview(wv: &WebView) -> bool {
    imp::reload_webview(wv)
}

pub fn go_back_webview(wv: &WebView) -> bool {
    imp::go_back_webview(wv)
}

pub fn go_forward_webview(wv: &WebView) -> bool {
    imp::go_forward_webview(wv)
}

pub fn current_url(wv: &WebView) -> Option<String> {
    imp::current_url(wv)
}

pub fn attach_network_blocker(
    wv: &WebView,
    rules: Arc<RwLock<RulesEngine>>,
    blocked_counter: Arc<AtomicU64>,
) -> bool {
    imp::attach_network_blocker(wv, rules, blocked_counter)
}

pub fn collect_webview_pids(wv: &WebView) -> Vec<u32> {
    imp::collect_webview_pids(wv)
}

pub fn trim_working_sets(extra_pids: &[u32]) -> usize {
    imp::trim_working_sets(extra_pids)
}

pub fn measure_total_ram_mb(extra_pids: &[u32]) -> (f64, usize) {
    imp::measure_total_ram_mb(extra_pids)
}

pub fn export_all_cookies(wv: &WebView) -> anyhow::Result<Vec<StoredCookie>> {
    imp::export_all_cookies(wv)
}

pub fn import_cookies(wv: &WebView, cookies: &[StoredCookie]) -> usize {
    imp::import_cookies(wv, cookies)
}
