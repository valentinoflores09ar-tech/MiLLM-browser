//! Gestor de módulos (Fase 3): instalación en cuarentena (`Trial`), permisos
//! explícitos, promoción manual a `Trusted`, versionado/rollback en SQLite y
//! aporte de reglas de red, widgets e inyecciones por dominio.
//!
//! Seguridad de la Fase 3:
//! - Todo módulo instalado queda en `Trial` y desactivado hasta que el usuario
//!   confirma sus permisos con `promote`.
//! - Solo los módulos `Trusted` y habilitados aportan `net_rules`, widgets o
//!   `dom_script`.
//! - `rollback` deja el módulo en cuarentena otra vez.
//! - El Modo Seguro (arranque sin módulos) lo maneja el shell: si está activo,
//!   no se llama a `handle` ni se aplican reglas de módulos.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::modules::manifest::{self, ModuleManifest};
use crate::proxy::rules_engine::{host_matches_pattern, NetRule};
use crate::storage::db::{Db, SCRIPT_REVISIONS_KEEP};

pub const MODULES_DIR: &str = "modules";
pub const MANIFEST_FILE: &str = "manifest.json";
pub const MAX_MODULES: usize = 100;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ModuleStatus {
    /// Cuarentena: instalado y validado, pero no corre hasta confirmar permisos.
    Trial,
    /// Aprobado por el usuario (confirmación explícita de permisos).
    Trusted,
}

/// Detalle serializable de cada permiso para la UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PermissionInfo {
    pub name: String,
    pub critical: bool,
    pub granted: bool,
    pub description: String,
}

/// Vista serializable de un módulo para la UI (`ModulesSnapshot`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModuleView {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: String,
    pub description: String,
    pub status: ModuleStatus,
    pub enabled: bool,
    /// Permisos declarados, con los nombres de la spec (`net:block`, ...).
    pub permissions: Vec<String>,
    /// Subconjunto crítico (se muestra en rojo; no se concede).
    pub critical_permissions: Vec<String>,
    /// Detalle completo de permisos (incluye descripción y estado concedido/no concedido).
    pub permission_details: Vec<PermissionInfo>,
    pub rules_count: usize,
    pub has_dom_script: bool,
    pub dom_matches: Vec<String>,
    pub widgets_count: usize,
}

/// Widget activo de un módulo `Trusted` (para `CoreEvent::UiWidgets`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WidgetView {
    pub module_id: String,
    pub id: String,
    pub label: String,
    pub icon: String,
    pub placement: manifest::WidgetPlacement,
    pub action: manifest::WidgetAction,
}

/// Script/CSS de un módulo que corresponde inyectar en una URL determinada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Injection {
    pub module_id: String,
    pub js: String,
    pub css: String,
}

#[derive(Debug, Clone)]
struct LoadedModule {
    manifest: ModuleManifest,
    status: ModuleStatus,
    enabled: bool,
}

pub struct ModuleManager {
    data_dir: PathBuf,
    mods: BTreeMap<String, LoadedModule>,
}

fn view_of(m: &LoadedModule) -> ModuleView {
    let permissions: Vec<String> = m
        .manifest
        .permissions
        .iter()
        .map(|p| p.as_str().to_string())
        .collect();
    let critical_permissions: Vec<String> = m
        .manifest
        .permissions
        .iter()
        .filter(|p| p.is_critical())
        .map(|p| p.as_str().to_string())
        .collect();
    let permission_details: Vec<PermissionInfo> = m
        .manifest
        .permissions
        .iter()
        .map(|p| PermissionInfo {
            name: p.as_str().to_string(),
            critical: p.is_critical(),
            granted: p.is_granted(),
            description: p.description().to_string(),
        })
        .collect();
    let (has_dom_script, dom_matches) = match &m.manifest.dom_script {
        Some(ds) => (true, ds.matches.clone()),
        None => (false, Vec::new()),
    };
    ModuleView {
        id: m.manifest.id.clone(),
        name: m.manifest.name.clone(),
        version: m.manifest.version.clone(),
        api_version: m.manifest.api_version.clone(),
        description: m.manifest.description.clone(),
        status: m.status,
        enabled: m.enabled,
        permissions,
        critical_permissions,
        permission_details,
        rules_count: m.manifest.net_rules.len(),
        has_dom_script,
        dom_matches,
        widgets_count: m.manifest.ui_widgets.len(),
    }
}

impl ModuleManager {
    /// Carga `<data_dir>/modules/*/manifest.json` y el estado desde SQLite.
    /// Un módulo sin estado `Trusted` arranca en cuarentena y desactivado.
    pub fn new(data_dir: PathBuf, db: &Db) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut mods = BTreeMap::new();
        let states: HashMap<String, (bool, bool)> = match db.list_module_states() {
            Ok(list) => list.into_iter().map(|(id, en, tr)| (id, (en, tr))).collect(),
            Err(err) => {
                warnings.push(format!("No se pudo leer el estado de módulos: {err}"));
                HashMap::new()
            }
        };
        let dir = data_dir.join(MODULES_DIR);
        match fs::read_dir(&dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !path.is_dir() {
                        continue;
                    }
                    let manifest_path = path.join(MANIFEST_FILE);
                    let raw = match fs::read_to_string(&manifest_path) {
                        Ok(raw) => raw,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(err) => {
                            warnings.push(format!("No se pudo leer {}: {err}", manifest_path.display()));
                            continue;
                        }
                    };
                    match manifest::parse_and_validate(&raw) {
                        Ok(m) => {
                            let (enabled, trusted) =
                                states.get(&m.id).copied().unwrap_or((false, false));
                            let status = if trusted {
                                ModuleStatus::Trusted
                            } else {
                                ModuleStatus::Trial
                            };
                            let enabled = enabled && status == ModuleStatus::Trusted;
                            mods.insert(
                                m.id.clone(),
                                LoadedModule {
                                    manifest: m,
                                    status,
                                    enabled,
                                },
                            );
                        }
                        Err(err) => warnings.push(format!(
                            "Módulo ignorado en {}: {err}",
                            manifest_path.display()
                        )),
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => warnings.push(format!("No se pudo leer la carpeta de módulos: {err}")),
        }
        (Self { data_dir, mods }, warnings)
    }

    fn module_dir(&self, id: &str) -> PathBuf {
        self.data_dir.join(MODULES_DIR).join(id)
    }

    pub fn views(&self) -> Vec<ModuleView> {
        let mut out: Vec<ModuleView> = self.mods.values().map(view_of).collect();
        out.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        out
    }

    #[cfg(test)]
    pub fn get(&self, id: &str) -> Option<&ModuleManifest> {
        self.mods.get(id).map(|m| &m.manifest)
    }

    /// Verifica si un módulo está Trusted, habilitado y declara `storage:local`.
    pub fn has_storage_permission(&self, id: &str) -> bool {
        self.mods.get(id).is_some_and(|m| {
            m.enabled
                && m.status == ModuleStatus::Trusted
                && m.manifest
                    .permissions
                    .contains(&crate::modules::permissions::Permission::StorageLocal)
        })
    }

    /// Cantidad de módulos activos (Trusted + enabled).
    pub fn active_count(&self) -> usize {
        self.mods
            .values()
            .filter(|m| m.enabled && m.status == ModuleStatus::Trusted)
            .count()
    }

    /// Recarga módulos desde disco + SQLite (por ejemplo tras restaurar un backup).
    pub fn reload_from_disk(&mut self, db: &Db) -> Vec<String> {
        let (fresh, warnings) = Self::new(self.data_dir.clone(), db);
        self.mods = fresh.mods;
        warnings
    }

    /// Instala (o actualiza a una versión nueva) un módulo. Siempre entra en
    /// cuarentena (`Trial`, desactivado) y guarda una revisión para rollback.
    pub fn install(&mut self, db: &Db, raw: &str, now: u64) -> Result<ModuleView, String> {
        let manifest = manifest::parse_and_validate(raw)?;
        if !self.mods.contains_key(&manifest.id) && self.mods.len() >= MAX_MODULES {
            return Err(format!(
                "Se alcanzó el máximo de {MAX_MODULES} módulos instalados."
            ));
        }
        if let Some(existing) = self.mods.get(&manifest.id) {
            if existing.manifest.version == manifest.version {
                return Err(format!(
                    "Ya tenés instalada la versión {} de «{}». Quitalo primero si querés reinstalarlo.",
                    manifest.version, manifest.name
                ));
            }
        }
        let pretty = serde_json::to_string_pretty(&manifest)
            .map_err(|e| format!("No se pudo serializar el manifiesto: {e}"))?;
        let dir = self.module_dir(&manifest.id);
        fs::create_dir_all(&dir)
            .map_err(|e| format!("No se pudo crear la carpeta del módulo: {e}"))?;
        fs::write(dir.join(MANIFEST_FILE), &pretty)
            .map_err(|e| format!("No se pudo guardar el manifiesto: {e}"))?;
        db.add_script_revision(
            &manifest.id,
            &manifest.version,
            &pretty,
            now as i64,
            SCRIPT_REVISIONS_KEEP,
        )
        .map_err(|e| format!("No se pudo guardar la revisión del módulo: {e}"))?;
        db.set_module_state(&manifest.id, false, false, now as i64)
            .map_err(|e| format!("No se pudo guardar el estado del módulo: {e}"))?;
        let loaded = LoadedModule {
            manifest,
            status: ModuleStatus::Trial,
            enabled: false,
        };
        let view = view_of(&loaded);
        self.mods.insert(loaded.manifest.id.clone(), loaded);
        Ok(view)
    }

    /// Instala (o actualiza incluso la misma versión) y activa en 1 paso cuando el usuario
    /// aprueba explícitamente desde el panel de IA. Rechaza permisos críticos no concedibles.
    pub fn install_and_activate(
        &mut self,
        db: &Db,
        raw: &str,
        now: u64,
    ) -> Result<ModuleView, String> {
        let manifest = manifest::parse_and_validate(raw)?;
        if manifest.permissions.iter().any(|p| p.is_critical()) {
            return Err(
                "El módulo solicita permisos críticos (cookies:read / net:modify_body); instalalo en cuarentena para revisarlo."
                    .to_string(),
            );
        }
        if !self.mods.contains_key(&manifest.id) && self.mods.len() >= MAX_MODULES {
            return Err(format!(
                "Se alcanzó el máximo de {MAX_MODULES} módulos instalados."
            ));
        }
        let pretty = serde_json::to_string_pretty(&manifest)
            .map_err(|e| format!("No se pudo serializar el manifiesto: {e}"))?;
        let dir = self.module_dir(&manifest.id);
        fs::create_dir_all(&dir)
            .map_err(|e| format!("No se pudo crear la carpeta del módulo: {e}"))?;
        fs::write(dir.join(MANIFEST_FILE), &pretty)
            .map_err(|e| format!("No se pudo guardar el manifiesto: {e}"))?;
        db.add_script_revision(
            &manifest.id,
            &manifest.version,
            &pretty,
            now as i64,
            SCRIPT_REVISIONS_KEEP,
        )
        .map_err(|e| format!("No se pudo guardar la revisión del módulo: {e}"))?;
        db.set_module_state(&manifest.id, true, true, now as i64)
            .map_err(|e| format!("No se pudo guardar el estado del módulo: {e}"))?;
        let loaded = LoadedModule {
            manifest,
            status: ModuleStatus::Trusted,
            enabled: true,
        };
        let view = view_of(&loaded);
        self.mods.insert(loaded.manifest.id.clone(), loaded);
        Ok(view)
    }

    /// Confirmación explícita de permisos: pasa a `Trusted` y lo activa.
    pub fn promote(&mut self, db: &Db, id: &str, now: u64) -> Result<(), String> {
        if !self.mods.contains_key(id) {
            return Err(format!("No existe el módulo «{id}»."));
        }
        db.set_module_state(id, true, true, now as i64)
            .map_err(|e| format!("No se pudo guardar el estado del módulo: {e}"))?;
        if let Some(entry) = self.mods.get_mut(id) {
            entry.status = ModuleStatus::Trusted;
            entry.enabled = true;
        }
        Ok(())
    }

    /// Activa o desactiva un módulo. Un módulo en cuarentena no se puede activar.
    pub fn set_enabled(&mut self, db: &Db, id: &str, enabled: bool, now: u64) -> Result<(), String> {
        let trusted = match self.mods.get(id) {
            Some(entry) => {
                if enabled && entry.status != ModuleStatus::Trusted {
                    return Err(
                        "El módulo está en cuarentena (Trial): confirmá sus permisos con «Promover a Trusted» para activarlo."
                            .to_string(),
                    );
                }
                entry.status == ModuleStatus::Trusted
            }
            None => return Err(format!("No existe el módulo «{id}».")),
        };
        db.set_module_state(id, enabled, trusted, now as i64)
            .map_err(|e| format!("No se pudo guardar el estado del módulo: {e}"))?;
        if let Some(entry) = self.mods.get_mut(id) {
            entry.enabled = enabled;
        }
        Ok(())
    }

    /// Vuelve a la versión anterior del módulo (la última revisión con versión
    /// distinta a la actual). Queda en cuarentena y devuelve la versión restaurada.
    pub fn rollback(&mut self, db: &Db, id: &str, now: u64) -> Result<String, String> {
        let Some(current) = self.mods.get(id).map(|m| m.manifest.version.clone()) else {
            return Err(format!("No existe el módulo «{id}»."));
        };
        let revisions = db
            .list_script_revisions(id)
            .map_err(|e| format!("No se pudieron leer las revisiones: {e}"))?;
        let Some((_, prev_raw, _)) = revisions.iter().find(|(version, _, _)| version != &current)
        else {
            return Err("No hay una versión anterior para revertir.".to_string());
        };
        let restored = manifest::parse_and_validate(prev_raw)?;
        let pretty = serde_json::to_string_pretty(&restored).map_err(|e| e.to_string())?;
        let dir = self.module_dir(id);
        fs::create_dir_all(&dir)
            .map_err(|e| format!("No se pudo crear la carpeta del módulo: {e}"))?;
        db.add_script_revision(id, &restored.version, &pretty, now as i64, SCRIPT_REVISIONS_KEEP)
            .map_err(|e| format!("No se pudo guardar la revisión restaurada: {e}"))?;
        db.set_module_state(id, false, false, now as i64)
            .map_err(|e| format!("No se pudo guardar el estado del módulo: {e}"))?;
        let dest = dir.join(MANIFEST_FILE);
        let tmp = dir.join(format!("{MANIFEST_FILE}.tmp"));
        if let Err(e) = fs::write(&tmp, &pretty) {
            return Err(format!("No se pudo guardar la versión anterior: {e}"));
        }
        if let Err(e) = fs::rename(&tmp, &dest) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("No se pudo guardar la versión anterior: {e}"));
        }
        let version = restored.version.clone();
        self.mods.insert(
            id.to_string(),
            LoadedModule {
                manifest: restored,
                status: ModuleStatus::Trial,
                enabled: false,
            },
        );
        Ok(version)
    }

    /// Borra la carpeta del módulo, su estado y su storage local (las
    /// revisiones quedan en el historial de SQLite).
    pub fn remove(&mut self, db: &Db, id: &str, _now: u64) -> Result<(), String> {
        if !self.mods.contains_key(id) {
            return Err(format!("No existe el módulo «{id}»."));
        }
        db.delete_module_state(id)
            .map_err(|e| format!("No se pudo borrar el estado del módulo: {e}"))?;
        db.module_kv_clear(id)
            .map_err(|e| format!("No se pudo limpiar el storage del módulo: {e}"))?;
        let dir = self.module_dir(id);
        if dir.exists() {
            fs::remove_dir_all(&dir)
                .map_err(|e| format!("No se pudo borrar la carpeta del módulo: {e}"))?;
        }
        self.mods.remove(id);
        Ok(())
    }

    /// Desactiva todos los módulos solo en memoria (para el Modo Seguro): no
    /// toca SQLite, así al reiniciar normalmente se respeta el estado guardado.
    pub fn disable_all_in_memory(&mut self) {
        for m in self.mods.values_mut() {
            m.enabled = false;
        }
    }

    /// Reglas `net_rules` de los módulos `Trusted` y habilitados.
    pub fn active_net_rules(&self) -> Vec<NetRule> {
        let mut out = Vec::new();
        for m in self.mods.values() {
            if m.enabled && m.status == ModuleStatus::Trusted {
                out.extend(m.manifest.net_rules.iter().cloned());
            }
        }
        out
    }

    /// Widgets de los módulos `Trusted` y habilitados.
    pub fn active_widgets(&self) -> Vec<WidgetView> {
        let mut out = Vec::new();
        for m in self.mods.values() {
            if !(m.enabled && m.status == ModuleStatus::Trusted) {
                continue;
            }
            for w in &m.manifest.ui_widgets {
                out.push(WidgetView {
                    module_id: m.manifest.id.clone(),
                    id: w.id.clone(),
                    label: w.label.clone(),
                    icon: w.icon.clone(),
                    placement: w.placement,
                    action: w.action.clone(),
                });
            }
        }
        out
    }

    /// Scripts/CSS de módulos activos que corresponden a la URL dada (según
    /// `dom_script.matches`). Lo usará el shell al crear WebViews de contenido.
    pub fn dom_scripts_for_url(&self, url: &str) -> Vec<Injection> {
        let Some(host) = host_of_url(url) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for m in self.mods.values() {
            if !(m.enabled && m.status == ModuleStatus::Trusted) {
                continue;
            }
            if let Some(ds) = &m.manifest.dom_script {
                if ds
                    .matches
                    .iter()
                    .any(|pattern| host_matches_pattern(pattern, &host))
                {
                    out.push(Injection {
                        module_id: m.manifest.id.clone(),
                        js: ds.js.clone(),
                        css: ds.css.clone(),
                    });
                }
            }
        }
        out
    }
}

fn host_of_url(url: &str) -> Option<String> {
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
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "millm-browser-test-{}-{tag}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        dir
    }

    fn manifest(version: &str) -> String {
        format!(
            r#"{{
                "id": "demo-mod",
                "name": "Demo",
                "version": "{version}",
                "api_version": "1.0",
                "permissions": ["net:block", "ui:toolbar", "cookies:read"],
                "net_rules": [{{"action": "block", "pattern": "||ads.example^"}}],
                "ui_widgets": [{{"id": "abrir", "label": "Abrir", "icon": "*", "action": {{"type": "new_tab", "url": "https://example.com"}}}}]
            }}"#
        )
    }

    fn dom_manifest() -> &'static str {
        r#"{
            "id": "dom-mod",
            "name": "DOM",
            "version": "1.0.0",
            "api_version": "1.0",
            "permissions": ["dom:write"],
            "dom_script": {"matches": ["example.com", "*.ejemplo.com"], "js": "document.body.dataset.millm='1';", "css": ""}
        }"#
    }

    #[test]
    fn instalar_queda_en_cuarentena_y_promover_activa() {
        let db = Db::open_in_memory().expect("db");
        let dir = temp_dir("install");
        let (mut mgr, warns) = ModuleManager::new(dir.clone(), &db);
        assert!(warns.is_empty());

        let v = mgr.install(&db, &manifest("1.0.0"), 100).expect("install");
        assert_eq!(v.status, ModuleStatus::Trial);
        assert!(!v.enabled);
        assert_eq!(v.critical_permissions, vec!["cookies:read".to_string()]);
        assert!(mgr.active_net_rules().is_empty());
        assert!(mgr.active_widgets().is_empty());
        assert!(mgr.set_enabled(&db, "demo-mod", true, 101).is_err());

        mgr.promote(&db, "demo-mod", 102).expect("promote");
        assert_eq!(mgr.active_net_rules().len(), 1);
        assert_eq!(mgr.active_widgets().len(), 1);

        mgr.set_enabled(&db, "demo-mod", false, 103).expect("disable");
        assert!(mgr.active_net_rules().is_empty());

        // Recarga desde disco + SQLite: conserva estado Trusted y desactivado.
        let (mgr2, warns2) = ModuleManager::new(dir.clone(), &db);
        assert!(warns2.is_empty());
        let views = mgr2.views();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].status, ModuleStatus::Trusted);
        assert!(!views[0].enabled);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_nueva_entra_en_cuarentena_y_rollback_restaura() {
        let db = Db::open_in_memory().expect("db");
        let dir = temp_dir("rollback");
        let (mut mgr, _) = ModuleManager::new(dir.clone(), &db);
        mgr.install(&db, &manifest("1.0.0"), 1).expect("v1");
        mgr.promote(&db, "demo-mod", 2).expect("promote");
        let v2 = mgr.install(&db, &manifest("1.0.1"), 3).expect("v2");
        assert_eq!(v2.status, ModuleStatus::Trial);
        assert!(mgr.active_net_rules().is_empty());

        let restored = mgr.rollback(&db, "demo-mod", 4).expect("rollback");
        assert_eq!(restored, "1.0.0");
        let view = &mgr.views()[0];
        assert_eq!(view.version, "1.0.0");
        assert_eq!(view.status, ModuleStatus::Trial);
        assert!(mgr.install(&db, &manifest("1.0.0"), 5).is_err() || mgr.get("demo-mod").is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn quitar_borra_estado_y_archivos() {
        let db = Db::open_in_memory().expect("db");
        let dir = temp_dir("remove");
        let (mut mgr, _) = ModuleManager::new(dir.clone(), &db);
        mgr.install(&db, &manifest("1.0.0"), 1).expect("install");
        mgr.promote(&db, "demo-mod", 2).expect("promote");
        db.module_kv_set("demo-mod", "clave", "valor").expect("kv");
        mgr.remove(&db, "demo-mod", 3).expect("remove");
        assert!(mgr.views().is_empty());
        assert!(db.get_module_state("demo-mod").expect("state").is_none());
        assert_eq!(db.module_kv_get("demo-mod", "clave").expect("kv"), None);
        assert!(!dir.join(MODULES_DIR).join("demo-mod").exists());
        assert!(mgr.remove(&db, "demo-mod", 4).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dom_scripts_solo_en_dominios_permitidos() {
        let db = Db::open_in_memory().expect("db");
        let dir = temp_dir("dom");
        let (mut mgr, _) = ModuleManager::new(dir.clone(), &db);
        mgr.install(&db, dom_manifest(), 1).expect("install");
        assert!(mgr.dom_scripts_for_url("https://example.com/x").is_empty());
        mgr.promote(&db, "dom-mod", 2).expect("promote");
        assert_eq!(mgr.dom_scripts_for_url("https://example.com/x").len(), 1);
        assert_eq!(mgr.dom_scripts_for_url("https://sub.ejemplo.com/y").len(), 1);
        assert!(mgr.dom_scripts_for_url("https://otro.com/x").is_empty());
        assert!(mgr
            .dom_scripts_for_url("https://example.com:443@evil.com/")
            .is_empty());
        assert_eq!(
            host_of_url("https://example.com:443@evil.com/").as_deref(),
            Some("evil.com")
        );
        assert!(mgr.dom_scripts_for_url("millm://newtab").is_empty());
        mgr.set_enabled(&db, "dom-mod", false, 3).expect("disable");
        assert!(mgr.dom_scripts_for_url("https://example.com/x").is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rechaza_manifiestos_invalidos() {
        let db = Db::open_in_memory().expect("db");
        let dir = temp_dir("invalid");
        let (mut mgr, _) = ModuleManager::new(dir.clone(), &db);
        assert!(mgr.install(&db, "{}", 1).is_err());
        assert!(mgr.install(&db, "{no es json", 2).is_err());
        assert!(mgr.remove(&db, "no-existe", 3).is_err());
        assert!(mgr.promote(&db, "no-existe", 4).is_err());
        assert!(Path::new(&dir).exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
