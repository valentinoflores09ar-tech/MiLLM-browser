//! Contrato `millm_module.json` v1.0: parseo y validación estricta antes de
//! guardar o ejecutar cualquier módulo generado por IA o escrito a mano.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::modules::permissions::Permission;
use crate::proxy::rules_engine::NetRule;

pub const API_VERSION: &str = "1.0";
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
pub const MAX_SCRIPT_BYTES: usize = 200 * 1024;
pub const MAX_CSS_BYTES: usize = 100 * 1024;
pub const MAX_RULES: usize = 500;
pub const MAX_WIDGETS: usize = 20;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ModuleManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(default)]
    pub net_rules: Vec<NetRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dom_script: Option<DomScript>,
    #[serde(default)]
    pub ui_widgets: Vec<UiWidget>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DomScript {
    /// Dominios permitidos (`ejemplo.com`, `*.ejemplo.com`). Obligatorio.
    pub matches: Vec<String>,
    /// JavaScript inyectado en esos dominios (máx. 200 KB).
    pub js: String,
    /// CSS opcional inyectado junto al JS.
    #[serde(default)]
    pub css: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum WidgetPlacement {
    #[default]
    Toolbar,
    Panel,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum WidgetAction {
    /// Abre una URL en una pestaña nueva (solo http, https o millm://).
    NewTab { url: String },
    /// Muestra un mensaje en la barra de estado y la consola.
    Message { text: String },
    /// Abre la consola interna con un título y un texto.
    OpenPanel { title: String, text: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UiWidget {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub placement: WidgetPlacement,
    pub action: WidgetAction,
}

/// Parsea y valida un manifiesto. Devuelve mensajes de error en español
/// listos para mostrar al usuario.
pub fn parse_and_validate(raw: &str) -> Result<ModuleManifest, String> {
    if raw.len() > MAX_MANIFEST_BYTES {
        return Err(format!(
            "El manifiesto supera el tamaño máximo permitido ({} KB).",
            MAX_MANIFEST_BYTES / 1024
        ));
    }
    let manifest: ModuleManifest = serde_json::from_str(raw)
        .map_err(|err| format!("JSON inválido o campo desconocido: {err}"))?;
    validate(&manifest)?;
    Ok(manifest)
}

pub fn validate(m: &ModuleManifest) -> Result<(), String> {
    if m.api_version != API_VERSION {
        return Err(format!(
            "api_version «{}» no soportada (se requiere «{}»).",
            m.api_version, API_VERSION
        ));
    }
    if !valid_id(&m.id) {
        return Err(
            "El id debe tener entre 3 y 64 caracteres: minúsculas, números, punto, guion o guion bajo (empezando por letra o número)."
                .to_string(),
        );
    }
    if m.name.trim().is_empty() || m.name.chars().count() > 80 {
        return Err("El nombre es obligatorio (1 a 80 caracteres).".to_string());
    }
    if !valid_version(&m.version) {
        return Err("La versión debe tener formato SemVer simple, por ejemplo 1.0.0.".to_string());
    }
    if m.description.chars().count() > 400 {
        return Err("La descripción no puede superar los 400 caracteres.".to_string());
    }

    let mut seen = HashSet::new();
    for perm in &m.permissions {
        if !seen.insert(*perm) {
            return Err(format!("Permiso duplicado: {}.", perm.as_str()));
        }
    }

    if m.net_rules.len() > MAX_RULES {
        return Err(format!(
            "Demasiadas net_rules (máximo {}).",
            MAX_RULES
        ));
    }
    for rule in &m.net_rules {
        let pattern = rule.pattern.trim();
        if pattern.is_empty() || pattern.chars().count() > 300 {
            return Err("Cada net_rule necesita un pattern de 1 a 300 caracteres.".to_string());
        }
    }

    if let Some(ds) = &m.dom_script {
        if ds.js.trim().is_empty() {
            return Err("dom_script.js no puede estar vacío.".to_string());
        }
        if ds.js.len() > MAX_SCRIPT_BYTES {
            return Err(format!(
                "dom_script.js supera los {} KB.",
                MAX_SCRIPT_BYTES / 1024
            ));
        }
        if ds.css.len() > MAX_CSS_BYTES {
            return Err(format!(
                "dom_script.css supera los {} KB.",
                MAX_CSS_BYTES / 1024
            ));
        }
        if ds.matches.is_empty() || ds.matches.len() > 50 {
            return Err("dom_script.matches debe tener entre 1 y 50 dominios.".to_string());
        }
        for pat in &ds.matches {
            let p = pat.trim();
            if p.is_empty() || p.contains("://") || p.contains(char::is_whitespace) || p.chars().count() > 200 {
                return Err(format!("Dominio inválido en dom_script.matches: «{pat}»."));
            }
        }
    }

    if m.ui_widgets.len() > MAX_WIDGETS {
        return Err(format!(
            "Demasiados ui_widgets (máximo {}).",
            MAX_WIDGETS
        ));
    }
    let mut widget_ids = HashSet::new();
    for w in &m.ui_widgets {
        if !valid_id(&w.id) {
            return Err(format!("ui_widgets.id inválido: «{}».", w.id));
        }
        if !widget_ids.insert(w.id.as_str()) {
            return Err(format!("ui_widgets.id duplicado: «{}».", w.id));
        }
        if w.label.trim().is_empty() || w.label.chars().count() > 60 {
            return Err("Cada ui_widget necesita un label de 1 a 60 caracteres.".to_string());
        }
        if w.icon.chars().count() > 8 {
            return Err("ui_widgets.icon admite hasta 8 caracteres (un emoji o símbolo).".to_string());
        }
        match &w.action {
            WidgetAction::NewTab { url } => {
                if !is_allowed_widget_url(url) {
                    return Err(format!(
                        "ui_widgets action.new_tab.url inválida: «{url}» (solo http, https o millm://)."
                    ));
                }
            }
            WidgetAction::Message { text } => {
                if text.chars().count() > 2000 {
                    return Err("El texto de un widget no puede superar los 2000 caracteres.".to_string());
                }
            }
            WidgetAction::OpenPanel { title, text } => {
                if title.chars().count() > 80 || text.chars().count() > 2000 {
                    return Err("OpenPanel admite un título de hasta 80 y un texto de hasta 2000 caracteres.".to_string());
                }
            }
        }
    }

    validate_coherence(m)?;
    Ok(())
}

/// Coherencia entre lo que el módulo trae y los permisos que declara.
pub fn validate_coherence(m: &ModuleManifest) -> Result<(), String> {
    let has = |p: Permission| m.permissions.contains(&p);
    if !m.net_rules.is_empty() && !has(Permission::NetBlock) {
        return Err("El módulo tiene net_rules pero no declara el permiso net:block.".to_string());
    }
    if m.dom_script.is_some() && !has(Permission::DomWrite) {
        return Err("El módulo tiene dom_script pero no declara el permiso dom:write.".to_string());
    }
    if !m.ui_widgets.is_empty() && !has(Permission::UiToolbar) {
        return Err("El módulo tiene ui_widgets pero no declara el permiso ui:toolbar.".to_string());
    }
    Ok(())
}

pub fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.len() < 3 || bytes.len() > 64 {
        return false;
    }
    let first = bytes[0];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    bytes.iter().all(|b| {
        b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'.' || *b == b'_' || *b == b'-'
    })
}

pub fn valid_version(v: &str) -> bool {
    if v.is_empty() || v.len() > 24 {
        return false;
    }
    let core = v.split(|c| c == '-' || c == '+').next().unwrap_or(v);
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return false;
    }
    parts.iter().all(|p| {
        !p.is_empty()
            && p.len() <= 5
            && p.bytes().all(|b| b.is_ascii_digit())
            && (*p == "0" || !p.starts_with('0'))
    })
}

fn is_allowed_widget_url(url: &str) -> bool {
    let u = url.trim();
    (u.starts_with("http://") || u.starts_with("https://") || u.starts_with("millm://") || u == "about:blank")
        && !u.contains(char::is_whitespace)
        && u.chars().count() <= 500
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = r#"{
        "id": "bloqueador-basico",
        "name": "Bloqueador básico",
        "version": "1.0.0",
        "api_version": "1.0",
        "description": "Bloquea anuncios y agrega un botón al Diario.",
        "permissions": ["net:block", "ui:toolbar", "storage:local"],
        "net_rules": [{"id": "ads", "action": "block", "pattern": "||ads.example^"}],
        "ui_widgets": [{"id": "abrir-diario", "label": "Diario", "icon": "📔", "action": {"type": "new_tab", "url": "https://millm-studio-web.web.app/diario.html"}}]
    }"#;

    #[test]
    fn manifiesto_valido() {
        let m = parse_and_validate(VALID).expect("valido");
        assert_eq!(m.id, "bloqueador-basico");
        assert_eq!(m.permissions.len(), 3);
        assert_eq!(m.net_rules.len(), 1);
        assert_eq!(m.ui_widgets.len(), 1);
        assert!(m.dom_script.is_none());
    }

    #[test]
    fn rechaza_api_version_desconocida() {
        let raw = VALID.replace("\"1.0\"", "\"2.0\"");
        let err = parse_and_validate(&raw).expect_err("api");
        assert!(err.contains("api_version"));
    }

    #[test]
    fn rechaza_campos_desconocidos() {
        let raw = VALID.replace("\"storage:local\"", "\"storage:local\", \"camera:read\"");
        assert!(parse_and_validate(&raw).is_err());
        let raw = VALID.replace("\"api_version\": \"1.0\",", "\"api_version\": \"1.0\", \"extra\": 1,");
        assert!(parse_and_validate(&raw).is_err());
    }

    #[test]
    fn exige_permisos_coherentes() {
        let raw = VALID.replace("\"net:block\", ", "");
        let err = parse_and_validate(&raw).expect_err("net:block");
        assert!(err.contains("net:block"));

        let raw = VALID.replace("\"ui:toolbar\", ", "");
        let err = parse_and_validate(&raw).expect_err("ui:toolbar");
        assert!(err.contains("ui:toolbar"));

        let raw = r#"{"id":"dom","name":"DOM","version":"1.0.0","api_version":"1.0","permissions":[],"dom_script":{"matches":["example.com"],"js":"console.log(1)"}}"#;
        let err = parse_and_validate(raw).expect_err("dom:write");
        assert!(err.contains("dom:write"));
    }

    #[test]
    fn rechaza_id_version_y_url_invalidos() {
        let raw = VALID.replace("\"bloqueador-basico\"", "\"Bloqueador\"");
        assert!(parse_and_validate(&raw).is_err());
        let raw = VALID.replace("\"1.0.0\"", "\"1.0\"");
        assert!(parse_and_validate(&raw).is_err());
        let raw = VALID.replace("https://millm-studio-web.web.app/diario.html", "javascript:alert(1)");
        assert!(parse_and_validate(&raw).is_err());
    }

    #[test]
    fn acepta_dom_script_con_permiso() {
        let raw = r#"{"id":"tema-diario","name":"Tema Diario","version":"1.2.0","api_version":"1.0","permissions":["dom:write"],"dom_script":{"matches":["millm-studio-web.web.app","*.ejemplo.com"],"js":"document.body.dataset.tema='oscuro';","css":"body{background:#000}"}}"#;
        let m = parse_and_validate(raw).expect("valido");
        let ds = m.dom_script.expect("dom");
        assert_eq!(ds.matches.len(), 2);
    }
}
