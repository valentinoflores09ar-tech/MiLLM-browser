//! Sandbox WebAssembly y Watchdog de CPU/RAM/timeout (Fase 5).

pub mod wasm_runner;
pub mod watchdog;

pub use wasm_runner::run_sandboxed;
pub use watchdog::{
    SandboxRegistry, SandboxRunReport, SandboxVerdict, WasmModuleView,
};
