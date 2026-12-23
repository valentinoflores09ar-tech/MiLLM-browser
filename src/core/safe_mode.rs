//! Modo Seguro (`--safe-mode`): si el navegador registra 2 cierres seguidos en
//! menos de 10 segundos, o se abre con `--safe-mode` / Shift, arranca sin cargar
//! módulos para poder desactivar el culpable.
//!
//! El estado se guarda en `<data_dir>/safe_mode_state.json` (archivo lock/timestamp).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Ventana de tiempo (segundos) para considerar una salida como "rápida".
pub const CRASH_WINDOW_SECS: u64 = 10;
/// Cantidad de salidas rápidas seguidas que disparan el Modo Seguro.
pub const MAX_RAPID_EXITS: u32 = 2;
const STATE_FILE: &str = "safe_mode_state.json";

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct CrashState {
    /// Segundos Unix del último arranque.
    #[serde(default)]
    pub started_at_unix: u64,
    /// `true` si el último cierre pasó por `mark_clean_exit`.
    #[serde(default)]
    pub clean_exit: bool,
    /// Salidas rápidas acumuladas (se reinicia al entrar en Modo Seguro).
    #[serde(default)]
    pub rapid_exits: u32,
    /// Segundos Unix del último cierre.
    #[serde(default)]
    pub last_exit_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupDecision {
    pub safe_mode: bool,
    pub reason: String,
    /// Estado que debe guardarse en disco para este arranque.
    pub state: CrashState,
}

/// Lógica pura de arranque (testeable sin tocar disco).
pub fn decide(
    prev: Option<&CrashState>,
    forced: bool,
    shift_held: bool,
    now: u64,
) -> StartupDecision {
    let mut st = prev.cloned().unwrap_or_default();

    // Arranque anterior sin cierre limpio => crash. Si duró menos que la
    // ventana, cuenta como salida rápida.
    if prev.is_some() && !st.clean_exit && st.started_at_unix > 0 {
        let lasted = now.saturating_sub(st.started_at_unix);
        if lasted < CRASH_WINDOW_SECS {
            st.rapid_exits = st.rapid_exits.saturating_add(1);
        }
    }

    let mut safe_mode = false;
    let mut reason = String::new();
    if forced {
        safe_mode = true;
        reason = "arranque con --safe-mode".to_string();
    } else if shift_held {
        safe_mode = true;
        reason = "Shift mantenido al iniciar".to_string();
    } else if st.rapid_exits >= MAX_RAPID_EXITS {
        safe_mode = true;
        reason = format!(
            "{} cierres seguidos en menos de {} segundos",
            st.rapid_exits, CRASH_WINDOW_SECS
        );
    }

    if safe_mode {
        // Reset para no quedar atrapado en Modo Seguro para siempre.
        st.rapid_exits = 0;
    }
    st.started_at_unix = now;
    st.clean_exit = false;

    StartupDecision {
        safe_mode,
        reason,
        state: st,
    }
}

/// Actualiza el estado al cerrarse la ventana. Una sesión que duró menos de
/// `CRASH_WINDOW_SECS` suma una salida rápida; una más larga reinicia el conteo.
pub fn mark_clean_exit(prev: &CrashState, now: u64) -> CrashState {
    let mut st = prev.clone();
    let lasted = now.saturating_sub(st.started_at_unix);
    st.rapid_exits = if lasted < CRASH_WINDOW_SECS {
        st.rapid_exits.saturating_add(1)
    } else {
        0
    };
    st.clean_exit = true;
    st.last_exit_unix = now;
    st
}

pub fn state_path(data_dir: &Path) -> PathBuf {
    data_dir.join(STATE_FILE)
}

pub fn load_state(data_dir: &Path) -> Option<CrashState> {
    let raw = std::fs::read_to_string(state_path(data_dir)).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save_state(data_dir: &Path, state: &CrashState) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(state)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(state_path(data_dir), json)
}

/// Decide y persiste el estado de arranque. Nunca falla por I/O: si no se
/// puede escribir el estado, se sigue con la decisión calculada en memoria.
pub fn startup_decision(
    data_dir: &Path,
    args: &[String],
    shift_held: bool,
    now: u64,
) -> StartupDecision {
    let forced = args.iter().any(|a| a == "--safe-mode")
        || std::env::var("MILLM_SAFE_MODE")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
    let prev = load_state(data_dir);
    let decision = decide(prev.as_ref(), forced, shift_held, now);
    let _ = std::fs::create_dir_all(data_dir);
    let _ = save_state(data_dir, &decision.state);
    decision
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primer_arranque_no_es_seguro() {
        let d = decide(None, false, false, 1000);
        assert!(!d.safe_mode);
        assert_eq!(d.state.started_at_unix, 1000);
        assert!(!d.state.clean_exit);
    }

    #[test]
    fn dos_cierres_rapidos_disparan_modo_seguro() {
        // Sesión 1: cerró a los 3 s => rapid_exits = 1.
        let s1 = decide(None, false, false, 1000);
        let exit1 = mark_clean_exit(&s1.state, 1003);
        assert_eq!(exit1.rapid_exits, 1);
        // Arranque 2: decidió normal (1 < 2); cerró a los 2 s => rapid_exits = 2.
        let s2 = decide(Some(&exit1), false, false, 2000);
        assert!(!s2.safe_mode);
        let exit2 = mark_clean_exit(&s2.state, 2002);
        assert_eq!(exit2.rapid_exits, 2);
        // Arranque 3: Modo Seguro y reset.
        let s3 = decide(Some(&exit2), false, false, 3000);
        assert!(s3.safe_mode);
        assert_eq!(s3.state.rapid_exits, 0);
    }

    #[test]
    fn sesion_larga_reinicia_el_conteo() {
        let prev = CrashState {
            started_at_unix: 100,
            clean_exit: false,
            rapid_exits: 1,
            last_exit_unix: 0,
        };
        let exit = mark_clean_exit(&prev, 500);
        assert_eq!(exit.rapid_exits, 0);
        assert!(exit.clean_exit);
    }

    #[test]
    fn crash_sin_cierre_limpio_cuenta_si_fue_rapido() {
        let prev = CrashState {
            started_at_unix: 1000,
            clean_exit: false,
            rapid_exits: 1,
            last_exit_unix: 0,
        };
        let d = decide(Some(&prev), false, false, 1004);
        assert!(d.safe_mode, "crash rápido con 1 previo => 2 => seguro");
        assert_eq!(d.state.rapid_exits, 0);
    }

    #[test]
    fn flags_fuerzan_modo_seguro() {
        let d = decide(None, true, false, 1);
        assert!(d.safe_mode);
        assert!(d.reason.contains("--safe-mode"));
        let d = decide(None, false, true, 1);
        assert!(d.safe_mode);
        assert!(d.reason.contains("Shift"));
    }
}
