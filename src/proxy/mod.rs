//! Fase 2: proxy local HTTP/HTTPS + motor de reglas `net_rules` + Consola Interna.
//!
//! El proxy escucha **solo en 127.0.0.1** y:
//! - aplica reglas declarativas de bloqueo (`net_rules.json` en la carpeta de datos);
//! - reenvía HTTP plano por internet;
//! - tuneliza HTTPS con `CONNECT` (sin MITM todavía: no desencripta ni modifica
//!   cuerpos; eso requiere CA raíz propia y queda para una fase posterior).
//!
//! Eventos del proxy (`ProxyEvent`) se reenvían a la Consola Interna del Chrome.

pub mod rules_engine;
pub mod server;

pub use rules_engine::RulesEngine;
pub use server::{bind, serve, ProxyEvent};
