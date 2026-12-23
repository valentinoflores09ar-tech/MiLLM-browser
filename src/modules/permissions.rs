//! Permisos explícitos que un módulo puede declarar en `millm_module.json`.
//!
//! Los permisos críticos (`cookies:read`, `net:modify_body`) se muestran en
//! rojo en la interfaz y en la Fase 3 quedan **declarados pero no concedidos**
//! (el runtime todavía no puede otorgarlos).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Permission {
    #[serde(rename = "net:block")]
    NetBlock,
    #[serde(rename = "dom:write")]
    DomWrite,
    #[serde(rename = "ui:toolbar")]
    UiToolbar,
    #[serde(rename = "storage:local")]
    StorageLocal,
    #[serde(rename = "cookies:read")]
    CookiesRead,
    #[serde(rename = "net:modify_body")]
    NetModifyBody,
}

impl Permission {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NetBlock => "net:block",
            Self::DomWrite => "dom:write",
            Self::UiToolbar => "ui:toolbar",
            Self::StorageLocal => "storage:local",
            Self::CookiesRead => "cookies:read",
            Self::NetModifyBody => "net:modify_body",
        }
    }

    /// Permisos críticos (se resaltan en rojo y requieren confirmación extra).
    pub fn is_critical(self) -> bool {
        matches!(self, Self::CookiesRead | Self::NetModifyBody)
    }

    /// En esta versión, los críticos se declaran pero no se conceden.
    pub fn is_granted(self) -> bool {
        !self.is_critical()
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::NetBlock => "Agregar reglas de bloqueo al proxy local (net_rules).",
            Self::DomWrite => "Inyectar JS/CSS en páginas de los dominios permitidos por el módulo.",
            Self::UiToolbar => "Agregar botones o paneles a la interfaz del navegador.",
            Self::StorageLocal => "Guardar datos propios del módulo en la base local.",
            Self::CookiesRead => {
                "CRÍTICO: leer cookies de los sitios. No concedido en esta versión."
            }
            Self::NetModifyBody => {
                "CRÍTICO: modificar el cuerpo del tráfico HTTPS (requiere MITM). No concedido en esta versión."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn criticos_marcados() {
        assert!(Permission::CookiesRead.is_critical());
        assert!(Permission::NetModifyBody.is_critical());
        assert!(!Permission::NetBlock.is_critical());
        assert!(!Permission::CookiesRead.is_granted());
        assert!(Permission::UiToolbar.is_granted());
    }

    #[test]
    fn serde_usa_los_nombres_de_la_spec() {
        let p: Permission = serde_json::from_str("\"net:modify_body\"").expect("perm");
        assert_eq!(p, Permission::NetModifyBody);
        let s = serde_json::to_string(&Permission::StorageLocal).expect("json");
        assert_eq!(s, "\"storage:local\"");
    }
}
