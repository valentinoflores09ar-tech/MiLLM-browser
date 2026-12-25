//! Motor de módulos (Fase 3): contrato `millm_module.json` v1.0, permisos
//! explícitos, gestor con cuarentena/rollback y manejador de mensajes IPC.

pub mod manifest;
pub mod manager;
pub mod permissions;
pub mod prompt_guide;

pub use manager::ModuleManager;

use std::sync::RwLock;

use crate::core::console::Console;
use crate::core::ipc::{CoreEvent, UiMessage};
use crate::proxy::rules_engine::RulesEngine;
use crate::storage::db::Db;

/// Contexto para despachar mensajes del motor de módulos sin superar el límite de argumentos.
pub struct ModuleHandleCtx<'a> {
    pub db: &'a Db,
    pub console: &'a mut Console,
    pub now: u64,
    pub rules: &'a RwLock<RulesEngine>,
    pub base: &'a RulesEngine,
    pub proxy_addr: Option<&'a str>,
}

/// `true` si el mensaje pertenece al motor de módulos (lo intercepta el shell).
pub fn is_module_message(message: &UiMessage) -> bool {
    matches!(
        message,
        UiMessage::ListModules
            | UiMessage::InstallModule { .. }
            | UiMessage::InstallAndActivateModule { .. }
            | UiMessage::SetModuleEnabled { .. }
            | UiMessage::PromoteModule { .. }
            | UiMessage::RollbackModule { .. }
            | UiMessage::RemoveModule { .. }
            | UiMessage::GetPromptGuide
    )
}

/// Procesa un mensaje de módulos, actualiza el `RulesEngine` compartido con el
/// proxy cuando cambian los módulos activos y devuelve los eventos para la UI.
pub fn handle(
    message: UiMessage,
    manager: &mut ModuleManager,
    ctx: &mut ModuleHandleCtx<'_>,
) -> Vec<CoreEvent> {
    let mut events: Vec<CoreEvent> = Vec::new();
    let mut changed = false;

    match message {
        UiMessage::ListModules => {}
        UiMessage::GetPromptGuide => {
            events.push(CoreEvent::PromptGuide {
                text: prompt_guide::PROMPT_GUIDE.to_string(),
            });
            return events;
        }
        UiMessage::InstallModule { manifest_json } => {
            match manager.install(ctx.db, &manifest_json, ctx.now) {
                Ok(view) => {
                    let entry = ctx.console.info(
                        format!(
                            "Módulo «{}» {} instalado en cuarentena (Trial). Confirmá sus permisos para activarlo.",
                            view.name, view.version
                        ),
                        ctx.now,
                    );
                    events.push(CoreEvent::Log { entry });
                    changed = true;
                }
                Err(err) => {
                    let entry = ctx
                        .console
                        .warn(format!("No se pudo instalar el módulo: {err}"), ctx.now);
                    events.push(CoreEvent::Log { entry });
                    events.push(CoreEvent::ModuleError { message: err });
                }
            }
        }
        UiMessage::InstallAndActivateModule { manifest_json } => {
            match manager.install_and_activate(ctx.db, &manifest_json, ctx.now) {
                Ok(view) => {
                    let entry = ctx.console.info(
                        format!(
                            "Módulo «{}» {} instalado y activado (Trusted).",
                            view.name, view.version
                        ),
                        ctx.now,
                    );
                    events.push(CoreEvent::Log { entry });
                    changed = true;
                }
                Err(err) => {
                    let entry = ctx
                        .console
                        .warn(format!("No se pudo activar el módulo: {err}"), ctx.now);
                    events.push(CoreEvent::Log { entry });
                    events.push(CoreEvent::ModuleError { message: err });
                }
            }
        }
        UiMessage::SetModuleEnabled {
            module_id,
            enabled,
        } => match manager.set_enabled(ctx.db, &module_id, enabled, ctx.now) {
            Ok(()) => {
                let entry = ctx.console.info(
                    format!(
                        "Módulo {module_id}: {}",
                        if enabled { "activado" } else { "desactivado" }
                    ),
                    ctx.now,
                );
                events.push(CoreEvent::Log { entry });
                changed = true;
            }
            Err(err) => {
                let entry = ctx
                    .console
                    .warn(format!("Módulo {module_id}: {err}"), ctx.now);
                events.push(CoreEvent::Log { entry });
                events.push(CoreEvent::ModuleError { message: err });
            }
        },
        UiMessage::PromoteModule { module_id } => match manager.promote(ctx.db, &module_id, ctx.now)
        {
            Ok(()) => {
                let entry = ctx.console.info(
                    format!(
                        "Módulo {module_id} promovido a Trusted y activado (permisos confirmados)."
                    ),
                    ctx.now,
                );
                events.push(CoreEvent::Log { entry });
                changed = true;
            }
            Err(err) => {
                let entry = ctx
                    .console
                    .warn(format!("Módulo {module_id}: {err}"), ctx.now);
                events.push(CoreEvent::Log { entry });
                events.push(CoreEvent::ModuleError { message: err });
            }
        },
        UiMessage::RollbackModule { module_id } => {
            match manager.rollback(ctx.db, &module_id, ctx.now) {
                Ok(version) => {
                    let entry = ctx.console.info(
                        format!(
                            "Módulo {module_id} revertido a la versión {version} (queda en cuarentena)."
                        ),
                        ctx.now,
                    );
                    events.push(CoreEvent::Log { entry });
                    changed = true;
                }
                Err(err) => {
                    let entry = ctx
                        .console
                        .warn(format!("Módulo {module_id}: {err}"), ctx.now);
                    events.push(CoreEvent::Log { entry });
                    events.push(CoreEvent::ModuleError { message: err });
                }
            }
        }
        UiMessage::RemoveModule { module_id } => match manager.remove(ctx.db, &module_id, ctx.now) {
            Ok(()) => {
                let entry = ctx
                    .console
                    .info(format!("Módulo {module_id} eliminado."), ctx.now);
                events.push(CoreEvent::Log { entry });
                changed = true;
            }
            Err(err) => {
                let entry = ctx
                    .console
                    .warn(format!("Módulo {module_id}: {err}"), ctx.now);
                events.push(CoreEvent::Log { entry });
                events.push(CoreEvent::ModuleError { message: err });
            }
        },
        // El resto de los mensajes los maneja `ipc::dispatch`.
        _ => return events,
    }

    if changed {
        let composed = ctx.base.extended_with(&manager.active_net_rules());
        let total = composed.len();
        match ctx.rules.write() {
            Ok(mut guard) => *guard = composed,
            Err(poisoned) => *poisoned.into_inner() = composed,
        }
        events.push(CoreEvent::ProxyInfo {
            address: ctx.proxy_addr.unwrap_or("desactivado").to_string(),
            rules: total,
        });
    }
    events.push(CoreEvent::ModulesSnapshot {
        modules: manager.views(),
    });
    events.push(CoreEvent::UiWidgets {
        widgets: manager.active_widgets(),
    });
    events
}
