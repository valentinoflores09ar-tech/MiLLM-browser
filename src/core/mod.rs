//! Núcleo de MiLLM Browser: estado de la aplicación, contrato IPC,
//! Modo Seguro y consola interna. Sin dependencias de ventana/WebView.

pub mod app_state;
pub mod console;
pub mod ipc;
pub mod safe_mode;

/// Segundos Unix actuales (0 si el reloj está antes de 1970).
pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
