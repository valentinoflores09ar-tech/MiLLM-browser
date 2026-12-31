# Handoff — MiLLM Browser (v2.1.0 · Fase 1A: Slint sin blits en reposo, FindBar, Autocompletado SQLite y Polling Adaptativo)

- **Fecha:** 2026-12-31
- **Estado:** **Fases 1–5 + v2.0.x (UI nativa Slint, WebView2 perezoso, Cine 200M, migración de datos/cookies, fixes Win32 de foco/WM_CHAR/Reload/LAN) + v2.1.0 (Fase 1A)** implementados para compilación limpia en **Windows (WebView2)** y **Linux (GTK / X11 + Wayland)** con `cargo clippy --all-targets -- -D warnings`, cero `.unwrap()`/`.expect()` en producción.
- **Novedades v2.1.0 (Fase 1A):**
  - **Slint sin blits innecesarios:** eliminados los `self.needs_present = true` incondicionales en `CursorMoved` y `CursorLeft`; `render_and_present_win` y `render_and_present_gtk` usan el `bool` devuelto por `MinimalSoftwareWindow::draw_if_needed` (vía `should_blit_frame`) y reinician `needs_present = false` solo tras copiar/blitear. Incluye tests unitarios en `src/shell/slint_chrome.rs`.
  - **Iconos vectoriales `Path` (cero tofu con `Lato-Regular.ttf`):** reemplazados los glifos ausentes (`★`, `⌕`, `↻`, `♪`, además de chevrons del `FindBar`) por componentes `Path` SVG en `ui/chrome.slint` (`SearchIcon`, `StarIcon`, `ReloadIcon`, `AudioIcon`, `ChevronUpIcon`, `ChevronDownIcon`).
  - **Búsqueda en página nativa (`Ctrl+F`, `F3`/`Shift+F3`, `Escape`):** `FindBar` colapsable siempre en scope (evita errores de scope en `find-input.focus()`), conectado mediante `SlintAction::{FindOpen, FindNext, FindPrev, FindClose}` reutilizando `find_in_active_tab` junto con `UiMessage::FindInPage`.
  - **Autocompletado de Omnibox (≤ 5 ítems desde SQLite):** `Db::search_suggestions` (marcadores primero, luego historial reciente, deduplicado por URL, escape seguro de `LIKE`), debounce de `120 ms` en `BrowserShell`, tira superior integrada en `chrome-top-height` para visibilidad sobre WebView2 sin conflicto de z-order HWND.
  - **Polling de memoria adaptativo y limpieza de paneles:** `MEMORY_POLL_INTERVAL_ACTIVE` (`4 s` con foco y WebView2 vivo) y `MEMORY_POLL_INTERVAL_IDLE` (`15 s` sin foco o minimizado); con `0` instancias WebView2 (`panel_webview` y `tab_views` vacíos) el timer omite por completo el polling Win32 PID/COM. `close_panel` limpia sugerencias, suelta `panel_webview = None`, cierra el controller WebView2 y recorta working set inmediatamente.
  - **Regresiones v2.0.4/v2.0.5 preservadas:** deduplicación `WM_CHAR` / `ReceivedImeText`, foco Win32 `SetFocus`, `Reload`/`Back`/`Forward` nativos con `as_deref()`, URLs LAN y Modo Cine 200M intactos.
- **Novedades v1.2 (histórico):**
  - **Eco GPU & RAM (< 4 GB):** un único `WebContext` compartido (`wv_profile`) para Chrome UI + pestañas normales (elimina el segundo árbol `msedgewebview2.exe` y el segundo `--type=gpu-process`), contextos perezosos (`wv_private`, `wv_content_proxy`), flags WebView2 `--process-per-site --renderer-process-limit=3 --enable-quic`, forzado de `H.264` por hardware en YouTube (sin `AV1/VP9` ni `#cinematics` canvas 60fps), ventana ajustada y centrada en monitores `1600×900` y Tab Sleeping por defecto en `120 s`.
  - **Red Directa HTTP/3 QUIC + Escudo Nativo:** sin cuello de botella de proxy TCP loopback por defecto (proxy TCP de `64 KiB` disponible opt-in en Ajustes); Escudo Anti-Ads/Trackers de 26 dominios integrado en `with_navigation_handler` + `fetch`/`XHR`/`sendBeacon` en `ui/sdk.js`.
  - **Copiloto Multi-IA + Lienzo Vivo (`IA · Lienzo`):** almacén rápido cifrado (`AES-256-GCM` en `quick_ai.millm.enc`) con soporte simultáneo de API Keys para **DeepSeek**, **Claude (Anthropic `/v1/messages` nativo)**, **OpenAI**, **Gemini**, **OpenRouter**, **Groq**, **Mistral**, **xAI (Grok)** y motores locales (**MiLLM Studio `:7860`**, **Ollama**, **llama.cpp**); personalización visual en vivo del navegador (`CanvasPatch` con botón *Deshacer* y presets en 1 clic), lectura de pestaña activa y activación de módulos `millm_module.json` en 1 clic.
  - **Esenciales del navegador:** selector multi-motor (`Google`, `YouTube`, `DuckDuckGo`, `GitHub`, `Wikipedia`, `Bing`) + bangs (`!g`, `!yt`, `!ddg`, `!gh`, `!w`, `!b`), marcadores SQLite (`Ctrl+D` + barra `Ctrl+Shift+B`), autocompletado en omnibox, reabrir pestaña cerrada (`Ctrl+Shift+T`), búsqueda en página (`Ctrl+F`) y zoom (`Ctrl +`/`-`/`0`).
- **Nota de entorno local:** Esta PC tiene 3.9 GB RAM y no tiene `rustc`/`cargo` instalados; la compilación, `cargo test` y empaquetado final se ejecutan en **GitHub Actions** (`.github/workflows/build-release.yml`) y/o **Google Colab (`notebooks/MiLLM_Build_All_Colab.ipynb`)**.

---

## Bugs de Fases 1–3 (DeepSeek V4.1 Flash) detectados y corregidos

1. **`src/shell/window.rs` (error de compilación):** `EventLoop::<UserEvent>::new()` no existe en `tao 0.30` para tipos de evento propios; reemplazado por `EventLoopBuilder::<UserEvent>::with_user_event().build()`.
2. **`src/core/app_state.rs` (fallo de test + clippy):** `sleep_tab()` no verificaba `if tab.sleeping { return false; }`, rompiendo el test `sleep_inactive_duerme_solo_inactivas_vencidas`; además se reemplazó `== false` por `!` (`clippy::bool_comparison`).
3. **`src/proxy/server.rs` (13 errores de clippy `-D warnings`):** eliminados los `let _ = write_simple(...).await;` (`clippy::let_unit_value`) y garantizada la cabecera `Host:` al reconstruir requests HTTP origen.
4. **`src/modules/mod.rs` (error de clippy + imports sin uso):** `modules::handle` tenía 8 argumentos (`clippy::too_many_arguments`); refactorizado con `ModuleHandleCtx<'a>` y eliminados re-exports sin uso.
5. **Dead code en crate binario (`console.rs`, `rules_engine.rs`, `permissions.rs`, `db.rs`, `manager.rs`):** métodos no usados en producción fueron cableados a la UI/subsistemas o marcados `#[cfg(test)]` / limpiados para compilar con cero warnings bajo `-D warnings`.
6. **Privacidad en historial (`src/shell/window.rs`):** antes se guardaba historial también en modo privado; ahora el historial SQLite omite toda pestaña privada (`tab.private`).
7. **Aislamiento del SDK (`src/shell/window.rs`):** antes `ui/sdk.js` se inyectaba en el WebView del Chrome; ahora se inyecta **exclusivamente** en WebViews hijos de contenido.
8. **Log obsoleto en `src/main.rs:64`:** actualizado para reflejar el perfil local completo de Fases 1–5.
9. **Tamaño de variantes en `CoreEvent` (`src/core/ipc.rs`):** variantes grandes (`SandboxRunReport`, `TelemetryStatus`, `BackupSummary`, `FeedbackLink`) envueltas en `Box<T>` para evitar `clippy::large_enum_variant` y reducir huella en RAM.

---

## Arquitectura completa implementada (Fases 1–5)

```text
Cargo.toml                       dependencias auditadas (tao 0.30, wry 0.48, rusqlite 0.32, tokio 1,
                                 aes-gcm 0.10, argon2 0.5, rand 0.8, base64 0.22, zeroize 1,
                                 reqwest 0.12 rustls-tls, wasmtime 27, gtk 0.18 linux, winresource 0.1 win)
build.rs                         incrusta assets/millm-browser.ico en ejecutables Windows (#[cfg(windows)])
assets/icon-512.png              ícono 512x512 optimizado (214 KB, desde 6.18 MB)
assets/millm-browser.ico         ícono multirresolución 16..256 (120 KB)
scripts/generate_icons.py        regenerador reproducible con Pillow
.github/workflows/build-release.yml  CI/CD Windows x64 portable (sin AVX2) + Linux x64 + SHA256SUMS.txt

src/main.rs                      CLI (--safe-mode, --version, --help, URL), SQLite, Modo Seguro
src/core/app_state.rs            pestañas, privadas, títulos y Tab Sleeping
src/core/console.rs              Consola Interna (buffer circular 500 entradas)
src/core/ipc.rs                  contrato IPC JSON completo Fases 1–5 + normalización URL/búsqueda
src/core/safe_mode.rs            Modo Seguro (--safe-mode / MILLM_SAFE_MODE / 2 cierres < 10 s)

src/proxy/rules_engine.rs        motor net_rules (dominio, *.dominio, ||dominio^, globs URL)
src/proxy/server.rs              proxy HTTP/1.1 + CONNECT en 127.0.0.1 (sin MITM)

src/storage/db.rs                SQLite WAL: history, downloads, script_revisions, settings,
                                 module_state, module_kv (+ module_kv_remove + VACUUM INTO snapshot)
src/storage/backup.rs            Fase 4: exportación/importación cifrada AES-256-GCM + Argon2id
                                 (SQLite + net_rules.json + módulos con protección anti path-traversal)

src/vault/crypto.rs              Fase 4: Argon2id (19 MiB, t=2, p=1) + AES-256-GCM + OsRng + Zeroize
src/vault/mod.rs                 Fase 4: Bóveda cifrada vault.millm.enc (API keys jamás salen en claro)

src/ai_client/openai_compat.rs   Fase 4: cliente universal /v1/chat/completions (OpenAI, Gemini, DeepSeek,
                                 OpenRouter, Ollama, llama.cpp, MiLLM Studio :7860) + extractor JSON
                                 tolerante a <think> y markdown + validación estricta a cuarentena Trial
src/ai_client/mod.rs

src/modules/manifest.rs          contrato millm_module.json v1.0 estricto (deny_unknown_fields)
src/modules/permissions.rs       permisos explícitos; críticos cookies:read / net:modify_body bloqueados
src/modules/manager.rs           cuarentena Trial, Trusted, rollback 10 versiones, dom_scripts_for_url
src/modules/prompt_guide.rs      Prompt Guía MiLLM v1.0 embebido
src/modules/mod.rs               despachador IPC de módulos + ModuleHandleCtx

src/sandbox/watchdog.rs          Fase 5: WatchdogLimits (fuel, RAM, timeout), SandboxRegistry Trial->Trusted
src/sandbox/wasm_runner.rs       Fase 5: wasmtime con consume_fuel(true), epoch_interruption(true),
                                 StoreLimitsBuilder (memory_size + trap_on_grow_failure) e hilo watchdog
src/sandbox/mod.rs

src/telemetry/feedback.rs        Fase 5: telemetría sanitizada opt-in (OFF por defecto, sin URLs/cookies/
                                 secretos/rutas/emails) + "Sugerir función" (GitHub Issue prellenado)
src/telemetry/mod.rs

src/shell/window.rs              Multi-WebView real (Windows build_as_child + Linux gtk::Fixed build_gtk),
                                 redimensionado + coordinación de overlays (Ajustes/Consola),
                                 with_incognito, with_proxy_config, Back/Forward/Reload,
                                 inyección real de dom_script + tokens de capacidad para MiLLM.storage.*,
                                 timer real de Tab Sleeping (ControlFlow::WaitUntil + ResumeTimeReached)

ui/sdk.js                        window.MiLLM v1.0 (log, css, storage.get/set/remove con token de módulo)
ui/chrome.html                   Chrome UI completo + botón Modo Privado + Ajustes con 5 pestañas
ui/styles.css                    tema oscuro negro/cian/naranja sin dependencias externas
ui/app.js                        controlador UI completo Fases 1–5 + ResizeObserver Multi-WebView + modo demo
```

---

## Cómo compilar y verificar (GitHub Actions / Google Colab Linux)

### En GitHub Actions
Hacer push a `main` o crear un tag `v0.1.0` ejecuta automáticamente `.github/workflows/build-release.yml`, generando:
- `millm-browser-windows-x64.exe` (portable x86-64 sin requerir AVX2, con ícono incrustado)
- `millm-browser-linux-x64` (con soporte X11 y Wayland vía GTK `gtk::Fixed`)
- `SHA256SUMS.txt`

### En Google Colab (Linux)
```bash
sudo apt-get update && sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libxdo-dev libssl-dev pkg-config
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source "$HOME/.cargo/env"
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
RUSTFLAGS="-C target-cpu=x86-64" cargo build --release
```
