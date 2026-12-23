//! Request/response types and small shared helpers used across mcp_server.rs's
//! MCP tool handlers -- split out to shrink mcp_server.rs (see item #168).

use super::*;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct GetRoutingSuggestionRequest {
    #[schemars(description = "The user's prompt to analyze")]
    pub(crate) prompt: String,
    #[schemars(
        description = "Optional host for a configured native model choice: claude-code, codex, cursor, opencode. Omit for the existing advisory nudge."
    )]
    pub(crate) agent: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct CheckSessionHealthRequest {
    #[schemars(description = "The session ID to check")]
    pub(crate) session_id: String,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct OptimizeInstructionsRequest {
    #[schemars(
        description = "Intensity level (lite|full|ultra) or a sub-skill name (review|audit|debt|gain|help|playbook|no-hallucination). Omit for the currently-active/default mode."
    )]
    pub(crate) mode: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct SkillDetectRequest {
    #[schemars(description = "The user prompt to classify and match against skills")]
    pub(crate) prompt: String,
    #[schemars(description = "Max skills to return (default 3)")]
    #[serde(default)]
    pub(crate) limit: Option<usize>,
    #[schemars(
        description = "If true, return skill body content instead of just metadata (default false)"
    )]
    #[serde(default)]
    pub(crate) include_body: bool,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct SkillRecommendRequest {
    #[schemars(description = "Project directory to analyze (default: current working directory)")]
    #[serde(default)]
    pub(crate) cwd: Option<String>,
    #[schemars(description = "Max skills to return (default 10)")]
    #[serde(default)]
    pub(crate) limit: Option<usize>,
    #[schemars(description = "Include full skill body in response")]
    #[serde(default)]
    pub(crate) include_body: bool,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct SkillCategoriesRequest {
    #[schemars(
        description = "Omit to list every category with its skill count. Pass a category name to list the skills in it instead."
    )]
    #[serde(default)]
    pub(crate) category: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct SkillRequest {
    #[schemars(description = "Action: search|load")]
    pub(crate) action: String,
    #[schemars(description = "What you need to do; keyword-style works best (search)")]
    #[serde(default)]
    pub(crate) query: Option<String>,
    #[schemars(description = "Skill name, source:name, or GitHub skill URL (load)")]
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[schemars(description = "Max results (default 5) (search)")]
    #[serde(default)]
    pub(crate) limit: Option<usize>,
    #[schemars(
        description = "'all' = every word must match (default); 'any' = broader recall for retries (search)"
    )]
    #[serde(default)]
    pub(crate) mode: Option<String>,
    #[schemars(description = "true = load the original even when a compressed copy exists (load)")]
    #[serde(default)]
    pub(crate) original: bool,
    #[schemars(
        description = "Wrap skill body + siblings in a <SKILL_ACTIVATION> enforcement block (load only, default false)"
    )]
    #[serde(default)]
    pub(crate) activation_wrapper: bool,
}
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct SkillCreateRequest {
    #[schemars(description = "Name of the new skill (becomes directory name)")]
    pub(crate) name: String,
    #[schemars(
        description = "Template to use: web-development, api-development, testing, base, or path to custom template"
    )]
    pub(crate) template: Option<String>,
    #[schemars(description = "Description for the skill frontmatter")]
    pub(crate) description: Option<String>,
    #[schemars(description = "Tags for the skill frontmatter")]
    #[serde(default)]
    pub(crate) tags: Vec<String>,
    #[schemars(description = "Target directory (default: .claude/skills in repo root)")]
    #[serde(default)]
    pub(crate) target_dir: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct ToolRequest {
    #[schemars(description = "Action: search|execute")]
    pub(crate) action: String,
    #[schemars(description = "What tool you need; keyword-style works best (search)")]
    #[serde(default)]
    pub(crate) query: Option<String>,
    #[schemars(description = "Max results (default 5) (search)")]
    #[serde(default)]
    pub(crate) limit: Option<usize>,
    #[schemars(
        description = "'all' = every word must match (default); 'any' = broader recall for retries (search)"
    )]
    #[serde(default)]
    pub(crate) mode: Option<String>,
    #[schemars(description = "Server name from the search action (execute)")]
    #[serde(default)]
    pub(crate) server: Option<String>,
    #[schemars(description = "Tool name from the search action (execute)")]
    #[serde(default)]
    pub(crate) tool: Option<String>,
    // A bare `serde_json::Value` here made schemars emit a typeless schema
    // (Value can be anything), so callers had no signal to send a nested
    // JSON object rather than a stringified one — execute couldn't actually
    // be invoked with arguments. `Map` renders as `{"type": ["object",
    // "null"]}`, a real hint.
    #[schemars(description = "Arguments object matching the tool's input_schema (execute)")]
    #[serde(default)]
    pub(crate) args: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct ClaimRequest {
    #[schemars(description = "Action: acquire|done|heartbeat|list|release|should_stop|stop")]
    pub(crate) action: String,
    #[schemars(
        description = "Target to claim, e.g. \"issue#42\", \"pr#7\", \"item#<uuid>\", or \"item#<seq_id>\""
    )]
    #[serde(default)]
    pub(crate) target: Option<String>,
    #[schemars(description = "Repo key owner/name (default: normalized origin remote)")]
    #[serde(default)]
    pub(crate) repo: Option<String>,
    #[schemars(description = "Include stale and done claims (default false) (list)")]
    #[serde(default)]
    pub(crate) all: bool,
    #[schemars(description = "List across every repo in the ledger (default false) (list)")]
    #[serde(default)]
    pub(crate) all_repos: bool,
    #[schemars(
        description = "Path glob(s) this claim owns write scope over (acquire). Omit for the back-compat default (unscoped -- never enforced against other agents)."
    )]
    #[serde(default)]
    pub(crate) scope: Vec<String>,
    #[schemars(
        description = "Why the owner should stop -- surfaced back to it by should_stop (stop)"
    )]
    #[serde(default)]
    pub(crate) reason: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct ChannelSendRequest {
    #[schemars(description = "Platform to send to: telegram, slack, or discord")]
    pub(crate) platform: String,
    #[schemars(description = "Recipient id: Telegram chat_id, or Slack/Discord channel id")]
    pub(crate) target: String,
    #[schemars(description = "The message text to send")]
    pub(crate) message: String,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct ReviewRequest {
    #[schemars(
        description = "Action: clear|consensus|list|record|scores|submit|scan (advisory Jev diff screening)|verify (per-criterion acceptance verdicts)"
    )]
    pub(crate) action: String,
    #[schemars(
        description = "Findings, each {file, line, message, severity?, category?} (submit)"
    )]
    #[serde(default)]
    pub(crate) findings: Option<Vec<serde_json::Value>>,
    #[schemars(description = "Review round id (default: current branch)")]
    #[serde(default)]
    pub(crate) pr: Option<String>,
    #[schemars(description = "Finder name (default: detected agent) (submit)")]
    #[serde(default)]
    pub(crate) agent: Option<String>,
    #[schemars(description = "Diff base ref: master for consensus/record; HEAD for scan")]
    #[serde(default)]
    pub(crate) base: Option<String>,
    #[schemars(
        description = "Head ref: HEAD for consensus/record; omitted for scan includes tracked working changes"
    )]
    #[serde(default)]
    pub(crate) head: Option<String>,
    #[schemars(description = "Repo key owner/name (default: origin remote)")]
    #[serde(default)]
    pub(crate) repo: Option<String>,
    #[schemars(description = "Aggregate across every repo (default false) (scores)")]
    #[serde(default)]
    pub(crate) all_repos: bool,
    #[schemars(description = "Lower the scan request budget (default and maximum 48)")]
    pub(crate) max_requests: Option<usize>,
    #[schemars(description = "Lower the scan input byte budget (default and maximum 512000)")]
    pub(crate) max_input_bytes: Option<usize>,
    #[schemars(description = "Item id or sequence_id (verify)")]
    #[serde(default)]
    pub(crate) item_id: Option<String>,
    #[schemars(
        description = "Per-criterion verdicts [{id, verdict, evidence}] (verify). verdict is pass|fail|uncertain. evidence must cite a file:line, a test name, or a command with its output; empty evidence demotes pass to uncertain."
    )]
    #[serde(default)]
    pub(crate) criteria: Option<Vec<VerifyCriterionInput>>,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub(crate) struct VerifyCriterionInput {
    #[schemars(description = "Acceptance criterion id")]
    pub(crate) id: String,
    #[schemars(description = "pass | fail | uncertain")]
    pub(crate) verdict: String,
    #[schemars(
        description = "Checkable citation: file:line (src/foo.rs:42), test name (`test_foo` or module::test_name), or a command with its output (`cargo test` → ok). Empty demotes pass to uncertain."
    )]
    #[serde(default)]
    pub(crate) evidence: String,
}

/// A handoff assigns an item to another agent and attaches the work product
/// to it as an asset. Unlike a bare item update, `recipient` is a required
/// field, not `Option` — the schema itself makes an unaddressed handoff
/// unrepresentable, so an intended handoff can't silently land with no
/// assignee. Re-attaching under the same `item_id` (or the same generated
/// filename on a freshly created item) becomes the next asset version, not
/// a duplicate.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct HandoffRequest {
    #[schemars(
        description = "Agent/runtime this handoff is addressed to — becomes the item's assignee_agent. Required."
    )]
    pub(crate) recipient: String,
    #[schemars(
        description = "Short name/brief for the handoff — the item's name when creating one"
    )]
    pub(crate) name: String,
    #[schemars(
        description = "The work product being handed off (diff, review, document, ...). Prepend the brief so the recipient knows the ask. Attached to the item as an asset."
    )]
    pub(crate) content: String,
    #[schemars(description = "What's done so far — required, part of the structured payload.")]
    #[serde(default)]
    pub(crate) completed: String,
    #[schemars(description = "What's left to do — required, part of the structured payload.")]
    #[serde(default)]
    pub(crate) remaining: String,
    #[schemars(
        description = "html | markdown | mermaid | diagram | text (default: markdown) — picks the attached asset's extension/mime type"
    )]
    #[serde(default)]
    pub(crate) r#type: Option<String>,
    #[schemars(
        description = "Existing item ID to assign and attach to, instead of creating a new one. If the work already has a home item, always pass its id here — omitting it unconditionally creates a new item, even when one covering this work already exists."
    )]
    #[serde(default)]
    pub(crate) item_id: Option<String>,
    #[schemars(
        description = "Handoff thread to continue; omit to start a new one. Stored in the new item's metadata, or the attached asset's metadata when item_id is given."
    )]
    #[serde(default)]
    pub(crate) thread_id: Option<String>,
    #[schemars(
        description = "Id this replies to (when answering an inbox item) — stored in the attached asset's metadata for provenance"
    )]
    #[serde(default)]
    pub(crate) reply_to: Option<String>,
    #[schemars(
        description = "One-line description; used as the new item's description when creating one"
    )]
    #[serde(default)]
    pub(crate) description: Option<String>,
    #[schemars(
        description = "review | design-spec | implementation | bugfix | research | ... — merged into the item's metadata.task_type so work_item_pipeline::detect_review_only reads this structured signal instead of scanning free text for review/design-spec-sounding prose (item #170's false-positive class: a description that merely *mentions* \"design-spec\", e.g. referencing another item's spec, otherwise forces review-only mode even for a genuine implementation task). Any non-review/design-spec value short-circuits the free-text scan entirely. Set on every handoff whose task isn't ambiguous."
    )]
    #[serde(default)]
    pub(crate) task_type: Option<String>,
    #[schemars(
        description = "Knowledge facts to import into the recipient's memory on receive. Each item: {title, content, type, topic_key?}."
    )]
    #[serde(default)]
    pub(crate) facts: Option<Vec<serde_json::Value>>,
    #[schemars(
        description = "Sender's session summary — embedded in the handoff so the recipient sees context without extra round-trips."
    )]
    #[serde(default)]
    pub(crate) summary: Option<String>,
    #[schemars(description = "Findings array [{file, line?, summary}] — session snapshot.")]
    #[serde(default)]
    pub(crate) findings: Option<Vec<serde_json::Value>>,
    #[schemars(description = "Decisions array [{summary, rationale?}] — session snapshot.")]
    #[serde(default)]
    pub(crate) decisions: Option<Vec<serde_json::Value>>,
    #[schemars(
        description = "Files touched array [{path, modified?, tokens}] — session snapshot."
    )]
    #[serde(default)]
    pub(crate) files_touched: Option<Vec<serde_json::Value>>,
    #[schemars(description = "Evidence array [{kind, action, detail}] — session snapshot.")]
    #[serde(default)]
    pub(crate) evidence: Option<Vec<serde_json::Value>>,
    #[schemars(
        description = "Continuation commit OID the recipient should build on. Verified before being accepted: must exist in the repo, and (when the item's own task/<seq> branch already exists) be reachable from it. A fabricated or unreachable OID is rejected, not silently trusted."
    )]
    #[serde(default)]
    pub(crate) last_commit: Option<String>,
    #[schemars(description = "Known blockers, if any.")]
    #[serde(default)]
    pub(crate) blockers: Option<Vec<String>>,
    #[schemars(
        description = "Escape hatch for an intentional credential handoff: skips the pre-handoff secret scan (content/description/summary/completed/remaining/facts/findings/decisions/files_touched/evidence/blockers) that otherwise rejects the call before any item/asset is written. Default false -- deny by default."
    )]
    #[serde(default)]
    pub(crate) allow_secrets: Option<bool>,
}

/// Resume a stopped foreign-agent session in this runtime: one-shot
/// "pick up that session here". Explicit `session` sends immediately via a
/// live foreign-store scan (no `insights sync` needed); omitting it picks
/// the latest session from the insights DB (needs a prior sync) and returns
/// `needs_confirm` until the pick is echoed back via `confirm_session`.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct ResumeRequest {
    #[schemars(
        description = "Foreign session id (see `agentflare insights list`). Omit to auto-pick the latest session from the exhausted agent (needs a prior `insights sync`; confirm-gated)."
    )]
    #[serde(default)]
    pub(crate) session: Option<String>,
    #[schemars(
        description = "Exhausted agent source: auto|claude_code|codex|opencode|cursor|antigravity (aliases cc/claude/oc/cursor-cli/antigravity-cli accepted). Default auto."
    )]
    #[serde(default)]
    pub(crate) from: Option<String>,
    #[schemars(
        description = "Receiving agent/runtime (default: this runtime's own identity, else opencode)"
    )]
    #[serde(default)]
    pub(crate) to: Option<String>,
    #[schemars(description = "minimal|standard|verbose|full (default standard)")]
    #[serde(default)]
    pub(crate) verbosity: Option<String>,
    #[schemars(
        description = "Echo of the auto-picked session id — confirms the pick so the send runs (no-op when session is explicit)"
    )]
    #[serde(default)]
    pub(crate) confirm_session: Option<String>,
    #[schemars(
        description = "Render the handoff markdown without publishing anything (default false)"
    )]
    #[serde(default)]
    pub(crate) dry_run: Option<bool>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct ArtifactRequest {
    #[schemars(description = "Action: delete|diff|get|list|publish|search")]
    pub(crate) action: String,
    #[schemars(description = "Artifact id")]
    #[serde(default)]
    pub(crate) id: Option<String>,
    #[schemars(description = "Display name of the artifact (publish)")]
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[schemars(
        description = "html | markdown | mermaid | diagram | text (default: text) (publish)"
    )]
    #[serde(default)]
    pub(crate) r#type: Option<String>,
    #[schemars(
        description = "Full artifact content (HTML document, markdown source, plain text, ...) (publish)"
    )]
    #[serde(default)]
    pub(crate) content: Option<String>,
    #[schemars(description = "Session ID for grouping artifacts (optional)")]
    #[serde(default)]
    pub(crate) session_id: Option<String>,
    #[schemars(
        description = "Existing artifact id to update in place — keeps the same URL and live-reloads open viewers (publish)"
    )]
    #[serde(default)]
    pub(crate) update_id: Option<String>,
    #[schemars(
        description = "Short label for this version, shown in history (e.g. \"draft\", \"final\") (publish)"
    )]
    #[serde(default)]
    pub(crate) label: Option<String>,
    #[schemars(description = "One-line description shown in the gallery (publish)")]
    #[serde(default)]
    pub(crate) description: Option<String>,
    #[schemars(description = "One or two emoji used as the page icon (publish)")]
    #[serde(default)]
    pub(crate) favicon: Option<String>,
    #[schemars(
        description = "Optimistic-concurrency guard: update only applies if the artifact's current version equals this; otherwise a version-conflict error is returned (publish)"
    )]
    #[serde(default)]
    pub(crate) base_version: Option<u32>,
    #[schemars(
        description = "Handoff envelope: agent/runtime this artifact is addressed to — for WORK PRODUCTS only; facts and decisions belong in memory (memory_remember), not artifacts (publish)"
    )]
    #[serde(default)]
    pub(crate) recipient: Option<String>,
    #[schemars(
        description = "Handoff envelope: thread this belongs to; replies reuse the sender's thread_id (publish)"
    )]
    #[serde(default)]
    pub(crate) thread_id: Option<String>,
    #[schemars(description = "Handoff envelope: artifact id this replies to (publish)")]
    #[serde(default)]
    pub(crate) reply_to: Option<String>,
    #[schemars(description = "Older version number to diff from (diff)")]
    #[serde(default)]
    pub(crate) from_version: Option<u32>,
    #[schemars(description = "Newer version number (omit for latest) (diff)")]
    #[serde(default)]
    pub(crate) to_version: Option<u32>,
    #[schemars(
        description = "Case-insensitive text to find in names, descriptions, or content (search)"
    )]
    #[serde(default)]
    pub(crate) query: Option<String>,
    #[schemars(description = "Specific version to fetch (omit for latest) (get)")]
    #[serde(default)]
    pub(crate) version: Option<u32>,
    #[schemars(
        description = "Inbox filter: only artifacts addressed to this agent/runtime (list)"
    )]
    #[serde(default)]
    pub(crate) inbox_recipient: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct OptimizeRequest {
    #[schemars(description = "Action: retrieve | list")]
    pub(crate) action: String,
    #[serde(default)]
    #[schemars(description = "Registered compression id (required for retrieve)")]
    pub(crate) id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct VentRequest {
    pub(crate) message: String,
    pub(crate) severity: Option<String>,
    pub(crate) tags: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct VentFileRequest {
    #[serde(default)]
    pub(crate) title: Option<String>,
    #[serde(default)]
    pub(crate) body: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct MemoryRequest {
    #[schemars(
        description = "Action: compact|context|curate|handoff|promote|recall|relate|remember"
    )]
    pub(crate) action: String,
    #[schemars(description = "Title of the observation (remember)")]
    #[serde(default)]
    pub(crate) title: Option<String>,
    #[schemars(
        description = "Content body of the observation (remember, curate). For remember write a retrieval card: error text/symptom + where it shows up (path/identifier) + fix location — what a future searcher would type, not display text. Vague text returns a non-blocking `warnings` array."
    )]
    #[serde(default)]
    pub(crate) content: Option<String>,
    #[schemars(
        description = "Type: decision|bugfix|discovery|pattern|learning|manual (remember, recall)"
    )]
    #[serde(default)]
    pub(crate) r#type: Option<String>,
    #[schemars(description = "Session ID to associate with")]
    #[serde(default)]
    pub(crate) session_id: Option<String>,
    #[schemars(description = "Project name")]
    #[serde(default)]
    pub(crate) project: Option<String>,
    #[schemars(description = "Stable topic key for upsert dedup (remember)")]
    #[serde(default)]
    pub(crate) topic_key: Option<String>,
    #[schemars(
        description = "Idempotency key: same key within a project is a no-op returning the existing id with status=duplicate (remember)"
    )]
    #[serde(default)]
    pub(crate) idempotency_key: Option<String>,
    #[schemars(description = "Scope: project (default) or personal (remember)")]
    #[serde(default)]
    pub(crate) scope: Option<String>,
    #[schemars(description = "Search query (FTS5 BM25); omit for recent listing (recall)")]
    #[serde(default)]
    pub(crate) query: Option<String>,
    #[schemars(description = "Direct lookup by ID (recall)")]
    #[serde(default)]
    pub(crate) id: Option<i64>,
    #[schemars(description = "Max results (default 10, max 50) (recall)")]
    #[serde(default)]
    pub(crate) limit: Option<usize>,
    #[schemars(description = "Session summary (handoff)")]
    #[serde(default)]
    pub(crate) summary: Option<String>,
    #[schemars(description = "Findings array [{file, line?, summary}] (handoff)")]
    #[serde(default)]
    pub(crate) findings: Option<Vec<serde_json::Value>>,
    #[schemars(description = "Decisions array [{summary, rationale?}] (handoff)")]
    #[serde(default)]
    pub(crate) decisions: Option<Vec<serde_json::Value>>,
    #[schemars(description = "Files touched array [{path, modified?, tokens}] (handoff)")]
    #[serde(default)]
    pub(crate) files_touched: Option<Vec<serde_json::Value>>,
    #[schemars(description = "Evidence array [{kind, action, detail}] (handoff)")]
    #[serde(default)]
    pub(crate) evidence: Option<Vec<serde_json::Value>>,
    #[schemars(description = "What's done (handoff, item #674)")]
    #[serde(default)]
    pub(crate) completed: Option<Vec<serde_json::Value>>,
    #[schemars(description = "What's left for the receiver (handoff, item #674)")]
    #[serde(default)]
    pub(crate) remaining: Option<Vec<serde_json::Value>>,
    #[schemars(description = "Foreign source ref, e.g. claude_code:<session-id> (handoff)")]
    #[serde(default)]
    pub(crate) source_ref: Option<String>,
    #[schemars(description = "Field names knowingly dropped from this handoff")]
    #[serde(default)]
    pub(crate) dropped_fields: Option<Vec<String>>,
    #[schemars(description = "Source observation ID (relate)")]
    #[serde(default)]
    pub(crate) source_id: Option<i64>,
    #[schemars(description = "Target observation ID (relate)")]
    #[serde(default)]
    pub(crate) target_id: Option<i64>,
    #[schemars(
        description = "Relation: related|compatible|scoped|conflicts_with|supersedes|not_conflict (relate)"
    )]
    #[serde(default)]
    pub(crate) relation: Option<String>,
    #[schemars(description = "Reason for the relation (relate)")]
    #[serde(default)]
    pub(crate) reason: Option<String>,
    #[schemars(description = "Supporting observation IDs, at least one (promote)")]
    #[serde(default)]
    pub(crate) evidence_ids: Option<Vec<i64>>,
    #[schemars(
        description = "Stored terminal workflow run UUID backing this promotion; must belong to the requested project (promote)"
    )]
    #[serde(default)]
    pub(crate) run_id: Option<String>,
    #[schemars(description = "Confidence score 0.0..1.0 (relate; required for promote)")]
    #[serde(default)]
    pub(crate) confidence: Option<f64>,
    #[schemars(description = "Pin status (curate pin/unpin actions)")]
    #[serde(default)]
    pub(crate) pinned: Option<bool>,
    #[schemars(description = "Sub-action for curate: update|delete|pin|unpin")]
    #[serde(default)]
    pub(crate) curate_action: Option<String>,
    #[schemars(description = "Target fraction of lines to keep (0.0-1.0, compact)")]
    #[serde(default)]
    pub(crate) compression_ratio: Option<f64>,
    #[schemars(description = "Keep N most recent messages verbatim (compact)")]
    #[serde(default)]
    pub(crate) preserve_recent: Option<usize>,
    #[schemars(description = "Scorer backend: fts5 (compact)")]
    #[serde(default)]
    pub(crate) scorer: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct FlareDocsRequest {
    #[schemars(description = "Action: search|get|list|refresh")]
    pub(crate) action: String,
    #[schemars(description = "Search query text (search)")]
    #[serde(default)]
    pub(crate) query: Option<String>,
    #[schemars(description = "Document id returned by search/list (get)")]
    #[serde(default)]
    pub(crate) id: Option<String>,
    #[schemars(description = "Package/crate name to fetch or refresh (get, refresh)")]
    #[serde(default)]
    pub(crate) package: Option<String>,
    #[schemars(
        description = "Registry to look the package up in: rust (docs.rs, default), npm (npmjs.org, with @types fallback), or python (PyPI, with typeshed fallback). Scoped names like \"@types/node\" are treated as npm automatically."
    )]
    #[serde(default)]
    pub(crate) ecosystem: Option<String>,
    #[schemars(
        description = "Version requirement, e.g. \"latest\" or an exact semver (get, refresh); defaults to \"latest\""
    )]
    #[serde(default)]
    pub(crate) version: Option<String>,
    #[schemars(
        description = "Max results to return; search caps at 50 and defaults to 10, list caps at 500 and defaults to 100"
    )]
    #[serde(default)]
    pub(crate) limit: Option<usize>,
    #[schemars(
        description = "Documents to skip before the page (list); defaults to 0. Pair with `limit` and the returned `total` to walk a cache larger than one page"
    )]
    #[serde(default)]
    pub(crate) offset: Option<usize>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct GitHubRequest {
    #[schemars(
        description = "Action: pr_create|pr_list|pr_get|pr_status|pr_wait|pr_merge|pr_comment|pr_request_review|issue_create|issue_list|issue_get|issue_comment|issue_close|issue_label|bridge_queue_status|release_list|release_get|release_latest|release_create|run_list|run_get|run_rerun|workflow_dispatch"
    )]
    pub(crate) action: String,
    #[schemars(description = "owner/repo (default: resolved from the current repo's origin)")]
    #[serde(default)]
    pub(crate) repo: Option<String>,
    #[schemars(
        description = "PR number (pr_get, pr_status, pr_wait, pr_merge, pr_comment, pr_request_review)"
    )]
    #[serde(default)]
    pub(crate) number: Option<u64>,
    #[schemars(description = "PR title (pr_create)")]
    #[serde(default)]
    pub(crate) title: Option<String>,
    #[schemars(description = "Head branch (pr_create)")]
    #[serde(default)]
    pub(crate) head: Option<String>,
    #[schemars(description = "Base branch (pr_create)")]
    #[serde(default)]
    pub(crate) base: Option<String>,
    #[schemars(description = "Body / comment text (pr_create, pr_comment)")]
    #[serde(default)]
    pub(crate) body: Option<String>,
    #[schemars(description = "State filter for pr_list: open|closed|all (default open)")]
    #[serde(default)]
    pub(crate) state: Option<String>,
    #[schemars(description = "Merge method for pr_merge: merge|squash|rebase (default merge)")]
    #[serde(default)]
    pub(crate) merge_method: Option<String>,
    #[schemars(
        description = "pr_merge: the head commit SHA you last saw (pr_get/pr_status/pr_wait report it as head_sha). The merge is refused if the PR head has moved since; omit to pin to the head read at merge time"
    )]
    #[serde(default)]
    pub(crate) head_sha: Option<String>,
    #[schemars(description = "Reviewer logins (pr_request_review)")]
    #[serde(default)]
    pub(crate) reviewers: Option<Vec<String>>,
    #[schemars(description = "Labels (issue_create, issue_label)")]
    #[serde(default)]
    pub(crate) labels: Option<Vec<String>>,
    #[schemars(description = "Assignee logins (issue_create)")]
    #[serde(default)]
    pub(crate) assignees: Option<Vec<String>>,
    #[schemars(description = "Release id (release_get)")]
    #[serde(default)]
    pub(crate) release_id: Option<u64>,
    #[schemars(description = "Git tag (release_create)")]
    #[serde(default)]
    pub(crate) tag: Option<String>,
    #[schemars(description = "Release name (release_create)")]
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[schemars(
        description = "Open as a draft (pr_create) / mark release as draft (release_create); default false"
    )]
    #[serde(default)]
    pub(crate) draft: Option<bool>,
    #[schemars(description = "Mark release as prerelease (release_create, default false)")]
    #[serde(default)]
    pub(crate) prerelease: Option<bool>,
    #[schemars(description = "Workflow run id (run_get, run_rerun)")]
    #[serde(default)]
    pub(crate) run_id: Option<u64>,
    #[schemars(description = "Branch filter for run_list")]
    #[serde(default)]
    pub(crate) branch: Option<String>,
    #[schemars(description = "Workflow file name or id (workflow_dispatch)")]
    #[serde(default)]
    pub(crate) workflow: Option<String>,
    #[schemars(
        description = "Git ref to dispatch against (workflow_dispatch, default: repo default branch)"
    )]
    #[serde(default)]
    pub(crate) git_ref: Option<String>,
    #[schemars(description = "JSON inputs object for workflow_dispatch")]
    #[serde(default)]
    pub(crate) inputs: Option<serde_json::Value>,
    #[schemars(
        description = "ISO8601 timestamp — pr_status only returns comments newer than this (GitHub filters server-side); omit for full history"
    )]
    #[serde(default)]
    pub(crate) since: Option<String>,
    #[schemars(
        description = "pr_wait: max seconds to block polling checks before returning (default 60, capped at 120) — if still pending, call pr_wait again"
    )]
    #[serde(default)]
    pub(crate) wait_secs: Option<u64>,
    #[schemars(description = "pr_wait: seconds between check polls (default 10, min 3)")]
    #[serde(default)]
    pub(crate) poll_interval_secs: Option<u64>,
}

/// All local artifact backends (flared, another session, or our own
/// owned server) bind loopback-only — never advertise anything else.
pub(crate) const LOCAL_HOST: &str = "127.0.0.1";
/// flared's default HTTP port; its artifact routes live under /artifacts.
pub(crate) const FLARED_DEFAULT_PORT: u16 = 35273;
pub(crate) const FLARED_ARTIFACTS_PATH: &str = "/artifacts/";

/// flared's HTTP port: honor a `port` override in its config.toml when
/// readable (a `--port` CLI override is invisible here and lands on the
/// fixed-port fallback chain); default otherwise.
pub(crate) fn flared_port() -> u16 {
    dirs::config_dir()
        .map(|dir| dir.join("flared").join("config.toml"))
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| parse_flared_port(&text))
        .unwrap_or(FLARED_DEFAULT_PORT)
}

/// Extract the top-level `port` key from flared's config.toml text — a
/// minimal scan that avoids a toml dependency for one key. Absent or
/// malformed values -> None.
pub(crate) fn parse_flared_port(text: &str) -> Option<u16> {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            // TOML top-level keys end at the first table header
            return None;
        }
        if let Some(rest) = line.strip_prefix("port")
            && let Some(value) = rest.trim_start().strip_prefix('=')
        {
            return value
                .trim()
                .split(|c: char| c == '#' || c.is_whitespace())
                .next()
                .and_then(|v| v.parse().ok());
        }
    }
    None
}

/// How artifact pages reach the browser for this process.
pub(crate) enum ArtifactBackend {
    /// This process owns the listener.
    Owned(agentflare_artifacts::ArtifactServer),
    /// Another process serves the shared store: flared under /artifacts on
    /// its fixed port, or an earlier session's root-mounted server.
    External { port: u16, path: &'static str },
}

impl ArtifactBackend {
    /// Base URL artifact links hang off (no trailing slash).
    pub(crate) fn base_url(&self) -> String {
        match self {
            ArtifactBackend::Owned(server) => server.base_url(),
            ArtifactBackend::External { port, path } => {
                format!("http://{LOCAL_HOST}:{port}{}", path.trim_end_matches('/'))
            }
        }
    }
}

// --- agentflare-backend MCP tools -----------------------------------------
//
// Workspace is fully hidden: exactly one per system, auto-created lazily on
// first use. Project is Vercel-style auto-linked:
// `.agentflare/project.json` at the repo root maps this checkout to
// a project, created on first use and re-linked (never duplicated — see
// `resolve_project`) if the link file goes missing. Neither workspace_id nor
// project_id is ever an MCP-exposed parameter; every tool resolves
// both from cwd/git context.

/// The `.agentflare/project.json` link file's shape.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct ProjectLink {
    pub(crate) workspace_id: String,
    pub(crate) project_id: String,
    pub(crate) identifier: String,
}

/// Default 4h — item claims are plausibly longer-running than
/// `src/claims.rs`'s 30-min GitHub-issue-claim default, hence a separate env
/// var rather than sharing `AGENTFLARE_CLAIM_TTL_SECS`.
pub(crate) fn backend_claim_ttl_secs() -> i64 {
    std::env::var("AGENTFLARE_BACKEND_CLAIM_TTL_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(14400) as i64
}

// Re-exported from agentflare_bin_lib (mcp feature); canonical docs live there.
pub(crate) use agentflare_bin_lib::errors::map_backend_err;

/// Maps a `GitHubError` to MCP `ErrorData`: client/auth mistakes become
/// `invalid_params`, transport/parse failures become `internal_error`.
pub(crate) fn to_mcp_error(err: crate::github::GitHubError) -> ErrorData {
    let msg = err.to_string();
    if crate::github::mcp::is_client_error(&err) {
        ErrorData::invalid_params(msg, None)
    } else {
        ErrorData::internal_error(msg, None)
    }
}

/// 24 random bytes, hex-encoded — used as a webhook's HMAC signing secret
/// when the caller doesn't supply one.
pub(crate) fn generate_webhook_secret() -> String {
    use rand::Rng;
    let bytes: [u8; 24] = rand::thread_rng().r#gen();
    hex::encode(bytes)
}

pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    use base64::engine::general_purpose;
    general_purpose::STANDARD.encode(bytes)
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct ItemRequest {
    #[schemars(
        description = "Action: create|get|list|search|update|update_state|delete|claim|heartbeat|release|done|check_merge|cancel|add_label|remove_label|add_relation|remove_relation|list_relations|redispatch|review_result|submit_plan|approve_plan|reject_plan|groom|standup|health|doctor|status|clear_parent|clear_start_date|clear_due_date. Use clear_parent with id to detach an item from its parent"
    )]
    pub(crate) action: String,
    #[schemars(
        description = "Item ID (UUID or numeric sequence_id) — required for get, update, update_state, delete, claim, heartbeat, release, done, check_merge, add_label, remove_label, add_relation, remove_relation, list_relations, redispatch, submit_plan, approve_plan, reject_plan, status, clear_parent, clear_start_date, clear_due_date"
    )]
    #[serde(default)]
    pub(crate) id: Option<String>,
    #[schemars(description = "Item name/title (required for create)")]
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[schemars(
        description = "State ID (create, update_state); omit to use the project's default (Backlog) state. For update_state, use state_name or state_group instead if you don't know the id — mutually exclusive with them"
    )]
    #[serde(default)]
    pub(crate) state_id: Option<String>,
    #[schemars(
        description = "State name, case-insensitive exact match (update_state only), e.g. \"Backlog\" — an alternative to state_id when you don't know the opaque id. Mutually exclusive with state_id and state_group"
    )]
    #[serde(default)]
    pub(crate) state_name: Option<String>,
    #[schemars(description = "Markdown description body (create, update)")]
    #[serde(default)]
    pub(crate) description: Option<String>,
    #[schemars(description = "Priority: none|low|medium|high|urgent (create, update)")]
    #[serde(default)]
    pub(crate) priority: Option<String>,
    #[schemars(
        description = "Parent item ID or sequence_id, for sub-items (create, update). Prefer action=clear_parent with id to detach an item from its parent. On update, an empty or whitespace-only string also detaches; omitting parent_id leaves it unchanged"
    )]
    #[serde(default)]
    pub(crate) parent_id: Option<String>,
    #[schemars(
        description = "Agent ID to assign (create, update), or to filter by (list — matches items assigned to this agent plus unassigned ones, sorted open+assigned-to-you first). redispatch: optional override — omit to reuse the item's existing assignee_agent"
    )]
    #[serde(default)]
    pub(crate) assignee_agent: Option<String>,
    #[schemars(
        description = "Domain-specific fields as a JSON object (create, update). Set {\"size\": \"S\"|\"M\"|\"L\"} so `groom` can score effort instead of reporting the item unestimated. On update the object is MERGED into the item's stored metadata: keys you send overwrite, keys you omit are kept (size, task_type, pr, plan_*, model, ...), and a key sent as JSON null is deleted — e.g. {\"pr\": null} clears the tracked PR."
    )]
    #[serde(default)]
    pub(crate) metadata: Option<serde_json::Value>,
    #[schemars(
        description = "Start date as a Unix timestamp in seconds (create, update). Validated against due_date (start_date <= due_date) whenever both are set on the item."
    )]
    #[serde(default)]
    pub(crate) start_date: Option<i64>,
    #[schemars(
        description = "Due date as a Unix timestamp in seconds (create, update). Validated against start_date (start_date <= due_date) whenever both are set on the item. `groom` also derives `overdue` from this."
    )]
    #[serde(default)]
    pub(crate) due_date: Option<i64>,
    #[schemars(description = "Label IDs to attach on creation (create)")]
    #[serde(default)]
    pub(crate) label_ids: Option<Vec<String>>,
    #[schemars(description = "Item IDs this item depends on (create)")]
    #[serde(default)]
    pub(crate) dependency_ids: Option<Vec<String>>,
    #[schemars(
        description = "Label ID (add_label, remove_label) — mutually exclusive with label_name; use label_name instead if you don't know the id"
    )]
    #[serde(default)]
    pub(crate) label_id: Option<String>,
    #[schemars(
        description = "Label name (add_label, remove_label) — an alternative to label_id when you don't know the opaque id; label names are unique per project so no lookup-then-list round trip is needed. Mutually exclusive with label_id."
    )]
    #[serde(default)]
    pub(crate) label_name: Option<String>,
    #[schemars(
        description = "Relation type: blocks|duplicate|relates_to (add_relation, remove_relation; list_relations optional filter — omit to return all three types). blocks is directional: add_relation id=X related_item_id=Y relation_type=blocks records that X depends on Y (Y blocks X). duplicate and relates_to are symmetric. list_relations on X returns what X depends on for blocks."
    )]
    #[serde(default)]
    pub(crate) relation_type: Option<String>,
    #[schemars(
        description = "The other item ID (UUID or numeric sequence_id) for add_relation/remove_relation. For blocks, this is what `id` depends on: add_relation id=X related_item_id=Y relation_type=blocks records that X depends on Y. list_relations on X returns that dependency."
    )]
    #[serde(default)]
    pub(crate) related_item_id: Option<String>,
    #[schemars(
        description = "Filter by state group (list): one of backlog|unstarted|started|in_review|completed|cancelled|triage|needs_input, or a comma-separated list (e.g. \"backlog,unstarted,started\") to match any. Also usable as a target for update_state (single group only) — an alternative to state_id/state_name; errors if zero or more than one state in the project shares that group. Mutually exclusive with state_id and state_name for update_state"
    )]
    #[serde(default)]
    pub(crate) state_group: Option<String>,
    #[schemars(
        description = "Max items to return (list: omit for 50, capped at 500; search: omit for 20, capped at 1000; groom: omit for 15, capped at 200; status: max daemon log lines, omit for 20, capped at 200)"
    )]
    #[serde(default)]
    pub(crate) limit: Option<i64>,
    #[schemars(
        description = "Items to skip before applying limit (list); default 0. `list`'s response includes `next_offset`/`prev_offset` — pass those back here to page forward/backward"
    )]
    #[serde(default)]
    pub(crate) offset: Option<i64>,
    #[schemars(description = "FTS5 search query (search)")]
    #[serde(default)]
    pub(crate) query: Option<String>,
    #[schemars(
        description = "Days since updated_at before an item counts as stale/stuck (groom: default 14; standup/health: default 7). Also used by doctor as the worktree-staleness threshold (default 14)."
    )]
    #[serde(default)]
    pub(crate) staleness_days: Option<i64>,
    #[schemars(
        description = "Now-bucket size (groom only) — when set, additionally buckets the shortlist into now/next/later/needs_estimation for sprint planning"
    )]
    #[serde(default)]
    pub(crate) capacity: Option<i64>,
    #[schemars(
        description = "Hours back a completed item counts as \"done\" (standup); default 24"
    )]
    #[serde(default)]
    pub(crate) cutoff_hours: Option<i64>,
    #[schemars(description = "Trailing weekly windows for velocity (health); default 4, max 52")]
    #[serde(default)]
    pub(crate) window_weeks: Option<i64>,
    #[schemars(
        description = "done only: push the branch and open a PR (default true, matching prior behavior). Set false to mark the item done without publishing anything — e.g. when the fix isn't ready to ship yet."
    )]
    #[serde(default)]
    pub(crate) push: Option<bool>,
    #[schemars(
        description = "done only: markdown summary of what changed and why — becomes the PR body when a PR opens (falls back to a generic placeholder if omitted). Write this before calling done, not after."
    )]
    #[serde(default)]
    pub(crate) summary: Option<String>,
    #[schemars(
        description = "Project override — a project name (case-insensitive) or UUID in the linked workspace. Honored ONLY by the read-only reporting actions groom|standup|health, for portfolio roll-ups; every other action always uses the repo's linked project. Use `project action=list` to enumerate valid targets."
    )]
    #[serde(default)]
    pub(crate) project: Option<String>,
    #[schemars(
        description = "doctor only: also delete clean stale/orphaned worktrees (never the main worktree, and never a dirty one unless `force` is set). Default false: scan-only."
    )]
    #[serde(default)]
    pub(crate) reclaim: Option<bool>,
    #[schemars(
        description = "redispatch only: keep `metadata.pr` unconditionally. By default the tracked PR is kept while it is still open on GitHub (or GitHub is unreachable) and cleared only once merged, closed or missing"
    )]
    #[serde(default)]
    pub(crate) keep_pr: Option<bool>,
    #[schemars(
        description = "doctor: with reclaim=true, also delete lanes flagged dirty (uncommitted changes). Default false. Refused when `worktree` is omitted (an unscoped force-reclaim force-deletes EVERY dirty lane in the repo, including other agents' uncommitted work) unless `repo_wide=true` explicitly confirms repo-wide intent. release|done|check_merge: override another owner's live (unexpired) claim — requires `force_reason`, and is refused unless the owner's job is confirmed dead, a terminal `agentflare work — failed` comment was posted since the claim was taken, or the caller is on the item's branch with HEAD pushed and its PR passing/merged. check_merge additionally promotes a not-in_review item whose PR is merged. Every override is logged as an audit comment."
    )]
    #[serde(default)]
    pub(crate) force: Option<bool>,
    #[schemars(
        description = "release|done|check_merge: why the claim is being force-overridden — required whenever force=true; recorded in the audit comment alongside the prior owner."
    )]
    #[serde(default)]
    pub(crate) force_reason: Option<String>,
    #[schemars(
        description = "doctor only: with reclaim=true, scope reclaim to a single lane by name (e.g. \"task/110\") or its worktree path. Always pass this alongside `force=true` to fix ONE broken worktree; omit only for a genuine repo-wide sweep."
    )]
    #[serde(default)]
    pub(crate) worktree: Option<String>,
    #[schemars(
        description = "doctor only: explicit confirmation that an unscoped `force=true` reclaim may delete EVERY dirty lane repo-wide. Required (true) whenever `reclaim=true` + `force=true` and `worktree` is omitted — the call is refused otherwise, since that combination would otherwise silently delete other agents' uncommitted work (2026-08-16 incident). Ignored when `worktree` is set or `force` is false."
    )]
    #[serde(default)]
    pub(crate) repo_wide: Option<bool>,
    #[schemars(
        description = "Asset id containing the plan content (submit_plan; required) — upload via the existing asset/handoff attachment path first, then pass its id here. On create/update, passing this alongside a gating `metadata.plan_required`/`plan_approver` actually submits the plan in the same call — it's stored as `plan_asset_id` and `plan_status` is set to \"pending\", exactly like a follow-up `submit_plan` would, which also satisfies the plan-gate-claimability check even with no assignee_agent set"
    )]
    #[serde(default)]
    pub(crate) plan_asset_id: Option<String>,
    #[schemars(
        description = "Who approves this item's plan: \"human\" (fires a channel approve-card) or \"agent\" (any agent may call approve_plan directly). Read directly by submit_plan; on create/update, set it inside `metadata` as {\"plan_approver\": \"...\"} instead"
    )]
    #[serde(default)]
    pub(crate) plan_approver: Option<String>,
    #[schemars(
        description = "Reason text (reject_plan; also accepted as `note` for review_result)"
    )]
    #[serde(default)]
    pub(crate) reason: Option<String>,
    #[schemars(
        description = "review_result: the review thread id the result is for, exactly as the dispatch task listed it (a GraphQL `PRRT_...` node id). An id that is not a thread on the PR (a finding from the review body, outside the diff) is reported in one PR-level comment instead of a thread reply."
    )]
    #[serde(default)]
    pub(crate) thread_id: Option<String>,
    #[schemars(
        description = "review_result: fixed|not_valid|out_of_scope|skipped. `fixed` needs `sha`; `skipped` is only for findings the task marked optional."
    )]
    #[serde(default)]
    pub(crate) outcome: Option<String>,
    #[schemars(
        description = "review_result (fixed only): the full sha of the commit carrying the fix -- the supervisor replies on the thread only once this commit is on the PR branch."
    )]
    #[serde(default)]
    pub(crate) sha: Option<String>,
    #[schemars(
        description = "review_result: one or two sentences -- what changed (fixed), or why the finding stays as is (not_valid/out_of_scope/skipped). Quoted verbatim in the thread reply."
    )]
    #[serde(default)]
    pub(crate) note: Option<String>,
    #[schemars(description = "review_result (fixed): the name of the test covering the fix.")]
    #[serde(default)]
    pub(crate) test: Option<String>,
    #[schemars(
        description = "Structural filter (list, search): true = only unassigned items, false = only assigned items, omit = no filter. Combinable with blocked/has_comments/stale_claim/unestimated. Every returned row carries this and the other annotation flags regardless of whether the filter is set."
    )]
    #[serde(default)]
    pub(crate) unassigned: Option<bool>,
    #[schemars(
        description = "Structural filter (list, search): true = only items with at least one open (non-completed/cancelled) dependency, false = only unblocked items, omit = no filter. Combinable with the other structural filters."
    )]
    #[serde(default)]
    pub(crate) blocked: Option<bool>,
    #[schemars(
        description = "Structural filter (list, search): true = only items with at least one comment, false = only items with none, omit = no filter. Combinable with the other structural filters."
    )]
    #[serde(default)]
    pub(crate) has_comments: Option<bool>,
    #[schemars(
        description = "Structural filter (list, search): true = only items whose claim lease has expired past its TTL with no live session holding it, false = only items with no stale claim, omit = no filter. Combinable with the other structural filters."
    )]
    #[serde(default)]
    pub(crate) stale_claim: Option<bool>,
    #[schemars(
        description = "Structural filter (list, search): true = only items missing metadata.size, false = only sized items, omit = no filter. Combinable with the other structural filters."
    )]
    #[serde(default)]
    pub(crate) unestimated: Option<bool>,
    #[schemars(
        description = "release only: keep the item's worktree after releasing the claim (default false). Used by daemon orphan-restart reconcile so a clean mid-work checkout survives for rediscovery (item #322); plain abandon releases still clean (item #335)."
    )]
    #[serde(default)]
    pub(crate) preserve_worktree: Option<bool>,
}

/// Decision-support signals computed server-side for a batch of items —
/// originally `groom`-only (staleness, blocking, fan-in, near-duplicates,
/// size/estimation), now shared with `list`/`search` via
/// `mcp_server::item::compute_annotations` so a caller filtering on e.g.
/// "unassigned AND blocked" gets it in one call instead of `list` + N ×
/// `get`. `has_comments`/`stale_claim` are new relative to `groom`'s
/// original set. `#[serde(flatten)]`ed into each row type so the JSON shape
/// is unchanged from when these fields lived directly on `GroomItem`.
#[derive(Debug, serde::Serialize)]
pub(crate) struct ItemAnnotations {
    pub(crate) stale: bool,
    pub(crate) unassigned: bool,
    /// True when `due_date` is in the past and the item's state group isn't
    /// completed/cancelled — a done-but-late item isn't "overdue" anymore.
    pub(crate) overdue: bool,
    /// Parsed from `metadata.size` ("S"|"M"|"L"); `None` when absent — see `unestimated`.
    pub(crate) size: Option<String>,
    /// True when `metadata.size` is missing — add a size label to enable real RICE scoring.
    pub(crate) unestimated: bool,
    /// IDs this item depends on that are still open (not completed/cancelled).
    pub(crate) blocked_by: Vec<String>,
    /// How many other items declare a dependency on this one.
    pub(crate) depended_on_by_count: i64,
    /// Other items in the same batch with a near-identical name (token-Jaccard ≥ 0.5).
    pub(crate) possible_duplicates: Vec<String>,
    /// True when this item has a confirmed `duplicate` relation on file
    /// (persisted via `add_relation`), distinct from the unconfirmed
    /// name-similarity heuristic in `possible_duplicates`.
    pub(crate) confirmed_duplicate: bool,
    /// True when the item has at least one comment (`comment::count_by_items`).
    pub(crate) has_comments: bool,
    /// True when the item's claim lease is past its TTL with no live session
    /// holding it (`claim::list_all`).
    pub(crate) stale_claim: bool,
}

/// Lean per-item projection for `item(list)`/`item(search)` — the raw
/// 19-field `Item` (full description/metadata/timestamps) is what `get`
/// returns; these only need enough to triage, plus the same annotation
/// flags `groom` computes (flattened in), and resolve the opaque `state_id`
/// into a readable name.
#[derive(Debug, serde::Serialize)]
pub(crate) struct ItemSummary {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) state: String,
    pub(crate) state_group: String,
    pub(crate) priority: String,
    pub(crate) assignee_agent: Option<String>,
    pub(crate) parent_id: Option<String>,
    pub(crate) sequence_id: i64,
    pub(crate) updated_at: i64,
    pub(crate) due_date: Option<i64>,
    #[serde(flatten)]
    pub(crate) annotations: ItemAnnotations,
}

/// `item(list)`'s response envelope — carries `next_offset`/`prev_offset` so
/// a caller paging through a large project can navigate by re-sending the
/// given offset as-is, rather than re-deriving it from `total`/`limit`.
#[derive(Debug, serde::Serialize)]
pub(crate) struct ItemListPage {
    pub(crate) items: Vec<ItemSummary>,
    /// Count matching the filters, before this page's offset/limit were applied.
    pub(crate) total: usize,
    pub(crate) offset: usize,
    pub(crate) limit: usize,
    /// Pass as `offset` on the next call for the next page; `null` on the last page.
    pub(crate) next_offset: Option<usize>,
    /// Pass as `offset` on the next call for the previous page; `null` on the first page.
    pub(crate) prev_offset: Option<usize>,
}

/// `item(search)`'s response envelope — no offset paging (search ranks by
/// BM25 relevance, capped by `limit`), but `total` still reports how many
/// of the ranked/fetched results matched the structural filters, for parity
/// with `list`'s envelope.
#[derive(Debug, serde::Serialize)]
pub(crate) struct ItemSearchPage {
    pub(crate) items: Vec<ItemSummary>,
    pub(crate) total: usize,
}

/// One shortlisted item plus the decision-support signals `groom` computes
/// server-side (staleness, blocking, fan-in, near-duplicates) so the caller
/// doesn't have to re-derive them by eyeballing timestamps and free text.
#[derive(Debug, serde::Serialize)]
pub(crate) struct GroomItem {
    pub(crate) id: String,
    pub(crate) sequence_id: i64,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) state: String,
    pub(crate) state_group: String,
    pub(crate) priority: String,
    pub(crate) assignee_agent: Option<String>,
    pub(crate) updated_at: i64,
    pub(crate) due_date: Option<i64>,
    #[serde(flatten)]
    pub(crate) annotations: ItemAnnotations,
}

/// One-call groom result: priority+staleness-ranked shortlist with all the
/// flags a human/agent needs to make pull-next decisions, computed in Rust
/// instead of costing N `get` round trips + manual LLM staleness/dup checks.
#[derive(Debug, serde::Serialize)]
pub(crate) struct GroomResponse {
    pub(crate) staleness_days: i64,
    pub(crate) stale_count: usize,
    pub(crate) unassigned_count: usize,
    pub(crate) unestimated_count: usize,
    pub(crate) items: Vec<GroomItem>,
    /// Top unassigned, not-stale, unblocked items from the shortlist.
    pub(crate) pull_next: Vec<String>,
    /// Only populated when the `capacity` request field is set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) now: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) next: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) later: Option<Vec<String>>,
    /// Unestimated items — excluded from now/next/later, can't be planned yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) needs_estimation: Option<Vec<String>>,
}

/// Lean per-item row for `standup` — no description, matches `ItemSummary`'s
/// thin-projection philosophy since standup doesn't need item bodies.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct StandupItem {
    pub(crate) id: String,
    pub(crate) sequence_id: i64,
    pub(crate) name: String,
    pub(crate) priority: String,
    pub(crate) assignee_agent: Option<String>,
    pub(crate) updated_at: i64,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct StandupGroup {
    /// The literal string "unassigned" when `assignee_agent` is null.
    pub(crate) assignee: String,
    pub(crate) items: Vec<StandupItem>,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct StandupResponse {
    pub(crate) cutoff_hours: i64,
    pub(crate) stuck_days: i64,
    pub(crate) done: Vec<StandupItem>,
    pub(crate) done_count: usize,
    pub(crate) in_progress: Vec<StandupGroup>,
    pub(crate) in_progress_count: usize,
    pub(crate) stuck: Vec<StandupItem>,
    pub(crate) stuck_count: usize,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct VelocityWeek {
    pub(crate) week_start: i64,
    pub(crate) week_end: i64,
    pub(crate) completed_count: usize,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct HealthResponse {
    pub(crate) window_weeks: i64,
    /// Oldest → newest.
    pub(crate) velocity: Vec<VelocityWeek>,
    /// "up" | "down" | "flat" — last window vs. the one before it.
    pub(crate) velocity_trend: String,
    pub(crate) wip_count: usize,
    pub(crate) wip: Vec<StandupItem>,
    pub(crate) stuck_days: i64,
    pub(crate) stuck_count: usize,
    pub(crate) stuck: Vec<StandupItem>,
    /// Items handed between different agents ≥2× in the window, from the
    /// persisted assignment log (see `bottleneck_note` for the history-start
    /// caveat).
    pub(crate) bottlenecks: Vec<String>,
    pub(crate) bottleneck_note: String,
}

/// `item(action="status")`'s PR summary — a serializable flattening of
/// `crate::worktree::PrCiStatus` (which itself doesn't derive `Serialize`).
/// `number`/`url` are filled from `crate::worktree::pr_number_from_metadata`
/// as a fallback whenever the CI-status variant itself doesn't carry a PR
/// number (`Merged`/`Pending`/`Unknown`), so a merged-but-not-yet-`check_merge`d
/// item still gets a clickable link.
#[derive(Debug, Default, serde::Serialize)]
pub(crate) struct PrStatusSummary {
    /// "merged" | "failing" | "pending" | "passing" | "behind" | "conflicting" | "unknown"
    /// ("unknown" also covers "no PR found" -- see `PrCiStatus`'s own doc comment).
    pub(crate) status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) number: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) url: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) checks: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) labels: Vec<String>,
}

/// `item(action="status")`'s one-call response: item state + its most recent
/// dispatch job + PR CI status + recent daemon-log lines mentioning it --
/// the aggregator item #298 asked for, replacing `get` + `workflow status` +
/// `check_merge` + a manual `agentflare daemon logs | grep` with one call.
#[derive(Debug, serde::Serialize)]
pub(crate) struct ItemStatusResponse {
    pub(crate) id: String,
    pub(crate) sequence_id: i64,
    pub(crate) name: String,
    pub(crate) state: String,
    pub(crate) state_group: String,
    pub(crate) priority: String,
    pub(crate) assignee_agent: Option<String>,
    pub(crate) updated_at: i64,
    /// The most recent dispatch job for this item (by `created_at`), or
    /// `None` if it's never been dispatched. Carries its own
    /// `stdout_path`/`stderr_path` for the agent's own work log --
    /// deliberately separate from `log_lines` below, which is the
    /// supervisor/daemon's log, not the dispatched agent's output.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) job: Option<agentflare_jobs::JobInfo>,
    pub(crate) pr: PrStatusSummary,
    /// Why dispatch is not progressing, derived from the same checks the
    /// supervisor makes (`{"kind": ...}` objects; empty when nothing blocks).
    pub(crate) blocked_by: Vec<serde_json::Value>,
    /// Recent lines from the daemon's own log (`crate::daemon::daemon_log_path`)
    /// that mention this item's id or `#<sequence_id>`, oldest first.
    pub(crate) log_lines: Vec<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct CommentRequest {
    #[schemars(description = "Action: create|edit|delete|list")]
    pub(crate) action: String,
    #[schemars(description = "Item ID to comment on (required for create, list)")]
    #[serde(default)]
    pub(crate) item_id: Option<String>,
    #[schemars(description = "Comment ID (required for edit, delete)")]
    #[serde(default)]
    pub(crate) id: Option<String>,
    #[schemars(description = "Comment body text (required for create, edit)")]
    #[serde(default)]
    pub(crate) body: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct MessageRequest {
    #[schemars(description = "Action: send|list|inbox|read|whoami|history")]
    pub(crate) action: String,
    #[schemars(
        description = "Recipient (send): a session key from action=list, a unique session name, item:<id> (whoever is working that item; also recorded as an item comment), agent:<name> (every live session of that agent), team:<name> (every live session launched with --team <name>, except you), or * (every live session). (history): the address or session key whose messages to list, e.g. team:alpha (default: your own key)"
    )]
    #[serde(default)]
    pub(crate) to: Option<String>,
    #[schemars(description = "Message text (send), at most 16KB")]
    #[serde(default)]
    pub(crate) body: Option<String>,
    #[schemars(description = "Id of the message this answers (send)")]
    #[serde(default)]
    pub(crate) reply_to: Option<i64>,
    #[schemars(
        description = "Priority (send): important (default; delivered at the next tool call), status (delivered at turn boundaries, or mid-turn once 3 pile up), fyi (never interrupts; read via inbox or at session start)"
    )]
    #[serde(default)]
    pub(crate) marker: Option<String>,
    #[schemars(description = "Only messages with id greater than this (history)")]
    #[serde(default)]
    pub(crate) after: Option<i64>,
    #[schemars(description = "Message ids to mark read (read)")]
    #[serde(default)]
    pub(crate) ids: Option<Vec<i64>>,
    #[schemars(description = "Only unread messages (inbox; default true)")]
    #[serde(default)]
    pub(crate) unread_only: Option<bool>,
    #[schemars(description = "Max messages returned (inbox; default 20, max 100)")]
    #[serde(default)]
    pub(crate) limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct LabelRequest {
    #[schemars(description = "Action: create|list|update|delete")]
    pub(crate) action: String,
    #[schemars(description = "Label ID (required for update, delete)")]
    #[serde(default)]
    pub(crate) id: Option<String>,
    #[schemars(description = "Label name (required for create; optional for update)")]
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[schemars(description = "Hex color, e.g. #F59E0B (create, update)")]
    #[serde(default)]
    pub(crate) color: Option<String>,
    #[schemars(description = "Parent label ID for nesting/grouping (create)")]
    #[serde(default)]
    pub(crate) parent_id: Option<String>,
    #[schemars(description = "Sort order for manual ordering (create, update)")]
    #[serde(default)]
    pub(crate) sort_order: Option<f64>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct WebhookRequest {
    #[schemars(description = "Action: create|list|delete")]
    pub(crate) action: String,
    #[schemars(description = "Webhook ID (required for delete)")]
    #[serde(default)]
    pub(crate) id: Option<String>,
    #[schemars(description = "HTTPS/HTTP URL to deliver events to (required for create)")]
    #[serde(default)]
    pub(crate) url: Option<String>,
    #[schemars(description = "HMAC signing secret; auto-generated if omitted (create)")]
    #[serde(default)]
    pub(crate) secret: Option<String>,
    #[schemars(description = "Fire on item create/update/delete (create)")]
    #[serde(default)]
    pub(crate) on_item: Option<bool>,
    #[schemars(description = "Fire on state changes (create)")]
    #[serde(default)]
    pub(crate) on_state: Option<bool>,
    #[schemars(description = "Fire on project changes (create)")]
    #[serde(default)]
    pub(crate) on_project: Option<bool>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct ProjectRequest {
    #[schemars(description = "Action: info|list|archive|unarchive|rename|delete")]
    pub(crate) action: String,
    #[schemars(
        description = "Target project (name or UUID from `project action=list`) for archive/unarchive/rename/delete. Defaults to the project this repo is linked to, except for delete, where it is required."
    )]
    #[serde(default)]
    pub(crate) project: Option<String>,
    #[schemars(description = "New name for the project (required for action=rename)")]
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[schemars(
        description = "Optional new identifier (e.g. 'CLI', 'PROJ') for action=rename; omitted keeps the current identifier"
    )]
    #[serde(default)]
    pub(crate) identifier: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct PmRequest {
    #[schemars(
        description = "Action: standup|groom|plan|health|portfolio|mode_on|mode_off|mode_status"
    )]
    pub(crate) action: String,
    #[schemars(
        description = "Project override (name or UUID from `project action=list`) for standup/groom/plan/health. Ignored by portfolio, which always covers every project in the workspace."
    )]
    #[serde(default)]
    pub(crate) project: Option<String>,
    #[schemars(
        description = "Hours back a completed item counts as \"done\" (standup, portfolio with report=standup); default 24"
    )]
    #[serde(default)]
    pub(crate) cutoff_hours: Option<i64>,
    #[schemars(
        description = "Days since updated_at before an item counts as stale (groom/plan: default 14; standup/health/portfolio: default 7)"
    )]
    #[serde(default)]
    pub(crate) staleness_days: Option<i64>,
    #[schemars(description = "Max backlog items to shortlist (groom/plan; default 15)")]
    #[serde(default)]
    pub(crate) limit: Option<i64>,
    #[schemars(
        description = "Now-bucket size for plan's Now/Next/Later split (plan only; default 5)"
    )]
    #[serde(default)]
    pub(crate) capacity: Option<i64>,
    #[schemars(
        description = "Trailing weekly windows for velocity (health, portfolio with report=health); default 4, max 52"
    )]
    #[serde(default)]
    pub(crate) window_weeks: Option<i64>,
    #[schemars(
        description = "portfolio only: which per-project report to roll up — health (default) or standup"
    )]
    #[serde(default)]
    pub(crate) report: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct AssetRequest {
    #[schemars(description = "Action: attach|get|list|delete")]
    pub(crate) action: String,
    #[schemars(description = "Asset ID (required for get, delete)")]
    #[serde(default)]
    pub(crate) id: Option<String>,
    #[schemars(description = "Item ID to attach to (xor project_id)")]
    #[serde(default)]
    pub(crate) item_id: Option<String>,
    #[schemars(description = "Project ID to attach to (xor item_id)")]
    #[serde(default)]
    pub(crate) project_id: Option<String>,
    #[schemars(
        description = "Filename (required for attach) — must exist in ~/.agentflare/staging/"
    )]
    #[serde(default)]
    pub(crate) filename: Option<String>,
    #[schemars(description = "JSON metadata (optional, attach only)")]
    #[serde(default)]
    pub(crate) metadata: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct SearchRequest {
    #[schemars(description = "Search query")]
    pub(crate) query: String,
    #[schemars(
        description = "Search type: 'store' (default, FTS across store docs), 'memory' (brain.db observations), 'session' (past agent sessions under the current dir, local insights index; use the insights tool with project=\"*\" for all), 'code' (leanctx ctx_search), 'web' (rivalsearch internet), 'social' (9 platforms), 'news' (5 sources), 'github' (repos), 'academic' (papers), 'datasets' (hubs), 'websites' (crawl), 'weather' (Open-Meteo), 'financial' (SEC), 'crypto' (CoinGecko), 'fx' (ECB rates), 'indicators' (World Bank), 'youtube' (transcripts), 'bluesky' (profiles), 'all' (fan out to store+memory+code, fused by RRF k=60 into one ranked hit list), 'all+web' (all plus the web arm)"
    )]
    #[serde(default)]
    pub(crate) r#type: Option<String>,
    #[schemars(
        description = "Max results (store/memory 20, code 50, web/social/news/github/academic/datasets 10, websites 5). Ignored by weather/financial/crypto/fx/indicators/youtube/bluesky."
    )]
    #[serde(default)]
    pub(crate) limit: Option<usize>,
    #[schemars(
        description = "Filter store docs by custom metadata key=value (≤5 fields, 64B prefix) — local-first only, requires doc_set_meta"
    )]
    #[serde(default)]
    pub(crate) meta: Option<std::collections::HashMap<String, String>>,
    #[schemars(
        description = "Filter store docs by path glob (e.g. docs/*.md, src/**/*.rs) — SQLite GLOB"
    )]
    #[serde(default)]
    pub(crate) path_glob: Option<String>,
    #[schemars(
        description = "Minimum score threshold (BM25 negated rank or cosine) — filters low-relevance hits"
    )]
    #[serde(default)]
    pub(crate) min_score: Option<f64>,
    #[schemars(
        description = "Enable cross-encoder rerank (BGERerankerBase via fastembed, requires embeddings feature + cached model). Default true when model available."
    )]
    #[serde(default)]
    pub(crate) rerank: Option<bool>,
    #[schemars(
        description = "type=all/all+web only: token budget. Returns a context pack — hits greedily selected by fused score until the estimated tokens (~4 chars/token) fill the budget, each with a citation {kind, ref}. Absent = unpacked hits."
    )]
    #[serde(default)]
    pub(crate) budget: Option<usize>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct WorkflowRequest {
    #[schemars(
        description = "Action: run|status|report|complete_event|cancel|list|list_definitions|metrics|schedule_create|schedule_list|schedule_show|schedule_update|schedule_enable|schedule_disable|schedule_remove|schedule_fire|schedule_runs"
    )]
    pub(crate) action: String,
    #[schemars(
        description = "JSON workflow definition (run) — OpenFang-style {name, steps}. Alternative to workflow_name."
    )]
    #[serde(default)]
    pub(crate) definition: Option<String>,
    #[schemars(
        description = "Name of a project-local workflow (run, list_definitions) — resolves <repo_root>/.agentflare/workflows/<name>.json. Alternative to definition."
    )]
    #[serde(default)]
    pub(crate) workflow_name: Option<String>,
    #[schemars(description = "Initial input for the first step (run)")]
    #[serde(default)]
    pub(crate) input: Option<String>,
    #[schemars(
        description = "Structured trigger payload as JSON text, exposed to prompts as {{params.x}} (run, optional)"
    )]
    #[serde(default)]
    pub(crate) params: Option<String>,
    #[schemars(description = "Run UUID (status, report, complete_event, cancel)")]
    #[serde(default)]
    pub(crate) run_id: Option<String>,
    #[schemars(description = "WaitEvent name to resolve (complete_event)")]
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[schemars(description = "Completion payload text (complete_event)")]
    #[serde(default)]
    pub(crate) result: Option<String>,
    #[schemars(
        description = "SQLite store path (always ~/.agentflare/workflows.db in production; this field is a test-only override and is ignored outside test builds)"
    )]
    #[serde(default)]
    pub(crate) db_path: Option<String>,
    #[schemars(description = "Filter: only this workflow definition's runs (metrics, optional)")]
    #[serde(default)]
    pub(crate) workflow_id: Option<String>,
    #[schemars(
        description = "Filter: only runs in this status — pending|running|paused|completed|failed|cancelled (metrics, optional)"
    )]
    #[serde(default)]
    pub(crate) status: Option<String>,
    #[schemars(
        description = "Filter: only runs created at or after this RFC 3339 timestamp (metrics, optional)"
    )]
    #[serde(default)]
    pub(crate) since: Option<String>,
    #[schemars(
        description = "Schedule name or id (schedule_show, schedule_update, schedule_enable, schedule_disable, schedule_remove, schedule_fire, schedule_runs; also accepted as the name on schedule_create)"
    )]
    #[serde(default)]
    pub(crate) schedule: Option<String>,
    #[schemars(description = "Schedule name on schedule_create")]
    #[serde(default)]
    pub(crate) schedule_name: Option<String>,
    #[schemars(
        description = "Interval duration for schedule_create/schedule_update (30s, 5m, 2h, 1d, 1w, 3M). m is minutes, M is 30 days. At least 60 seconds."
    )]
    #[serde(default)]
    pub(crate) every: Option<String>,
    #[schemars(
        description = "Grace duration for schedule_create/schedule_update. 0s admits only the exact slot."
    )]
    #[serde(default)]
    pub(crate) grace: Option<String>,
    #[schemars(description = "Overlap policy: skip (default) or allow")]
    #[serde(default)]
    pub(crate) overlap: Option<String>,
    #[schemars(description = "schedule_list: include every repository, not only the caller's")]
    #[serde(default)]
    pub(crate) all: bool,
    #[schemars(description = "schedule_runs: newest N occurrences")]
    #[serde(default)]
    pub(crate) limit: Option<u64>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct BrowserRequest {
    #[schemars(
        description = "Operation for action=plan: click|hover|check|uncheck|fill|type|select; target must be an observed @e ref"
    )]
    pub(crate) operation: Option<String>,
    #[schemars(
        description = "Single-use id returned by plan; required for action=act, expires after five minutes"
    )]
    pub(crate) decision: Option<String>,
    #[schemars(
        description = "Action: open|snapshot|observe|extract|click|fill|type|press|hover|select|check|uncheck|back|forward|reload|get|read|screenshot|pdf|eval|wait|cookies|storage|network|tabs|dialog|console|errors|batch|state|close|doctor|status. Subcommands allowed: \"get text\", \"tab new\", \"cookies set\", \"network requests\", \"dialog accept\", \"state save\". observe filters the snapshot to matching lines; extract runs JS via eval."
    )]
    pub(crate) action: String,
    #[schemars(
        description = "Browser session id (default: $AGENTFLARE_BROWSER_SESSION, else af-<cwd hash> — concurrent worktrees isolate automatically)"
    )]
    #[serde(default)]
    pub(crate) session: Option<String>,
    #[schemars(
        description = "Element target: @e ref from snapshot or CSS selector (click, fill, type, hover, get, ...)"
    )]
    #[serde(default)]
    pub(crate) target: Option<String>,
    #[schemars(
        description = "Text payload: fill/type text, observe query, eval/extract JS, wait condition, batch extras vary by action"
    )]
    #[serde(default)]
    pub(crate) text: Option<String>,
    #[schemars(description = "URL payload: open/read navigation target")]
    #[serde(default)]
    pub(crate) url: Option<String>,
    #[schemars(
        description = "Extra raw args appended verbatim (escape hatch for full sidecar parity, e.g. [\"--full\"] or [\"set\",\"k\",\"v\"])"
    )]
    #[serde(default)]
    pub(crate) args: Option<Vec<String>>,
    #[schemars(
        description = "Secret values to scrub from the output before it reaches the model (convenience, not a security boundary)"
    )]
    #[serde(default)]
    pub(crate) redact: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct AutopilotRequest {
    #[schemars(description = "check|observe|briefing|checkpoint|next_work|health")]
    pub(crate) action: String,
    #[serde(default)]
    pub(crate) session_id: Option<String>,
    #[serde(default)]
    pub(crate) cwd: Option<String>,
    #[serde(default)]
    pub(crate) agent: Option<String>,
    #[serde(default)]
    pub(crate) tool_name: Option<String>,
    #[serde(default)]
    pub(crate) tool_input: Option<serde_json::Value>,
    #[serde(default)]
    pub(crate) exit_code: Option<i32>,
    #[serde(default)]
    pub(crate) output_excerpt: Option<String>,
    #[serde(default)]
    pub(crate) item_action: Option<String>,
    #[serde(default)]
    pub(crate) item_success: Option<bool>,
    #[serde(default)]
    pub(crate) etag: Option<String>,
    #[serde(default)]
    pub(crate) payload: Option<serde_json::Value>,
    #[serde(default)]
    pub(crate) max_cost_usd: Option<f64>,
    #[serde(default)]
    pub(crate) rate_limit_pct: Option<f64>,
}

/// Insights queries, ingestion, exports, proposals, and managed local services.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub(crate) struct InsightsRequest {
    #[schemars(
        description = "search|evidence|recall|show|list|stats|forensics|discover|sync|export|handoff|doctor|reflect|watch|serve; evidence returns cited turns for past-chat questions"
    )]
    pub(crate) action: String,
    #[schemars(description = "Search text (search)")]
    #[serde(default)]
    pub(crate) query: Option<String>,
    #[schemars(description = "Session id (recall; optional filter for forensics)")]
    #[serde(default)]
    pub(crate) session_id: Option<String>,
    #[schemars(description = "Agent source filter, e.g. claude-code|codex|opencode|cursor")]
    #[serde(default)]
    pub(crate) source: Option<String>,
    #[schemars(description = "Project path prefix; defaults to the current dir, \"*\" = all")]
    #[serde(default)]
    pub(crate) project: Option<String>,
    #[schemars(
        description = "Look-back window in days (forensics default 7, discover default 30)"
    )]
    #[serde(default)]
    pub(crate) since_days: Option<u32>,
    #[schemars(description = "Page size (search/list/export/reports, default 20, capped at 100)")]
    #[serde(default)]
    pub(crate) limit: Option<usize>,
    #[schemars(description = "Items to skip (search/list/export/reports)")]
    #[serde(default)]
    pub(crate) offset: Option<usize>,
    #[schemars(description = "First turn seq to return (recall, default 0)")]
    #[serde(default)]
    pub(crate) turn_start: Option<u32>,
    #[schemars(description = "Max turns per page (recall, default 20, capped at 100)")]
    #[serde(default)]
    pub(crate) turn_limit: Option<usize>,
    #[schemars(
        description = "Text budget (default 12000, capped at 100000). Recall reports omissions; reports also bound nested evidence. Export file writes contain the full selected page."
    )]
    #[serde(default)]
    pub(crate) max_chars: Option<usize>,
    #[schemars(
        description = "reflect: scan|list(default)|show|accept|reject|snooze|apply; watch/serve: start(default)|status|stop"
    )]
    #[serde(default)]
    pub(crate) operation: Option<String>,
    #[schemars(description = "Proposal id (reflect show/accept/reject/snooze/apply)")]
    #[serde(default)]
    pub(crate) proposal_id: Option<i64>,
    #[schemars(
        description = "Explicitly perform writes: export output, reflect decisions/apply, retention pruning. Without yes, reflect apply and export output preview only."
    )]
    #[serde(default)]
    pub(crate) yes: bool,
    #[schemars(
        description = "Export format: json(default)|jsonl|html|deepeval|openai|openai-evals"
    )]
    #[serde(default)]
    pub(crate) format: Option<String>,
    #[schemars(description = "Export destination; never overwrites an existing file")]
    #[serde(default)]
    pub(crate) output: Option<String>,
    #[schemars(
        description = "Handoff recipient (default codex); generates text without publishing"
    )]
    #[serde(default)]
    pub(crate) target: Option<String>,
    #[schemars(description = "Handoff detail: minimal|standard(default)|verbose|full")]
    #[serde(default)]
    pub(crate) verbosity: Option<String>,
    #[schemars(description = "Re-read unchanged inputs during sync")]
    #[serde(default)]
    pub(crate) force: bool,
    #[schemars(
        description = "Prune sessions older than this many days (sync, requires yes, global project=*)"
    )]
    #[serde(default)]
    pub(crate) prune_days: Option<u32>,
    #[schemars(description = "Allow reflect apply targets under the user's global Claude config")]
    #[serde(default)]
    pub(crate) global: bool,
    #[schemars(description = "Local dashboard port (serve, default 3456)")]
    #[serde(default)]
    pub(crate) port: Option<u16>,
    #[schemars(description = "Watcher polling interval in seconds (default 5, minimum 1)")]
    #[serde(default)]
    pub(crate) interval_secs: Option<u64>,
    #[schemars(description = "Minimum distinct sessions for discovery (default 2)")]
    #[serde(default)]
    pub(crate) min_sessions: Option<usize>,
    #[schemars(description = "Minimum occurrences for discovery (default 3)")]
    #[serde(default)]
    pub(crate) min_count: Option<usize>,
    #[schemars(
        description = "Proposal status filter (reflect list): proposed|accepted|rejected|snoozed|applied|superseded"
    )]
    #[serde(default)]
    pub(crate) status: Option<String>,
    #[schemars(
        description = "Forensic aggregate rows per nested value array (default 20, capped at 100)"
    )]
    #[serde(default)]
    pub(crate) value_limit: Option<usize>,
    #[schemars(
        description = "Forensic aggregate rows to skip; value_pagination reports each array's total/next_offset"
    )]
    #[serde(default)]
    pub(crate) value_offset: Option<usize>,
}
