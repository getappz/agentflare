// `agentflare hook session-start --agent X` / `agentflare hook prompt-submit --agent X`
// The runtime handlers — invoked by whatever `agentflare init` (or, for
// Codex, the plugin manifest) wired into the target agent's hook config.
// No install/consent logic lives here: `init` is the explicit, one-shot
// consent; these just reinforce rules and report drift each session/turn.
use crate::{components::get_components, memory_nudge, state};
use serde_json::json;
use std::io::Read;
use std::time::Duration;

const STDIN_TIMEOUT_MS: u64 = 1000;
const SESSION_START_STDIN_TIMEOUT_MS: u64 = 300;

// Brand palette — same codes as `banner::colorize` (magenta wordmark, cyan
// dividers) so hook output matches the CLI. Gated on `NO_COLOR` only, not
// `interactive()`: hook stdout is always a pipe back to the host agent, never
// the real terminal, so a TTY check here would just disable color outright.
const BRAND: &str = "\x1b[1;35m";
const HEADING: &str = "\x1b[2;36m";
const RESET: &str = "\x1b[0m";

fn colorize(code: &str, s: &str) -> String {
    if std::env::var_os("NO_COLOR").is_some() {
        s.to_string()
    } else {
        format!("{code}{s}{RESET}")
    }
}

fn read_stdin_timeout(ms: u64) -> Option<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut input = String::new();
        let _ = std::io::stdin().read_to_string(&mut input);
        let _ = tx.send(input);
    });
    rx.recv_timeout(Duration::from_millis(ms)).ok()
}

pub(crate) fn read_stdin_or_skip(label: &str) -> Option<String> {
    match read_stdin_timeout(STDIN_TIMEOUT_MS) {
        Some(s) if !s.is_empty() => Some(s),
        _ => {
            eprintln!("[agentflare] {label}: stdin timeout or empty — skipping");
            None
        }
    }
}

pub fn session_start(agent: &str) {
    let mut msg = session_start_message(agent);
    // Registers this session for inter-agent messaging (pid, name, cwd) and
    // picks up anything already waiting for it (a resumed session). Short
    // stdin wait: hosts that pass no JSON here shouldn't stall startup.
    let session = crate::hook_messages::parse_session(
        &read_stdin_timeout(SESSION_START_STDIN_TIMEOUT_MS).unwrap_or_default(),
    );
    let pending = crate::hook_messages::sync(
        agent,
        &session,
        true,
        crate::hook_messages::Delivery::TurnStart,
        crate::hook_messages::MailSurface::SessionStart,
    );
    let context = if pending.is_empty() {
        msg.clone()
    } else {
        format!("{msg}\n\n{}", crate::messages::format_delivery(&pending))
    };
    // A session joining a team catches up on what the team said before it
    // arrived -- marked as history, not new mail.
    let context = match crate::hook_messages::team_replay_block() {
        Some(replay) => format!("{context}\n\n{replay}"),
        None => context,
    };
    if !pending.is_empty() {
        msg.push_str(&format!(
            "\nagentflare: {} agent message(s) delivered",
            pending.len()
        ));
    }

    // Flush any vents buffered since the last turn/session (best-effort;
    // never blocks the hook or surfaces errors to the agent). Always report
    // the outcome to stderr — including "0 filed" and a caught panic — so a
    // dead capture pipeline isn't indistinguishable from an idle one.
    match std::panic::catch_unwind(crate::vent::consolidate::consolidate) {
        Ok(r) => eprintln!(
            "[agentflare] vent: consolidate ran, {} item(s) filed",
            r.items_created.len()
        ),
        Err(_) => eprintln!("[agentflare] vent: consolidate panicked — skipping this turn"),
    }

    // Claude/Codex: `systemMessage` is user-visible; nested
    // `additionalContext` reaches the model. Cursor: flat
    // `additional_context` only (no systemMessage / hookSpecificOutput).
    // Antigravity: `injectSteps` with `systemMessage`.
    if agent == "cursor" || agent == "antigravity" {
        let out = crate::hook_messages::context_output(agent, "SessionStart", &context);
        println!("{out}");
    } else {
        let out = json!({
            "systemMessage": msg,
            "hookSpecificOutput": {
                "hookEventName": "SessionStart",
                "additionalContext": context,
            }
        });
        println!("{out}");
    }
}

fn session_start_message(agent: &str) -> String {
    briefing_text(agent, None, None)
}

/// Pure session briefing builder shared by the SessionStart hook and the
/// `autopilot` MCP tool. `cwd` adds the active item claim for that worktree;
/// `recall` is a pre-fetched memory excerpt appended verbatim.
pub(crate) fn briefing_text(
    agent: &str,
    cwd: Option<&std::path::Path>,
    recall: Option<&str>,
) -> String {
    briefing_text_in(
        agent,
        cwd,
        recall,
        &crate::paths::agentflare_dir().join("backend.db"),
    )
}

pub(crate) fn briefing_text_in(
    agent: &str,
    cwd: Option<&std::path::Path>,
    recall: Option<&str>,
    db_path: &std::path::Path,
) -> String {
    let components = get_components(agent);
    let is_active = |id: &str| components.iter().any(|c| c.id == id && (c.check)());
    let mut lines = vec![];
    let mut pending = vec![];

    for c in &components {
        if (c.check)() {
            continue;
        }
        if c.needs_consent {
            pending.push(&c.describe);
        } else {
            lines.push((c.apply)());
        }
    }

    if !pending.is_empty() {
        lines.push(String::new());
        lines.push(colorize(
            HEADING,
            &format!("agentflare: setup needed — run `agentflare init --agent {agent}`:"),
        ));
        for d in pending {
            lines.push(format!("  - {d}"));
        }
    }

    let rule_bodies = crate::coaching::untriggered_rule_bodies();
    if !rule_bodies.is_empty() {
        lines.push(String::new());
        lines.push(colorize(HEADING, "Coaching rules:"));
        for body in rule_bodies {
            lines.push(format!("  - {body}"));
        }
    }

    // Pending item queue: items assigned to this agent that are still open.
    // Resolves the SAME project this repo's other agentflare features
    // (item/artifact/comment, ...) auto-link to -- NOT just "whichever
    // project happens to be oldest in backend.db", which is a single
    // shared database across every repo agentflare has ever touched on
    // this machine.
    if db_path.exists()
        && let Ok(conn) = agentflare_backend::db::open_db(db_path)
        && let Some(pid) = crate::mcp_server::AgentflareMcp::default()
            .resolve_project(&conn)
            .ok()
            .map(|p| p.id)
        && let Ok(items) = agentflare_backend::item::list_by_assignee_agent(&conn, &pid, agent)
        && !items.is_empty()
    {
        lines.push(String::new());
        lines.push(colorize(
            HEADING,
            &format!(
                "Pending items assigned to you ({agent}, {} open):",
                items.len()
            ),
        ));
        const MAX_SHOWN: usize = 10;
        for item in items.iter().take(MAX_SHOWN) {
            lines.push(format!("  #{} {}", item.sequence_id, item.name));
        }
        if items.len() > MAX_SHOWN {
            lines.push(format!("  ... and {} more", items.len() - MAX_SHOWN));
        }
    }

    if let Some(cwd) = cwd
        && db_path.exists()
        && let Ok(conn) = agentflare_backend::db::open_db(db_path)
        && let Some(line) = crate::hook_claim_guard::active_claim_line(&conn, cwd)
    {
        lines.push(String::new());
        lines.push(colorize(HEADING, "Active claim for this worktree:"));
        lines.push(format!("  {line}"));
    }

    if let Some(recall) = recall.filter(|r| !r.trim().is_empty()) {
        lines.push(String::new());
        lines.push(colorize(HEADING, "Memory recall:"));
        lines.push(recall.trim().to_string());
    }

    // Skill preload: detect project context and surface relevant skills.
    let project_queries = crate::skill_detect::session_context_queries();
    if !project_queries.is_empty() {
        let db_path = crate::paths::skills_db_path();
        if db_path.exists()
            && let Ok(mut registry) = skill_registry::Registry::open_default(&db_path)
        {
            let _ = registry.ensure_fresh(crate::components::detected_skill_agents);
            for q in &project_queries {
                if let Ok(hits) = registry.search(q, 2, skill_registry::MatchMode::Any)
                    && !hits.is_empty()
                {
                    let names: Vec<_> = hits.iter().map(|h| h.name.as_str()).collect();
                    lines.push(format!("  {} skills: {}", q, names.join(", ")));
                }
            }
        }
    }

    // Proactive skill suggestions (active/quiet levels)
    if let Some(advice) = crate::skill_proactive::proactive_suggestions() {
        lines.push(String::new());
        lines.push(colorize(HEADING, "Skill advisory:"));
        for line in advice.lines() {
            lines.push(line.to_string());
        }
    }

    // Closing status line: names only the tools this session can actually
    // reach — each tag is gated on the matching component's own `check()` so
    // it never claims a feature that isn't wired up. (Previously this was a
    // static line claiming lean-ctx/Exa/MCP tools were active regardless of
    // whether `agentflare init` had ever registered them.)
    let mut tags = vec![];
    if is_active("leanctx") {
        tags.push("lean-ctx ctx_* tools");
    }
    if is_active("rules") {
        tags.push("Exa search, clean commits");
    }
    if is_active("agentflare-mcp") {
        tags.push("skill_search/skill_load + memory_* MCP tools");
    }
    lines.push(String::new());
    lines.push(if tags.is_empty() {
        format!(
            "{} — nothing active yet, see setup above.",
            colorize(BRAND, "agentflare")
        )
    } else {
        format!(
            "{} active — {}. /agentflare off to disable.",
            colorize(BRAND, "agentflare"),
            tags.join("; ")
        )
    });

    lines.join("\n")
}

/// The prompt text exactly as typed (case preserved).
fn extract_prompt_raw(input: &str) -> String {
    serde_json::from_str::<serde_json::Value>(input)
        .ok()
        .and_then(|v| {
            v.get("prompt")
                .or_else(|| v.get("text"))
                .or_else(|| v.get("message"))
                .or_else(|| v.get("lastUserInput"))
                .and_then(|p| p.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default()
}

struct PreToolUseInput {
    session_id: String,
    tool_name: String,
    tool_input: Option<serde_json::Value>,
    delay_seconds: Option<u64>,
}

pub(crate) fn parse_antigravity_tool_call(
    tc: &serde_json::Value,
) -> Option<(String, Option<serde_json::Value>)> {
    let raw_name = tc.get("name").and_then(|n| n.as_str())?;
    let name = match raw_name {
        "write_to_file" | "write_file" => "Write".to_string(),
        "replace_file_content" | "multi_replace_file_content" | "edit_file" => "Edit".to_string(),
        other => other.to_string(),
    };
    let mut input = tc.get("args").cloned();
    if let Some(obj) = input.as_mut().and_then(|v| v.as_object_mut())
        && !obj.contains_key("file_path")
        && let Some(target) = obj
            .get("TargetFile")
            .or_else(|| obj.get("Path"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
    {
        obj.insert("file_path".to_string(), serde_json::Value::String(target));
    }
    Some((name, input))
}

fn parse_pre_tool_use(input: &str) -> Option<PreToolUseInput> {
    let v: serde_json::Value = serde_json::from_str(input).ok()?;
    let session_id = v
        .get("session_id")
        .or_else(|| v.get("conversation_id"))
        .or_else(|| v.get("conversationId"))
        .and_then(|s| s.as_str())?
        .to_string();
    let (raw_tool_name, raw_tool_input) = if let Some(tc) = v.get("toolCall") {
        parse_antigravity_tool_call(tc)?
    } else {
        let name = v.get("tool_name")?.as_str()?.to_string();
        let input = v.get("tool_input").cloned();
        (name, input)
    };
    // Unwrap flare-gateway `action="execute"` calls to the real tool they
    // forward -- every classifier downstream (branch guard, completion
    // gate) needs to see the actual tool/args, not the gateway envelope
    // (item #559).
    let (tool_name, tool_input) =
        crate::hook_redirect::unwrap_gateway_call(&raw_tool_name, raw_tool_input.as_ref());
    let delay_seconds = tool_input
        .as_ref()
        .and_then(|ti| ti.get("delaySeconds"))
        .and_then(|d| d.as_u64());
    Some(PreToolUseInput {
        session_id,
        tool_name,
        tool_input,
        delay_seconds,
    })
}

struct PostToolFailureInput {
    tool_name: String,
    failure_text: String,
    is_interrupt: bool,
}

/// Extracts the tool name and a best-effort failure-text field from a
/// PostToolUseFailure stdin payload. Live-verified (2026-07-29, real Claude
/// Code session): the failure text is carried in "error". Cursor's
/// `postToolUseFailure` stdin uses `error_message` instead. "tool_response"
/// and "reason" remain defensive fallbacks when the primary keys are absent.
fn parse_post_tool_failure(input: &str) -> Option<PostToolFailureInput> {
    let v: serde_json::Value = serde_json::from_str(input).ok()?;
    let tool_name = v.get("tool_name")?.as_str()?.to_string();
    let failure_text = ["error", "error_message", "tool_response", "reason"]
        .iter()
        .find_map(|key| v.get(key))
        .map(|val| {
            val.as_str()
                .map(str::to_string)
                .unwrap_or_else(|| val.to_string())
        })
        .unwrap_or_default();
    let is_interrupt = v
        .get("is_interrupt")
        .and_then(|b| b.as_bool())
        .unwrap_or(false);
    Some(PostToolFailureInput {
        tool_name,
        failure_text,
        is_interrupt,
    })
}

fn build_failure_message(tool_name: &str, failure_text: &str) -> String {
    format!("{tool_name} failed: {failure_text}")
}

/// The PostToolUseFailure JSON decision: unlike PreToolUse, this event has
/// nothing left to permission-decide (the tool already ran and failed), so
/// its only event-specific output field is `additionalContext` -- NOT
/// `permissionDecision`/`permissionDecisionReason`, which the hooks
/// reference assigns exclusively to PreToolUse.
fn build_failure_decision(message: &str, severity: &str, event: &str) -> serde_json::Value {
    json!({
        "hookSpecificOutput": {
            "hookEventName": event,
            "additionalContext": format!(
                "Possible friction: {message}. If this is genuine friction (not an ordinary expected failure), call mcp__flare__vent with a concise, specific message and severity={severity}."
            ),
        }
    })
}

/// PostToolUseFailure command hook: classifies the failure with
/// vent::classify::classify() directly (no model call -- see the module
/// doc comment on parse_post_tool_failure for why this is a net
/// simplification, not a downgrade), gates on nudge_pace so a repeat of
/// the same topic within DEFAULT_COOLDOWN doesn't re-nudge, and only then
/// emits a context nudge pointing at mcp__flare__vent.
pub fn post_tool_failure(agent: &str) {
    let Some(input) = read_stdin_or_skip("PostToolUseFailure") else {
        return;
    };
    let Some(parsed) = parse_post_tool_failure(&input) else {
        return;
    };
    let out = failure_nudge(
        agent,
        &parsed.tool_name,
        &parsed.failure_text,
        parsed.is_interrupt,
    );
    if let Some(out) = memory_nudge::with_failure_recall(agent, &input, &parsed.failure_text, out) {
        println!("{out}");
    }
}

/// Shared by Claude's failure event and Codex's failed `PostToolUse` result.
pub(crate) fn failure_nudge(
    agent: &str,
    tool_name: &str,
    failure_text: &str,
    is_interrupt: bool,
) -> Option<serde_json::Value> {
    // A user-initiated interrupt must not burn the cooldown for a real failure.
    if is_interrupt {
        return None;
    }
    let message = build_failure_message(tool_name, failure_text);
    let topic_key = crate::vent::classify::topic_key(&message);
    let severity = if crate::vent::classify::origin(&message) == "agentflare-core" {
        "high"
    } else {
        "medium"
    };
    let seen_count = crate::vent::capture::recent_count_for_topic(&topic_key);

    if !crate::vent::classify::classify(severity, seen_count, &message) {
        return None;
    }

    // Scoped by agent (item #220) so two agents/hosts sharing a topic don't
    // share a cooldown -- one agent's nudge must not silently suppress the
    // other's.
    let pace_key = format!("vent-nudge:{agent}:{topic_key}");
    if !crate::nudge_pace::should_fire(&pace_key, crate::nudge_pace::DEFAULT_COOLDOWN) {
        return None;
    }
    crate::nudge_pace::mark_fired(&pace_key);
    Some(build_failure_decision(
        &message,
        severity,
        if agent == "codex" {
            "PostToolUse"
        } else {
            "PostToolUseFailure"
        },
    ))
}

// PostToolUse (success) command hook lives in `hook_completion_gate` (item
// #169) -- split out to stay under this file's LOC gate.
pub use crate::hook_completion_gate::post_tool_use;

/// Resolves an `item done`/`check_merge` call's target item to its
/// `metadata.task_type`, for the systematic-debugging completion gate (item
/// #203) -- `None` for any other tool call, action, or lookup failure (bad
/// id, missing DB, item not found, unparseable metadata). Same "unknown, not
/// failed" fail-open convention used throughout this file: a lookup failure
/// must never add a diagnosis requirement that wasn't already there. This is
/// a synchronous local SQLite read, precedented by `session_start_message`'s
/// own unconditional `agentflare_backend::db::open_db` call above -- no
/// timeout wrapper needed.
pub(crate) fn resolve_item_task_type(
    tool_name: &str,
    tool_input: Option<&serde_json::Value>,
) -> Option<String> {
    if tool_name != crate::hook_redirect::ITEM_TOOL_NAME && tool_name != "item" {
        return None;
    }
    let action = tool_input?.get("action")?.as_str()?;
    if !crate::hook_redirect::GATED_ITEM_ACTIONS.contains(&action) {
        return None;
    }
    let id_or_seq = tool_input?.get("id")?.as_str()?;
    let db_path = crate::paths::agentflare_dir().join("backend.db");
    if !db_path.exists() {
        return None;
    }
    let conn = agentflare_backend::db::open_db(&db_path).ok()?;
    let item_id = agentflare_backend::item::resolve_id(&conn, None, id_or_seq).ok()?;
    let item = agentflare_backend::item::get(&conn, &item_id).ok()?;
    let metadata: serde_json::Value = serde_json::from_str(&item.metadata).ok()?;
    metadata
        .get("task_type")
        .and_then(serde_json::Value::as_str)
        .map(String::from)
}

pub(crate) fn shell_command_from_tool_input(
    tool_input: Option<&serde_json::Value>,
) -> Option<String> {
    tool_input.and_then(|ti| {
        ti.get("command")
            .or_else(|| ti.get("cmd"))
            .or_else(|| ti.get("script"))
            .or_else(|| ti.get("CommandLine"))
            .and_then(|v| v.as_str())
            .map(String::from)
    })
}

pub(crate) fn is_verification_shell_tool(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "Bash" | "bash" | "PowerShell" | "powershell" | "shell" | "run_command"
    ) || tool_name.ends_with("__ctx_shell")
}

fn format_pre_tool_decision(agent: &str, decision: serde_json::Value) -> serde_json::Value {
    if agent == "antigravity" {
        if let Some(reason) = decision
            .get("hookSpecificOutput")
            .and_then(|h| h.get("permissionDecisionReason"))
            .and_then(|r| r.as_str())
        {
            json!({
                "decision": "deny",
                "reason": reason,
            })
        } else {
            decision
        }
    } else {
        decision
    }
}

fn format_pre_tool_allow(agent: &str, out: serde_json::Value) -> serde_json::Value {
    if agent == "antigravity" {
        let mut parts = Vec::new();
        if let Some(sys) = out.get("systemMessage").and_then(|s| s.as_str()) {
            parts.push(sys.to_string());
        }
        if let Some(ctx) = out
            .get("hookSpecificOutput")
            .and_then(|h| h.get("additionalContext"))
            .and_then(|c| c.as_str())
        {
            parts.push(ctx.to_string());
        }
        if parts.is_empty() {
            json!({ "decision": "allow" })
        } else {
            json!({
                "decision": "allow",
                "reason": parts.join("\n\n"),
            })
        }
    } else {
        out
    }
}

pub fn pre_tool_use(agent: &str) {
    let Some(input) = read_stdin_or_skip("PreToolUse") else {
        return;
    };
    let Some(parsed) = parse_pre_tool_use(&input) else {
        return;
    };

    if let Some(decision) =
        crate::hook_redirect::redirect_decision(&parsed.tool_name, parsed.tool_input.as_ref())
    {
        println!("{}", format_pre_tool_decision(agent, decision));
        return;
    }

    if let Some(decision) =
        crate::hook_claim_guard::claim_guard_decision(&parsed.tool_name, parsed.tool_input.as_ref())
    {
        println!("{}", format_pre_tool_decision(agent, decision));
        return;
    }

    if let Some(reason) = crate::coaching::enforced_rule_reason_for_tool(
        &parsed.tool_name,
        parsed.tool_input.as_ref(),
    ) {
        let decision = if agent == "antigravity" {
            json!({
                "decision": "deny",
                "reason": reason,
            })
        } else {
            json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": reason,
                }
            })
        };
        println!("{decision}");
        return;
    }

    let mut runtime = crate::optimize::load_runtime();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    crate::optimize::prune_stale_sessions(&mut runtime, now);

    // Scoped by agent identity (item #220): a bare session_id can be shared
    // across agents/hosts (shared tmux, multi-agent machine), which would
    // otherwise let one agent's verification/review/diagnosis evidence
    // satisfy another's completion gate.
    let session_key = crate::optimize::scoped_session_key(agent, &parsed.session_id);
    let record = runtime
        .sessions
        .entry(session_key.clone())
        .or_insert_with(|| crate::optimize::SessionRecord {
            start_ts: now,
            turn_count: 0,
            recent_tool_calls: vec![],
            last_verification: None,
            last_review: None,
            last_diagnosis: None,
            verification_start_tree: None,
        });

    if is_verification_shell_tool(&parsed.tool_name)
        && parsed
            .tool_input
            .as_ref()
            .and_then(|ti| shell_command_from_tool_input(Some(ti)))
            .is_some_and(|cmd| crate::optimize::is_verification_command(&cmd))
    {
        record.verification_start_tree = crate::optimize::tree_fingerprint();
    }

    // Completion gate (item #169, extended by item #182, extended by item
    // #203): `item done`/`check_merge` requires fresh, passing verification
    // evidence AND fresh review evidence for this session, AND (for a
    // task_type=bugfix item) diagnosis evidence -- see
    // hook_redirect::completion_gate_reason's doc comment.
    let task_type = resolve_item_task_type(&parsed.tool_name, parsed.tool_input.as_ref());
    // Only item calls can hit the gate, so only they pay for the git hash.
    if let Some(reason) = crate::hook_completion_gate::completion_gate_denial(
        record,
        now,
        &parsed.tool_name,
        parsed.tool_input.as_ref(),
        task_type.as_deref(),
    ) {
        let decision = json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": reason,
            }
        });
        println!("{}", format_pre_tool_decision(agent, decision));
        return;
    }

    let mut nudges: Vec<String> = vec![];

    // Freshness guard (item #7): on a session's first mutating-tool call,
    // warn if the target repo's branch has fallen behind a freshly-fetched
    // origin/<default> -- the no-worktree gap `create_worktree`'s own
    // fetch-before-branch behavior doesn't cover (that only runs at claim
    // time, for the worktree path). `insert` returning `true` doubles as
    // the "haven't checked this session yet" gate, so this only ever fires
    // once per session -- a bounded `git fetch` on every edit would burn
    // into PreToolUse's 5s hook budget for no added benefit. A short 1s
    // fetch timeout leaves headroom in that budget; soft-fails (no nudge)
    // rather than risk overrunning it.
    if crate::hook_redirect::MUTATING_TOOLS.contains(&parsed.tool_name.as_str())
        && runtime
            .staleness_checked_sessions
            .insert(session_key.clone())
        && let crate::hook_redirect::TargetRepo::Found(repo) =
            crate::hook_redirect::resolve_mutating_target_repo(parsed.tool_input.as_ref())
        && let Some((default_branch, commits_behind)) =
            flare_git_core::branch::commits_behind_origin_default(&repo, 1)
        && let Some(reason) =
            flare_git_core::branch::staleness_reason(&default_branch, commits_behind)
    {
        nudges.push(reason);
    }

    if let Some(nudge) =
        crate::optimize::batching_nudge(&record.recent_tool_calls, &parsed.tool_name)
    {
        nudges.push(nudge);
    }

    nudges.extend(crate::coaching::rule_bodies_for_tool(&parsed.tool_name));
    nudges.extend(memory_nudge::pre_edit_nudge(
        agent,
        &parsed.tool_name,
        parsed.tool_input.as_ref(),
        &parsed.session_id,
    ));
    if parsed.tool_name == "ScheduleWakeup"
        && let Some(delay) = parsed.delay_seconds
        && let Some(nudge) = crate::optimize::schedule_wakeup_nudge(delay)
    {
        nudges.push(nudge.to_string());
    }

    record
        .recent_tool_calls
        .push(crate::optimize::ToolCallRecord {
            name: parsed.tool_name.clone(),
            ts: now,
        });
    if record.recent_tool_calls.len() > 10 {
        record.recent_tool_calls.remove(0);
    }

    crate::optimize::save_runtime(&runtime);

    // Inter-agent messages ride along on every tool call, so a peer's
    // message reaches a working agent within one tool call (`important`
    // always; `status` in batches; never `fyi`).
    let msgs = crate::hook_messages::sync(
        agent,
        &crate::hook_messages::parse_session(&input),
        false,
        crate::hook_messages::Delivery::MidTurn,
        crate::hook_messages::MailSurface::PreToolUse,
    );
    if let Some(out) = crate::hook_messages::pre_tool_use_output(&msgs, &nudges) {
        println!("{}", format_pre_tool_allow(agent, out));
    } else if agent == "antigravity" {
        println!("{}", json!({ "decision": "allow" }));
    }
}

#[allow(dead_code)]
struct PreCompactInput {
    session_id: String,
    transcript_path: Option<String>,
    trigger: String,
}

#[allow(dead_code)]
fn parse_pre_compact(input: &str) -> Option<PreCompactInput> {
    let v: serde_json::Value = serde_json::from_str(input).ok()?;
    let session_id = v.get("session_id")?.as_str()?.to_string();
    let transcript_path = v
        .get("transcript_path")
        .and_then(|t| t.as_str())
        .map(String::from);
    let trigger = v
        .get("trigger")
        .and_then(|t| t.as_str())
        .unwrap_or("auto")
        .to_string();
    Some(PreCompactInput {
        session_id,
        transcript_path,
        trigger,
    })
}

/// `session_id` is a UUID, not natural-language text -- FTS5-matching it
/// against transcript content would essentially never hit, making
/// relevance scoring a no-op. Use the transcript's own last non-empty
/// line (the most recent turn) as a proxy for what the user is currently
/// focused on, so older lines get ranked by relevance to that instead of
/// to an opaque session identifier. Falls back to `session_id` only when
/// the whole transcript is empty.
#[allow(dead_code)]
fn relevance_query<'a>(content: &'a str, session_id: &'a str) -> &'a str {
    content
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(session_id)
}

/// DEPRECATED / unsupported no-op. This used to score transcript lines by
/// FTS5/BM25 relevance and print them as JSON, on the theory that Claude
/// Code's compaction would prioritise keeping relevant context. It never
/// did anything: Claude Code's PreCompact hook is blocking-only and does
/// not consume `hookSpecificOutput.additionalContext`, so the scored
/// output was discarded unread. Compaction-survival is now handled
/// end-to-end by the lean-ctx sidecar (PostToolUse state accumulation +
/// SessionStart re-injection), which agentflare should not duplicate.
///
/// Kept as a stub (rather than deleted) so existing `settings.json`
/// PreCompact wiring from prior installs doesn't start erroring after an
/// upgrade, and so `parse_pre_compact`/`relevance_query` above stay
/// available if compaction-survival is ever reactivated here. The FTS5
/// scorer itself (`crate::compact::score_lines`) is not dead code — it's
/// still used by the coaching-rule digest (`coaching::store`).
pub fn pre_compact(_agent: &str) {}

/// Marks the session ended in the live-session registry so it stops being
/// listed/addressable (see `hook_messages::end`). An older agentflare wired
/// this hook for an `engram-cli` handoff, since removed.
pub fn session_end(agent: &str) {
    if let Some(input) = read_stdin_timeout(SESSION_START_STDIN_TIMEOUT_MS) {
        crate::hook_messages::end(agent, &crate::hook_messages::parse_session(&input));
    }
}

/// Static identity/rules reminder — sent once per session (first turn only,
/// not every turn) and gated on which components are actually active, so it
/// never claims a tool that isn't wired up. Uses the same terse `@tag:`
/// syntax as the rule files in `rule_text.rs` instead of full sentences.
fn identity_bits(components: &[crate::components::Component]) -> Vec<String> {
    let is_active = |id: &str| components.iter().any(|c| c.id == id && (c.check)());
    let mut bits = vec!["@agentflare: active — /agentflare off to disable".to_string()];
    if is_active("leanctx") {
        bits.push("@use: lean-ctx ctx_* over native Read/Grep/Bash/Glob".to_string());
    }
    if is_active("rules") {
        bits.push("@use: Exa for web search; clean git commits, no AI signature".to_string());
    }
    bits
}

fn append_prompt_context(
    bits: &mut Vec<String>,
    session_bits: Vec<String>,
    prompt: &str,
) -> crate::skill_detect::IntentClassification {
    bits.extend(session_bits);
    bits.extend(crate::coaching::rule_bodies_for_prompt(prompt));
    let intent = crate::skill_detect::classify(prompt);
    bits.push(crate::skill_detect::format_briefing_header(&intent));
    intent
}

/// `AGENTFLARE_HOOK_TIMING=1` prints per-phase wall time to stderr.
struct PhaseTimer(Option<std::time::Instant>);
impl PhaseTimer {
    fn new() -> Self {
        Self(std::env::var_os("AGENTFLARE_HOOK_TIMING").map(|_| std::time::Instant::now()))
    }
    fn mark(&mut self, label: &str) {
        if let Some(t) = &mut self.0 {
            eprintln!(
                "[agentflare] timing {label}: {} ms",
                t.elapsed().as_millis()
            );
            *t = std::time::Instant::now();
        }
    }
}

pub fn prompt_submit(agent: &str) {
    let mut tm = PhaseTimer::new();
    let Some(input) = read_stdin_or_skip("UserPromptSubmit") else {
        return;
    };
    let raw_prompt = extract_prompt_raw(&input);
    let prompt = raw_prompt.to_lowercase();
    let prompt = prompt.trim();

    let session_id: Option<String> = serde_json::from_str::<serde_json::Value>(&input)
        .ok()
        .and_then(|v| {
            v.get("session_id")
                .or_else(|| v.get("conversation_id"))
                .or_else(|| v.get("conversationId"))
                .and_then(|s| s.as_str())
                .map(String::from)
        });

    tm.mark("stdin");
    let mut s = state::load();
    tm.mark("state");

    if prompt == "/agentflare" || prompt == "/agentflare status" {
        let state = if s.active { "ACTIVE" } else { "off" };
        if agent != "cursor" {
            let out = json!({
                "hookSpecificOutput": {
                    "hookEventName": "UserPromptSubmit",
                    "additionalContext": format!("agentflare is {state}. Use /agentflare on | off | status."),
                }
            });
            println!("{out}");
        }
        return;
    }
    if prompt == "/agentflare off" || prompt == "/agentflare stop" {
        s.active = false;
        state::save(&s);
        return;
    }
    if prompt == "/agentflare on" {
        s.active = true;
        state::save(&s);
    }
    // Taken only past the early returns above, which print nothing (or
    // nothing that carries them): a taken message must reach the output.
    let agent_msgs = crate::hook_messages::sync(
        agent,
        &crate::hook_messages::parse_session(&input),
        false,
        crate::hook_messages::Delivery::TurnStart,
        crate::hook_messages::MailSurface::BeforeSubmitPrompt,
    );

    tm.mark("hook_messages::sync");
    if !s.active {
        if !agent_msgs.is_empty() && agent != "cursor" {
            let out = json!({
                "hookSpecificOutput": {
                    "hookEventName": "UserPromptSubmit",
                    "additionalContext": crate::messages::format_delivery(&agent_msgs),
                }
            });
            println!("{out}");
        }
        return;
    }

    if prompt == "/pm" || prompt == "/pm mode on" {
        let _ = crate::pm_mode::set_active();
    } else if prompt == "/pm mode off" {
        crate::pm_mode::clear_active();
    }

    // Triage the previous turn's buffered vents once per turn (best-effort;
    // never blocks the hook or surfaces errors to the agent). Always report
    // the outcome to stderr — including "0 filed" and a caught panic — so a
    // dead capture pipeline isn't indistinguishable from an idle one.
    match std::panic::catch_unwind(crate::vent::consolidate::consolidate_if_due) {
        Ok(r) => eprintln!(
            "[agentflare] vent: consolidate ran, {} item(s) filed",
            r.items_created.len()
        ),
        Err(_) => eprintln!("[agentflare] vent: consolidate panicked — skipping this turn"),
    }

    tm.mark("vent consolidate");
    let jev_router = crate::optimize::jev_router::enabled();
    let router = (!jev_router).then(crate::optimize::active_router);
    let mut jev_route_ctx = None;
    let mut session_bits = vec![];
    // No session_id to track turn count against (rare) — always remind, same
    // as a first turn.
    let mut first_turn = session_id.is_none();

    if let Some(sid) = &session_id {
        let mut runtime = crate::optimize::load_runtime();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        crate::optimize::prune_stale_sessions(&mut runtime, now);
        // Same agent-scoped key as pre_tool_use/post_tool_use (item #220) --
        // must resolve to the same record for the completion gate to see
        // this session's turn/tool-call history.
        let session_key = crate::optimize::scoped_session_key(agent, sid);
        let record =
            runtime
                .sessions
                .entry(session_key)
                .or_insert_with(|| crate::optimize::SessionRecord {
                    start_ts: now,
                    turn_count: 0,
                    recent_tool_calls: vec![],
                    last_verification: None,
                    last_review: None,
                    last_diagnosis: None,
                    verification_start_tree: None,
                });
        first_turn = record.turn_count == 0;
        record.turn_count += 1;

        if !prompt.is_empty() {
            let ctx = crate::optimize::RouteContext {
                prompt: prompt.to_string(),
                session_id: sid.clone(),
                turn_count: record.turn_count,
                recent_tool_calls: record.recent_tool_calls.clone(),
                current_model: crate::agent_model::detect(agent, &input),
            };
            if jev_router {
                jev_route_ctx = Some(ctx);
            } else if let Some(router) = &router
                && let Some(nudge) = router.route(&ctx)
            {
                session_bits.push(nudge);
            }
        }

        if let Some(nudge) = crate::optimize::session_hygiene_nudge(record, now) {
            session_bits.push(nudge);
        }
        crate::optimize::save_runtime(&runtime);
    } else if !prompt.is_empty() {
        let ctx = crate::optimize::RouteContext {
            prompt: prompt.to_string(),
            session_id: String::new(),
            turn_count: 0,
            recent_tool_calls: vec![],
            current_model: crate::agent_model::detect(agent, &input),
        };
        if jev_router {
            jev_route_ctx = Some(ctx);
        } else if let Some(router) = &router
            && let Some(nudge) = router.route(&ctx)
        {
            session_bits.push(nudge);
        }
    }
    tm.mark("runtime+route");
    let components = get_components(agent);
    tm.mark("components");
    let mut bits = if first_turn {
        identity_bits(&components)
    } else {
        vec![]
    };
    tm.mark("identity_bits");
    let nudge_bypass =
        crate::nudge_pace::submit_nudge_bypass_cooldown(session_id.as_deref(), first_turn);
    tm.mark("nudge_bypass");
    if crate::pm_mode::is_active() {
        let pace_key = format!("pm-mode-nudge:{agent}");
        if let Some(nudge) = crate::nudge_pace::paced_submit_nudge(
            nudge_bypass,
            &pace_key,
            "PM MODE ACTIVE — delegate & dispatch; do small mechanical changes yourself (see the `pm` skill, Part 2). /pm mode off to exit."
                .to_string(),
        ) {
            bits.push(nudge);
        }
    }
    tm.mark("pm nudge");
    if !prompt.is_empty()
        && let Some(block) = crate::mentions::expand(prompt)
    {
        bits.push(block);
    }
    tm.mark("mentions");
    let pending = components.iter().any(|c| c.needs_consent && !(c.check)());
    tm.mark("pending check");
    if pending {
        let pace_key = format!("setup-nudge:{agent}");
        if let Some(nudge) = crate::nudge_pace::paced_submit_nudge(
            nudge_bypass,
            &pace_key,
            format!("@setup: agentflare init --agent {agent}"),
        ) {
            bits.push(nudge);
        }
    }
    tm.mark("nudges+mentions");
    if prompt.is_empty() {
        bits.extend(session_bits);
    } else {
        let intent = append_prompt_context(&mut bits, session_bits, prompt);

        tm.mark("coaching+classify");
        let mut skill_pick = None;
        let mut pending_rerank = None;
        if intent.confidence >= 0.5 {
            let db_path = crate::paths::skills_db_path();
            if db_path.exists()
                && let Ok(mut registry) = skill_registry::Registry::open_default(&db_path)
            {
                tm.mark("registry open");
                let _ = registry.ensure_fresh(crate::components::detected_skill_agents);
                tm.mark("registry ensure_fresh");
                let limit = crate::skill_rerank::fetch_limit(3);
                if let Ok(skills) = crate::skill_detect::find_skills(
                    &intent,
                    &registry,
                    limit,
                    crate::memory::engine::embed_query,
                    crate::memory::engine::embed_doc,
                ) {
                    // Re-ranking a wider pool can reorder the top picks, so the
                    // default 3-result set is fetched on its own as the baseline.
                    let baseline = if limit == 3 {
                        skills.clone()
                    } else {
                        crate::skill_detect::find_skills(
                            &intent,
                            &registry,
                            3,
                            crate::memory::engine::embed_query,
                            crate::memory::engine::embed_doc,
                        )
                        .unwrap_or_else(|_| skills.iter().take(3).cloned().collect())
                    };
                    match crate::skill_rerank::prepare(prompt, skills, baseline, 3) {
                        Ok(pending) => {
                            pending_rerank = Some(pending);
                        }
                        Err(baseline) => skill_pick = Some(baseline),
                    }
                }
            }
        }
        tm.mark("find_skills+rerank prep");
        let decisions =
            crate::hook_decide_batch::run(prompt, jev_route_ctx.as_ref(), pending_rerank.as_ref());
        tm.mark("decide_batch");
        if let Some(nudge) = decisions.route_nudge {
            bits.push(nudge);
        }
        if decisions.skill_pick.is_some() {
            skill_pick = decisions.skill_pick;
        }
        if let Some(skills) = skill_pick
            && let Some(injection) = crate::skill_detect::build_injection(&skills)
        {
            bits.push(injection);
        }
        // Detect "install <something> skill" patterns → suggest CLI command.
        // Registry lookup is case-sensitive, so hand it the original-case prompt.
        if let Some(hint) = crate::skill_detect::install_hint(raw_prompt.trim()) {
            bits.push(hint);
        }
    }

    let mut context = bits.join(" ");
    if !agent_msgs.is_empty() {
        context.push_str("\n\n");
        context.push_str(&crate::messages::format_delivery(&agent_msgs));
    }
    // Cursor beforeSubmitPrompt accepts only continue/user_message — no
    // model-visible inject. Skip emit; sessionStart/postToolUse/stop
    // carry Cursor mail instead.
    if agent == "cursor" {
        return;
    }
    if agent == "antigravity" {
        if context.trim().is_empty() {
            println!("{{}}");
        } else {
            let out = crate::hook_messages::context_output(agent, "PreInvocation", &context);
            println!("{out}");
        }
        return;
    }
    let out = json!({
        "hookSpecificOutput": {
            "hookEventName": "UserPromptSubmit",
            "additionalContext": context,
        }
    });
    println!("{out}");
}

#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
    use super::*;

    fn extract_prompt(input: &str) -> String {
        extract_prompt_raw(input).to_lowercase()
    }

    #[test]
    fn read_stdin_timeout_does_not_panic() {
        let _ = read_stdin_timeout(100);
    }

    #[test]
    fn extract_prompt_reads_prompt_key() {
        assert_eq!(
            extract_prompt(r#"{"prompt": "Hello World"}"#),
            "hello world"
        );
    }

    #[test]
    fn extract_prompt_falls_back_to_text_key() {
        assert_eq!(extract_prompt(r#"{"text": "Foo"}"#), "foo");
    }

    #[test]
    fn extract_prompt_falls_back_to_message_key() {
        assert_eq!(extract_prompt(r#"{"message": "Bar"}"#), "bar");
    }

    #[test]
    fn extract_prompt_prefers_prompt_over_text_and_message() {
        assert_eq!(
            extract_prompt(r#"{"prompt": "A", "text": "B", "message": "C"}"#),
            "a"
        );
    }

    #[test]
    fn extract_prompt_returns_empty_on_invalid_json() {
        assert_eq!(extract_prompt("not json"), "");
    }

    #[test]
    fn extract_prompt_returns_empty_when_no_known_key() {
        assert_eq!(extract_prompt(r#"{"other": "value"}"#), "");
    }

    #[test]
    fn parse_pre_tool_use_accepts_cursor_conversation_id() {
        let input = r#"{"conversation_id":"c1","tool_name":"Shell","tool_input":{"command":"ls"}}"#;
        let parsed = parse_pre_tool_use(input).unwrap();
        assert_eq!(parsed.session_id, "c1");
        assert_eq!(parsed.tool_name, "Shell");
    }

    #[test]
    fn parse_pre_tool_use_accepts_antigravity_tool_call() {
        let input = r#"{"conversationId":"ag-1","toolCall":{"name":"run_command","args":{"CommandLine":"npm test"}}}"#;
        let parsed = parse_pre_tool_use(input).unwrap();
        assert_eq!(parsed.session_id, "ag-1");
        assert_eq!(parsed.tool_name, "run_command");
        assert_eq!(parsed.tool_input.unwrap()["CommandLine"], "npm test");

        let write_input = r#"{"conversationId":"ag-1","toolCall":{"name":"write_to_file","args":{"TargetFile":"src/lib.rs"}}}"#;
        let write_parsed = parse_pre_tool_use(write_input).unwrap();
        assert_eq!(write_parsed.tool_name, "Write");
        assert_eq!(write_parsed.tool_input.unwrap()["file_path"], "src/lib.rs");

        let edit_input = r#"{"conversationId":"ag-1","toolCall":{"name":"replace_file_content","args":{"TargetFile":"src/lib.rs"}}}"#;
        let edit_parsed = parse_pre_tool_use(edit_input).unwrap();
        assert_eq!(edit_parsed.tool_name, "Edit");
        assert_eq!(edit_parsed.tool_input.unwrap()["file_path"], "src/lib.rs");
    }

    #[test]
    fn extract_prompt_reads_antigravity_last_user_input() {
        let input = r#"{"lastUserInput":"Fix the broken test"}"#;
        assert_eq!(extract_prompt(input), "fix the broken test");
    }

    #[test]
    fn format_pre_tool_decision_formats_antigravity_deny() {
        let claude = json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": "Branch protected",
            }
        });
        let ag = format_pre_tool_decision("antigravity", claude);
        assert_eq!(ag["decision"], "deny");
        assert_eq!(ag["reason"], "Branch protected");

        let allow = format_pre_tool_allow(
            "antigravity",
            json!({"systemMessage": "agentflare: batch calls"}),
        );
        assert_eq!(allow["decision"], "allow");
        assert_eq!(allow["reason"], "agentflare: batch calls");
    }

    #[test]
    fn parse_pre_tool_use_reads_session_and_tool_name() {
        let input = r#"{"session_id": "abc", "tool_name": "Read", "tool_input": {}}"#;
        let parsed = parse_pre_tool_use(input).unwrap();
        assert_eq!(parsed.session_id, "abc");
        assert_eq!(parsed.tool_name, "Read");
        assert_eq!(parsed.delay_seconds, None);
    }

    #[test]
    fn parse_pre_tool_use_reads_delay_seconds_for_schedule_wakeup() {
        let input = r#"{"session_id": "abc", "tool_name": "ScheduleWakeup", "tool_input": {"delaySeconds": 280}}"#;
        let parsed = parse_pre_tool_use(input).unwrap();
        assert_eq!(parsed.delay_seconds, Some(280));
    }

    #[test]
    fn parse_post_tool_failure_extracts_tool_name_and_error_text() {
        let input = r#"{
            "session_id": "s1",
            "tool_name": "Bash",
            "tool_input": {"command": "git worktree add x"},
            "error": "agentflare git shim: denied -- use item tool's claim flow"
        }"#;
        let parsed = parse_post_tool_failure(input).unwrap();
        assert_eq!(parsed.tool_name, "Bash");
        assert!(parsed.failure_text.contains("denied"));
    }

    #[test]
    fn parse_post_tool_failure_falls_back_across_plausible_field_names() {
        // Some hook payload shapes may carry the failure text under a
        // different key than "error" -- tool_response (posttoolusefailure's
        // sibling event uses tool_response) or reason are tried in order if
        // "error" is absent.
        let input = r#"{"session_id":"s1","tool_name":"Edit","tool_response":"parse error: unexpected EOF"}"#;
        let parsed = parse_post_tool_failure(input).unwrap();
        assert!(parsed.failure_text.contains("unexpected EOF"));
    }

    #[test]
    fn parse_post_tool_failure_reads_cursor_error_message() {
        let input = r#"{
            "session_id": "s1",
            "tool_name": "Shell",
            "error_message": "command not found: foobarbaz"
        }"#;
        let parsed = parse_post_tool_failure(input).unwrap();
        assert_eq!(parsed.tool_name, "Shell");
        assert!(parsed.failure_text.contains("foobarbaz"));
    }

    #[test]
    fn parse_post_tool_failure_returns_none_on_malformed_json() {
        assert!(parse_post_tool_failure("not json").is_none());
    }

    #[test]
    fn post_tool_failure_message_build_includes_tool_name_and_text() {
        let msg = build_failure_message("Bash", "agentflare git shim: denied");
        assert!(msg.contains("Bash"));
        assert!(msg.contains("denied"));
    }

    #[test]
    fn parse_post_tool_failure_reads_is_interrupt() {
        let input = r#"{"session_id":"s1","tool_name":"Bash","error":"boom","is_interrupt":true}"#;
        let parsed = parse_post_tool_failure(input).unwrap();
        assert!(parsed.is_interrupt);
    }

    #[test]
    fn parse_post_tool_failure_defaults_is_interrupt_to_false() {
        let input = r#"{"session_id":"s1","tool_name":"Bash","error":"boom"}"#;
        let parsed = parse_post_tool_failure(input).unwrap();
        assert!(!parsed.is_interrupt);
    }

    #[test]
    fn failure_decision_uses_additional_context_for_post_tool_use_failure() {
        let d = build_failure_decision("Bash failed: boom", "medium", "PostToolUseFailure");
        assert_eq!(
            d["hookSpecificOutput"]["hookEventName"],
            "PostToolUseFailure"
        );
        assert!(
            d["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap()
                .contains("mcp__flare__vent")
        );
        assert!(d["hookSpecificOutput"]["permissionDecisionReason"].is_null());
    }

    #[test]
    fn parse_pre_compact_reads_session_and_trigger() {
        let input = r#"{"session_id": "abc", "transcript_path": "/x.jsonl", "hook_event_name": "PreCompact", "trigger": "auto"}"#;
        let parsed = parse_pre_compact(input).unwrap();
        assert_eq!(parsed.session_id, "abc");
        assert_eq!(parsed.transcript_path.as_deref(), Some("/x.jsonl"));
        assert_eq!(parsed.trigger, "auto");
    }

    #[test]
    fn parse_pre_compact_defaults_trigger_when_missing() {
        let input = r#"{"session_id": "abc", "hook_event_name": "PreCompact"}"#;
        let parsed = parse_pre_compact(input).unwrap();
        assert_eq!(parsed.trigger, "auto");
        assert!(parsed.transcript_path.is_none());
    }

    #[test]
    fn parse_pre_compact_rejects_invalid_json() {
        assert!(parse_pre_compact("not json").is_none());
    }

    #[test]
    fn parse_pre_compact_rejects_missing_session() {
        let input = r#"{"trigger": "manual"}"#;
        assert!(parse_pre_compact(input).is_none());
    }

    #[test]
    fn relevance_query_uses_last_non_empty_transcript_line() {
        let content = "first line
second line

";
        assert_eq!(relevance_query(content, "some-session-uuid"), "second line");
    }

    #[test]
    fn relevance_query_falls_back_to_session_id_when_transcript_empty() {
        assert_eq!(
            relevance_query("", "some-session-uuid"),
            "some-session-uuid"
        );
        assert_eq!(
            relevance_query(
                "   
	
",
                "some-session-uuid"
            ),
            "some-session-uuid"
        );
    }

    #[test]
    fn parse_pre_tool_use_returns_none_on_invalid_json() {
        assert!(parse_pre_tool_use("not json").is_none());
    }

    #[test]
    fn session_start_includes_untriggered_coaching_rule_bodies() {
        use crate::coaching::rule::RuleTier;
        use crate::paths::test_support::with_temp_home;
        with_temp_home(|| {
            crate::coaching::apply_rule(
                "hygiene",
                "Close sessions promptly",
                "Wrap up each phase before starting the next.",
                None,
                RuleTier::Override,
                vec![],
            )
            .unwrap();

            session_start("claude-code");

            let bodies = crate::coaching::untriggered_rule_bodies();
            assert_eq!(
                bodies,
                vec!["Wrap up each phase before starting the next.".to_string()]
            );
        });
    }

    #[test]
    fn session_start_message_names_skill_and_memory_tools_when_mcp_registered() {
        use crate::paths::test_support::with_temp_home;
        with_temp_home(|| {
            std::fs::write(
                crate::paths::claude_json_path(),
                r#"{"mcpServers": {"flare": {"command": "agentflare", "args": ["mcp"]}}}"#,
            )
            .unwrap();

            let msg = session_start_message("claude-code");
            assert!(msg.contains("skill_search/skill_load"));
            assert!(msg.contains("memory_*"));
        });
    }

    #[test]
    fn session_start_message_does_not_claim_unregistered_mcp_tools() {
        // Regression test: the closing status line must never claim a
        // feature is active when its component's own `check()` says
        // otherwise — a fresh $HOME has no `flare` MCP server registered, so
        // skill/memory tooling must not be mentioned as active. (The pending
        // setup section legitimately mentions "skill_search/skill_load" in
        // its describe text, so assert on the full active-tag phrase rather
        // than that substring alone.)
        use crate::paths::test_support::with_temp_home;
        with_temp_home(|| {
            let msg = session_start_message("claude-code");
            assert!(!msg.contains("skill_search/skill_load + memory_*"));
            assert!(!msg.contains("memory_*"));
        });
    }

    #[test]
    fn pre_tool_use_surfaces_tool_triggered_coaching_rule() {
        use crate::coaching::rule::RuleTier;
        use crate::paths::test_support::with_temp_home;
        with_temp_home(|| {
            crate::coaching::apply_rule(
                "revfix",
                "Reviews ship with fixes",
                "Every finding needs a diff.",
                Some(crate::coaching::test_support::trigger(
                    vec!["mcp__flare__review".to_string()],
                    false,
                )),
                RuleTier::Override,
                vec![],
            )
            .unwrap();

            let bodies = crate::coaching::rule_bodies_for_tool("mcp__flare__review");
            assert_eq!(bodies, vec!["Every finding needs a diff.".to_string()]);
            assert!(crate::coaching::rule_bodies_for_tool("mcp__flare__comment").is_empty());
        });
    }

    #[test]
    fn prompt_submit_surfaces_auto_match_coaching_rule() {
        use crate::coaching::rule::RuleTier;
        use crate::paths::test_support::with_temp_home;
        with_temp_home(|| {
            crate::coaching::apply_rule(
                "revfix",
                "Reviews ship with fixes",
                "Every review finding needs a diff.",
                Some(crate::coaching::test_support::trigger(vec![], true)),
                RuleTier::Override,
                vec![],
            )
            .unwrap();

            let bodies = crate::coaching::rule_bodies_for_prompt("please review this PR");
            assert_eq!(
                bodies,
                vec!["Every review finding needs a diff.".to_string()]
            );
            assert!(crate::coaching::rule_bodies_for_prompt("what's for lunch").is_empty());
        });
    }

    #[test]
    fn prompt_context_keeps_keyword_nudge_before_rules_and_briefing_with_jev_off() {
        use crate::coaching::rule::RuleTier;
        use crate::paths::test_support::with_temp_home;
        with_temp_home(|| {
            crate::coaching::apply_rule(
                "revorder",
                "Review order",
                "Review rule body.",
                Some(crate::coaching::test_support::trigger(vec![], true)),
                RuleTier::Override,
                vec![],
            )
            .unwrap();

            let prompt = "please review this PR";
            let mut bits = vec![];
            let intent =
                append_prompt_context(&mut bits, vec!["keyword routing nudge".to_string()], prompt);
            assert_eq!(
                bits,
                vec![
                    "keyword routing nudge".to_string(),
                    "Review rule body.".to_string(),
                    crate::skill_detect::format_briefing_header(&intent),
                ]
            );
        });
    }

    #[test]
    fn session_start_message_shows_pending_items_from_backend_db() {
        use crate::paths::test_support::with_temp_home;
        use agentflare_backend::item;

        with_temp_home(|| {
            std::fs::create_dir_all(crate::paths::agentflare_dir()).unwrap();
            let db_path = crate::paths::agentflare_dir().join("backend.db");
            let conn = agentflare_backend::db::open_db(&db_path).unwrap();

            // Resolve the project through the SAME unconfigured
            // AgentflareMcp::default().resolve_project() path
            // session_start_message uses internally, so this test's items
            // land in the exact project the hook will actually look up --
            // proving the fix for the "picks an arbitrary project out of
            // every repo's items sharing this one backend.db" bug.
            let proj = crate::mcp_server::AgentflareMcp::default()
                .resolve_project(&conn)
                .unwrap();
            let sid = {
                let states = agentflare_backend::state::list_by_project(&conn, &proj.id).unwrap();
                states.iter().find(|s| s.is_default).unwrap().id.clone()
            };

            // Item assigned to the agent — should appear.
            item::create(
                &conn,
                item::CreateItem {
                    project_id: proj.id.clone(),
                    state_id: sid.clone(),
                    name: "Review PR #42".into(),
                    description: None,
                    priority: None,
                    parent_id: None,
                    assignee_agent: Some("claude-code".into()),
                    sort_order: None,
                    external_source: None,
                    external_id: None,
                    metadata: None,
                    label_ids: vec![],
                    assignee_ids: vec![],
                    dependency_ids: vec![],
                    start_date: None,
                    due_date: None,
                },
            )
            .unwrap();

            // Item assigned to a different agent — should NOT appear.
            item::create(
                &conn,
                item::CreateItem {
                    project_id: proj.id.clone(),
                    state_id: sid,
                    name: "Secret task".into(),
                    description: None,
                    priority: None,
                    parent_id: None,
                    assignee_agent: Some("other-agent".into()),
                    sort_order: None,
                    external_source: None,
                    external_id: None,
                    metadata: None,
                    label_ids: vec![],
                    assignee_ids: vec![],
                    dependency_ids: vec![],
                    start_date: None,
                    due_date: None,
                },
            )
            .unwrap();

            let msg = session_start_message("claude-code");
            assert!(
                msg.contains("Review PR #42"),
                "expected pending item in message, got:
{msg}"
            );
            assert!(
                msg.contains("Pending items assigned to you"),
                "expected pending section header in message, got:
{msg}"
            );
            assert!(
                !msg.contains("Secret task"),
                "other agent's item should not appear"
            );
        });
    }

    #[test]
    fn prompt_submit_expands_mentions_for_the_resolved_project() {
        use crate::paths::test_support::with_temp_home;
        use agentflare_backend::item;

        with_temp_home(|| {
            std::fs::create_dir_all(crate::paths::agentflare_dir()).unwrap();
            let db_path = crate::paths::agentflare_dir().join("backend.db");
            let conn = agentflare_backend::db::open_db(&db_path).unwrap();

            let proj = crate::mcp_server::AgentflareMcp::default()
                .resolve_project(&conn)
                .unwrap();
            let sid = {
                let states = agentflare_backend::state::list_by_project(&conn, &proj.id).unwrap();
                states.iter().find(|s| s.is_default).unwrap().id.clone()
            };
            let created = item::create(
                &conn,
                item::CreateItem {
                    project_id: proj.id,
                    state_id: sid,
                    name: "Fix login timeout".into(),
                    description: None,
                    priority: None,
                    parent_id: None,
                    assignee_agent: None,
                    sort_order: None,
                    external_source: None,
                    external_id: None,
                    metadata: None,
                    label_ids: vec![],
                    assignee_ids: vec![],
                    dependency_ids: vec![],
                    start_date: None,
                    due_date: None,
                },
            )
            .unwrap();

            let block = crate::mentions::expand(&format!("check @I:{}", created.id)).unwrap();
            assert!(block.contains("Fix login timeout"));

            assert!(crate::mentions::expand("no mentions here").is_none());
        });
    }
}
