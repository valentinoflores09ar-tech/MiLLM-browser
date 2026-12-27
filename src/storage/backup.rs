//! Exportación e importación cifrada del perfil local (Fase 4).
//!
//! Empaqueta en un solo archivo `.millm-backup.enc` cifrado con AES-256-GCM + Argon2id:
//! - snapshot consistente de la base SQLite (`millm-browser.sqlite3`),
//! - reglas base `net_rules.json` (si existen),
//! - todos los manifiestos instalados en `<data_dir>/modules/<id>/manifest.json`.
//!
//! Antes de restaurar en disco, valida integridad criptográfica, cabecera SQLite,
//! JSON de reglas y cada manifiesto de módulo (previniendo path traversal).

use std::fs;
use std::path::Path;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::modules::manager::{MANIFEST_FILE, MODULES_DIR};
use crate::modules::manifest;
use crate::proxy::rules_engine::{RulesEngine, RULES_FILE};
use crate::storage::db::Db;
use crate::storage::migration::StoredCookie;
use crate::vault::crypto::{
    decrypt_with_passphrase, encrypt_with_passphrase, EncryptedEnvelope,
};

const BACKUP_AAD: &[u8] = b"millm-browser-backup-v1";
const BACKUP_FORMAT_VERSION: u32 = 2;
const SQLITE_MAGIC: &[u8] = b"SQLite format 3\0";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupModuleFile {
    id: String,
    manifest_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProfileBackupPayload {
    format_version: u32,
    exported_at_unix: u64,
    app_version: String,
    db_sqlite_b64: String,
    net_rules_json: Option<String>,
    modules: Vec<BackupModuleFile>,
    #[serde(default)]
    cookies: Vec<StoredCookie>,
}

/// Resumen devuelto a la UI y consola tras exportar o importar un respaldo.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupSummary {
    pub path: String,
    pub db_bytes: usize,
    pub modules_count: usize,
    pub has_net_rules: bool,
    #[serde(default)]
    pub cookies_count: usize,
    pub exported_at_unix: u64,
}

/// Exporta la base SQLite abierta, `net_rules.json` y los módulos a un archivo cifrado.
#[allow(dead_code)]
pub fn export_encrypted(
    db: &Db,
    data_dir: &Path,
    output_path: &Path,
    passphrase: &str,
    now: u64,
) -> anyhow::Result<BackupSummary> {
    export_encrypted_with_cookies(db, data_dir, output_path, passphrase, now, Vec::new())
}

/// Exporta el perfil completo incluyendo opcionalmente cookies de WebView2.
pub fn export_encrypted_with_cookies(
    db: &Db,
    data_dir: &Path,
    output_path: &Path,
    passphrase: &str,
    now: u64,
    cookies: Vec<StoredCookie>,
) -> anyhow::Result<BackupSummary> {
    let db_bytes = db.snapshot_bytes(&std::env::temp_dir())?;
    if !db_bytes.starts_with(SQLITE_MAGIC) {
        anyhow::bail!("snapshot SQLite inválido");
    }

    let rules_path = data_dir.join(RULES_FILE);
    let net_rules_json = match fs::read_to_string(&rules_path) {
        Ok(raw) => Some(raw),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(anyhow::anyhow!("no se pudo leer {RULES_FILE}: {err}")),
    };

    let mut modules = Vec::new();
    let mods_dir = data_dir.join(MODULES_DIR);
    if mods_dir.exists() {
        for entry in fs::read_dir(&mods_dir)?.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let manifest_path = path.join(MANIFEST_FILE);
            if !manifest_path.exists() {
                continue;
            }
            let raw = fs::read_to_string(&manifest_path)?;
            if let Ok(parsed) = manifest::parse_and_validate(&raw) {
                modules.push(BackupModuleFile {
                    id: parsed.id,
                    manifest_json: raw,
                });
            }
        }
    }

    let summary = BackupSummary {
        path: output_path.display().to_string(),
        db_bytes: db_bytes.len(),
        modules_count: modules.len(),
        has_net_rules: net_rules_json.is_some(),
        cookies_count: cookies.len(),
        exported_at_unix: now,
    };

    let payload = ProfileBackupPayload {
        format_version: BACKUP_FORMAT_VERSION,
        exported_at_unix: now,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        db_sqlite_b64: STANDARD.encode(&db_bytes),
        net_rules_json,
        modules,
        cookies,
    };

    let mut plain = serde_json::to_vec(&payload)?;
    let envelope = encrypt_with_passphrase(passphrase, &plain, BACKUP_AAD);
    plain.zeroize();
    let envelope = envelope.map_err(|e| anyhow::anyhow!("{e}"))?;

    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let json = serde_json::to_string_pretty(&envelope)?;
    fs::write(output_path, json)?;
    Ok(summary)
}

/// Descifra, valida y restaura un perfil en `target_data_dir`.
/// Nota: el llamador debe cerrar primero cualquier conexión abierta a
/// `<target_data_dir>/millm-browser.sqlite3` (especialmente en Windows).
#[allow(dead_code)]
pub fn import_encrypted(
    input_path: &Path,
    target_data_dir: &Path,
    passphrase: &str,
) -> anyhow::Result<BackupSummary> {
    let (summary, _) = import_encrypted_with_cookies(input_path, target_data_dir, passphrase)?;
    Ok(summary)
}

/// Descifra y restaura un perfil devolviendo además las cookies almacenadas (si v2).
pub fn import_encrypted_with_cookies(
    input_path: &Path,
    target_data_dir: &Path,
    passphrase: &str,
) -> anyhow::Result<(BackupSummary, Vec<StoredCookie>)> {
    let raw = fs::read_to_string(input_path)
        .map_err(|e| anyhow::anyhow!("no se pudo leer el backup {}: {e}", input_path.display()))?;
    let envelope: EncryptedEnvelope = serde_json::from_str(&raw)
        .map_err(|e| anyhow::anyhow!("archivo de backup inválido: {e}"))?;
    let mut plain = decrypt_with_passphrase(passphrase, &envelope, BACKUP_AAD)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let parsed = serde_json::from_slice::<ProfileBackupPayload>(&plain);
    plain.zeroize();
    let payload = parsed.map_err(|e| anyhow::anyhow!("contenido de backup corrupto: {e}"))?;

    if payload.format_version != 1 && payload.format_version != BACKUP_FORMAT_VERSION {
        anyhow::bail!(
            "versión de backup no soportada: {}",
            payload.format_version
        );
    }

    let db_bytes = STANDARD
        .decode(&payload.db_sqlite_b64)
        .map_err(|_| anyhow::anyhow!("Base64 inválido en la base del backup"))?;
    if !db_bytes.starts_with(SQLITE_MAGIC) {
        anyhow::bail!("el backup no contiene una base SQLite válida");
    }

    if let Some(rules_raw) = &payload.net_rules_json {
        RulesEngine::from_json_str(rules_raw)
            .map_err(|e| anyhow::anyhow!("net_rules.json inválido en el backup: {e}"))?;
    }

    // Validar TODOS los módulos antes de escribir nada en disco (anti path-traversal).
    let mut validated_modules = Vec::with_capacity(payload.modules.len());
    for item in &payload.modules {
        if !manifest::valid_id(&item.id) {
            anyhow::bail!("id de módulo inválido en el backup: «{}»", item.id);
        }
        let m = manifest::parse_and_validate(&item.manifest_json)
            .map_err(|e| anyhow::anyhow!("módulo «{}» inválido en el backup: {e}", item.id))?;
        if m.id != item.id {
            anyhow::bail!(
                "inconsistencia de id en el backup: carpeta «{}» vs manifiesto «{}»",
                item.id,
                m.id
            );
        }
        validated_modules.push((item.id.clone(), item.manifest_json.clone()));
    }

    fs::create_dir_all(target_data_dir)?;

    // Reemplazar SQLite limpiando archivos WAL/SHM previos.
    let db_path = target_data_dir.join("millm-browser.sqlite3");
    let _ = fs::remove_file(target_data_dir.join("millm-browser.sqlite3-wal"));
    let _ = fs::remove_file(target_data_dir.join("millm-browser.sqlite3-shm"));
    fs::write(&db_path, &db_bytes)?;

    let rules_path = target_data_dir.join(RULES_FILE);
    if let Some(rules_raw) = &payload.net_rules_json {
        fs::write(&rules_path, rules_raw)?;
    } else {
        let _ = fs::remove_file(&rules_path);
    }

    let mods_dir = target_data_dir.join(MODULES_DIR);
    if mods_dir.exists() {
        fs::remove_dir_all(&mods_dir)?;
    }
    fs::create_dir_all(&mods_dir)?;
    for (id, manifest_json) in &validated_modules {
        let mdir = mods_dir.join(id);
        fs::create_dir_all(&mdir)?;
        fs::write(mdir.join(MANIFEST_FILE), manifest_json)?;
    }

    let cookies_count = payload.cookies.len();
    Ok((
        BackupSummary {
            path: input_path.display().to_string(),
            db_bytes: db_bytes.len(),
            modules_count: validated_modules.len(),
            has_net_rules: payload.net_rules_json.is_some(),
            cookies_count,
            exported_at_unix: payload.exported_at_unix,
        },
        payload.cookies,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::ModuleManager;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "millm-backup-test-{}-{tag}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn backup_cifrado_roundtrip_completo() {
        let src_dir = temp_dir("src");
        let dst_dir = temp_dir("dst");
        let backup_file = src_dir.join("perfil.millm-backup.enc");

        let db = Db::open(&src_dir.join("millm-browser.sqlite3")).expect("db");
        db.add_history("https://rust-lang.org", "Rust", 500)
            .expect("hist");
        db.set_setting("sleep_after_secs", "600").expect("setting");
        db.module_kv_set("mod-uno", "tema", "oscuro").expect("kv");

        fs::write(
            src_dir.join(RULES_FILE),
            r#"{"rules":[{"action":"block","pattern":"||ads.example^"}]}"#,
        )
        .expect("rules");

        let (mut mgr, _) = ModuleManager::new(src_dir.clone(), &db);
        let raw_mod = r#"{
            "id": "mod-uno",
            "name": "Módulo Uno",
            "version": "1.0.0",
            "api_version": "1.0",
            "permissions": ["net:block", "storage:local"],
            "net_rules": [{"action": "block", "pattern": "||tracker.test^"}]
        }"#;
        mgr.install(&db, raw_mod, 501).expect("install");
        mgr.promote(&db, "mod-uno", 502).expect("promote");

        let exp = export_encrypted(&db, &src_dir, &backup_file, "frase-backup-123", 600)
            .expect("export");
        assert_eq!(exp.modules_count, 1);
        assert!(exp.has_net_rules);
        assert!(exp.db_bytes > 0);

        // El archivo cifrado no expone datos en claro.
        let disk = fs::read_to_string(&backup_file).expect("read");
        assert!(!disk.contains("rust-lang.org"));
        assert!(!disk.contains("mod-uno"));

        // Frase incorrecta falla.
        assert!(import_encrypted(&backup_file, &dst_dir, "frase-mal").is_err());

        // Módulo viejo en destino que no está en el backup: debe limpiarse al restaurar.
        let stale_dir = dst_dir.join(MODULES_DIR).join("stale-mod");
        fs::create_dir_all(&stale_dir).expect("stale dir");
        fs::write(stale_dir.join(MANIFEST_FILE), "{}").expect("stale manifest");

        // Importación correcta restaura DB, reglas y módulos.
        let imp = import_encrypted(&backup_file, &dst_dir, "frase-backup-123").expect("import");
        assert_eq!(imp.modules_count, 1);
        assert!(imp.has_net_rules);
        assert!(!stale_dir.exists());

        let restored_db = Db::open(&dst_dir.join("millm-browser.sqlite3")).expect("restored db");
        let hist = restored_db.recent_history(5).expect("hist");
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].0, "https://rust-lang.org");
        assert_eq!(
            restored_db
                .module_kv_get("mod-uno", "tema")
                .expect("kv")
                .as_deref(),
            Some("oscuro")
        );

        let (restored_mgr, warns) = ModuleManager::new(dst_dir.clone(), &restored_db);
        assert!(warns.is_empty());
        assert_eq!(restored_mgr.views().len(), 1);
        assert_eq!(restored_mgr.active_net_rules().len(), 1);

        let _ = fs::remove_dir_all(&src_dir);
        let _ = fs::remove_dir_all(&dst_dir);
    }

    #[test]
    fn rechaza_backup_con_path_traversal() {
        let dir = temp_dir("traversal");
        let bad_file = dir.join("bad.enc");
        let db = Db::open_in_memory().expect("db");
        let db_bytes = db.snapshot_bytes(&dir).expect("snap");

        let payload = ProfileBackupPayload {
            format_version: 1,
            exported_at_unix: 1,
            app_version: "0.1.0".to_string(),
            db_sqlite_b64: STANDARD.encode(db_bytes),
            net_rules_json: None,
            modules: vec![BackupModuleFile {
                id: "../escape".to_string(),
                manifest_json: "{}".to_string(),
            }],
            cookies: Vec::new(),
        };
        let env = encrypt_with_passphrase(
            "clave-backup",
            &serde_json::to_vec(&payload).expect("json"),
            BACKUP_AAD,
        )
        .expect("enc");
        fs::write(&bad_file, serde_json::to_string(&env).expect("env")).expect("write");

        let dst = temp_dir("traversal-dst");
        let err = import_encrypted(&bad_file, &dst, "clave-backup").expect_err("must fail");
        assert!(err.to_string().contains("inválido"));

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&dst);
    }
}
