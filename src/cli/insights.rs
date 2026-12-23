use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser, Debug)]
pub struct InsightsArgs {
    #[command(subcommand)]
    pub command: Option<InsightsCommands>,
    /// Path to insights DB (default: ~/.local/share/agentflare/insights/observatory.db)
    #[arg(long)]
    pub db: Option<PathBuf>,
}

#[derive(Subcommand, Debug)]
pub enum InsightsCommands {
    /// Scan all agent sources and ingest into local DB
    Sync(SyncArgs),
    /// List sessions (recent first)
    List(ListArgs),
    /// Show one session with turns and tool calls
    Show(ShowArgs),
    /// Search sessions (FTS5 + trigram)
    Search(SearchArgs),
    /// Analytics: cost, tokens, heatmap
    Stats(StatsArgs),
    /// Export sessions (json/jsonl/html/deepeval/openai)
    Export(ExportArgs),
    /// Generate handoff doc to continue in another agent
    Handoff(HandoffArgs),
    /// Run local dashboard (127.0.0.1 only)
    Serve(ServeArgs),
    /// Watch sources and re-sync on change (live)
    Watch(WatchArgs),
    /// Check health of insights DB and sources (claude/codex/opencode/cursor)
    Doctor(DoctorArgs),
    /// Forensic detectors: repeats, failed-tool streaks, big outputs, cost, cache
    Forensics(ForensicsArgs),
    /// Discover recurring user requests as printed proposals (never writes files)
    Discover(DiscoverArgs),
    /// Review proposals: scan, accept, reject, snooze
    Reflect(super::insights_reflect::ReflectArgs),
}

#[derive(Parser, Debug)]
pub struct ForensicsArgs {
    #[arg(long, default_value = "7")]
    pub days: u32,
    /// Only sessions whose cwd/project path is under this path
    #[arg(long)]
    pub project: Option<String>,
    #[arg(long)]
    pub source: Option<String>,
    #[arg(long)]
    pub session: Option<String>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Parser, Debug)]
pub struct DiscoverArgs {
    #[arg(long, default_value = "30")]
    pub days: u32,
    /// Only sessions whose cwd/project path is under this path
    #[arg(long)]
    pub project: Option<String>,
    #[arg(long, default_value = "2")]
    pub min_sessions: usize,
    #[arg(long, default_value = "3")]
    pub min_count: usize,
    #[arg(long)]
    pub json: bool,
}

#[derive(Parser, Debug)]
pub struct SyncArgs {
    /// Build or refresh the local semantic search index for transcript turns.
    #[arg(long)]
    pub embed_turns: bool,
    /// Re-read unchanged session files to refresh previously omitted evidence.
    #[arg(long)]
    pub force: bool,
    #[arg(long, default_value = "0")]
    pub prune_days: u32,
}

#[cfg(test)]
mod evidence_tests {
    use super::*;

    #[test]
    fn export_rejects_unknown_formats() {
        assert!(InsightsArgs::try_parse_from(["insights", "export", "--format", "typo"]).is_err());
        for format in [
            "json",
            "jsonl",
            "html",
            "deepeval",
            "openai",
            "openai-evals",
        ] {
            assert!(
                InsightsArgs::try_parse_from(["insights", "export", "--format", format]).is_ok()
            );
        }
    }

    #[test]
    fn export_filters_sessions_and_turns_by_source() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("insights.db");
        let store = flare_insights::store::InsightsStore::open(&db).unwrap();
        for source in ["codex", "claude_code"] {
            let session = serde_json::from_value(serde_json::json!({
                "id": source, "source": source, "project": "test",
                "status": "completed", "updated_at": "2026-01-01T00:00:00Z",
                "tokens": {"input": 0, "output": 0, "cache_read": 0, "cache_write": 0, "reasoning": 0},
                "turn_count": 1, "tool_call_count": 0, "subagent_count": 0,
                "tags": [], "starred": false
            })).unwrap();
            store.upsert_session(&session).unwrap();
            let turn = flare_insights::model::Turn {
                id: format!("{source}-turn"),
                session_id: source.into(),
                seq: 1,
                user_text: None,
                assistant_text: Some(source.into()),
                started_at: None,
                ended_at: None,
                tokens: None,
                cost_usd: None,
            };
            store.upsert_turn(&turn).unwrap();
        }
        let output = dir.path().join("export.json");
        run_export(
            db,
            ExportArgs {
                format: "json".into(),
                source: Some("codex".into()),
                output: Some(output.clone()),
            },
        );
        let (sessions, turns): (
            Vec<flare_insights::model::Session>,
            Vec<flare_insights::model::Turn>,
        ) = serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "codex");
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].session_id, "codex");
    }

    #[test]
    fn agent_sync_uses_git_root() {
        let repo = tempfile::tempdir().unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["init", "--quiet"])
                .current_dir(repo.path())
                .status()
                .unwrap()
                .success()
        );
        let nested = repo.path().join("src");
        std::fs::create_dir(&nested).unwrap();
        assert_eq!(
            dunce::canonicalize(&crate::handoff::project_roots(&nested)[0]).unwrap(),
            dunce::canonicalize(repo.path()).unwrap()
        );
        let non_git = tempfile::tempdir().unwrap();
        assert_eq!(
            crate::handoff::project_roots(non_git.path())[0],
            non_git.path().to_path_buf()
        );
    }

    #[test]
    fn historical_tool_evidence_can_be_refreshed_without_editing_source_logs() {
        let cli = InsightsArgs::try_parse_from(["insights", "sync", "--force"]).unwrap();
        let Some(InsightsCommands::Sync(args)) = cli.command else {
            panic!("expected sync")
        };
        assert!(args.force);
    }
}

#[derive(Parser, Debug)]
pub struct ListArgs {
    #[arg(long, default_value = "20")]
    pub limit: usize,
    #[arg(long, default_value = "0")]
    pub offset: usize,
    #[arg(long)]
    pub source: Option<String>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Parser, Debug)]
pub struct ShowArgs {
    pub session_id: String,
    #[arg(long)]
    pub json: bool,
}

#[derive(Parser, Debug)]
pub struct SearchArgs {
    pub query: String,
    /// Return cited transcript turns for answering questions about past chats.
    #[arg(long)]
    pub evidence: bool,
    /// Maximum results (default 5 for evidence, 20 for session search).
    #[arg(long)]
    pub limit: Option<usize>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Parser, Debug)]
pub struct StatsArgs {
    #[arg(long)]
    pub json: bool,
}

#[derive(Parser, Debug)]
pub struct ExportArgs {
    #[arg(long, default_value = "json", value_parser = ["json", "jsonl", "html", "deepeval", "openai", "openai-evals"])]
    pub format: String,
    #[arg(long)]
    pub output: Option<PathBuf>,
    #[arg(long)]
    pub source: Option<String>,
}

#[derive(Parser, Debug)]
pub struct HandoffArgs {
    pub session_id: String,
    #[arg(long, default_value = "codex")]
    pub target: String,
    #[arg(long, default_value = "standard")]
    pub verbosity: String,
}

#[derive(Parser, Debug)]
pub struct ServeArgs {
    #[arg(long, default_value = "3456")]
    pub port: u16,
}

#[derive(Parser, Debug)]
pub struct WatchArgs {
    #[arg(long, default_value = "5")]
    pub interval_secs: u64,
}

#[derive(Parser, Debug)]
pub struct DoctorArgs {
    #[arg(long)]
    pub json: bool,
}

impl InsightsArgs {
    pub fn run(self) {
        let db_path = self.db.unwrap_or_else(crate::handoff::default_insights_db);
        let cmd = self.command.unwrap_or(InsightsCommands::List(ListArgs {
            limit: 20,
            offset: 0,
            source: None,
            json: false,
        }));
        match cmd {
            InsightsCommands::Sync(args) => run_sync(db_path, args),
            InsightsCommands::List(args) => run_list(db_path, args),
            InsightsCommands::Show(args) => run_show(db_path, args),
            InsightsCommands::Search(args) => run_search(db_path, args),
            InsightsCommands::Stats(args) => run_stats(db_path, args),
            InsightsCommands::Export(args) => run_export(db_path, args),
            InsightsCommands::Handoff(args) => run_handoff(db_path, args),
            InsightsCommands::Serve(args) => run_serve(db_path, args),
            InsightsCommands::Watch(args) => run_watch(db_path, args),
            InsightsCommands::Doctor(args) => run_doctor(db_path, args),
            InsightsCommands::Forensics(args) => run_forensics(db_path, args),
            InsightsCommands::Discover(args) => run_discover(db_path, args),
            InsightsCommands::Reflect(args) => args.run(db_path),
        }
    }
}

fn open_store(db: PathBuf) -> flare_insights::store::InsightsStore {
    flare_insights::store::InsightsStore::open(&db).unwrap_or_else(|e| {
        eprintln!("failed to open insights DB {}: {e}", db.display());
        std::process::exit(1);
    })
}

fn run_sync(db: PathBuf, args: SyncArgs) {
    use std::io::Write;

    let store = open_store(db.clone());
    let mut config = flare_insights::config::InsightsConfig::default();
    if flare_process::agent_name().is_some() {
        let cwd = std::env::current_dir().unwrap_or_else(|e| {
            crate::ui::error(&format!("cannot resolve sync project: {e}"));
            std::process::exit(1);
        });
        crate::handoff::scope_to_project(&mut config, &cwd);
        if let Some(project) = &config.project {
            eprintln!("syncing project {}", project.display());
        }
    }
    let mgr = flare_insights::ingest::IngestManager::new();
    let mut totals = flare_insights::store::IngestStats::default();
    let mut failed_sources = 0usize;
    let mut printed_progress = false;
    let empty_cursors = args
        .force
        .then(flare_insights::store::InsightsStore::open_in_memory)
        .transpose()
        .unwrap_or_else(|e| {
            crate::ui::error(&format!("cannot initialize forced sync: {e}"));
            std::process::exit(1);
        });
    let results = mgr.scan_all(
        &config,
        empty_cursors.as_ref().unwrap_or(&store),
        |source, done, total| {
            printed_progress = true;
            eprint!("\r  {source}: {done}/{total} files scanned\x1b[K");
            let _ = std::io::stderr().flush();
        },
    );
    if printed_progress {
        eprintln!();
    }
    for (source, res) in results {
        match res {
            // One transaction per source: cursors only advance when every row landed.
            Ok(bundle) => match store.commit_ingest(&config.cursor_source(&source), &bundle) {
                Ok(stats) => {
                    println!(
                        "{source}: {} sessions {} turns {} tools",
                        stats.sessions, stats.turns, stats.tool_calls
                    );
                    totals += stats;
                }
                Err(e) => {
                    eprintln!("{source}: error committing: {e}");
                    failed_sources += 1;
                }
            },
            Err(e) => {
                eprintln!("{source}: error {e}");
                failed_sources += 1;
            }
        }
    }
    println!(
        "synced {} sessions {} turns {} tools {} files {} subs -> {}",
        totals.sessions,
        totals.turns,
        totals.tool_calls,
        totals.file_events,
        totals.subagents,
        db.display()
    );
    if args.prune_days > 0 {
        let cutoff = chrono::Utc::now() - chrono::Duration::days(args.prune_days as i64);
        match store.prune_older_than(cutoff) {
            Ok(n) => println!("pruned {n} sessions older than {} days", args.prune_days),
            Err(e) => eprintln!("prune error: {e}"),
        }
    }
    if failed_sources > 0 {
        std::process::exit(1);
    }
    if args.embed_turns {
        let filters = flare_insights::store_query::SearchFilters {
            project_prefix: config.project.map(|p| p.to_string_lossy().into_owned()),
            project_aliases: config
                .project_aliases
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            ..Default::default()
        };
        match store.index_turn_evidence(
            &filters,
            |text| agentflare_store::chunk::chunk_markdown_with_range(text, 160..400),
            agentflare_store::fastembed::try_embed_batch,
        ) {
            Ok(n) => println!("indexed {n} transcript turns"),
            Err(e) => {
                eprintln!("cannot index transcript turns: {e}");
                std::process::exit(1);
            }
        }
    }
}

fn run_list(db: PathBuf, args: ListArgs) {
    let store = open_store(db);
    let sessions = store
        .list_sessions_filtered(args.source.as_deref(), None, args.limit, args.offset)
        .unwrap_or_default();
    if args.json {
        println!("{}", serde_json::to_string_pretty(&sessions).unwrap());
    } else {
        for s in sessions {
            let cost = s
                .cost
                .as_ref()
                .map(|c| format!("${:.2}", c.total_usd))
                .unwrap_or_else(|| "-".into());
            println!(
                "{:<36} {:<12} {:<16} {:>4} turns {:>4} tools {} {}",
                s.id,
                s.source.as_str(),
                s.project,
                s.turn_count,
                s.tool_call_count,
                cost,
                s.updated_at.format("%Y-%m-%d %H:%M")
            );
        }
    }
}

fn run_show(db: PathBuf, args: ShowArgs) {
    let store = open_store(db);
    match store.get_session(&args.session_id) {
        Ok(Some(s)) => {
            if args.json {
                let turns = store.get_turns(&s.id).unwrap_or_default();
                let tools = store.get_tool_calls(&s.id).unwrap_or_default();
                let files = store.get_file_events(&s.id).unwrap_or_default();
                let subs = store.get_subagents(&s.id).unwrap_or_default();
                let bundle = serde_json::json!({"session": s, "turns": turns, "tool_calls": tools, "file_events": files, "subagents": subs});
                println!("{}", serde_json::to_string_pretty(&bundle).unwrap());
            } else {
                println!("{} [{}] {}", s.id, s.source.as_str(), s.project);
                println!(
                    "model: {} status: {:?} updated: {}",
                    s.model.as_deref().unwrap_or("-"),
                    s.status,
                    s.updated_at
                );
                println!(
                    "tokens: in={} out={} cache_read={} cache_write={} total={}",
                    s.tokens.input,
                    s.tokens.output,
                    s.tokens.cache_read,
                    s.tokens.cache_write,
                    s.tokens.total()
                );
                if let Some(c) = s.cost {
                    println!("cost: ${:.4}", c.total_usd);
                }
                println!(
                    "turns: {} tools: {} subagents: {}",
                    s.turn_count, s.tool_call_count, s.subagent_count
                );
                if let Some(t) = s.title.clone() {
                    println!("title: {t}");
                }
                // DRY: replay timeline for opencode/claude
                let turns = store.get_turns(&s.id).unwrap_or_default();
                let tools = store.get_tool_calls(&s.id).unwrap_or_default();
                let files = store.get_file_events(&s.id).unwrap_or_default();
                let replay = flare_insights::replay::SessionReplay::from_parts(
                    s.id.clone(),
                    turns.clone(),
                    tools.clone(),
                    files.clone(),
                );
                println!("--- replay timeline (first 10) ---");
                for ev in replay.timeline().iter().take(10) {
                    println!(
                        "  [{}] {}: {}",
                        ev.seq,
                        ev.kind,
                        ev.detail.chars().take(100).collect::<String>()
                    );
                }
                for t in turns.iter().take(3) {
                    println!(
                        "  turn {}: {}",
                        t.seq,
                        t.user_text
                            .as_deref()
                            .or(t.assistant_text.as_deref())
                            .unwrap_or("-")
                            .chars()
                            .take(120)
                            .collect::<String>()
                    );
                }
                for tc in tools.iter().take(5) {
                    println!("  tool {}: {}", tc.name, tc.id);
                }
                for fe in files.iter().take(5) {
                    println!("  file {}: {}", fe.kind, fe.path);
                }
            }
        }
        Ok(None) => {
            eprintln!("session not found: {}", args.session_id);
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}

fn run_search(db: PathBuf, args: SearchArgs) {
    let store = open_store(db);
    if args.evidence {
        match store.evidence_search(
            &args.query,
            &flare_insights::store_query::SearchFilters {
                limit: args.limit.unwrap_or(5),
                ..Default::default()
            },
            agentflare_store::fastembed::try_embed,
        ) {
            Ok(mut hits) => {
                for hit in &mut hits {
                    for text in [hit.user_text.as_mut(), hit.assistant_text.as_mut()]
                        .into_iter()
                        .flatten()
                    {
                        *text = crate::mcp_server::secret_scan::redact(text);
                    }
                }
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&hits).unwrap());
                    return;
                }
                for hit in hits {
                    println!(
                        "{}:{}  {}",
                        hit.transcript_id,
                        hit.turn_seq,
                        hit.timestamp.unwrap_or_default()
                    );
                    if let Some(text) = hit.user_text {
                        println!("User: {text}");
                    }
                    if let Some(text) = hit.assistant_text {
                        println!("Assistant: {text}");
                    }
                    if hit.truncated {
                        println!("[Turn truncated; open the session for the full turn]");
                    }
                }
            }
            Err(e) => {
                eprintln!("turn evidence search failed: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    let opts = flare_insights::search::SearchOptions {
        query: args.query.clone(),
        source: None,
        project: None,
        limit: args.limit.unwrap_or(20),
        offset: 0,
        include_files: true,
        include_tools: true,
        ..Default::default()
    };
    let res = flare_insights::search::search(&store, &opts).unwrap_or_default();
    if args.json {
        println!("{}", serde_json::to_string_pretty(&res).unwrap());
    } else {
        for hit in res {
            let s = &hit.session;
            println!(
                "{:<36} {:<12} seq={:<4} {} {} | {}",
                s.id,
                s.source.as_str(),
                hit.turn_seq,
                s.project,
                s.title.as_deref().unwrap_or(""),
                one_line(&hit.snippet)
            )
        }
    }
}

/// Collapse every whitespace run (newlines, tabs) so a hit prints on one line.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod search_line_tests {
    use super::one_line;

    #[test]
    fn search_hit_prints_on_one_line() {
        let out = one_line("a\nb\r\nc\td\n\n  e\r");
        assert_eq!(out, "a b c d e");
        assert!(!out.contains(['\n', '\r', '\t']));
    }
}

fn run_stats(db: PathBuf, args: StatsArgs) {
    let store = open_store(db);
    let analytics = match store.stats_window(&Default::default()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("stats failed: {e}");
            std::process::exit(1);
        }
    };
    if args.json {
        println!("{}", serde_json::to_string_pretty(&analytics).unwrap());
    } else {
        let pct = |v: Option<f64>| v.map_or("n/a".to_string(), |v| format!("{:.1}%", v * 100.0));
        println!(
            "sessions: {} tokens: {} cost: ${:.2} cache_read_share: {} cache_prompt_efficiency: {} (unpriced: {}, sessions missing turn timestamps: {})",
            analytics.total_sessions,
            analytics.total_tokens,
            analytics.total_cost_usd,
            pct(analytics.cache_read_share),
            pct(analytics.cache_prompt_efficiency),
            analytics.coverage.unpriced_sessions,
            analytics.coverage.sessions_missing_turn_timestamps,
        );
        println!("by_source: {:?}", analytics.by_source);
        println!("by_project: {:?}", analytics.by_project);
        fn top<V: Copy + Ord>(m: &std::collections::HashMap<String, V>) -> Vec<(&String, V)> {
            let mut v: Vec<_> = m.iter().map(|(k, v)| (k, *v)).collect();
            v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
            v.truncate(5);
            v
        }
        println!("top_tools: {:?}", top(&analytics.tool_freq));
        println!("top_files: {:?}", top(&analytics.file_freq));
        for b in &analytics.by_day_updated {
            println!("{}: {} sessions ${:.2}", b.date, b.sessions, b.cost_usd);
        }
    }
}

fn run_export(db: PathBuf, args: ExportArgs) {
    let store = open_store(db);
    let sessions = store
        .list_sessions_filtered(args.source.as_deref(), None, 10000, 0)
        .unwrap_or_default();
    let turns: Vec<flare_insights::model::Turn> = sessions
        .iter()
        .flat_map(|s| store.get_turns(&s.id).unwrap_or_default())
        .collect();
    let fmt = match args.format.as_str() {
        "jsonl" => flare_insights::export::ExportFormat::Jsonl,
        "html" => flare_insights::export::ExportFormat::Html,
        "deepeval" => flare_insights::export::ExportFormat::Deepeval,
        "openai" | "openai-evals" => flare_insights::export::ExportFormat::OpenAiEvals,
        "json" => flare_insights::export::ExportFormat::Json,
        _ => {
            eprintln!("unsupported export format: {}", args.format);
            std::process::exit(1);
        }
    };
    let out = flare_insights::export::export_sessions(&sessions, &turns, fmt);
    if let Some(path) = args.output {
        std::fs::write(&path, out).unwrap();
        println!("exported to {}", path.display());
    } else {
        println!("{out}");
    }
}

fn run_handoff(db: PathBuf, args: HandoffArgs) {
    let store = open_store(db);
    let Some(session) = store.get_session(&args.session_id).unwrap_or(None) else {
        eprintln!("session not found");
        std::process::exit(1);
    };
    let turns = store.get_turns(&session.id).unwrap_or_default();
    let verbosity = match args.verbosity.as_str() {
        "minimal" => flare_insights::handoff::Verbosity::Minimal,
        "verbose" => flare_insights::handoff::Verbosity::Verbose,
        "full" => flare_insights::handoff::Verbosity::Full,
        _ => flare_insights::handoff::Verbosity::Standard,
    };
    let doc = flare_insights::handoff::handoff_doc(&session, &turns, &args.target, verbosity);
    println!("{doc}");
}

fn run_watch(db: PathBuf, args: WatchArgs) {
    use flare_insights::config::InsightsConfig;
    use flare_insights::ingest::watcher::InsightsWatcher;
    println!(
        "watching sources every {}s (ctrl-c to stop)",
        args.interval_secs
    );
    let config = InsightsConfig::default();
    let store = open_store(db.clone());
    // initial sync
    let (s, t, tools) = InsightsWatcher::rescan_and_store(&config, &store);
    println!("initial: {s} sessions {t} turns {tools} tools");
    // spawn watcher - clone config for closure
    let db_clone = db.clone();
    let config_clone = config.clone();
    let _ = InsightsWatcher::from_config(&config).spawn(move |ev| {
        println!("change: {:?} -> resync", ev);
        if let Ok(store) = flare_insights::store::InsightsStore::open(&db_clone) {
            let (s, t, tools) = InsightsWatcher::rescan_and_store(&config_clone, &store);
            println!("resynced: {s} sessions {t} turns {tools} tools");
        }
    });
    // keep alive + poll fallback
    loop {
        std::thread::sleep(std::time::Duration::from_secs(args.interval_secs));
        let store = open_store(db.clone());
        let (s, t, _tools) = InsightsWatcher::rescan_and_store(&config, &store);
        if s > 0 {
            println!("tick: {s} sessions {t} turns");
        }
    }
}

fn run_serve(db: PathBuf, args: ServeArgs) {
    println!("flare-insights serve on 127.0.0.1:{} (API + WS)", args.port);
    println!(
        "endpoints: GET /api/health  GET /api/sessions  GET /api/sessions/:id  GET /api/search?q=  GET /api/stats"
    );
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        if let Err(e) = flare_insights::api::serve(db, args.port).await {
            eprintln!("serve error: {e}");
            std::process::exit(1);
        }
    });
}

fn run_doctor(db: PathBuf, args: DoctorArgs) {
    let config = flare_insights::config::InsightsConfig::default();
    let db_ok = flare_insights::store::InsightsStore::open(&db).is_ok();
    // Doctor documents ingest-capable sources; omit reserved path stubs
    // (gemini/copilot) that have no ingest adapter yet.
    let mut sources: Vec<(String, bool)> = config
        .sources
        .iter()
        .filter(|(name, _)| {
            matches!(
                name.as_str(),
                "claude_code" | "codex" | "opencode" | "cursor"
            )
        })
        .map(|(name, path)| (name.clone(), path.exists()))
        .collect();
    sources.sort_by(|a, b| a.0.cmp(&b.0));

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "db_path": db.display().to_string(),
                "db_ok": db_ok,
                "capabilities": flare_insights::capability::capabilities(),
                "sources": sources.iter().map(|(name, present)| serde_json::json!({
                    "name": name,
                    "present": present,
                })).collect::<Vec<_>>(),
            }))
            .unwrap()
        );
    } else {
        println!(
            "db: {} ({})",
            db.display(),
            if db_ok { "ok" } else { "failed to open" }
        );
        for (name, present) in &sources {
            println!(
                "source {name}: {}",
                if *present { "found" } else { "missing" }
            );
        }
    }
}

fn run_forensics(db: PathBuf, args: ForensicsArgs) {
    let store = open_store(db);
    let opts = flare_insights::forensics::ForensicsOptions {
        days: args.days,
        project_prefix: args.project,
        source: args.source,
        session_id: args.session,
        ..Default::default()
    };
    let report = flare_insights::forensics::compute(&store, &opts, chrono::Utc::now())
        .unwrap_or_else(|e| {
            eprintln!("forensics failed: {e}");
            std::process::exit(1);
        });
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
        return;
    }
    println!(
        "forensics: last {} days, {} sessions ({} unpriced)",
        args.days, report.coverage.sessions_in_window, report.coverage.unpriced_sessions
    );
    for f in &report.body {
        match (&f.value, &f.unavailable_reason) {
            (_, Some(why)) => println!("{}: unavailable ({why})", f.id),
            (Some(v), None) => println!("{}: {}", f.id, v),
            (None, None) => println!("{}: -", f.id),
        }
    }
}

fn run_discover(db: PathBuf, args: DiscoverArgs) {
    let store = open_store(db);
    let opts = flare_insights::discover::DiscoverOptions {
        days: args.days,
        project_prefix: args.project,
        min_sessions: args.min_sessions,
        min_count: args.min_count,
        jaccard_threshold: flare_insights::discover::DEFAULT_JACCARD_THRESHOLD,
        ..Default::default()
    };
    let report =
        flare_insights::discover::mine(&store, &opts, chrono::Utc::now()).unwrap_or_else(|e| {
            eprintln!("discover failed: {e}");
            std::process::exit(1);
        });
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
        return;
    }
    println!(
        "discover: last {} days, {} proposals ({} eligible sessions)",
        args.days,
        report.body.len(),
        report.coverage.eligible_sessions
    );
    for p in &report.body {
        println!(
            "[{:?}] sessions={} occurrences={} â€” {}",
            p.destination, p.distinct_sessions, p.occurrences, p.draft
        );
        println!("  rationale: {}", p.rationale);
    }
}

#[cfg(test)]
mod forensics_args_tests {
    use super::*;

    #[test]
    fn forensics_flags_parse_with_defaults() {
        let a = InsightsArgs::try_parse_from(["insights", "forensics"]).unwrap();
        let Some(InsightsCommands::Forensics(f)) = a.command else {
            panic!("expected forensics")
        };
        assert_eq!((f.days, f.json, f.project.is_none()), (7, false, true));
        let a = InsightsArgs::try_parse_from([
            "insights",
            "forensics",
            "--days",
            "3",
            "--project",
            "/p",
            "--source",
            "codex",
            "--session",
            "s1",
            "--json",
        ])
        .unwrap();
        let Some(InsightsCommands::Forensics(f)) = a.command else {
            panic!("expected forensics")
        };
        assert_eq!(f.days, 3);
        assert_eq!(f.project.as_deref(), Some("/p"));
        assert_eq!(f.source.as_deref(), Some("codex"));
        assert_eq!(f.session.as_deref(), Some("s1"));
        assert!(f.json);
    }
}

#[cfg(test)]
mod discover_args_tests {
    use super::*;

    #[test]
    fn discover_flags_parse_with_defaults() {
        let a = InsightsArgs::try_parse_from(["insights", "discover"]).unwrap();
        let Some(InsightsCommands::Discover(d)) = a.command else {
            panic!("expected discover")
        };
        assert_eq!(
            (
                d.days,
                d.min_sessions,
                d.min_count,
                d.json,
                d.project.is_none()
            ),
            (30, 2, 3, false, true)
        );
        let a = InsightsArgs::try_parse_from([
            "insights",
            "discover",
            "--days",
            "14",
            "--project",
            "/p",
            "--min-sessions",
            "4",
            "--min-count",
            "5",
            "--json",
        ])
        .unwrap();
        let Some(InsightsCommands::Discover(d)) = a.command else {
            panic!("expected discover")
        };
        assert_eq!(d.days, 14);
        assert_eq!(d.project.as_deref(), Some("/p"));
        assert_eq!(d.min_sessions, 4);
        assert_eq!(d.min_count, 5);
        assert!(d.json);
    }
}
