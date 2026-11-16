use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct TabRegistry {
    conn: Connection,
}

impl TabRegistry {
    pub fn legacy_db_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".config"))
            .join("ax")
            .join("ax.db")
    }

    pub fn primary_db_path() -> PathBuf {
        crate::config::Config::config_dir().join("hx.db")
    }

    pub fn db_path() -> PathBuf {
        if let Ok(custom) = std::env::var("HX_TAB_REGISTRY_DB") {
            PathBuf::from(custom)
        } else if let Ok(custom) = std::env::var("AX_TAB_REGISTRY_DB") {
            PathBuf::from(custom)
        } else if let Ok(custom) = std::env::var("AGYMUX_TAB_REGISTRY_DB") {
            PathBuf::from(custom)
        } else if let Ok(custom) = std::env::var("HX_TAB_REGISTRY_PATH") {
            PathBuf::from(custom)
        } else if let Ok(custom) = std::env::var("AX_TAB_REGISTRY_PATH") {
            PathBuf::from(custom)
        } else if let Ok(custom) = std::env::var("AGYMUX_TAB_REGISTRY_PATH") {
            PathBuf::from(custom)
        } else {
            Self::primary_db_path()
        }
    }

    pub fn legacy_candidate_paths(target: &std::path::Path) -> Vec<PathBuf> {
        let mut candidates = Vec::new();
        if let Some(parent) = target.parent() {
            candidates.push(parent.join("ax.db"));
            candidates.push(parent.join("tab_registry.db"));
            candidates.push(parent.join("agymux.db"));

            if let Some(grandparent) = parent.parent() {
                candidates.push(grandparent.join("ax").join("ax.db"));
                candidates.push(grandparent.join("ax").join("tab_registry.db"));
                candidates.push(grandparent.join("agymux").join("agymux.db"));
            }
        }
        let base = dirs::config_dir()
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".config"));
        if target.starts_with(&base) {
            candidates.push(base.join("ax").join("ax.db"));
            candidates.push(base.join("ax").join("tab_registry.db"));
            candidates.push(base.join("agymux").join("agymux.db"));
        }
        candidates
    }

    pub fn maybe_migrate_legacy_db(target: &PathBuf) -> Result<()> {
        if !target.exists() {
            for legacy in Self::legacy_candidate_paths(target) {
                if legacy.exists() && &legacy != target {
                    if let Some(parent) = target.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if std::fs::copy(&legacy, target).is_ok() {
                        let legacy_wal = legacy.with_extension("db-wal");
                        let target_wal = target.with_extension("db-wal");
                        if legacy_wal.exists() {
                            let _ = std::fs::copy(&legacy_wal, &target_wal);
                        }
                        let legacy_shm = legacy.with_extension("db-shm");
                        let target_shm = target.with_extension("db-shm");
                        if legacy_shm.exists() {
                            let _ = std::fs::copy(&legacy_shm, &target_shm);
                        }
                        return Ok(());
                    }
                }
            }
        } else {
            // Target exists: merge missing records from any legacy databases
            if let Ok(conn) = Connection::open(target) {
                let _ = conn.execute_batch(
                    "CREATE TABLE IF NOT EXISTS tab_bindings (
                        window_id TEXT PRIMARY KEY,
                        conversation_id TEXT NOT NULL,
                        project TEXT,
                        title TEXT,
                        updated_at INTEGER NOT NULL,
                        harness TEXT NOT NULL DEFAULT 'agy'
                    );",
                );
                for legacy in Self::legacy_candidate_paths(target) {
                    if legacy.exists() && &legacy != target {
                        if let Ok(legacy_conn) = Connection::open(&legacy) {
                            if let Ok(mut stmt) = legacy_conn.prepare(
                                "SELECT window_id, conversation_id, project, title, updated_at FROM tab_bindings",
                            ) {
                                if let Ok(rows) = stmt.query_map([], |row| {
                                    Ok((
                                        row.get::<_, String>(0)?,
                                        row.get::<_, String>(1)?,
                                        row.get::<_, Option<String>>(2)?,
                                        row.get::<_, Option<String>>(3)?,
                                        row.get::<_, i64>(4)?,
                                    ))
                                }) {
                                    for r in rows.flatten() {
                                        let _ = conn.execute(
                                            "INSERT OR IGNORE INTO tab_bindings (window_id, conversation_id, project, title, updated_at, harness) VALUES (?1, ?2, ?3, ?4, ?5, 'agy')",
                                            params![r.0, r.1, r.2, r.3, r.4],
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn open() -> Result<Self> {
        let mut path = Self::db_path();
        let _ = Self::maybe_migrate_legacy_db(&path);

        if let Some(parent) = path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                let legacy = Self::legacy_db_path();
                if legacy.exists() {
                    path = legacy;
                } else {
                    return Err(e)
                        .with_context(|| format!("Failed to create directory {:?}", parent));
                }
            }
        }

        let conn = Connection::open(&path)
            .with_context(|| format!("Failed to open SQLite database at {:?}", path))?;

        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS tab_bindings (
                 window_id TEXT PRIMARY KEY,
                 conversation_id TEXT NOT NULL,
                 project TEXT,
                 title TEXT,
                 updated_at INTEGER NOT NULL,
                 harness TEXT NOT NULL DEFAULT 'agy'
             );
             CREATE UNIQUE INDEX IF NOT EXISTS idx_tab_bindings_conv ON tab_bindings(conversation_id);",
        )?;

        // Migration check: ensure idx_tab_bindings_conv is UNIQUE in existing databases
        let is_unique_idx: bool = conn
            .query_row(
                "SELECT \"unique\" FROM pragma_index_list('tab_bindings') WHERE name = 'idx_tab_bindings_conv'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|u| u == 1)
            .unwrap_or(false);

        if !is_unique_idx {
            let _ = conn.execute("DROP INDEX IF EXISTS idx_tab_bindings_conv", []);
            // Clean up any stale duplicate conversation_ids if present (keep newest updated_at)
            let _ = conn.execute(
                "DELETE FROM tab_bindings WHERE rowid NOT IN (
                    SELECT rowid FROM (
                        SELECT rowid, max(updated_at) FROM tab_bindings GROUP BY conversation_id
                    )
                )",
                [],
            );
            let _ = conn.execute(
                "CREATE UNIQUE INDEX IF NOT EXISTS idx_tab_bindings_conv ON tab_bindings(conversation_id)",
                [],
            );
        }

        // Migration check for harness column in existing databases
        let has_harness: bool = conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('tab_bindings') WHERE name = 'harness'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|c| c > 0)
            .unwrap_or(false);

        if !has_harness {
            let _ = conn.execute(
                "ALTER TABLE tab_bindings ADD COLUMN harness TEXT NOT NULL DEFAULT 'agy'",
                [],
            );
        }

        Ok(Self { conn })
    }

    pub fn bind(&mut self, window_id: &str, conv_id: &str) -> Result<()> {
        self.bind_full(window_id, conv_id, None, None, None)
    }

    pub fn bind_with_harness(
        &mut self,
        window_id: &str,
        conv_id: &str,
        harness: crate::core::AgentHarness,
    ) -> Result<()> {
        self.bind_full(window_id, conv_id, None, None, Some(harness))
    }

    pub fn bind_full(
        &mut self,
        window_id: &str,
        conv_id: &str,
        project: Option<&str>,
        title: Option<&str>,
        harness: Option<crate::core::AgentHarness>,
    ) -> Result<()> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let harness_val = harness.unwrap_or_default();
        let harness_str = harness_val.as_str();

        let tx = self.conn.transaction()?;

        // If this conversation was previously bound to another window, remove the old mapping
        tx.execute(
            "DELETE FROM tab_bindings WHERE conversation_id = ?1 AND window_id != ?2",
            params![conv_id, window_id],
        )?;

        tx.execute(
            "INSERT INTO tab_bindings (window_id, conversation_id, project, title, updated_at, harness)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(window_id) DO UPDATE SET
                 conversation_id = excluded.conversation_id,
                 project = coalesce(excluded.project, tab_bindings.project),
                 title = coalesce(excluded.title, tab_bindings.title),
                 updated_at = excluded.updated_at,
                 harness = excluded.harness;",
            params![window_id, conv_id, project, title, now, harness_str],
        )?;

        tx.commit()?;
        Ok(())
    }

    pub fn bind_full_atomic(
        &mut self,
        window_id: &str,
        conv_id: &str,
        project: Option<&str>,
        title: Option<&str>,
        harness: Option<crate::core::AgentHarness>,
    ) -> Result<()> {
        self.bind_full(window_id, conv_id, project, title, harness)
    }

    pub fn get_harness(&self, window_id: &str) -> Option<crate::core::AgentHarness> {
        let val: String = self
            .conn
            .query_row(
                "SELECT harness FROM tab_bindings WHERE window_id = ?1 LIMIT 1",
                params![window_id],
                |r| r.get(0),
            )
            .ok()?;
        Some(crate::core::AgentHarness::from_str_loose(&val))
    }

    pub fn set_harness(
        &mut self,
        window_id: &str,
        harness: crate::core::AgentHarness,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE tab_bindings SET harness = ?1 WHERE window_id = ?2",
            params![harness.as_str(), window_id],
        )?;
        Ok(())
    }

    pub fn set_title(&mut self, window_id: &str, title: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE tab_bindings SET title = ?1 WHERE window_id = ?2",
            params![title, window_id],
        )?;
        Ok(())
    }

    pub fn unbind_window(&mut self, window_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM tab_bindings WHERE window_id = ?1",
            params![window_id],
        )?;
        Ok(())
    }

    pub fn unbind_conv(&mut self, conv_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM tab_bindings WHERE conversation_id = ?1",
            params![conv_id],
        )?;
        Ok(())
    }

    pub fn get_window_for_conv(&self, conv_id: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT window_id FROM tab_bindings WHERE conversation_id = ?1 LIMIT 1",
                params![conv_id],
                |r| r.get(0),
            )
            .ok()
    }

    pub fn get_conv_for_window(&self, window_id: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT conversation_id FROM tab_bindings WHERE window_id = ?1 LIMIT 1",
                params![window_id],
                |r| r.get(0),
            )
            .ok()
    }

    pub fn get_title(&self, window_id: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT title FROM tab_bindings WHERE window_id = ?1 LIMIT 1",
                params![window_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
    }

    pub fn prune(&mut self, live_ids: &[String]) -> Result<()> {
        if live_ids.is_empty() {
            self.conn.execute("DELETE FROM tab_bindings", [])?;
            return Ok(());
        }

        let placeholders = live_ids
            .iter()
            .enumerate()
            .map(|(i, _)| format!("?{}", i + 1))
            .collect::<Vec<_>>()
            .join(",");

        let sql = format!(
            "DELETE FROM tab_bindings WHERE window_id NOT IN ({})",
            placeholders
        );
        let params: Vec<&dyn rusqlite::ToSql> =
            live_ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();

        self.conn.execute(&sql, params.as_slice())?;
        Ok(())
    }

    pub fn prune_dead_windows(&mut self, active_windows: &[String]) -> Result<usize> {
        if active_windows.is_empty() {
            return Ok(0);
        }

        let placeholders = active_windows
            .iter()
            .enumerate()
            .map(|(i, _)| format!("?{}", i + 1))
            .collect::<Vec<_>>()
            .join(",");

        let sql = format!(
            "DELETE FROM tab_bindings WHERE window_id NOT IN ({})",
            placeholders
        );
        let params: Vec<&dyn rusqlite::ToSql> = active_windows
            .iter()
            .map(|s| s as &dyn rusqlite::ToSql)
            .collect();

        let count = self.conn.execute(&sql, params.as_slice())?;
        Ok(count)
    }

    // Static convenience helpers for callers that don't maintain a long-lived instance
    pub fn bind_static(window_id: &str, conv_id: &str) -> Result<()> {
        let mut reg = Self::open()?;
        reg.bind(window_id, conv_id)
    }

    pub fn bind_with_harness_static(
        window_id: &str,
        conv_id: &str,
        harness: crate::core::AgentHarness,
    ) -> Result<()> {
        let mut reg = Self::open()?;
        reg.bind_with_harness(window_id, conv_id, harness)
    }

    pub fn bind_full_static(
        window_id: &str,
        conv_id: &str,
        project: Option<&str>,
        title: Option<&str>,
        harness: Option<crate::core::AgentHarness>,
    ) -> Result<()> {
        let mut reg = Self::open()?;
        reg.bind_full(window_id, conv_id, project, title, harness)
    }

    pub fn bind_full_atomic_static(
        window_id: &str,
        conv_id: &str,
        project: Option<&str>,
        title: Option<&str>,
        harness: Option<crate::core::AgentHarness>,
    ) -> Result<()> {
        let mut reg = Self::open()?;
        reg.bind_full(window_id, conv_id, project, title, harness)
    }

    pub fn get_harness_static(window_id: &str) -> Option<crate::core::AgentHarness> {
        Self::open().ok()?.get_harness(window_id)
    }

    pub fn set_harness_static(window_id: &str, harness: crate::core::AgentHarness) -> Result<()> {
        let mut reg = Self::open()?;
        reg.set_harness(window_id, harness)
    }

    pub fn set_title_static(window_id: &str, title: &str) -> Result<()> {
        let mut reg = Self::open()?;
        reg.set_title(window_id, title)
    }

    pub fn get_title_static(window_id: &str) -> Option<String> {
        Self::open().ok()?.get_title(window_id)
    }

    pub fn unbind_window_static(window_id: &str) -> Result<()> {
        let mut reg = Self::open()?;
        reg.unbind_window(window_id)
    }

    pub fn unbind_conv_static(conv_id: &str) -> Result<()> {
        let mut reg = Self::open()?;
        reg.unbind_conv(conv_id)
    }

    pub fn get_window_for_conv_static(conv_id: &str) -> Option<String> {
        Self::open().ok()?.get_window_for_conv(conv_id)
    }

    pub fn get_conv_for_window_static(window_id: &str) -> Option<String> {
        Self::open().ok()?.get_conv_for_window(window_id)
    }

    pub fn prune_static(live_ids: &[String]) -> Result<()> {
        let mut reg = Self::open()?;
        reg.prune(live_ids)
    }

    pub fn prune_dead_windows_static(active_windows: &[String]) -> Result<usize> {
        let mut reg = Self::open()?;
        reg.prune_dead_windows(active_windows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static DB_TEST_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct TempDbGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        prev_hx: Option<String>,
        prev_ax: Option<String>,
        prev_agymux: Option<String>,
        path: PathBuf,
    }

    impl TempDbGuard {
        fn new(name: &str) -> Self {
            let lock = DB_TEST_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let temp_dir = std::env::temp_dir().join(format!("ax-test-db-{}", nanos));
            let path = temp_dir.join(name);
            let prev_hx = std::env::var("HX_TAB_REGISTRY_DB").ok();
            let prev_ax = std::env::var("AX_TAB_REGISTRY_DB").ok();
            let prev_agymux = std::env::var("AGYMUX_TAB_REGISTRY_DB").ok();
            std::env::set_var("HX_TAB_REGISTRY_DB", path.to_str().unwrap());
            std::env::set_var("AX_TAB_REGISTRY_DB", path.to_str().unwrap());
            std::env::set_var("AGYMUX_TAB_REGISTRY_DB", path.to_str().unwrap());
            Self {
                _lock: lock,
                prev_hx,
                prev_ax,
                prev_agymux,
                path,
            }
        }
    }

    impl Drop for TempDbGuard {
        fn drop(&mut self) {
            if let Some(ref p) = self.prev_hx {
                std::env::set_var("HX_TAB_REGISTRY_DB", p);
            } else {
                std::env::remove_var("HX_TAB_REGISTRY_DB");
            }
            if let Some(ref p) = self.prev_ax {
                std::env::set_var("AX_TAB_REGISTRY_DB", p);
            } else {
                std::env::remove_var("AX_TAB_REGISTRY_DB");
            }
            if let Some(ref p) = self.prev_agymux {
                std::env::set_var("AGYMUX_TAB_REGISTRY_DB", p);
            } else {
                std::env::remove_var("AGYMUX_TAB_REGISTRY_DB");
            }
            if self.path.exists() {
                let _ = std::fs::remove_file(&self.path);
            }
            let wal = self.path.with_extension("db-wal");
            if wal.exists() {
                let _ = std::fs::remove_file(wal);
            }
            let shm = self.path.with_extension("db-shm");
            if shm.exists() {
                let _ = std::fs::remove_file(shm);
            }
            if let Some(parent) = self.path.parent() {
                let _ = std::fs::remove_dir(parent);
            }
        }
    }

    #[test]
    fn test_tab_registry_sqlite_bind_and_lookup() {
        let _guard = TempDbGuard::new("agymux.db");
        let mut reg = TabRegistry::open().expect("open SQLite DB");

        assert!(reg.get_window_for_conv("conv-1").is_none());
        assert!(reg.get_conv_for_window("@0").is_none());

        reg.bind("@0", "conv-1").unwrap();
        assert_eq!(reg.get_window_for_conv("conv-1"), Some("@0".to_string()));
        assert_eq!(reg.get_conv_for_window("@0"), Some("conv-1".to_string()));

        // Rebinding conversation to another window removes the old binding
        reg.bind("@1", "conv-1").unwrap();
        assert_eq!(reg.get_window_for_conv("conv-1"), Some("@1".to_string()));
        assert_eq!(reg.get_conv_for_window("@0"), None);
        assert_eq!(reg.get_conv_for_window("@1"), Some("conv-1".to_string()));

        // Unbind window
        reg.unbind_window("@1").unwrap();
        assert_eq!(reg.get_window_for_conv("conv-1"), None);
        assert_eq!(reg.get_conv_for_window("@1"), None);
    }

    #[test]
    fn test_tab_registry_prune() {
        let _guard = TempDbGuard::new("agymux-prune.db");
        let mut reg = TabRegistry::open().expect("open SQLite DB");

        reg.bind("@0", "conv-0").unwrap();
        reg.bind("@1", "conv-1").unwrap();
        reg.bind("@2", "conv-2").unwrap();

        assert_eq!(reg.get_window_for_conv("conv-0"), Some("@0".to_string()));
        assert_eq!(reg.get_window_for_conv("conv-1"), Some("@1".to_string()));
        assert_eq!(reg.get_window_for_conv("conv-2"), Some("@2".to_string()));

        // Prune keeping only @1 and @2
        let live = vec!["@1".to_string(), "@2".to_string()];
        reg.prune(&live).unwrap();

        assert_eq!(reg.get_window_for_conv("conv-0"), None);
        assert_eq!(reg.get_window_for_conv("conv-1"), Some("@1".to_string()));
        assert_eq!(reg.get_window_for_conv("conv-2"), Some("@2".to_string()));

        // Prune with empty live list clears all
        reg.prune(&[]).unwrap();
        assert_eq!(reg.get_window_for_conv("conv-1"), None);
        assert_eq!(reg.get_window_for_conv("conv-2"), None);
    }

    #[test]
    fn test_tab_registry_static_wrappers() {
        let _guard = TempDbGuard::new("agymux-static.db");

        TabRegistry::bind_static("@10", "conv-static").unwrap();
        assert_eq!(
            TabRegistry::get_window_for_conv_static("conv-static"),
            Some("@10".to_string())
        );
        assert_eq!(
            TabRegistry::get_conv_for_window_static("@10"),
            Some("conv-static".to_string())
        );

        TabRegistry::unbind_conv_static("conv-static").unwrap();
        assert_eq!(TabRegistry::get_window_for_conv_static("conv-static"), None);
    }

    #[test]
    fn test_tab_registry_path_migration() {
        let lock = DB_TEST_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("hx-migration-test-{}", nanos));
        let legacy_db = temp_dir.join("ax").join("ax.db");
        let target_db = temp_dir.join("hx").join("hx.db");

        std::fs::create_dir_all(legacy_db.parent().unwrap()).unwrap();
        // Create legacy DB with a binding
        {
            let conn = Connection::open(&legacy_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE tab_bindings (
                     window_id TEXT PRIMARY KEY,
                     conversation_id TEXT NOT NULL,
                     project TEXT,
                     title TEXT,
                     updated_at INTEGER NOT NULL
                 );
                 INSERT INTO tab_bindings VALUES ('@5', 'conv-migrated', 'test', 'Title', 12345);",
            )
            .unwrap();
        }

        // Test migration copy
        assert!(!target_db.exists());
        TabRegistry::maybe_migrate_legacy_db(&target_db).unwrap();
        assert!(target_db.exists());

        let conn = Connection::open(&target_db).unwrap();
        let cid: String = conn
            .query_row(
                "SELECT conversation_id FROM tab_bindings WHERE window_id = '@5'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cid, "conv-migrated");

        let _ = std::fs::remove_dir_all(temp_dir);
        drop(lock);
    }

    #[test]
    fn test_tab_registry_harness_tracking() {
        let _guard = TempDbGuard::new("test-harness.db");
        let mut reg = TabRegistry::open().expect("open SQLite DB");

        // Default binding defaults to Antigravity (agy)
        reg.bind("@1", "conv-agy").unwrap();
        assert_eq!(
            reg.get_harness("@1"),
            Some(crate::core::AgentHarness::Antigravity)
        );

        // Bind with explicit Claude harness
        reg.bind_with_harness("@2", "conv-claude", crate::core::AgentHarness::ClaudeCode)
            .unwrap();
        assert_eq!(
            reg.get_harness("@2"),
            Some(crate::core::AgentHarness::ClaudeCode)
        );

        // Update harness on existing window
        reg.set_harness("@1", crate::core::AgentHarness::PlainTerminal)
            .unwrap();
        assert_eq!(
            reg.get_harness("@1"),
            Some(crate::core::AgentHarness::PlainTerminal)
        );

        // Static helper verification
        TabRegistry::bind_with_harness_static(
            "@3",
            "conv-claude-2",
            crate::core::AgentHarness::ClaudeCode,
        )
        .unwrap();
        assert_eq!(
            TabRegistry::get_harness_static("@3"),
            Some(crate::core::AgentHarness::ClaudeCode)
        );
    }

    #[test]
    fn test_tab_registry_recycled_window_overwrites_old_conversation() {
        let _guard = TempDbGuard::new("test-recycle.db");
        let mut reg = TabRegistry::open().expect("open SQLite DB");

        // Window @0 is initially bound to conv-1
        reg.bind("@0", "conv-1").unwrap();
        assert_eq!(reg.get_window_for_conv("conv-1"), Some("@0".to_string()));
        assert_eq!(reg.get_conv_for_window("@0"), Some("conv-1".to_string()));

        // Window @1 is bound to conv-2
        reg.bind("@1", "conv-2").unwrap();
        assert_eq!(reg.get_window_for_conv("conv-2"), Some("@1".to_string()));
        assert_eq!(reg.get_conv_for_window("@1"), Some("conv-2".to_string()));

        // Window @0 is recycled and bound to a new conversation conv-3
        // Should immediately overwrite conv-1 without error
        reg.bind("@0", "conv-3").unwrap();
        assert_eq!(reg.get_window_for_conv("conv-1"), None);
        assert_eq!(reg.get_window_for_conv("conv-3"), Some("@0".to_string()));
        assert_eq!(reg.get_conv_for_window("@0"), Some("conv-3".to_string()));

        // Now rebind conv-2 (currently on @1) to recycled window @0
        // This evicts conv-2 from @1 and overwrites conv-3 on @0
        reg.bind("@0", "conv-2").unwrap();
        assert_eq!(reg.get_window_for_conv("conv-3"), None);
        assert_eq!(reg.get_window_for_conv("conv-2"), Some("@0".to_string()));
        assert_eq!(reg.get_conv_for_window("@0"), Some("conv-2".to_string()));
        assert_eq!(reg.get_conv_for_window("@1"), None);
    }

    #[test]
    fn test_tab_registry_prune_dead_windows() {
        let _guard = TempDbGuard::new("test-prune-dead.db");
        let mut reg = TabRegistry::open().expect("open SQLite DB");

        reg.bind("@0", "conv-0").unwrap();
        reg.bind("@1", "conv-1").unwrap();
        reg.bind("@2", "conv-2").unwrap();

        // When active_windows is empty, prune_dead_windows must not wipe the table, returns Ok(0)
        let deleted = reg.prune_dead_windows(&[]).unwrap();
        assert_eq!(deleted, 0);
        assert_eq!(reg.get_conv_for_window("@0"), Some("conv-0".to_string()));
        assert_eq!(reg.get_conv_for_window("@1"), Some("conv-1".to_string()));
        assert_eq!(reg.get_conv_for_window("@2"), Some("conv-2".to_string()));

        // When active_windows has only @1, @0 and @2 are pruned (2 rows deleted)
        let active = vec!["@1".to_string()];
        let deleted = reg.prune_dead_windows(&active).unwrap();
        assert_eq!(deleted, 2);
        assert_eq!(reg.get_conv_for_window("@0"), None);
        assert_eq!(reg.get_conv_for_window("@1"), Some("conv-1".to_string()));
        assert_eq!(reg.get_conv_for_window("@2"), None);

        // Test static wrapper
        reg.bind("@3", "conv-3").unwrap();
        let active = vec!["@1".to_string()];
        let deleted = TabRegistry::prune_dead_windows_static(&active).unwrap();
        assert_eq!(deleted, 1);
        assert_eq!(reg.get_conv_for_window("@3"), None);
    }

    #[test]
    fn test_tab_registry_unique_conversation_index() {
        let _guard = TempDbGuard::new("test-unique-conv.db");
        let mut reg = TabRegistry::open().expect("open SQLite DB");

        reg.bind("@0", "conv-unique").unwrap();

        // Direct raw insert with duplicate conversation_id must fail unique constraint
        let res = reg.conn.execute(
            "INSERT INTO tab_bindings (window_id, conversation_id, updated_at, harness) VALUES ('@1', 'conv-unique', 12345, 'agy')",
            [],
        );
        assert!(res.is_err());

        // But reg.bind evicts old mapping and succeeds
        reg.bind("@1", "conv-unique").unwrap();
        assert_eq!(
            reg.get_window_for_conv("conv-unique"),
            Some("@1".to_string())
        );
        assert_eq!(reg.get_conv_for_window("@0"), None);
    }
}
