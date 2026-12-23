//! Telemetría opt-in sanitizada y botón "Sugerir función" (Fase 5).
//!
//! Principios de privacidad:
//! - La telemetría está **DESACTIVADA por defecto** (`enabled = false`).
//! - Jamás incluye URLs visitadas, cookies, tokens, API keys, correos ni rutas
//!   personales del usuario (`sanitize_text` los reemplaza por marcadores seguros).
//! - El usuario siempre puede previsualizar el reporte sanitizado y abrir
//!   manualmente un Issue prellenado en GitHub ("Sugerir función" o reporte de fallo).

use serde::{Deserialize, Serialize};

use crate::storage::db::Db;

pub const TELEMETRY_OPT_IN_KEY: &str = "telemetry_opt_in";
pub const DEFAULT_GITHUB_REPO: &str = "valentinoflores09ar-tech/MiLLM-browser";
const MAX_SANITIZED_LEN: usize = 512;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TelemetryStatus {
    pub enabled: bool,
    pub github_repo: String,
    pub preview_report: SanitizedCrashReport,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SanitizedCrashReport {
    pub app_version: String,
    pub os: String,
    pub arch: String,
    pub safe_mode: bool,
    pub rapid_exits: u32,
    pub active_modules_count: usize,
    pub category: String,
    pub message: String,
    pub ts_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedbackLink {
    pub url: String,
    pub markdown: String,
}

/// Lee la preferencia de telemetría desde SQLite (**OFF por defecto**).
pub fn is_telemetry_enabled(db: &Db) -> bool {
    db.get_setting(TELEMETRY_OPT_IN_KEY)
        .ok()
        .flatten()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("on"))
}

/// Guarda la preferencia de telemetría opt-in en SQLite.
pub fn set_telemetry_enabled(db: &Db, enabled: bool) -> anyhow::Result<()> {
    db.set_setting(TELEMETRY_OPT_IN_KEY, if enabled { "1" } else { "0" })
}

/// Construye un reporte de fallo completamente sanitizado (sin URLs, cookies ni secretos).
pub fn build_sanitized_report(
    safe_mode: bool,
    rapid_exits: u32,
    active_modules_count: usize,
    category: &str,
    raw_message: &str,
    now: u64,
) -> SanitizedCrashReport {
    SanitizedCrashReport {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        safe_mode,
        rapid_exits,
        active_modules_count,
        category: sanitize_text(category),
        message: sanitize_text(raw_message),
        ts_unix: now,
    }
}

/// Elimina URLs, cookies, tokens/API keys, rutas locales con usuario y emails.
pub fn sanitize_text(raw: &str) -> String {
    let mut out_tokens: Vec<String> = Vec::new();
    let mut redact_next = false;

    for token in raw.split_whitespace() {
        let lower = token.to_ascii_lowercase();

        if redact_next {
            out_tokens.push("[SECRET_REDACTED]".to_string());
            redact_next = false;
            continue;
        }

        // Encabezados o prefijos cuyo siguiente valor es sensible (Bearer <tok>, Cookie: <val>).
        if matches!(
            lower.trim_end_matches(':'),
            "bearer" | "authorization" | "cookie" | "set-cookie" | "x-api-key"
        ) {
            out_tokens.push(format!("{}:", token.trim_end_matches(':')));
            redact_next = true;
            continue;
        }

        // URLs con esquema.
        if lower.contains("http://")
            || lower.contains("https://")
            || lower.contains("file://")
            || lower.contains("ws://")
            || lower.contains("wss://")
        {
            out_tokens.push("[URL_REDACTED]".to_string());
            continue;
        }

        // Pares clave=valor sensibles.
        if let Some((k, _)) = token.split_once('=') {
            let kl = k.to_ascii_lowercase();
            if kl.contains("token")
                || kl.contains("key")
                || kl.contains("secret")
                || kl.contains("pass")
                || kl.contains("cookie")
                || kl.contains("session")
                || kl.contains("auth")
            {
                out_tokens.push(format!("{k}=[SECRET_REDACTED]"));
                continue;
            }
        }

        // Prefijos conocidos de API keys.
        let stripped = token.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | '(' | ')'));
        if stripped.starts_with("sk-")
            || stripped.starts_with("millm_sk_")
            || stripped.starts_with("AIza")
            || stripped.starts_with("ghp_")
            || stripped.starts_with("gho_")
            || stripped.starts_with("gsk_")
            || stripped.starts_with("xoxb-")
        {
            out_tokens.push("[SECRET_REDACTED]".to_string());
            continue;
        }

        // Rutas locales con nombre de usuario (Windows o Unix).
        if lower.contains(":\\users\\")
            || lower.contains(":/users/")
            || lower.starts_with("/home/")
            || lower.starts_with("/users/")
        {
            out_tokens.push("[PATH_REDACTED]".to_string());
            continue;
        }

        // Correos electrónicos.
        if stripped.contains('@') && stripped.contains('.') && !stripped.starts_with('@') {
            out_tokens.push("[EMAIL_REDACTED]".to_string());
            continue;
        }

        out_tokens.push(token.to_string());
    }

    let joined = out_tokens.join(" ");
    joined.chars().take(MAX_SANITIZED_LEN).collect()
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Genera enlace de GitHub Issues prellenado para "Sugerir función".
pub fn build_feature_suggestion(repo: &str, title: &str, description: &str) -> FeedbackLink {
    let clean_title = if title.trim().is_empty() {
        "Sugerencia de función para MiLLM Browser".to_string()
    } else {
        sanitize_text(title)
    };
    let clean_desc = if description.trim().is_empty() {
        "Describí la función o módulo que te gustaría ver en MiLLM Browser.".to_string()
    } else {
        sanitize_text(description)
    };
    let markdown = format!(
        "## Idea / Función sugerida\n\n{clean_desc}\n\n---\n- **MiLLM Browser:** v{}\n- **SO / Arq:** {} / {}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let url = format!(
        "https://github.com/{repo}/issues/new?labels=enhancement&title={}&body={}",
        percent_encode(&clean_title),
        percent_encode(&markdown)
    );
    FeedbackLink { url, markdown }
}

/// Genera enlace de reporte de fallo sanitizado (solo si el usuario activó opt-in).
pub fn build_crash_report_link(repo: &str, report: &SanitizedCrashReport) -> FeedbackLink {
    let title = format!(
        "[Crash/Engine] {} (v{} · {}/{})",
        report.category, report.app_version, report.os, report.arch
    );
    let json = serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".to_string());
    let markdown = format!(
        "## Reporte sanitizado de MiLLM Browser (opt-in)\n\nSin URLs, sin cookies ni secretos.\n\n```json\n{json}\n```\n"
    );
    let url = format!(
        "https://github.com/{repo}/issues/new?labels=bug&title={}&body={}",
        percent_encode(&title),
        percent_encode(&markdown)
    );
    FeedbackLink { url, markdown }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetria_desactivada_por_defecto_y_toggle_persiste() {
        let db = Db::open_in_memory().expect("db");
        assert!(!is_telemetry_enabled(&db));
        set_telemetry_enabled(&db, true).expect("on");
        assert!(is_telemetry_enabled(&db));
        set_telemetry_enabled(&db, false).expect("off");
        assert!(!is_telemetry_enabled(&db));
    }

    #[test]
    fn sanitizador_elimina_urls_cookies_secretos_rutas_y_emails() {
        let dirty = "Fallo al cargar https://mi-banco.com/cuenta?session=abc123 \
                     con Cookie: sid=xyz Bearer sk-proj-999999 millm_sk_local_secret_99 token=secreto \
                     en C:\\Users\\valen\\Desktop\\perfil y usuario@ejemplo.com";
        let clean = sanitize_text(dirty);
        assert!(!clean.contains("mi-banco.com"));
        assert!(!clean.contains("abc123"));
        assert!(!clean.contains("sid=xyz"));
        assert!(!clean.contains("sk-proj-999999"));
        assert!(!clean.contains("millm_sk_local_secret_99"));
        assert!(!clean.contains("secreto"));
        assert!(!clean.contains("valen"));
        assert!(!clean.contains("usuario@ejemplo.com"));
        assert!(clean.contains("[URL_REDACTED]"));
        assert!(clean.contains("[SECRET_REDACTED]"));
        assert!(clean.contains("[PATH_REDACTED]"));
        assert!(clean.contains("[EMAIL_REDACTED]"));
    }

    #[test]
    fn sugerir_funcion_genera_url_github_valida() {
        let fb = build_feature_suggestion(
            DEFAULT_GITHUB_REPO,
            "Atajo para modo lectura",
            "Sería útil un atajo Ctrl+Shift+R",
        );
        assert!(fb
            .url
            .starts_with("https://github.com/valentinoflores09ar-tech/MiLLM-browser/issues/new?"));
        assert!(fb.url.contains("labels=enhancement"));
        assert!(fb.markdown.contains("Ctrl+Shift+R"));
    }
}
