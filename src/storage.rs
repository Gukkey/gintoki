use rusqlite::{Connection, OptionalExtension, params};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct OpenSession {
    pub id: i64,
    pub game_key: String,
    pub game_name: String,
    pub started_at: String,
    pub seconds: i64,
    pub exe_path: Option<String>,
    pub refract_id: Option<String>,
    pub paused: bool,
}

#[derive(Debug, Clone)]
pub struct GameRule {
    pub id: i64,
    pub folder: String,
    pub game_name: String,
    pub refract_id: Option<String>,
    pub exe_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SessionLog {
    pub id: i64,
    pub started_at: String,
    pub ended_at: String,
    pub minutes: i64,
    pub seconds: i64,
    pub is_open: bool,
    pub synced_targets: String,
}

#[derive(Debug, Clone)]
pub struct GameSummary {
    pub key: String,
    pub name: String,
    pub total_minutes: i64,
    pub last_played_at: String,
    pub session_count: i64,
    pub refract_id: Option<String>,
    pub rmdb_id: Option<String>,
    pub exe_path: Option<String>,
    pub folder: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct GameMeta {
    pub game_key: String,
    pub refract_id: Option<String>,
    pub rmdb_id: Option<String>,
    pub discord_icon_hash: Option<String>,
    pub steam_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PendingSync {
    pub session_id: i64,
    pub game_key: String,
    pub game_name: String,
    pub minutes: i64,
    pub refract_id: Option<String>,
    pub steam_ids: Vec<String>,
    pub synced_targets: String,
}

pub struct Storage {
    conn: Connection,
}

impl Storage {
    pub fn open() -> anyhow::Result<Self> {
        let base = crate::config::data_dir();
        let conn = Connection::open(base.join("gintoki.db"))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS sessions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                discord_game_id TEXT NOT NULL,
                game_name TEXT NOT NULL,
                started_at TEXT NOT NULL,
                ended_at TEXT NOT NULL,
                minutes INTEGER NOT NULL,
                synced_targets TEXT NOT NULL DEFAULT ''
            );
            CREATE TABLE IF NOT EXISTS daily_totals (
                game_name TEXT NOT NULL,
                day TEXT NOT NULL,
                minutes INTEGER NOT NULL,
                PRIMARY KEY (game_name, day)
            );
            CREATE TABLE IF NOT EXISTS game_rules (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                folder TEXT NOT NULL UNIQUE,
                game_name TEXT NOT NULL,
                refract_id TEXT
            );
            CREATE TABLE IF NOT EXISTS game_meta (
                game_key TEXT PRIMARY KEY,
                refract_id TEXT,
                rmdb_id TEXT,
                discord_icon_hash TEXT,
                steam_id TEXT
            );",
        )?;
        // Migrations for live tracking & pause
        let cols: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(sessions)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        if !cols.iter().any(|c| c == "seconds") {
            conn.execute("ALTER TABLE sessions ADD COLUMN seconds INTEGER NOT NULL DEFAULT 0", [])?;
            conn.execute("UPDATE sessions SET seconds = minutes * 60 WHERE seconds = 0", [])?;
        }
        if !cols.iter().any(|c| c == "is_open") {
            conn.execute("ALTER TABLE sessions ADD COLUMN is_open INTEGER NOT NULL DEFAULT 0", [])?;
        }
        if !cols.iter().any(|c| c == "exe_path") {
            conn.execute("ALTER TABLE sessions ADD COLUMN exe_path TEXT", [])?;
        }
        if !cols.iter().any(|c| c == "refract_id") {
            conn.execute("ALTER TABLE sessions ADD COLUMN refract_id TEXT", [])?;
        }
        if !cols.iter().any(|c| c == "is_paused") {
            conn.execute("ALTER TABLE sessions ADD COLUMN is_paused INTEGER NOT NULL DEFAULT 0", [])?;
        }
        let rule_cols: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(game_rules)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        if !rule_cols.iter().any(|c| c == "exe_path") {
            conn.execute("ALTER TABLE game_rules ADD COLUMN exe_path TEXT", [])?;
        }
        Ok(Self { conn })
    }

    pub fn get_game_meta(&self, key: &str) -> Option<GameMeta> {
        self.conn
            .query_row(
                "SELECT game_key, refract_id, rmdb_id, discord_icon_hash, steam_id FROM game_meta WHERE game_key = ?1",
                params![key],
                |r| {
                    Ok(GameMeta {
                        game_key: r.get(0)?,
                        refract_id: r.get(1)?,
                        rmdb_id: r.get(2)?,
                        discord_icon_hash: r.get(3)?,
                        steam_id: r.get(4)?,
                    })
                },
            )
            .ok()
    }

    pub fn upsert_game_meta(&self, meta: &GameMeta) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO game_meta (game_key, refract_id, rmdb_id, discord_icon_hash, steam_id)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(game_key) DO UPDATE SET
                refract_id = COALESCE(?2, refract_id),
                rmdb_id = COALESCE(?3, rmdb_id),
                discord_icon_hash = COALESCE(?4, discord_icon_hash),
                steam_id = COALESCE(?5, steam_id)",
            params![
                meta.game_key,
                meta.refract_id,
                meta.rmdb_id,
                meta.discord_icon_hash,
                meta.steam_id
            ],
        )?;
        Ok(())
    }

    pub fn all_game_meta(&self) -> Vec<GameMeta> {
        let mut out = Vec::new();
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT game_key, refract_id, rmdb_id, discord_icon_hash, steam_id FROM game_meta",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok(GameMeta {
                    game_key: r.get(0)?,
                    refract_id: r.get(1)?,
                    rmdb_id: r.get(2)?,
                    discord_icon_hash: r.get(3)?,
                    steam_id: r.get(4)?,
                })
            }) {
                for row in rows.flatten() {
                    out.push(row);
                }
            }
        }
        out
    }

    pub fn insert_open_session(
        &self,
        game_key: &str,
        game_name: &str,
        started_at: &str,
        exe_path: Option<&str>,
        refract_id: Option<&str>,
    ) -> anyhow::Result<i64> {
        let now = started_at;
        self.conn.execute(
            "INSERT INTO sessions (discord_game_id, game_name, started_at, ended_at, minutes, seconds, is_open, exe_path, refract_id)
             VALUES (?1, ?2, ?3, ?4, 0, 0, 1, ?5, ?6)",
            params![game_key, game_name, started_at, now, exe_path, refract_id],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn checkpoint_session(&self, session_id: i64, seconds: i64, ended_at: &str) -> anyhow::Result<()> {
        let minutes = seconds / 60;
        self.conn.execute(
            "UPDATE sessions SET seconds = ?1, minutes = ?2, ended_at = ?3 WHERE id = ?4",
            params![seconds, minutes, ended_at, session_id],
        )?;
        Ok(())
    }

    pub fn close_session(&self, session_id: i64, seconds: i64, ended_at: &str) -> anyhow::Result<()> {
        let minutes = seconds / 60;
        self.conn.execute(
            "UPDATE sessions SET seconds = ?1, minutes = ?2, ended_at = ?3, is_open = 0, is_paused = 0 WHERE id = ?4",
            params![seconds, minutes, ended_at, session_id],
        )?;
        Ok(())
    }

    pub fn set_session_paused(&self, session_id: i64, paused: bool) -> anyhow::Result<()> {
        self.conn.execute(
            "UPDATE sessions SET is_paused = ?1 WHERE id = ?2",
            params![if paused { 1 } else { 0 }, session_id],
        )?;
        Ok(())
    }

    pub fn open_session(&self) -> anyhow::Result<Option<OpenSession>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, discord_game_id, game_name, started_at, seconds, exe_path, refract_id, is_paused
             FROM sessions WHERE is_open = 1 ORDER BY id DESC LIMIT 1",
        )?;
        let res = stmt
            .query_row([], |r| {
                Ok(OpenSession {
                    id: r.get(0)?,
                    game_key: r.get(1)?,
                    game_name: r.get(2)?,
                    started_at: r.get(3)?,
                    seconds: r.get(4)?,
                    exe_path: r.get(5)?,
                    refract_id: r.get(6)?,
                    paused: r.get::<_, i64>(7)? != 0,
                })
            })
            .optional()?;
        Ok(res)
    }

    pub fn insert_session(
        &self,
        discord_game_id: &str,
        game_name: &str,
        started_at: &str,
        ended_at: &str,
        minutes: i64,
    ) -> anyhow::Result<i64> {
        let seconds = minutes * 60;
        self.conn.execute(
            "INSERT INTO sessions (discord_game_id, game_name, started_at, ended_at, minutes, seconds, is_open)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)",
            params![discord_game_id, game_name, started_at, ended_at, minutes, seconds],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn mark_synced(&self, session_id: i64, target: &str) -> anyhow::Result<()> {
        let cur: String = self
            .conn
            .query_row(
                "SELECT synced_targets FROM sessions WHERE id=?1",
                params![session_id],
                |r| r.get(0),
            )
            .unwrap_or_default();
        if cur.split(',').any(|t| t == target) {
            return Ok(());
        }
        let new = if cur.is_empty() {
            target.to_string()
        } else {
            format!("{},{}", cur, target)
        };
        self.conn.execute(
            "UPDATE sessions SET synced_targets=?1 WHERE id=?2",
            params![new, session_id],
        )?;
        Ok(())
    }

    pub fn pending_syncs(&self, steam_lookup: &dyn Fn(&str) -> Vec<String>) -> anyhow::Result<Vec<PendingSync>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, discord_game_id, game_name, minutes, refract_id, synced_targets
             FROM sessions WHERE minutes >= 1 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (session_id, game_key, game_name, minutes, refract_id, synced_targets) = row?;
            let steam_ids = steam_lookup(&game_key);
            out.push(PendingSync {
                session_id,
                game_key,
                game_name,
                minutes,
                refract_id,
                steam_ids,
                synced_targets,
            });
        }
        Ok(out)
    }

    pub fn game_summaries(&self) -> anyhow::Result<Vec<GameSummary>> {
        // Aggregate sessions by discord_game_id
        let mut stmt = self.conn.prepare(
            "SELECT discord_game_id, MAX(game_name), SUM(CASE WHEN seconds > 0 THEN seconds ELSE minutes * 60 END),
                    MAX(ended_at), COUNT(*), MAX(refract_id), MAX(exe_path)
             FROM sessions
             GROUP BY discord_game_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
            ))
        })?;
        let meta_map: std::collections::HashMap<String, GameMeta> = self
            .all_game_meta()
            .into_iter()
            .map(|m| (m.game_key.clone(), m))
            .collect();

        let mut summaries: Vec<GameSummary> = Vec::new();
        for row in rows {
            let (key, name, total_secs, last_played, count, refract_id, exe_path) = row?;
            let meta = meta_map.get(&key);
            summaries.push(GameSummary {
                key,
                name,
                total_minutes: total_secs / 60,
                last_played_at: last_played,
                session_count: count,
                refract_id: refract_id.or_else(|| meta.and_then(|m| m.refract_id.clone())),
                rmdb_id: meta.and_then(|m| m.rmdb_id.clone()),
                exe_path,
                folder: None,
            });
        }
        // Merge game rules that haven't been played yet
        let rules = self.list_rules()?;
        for r in rules {
            let rule_key = r.refract_id.clone().unwrap_or_else(|| format!("rule:{}", r.id));
            if let Some(existing) = summaries.iter_mut().find(|s| s.key == rule_key || s.name.eq_ignore_ascii_case(&r.game_name)) {
                if existing.refract_id.is_none() {
                    existing.refract_id = r.refract_id.clone();
                }
                if existing.exe_path.is_none() {
                    existing.exe_path = r.exe_path.clone();
                }
                existing.folder = Some(r.folder.clone());
                if existing.rmdb_id.is_none() {
                    if let Some(m) = meta_map.get(&existing.key) {
                        existing.rmdb_id = m.rmdb_id.clone();
                    }
                }
            } else {
                let meta = meta_map.get(&rule_key);
                summaries.push(GameSummary {
                    key: rule_key,
                    name: r.game_name,
                    total_minutes: 0,
                    last_played_at: String::new(),
                    session_count: 0,
                    refract_id: r.refract_id,
                    rmdb_id: meta.and_then(|m| m.rmdb_id.clone()),
                    exe_path: r.exe_path,
                    folder: Some(r.folder),
                });
            }
        }
        // Sort by last_played_at desc (empty last_played goes to bottom)
        summaries.sort_by(|a, b| b.last_played_at.cmp(&a.last_played_at));
        Ok(summaries)
    }

    pub fn sessions_for_game(&self, game_key: &str, game_name: &str) -> anyhow::Result<Vec<SessionLog>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, started_at, ended_at, minutes, seconds, is_open, synced_targets
             FROM sessions
             WHERE discord_game_id = ?1 OR game_name = ?2
             ORDER BY started_at DESC, id DESC",
        )?;
        let rows = stmt.query_map(params![game_key, game_name], |r| {
            Ok(SessionLog {
                id: r.get(0)?,
                started_at: r.get(1)?,
                ended_at: r.get(2)?,
                minutes: r.get(3)?,
                seconds: r.get(4)?,
                is_open: r.get::<_, i64>(5)? != 0,
                synced_targets: r.get(6)?,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn list_rules(&self) -> anyhow::Result<Vec<GameRule>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, folder, game_name, refract_id, exe_path FROM game_rules ORDER BY game_name")?;
        let rows = stmt.query_map([], |r| {
            Ok(GameRule {
                id: r.get(0)?,
                folder: r.get(1)?,
                game_name: r.get(2)?,
                refract_id: r.get(3)?,
                exe_path: r.get(4)?,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn add_rule(
        &self,
        folder: &str,
        game_name: &str,
        refract_id: Option<&str>,
        exe_path: Option<&str>,
    ) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO game_rules (folder, game_name, refract_id, exe_path) VALUES (?1,?2,?3,?4)
             ON CONFLICT(folder) DO UPDATE SET game_name=?2, refract_id=?3, exe_path=COALESCE(?4, exe_path)",
            params![folder, game_name, refract_id, exe_path],
        )?;
        Ok(())
    }

    pub fn remove_rule(&self, id: i64) -> anyhow::Result<()> {
        self.conn.execute("DELETE FROM game_rules WHERE id=?1", params![id])?;
        Ok(())
    }

    pub fn export_csv(&self, path: &str) -> anyhow::Result<usize> {
        let mut stmt = self.conn.prepare(
            "SELECT id, discord_game_id, game_name, started_at, ended_at, minutes, synced_targets FROM sessions ORDER BY id",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = String::from("id,discord_game_id,game_name,started_at,ended_at,minutes,synced_targets\n");
        let mut count = 0;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let dg: String = r.get(1)?;
            let gn: String = r.get(2)?;
            let sa: String = r.get(3)?;
            let ea: String = r.get(4)?;
            let mins: i64 = r.get(5)?;
            let st: String = r.get(6)?;
            out.push_str(&format!("{},{},{},{},{},{},{}\n", id, dg, gn, sa, ea, mins, st));
            count += 1;
        }
        std::fs::write(path, out)?;
        Ok(count)
    }
}

pub fn icons_dir() -> PathBuf {
    let dir = crate::config::data_dir().join("icons");
    let _ = std::fs::create_dir_all(&dir);
    dir
}
