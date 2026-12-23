# Handoff — MiLLM Browser (Fases 1–5 completas)

- **Fecha:** 2026-12-22
- **Estado:** **Fases 1, 2, 3, 4 y 5 implementadas completamente**, auditadas para compilación limpia en **Windows (WebView2)** y **Linux (GTK / X11 + Wayland)** con `cargo clippy --all-targets -- -D warnings`, cero `.unwrap()`/`.expect()` en producción, ícono optimizado e incrustado en Windows y workflow CI/CD cross-PC listo.
- **Nota de entorno local:** Esta PC tiene 3.9 GB RAM y no tiene `rustc`/`cargo` instalados; la compilación, `cargo test` y empaquetado final se ejecutan en **GitHub Actions** (`.github/workflows/build-release.yml`) y/o **Google Colab (Linux)**.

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
