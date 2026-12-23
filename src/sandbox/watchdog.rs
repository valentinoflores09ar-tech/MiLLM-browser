//! Watchdog de recursos y registro Trial -> Trusted para módulos Dev/WASM (Fase 5).
//!
//! Define límites estrictos de CPU (`fuel`), memoria (`StoreLimits`) y timeout
//! real (epoch interruption), garantizando que ningún script de desarrollador
//! congele ni sature equipos de 2–4 GB de RAM.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::modules::manifest::valid_id;

pub const WASM_MODULES_DIR: &str = "wasm_modules";
pub const MAX_WASM_SOURCE_BYTES: usize = 2 * 1024 * 1024; // 2 MiB

// Techos duros para proteger equipos de 2–4 GB RAM.
pub const MAX_ALLOWED_FUEL: u64 = 50_000_000;
pub const MAX_ALLOWED_MEMORY_BYTES: usize = 64 * 1024 * 1024; // 64 MiB
pub const MAX_ALLOWED_TIMEOUT_MS: u64 = 10_000; // 10 s

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WasmTrustState {
    Trial,
    Trusted,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchdogLimits {
    pub max_fuel: u64,
    pub max_memory_bytes: usize,
    pub max_table_elements: usize,
    pub timeout_ms: u64,
}

impl WatchdogLimits {
    /// Límites conservadores para cuarentena (`Trial`).
    pub fn trial_default() -> Self {
        Self {
            max_fuel: 500_000,
            max_memory_bytes: 4 * 1024 * 1024, // 4 MiB
            max_table_elements: 1_024,
            timeout_ms: 500,
        }
    }

    /// Límites ampliados para módulos aprobados (`Trusted`).
    pub fn trusted_default() -> Self {
        Self {
            max_fuel: 2_000_000,
            max_memory_bytes: 16 * 1024 * 1024, // 16 MiB
            max_table_elements: 4_096,
            timeout_ms: 2_000,
        }
    }

    /// Aplica techos duros seguros para evitar configuraciones extremas.
    pub fn clamped(self) -> Self {
        Self {
            max_fuel: self.max_fuel.clamp(1_000, MAX_ALLOWED_FUEL),
            max_memory_bytes: self
                .max_memory_bytes
                .clamp(64 * 1024, MAX_ALLOWED_MEMORY_BYTES),
            max_table_elements: self.max_table_elements.clamp(16, 16_384),
            timeout_ms: self.timeout_ms.clamp(20, MAX_ALLOWED_TIMEOUT_MS),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WatchdogKillReason {
    OutOfFuel,
    MemoryLimitExceeded,
    Timeout,
    Trap(String),
    CompileError(String),
    MissingEntrypoint(String),
}

impl WatchdogKillReason {
    pub fn summary(&self) -> String {
        match self {
            Self::OutOfFuel => "límite de CPU (fuel) agotado".to_string(),
            Self::MemoryLimitExceeded => "límite de memoria RAM excedido".to_string(),
            Self::Timeout => "tiempo máximo de ejecución excedido (timeout)".to_string(),
            Self::Trap(msg) => format!("trap de WebAssembly: {msg}"),
            Self::CompileError(msg) => format!("error de compilación WASM/WAT: {msg}"),
            Self::MissingEntrypoint(msg) => format!("punto de entrada faltante: {msg}"),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SandboxVerdict {
    Passed,
    Killed,
}

/// Reporte estructurado de una ejecución supervisada por el Watchdog.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SandboxRunReport {
    pub module_id: String,
    pub verdict: SandboxVerdict,
    pub return_code: Option<i32>,
    pub fuel_consumed: u64,
    pub fuel_limit: u64,
    pub memory_limit_bytes: usize,
    pub elapsed_ms: u64,
    pub kill_reason: Option<WatchdogKillReason>,
    pub kill_summary: Option<String>,
    pub logs: Vec<String>,
    pub ready_for_trusted: bool,
}

/// Estado serializable de un módulo WASM para la UI de Ajustes -> Dev/WASM.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WasmModuleView {
    pub id: String,
    pub trust: WasmTrustState,
    pub trial_passed: bool,
    pub source_bytes: usize,
    pub last_report: Option<SandboxRunReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredWasmMeta {
    id: String,
    trust: WasmTrustState,
    trial_passed: bool,
    source_bytes: usize,
    last_report: Option<SandboxRunReport>,
}

pub struct SandboxRegistry {
    data_dir: PathBuf,
    modules: BTreeMap<String, StoredWasmMeta>,
}

impl SandboxRegistry {
    pub fn load(data_dir: PathBuf) -> Self {
        let mut modules = BTreeMap::new();
        let dir = data_dir.join(WASM_MODULES_DIR);
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) != Some("json") {
                    continue;
                }
                if let Ok(raw) = fs::read_to_string(&path) {
                    if let Ok(meta) = serde_json::from_str::<StoredWasmMeta>(&raw) {
                        if valid_id(&meta.id) {
                            modules.insert(meta.id.clone(), meta);
                        }
                    }
                }
            }
        }
        Self { data_dir, modules }
    }

    pub fn views(&self) -> Vec<WasmModuleView> {
        self.modules
            .values()
            .map(|m| WasmModuleView {
                id: m.id.clone(),
                trust: m.trust,
                trial_passed: m.trial_passed,
                source_bytes: m.source_bytes,
                last_report: m.last_report.clone(),
            })
            .collect()
    }

    pub fn limits_for(&self, id: &str, custom: Option<WatchdogLimits>) -> WatchdogLimits {
        if let Some(lim) = custom {
            return lim.clamped();
        }
        match self.modules.get(id).map(|m| m.trust) {
            Some(WasmTrustState::Trusted) => WatchdogLimits::trusted_default(),
            _ => WatchdogLimits::trial_default(),
        }
    }

    /// Registra o actualiza el código fuente (`.wat` o `.wasm` en bytes) en cuarentena (`Trial`).
    pub fn register_source(&mut self, id: &str, source_bytes: &[u8]) -> Result<WasmModuleView, String> {
        if !valid_id(id) {
            return Err(
                "El id del módulo WASM debe tener entre 3 y 64 caracteres (minúsculas, números, '.', '_' o '-')."
                    .to_string(),
            );
        }
        if source_bytes.is_empty() || source_bytes.len() > MAX_WASM_SOURCE_BYTES {
            return Err(format!(
                "El código WASM/WAT debe medir entre 1 byte y {} KB.",
                MAX_WASM_SOURCE_BYTES / 1024
            ));
        }

        let dir = self.data_dir.join(WASM_MODULES_DIR);
        fs::create_dir_all(&dir).map_err(|e| format!("No se pudo crear carpeta wasm_modules: {e}"))?;
        fs::write(dir.join(format!("{id}.wasm")), source_bytes)
            .map_err(|e| format!("No se pudo guardar el módulo WASM: {e}"))?;

        let meta = StoredWasmMeta {
            id: id.to_string(),
            trust: WasmTrustState::Trial,
            trial_passed: false,
            source_bytes: source_bytes.len(),
            last_report: None,
        };
        self.save_meta(&meta)?;
        let view = WasmModuleView {
            id: meta.id.clone(),
            trust: meta.trust,
            trial_passed: meta.trial_passed,
            source_bytes: meta.source_bytes,
            last_report: None,
        };
        self.modules.insert(id.to_string(), meta);
        Ok(view)
    }

    pub fn read_source(&self, id: &str) -> Result<Vec<u8>, String> {
        if !self.modules.contains_key(id) {
            return Err(format!("No existe el módulo WASM «{id}»."));
        }
        let path = self.data_dir.join(WASM_MODULES_DIR).join(format!("{id}.wasm"));
        fs::read(&path).map_err(|e| format!("No se pudo leer el código de «{id}»: {e}"))
    }

    /// Registra el resultado de una ejecución supervisada por el Watchdog.
    /// Si el módulo fue matado estando Trusted, lo degrada automáticamente a Trial.
    pub fn record_report(&mut self, report: &SandboxRunReport) -> Result<(), String> {
        let Some(meta) = self.modules.get_mut(&report.module_id) else {
            return Ok(());
        };
        if report.verdict == SandboxVerdict::Passed {
            meta.trial_passed = true;
        } else {
            meta.trial_passed = false;
            meta.trust = WasmTrustState::Trial;
        }
        meta.last_report = Some(report.clone());
        let cloned = meta.clone();
        self.save_meta(&cloned)
    }

    /// Promueve un módulo WASM de `Trial` a `Trusted` solo si pasó el sandbox sin fallos.
    pub fn promote(&mut self, id: &str) -> Result<WasmModuleView, String> {
        let Some(meta) = self.modules.get_mut(id) else {
            return Err(format!("No existe el módulo WASM «{id}»."));
        };
        if !meta.trial_passed {
            return Err(
                "El módulo WASM debe pasar una ejecución limpia en el Trial Sandbox antes de promoverlo a Trusted."
                    .to_string(),
            );
        }
        meta.trust = WasmTrustState::Trusted;
        let cloned = meta.clone();
        self.save_meta(&cloned)?;
        Ok(WasmModuleView {
            id: cloned.id,
            trust: cloned.trust,
            trial_passed: cloned.trial_passed,
            source_bytes: cloned.source_bytes,
            last_report: cloned.last_report,
        })
    }

    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        if self.modules.remove(id).is_none() {
            return Err(format!("No existe el módulo WASM «{id}»."));
        }
        let dir = self.data_dir.join(WASM_MODULES_DIR);
        let _ = fs::remove_file(dir.join(format!("{id}.wasm")));
        let _ = fs::remove_file(dir.join(format!("{id}.json")));
        Ok(())
    }

    fn save_meta(&self, meta: &StoredWasmMeta) -> Result<(), String> {
        let dir = self.data_dir.join(WASM_MODULES_DIR);
        fs::create_dir_all(&dir).map_err(|e| format!("No se pudo crear wasm_modules: {e}"))?;
        let json = serde_json::to_string_pretty(meta)
            .map_err(|e| format!("No se pudo serializar estado WASM: {e}"))?;
        fs::write(dir.join(format!("{}.json", meta.id)), json)
            .map_err(|e| format!("No se pudo guardar estado WASM: {e}"))?;
        Ok(())
    }
}
