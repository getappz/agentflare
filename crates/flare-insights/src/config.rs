use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct InsightsConfig {
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub retention_days: u32,
    pub sources: HashMap<String, PathBuf>,
    pub pricing: PricingTable,
    pub project: Option<PathBuf>,
    /// Extra roots that name the same project (junction/drive aliases, the
    /// main checkout of a linked worktree). Only meaningful with `project`.
    pub project_aliases: Vec<PathBuf>,
}

impl Default for InsightsConfig {
    fn default() -> Self {
        let data_dir = dirs_data_dir();
        Self {
            db_path: data_dir.join("observatory.db"),
            data_dir,
            retention_days: 30,
            sources: default_sources(),
            pricing: PricingTable::default(),
            project: None,
            project_aliases: Vec::new(),
        }
    }
}

impl InsightsConfig {
    fn project_roots(&self) -> impl Iterator<Item = &PathBuf> {
        self.project.iter().chain(&self.project_aliases)
    }

    pub fn matches_project(&self, path: Option<&str>) -> bool {
        self.project.is_none()
            || path.is_some_and(|p| path_within_any(Path::new(p), self.project_roots()))
    }

    pub fn cursor_source(&self, source: &str) -> String {
        if self.project.is_none() {
            return source.to_string();
        }
        // The key spans every root: widening the scope must not reuse a cursor
        // that already skipped files outside the narrower one.
        let mut keys: Vec<String> = self
            .project_roots()
            .map(|r| normalized_path(r).display().to_string())
            .collect();
        keys.sort();
        keys.dedup();
        match keys.as_slice() {
            [root] => format!("{source}:project:{root}"),
            _ => format!("{source}:projects:{keys:?}"),
        }
    }
}

/// True when `path` is `root` or below it, ignoring Windows separator, drive
/// case and `\\?\` spelling differences (Unix paths stay case-sensitive).
pub fn path_within(path: &Path, root: &Path) -> bool {
    path_within_str(&path.to_string_lossy(), &root.to_string_lossy())
}

/// [`path_within`] against any of `roots`.
pub fn path_within_any<'a>(path: &Path, roots: impl IntoIterator<Item = &'a PathBuf>) -> bool {
    roots.into_iter().any(|root| path_within(path, root))
}

fn is_windows_path(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || raw.starts_with(r"\\")
        || raw.starts_with("//")
        || (cfg!(windows) && raw.contains('\\'))
}

/// Normalize a path string for comparison and SQL prefix matching.
///
/// Windows paths (drive-letter, UNC/`\\?\`, or backslash-separated on Windows)
/// treat `\` and `/` as equivalent, ignore `\\?\` / `\\?\UNC\` verbatim prefixes,
/// ignore trailing separators, fold case, and resolve `.`/`..` components.
/// Non-Windows paths keep case and backslashes intact while resolving `.`/`..`
/// and trailing `/`.
pub fn normalize_path_str(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let windows = is_windows_path(raw);
    let owned;
    let s = if windows {
        let slashed = raw.replace('\\', "/");
        // `get` (not `[..8]`): byte 8 may fall inside a multi-byte char.
        let stripped = if slashed
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("//?/unc/"))
        {
            format!("//{}", &slashed[8..])
        } else if let Some(rest) = slashed.strip_prefix("//?/") {
            rest.to_string()
        } else {
            slashed
        };
        owned = stripped.to_lowercase();
        owned.as_str()
    } else {
        raw
    };

    let bytes = s.as_bytes();
    let (prefix, rest) = if windows && s.starts_with("//") {
        ("//", s.trim_start_matches('/'))
    } else if windows && bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        if bytes.get(2) == Some(&b'/') {
            (&s[..3], &s[3..])
        } else {
            (&s[..2], &s[2..])
        }
    } else if let Some(after) = s.strip_prefix('/') {
        ("/", after)
    } else {
        ("", s)
    };

    let mut parts: Vec<&str> = Vec::new();
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if prefix.is_empty() {
                    parts.push("..");
                }
            }
            _ => parts.push(seg),
        }
    }
    if parts.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}{}", parts.join("/"))
    }
}

/// True when `path` is `root` or a descendant of `root` on a path-component
/// boundary, using [`normalize_path_str`] on both sides.
pub fn path_within_str(path: &str, root: &str) -> bool {
    let p = normalize_path_str(path);
    let r = normalize_path_str(root);
    if r.is_empty() {
        return false;
    }
    if p == r {
        return true;
    }
    if r == "/" {
        return p.starts_with('/');
    }
    if r.ends_with('/') {
        return p.starts_with(&r);
    }
    p.starts_with(&r) && p.as_bytes().get(r.len()) == Some(&b'/')
}

fn normalized_path(path: &Path) -> PathBuf {
    // Do not open unrelated or unavailable project paths just to compare them.
    PathBuf::from(normalize_path_str(&path.to_string_lossy()))
}

/// Home for source discovery. Prefer `$HOME`, then `$USERPROFILE` (Windows),
/// then `dirs::home_dir()` — never fall back to cwd `.`, which made Windows
/// syncs miss every agent store under the real home directory.
pub fn resolve_home() -> PathBuf {
    std::env::var("HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("USERPROFILE").ok().filter(|s| !s.is_empty()))
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn dirs_data_dir() -> PathBuf {
    // Keep the CLI/handoff canon (`~/.local/share/agentflare/insights`) so
    // Windows does not silently fork to `%LOCALAPPDATA%\agentflare\insights`
    // via dirs::data_dir() while doctor/sync still use the XDG-style path.
    resolve_home()
        .join(".local")
        .join("share")
        .join("agentflare")
        .join("insights")
}

/// Default observatory DB path shared by the CLI, handoff, and resume.
pub fn insights_db_path() -> PathBuf {
    dirs_data_dir().join("observatory.db")
}

/// OpenCode session DB path, mirroring opencode's own data-dir resolution.
pub fn opencode_db_path(home: &std::path::Path) -> PathBuf {
    if let Ok(dir) = std::env::var("OPENCODE_DATA_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir).join("opencode.db");
        }
    }
    if let Ok(dir) = std::env::var("XDG_DATA_HOME") {
        if !dir.is_empty() {
            return PathBuf::from(dir).join("opencode").join("opencode.db");
        }
    }
    home.join(".local")
        .join("share")
        .join("opencode")
        .join("opencode.db")
}

/// Home for foreign session stores (`~/.claude/projects`, …).
///
/// Prefer `$HOME` when it looks usable (tests + Unix). Native Windows MCP
/// often has no `HOME` (or a Git-Bash path with no agent stores) — fall
/// through to `dirs::home_dir()` (SHGetKnownFolderPath / USERPROFILE) so
/// resume's live scan does not report `scanned 0 sessions`.
fn foreign_store_home() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        let has_store = home.join(".claude").join("projects").is_dir()
            || home.join(".codex").join("sessions").is_dir();
        if has_store || !cfg!(windows) {
            return home;
        }
    }
    // USERPROFILE is the Windows profile root; dirs covers hosts without it.
    if let Some(home) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        return PathBuf::from(home);
    }
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

fn default_sources() -> HashMap<String, PathBuf> {
    let h = foreign_store_home();
    let mut m = HashMap::new();
    m.insert("claude_code".into(), h.join(".claude").join("projects"));
    m.insert("codex".into(), h.join(".codex").join("sessions"));
    m.insert("opencode".into(), opencode_db_path(&h));
    m.insert(
        "cursor".into(),
        crate::ingest::cursor::default_state_vscdb_path(),
    );
    // Gemini/Copilot stay as reserved path stubs (no ingest adapter yet).
    m.insert("gemini".into(), h.join(".gemini"));
    m.insert("copilot".into(), h.join(".copilot"));
    let antigravity_brain = if h
        .join(".gemini")
        .join("antigravity-cli")
        .join("brain")
        .exists()
    {
        h.join(".gemini").join("antigravity-cli").join("brain")
    } else {
        h.join(".gemini").join("antigravity").join("brain")
    };
    m.insert("antigravity".into(), antigravity_brain);
    // env overrides
    for (key, env) in [
        ("claude_code", "CLAUDE_PROJECTS_DIR"),
        ("codex", "CODEX_SESSIONS_DIR"),
        ("opencode", "OPENCODE_DIR"),
        ("cursor", "CURSOR_STATE_VSCDB"),
        ("gemini", "GEMINI_DIR"),
        ("antigravity", "ANTIGRAVITY_BRAIN_DIR"),
    ] {
        if let Ok(v) = std::env::var(env) {
            m.insert(key.into(), PathBuf::from(v));
        }
    }
    m
}

#[derive(Debug, Clone)]
pub struct ModelPricing {
    pub input_per_mtok: f64,
    pub output_per_mtok: f64,
    pub cache_read_per_mtok: f64,
    pub cache_write_per_mtok: f64,
}

#[derive(Debug, Clone)]
pub struct PricingTable {
    pub models: HashMap<String, ModelPricing>,
    pub default: ModelPricing,
}

impl Default for PricingTable {
    fn default() -> Self {
        let mut models = HashMap::new();
        models.insert(
            "claude-opus-4".into(),
            ModelPricing {
                input_per_mtok: 15.0,
                output_per_mtok: 75.0,
                cache_read_per_mtok: 1.5,
                cache_write_per_mtok: 18.75,
            },
        );
        models.insert(
            "claude-sonnet-4".into(),
            ModelPricing {
                input_per_mtok: 3.0,
                output_per_mtok: 15.0,
                cache_read_per_mtok: 0.3,
                cache_write_per_mtok: 3.75,
            },
        );
        models.insert(
            "claude-haiku".into(),
            ModelPricing {
                input_per_mtok: 0.8,
                output_per_mtok: 4.0,
                cache_read_per_mtok: 0.08,
                cache_write_per_mtok: 1.0,
            },
        );
        models.insert(
            "codex".into(),
            ModelPricing {
                input_per_mtok: 1.25,
                output_per_mtok: 10.0,
                cache_read_per_mtok: 0.125,
                cache_write_per_mtok: 0.0,
            },
        );
        models.insert(
            "gemini".into(),
            ModelPricing {
                input_per_mtok: 1.25,
                output_per_mtok: 10.0,
                cache_read_per_mtok: 0.31,
                cache_write_per_mtok: 0.0,
            },
        );
        models.insert(
            "kimi".into(),
            ModelPricing {
                input_per_mtok: 0.55,
                output_per_mtok: 2.20,
                cache_read_per_mtok: 0.15,
                cache_write_per_mtok: 0.0,
            },
        );
        Self {
            models,
            default: ModelPricing {
                input_per_mtok: 3.0,
                output_per_mtok: 15.0,
                cache_read_per_mtok: 0.3,
                cache_write_per_mtok: 3.75,
            },
        }
    }
}

impl PricingTable {
    /// Real session `model` fields are dated identifiers (e.g. "claude-opus-4-20250514"),
    /// so fall back to a prefix match against the family key when there's no exact hit.
    fn lookup(&self, model: &str) -> Option<(&str, &ModelPricing)> {
        self.models
            .iter()
            .filter(|(key, _)| model.starts_with(key.as_str()))
            .max_by_key(|(key, _)| key.len())
            .map(|(key, pricing)| (key.as_str(), pricing))
    }

    pub fn cost_for(
        &self,
        model: Option<&str>,
        tokens: &crate::model::TokenUsage,
    ) -> Option<(crate::model::Cost, String)> {
        let (key, p) = self.lookup(model?)?;
        let input_usd = tokens.input as f64 / 1_000_000.0 * p.input_per_mtok;
        let output_usd = tokens.output as f64 / 1_000_000.0 * p.output_per_mtok;
        let cache_read_usd = tokens.cache_read as f64 / 1_000_000.0 * p.cache_read_per_mtok;
        let cache_write_usd = tokens.cache_write as f64 / 1_000_000.0 * p.cache_write_per_mtok;
        Some((
            crate::model::Cost {
                total_usd: input_usd + output_usd + cache_read_usd + cache_write_usd,
                input_usd,
                output_usd,
                cache_read_usd,
                cache_write_usd,
            },
            key.to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    #[test]
    fn unknown_model_costs_none() {
        let usage = crate::model::TokenUsage {
            input: 100,
            output: 20,
            cache_read: 0,
            cache_write: 0,
            reasoning: 0,
        };
        let table = PricingTable::default();
        assert!(table.cost_for(Some("totally-new"), &usage).is_none());
        assert!(table.cost_for(None, &usage).is_none());
    }

    #[test]
    fn longest_prefix_wins_deterministically() {
        let usage = crate::model::TokenUsage {
            input: 1_000_000,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            reasoning: 0,
        };
        for _ in 0..100 {
            let mut table = PricingTable::default();
            table.models.clear();
            table.models.insert("claude".into(), table.default.clone());
            table.models.insert(
                "claude-opus".into(),
                ModelPricing {
                    input_per_mtok: 15.0,
                    ..table.default.clone()
                },
            );
            let (cost, key) = table.cost_for(Some("claude-opus-4-1"), &usage).unwrap();
            assert_eq!(key, "claude-opus");
            assert_eq!(cost.total_usd, 15.0);
        }
    }

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    struct EnvGuard {
        key: &'static str,
        prev: Option<String>,
    }

    impl EnvGuard {
        fn set(key: &'static str, val: Option<&str>) -> Self {
            let prev = std::env::var(key).ok();
            unsafe {
                match val {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
            Self { key, prev }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            unsafe {
                match &self.prev {
                    Some(v) => std::env::set_var(self.key, v),
                    None => std::env::remove_var(self.key),
                }
            }
        }
    }

    #[test]
    fn project_aliases_widen_matching_and_cursor_key() {
        let mut config = InsightsConfig {
            project: Some(PathBuf::from("/real/repo")),
            ..Default::default()
        };
        assert!(config.matches_project(Some("/real/repo/src")));
        assert!(!config.matches_project(Some("/alias/repo")));
        let narrow_key = config.cursor_source("codex");
        // Single-root key keeps its pre-alias format.
        assert_eq!(
            narrow_key,
            format!(
                "codex:project:{}",
                normalized_path(Path::new("/real/repo")).display()
            )
        );

        config.project_aliases = vec![PathBuf::from("/alias/repo")];
        assert!(config.matches_project(Some("/alias/repo")));
        assert!(config.matches_project(Some("/alias/repo/.worktrees/x")));
        assert!(!config.matches_project(Some("/alias/repo2")));
        assert!(!config.matches_project(None));
        // A wider scope must not reuse the cursor of the narrower one.
        assert_ne!(config.cursor_source("codex"), narrow_key);
        // Global scope is unaffected.
        config.project = None;
        assert!(config.matches_project(None));
        assert_eq!(config.cursor_source("codex"), "codex");
    }

    /// `C:\Users\me\workspace\repo` (junction) vs `D:/workspace/repo` (git root):
    /// separators, drive case and `\\?\` spelling must not matter.
    #[cfg(windows)]
    #[test]
    fn windows_drive_alias_and_spelling_differences_match() {
        let config = InsightsConfig {
            project: Some(PathBuf::from("D:/workspace/sarvo-poos")),
            project_aliases: vec![PathBuf::from(r"C:\Users\shiva\workspace\sarvo-poos")],
            ..Default::default()
        };
        for path in [
            r"C:\Users\shiva\workspace\sarvo-poos",
            r"c:/users/shiva/Workspace/sarvo-poos/src",
            r"\\?\C:\Users\shiva\workspace\sarvo-poos\.worktrees\x",
            r"D:\workspace\sarvo-poos",
            "d:/Workspace/Sarvo-Poos/crates",
        ] {
            assert!(config.matches_project(Some(path)), "{path}");
        }
        for path in [
            r"C:\Users\shiva\workspace\sarvo-poos-other",
            r"D:\workspace\other",
        ] {
            assert!(!config.matches_project(Some(path)), "{path}");
        }
    }

    #[test]
    fn normalize_path_str_and_path_within_str_rules() {
        // Windows paths: forward/backslash, drive case, trailing sep, verbatim \\?\.
        assert_eq!(
            normalize_path_str(r"D:\workspace\sarvo-poos\"),
            "d:/workspace/sarvo-poos"
        );
        assert_eq!(
            normalize_path_str("d:/Workspace/Sarvo-Poos/"),
            "d:/workspace/sarvo-poos"
        );
        assert_eq!(
            normalize_path_str(r"\\?\D:\workspace\sarvo-poos\"),
            "d:/workspace/sarvo-poos"
        );
        assert_eq!(
            normalize_path_str(r"\\?\UNC\server\share\repo\"),
            "//server/share/repo"
        );
        assert_eq!(normalize_path_str(r"D:\"), "d:/");
        // Byte 8 inside a multi-byte char must not panic.
        assert_eq!(normalize_path_str(r"D:\日本\repo"), "d:/日本/repo");

        assert!(path_within_str(
            r"D:\workspace\sarvo-poos",
            "d:/workspace/sarvo-poos/"
        ));
        assert!(path_within_str(
            "D:/workspace/sarvo-poos/.worktrees/x",
            r"\\?\D:\workspace\sarvo-poos\"
        ));
        assert!(!path_within_str(
            r"D:\workspace\sarvo-poos-old",
            "D:/workspace/sarvo-poos"
        ));
        assert!(path_within_str(r"D:\workspace\sarvo-poos", r"D:\"));
        assert!(!path_within_str(r"C:\workspace\sarvo-poos", r"D:\"));

        // Non-Windows paths keep case sensitivity and component boundaries.
        assert_eq!(normalize_path_str("/w/my_proj/"), "/w/my_proj");
        assert_eq!(normalize_path_str("/w/MY_PROJ/"), "/w/MY_PROJ");
        assert!(path_within_str("/w/my_proj/sub", "/w/my_proj/"));
        assert!(!path_within_str("/w/MY_PROJ/sub", "/w/my_proj"));
        assert!(!path_within_str("/w/my_proj-old", "/w/my_proj"));
    }

    #[test]
    fn resolve_home_prefers_userprofile_when_home_unset() {
        let _lock = env_lock().lock().unwrap();
        let _home = EnvGuard::set("HOME", None);
        let _up = EnvGuard::set("USERPROFILE", Some(r"C:\Users\fixture"));
        assert_eq!(resolve_home(), PathBuf::from(r"C:\Users\fixture"));
    }

    #[test]
    fn default_ingest_sources_use_userprofile_when_home_unset() {
        let _lock = env_lock().lock().unwrap();
        let _home = EnvGuard::set("HOME", None);
        let _xdg = EnvGuard::set("XDG_DATA_HOME", None);
        let _oc_data = EnvGuard::set("OPENCODE_DATA_DIR", None);
        let _oc_dir = EnvGuard::set("OPENCODE_DIR", None);
        let _claude = EnvGuard::set("CLAUDE_PROJECTS_DIR", None);
        let _codex = EnvGuard::set("CODEX_SESSIONS_DIR", None);
        let _up = EnvGuard::set("USERPROFILE", Some(r"C:\Users\fixture"));
        let home = PathBuf::from(r"C:\Users\fixture");
        let sources = default_sources();
        // Join via PathBuf so Unix CI (mixed separators) matches production joins.
        assert_eq!(
            sources.get("claude_code"),
            Some(&home.join(".claude").join("projects"))
        );
        assert_eq!(
            sources.get("codex"),
            Some(&home.join(".codex").join("sessions"))
        );
        assert_eq!(
            sources.get("opencode"),
            Some(
                &home
                    .join(".local")
                    .join("share")
                    .join("opencode")
                    .join("opencode.db")
            )
        );
        assert_eq!(
            insights_db_path(),
            home.join(".local")
                .join("share")
                .join("agentflare")
                .join("insights")
                .join("observatory.db")
        );
    }

    #[test]
    fn resolve_home_skips_empty_home_for_userprofile() {
        let _lock = env_lock().lock().unwrap();
        let _home = EnvGuard::set("HOME", Some(""));
        let _up = EnvGuard::set("USERPROFILE", Some(r"C:\Users\fixture"));
        assert_eq!(resolve_home(), PathBuf::from(r"C:\Users\fixture"));
        assert_eq!(
            insights_db_path(),
            PathBuf::from(r"C:\Users\fixture")
                .join(".local")
                .join("share")
                .join("agentflare")
                .join("insights")
                .join("observatory.db")
        );
    }
}
