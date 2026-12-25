//! Motor liviano de reglas de red (`net_rules`) para el proxy local.
//!
//! Cada regla tiene `action: "block"` y un `pattern` con esta sintaxis:
//!
//! | Patrón                 | Significado                                                        |
//! |------------------------|--------------------------------------------------------------------|
//! | `ejemplo.com`          | host exacto o cualquier subdominio (`ads.ejemplo.com`)             |
//! | `*.ejemplo.com`        | `ejemplo.com` y sus subdominios                                    |
//! | `\|\|ejemplo.com^`      | estilo Adblock: dominio y subdominios                              |
//! | `*texto*` (con `/` o `://`) | glob contra la URL completa (p. ej. `*/ads/*`, `http://x.com/promo*`) |
//! | `# ...` o `// ...`     | comentario (se ignora)                                             |
//!
//! Por ahora solo se implementa `Block`; `Allow`/`net:modify_body` quedan para
//! la Fase 3 (módulos) con permisos por dominio.

use serde::{Deserialize, Serialize};
use std::path::Path;

pub const RULES_FILE: &str = "net_rules.json";
pub const BLOCKLIST_FILE: &str = "blocklist.txt";

/// Lista liviana integrada (`assets/blocklist.txt`) de redes publicitarias y trackers
/// (no bloquea YouTube, `googlevideo.com`, `ytimg.com`, GitHub ni Google Search).
const EMBEDDED_BLOCKLIST: &str = include_str!("../../assets/blocklist.txt");

fn parse_blocklist_text(raw: &str, prefix: &str) -> Vec<NetRule> {
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with("//"))
        .enumerate()
        .map(|(idx, line)| {
            let pattern = if line.starts_with("||")
                || line.starts_with("*.")
                || line.contains('/')
                || line.contains('*')
            {
                line.to_string()
            } else {
                format!("||{line}^")
            };
            NetRule {
                id: Some(format!("{prefix}-{}", idx + 1)),
                action: NetAction::Block,
                pattern,
            }
        })
        .collect()
}

/// Devuelve las reglas base del Escudo Anti-Ads/Trackers integrado.
pub fn builtin_shield_rules() -> Vec<NetRule> {
    parse_blocklist_text(EMBEDDED_BLOCKLIST, "shield")
}

/// Carga reglas opcionales adicionales desde `<data_dir>/blocklist.txt`.
pub fn load_blocklist_file(data_dir: &Path) -> Vec<NetRule> {
    let path = data_dir.join(BLOCKLIST_FILE);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    parse_blocklist_text(&raw, "user-bl")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NetAction {
    Block,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NetRule {
    #[serde(default)]
    pub id: Option<String>,
    pub action: NetAction,
    pub pattern: String,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RulesFile {
    Wrapped { rules: Vec<NetRule> },
    List(Vec<NetRule>),
}

#[derive(Debug, Clone, Default)]
pub struct RulesEngine {
    rules: Vec<NetRule>,
}

impl RulesEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Construye el motor descartando reglas vacías o comentarios.
    pub fn from_rules(rules: Vec<NetRule>) -> Self {
        let rules = rules
            .into_iter()
            .filter(|r| {
                let p = r.pattern.trim();
                !p.is_empty() && !p.starts_with('#') && !p.starts_with("//")
            })
            .collect();
        Self { rules }
    }

    /// Acepta `{"rules":[...]}` o directamente `[...]`.
    pub fn from_json_str(raw: &str) -> Result<Self, serde_json::Error> {
        let parsed: RulesFile = serde_json::from_str(raw)?;
        let rules = match parsed {
            RulesFile::Wrapped { rules } => rules,
            RulesFile::List(rules) => rules,
        };
        Ok(Self::from_rules(rules))
    }

    /// Carga `<data_dir>/net_rules.json` si existe. Devuelve el motor y un
    /// mensaje de error opcional (para la Consola Interna) sin cortar el arranque.
    pub fn load(data_dir: &Path) -> (Self, Option<String>) {
        let path = data_dir.join(RULES_FILE);
        match std::fs::read_to_string(&path) {
            Ok(raw) => match Self::from_json_str(&raw) {
                Ok(engine) => (engine, None),
                Err(err) => (
                    Self::new(),
                    Some(format!("net_rules.json inválido ({}): {err}", path.display())),
                ),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (Self::new(), None),
            Err(err) => (
                Self::new(),
                Some(format!("No se pudo leer {}: {err}", path.display())),
            ),
        }
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Devuelve un motor nuevo con las reglas base más las de módulos activos.
    pub fn extended_with(&self, extra: &[NetRule]) -> Self {
        let mut rules = self.rules.clone();
        rules.extend(extra.iter().cloned());
        Self { rules }
    }

    /// Lista de patrones activos para sincronizar el Escudo JS (`fetch`/`XHR`) en `sdk.js`.
    pub fn patterns(&self) -> Vec<String> {
        self.rules.iter().map(|r| r.pattern.clone()).collect()
    }

    /// Extrae el host de una URL HTTP/HTTPS y verifica si alguna regla la bloquea.
    pub fn match_url(&self, url: &str) -> Option<(String, String)> {
        let (_, rest) = url.split_once("://")?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host_port = authority
            .rsplit_once('@')
            .map(|(_, h)| h)
            .unwrap_or(authority);
        let host = if let Some(after_bracket) = host_port.strip_prefix('[') {
            after_bracket.split(']').next().unwrap_or("")
        } else {
            host_port.split(':').next().unwrap_or("")
        };
        let clean_host = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if clean_host.is_empty() {
            return None;
        }
        self.match_block(&clean_host, url)
            .map(|rule| (clean_host, rule.pattern.clone()))
    }

    /// Devuelve la primera regla de bloqueo que coincide con `host` y `url`.
    pub fn match_block(&self, host: &str, url: &str) -> Option<&NetRule> {
        let host_l = host.trim().trim_end_matches('.').to_ascii_lowercase();
        self.rules
            .iter()
            .find(|rule| rule_matches(&rule.pattern, &host_l, url))
    }
}

fn rule_matches(pattern: &str, host_l: &str, url: &str) -> bool {
    let pat = pattern.trim();
    if pat.is_empty() {
        return false;
    }
    if let Some(domain) = pat.strip_prefix("||") {
        let domain = domain.trim_end_matches('^').to_ascii_lowercase();
        return !domain.is_empty() && host_matches_domain(host_l, &domain);
    }
    if pat.contains("://") || pat.contains('/') {
        return glob_match(&pat.to_ascii_lowercase(), &url.to_ascii_lowercase());
    }
    let p = pat.to_ascii_lowercase();
    if let Some(suffix) = p.strip_prefix("*.") {
        return host_matches_domain(host_l, suffix);
    }
    if p.contains('*') || p.contains('?') {
        return glob_match(&p, host_l);
    }
    host_matches_domain(host_l, &p)
}

fn host_matches_domain(host_l: &str, domain: &str) -> bool {
    host_l == domain || host_l.ends_with(&format!(".{domain}"))
}

/// Matchea un patrón de dominio (para `dom_script.matches` de módulos):
/// `ejemplo.com`, `*.ejemplo.com`, `||ejemplo.com^` o comodines `*`/`?`.
pub fn host_matches_pattern(pattern: &str, host: &str) -> bool {
    let p = pattern.trim().to_ascii_lowercase();
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if p.is_empty() || h.is_empty() {
        return false;
    }
    let p = p.strip_prefix("||").unwrap_or(&p).trim_end_matches('^');
    if let Some(suffix) = p.strip_prefix("*.") {
        return host_matches_domain(&h, suffix);
    }
    if p.contains('*') || p.contains('?') {
        return glob_match(p, &h);
    }
    host_matches_domain(&h, p)
}

/// Glob simple (`*` y `?`) sin dependencias externas.
fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(patterns: &[&str]) -> RulesEngine {
        RulesEngine::from_rules(
            patterns
                .iter()
                .map(|p| NetRule {
                    id: None,
                    action: NetAction::Block,
                    pattern: (*p).to_string(),
                })
                .collect(),
        )
    }

    #[test]
    fn bloquea_dominio_y_subdominios() {
        let e = engine(&["ads.ejemplo.com"]);
        assert!(e.match_block("ads.ejemplo.com", "https://ads.ejemplo.com/x").is_some());
        assert!(e.match_block("sub.ads.ejemplo.com", "https://sub.ads.ejemplo.com/x").is_some());
        assert!(e.match_block("ejemplo.com", "https://ejemplo.com").is_none());
        assert!(e.match_block("no-ads.ejemplo.com", "https://no-ads.ejemplo.com").is_none());
    }

    #[test]
    fn comodin_y_estilo_adblock() {
        let e = engine(&["*.tracker.net", "||doubleclick.net^"]);
        assert!(e.match_block("a.tracker.net", "").is_some());
        assert!(e.match_block("tracker.net", "").is_some());
        assert!(e.match_block("doubleclick.net", "").is_some());
        assert!(e.match_block("g.doubleclick.net", "").is_some());
        assert!(e.match_block("notdoubleclick.net", "").is_none());
    }

    #[test]
    fn glob_contra_url_completa() {
        let e = engine(&["*/ads/*", "http://x.com/promo*"]);
        assert!(e.match_block("sitio.com", "https://sitio.com/ads/banner.js").is_some());
        assert!(e.match_block("x.com", "http://x.com/promo-de-lanzamiento").is_some());
        assert!(e.match_block("sitio.com", "https://sitio.com/contenido.js").is_none());
    }

    #[test]
    fn ignora_comentarios_y_json_ambos_formatos() {
        let a = RulesEngine::from_json_str(
            r##"{"rules":[{"action":"block","pattern":"# comentario"},{"action":"block","pattern":"||ads.com^"}]}"##,
        )
        .expect("json");
        assert_eq!(a.len(), 1);
        let b = RulesEngine::from_json_str(r#"[{"action":"block","pattern":"ads.com"}]"#).expect("json");
        assert_eq!(b.len(), 1);
        assert!(RulesEngine::from_json_str("{no es json").is_err());
    }

    #[test]
    fn escudo_integrado_bloquea_trackers_y_respeta_sitios_normales() {
        let shield = RulesEngine::from_rules(builtin_shield_rules());
        assert!(shield.len() >= 50);
        assert!(shield
            .match_url("https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js")
            .is_some());
        assert!(shield
            .match_url("https://stats.g.doubleclick.net/r/collect")
            .is_some());
        assert!(shield.match_url("https://github.com/rust-lang/rust").is_none());
        assert!(shield
            .match_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ")
            .is_none());
        assert!(shield
            .match_url("https://rr1---sn-example.googlevideo.com/videoplayback")
            .is_none());
    }
}
