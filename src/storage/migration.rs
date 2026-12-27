//! Fase 2.1 — Migración local de datos y cookies desde otros navegadores.
//!
//! Funcionalidades (100% locales, sin servidores ni telemetría):
//! - Detección automática de perfiles instalados: Chrome, Edge, Brave, Opera,
//!   Opera GX, Vivaldi y Firefox (Windows y Linux).
//! - Importación de marcadores e historial de Chromium (JSON `Bookmarks` + copia
//!   temporal de SQLite `History` compatible con navegador abierto).
//! - Importación de marcadores, historial y cookies de Firefox (`places.sqlite`
//!   y `cookies.sqlite` vía copias temporales).
//! - Importación de cookies desde archivos estándar **Netscape `cookies.txt`**
//!   (incluye `#HttpOnly_`) y **JSON** (Cookie-Editor / EditThisCookie / MiLLM).
//! - Exportación e importación de paquetes cifrados **`.millm-cookies.enc`**
//!   (Argon2id + AES-256-GCM + `Zeroize`).
//!
//! Nota de seguridad: NO se intenta eludir ni descifrar *App-Bound Encryption*
//! (v20) de Chrome/Edge. Para cookies de navegadores Chromium se utiliza el
//! flujo oficial de archivo Netscape `.txt`, JSON o `.millm-cookies.enc`.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::storage::db::Db;
use crate::vault::crypto::{
    decrypt_with_passphrase, encrypt_with_passphrase, random_token_hex, EncryptedEnvelope,
};

const COOKIES_AAD: &[u8] = b"millm-browser-cookies-v1";
const COOKIES_FORMAT_VERSION: u32 = 1;
/// Microsegundos entre la época WebKit (1601-01-01) y la época Unix (1970-01-01).
const WEBKIT_TO_UNIX_SECS: i64 = 11_644_473_600;
const MAX_IMPORT_ROWS_DEFAULT: usize = 500;

/// Cookie portable para importación/exportación entre navegadores y respaldos.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StoredCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    #[serde(default)]
    pub expires_unix: Option<f64>,
    #[serde(default)]
    pub is_secure: bool,
    #[serde(default)]
    pub is_http_only: bool,
    #[serde(default)]
    pub same_site: Option<String>,
}

/// Navegador detectado en la máquina local con rutas y datos disponibles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DetectedBrowser {
    pub id: String,
    pub name: String,
    /// `"chromium"` o `"firefox"`.
    pub kind: String,
    pub profile_path: String,
    pub has_bookmarks: bool,
    pub has_history: bool,
    pub has_cookies: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct CookiesArchivePayload {
    format_version: u32,
    exported_at_unix: u64,
    app_version: String,
    cookies: Vec<StoredCookie>,
}

/// Devuelve los navegadores soportados con perfil existente en el sistema.
pub fn detect_installed_browsers() -> Vec<DetectedBrowser> {
    let mut found = Vec::new();
    for (id, name, kind, candidates) in browser_candidate_paths() {
        for profile in candidates {
            if !profile.is_dir() {
                continue;
            }
            let (has_bookmarks, has_history, has_cookies) = if kind == "firefox" {
                let places = profile.join("places.sqlite").exists();
                let cookies = profile.join("cookies.sqlite").exists();
                (places, places, cookies)
            } else {
                let bm = profile.join("Bookmarks").exists();
                let hist = profile.join("History").exists();
                // En Chromium no leemos cookies cifradas v20; se importan por archivo/JSON.
                (bm, hist, false)
            };
            if has_bookmarks || has_history || has_cookies {
                found.push(DetectedBrowser {
                    id: id.to_string(),
                    name: name.to_string(),
                    kind: kind.to_string(),
                    profile_path: profile.display().to_string(),
                    has_bookmarks,
                    has_history,
                    has_cookies,
                });
                break;
            }
        }
    }
    found
}

fn browser_candidate_paths() -> Vec<(&'static str, &'static str, &'static str, Vec<PathBuf>)> {
    let mut out = Vec::new();

    #[cfg(windows)]
    {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
        if let Some(ref l) = local {
            out.push((
                "chrome",
                "Google Chrome",
                "chromium",
                vec![l.join("Google\\Chrome\\User Data\\Default")],
            ));
            out.push((
                "edge",
                "Microsoft Edge",
                "chromium",
                vec![l.join("Microsoft\\Edge\\User Data\\Default")],
            ));
            out.push((
                "brave",
                "Brave",
                "chromium",
                vec![l.join("BraveSoftware\\Brave-Browser\\User Data\\Default")],
            ));
            out.push((
                "vivaldi",
                "Vivaldi",
                "chromium",
                vec![l.join("Vivaldi\\User Data\\Default")],
            ));
        }
        if let Some(ref r) = roaming {
            out.push((
                "opera",
                "Opera",
                "chromium",
                vec![r.join("Opera Software\\Opera Stable")],
            ));
            out.push((
                "opera-gx",
                "Opera GX",
                "chromium",
                vec![r.join("Opera Software\\Opera GX Stable")],
            ));
            out.push((
                "firefox",
                "Mozilla Firefox",
                "firefox",
                firefox_profiles_under(&r.join("Mozilla\\Firefox\\Profiles")),
            ));
        }
    }

    #[cfg(not(windows))]
    {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            let cfg = home.join(".config");
            out.push((
                "chrome",
                "Google Chrome",
                "chromium",
                vec![cfg.join("google-chrome/Default")],
            ));
            out.push((
                "chromium",
                "Chromium",
                "chromium",
                vec![cfg.join("chromium/Default")],
            ));
            out.push((
                "edge",
                "Microsoft Edge",
                "chromium",
                vec![cfg.join("microsoft-edge/Default")],
            ));
            out.push((
                "brave",
                "Brave",
                "chromium",
                vec![cfg.join("BraveSoftware/Brave-Browser/Default")],
            ));
            out.push((
                "vivaldi",
                "Vivaldi",
                "chromium",
                vec![cfg.join("vivaldi/Default")],
            ));
            out.push((
                "opera",
                "Opera",
                "chromium",
                vec![cfg.join("opera")],
            ));
            out.push((
                "firefox",
                "Mozilla Firefox",
                "firefox",
                firefox_profiles_under(&home.join(".mozilla/firefox")),
            ));
        }
    }

    out
}

fn firefox_profiles_under(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut profiles: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && (p.join("places.sqlite").exists() || p.join("cookies.sqlite").exists()))
        .collect();
    // Priorizar perfiles default-release antes que otros.
    profiles.sort_by_key(|p| {
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if name.contains("default-release") {
            0
        } else if name.contains("default") {
            1
        } else {
            2
        }
    });
    profiles
}

fn copy_to_temp_sqlite(src: &Path, tag: &str) -> anyhow::Result<PathBuf> {
    if !src.exists() {
        anyhow::bail!("no se encontró {}", src.display());
    }
    let tmp = std::env::temp_dir().join(format!("millm-mig-{tag}-{}.sqlite3", random_token_hex(6)));
    fs::copy(src, &tmp).map_err(|e| anyhow::anyhow!("no se pudo copiar {}: {e}", src.display()))?;
    // Copiar WAL/SHM si existen para no perder transacciones recientes.
    for ext in ["-wal", "-shm"] {
        let side = PathBuf::from(format!("{}{ext}", src.display()));
        if side.exists() {
            let dst_side = PathBuf::from(format!("{}{ext}", tmp.display()));
            let _ = fs::copy(&side, &dst_side);
        }
    }
    Ok(tmp)
}

fn cleanup_temp_sqlite(tmp: &Path) {
    let _ = fs::remove_file(tmp);
    for ext in ["-wal", "-shm"] {
        let _ = fs::remove_file(format!("{}{ext}", tmp.display()));
    }
}

fn is_importable_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// Importa marcadores JSON de un perfil Chromium (`Bookmarks`) sin duplicar los existentes.
pub fn import_chromium_bookmarks(profile_dir: &Path, db: &Db, now: i64) -> anyhow::Result<usize> {
    let path = profile_dir.join("Bookmarks");
    let raw = fs::read_to_string(&path)
        .map_err(|e| anyhow::anyhow!("no se pudo leer {}: {e}", path.display()))?;
    let json: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| anyhow::anyhow!("Bookmarks JSON inválido: {e}"))?;

    let mut collected = Vec::new();
    if let Some(roots) = json.get("roots").and_then(|v| v.as_object()) {
        for key in ["bookmark_bar", "other", "synced"] {
            if let Some(node) = roots.get(key) {
                collect_chromium_bookmark_node(node, &mut collected);
            }
        }
    }

    let mut existing: HashSet<String> = db
        .list_bookmarks(5000)?
        .into_iter()
        .map(|(url, _, _)| url)
        .collect();

    let mut imported = 0usize;
    for (url, title) in collected {
        if !is_importable_url(&url) || !existing.insert(url.clone()) {
            continue;
        }
        let clean_title = if title.trim().is_empty() {
            url.clone()
        } else {
            title.chars().take(200).collect()
        };
        if db.upsert_bookmark(&url, &clean_title, now).is_ok() {
            imported += 1;
        }
    }
    Ok(imported)
}

fn collect_chromium_bookmark_node(node: &serde_json::Value, out: &mut Vec<(String, String)>) {
    let node_type = node.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if node_type == "url" {
        if let Some(url) = node.get("url").and_then(|v| v.as_str()) {
            let title = node.get("name").and_then(|v| v.as_str()).unwrap_or("");
            out.push((url.to_string(), title.to_string()));
        }
        return;
    }
    if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
        for child in children {
            collect_chromium_bookmark_node(child, out);
        }
    }
}

/// Importa historial reciente de un perfil Chromium (`History` SQLite).
pub fn import_chromium_history(
    profile_dir: &Path,
    db: &Db,
    max_rows: usize,
) -> anyhow::Result<usize> {
    let limit = max_rows.clamp(1, 5000) as i64;
    let tmp = copy_to_temp_sqlite(&profile_dir.join("History"), "chr-hist")?;
    let res = (|| -> anyhow::Result<usize> {
        let conn = Connection::open(&tmp)?;
        let mut stmt = conn.prepare(
            "SELECT url, title, last_visit_time FROM urls ORDER BY last_visit_time DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1).unwrap_or_default(),
                row.get::<_, i64>(2).unwrap_or(0),
            ))
        })?;
        let mut seen: HashSet<String> = db
            .recent_history(1000)?
            .into_iter()
            .map(|(u, _, _)| u)
            .collect();
        let mut imported = 0usize;
        for row in rows.flatten() {
            let (url, title, webkit_us) = row;
            if !is_importable_url(&url) || !seen.insert(url.clone()) {
                continue;
            }
            let unix_secs = if webkit_us > 0 {
                (webkit_us / 1_000_000).saturating_sub(WEBKIT_TO_UNIX_SECS).max(0)
            } else {
                0
            };
            let clean_title: String = title.chars().take(200).collect();
            if db.add_history(&url, &clean_title, unix_secs).is_ok() {
                imported += 1;
            }
        }
        Ok(imported)
    })();
    cleanup_temp_sqlite(&tmp);
    res
}

/// Importa marcadores y/o historial desde `places.sqlite` de Firefox.
pub fn import_firefox_places(
    profile_dir: &Path,
    db: &Db,
    import_bookmarks: bool,
    import_history: bool,
    now: i64,
    max_rows: usize,
) -> anyhow::Result<(usize, usize)> {
    if !import_bookmarks && !import_history {
        return Ok((0, 0));
    }
    let tmp = copy_to_temp_sqlite(&profile_dir.join("places.sqlite"), "ff-places")?;
    let res = (|| -> anyhow::Result<(usize, usize)> {
        let conn = Connection::open(&tmp)?;
        let mut bm_count = 0usize;
        let mut hist_count = 0usize;

        if import_bookmarks {
            let mut existing: HashSet<String> = db
                .list_bookmarks(5000)?
                .into_iter()
                .map(|(u, _, _)| u)
                .collect();
            let mut stmt = conn.prepare(
                "SELECT p.url, COALESCE(b.title, p.title, '')
                 FROM moz_bookmarks b
                 JOIN moz_places p ON b.fk = p.id
                 WHERE b.type = 1
                 ORDER BY b.dateAdded DESC
                 LIMIT 2000",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1).unwrap_or_default()))
            })?;
            for row in rows.flatten() {
                let (url, title) = row;
                if !is_importable_url(&url) || !existing.insert(url.clone()) {
                    continue;
                }
                let clean_title: String = if title.trim().is_empty() {
                    url.clone()
                } else {
                    title.chars().take(200).collect()
                };
                if db.upsert_bookmark(&url, &clean_title, now).is_ok() {
                    bm_count += 1;
                }
            }
        }

        if import_history {
            let limit = max_rows.clamp(1, 5000) as i64;
            let mut seen: HashSet<String> = db
                .recent_history(1000)?
                .into_iter()
                .map(|(u, _, _)| u)
                .collect();
            let mut stmt = conn.prepare(
                "SELECT url, COALESCE(title, ''), COALESCE(last_visit_date, 0)
                 FROM moz_places
                 WHERE last_visit_date IS NOT NULL
                 ORDER BY last_visit_date DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map([limit], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1).unwrap_or_default(),
                    row.get::<_, i64>(2).unwrap_or(0),
                ))
            })?;
            for row in rows.flatten() {
                let (url, title, us) = row;
                if !is_importable_url(&url) || !seen.insert(url.clone()) {
                    continue;
                }
                let secs = (us / 1_000_000).max(0);
                let clean_title: String = title.chars().take(200).collect();
                if db.add_history(&url, &clean_title, secs).is_ok() {
                    hist_count += 1;
                }
            }
        }

        Ok((bm_count, hist_count))
    })();
    cleanup_temp_sqlite(&tmp);
    res
}

/// Lee cookies de Firefox desde `cookies.sqlite` (vía copia temporal segura).
pub fn read_firefox_cookies(profile_dir: &Path) -> anyhow::Result<Vec<StoredCookie>> {
    let tmp = copy_to_temp_sqlite(&profile_dir.join("cookies.sqlite"), "ff-cookies")?;
    let res = (|| -> anyhow::Result<Vec<StoredCookie>> {
        let conn = Connection::open(&tmp)?;
        let mut stmt = conn.prepare(
            "SELECT name, value, host, path, expiry, isSecure, isHttpOnly
             FROM moz_cookies
             LIMIT 10000",
        )?;
        let rows = stmt.query_map([], |row| {
            let expiry = row.get::<_, i64>(4).unwrap_or(0);
            Ok(StoredCookie {
                name: row.get::<_, String>(0)?,
                value: row.get::<_, String>(1).unwrap_or_default(),
                domain: row.get::<_, String>(2)?,
                path: row.get::<_, String>(3).unwrap_or_else(|_| "/".to_string()),
                expires_unix: if expiry > 0 { Some(expiry as f64) } else { None },
                is_secure: row.get::<_, i64>(5).unwrap_or(0) != 0,
                is_http_only: row.get::<_, i64>(6).unwrap_or(0) != 0,
                same_site: None,
            })
        })?;
        Ok(rows
            .flatten()
            .filter(|c| !c.name.is_empty() && !c.domain.is_empty())
            .collect())
    })();
    cleanup_temp_sqlite(&tmp);
    res
}

/// Importa los datos seleccionados de un navegador detectado por su `id`.
pub fn import_from_detected_browser(
    browser_id: &str,
    db: &Db,
    bookmarks: bool,
    history: bool,
    cookies: bool,
    now: i64,
) -> anyhow::Result<(DetectedBrowser, usize, usize, Vec<StoredCookie>)> {
    let browser = detect_installed_browsers()
        .into_iter()
        .find(|b| b.id == browser_id)
        .ok_or_else(|| anyhow::anyhow!("navegador «{browser_id}» no encontrado"))?;
    let profile = PathBuf::from(&browser.profile_path);

    let mut bm_count = 0usize;
    let mut hist_count = 0usize;
    let mut parsed_cookies = Vec::new();

    if browser.kind == "firefox" {
        if bookmarks || history {
            let (bm, hist) = import_firefox_places(
                &profile,
                db,
                bookmarks && browser.has_bookmarks,
                history && browser.has_history,
                now,
                MAX_IMPORT_ROWS_DEFAULT,
            )?;
            bm_count = bm;
            hist_count = hist;
        }
        if cookies && browser.has_cookies {
            parsed_cookies = read_firefox_cookies(&profile)?;
        }
    } else {
        if bookmarks && browser.has_bookmarks {
            bm_count = import_chromium_bookmarks(&profile, db, now)?;
        }
        if history && browser.has_history {
            hist_count = import_chromium_history(&profile, db, MAX_IMPORT_ROWS_DEFAULT)?;
        }
    }

    Ok((browser, bm_count, hist_count, parsed_cookies))
}

/// Parsea el formato estándar Netscape `cookies.txt` (7 columnas separadas por `\t`,
/// soportando el prefijo `#HttpOnly_` en la primera columna).
pub fn parse_netscape_cookies(raw: &str) -> Vec<StoredCookie> {
    let mut out = Vec::new();
    for orig_line in raw.lines() {
        let trimmed = orig_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (is_http_only, line) = if let Some(rest) = trimmed.strip_prefix("#HttpOnly_") {
            (true, rest)
        } else if trimmed.starts_with('#') {
            continue;
        } else {
            (false, trimmed)
        };
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 7 {
            continue;
        }
        let domain = cols[0].trim();
        let path = cols[2].trim();
        let secure = cols[3].trim().eq_ignore_ascii_case("TRUE");
        let exp = cols[4].trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0);
        let name = cols[5].trim();
        let value = cols[6];
        if name.is_empty() || domain.is_empty() {
            continue;
        }
        out.push(StoredCookie {
            name: name.to_string(),
            value: value.to_string(),
            domain: domain.to_string(),
            path: if path.is_empty() { "/" } else { path }.to_string(),
            expires_unix: exp,
            is_secure: secure,
            is_http_only,
            same_site: None,
        });
    }
    out
}

/// Parsea cookies JSON exportadas por Cookie-Editor, EditThisCookie o MiLLM Browser.
pub fn parse_json_cookies(raw: &str) -> anyhow::Result<Vec<StoredCookie>> {
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| anyhow::anyhow!("JSON de cookies inválido: {e}"))?;
    let arr = val
        .as_array()
        .or_else(|| val.get("cookies").and_then(|v| v.as_array()))
        .ok_or_else(|| anyhow::anyhow!("el JSON debe ser un arreglo de cookies o contener \"cookies\""))?;

    let mut out = Vec::new();
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let name = obj
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let domain = obj
            .get("domain")
            .or_else(|| obj.get("host"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if name.is_empty() || domain.is_empty() {
            continue;
        }
        let value = obj
            .get("value")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let path = obj
            .get("path")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("/")
            .to_string();
        let expires_unix = obj
            .get("expirationDate")
            .or_else(|| obj.get("expires_unix"))
            .or_else(|| obj.get("expires"))
            .or_else(|| obj.get("expiry"))
            .and_then(|v| v.as_f64())
            .filter(|v| v.is_finite() && *v > 0.0);
        let is_secure = obj
            .get("secure")
            .or_else(|| obj.get("is_secure"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let is_http_only = obj
            .get("httpOnly")
            .or_else(|| obj.get("is_http_only"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let same_site = obj
            .get("sameSite")
            .or_else(|| obj.get("same_site"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        out.push(StoredCookie {
            name: name.to_string(),
            value,
            domain: domain.to_string(),
            path,
            expires_unix,
            is_secure,
            is_http_only,
            same_site,
        });
    }
    Ok(out)
}

/// Exporta cookies cifradas con Argon2id + AES-256-GCM en `.millm-cookies.enc`.
pub fn export_cookies_encrypted(
    cookies: &[StoredCookie],
    output_path: &Path,
    passphrase: &str,
    now: u64,
) -> anyhow::Result<usize> {
    let payload = CookiesArchivePayload {
        format_version: COOKIES_FORMAT_VERSION,
        exported_at_unix: now,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        cookies: cookies.to_vec(),
    };
    let mut plain = serde_json::to_vec(&payload)?;
    let envelope = encrypt_with_passphrase(passphrase, &plain, COOKIES_AAD);
    plain.zeroize();
    let envelope = envelope.map_err(|e| anyhow::anyhow!("{e}"))?;

    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(output_path, serde_json::to_string_pretty(&envelope)?)?;
    Ok(cookies.len())
}

/// Descifra e importa cookies desde un paquete `.millm-cookies.enc`.
pub fn import_cookies_encrypted(
    input_path: &Path,
    passphrase: &str,
) -> anyhow::Result<Vec<StoredCookie>> {
    let raw = fs::read_to_string(input_path)
        .map_err(|e| anyhow::anyhow!("no se pudo leer {}: {e}", input_path.display()))?;
    let envelope: EncryptedEnvelope = serde_json::from_str(&raw)
        .map_err(|e| anyhow::anyhow!("archivo .millm-cookies.enc inválido: {e}"))?;
    let mut plain = decrypt_with_passphrase(passphrase, &envelope, COOKIES_AAD)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let parsed = serde_json::from_slice::<CookiesArchivePayload>(&plain);
    plain.zeroize();
    let payload = parsed.map_err(|e| anyhow::anyhow!("contenido de cookies corrupto: {e}"))?;
    if payload.format_version != COOKIES_FORMAT_VERSION {
        anyhow::bail!(
            "versión de paquete de cookies no soportada: {}",
            payload.format_version
        );
    }
    Ok(payload.cookies)
}

/// Detecta formato (`.enc`, JSON o Netscape `.txt`) y carga cookies desde un archivo local.
pub fn load_cookies_from_file(
    path: &Path,
    passphrase: Option<&str>,
) -> anyhow::Result<Vec<StoredCookie>> {
    let name_l = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if name_l.ends_with(".enc") {
        let pass = passphrase
            .filter(|p| !p.is_empty())
            .ok_or_else(|| anyhow::anyhow!("indicá la frase secreta para descifrar el archivo .enc"))?;
        return import_cookies_encrypted(path, pass);
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| anyhow::anyhow!("no se pudo leer {}: {e}", path.display()))?;
    let trimmed = raw.trim_start();
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        if let Ok(env) = serde_json::from_str::<EncryptedEnvelope>(&raw) {
            if !env.ciphertext_b64.is_empty() && !env.salt_b64.is_empty() {
                let pass = passphrase.filter(|p| !p.is_empty()).ok_or_else(|| {
                    anyhow::anyhow!("este archivo está cifrado; ingresá la frase secreta")
                })?;
                return import_cookies_encrypted(path, pass);
            }
        }
        return parse_json_cookies(&raw);
    }
    let parsed = parse_netscape_cookies(&raw);
    if parsed.is_empty() {
        anyhow::bail!("no se encontraron cookies válidas (formatos soportados: Netscape .txt, JSON, .millm-cookies.enc)");
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("millm-mig-test-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).expect("dir");
        d
    }

    #[test]
    fn parsea_netscape_cookies_con_httponly() {
        let raw = "\
# Netscape HTTP Cookie File
.youtube.com\tTRUE\t/\tTRUE\t1800000000\tVISITOR_INFO1_LIVE\tabc123
#HttpOnly_.github.com\tTRUE\t/\tTRUE\t1800000000\t_gh_sess\tsecret_tok
";
        let cookies = parse_netscape_cookies(raw);
        assert_eq!(cookies.len(), 2);
        assert_eq!(cookies[0].name, "VISITOR_INFO1_LIVE");
        assert!(!cookies[0].is_http_only);
        assert!(cookies[0].is_secure);
        assert_eq!(cookies[1].domain, ".github.com");
        assert!(cookies[1].is_http_only);
        assert_eq!(cookies[1].value, "secret_tok");
    }

    #[test]
    fn parsea_json_cookie_editor() {
        let raw = r#"[
          {"domain": ".google.com", "name": "SID", "value": "xyz", "path": "/", "secure": true, "httpOnly": true, "expirationDate": 1800000500.5, "sameSite": "lax"}
        ]"#;
        let cookies = parse_json_cookies(raw).expect("json");
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].domain, ".google.com");
        assert!(cookies[0].is_http_only);
        assert_eq!(cookies[0].expires_unix, Some(1800000500.5));
        assert_eq!(cookies[0].same_site.as_deref(), Some("lax"));
    }

    #[test]
    fn roundtrip_cookies_cifradas() {
        let dir = temp_dir("enc");
        let path = dir.join("test.millm-cookies.enc");
        let sample = vec![StoredCookie {
            name: "session".into(),
            value: "tok-999".into(),
            domain: ".example.com".into(),
            path: "/".into(),
            expires_unix: Some(1900000000.0),
            is_secure: true,
            is_http_only: true,
            same_site: Some("strict".into()),
        }];
        let n = export_cookies_encrypted(&sample, &path, "clave-segura-123", 1000).expect("exp");
        assert_eq!(n, 1);
        let loaded = import_cookies_encrypted(&path, "clave-segura-123").expect("imp");
        assert_eq!(loaded, sample);
        assert!(import_cookies_encrypted(&path, "clave-incorrecta").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn importa_marcadores_json_chromium_sin_duplicar() {
        let dir = temp_dir("chr-bm");
        let bm_json = r#"{
          "roots": {
            "bookmark_bar": {
              "type": "folder",
              "children": [
                {"type": "url", "name": "Rust", "url": "https://www.rust-lang.org/"},
                {"type": "url", "name": "Dup", "url": "https://www.rust-lang.org/"},
                {"type": "url", "name": "Local", "url": "chrome://settings"}
              ]
            }
          }
        }"#;
        fs::write(dir.join("Bookmarks"), bm_json).expect("write");
        let db = Db::open_in_memory().expect("db");
        let n = import_chromium_bookmarks(&dir, &db, 42).expect("import");
        assert_eq!(n, 1);
        let items = db.list_bookmarks(10).expect("list");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].1, "Rust");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn importa_firefox_places_y_cookies_mock() {
        let dir = temp_dir("ff");
        let places = Connection::open(dir.join("places.sqlite")).expect("places");
        places
            .execute_batch(
                "CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url TEXT, title TEXT, last_visit_date INTEGER);
                 CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, fk INTEGER, type INTEGER, title TEXT, dateAdded INTEGER);
                 INSERT INTO moz_places VALUES (1, 'https://github.com/', 'GitHub', 1735000000000000);
                 INSERT INTO moz_bookmarks VALUES (1, 1, 1, 'GitHub', 1735000000000000);",
            )
            .expect("seed places");
        drop(places);

        let ck = Connection::open(dir.join("cookies.sqlite")).expect("cookies");
        ck.execute_batch(
            "CREATE TABLE moz_cookies (name TEXT, value TEXT, host TEXT, path TEXT, expiry INTEGER, isSecure INTEGER, isHttpOnly INTEGER);
             INSERT INTO moz_cookies VALUES ('logged_in', 'yes', '.github.com', '/', 1890000000, 1, 1);",
        )
        .expect("seed cookies");
        drop(ck);

        let db = Db::open_in_memory().expect("db");
        let (bm, hist) = import_firefox_places(&dir, &db, true, true, 100, 50).expect("ff imp");
        assert_eq!(bm, 1);
        assert_eq!(hist, 1);
        let cookies = read_firefox_cookies(&dir).expect("ff ck");
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].name, "logged_in");
        assert!(cookies[0].is_http_only);
        let _ = fs::remove_dir_all(&dir);
    }
}
