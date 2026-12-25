#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! MiLLM Browser — navegador ultraliviano, local-first y extensible (Fases 1–5).
//!
//! - Fase 1: Core Shell Multi-WebView (`tao` + `wry`), Tab Sleeping real, SQLite, Modo Seguro.
//! - Fase 2: Proxy local HTTP/HTTPS (`127.0.0.1`), motor `net_rules`, SDK `window.MiLLM`, Consola Interna.
//! - Fase 3: Motor de módulos `millm_module.json` v1.0, cuarentena Trial, permisos explícitos y rollback.
//! - Fase 4: Bóveda cifrada AES-256-GCM + Argon2id, cliente IA `/v1/chat/completions`, backup cifrado.
//! - Fase 5: Sandbox WASM (`wasmtime` + fuel + `StoreLimitsBuilder` + Watchdog), telemetría opt-in y feedback.

mod ai_client;
mod core;
mod modules;
mod proxy;
mod sandbox;
mod shell;
mod storage;
mod telemetry;
mod vault;

use std::path::PathBuf;

use crate::core::app_state::{AppState, DEFAULT_MAX_LIVE_TABS, DEFAULT_SLEEP_AFTER_SECS};
use crate::core::console::Console;
use crate::core::safe_mode;
use crate::shell::window::InitialPayload;
use crate::storage::db::Db;

fn main() {
    #[cfg(windows)]
    attach_parent_console_if_cli();
    if let Err(err) = run() {
        eprintln!("MiLLM Browser: error fatal: {err:#}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn attach_parent_console_if_cli() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args
        .iter()
        .any(|a| matches!(a.as_str(), "--help" | "-h" | "--version" | "-V"))
    {
        extern "system" {
            fn AttachConsole(dw_process_id: u32) -> i32;
        }
        const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
        // SAFETY: AttachConsole takes a constant sentinel DWORD and is safe to call once at startup.
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

fn run() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("MiLLM Browser {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return Ok(());
    }

    let now = crate::core::now_unix();
    let data_dir = data_dir()?;
    std::fs::create_dir_all(&data_dir)?;

    // Modo Seguro: --safe-mode / MILLM_SAFE_MODE=1, Shift o 2 salidas rápidas < 10 s.
    let decision =
        safe_mode::startup_decision(&data_dir, &args, shell::window::is_shift_held(), now);

    let mut console = Console::new();
    console.info(
        format!(
            "MiLLM Browser {} iniciado · datos: {}",
            env!("CARGO_PKG_VERSION"),
            data_dir.display()
        ),
        now,
    );
    if decision.safe_mode {
        console.warn(
            format!(
                "Modo Seguro activo: {}. No se cargan módulos.",
                decision.reason
            ),
            now,
        );
    } else {
        console.info(
            "Perfil local listo: proxy net_rules, motor de módulos, bóveda cifrada y sandbox WASM.",
            now,
        );
    }

    let db_path = data_dir.join("millm-browser.sqlite3");
    let db = Db::open(&db_path).map_err(|err| {
        anyhow::anyhow!(
            "no se pudo abrir la base SQLite {}: {err}",
            db_path.display()
        )
    })?;

    let mut state = AppState::new();
    state.sleep_after_secs = db
        .get_setting("sleep_after_secs")
        .ok()
        .flatten()
        .and_then(|v| v.parse::<u64>().ok())
        .map(|s| s.clamp(30, 7_200))
        .unwrap_or(DEFAULT_SLEEP_AFTER_SECS);
    state.max_live_tabs = db
        .get_setting("max_live_tabs")
        .ok()
        .flatten()
        .and_then(|v| v.parse::<usize>().ok())
        .map(|n| n.clamp(1, 12))
        .unwrap_or(DEFAULT_MAX_LIVE_TABS);
    if let Ok(Some(engine)) = db.get_setting("search_engine") {
        state.set_search_engine(&engine);
    }

    // Configurar flags de bajo consumo GPU/RAM en WebView2 / WebKit2GTK antes de iniciar hilos.
    let gpu_mode = db
        .get_setting("gpu_mode")
        .ok()
        .flatten()
        .unwrap_or_else(|| "eco".to_string());
    shell::window::apply_startup_webview_flags(&gpu_mode);

    // URL posicional opcional: `millm-browser https://example.com`.
    let start_url = args.iter().find(|a| !a.starts_with("--")).cloned();

    let payload = InitialPayload {
        state,
        console,
        db,
        data_dir,
        crash_state: decision.state,
        safe_mode: decision.safe_mode,
        start_url,
    };

    shell::window::run(payload)
}

fn data_dir() -> anyhow::Result<PathBuf> {
    if let Ok(custom) = std::env::var("MILLM_BROWSER_DATA_DIR") {
        if !custom.trim().is_empty() {
            return Ok(PathBuf::from(custom));
        }
    }
    if let Some(dirs) = directories::ProjectDirs::from("dev", "MiLLM", "MiLLM-Browser") {
        return Ok(dirs.data_local_dir().to_path_buf());
    }
    Ok(std::env::temp_dir().join("millm-browser"))
}

fn print_help() {
    println!(
        "MiLLM Browser {} — navegador ultraliviano, local-first y extensible\n\n\
         Uso:\n  millm-browser [OPCIONES] [URL]\n\n\
         Opciones:\n  --safe-mode   Inicia en Modo Seguro (sin cargar módulos)\n  --version     Muestra la versión\n  --help        Muestra esta ayuda\n\n\
         Variables de entorno:\n  MILLM_BROWSER_DATA_DIR  Carpeta de datos (SQLite, bóveda y módulos)\n  MILLM_SAFE_MODE=1       Fuerza Modo Seguro",
        env!("CARGO_PKG_VERSION")
    );
}
