//! Shadow-preferred skill loading and the Registry facade.

use crate::search::{MatchMode, SkillHit};
use rusqlite::{Connection, OptionalExtension};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, serde::Serialize)]
pub struct LoadedSkill {
    pub name: String,
    pub source: String,
    pub path: PathBuf,
    pub compressed: bool,
    pub description: String,
    pub body: String,
    pub siblings: Vec<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("skill '{0}' not found — try skill_search with it as the query")]
    NotFound(String),
    #[error("ambiguous skill name; qualify as one of: {}", .0.join(", "))]
    Ambiguous(Vec<String>),
    #[error("io: {0}")]
    Io(String),
    #[error("db: {0}")]
    Db(String),
}

fn row_to_parts(
    r: &rusqlite::Row,
) -> rusqlite::Result<(String, String, String, Option<String>, String)> {
    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
}

/// Record that a skill was surfaced in search results (impression).
/// If the skill is not loaded within the TTL window, bandit_beta will be
/// incremented (negative feedback). Call this for each result shown to the user.
pub fn record_impression(conn: &Connection, name: &str, source: &str) -> rusqlite::Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    conn.execute(
        "INSERT OR REPLACE INTO skill_impressions (name, source, surfaced_at) VALUES (?1, ?2, ?3)",
        rusqlite::params![name, source, now],
    )?;
    Ok(())
}

/// Process stale impressions: any skill surfaced >30s ago that was NOT loaded
/// gets bandit_beta += 1 (negative feedback). Call periodically (e.g. before
/// each search) to keep the feedback loop fresh.
pub fn flush_stale_impressions(conn: &Connection) -> rusqlite::Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let cutoff = now - 30; // 30-second TTL
    let mut stmt = conn.prepare(
        "UPDATE skills SET bandit_beta = bandit_beta + 1.0
         WHERE (name, source) IN (
           SELECT name, source FROM skill_impressions WHERE surfaced_at < ?1
         )",
    )?;
    stmt.execute(rusqlite::params![cutoff])?;
    conn.execute(
        "DELETE FROM skill_impressions WHERE surfaced_at < ?1",
        rusqlite::params![cutoff],
    )?;
    Ok(())
}

pub fn load(conn: &Connection, name: &str, original: bool) -> Result<LoadedSkill, LoadError> {
    // Qualified form is "<source>:<name>"; source ids may contain ':'
    // (claude-plugin:cv), so split on the LAST ':' and treat the left part
    // as the source. Fall back to bare-name lookup when no row matches.
    let db = |e: rusqlite::Error| LoadError::Db(e.to_string());
    let mut candidates: Vec<(String, String, String, Option<String>, String)> = Vec::new();
    if let Some((src, bare)) = name.rsplit_once(':') {
        let row = conn
            .query_row(
                "SELECT name, source, path, shadow_path, description FROM skills WHERE name = ?1 AND source = ?2",
                rusqlite::params![bare, src],
                row_to_parts,
            )
            .optional()
            .map_err(db)?;
        if let Some(r) = row {
            candidates.push(r);
        }
    }
    if candidates.is_empty() {
        let mut stmt = conn
            .prepare(
                "SELECT name, source, path, shadow_path, description FROM skills WHERE name = ?1",
            )
            .map_err(db)?;
        let rows = stmt
            .query_map([name], row_to_parts)
            .map_err(db)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db)?;
        candidates = rows;
    }
    match candidates.len() {
        0 => Err(LoadError::NotFound(name.to_string())),
        1 => {
            let (name, source, path, shadow, description) = candidates.remove(0);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let _ = conn.execute(
                "UPDATE skills SET last_used_at = ?1, bandit_alpha = bandit_alpha + 1.0 WHERE name = ?2 AND source = ?3",
                rusqlite::params![now, name, source],
            );
            let use_shadow = !original && shadow.is_some();
            let body_path = if use_shadow {
                PathBuf::from(shadow.clone().unwrap())
            } else {
                PathBuf::from(&path)
            };
            let body = std::fs::read_to_string(&body_path)
                .map_err(|e| LoadError::Io(format!("{}: {e}", body_path.display())))?;
            let dir = body_path.parent().unwrap_or(Path::new("."));
            let mut siblings = Vec::new();
            if let Ok(read) = std::fs::read_dir(dir) {
                for f in read.flatten() {
                    let p = f.path();
                    if p.is_file() && p.file_name().map(|n| n != "SKILL.md").unwrap_or(false) {
                        siblings.push(p);
                    }
                }
            }
            Ok(LoadedSkill {
                name,
                source,
                path: body_path,
                compressed: use_shadow,
                description,
                body,
                siblings,
            })
        }
        _ => Err(LoadError::Ambiguous(
            candidates
                .into_iter()
                .map(|(n, s, ..)| format!("{s}:{n}"))
                .collect(),
        )),
    }
}

/// Facade owning the connection + refresh debounce.
pub struct Registry {
    conn: Connection,
    detected_agents: Vec<String>,
    last_refresh: std::time::Instant,
    refreshed_once: bool,
    /// Its mtime is the last rescan by any process: a hook builds a fresh
    /// `Registry` per invocation, so an in-memory debounce alone meant a
    /// full rescan + rebuild (~0.7 s) on every prompt.
    refresh_marker: PathBuf,
}

pub const REFRESH_DEBOUNCE_SECS: u64 = 60;

impl Registry {
    pub fn open_default(db_path: &Path) -> Result<Self, LoadError> {
        let conn = crate::db::open_db(db_path).map_err(|e| LoadError::Db(e.to_string()))?;
        let refresh_marker = db_path.with_extension("refreshed");
        // Seed the debounce from another process's recent rescan.
        let age = std::fs::metadata(&refresh_marker)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok());
        let last_refresh = age.and_then(|a| std::time::Instant::now().checked_sub(a));
        Ok(Registry {
            conn,
            detected_agents: Vec::new(),
            last_refresh: last_refresh.unwrap_or_else(std::time::Instant::now),
            refreshed_once: last_refresh.is_some(),
            refresh_marker,
        })
    }

    /// Drop the debounce so the next `ensure_fresh` rescans immediately.
    /// Use after an out-of-band install (`agentflare skill install`, or the
    /// MCP load path's own registry install) so a just-written skill is
    /// visible without waiting out `REFRESH_DEBOUNCE_SECS`.
    pub fn invalidate(&mut self) {
        self.refreshed_once = false;
    }

    /// Rescan sources when never scanned or debounce elapsed. `detect_agents` is
    /// only invoked when a rescan actually happens (not on every debounced call),
    /// so a long-lived cached `Registry` (e.g. mcp_server.rs's per-process cache)
    /// still picks up newly-installed agent CLIs roughly every
    /// `REFRESH_DEBOUNCE_SECS`, instead of freezing detection at construction time.
    pub fn ensure_fresh(
        &mut self,
        detect_agents: impl FnOnce() -> Vec<String>,
    ) -> Result<(), LoadError> {
        if self.refreshed_once && self.last_refresh.elapsed().as_secs() < REFRESH_DEBOUNCE_SECS {
            return Ok(());
        }
        self.detected_agents = detect_agents();
        // Shared resolver: honors AGENTFLARE_HOME_OVERRIDE, matching where
        // `agentflare skill install` writes (`~/.agentflare/skills`).
        let home = agentflare_config::try_home().unwrap_or_else(|| PathBuf::from("."));
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let sources = crate::sources::default_sources(&home, &cwd, &self.detected_agents);
        let out = crate::sources::scan_sources(&sources);
        // Validate entries during refresh; log warnings non-fatally
        for entry in &out.entries {
            let warns = crate::sources::validate_entry(entry);
            for w in &warns {
                eprintln!("skill [{}]: validation warning: {w}", entry.name);
            }
        }
        crate::db::rebuild(&mut self.conn, &out.entries)
            .map_err(|e| LoadError::Db(e.to_string()))?;
        self.last_refresh = std::time::Instant::now();
        self.refreshed_once = true;
        let _ = std::fs::write(&self.refresh_marker, b"");
        Ok(())
    }

    pub fn search(
        &self,
        query: &str,
        limit: usize,
        mode: MatchMode,
    ) -> Result<Vec<SkillHit>, LoadError> {
        crate::search::search(&self.conn, query, limit, mode)
            .map_err(|e| LoadError::Db(e.to_string()))
    }

    /// `search`, blended with semantic similarity when `embed_query` returns
    /// a vector -- degrades to plain `search` otherwise. See
    /// `crate::search::search_semantic`.
    pub fn search_semantic(
        &self,
        query: &str,
        limit: usize,
        mode: MatchMode,
        embed_query: impl Fn(&str) -> Option<Vec<f32>>,
    ) -> Result<Vec<SkillHit>, LoadError> {
        crate::search::search_semantic(&self.conn, query, limit, mode, embed_query)
            .map_err(|e| LoadError::Db(e.to_string()))
    }

    /// `search_semantic` with no explicit mode: all-words, then any-word if
    /// that finds nothing. See `crate::search::search_semantic_relaxed`.
    pub fn search_semantic_relaxed(
        &self,
        query: &str,
        limit: usize,
        embed_query: impl Fn(&str) -> Option<Vec<f32>>,
    ) -> Result<Vec<SkillHit>, LoadError> {
        crate::search::search_semantic_relaxed(&self.conn, query, limit, embed_query)
            .map_err(|e| LoadError::Db(e.to_string()))
    }

    /// Compute and store embeddings for up to `limit` indexed skills that
    /// don't have one yet. See `crate::embed_store::backfill`.
    pub fn backfill_embeddings(
        &self,
        embed_doc: impl Fn(&str) -> Option<Vec<f32>>,
        model: &str,
        limit: usize,
    ) -> Result<usize, LoadError> {
        crate::embed_store::backfill(&self.conn, embed_doc, model, limit)
            .map_err(|e| LoadError::Db(e.to_string()))
    }

    /// Every distinct skill name currently indexed, regardless of source.
    pub fn list_all_names(&self) -> Result<Vec<String>, LoadError> {
        crate::search::list_all_names(&self.conn).map_err(|e| LoadError::Db(e.to_string()))
    }

    /// Every distinct category with its skill count. See `search::list_categories`.
    pub fn list_categories(&self) -> Result<Vec<(String, i64)>, LoadError> {
        crate::search::list_categories(&self.conn).map_err(|e| LoadError::Db(e.to_string()))
    }

    /// (name, source) pairs for every skill in one category. See
    /// `search::skills_in_category`.
    pub fn skills_in_category(&self, category: &str) -> Result<Vec<(String, String)>, LoadError> {
        crate::search::skills_in_category(&self.conn, category)
            .map_err(|e| LoadError::Db(e.to_string()))
    }

    pub fn load(&self, name: &str, original: bool) -> Result<LoadedSkill, LoadError> {
        load(&self.conn, name, original)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{open_in_memory, rebuild};
    use crate::sources::SkillEntry;
    use std::fs;

    fn seed_with_files() -> (tempfile::TempDir, Connection) {
        let tmp = tempfile::tempdir().unwrap();
        let orig_dir = tmp.path().join("plug").join("live");
        fs::create_dir_all(&orig_dir).unwrap();
        fs::write(orig_dir.join("SKILL.md"), "ORIGINAL BODY").unwrap();
        fs::write(orig_dir.join("ref.md"), "sibling").unwrap();
        let shadow_dir = tmp.path().join("user").join("live");
        fs::create_dir_all(&shadow_dir).unwrap();
        fs::write(shadow_dir.join("SKILL.md"), "COMPRESSED BODY").unwrap();

        let mut conn = open_in_memory().unwrap();
        let entries = vec![
            SkillEntry {
                name: "live".into(),
                source: "claude-plugin:cv".into(),
                path: orig_dir.join("SKILL.md"),
                description: "d".into(),
                body: String::new(),
                neg_text: String::new(),
                tags: String::new(),
                category: String::new(),
                est_tokens: 10,
                mtime: 1,
                bandit_alpha: 1.0,
                bandit_beta: 1.0,
                shadow_path: Some(shadow_dir.join("SKILL.md")),
            },
            SkillEntry {
                name: "live".into(),
                source: "codex".into(),
                path: tmp.path().join("codex-live-SKILL.md"),
                description: "other agent's live".into(),
                body: String::new(),
                neg_text: String::new(),
                tags: String::new(),
                category: String::new(),
                est_tokens: 10,
                mtime: 1,
                bandit_alpha: 1.0,
                bandit_beta: 1.0,
                shadow_path: None,
            },
        ];
        fs::write(tmp.path().join("codex-live-SKILL.md"), "CODEX BODY").unwrap();
        rebuild(&mut conn, &entries).unwrap();
        (tmp, conn)
    }

    #[test]
    fn bare_ambiguous_name_errors_with_qualified_candidates() {
        let (_tmp, conn) = seed_with_files();
        match load(&conn, "live", false) {
            Err(LoadError::Ambiguous(c)) => {
                assert!(c.contains(&"claude-plugin:cv:live".to_string()));
                assert!(c.contains(&"codex:live".to_string()));
            }
            other => panic!("expected Ambiguous, got {other:?}"),
        }
    }

    #[test]
    fn qualified_name_loads_shadow_by_default() {
        let (_tmp, conn) = seed_with_files();
        let s = load(&conn, "claude-plugin:cv:live", false).unwrap();
        assert!(s.compressed);
        assert_eq!(s.body, "COMPRESSED BODY");
    }

    #[test]
    fn original_flag_loads_source_body_and_siblings() {
        let (_tmp, conn) = seed_with_files();
        let s = load(&conn, "claude-plugin:cv:live", true).unwrap();
        assert!(!s.compressed);
        assert_eq!(s.body, "ORIGINAL BODY");
        assert_eq!(s.siblings.len(), 1);
        assert!(s.siblings[0].ends_with("ref.md"));
    }

    #[test]
    fn unknown_name_is_not_found() {
        let (_tmp, conn) = seed_with_files();
        assert!(matches!(
            load(&conn, "nope", false),
            Err(LoadError::NotFound(_))
        ));
    }

    fn counters(conn: &Connection, name: &str, source: &str) -> (i64, f64) {
        conn.query_row(
            "SELECT last_used_at, bandit_alpha FROM skills WHERE name = ?1 AND source = ?2",
            [name, source],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    }

    #[test]
    fn load_records_usage_and_rebuild_keeps_it() {
        let (_tmp, mut conn) = seed_with_files();
        load(&conn, "claude-plugin:cv:live", false).unwrap();
        let (used, alpha) = counters(&conn, "live", "claude-plugin:cv");
        assert!(used > 0);
        assert_eq!(alpha, 2.0);

        let mk = |name: &str, source: &str, path: PathBuf| SkillEntry {
            name: name.into(),
            source: source.into(),
            path,
            description: "d".into(),
            body: String::new(),
            neg_text: String::new(),
            tags: String::new(),
            category: String::new(),
            est_tokens: 10,
            mtime: 1,
            bandit_alpha: 1.0,
            bandit_beta: 1.0,
            shadow_path: None,
        };
        let entries = vec![
            mk(
                "live",
                "claude-plugin:cv",
                _tmp.path().join("plug/live/SKILL.md"),
            ),
            mk("live", "codex", _tmp.path().join("codex-live-SKILL.md")),
        ];
        rebuild(&mut conn, &entries).unwrap();
        assert_eq!(counters(&conn, "live", "claude-plugin:cv"), (used, alpha));

        // Removed then re-added: counters restart rather than resurrect.
        rebuild(&mut conn, &entries[1..]).unwrap();
        rebuild(&mut conn, &entries).unwrap();
        assert_eq!(counters(&conn, "live", "claude-plugin:cv"), (0, 1.0));
    }

    #[test]
    fn a_recent_rescan_by_another_process_skips_the_rescan() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("skills.db");
        // What a rescan in another process leaves behind.
        std::fs::write(db.with_extension("refreshed"), b"").unwrap();
        let mut reg = Registry::open_default(&db).unwrap();
        let mut rescanned = false;
        reg.ensure_fresh(|| {
            rescanned = true;
            Vec::new()
        })
        .unwrap();
        assert!(
            !rescanned,
            "a marker younger than the debounce must be honored"
        );
    }
}
