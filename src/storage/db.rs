//! Base local de MiLLM Browser (SQLite embebido con `rusqlite` bundled).
//!
//! Tablas de Fase 1: historial, descargas, revisiones de scripts (para el
//! rollback de módulos de Fase 3) y ajustes clave/valor.

use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

/// Cantidad de revisiones por módulo que se conservan (rollback de Fase 3).
pub const SCRIPT_REVISIONS_KEEP: usize = 10;

pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let conn = Connection::open(path)?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    /// Base en memoria para tests unitarios.
    #[cfg(test)]
    pub fn open_in_memory() -> anyhow::Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    /// Exporta una copia consistente y compacta de la base SQLite usando `VACUUM INTO`.
    pub fn snapshot_bytes(&self, temp_dir: &Path) -> anyhow::Result<Vec<u8>> {
        std::fs::create_dir_all(temp_dir)?;
        let token = crate::vault::crypto::random_token_hex(8);
        let tmp_path = temp_dir.join(format!("millm-backup-{token}.sqlite3"));
        let _ = std::fs::remove_file(&tmp_path);
        let path_str = tmp_path
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("ruta temporal de snapshot no es UTF-8 válido"))?;
        self.conn.execute("VACUUM INTO ?1", params![path_str])?;
        let bytes = std::fs::read(&tmp_path);
        let _ = std::fs::remove_file(&tmp_path);
        Ok(bytes?)
    }

    fn migrate(&self) -> anyhow::Result<()> {
        self.conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS history (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                url         TEXT NOT NULL,
                title       TEXT NOT NULL DEFAULT '',
                visited_at  INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_history_visited ON history(visited_at DESC);

            CREATE TABLE IF NOT EXISTS downloads (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                url         TEXT NOT NULL,
                file_path   TEXT NOT NULL DEFAULT '',
                state       TEXT NOT NULL DEFAULT 'pending',
                started_at  INTEGER NOT NULL,
                finished_at INTEGER
            );

            CREATE TABLE IF NOT EXISTS script_revisions (
                id            INTEGER PRIMARY KEY AUTOINCREMENT,
                module_id     TEXT NOT NULL,
                version       TEXT NOT NULL,
                manifest_json TEXT NOT NULL,
                created_at    INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_revisions_module
                ON script_revisions(module_id, created_at DESC);

            CREATE TABLE IF NOT EXISTS settings (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS module_state (
                module_id  TEXT PRIMARY KEY,
                enabled    INTEGER NOT NULL DEFAULT 0,
                trusted    INTEGER NOT NULL DEFAULT 0,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS module_kv (
                module_id TEXT NOT NULL,
                key       TEXT NOT NULL,
                value     TEXT NOT NULL,
                PRIMARY KEY (module_id, key)
            );

            CREATE TABLE IF NOT EXISTS bookmarks (
                id         INTEGER PRIMARY KEY AUTOINCREMENT,
                url        TEXT NOT NULL UNIQUE,
                title      TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_bookmarks_created ON bookmarks(created_at DESC);
            ",
        )?;
        Ok(())
    }

    // ------------------------------------------------------------------ history

    pub fn add_history(&self, url: &str, title: &str, ts: i64) -> anyhow::Result<i64> {
        self.conn.execute(
            "INSERT INTO history (url, title, visited_at) VALUES (?1, ?2, ?3)",
            params![url, title, ts],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Últimas `limit` entradas (url, título, timestamp) de la más nueva a la más vieja.
    pub fn recent_history(&self, limit: u32) -> anyhow::Result<Vec<(String, String, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT url, title, visited_at FROM history ORDER BY visited_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn clear_history(&self) -> anyhow::Result<usize> {
        Ok(self.conn.execute("DELETE FROM history", [])?)
    }

    // ---------------------------------------------------------------- bookmarks

    pub fn upsert_bookmark(&self, url: &str, title: &str, ts: i64) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO bookmarks (url, title, created_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(url) DO UPDATE SET title = excluded.title",
            params![url, title, ts],
        )?;
        Ok(())
    }

    pub fn remove_bookmark(&self, url: &str) -> anyhow::Result<bool> {
        let rows = self
            .conn
            .execute("DELETE FROM bookmarks WHERE url = ?1", params![url])?;
        Ok(rows > 0)
    }

    pub fn is_bookmarked(&self, url: &str) -> anyhow::Result<bool> {
        let found = self
            .conn
            .query_row(
                "SELECT 1 FROM bookmarks WHERE url = ?1 LIMIT 1",
                params![url],
                |_| Ok(true),
            )
            .optional()?;
        Ok(found.unwrap_or(false))
    }

    pub fn list_bookmarks(&self, limit: u32) -> anyhow::Result<Vec<(String, String, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT url, title, created_at FROM bookmarks ORDER BY created_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Sugerencias para el omnibox (marcadores primero, luego historial reciente),
    /// deduplicadas por URL y acotadas a `limit`.
    pub fn search_suggestions(
        &self,
        query: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<(String, String, bool)>> {
        let q = query.trim();
        if q.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let pattern = format!("%{}%", escape_like_pattern(&q.to_ascii_lowercase()));
        let mut out = Vec::with_capacity(limit);
        let mut seen = std::collections::HashSet::new();

        let mut bm_stmt = self.conn.prepare(
            "SELECT url, title FROM bookmarks
             WHERE lower(url) LIKE ?1 ESCAPE '\\' OR lower(title) LIKE ?1 ESCAPE '\\'
             ORDER BY created_at DESC, id DESC
             LIMIT ?2",
        )?;
        let bm_rows = bm_stmt.query_map(params![&pattern, limit as i64], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in bm_rows {
            let (url, title) = row?;
            if seen.insert(url.clone()) {
                out.push((url, title, true));
                if out.len() >= limit {
                    return Ok(out);
                }
            }
        }

        let remaining = limit.saturating_sub(out.len());
        if remaining > 0 {
            let hist_limit = (remaining.saturating_mul(6)).max(25) as i64;
            let mut h_stmt = self.conn.prepare(
                "SELECT url, title FROM history
                 WHERE lower(url) LIKE ?1 ESCAPE '\\' OR lower(title) LIKE ?1 ESCAPE '\\'
                 ORDER BY visited_at DESC, id DESC
                 LIMIT ?2",
            )?;
            let h_rows = h_stmt.query_map(params![&pattern, hist_limit], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in h_rows {
                let (url, title) = row?;
                if seen.insert(url.clone()) {
                    out.push((url, title, false));
                    if out.len() >= limit {
                        break;
                    }
                }
            }
        }
        Ok(out)
    }

    // ---------------------------------------------------------------- downloads

    #[allow(dead_code)]
    pub fn add_download(&self, url: &str, ts: i64) -> anyhow::Result<i64> {
        self.conn.execute(
            "INSERT INTO downloads (url, state, started_at) VALUES (?1, 'pending', ?2)",
            params![url, ts],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    #[allow(dead_code)]
    pub fn finish_download(
        &self,
        id: i64,
        file_path: &str,
        state: &str,
        ts: i64,
    ) -> anyhow::Result<()> {
        self.conn.execute(
            "UPDATE downloads SET file_path = ?1, state = ?2, finished_at = ?3 WHERE id = ?4",
            params![file_path, state, ts, id],
        )?;
        Ok(())
    }

    pub fn list_downloads(&self, limit: u32) -> anyhow::Result<Vec<(i64, String, String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, url, file_path, state FROM downloads ORDER BY started_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    // --------------------------------------------------------- script revisions

    /// Guarda una revisión de módulo y recorta a las últimas `keep` por módulo
    /// (por defecto `SCRIPT_REVISIONS_KEEP` = 10) para el rollback en 1 clic.
    pub fn add_script_revision(
        &self,
        module_id: &str,
        version: &str,
        manifest_json: &str,
        ts: i64,
        keep: usize,
    ) -> anyhow::Result<()> {
        let keep = keep.max(1) as i64;
        self.conn.execute(
            "INSERT INTO script_revisions (module_id, version, manifest_json, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![module_id, version, manifest_json, ts],
        )?;
        self.conn.execute(
            "DELETE FROM script_revisions
             WHERE module_id = ?1
               AND id NOT IN (
                   SELECT id FROM script_revisions
                   WHERE module_id = ?1
                   ORDER BY created_at DESC, id DESC
                   LIMIT ?2
               )",
            params![module_id, keep],
        )?;
        Ok(())
    }

    /// Revisiones de un módulo, de la más nueva a la más vieja: (versión, manifiesto, ts).
    pub fn list_script_revisions(
        &self,
        module_id: &str,
    ) -> anyhow::Result<Vec<(String, String, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT version, manifest_json, created_at FROM script_revisions
             WHERE module_id = ?1 ORDER BY created_at DESC, id DESC",
        )?;
        let rows = stmt.query_map(params![module_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    // ----------------------------------------------------------------- settings

    pub fn get_setting(&self, key: &str) -> anyhow::Result<Option<String>> {
        let value = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(value)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------- module state

    pub fn set_module_state(
        &self,
        module_id: &str,
        enabled: bool,
        trusted: bool,
        ts: i64,
    ) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO module_state (module_id, enabled, trusted, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(module_id) DO UPDATE SET
                 enabled = excluded.enabled,
                 trusted = excluded.trusted,
                 updated_at = excluded.updated_at",
            params![module_id, enabled as i64, trusted as i64, ts],
        )?;
        Ok(())
    }

    /// (enabled, trusted) de un módulo, si tiene estado guardado.
    #[cfg(test)]
    pub fn get_module_state(&self, module_id: &str) -> anyhow::Result<Option<(bool, bool)>> {
        let row = self
            .conn
            .query_row(
                "SELECT enabled, trusted FROM module_state WHERE module_id = ?1",
                params![module_id],
                |r| Ok((r.get::<_, i64>(0)? != 0, r.get::<_, i64>(1)? != 0)),
            )
            .optional()?;
        Ok(row)
    }

    pub fn list_module_states(&self) -> anyhow::Result<Vec<(String, bool, bool)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT module_id, enabled, trusted FROM module_state ORDER BY module_id")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)? != 0,
                r.get::<_, i64>(2)? != 0,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn delete_module_state(&self, module_id: &str) -> anyhow::Result<()> {
        self.conn
            .execute("DELETE FROM module_state WHERE module_id = ?1", params![module_id])?;
        Ok(())
    }

    // ------------------------------------------- storage local de módulos (kv)

    pub fn module_kv_get(&self, module_id: &str, key: &str) -> anyhow::Result<Option<String>> {
        let value = self
            .conn
            .query_row(
                "SELECT value FROM module_kv WHERE module_id = ?1 AND key = ?2",
                params![module_id, key],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(value)
    }

    pub fn module_kv_set(&self, module_id: &str, key: &str, value: &str) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO module_kv (module_id, key, value) VALUES (?1, ?2, ?3)
             ON CONFLICT(module_id, key) DO UPDATE SET value = excluded.value",
            params![module_id, key, value],
        )?;
        Ok(())
    }

    pub fn module_kv_remove(&self, module_id: &str, key: &str) -> anyhow::Result<bool> {
        let rows = self.conn.execute(
            "DELETE FROM module_kv WHERE module_id = ?1 AND key = ?2",
            params![module_id, key],
        )?;
        Ok(rows > 0)
    }

    pub fn module_kv_clear(&self, module_id: &str) -> anyhow::Result<()> {
        self.conn
            .execute("DELETE FROM module_kv WHERE module_id = ?1", params![module_id])?;
        Ok(())
    }
}

/// Escapa comodines de SQL `LIKE` usando `\` como carácter de escape.
fn escape_like_pattern(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historial_agrega_lista_y_limpia() {
        let db = Db::open_in_memory().expect("db");
        db.add_history("https://a.cl", "A", 10).expect("insert");
        db.add_history("https://b.cl", "B", 20).expect("insert");
        let recent = db.recent_history(10).expect("select");
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].0, "https://b.cl");
        assert_eq!(db.clear_history().expect("clear"), 2);
        assert!(db.recent_history(10).expect("select").is_empty());
    }

    #[test]
    fn revisiones_conservan_solo_las_ultimas() {
        let db = Db::open_in_memory().expect("db");
        for i in 1..=12 {
            db.add_script_revision("bloqueador", &format!("1.0.{i}"), "{}", i as i64, 10)
                .expect("revision");
        }
        let revs = db.list_script_revisions("bloqueador").expect("list");
        assert_eq!(revs.len(), 10);
        assert_eq!(revs[0].0, "1.0.12");
        assert_eq!(revs[9].0, "1.0.3");
    }

    #[test]
    fn ajustes_clave_valor() {
        let db = Db::open_in_memory().expect("db");
        assert_eq!(db.get_setting("telemetria").expect("get"), None);
        db.set_setting("telemetria", "off").expect("set");
        db.set_setting("telemetria", "on").expect("set");
        assert_eq!(
            db.get_setting("telemetria").expect("get").as_deref(),
            Some("on")
        );
    }

    #[test]
    fn descargas_se_registran_y_terminan() {
        let db = Db::open_in_memory().expect("db");
        let id = db.add_download("https://a.cl/f.zip", 1).expect("insert");
        db.finish_download(id, "/tmp/f.zip", "done", 5).expect("finish");
        let list = db.list_downloads(5).expect("list");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].3, "done");
    }

    #[test]
    fn estado_y_kv_de_modulos() {
        let db = Db::open_in_memory().expect("db");
        assert_eq!(db.get_module_state("ads").expect("get"), None);
        db.set_module_state("ads", true, true, 10).expect("set");
        assert_eq!(db.get_module_state("ads").expect("get"), Some((true, true)));
        let list = db.list_module_states().expect("list");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].0, "ads");
        db.delete_module_state("ads").expect("delete");
        assert_eq!(db.get_module_state("ads").expect("get"), None);

        assert_eq!(db.module_kv_get("ads", "on").expect("get"), None);
        db.module_kv_set("ads", "on", "1").expect("set");
        db.module_kv_set("ads", "on", "0").expect("set");
        assert_eq!(
            db.module_kv_get("ads", "on").expect("get").as_deref(),
            Some("0")
        );
        assert!(db.module_kv_remove("ads", "on").expect("remove"));
        assert!(!db.module_kv_remove("ads", "on").expect("remove missing"));
        db.module_kv_set("ads", "k2", "v2").expect("set");
        db.module_kv_clear("ads").expect("clear");
        assert_eq!(db.module_kv_get("ads", "k2").expect("get"), None);
    }

    #[test]
    fn marcadores_upsert_consulta_y_borrado() {
        let db = Db::open_in_memory().expect("db");
        assert!(!db.is_bookmarked("https://github.com").expect("chk"));
        db.upsert_bookmark("https://github.com", "GitHub", 100)
            .expect("upsert");
        db.upsert_bookmark("https://www.youtube.com", "YouTube", 200)
            .expect("upsert2");
        db.upsert_bookmark("https://github.com", "GitHub Code", 300)
            .expect("update");
        assert!(db.is_bookmarked("https://github.com").expect("chk2"));
        let items = db.list_bookmarks(20).expect("list");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].0, "https://www.youtube.com");
        assert_eq!(items[1].1, "GitHub Code");
        assert!(db.remove_bookmark("https://github.com").expect("rm"));
        assert!(!db.remove_bookmark("https://github.com").expect("rm2"));
        assert!(!db.is_bookmarked("https://github.com").expect("chk3"));
    }

    #[test]
    fn sugerencias_combinan_marcadores_e_historial_sin_duplicados() {
        let db = Db::open_in_memory().expect("db");
        db.upsert_bookmark("https://rust-lang.org", "Rust Lang", 100)
            .expect("bm");
        db.add_history("https://rust-lang.org", "Rust old", 50)
            .expect("h1");
        db.add_history("https://doc.rust-lang.org", "Rust Docs", 120)
            .expect("h2");
        db.add_history("https://doc.rust-lang.org", "Rust Docs New", 150)
            .expect("h3");
        db.add_history("https://example.com/100%_test", "Literal", 160)
            .expect("h4");

        let rows = db.search_suggestions("RUST", 5).expect("sug");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "https://rust-lang.org");
        assert!(rows[0].2);
        assert_eq!(rows[1].0, "https://doc.rust-lang.org");
        assert_eq!(rows[1].1, "Rust Docs New");
        assert!(!rows[1].2);

        let literal = db.search_suggestions("100%_t", 5).expect("lit");
        assert_eq!(literal.len(), 1);
        assert_eq!(literal[0].0, "https://example.com/100%_test");

        assert!(db.search_suggestions("   ", 5).expect("empty").is_empty());
        assert_eq!(db.search_suggestions("rust", 1).expect("cap").len(), 1);
    }
}
