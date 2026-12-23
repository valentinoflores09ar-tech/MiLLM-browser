//! Ejecutor aislado WebAssembly con `wasmtime` (Fase 5).
//!
//! - Sin WASI, sin red, sin sistema de archivos: solo importa `millm::log_i32`.
//! - Control determinístico de CPU (`Config::consume_fuel(true)` + `Store::set_fuel`).
//! - Control estricto de memoria (`StoreLimitsBuilder::memory_size` + `trap_on_grow_failure(true)`).
//! - Control de tiempo real (`Config::epoch_interruption(true)` + hilo watchdog).
//! - Cualquier violación termina limpiamente sin crashear el navegador.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use wasmtime::{Caller, Config, Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, Trap};

use crate::sandbox::watchdog::{
    SandboxRunReport, SandboxVerdict, WatchdogKillReason, WatchdogLimits,
};

const MAX_GUEST_LOGS: usize = 64;

struct HostState {
    limits: StoreLimits,
    logs: Vec<String>,
}

fn killed_report(
    module_id: &str,
    limits: WatchdogLimits,
    fuel_consumed: u64,
    elapsed_ms: u64,
    reason: WatchdogKillReason,
    logs: Vec<String>,
) -> SandboxRunReport {
    let summary = reason.summary();
    SandboxRunReport {
        module_id: module_id.to_string(),
        verdict: SandboxVerdict::Killed,
        return_code: None,
        fuel_consumed,
        fuel_limit: limits.max_fuel,
        memory_limit_bytes: limits.max_memory_bytes,
        elapsed_ms,
        kill_reason: Some(reason),
        kill_summary: Some(summary),
        logs,
        ready_for_trusted: false,
    }
}

fn classify_runtime_error(err: &wasmtime::Error) -> WatchdogKillReason {
    if let Some(trap) = err.downcast_ref::<Trap>() {
        return match trap {
            Trap::OutOfFuel => WatchdogKillReason::OutOfFuel,
            Trap::Interrupt => WatchdogKillReason::Timeout,
            other => WatchdogKillReason::Trap(other.to_string()),
        };
    }
    let text = format!("{err:#}");
    let lower = text.to_ascii_lowercase();
    if lower.contains("memory")
        && (lower.contains("limit")
            || lower.contains("grow")
            || lower.contains("minimum")
            || lower.contains("exceed")
            || lower.contains("failed to allocate"))
    {
        return WatchdogKillReason::MemoryLimitExceeded;
    }
    WatchdogKillReason::Trap(text)
}

/// Ejecuta bytes `.wasm` o texto `.wat` dentro del sandbox con Watchdog de CPU, RAM y timeout.
pub fn run_sandboxed(
    module_id: &str,
    wasm_or_wat: &[u8],
    limits: WatchdogLimits,
) -> SandboxRunReport {
    let limits = limits.clamped();
    let started = Instant::now();

    let mut config = Config::new();
    config.consume_fuel(true);
    config.epoch_interruption(true);

    let engine = match Engine::new(&config) {
        Ok(e) => e,
        Err(err) => {
            return killed_report(
                module_id,
                limits,
                0,
                started.elapsed().as_millis() as u64,
                WatchdogKillReason::CompileError(err.to_string()),
                Vec::new(),
            );
        }
    };

    let module = match Module::new(&engine, wasm_or_wat) {
        Ok(m) => m,
        Err(err) => {
            return killed_report(
                module_id,
                limits,
                0,
                started.elapsed().as_millis() as u64,
                WatchdogKillReason::CompileError(err.to_string()),
                Vec::new(),
            );
        }
    };

    let store_limits = StoreLimitsBuilder::new()
        .memory_size(limits.max_memory_bytes)
        .table_elements(limits.max_table_elements)
        .instances(1)
        .memories(1)
        .tables(1)
        .trap_on_grow_failure(true)
        .build();

    let mut store = Store::new(
        &engine,
        HostState {
            limits: store_limits,
            logs: Vec::new(),
        },
    );
    store.limiter(|state| &mut state.limits);

    if let Err(err) = store.set_fuel(limits.max_fuel) {
        return killed_report(
            module_id,
            limits,
            0,
            started.elapsed().as_millis() as u64,
            WatchdogKillReason::CompileError(err.to_string()),
            Vec::new(),
        );
    }
    store.epoch_deadline_trap();
    store.set_epoch_deadline(1);

    let mut linker = Linker::new(&engine);
    if let Err(err) = linker.func_wrap(
        "millm",
        "log_i32",
        |mut caller: Caller<'_, HostState>, value: i32| {
            let logs = &mut caller.data_mut().logs;
            if logs.len() < MAX_GUEST_LOGS {
                logs.push(format!("millm.log_i32({value})"));
            }
        },
    ) {
        return killed_report(
            module_id,
            limits,
            0,
            started.elapsed().as_millis() as u64,
            WatchdogKillReason::CompileError(err.to_string()),
            Vec::new(),
        );
    }

    // Hilo Watchdog para timeout de pared: se detiene de inmediato cuando la llamada termina.
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let engine_wd = engine.clone();
    let timeout = Duration::from_millis(limits.timeout_ms);
    let watchdog_thread = std::thread::Builder::new()
        .name("millm-wasm-watchdog".to_string())
        .spawn(move || {
            if matches!(done_rx.recv_timeout(timeout), Err(RecvTimeoutError::Timeout)) {
                engine_wd.increment_epoch();
            }
        });

    let outcome: Result<i32, WatchdogKillReason> = (|| {
        let instance = linker
            .instantiate(&mut store, &module)
            .map_err(|e| classify_runtime_error(&e))?;

        if let Ok(func) = instance.get_typed_func::<(), i32>(&mut store, "run") {
            func.call(&mut store, ())
                .map_err(|e| classify_runtime_error(&e))
        } else if let Ok(func) = instance.get_typed_func::<(), ()>(&mut store, "run") {
            func.call(&mut store, ())
                .map(|()| 0)
                .map_err(|e| classify_runtime_error(&e))
        } else {
            Err(WatchdogKillReason::MissingEntrypoint(
                "el módulo debe exportar una función `run` con firma `() -> i32` o `() -> ()`"
                    .to_string(),
            ))
        }
    })();

    let _ = done_tx.send(());
    if let Ok(handle) = watchdog_thread {
        let _ = handle.join();
    }

    let elapsed_ms = started.elapsed().as_millis() as u64;
    let remaining_fuel = store.get_fuel().unwrap_or(0);
    let fuel_consumed = limits.max_fuel.saturating_sub(remaining_fuel);
    let logs = std::mem::take(&mut store.data_mut().logs);

    match outcome {
        Ok(code) => SandboxRunReport {
            module_id: module_id.to_string(),
            verdict: SandboxVerdict::Passed,
            return_code: Some(code),
            fuel_consumed,
            fuel_limit: limits.max_fuel,
            memory_limit_bytes: limits.max_memory_bytes,
            elapsed_ms,
            kill_reason: None,
            kill_summary: None,
            logs,
            ready_for_trusted: true,
        },
        Err(reason) => killed_report(module_id, limits, fuel_consumed, elapsed_ms, reason, logs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::watchdog::{SandboxRegistry, WasmTrustState};

    #[test]
    fn ejecuta_modulo_wat_valido_con_log_host() {
        let wat = r#"
            (module
                (import "millm" "log_i32" (func $log (param i32)))
                (func (export "run") (result i32)
                    i32.const 42
                    call $log
                    i32.const 7
                )
            )
        "#;
        let report = run_sandboxed("ok-mod", wat.as_bytes(), WatchdogLimits::trial_default());
        assert_eq!(report.verdict, SandboxVerdict::Passed);
        assert_eq!(report.return_code, Some(7));
        assert!(report.fuel_consumed > 0);
        assert!(report.ready_for_trusted);
        assert_eq!(report.logs, vec!["millm.log_i32(42)".to_string()]);
    }

    #[test]
    fn watchdog_mata_bucle_infinito_por_fuel() {
        let wat = r#"
            (module
                (func (export "run") (result i32)
                    (loop $inf
                        br $inf
                    )
                    i32.const 0
                )
            )
        "#;
        let limits = WatchdogLimits {
            max_fuel: 5_000,
            max_memory_bytes: 1024 * 1024,
            max_table_elements: 64,
            timeout_ms: 2_000,
        };
        let report = run_sandboxed("inf-loop", wat.as_bytes(), limits);
        assert_eq!(report.verdict, SandboxVerdict::Killed);
        assert_eq!(report.kill_reason, Some(WatchdogKillReason::OutOfFuel));
        assert!(!report.ready_for_trusted);
    }

    #[test]
    fn watchdog_mata_exceso_de_memoria() {
        // Pide 32 páginas = 2 MiB cuando el límite es 256 KiB.
        let wat = r#"
            (module
                (memory 32)
                (func (export "run") (result i32)
                    i32.const 1
                )
            )
        "#;
        let limits = WatchdogLimits {
            max_fuel: 100_000,
            max_memory_bytes: 256 * 1024,
            max_table_elements: 64,
            timeout_ms: 1_000,
        };
        let report = run_sandboxed("ram-hog", wat.as_bytes(), limits);
        assert_eq!(report.verdict, SandboxVerdict::Killed);
        assert_eq!(
            report.kill_reason,
            Some(WatchdogKillReason::MemoryLimitExceeded)
        );
    }

    #[test]
    fn watchdog_mata_memory_grow_excesivo() {
        // Empieza con 1 página (64 KiB) e intenta crecer +16 páginas (1 MiB) con límite 128 KiB.
        let wat = r#"
            (module
                (memory 1)
                (func (export "run") (result i32)
                    i32.const 16
                    memory.grow
                )
            )
        "#;
        let limits = WatchdogLimits {
            max_fuel: 100_000,
            max_memory_bytes: 128 * 1024,
            max_table_elements: 64,
            timeout_ms: 1_000,
        };
        let report = run_sandboxed("grow-hog", wat.as_bytes(), limits);
        assert_eq!(report.verdict, SandboxVerdict::Killed);
        assert!(report.kill_reason.is_some());
    }

    #[test]
    fn flujo_trial_a_trusted_en_registro() {
        let dir = std::env::temp_dir().join(format!("millm-wasm-reg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut reg = SandboxRegistry::load(dir.clone());
        let wat = br#"(module (func (export "run") (result i32) i32.const 99))"#;
        let view = reg.register_source("calc-wasm", wat).expect("reg");
        assert_eq!(view.trust, WasmTrustState::Trial);
        assert!(reg.promote("calc-wasm").is_err(), "no promueve sin pasar Trial");

        let report = run_sandboxed("calc-wasm", wat, reg.limits_for("calc-wasm", None));
        assert_eq!(report.verdict, SandboxVerdict::Passed);
        reg.record_report(&report).expect("record");

        let promoted = reg.promote("calc-wasm").expect("promote");
        assert_eq!(promoted.trust, WasmTrustState::Trusted);

        // Recarga desde disco conserva Trusted.
        let reg2 = SandboxRegistry::load(dir.clone());
        assert_eq!(reg2.views()[0].trust, WasmTrustState::Trusted);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
