//! PATH shim impersonating `git`: classifies every invocation via
//! `flare_git_core::classify` before deciding whether to exec the real
//! binary, closing the gap where a raw `git commit`/`git checkout` run via
//! Bash bypasses agentflare's tool-call-level PreToolUse guard entirely.
//! Reuses `agentflare_shim`'s generic resolve-real-binary/exec/propagate-
//! exit-code core -- the same plumbing the lean-ctx shim uses, applied
//! here to a different dispatch target.
//!
//! Installed onto PATH as `git`/`git.exe` in the same shim directory
//! `agentflare-shim` already uses (see `agentflare git install-shim`).
//!
//! Agent-only, same as `agentflare-shim`: every deny this shim can produce
//! exists to protect agentflare's own orchestration from AGENT-driven git
//! calls, not to restrict ordinary interactive human use. `main` bails out
//! to real git immediately when `classify::agent_invocation_detected()` is
//! false, before any classify/scope-check/audit work runs at all.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::exit;
use std::time::{SystemTime, UNIX_EPOCH};

use agentflare_shim::{path_without_shim_dir, run_real, tool_name_from_exe};
use flare_git_core::{audit, branch, classify, snapshot};

/// Recursion-depth backstop: incremented via an inherited env var on every
/// invocation. If this shim (or anything it spawns) ever resolves "git"
/// back to itself for any reason, this caps the blast radius at a handful
/// of processes instead of an unbounded spawn storm -- see
/// `flare_git_core::shell::git_binary`'s doc comment for the incident this
/// guards against. Independent of that fix: this backstop still applies if
/// some *other* internal call anywhere ever resolves "git" incorrectly.
const RECURSION_ENV: &str = "FLARE_GIT_SHIM_DEPTH";
const MAX_RECURSION_DEPTH: u32 = 3;

/// Tiered bypass, escape hatches for the dogfooding period (and beyond).
/// All three skip classification entirely and exec the real binary
/// unconditionally -- a misclassification must never be able to block
/// someone mid-work with no way out short of uninstalling the shim. Still
/// audited (as a distinct disposition), so a bypass is visible after the
/// fact, not silent.
const BYPASS_ENV: &str = "AGENTFLARE_GIT_BYPASS"; // one-shot: set at all -> bypass
const BYPASS_AGENT_ENV: &str = "AGENTFLARE_GIT_BYPASS_AGENT"; // bypass iff it equals AGENTFLARE_AGENT
const BYPASS_UNTIL_ENV: &str = "AGENTFLARE_GIT_BYPASS_UNTIL"; // bypass iff now < this unix epoch

// Not a bypass, and not read anywhere in this crate -- noted here anyway
// since it lives in the same "env var that changes agent/human
// classification" family as the trio above. `AGENTFLARE_GIT_ASSUME_HUMAN`
// is read by `flare_git_core::classify::agent_invocation_detected()`: set
// to a non-empty value, it short-circuits detection to `false` before the
// ancestor-process walk (which no env-var stripping can neutralize) even
// runs. Test-only, set by this crate's `human_shim` test
// helper (see `tests/shim_test.rs`) so its "human" assertions hold even
// when the test suite itself runs under an agent-driven session.

/// `AGENTFLARE_GIT_SNAPSHOTS=0`/`off` disables the automatic pre-destructive
/// snapshot; any other value (or unset) leaves it enabled. Snapshotting is
/// a pure safety net (never blocks the underlying op even on failure), so
/// the default here is ON -- unlike the reference project, which defaults
/// it off in raw shim mode and on only inside its own launched sessions;
/// this shim has no separate "launched session" mode, so ON is the safer
/// default for a shim installed directly on someone's daily-driver PATH.
const SNAPSHOTS_ENV: &str = "AGENTFLARE_GIT_SNAPSHOTS";

/// Escape hatch for human/interactive canonical-checkout mutation and for
/// the stranded-checkout `checkout`/`switch` recovery path (see `main`,
/// below) -- NOT honored for an agent-invoked call to
/// `deny_canonical_detach_reason`, which exempts non-agent-invoked calls
/// before this override is even consulted. An agent cannot clear its own
/// worktree-mandatory guard by setting this itself.
const ALLOW_CANONICAL_MUTATE_ENV: &str = "AGENTFLARE_GIT_ALLOW_CANONICAL_MUTATE";

/// Global flags that redirect git to operate on a different repo than the
/// one resolved via cwd (`-C`, `--git-dir`, `--work-tree`) -- denied
/// outright rather than classified, since this shim's policy resolves the
/// target repo from cwd and has no safe way to re-resolve against a
/// caller-supplied override.
const ESCAPE_HATCH_FLAGS: &[&str] = &["-C", "--git-dir", "--work-tree"];

/// Subcommands let through even with an `ESCAPE_HATCH_FLAGS` override
/// present -- read-only, can't mutate anything this shim's policy exists to
/// protect, so there's nothing to classify against the (unresolvable) target
/// repo in the first place. A `git -C <path> log`/`rev-parse`/`ls-files` is
/// exec'd straight to real git, same as it would be with no `-C` at all;
/// anything else (including a subcommand this list doesn't recognize) still
/// falls through to the deny below. Used to be just log/status/diff/show,
/// which denied the benign `git -C <other-worktree> rev-parse HEAD` /
/// `ls-files` / `branch --show-current` reads agents reach for constantly
/// (item #770 theme c); `escape_hatch_read_only` adds the arg-dependent
/// cases (`worktree list`, listing-only `branch`, read-only `remote`).
/// `ls-remote` is excluded because `--upload-pack` can execute a caller's program.
const READ_ONLY_ESCAPE_SUBCOMMANDS: &[&str] = &[
    "log",
    "status",
    "diff",
    "show",
    "blame",
    "shortlog",
    "describe",
    "ls-files",
    "ls-tree",
    "cat-file",
    "grep",
    "rev-parse",
    "rev-list",
    "merge-base",
    "for-each-ref",
    "name-rev",
    "show-ref",
    "diff-tree",
    "diff-index",
    "diff-files",
    "check-ignore",
    "count-objects",
    "var",
];

/// Only positively recognized listing forms may bypass repository classification.
fn escape_hatch_read_only(subcommand: &str, rest: &[String]) -> bool {
    if subcommand == "grep" {
        // `-O<pager>` / `--open-files-in-pager=<cmd>` runs a caller-chosen
        // program on a match. Over-denying a short cluster that merely
        // contains `O` is the safe side.
        return !rest.iter().any(|a| {
            a.starts_with("--open-files-in-pager")
                || (a.starts_with('-') && !a.starts_with("--") && a.contains('O'))
        });
    }
    if READ_ONLY_ESCAPE_SUBCOMMANDS.contains(&subcommand) {
        return true;
    }
    match subcommand {
        "worktree" => rest.first().is_some_and(|a| a == "list"),
        "branch" => {
            // `-l` creates a reflog; it is not the short form of `--list`.
            let lists = rest.iter().any(|a| a == "--list");
            rest.iter().all(|a| {
                matches!(
                    a.as_str(),
                    "--list"
                        | "--show-current"
                        | "--all"
                        | "--remotes"
                        | "--verbose"
                        | "--no-color"
                ) || (a.starts_with('-')
                    && !a.starts_with("--")
                    && a.len() > 1
                    && a[1..].chars().all(|c| matches!(c, 'a' | 'r' | 'v')))
                    || (lists && !a.starts_with('-'))
            })
        }
        "remote" => {
            let first = rest
                .iter()
                .find(|a| !matches!(a.as_str(), "-v" | "--verbose"));
            matches!(first.map(String::as_str), None | Some("show" | "get-url"))
        }
        _ => false,
    }
}

/// Global flags that consume the following argument as their value, so
/// subcommand detection can skip past both tokens.
const GLOBAL_FLAGS_WITH_VALUE: &[&str] = &[
    "-c",
    "-C",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--exec-path",
];

/// Finds the subcommand token's index, skipping global flags (and their
/// values, for flags that take one). Also reports whether an escape-hatch
/// flag appeared before the subcommand.
fn parse_global_flags(args: &[String]) -> (Option<usize>, bool) {
    let mut i = 0;
    let mut escape_hatch = false;
    while i < args.len() {
        let a = &args[i];
        if !a.starts_with('-') {
            return (Some(i), escape_hatch);
        }
        if ESCAPE_HATCH_FLAGS.contains(&a.as_str())
            || ESCAPE_HATCH_FLAGS
                .iter()
                .any(|f| a.starts_with(&format!("{f}=")))
        {
            escape_hatch = true;
        }
        i += if GLOBAL_FLAGS_WITH_VALUE.contains(&a.as_str()) {
            2
        } else {
            1
        };
    }
    (None, escape_hatch)
}

/// `true` if any bypass condition is currently active.
fn bypass_active() -> bool {
    if agentflare_shim::is_set(BYPASS_ENV) {
        return true;
    }
    if let Ok(target_agent) = env::var(BYPASS_AGENT_ENV)
        && !target_agent.is_empty()
        && env::var("AGENTFLARE_AGENT").ok().as_deref() == Some(target_agent.as_str())
    {
        return true;
    }
    if let Ok(until) = env::var(BYPASS_UNTIL_ENV)
        && let Ok(until_epoch) = until.parse::<u64>()
    {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if now < until_epoch {
            return true;
        }
    }
    false
}

/// `false` only when explicitly disabled via `AGENTFLARE_GIT_SNAPSHOTS=0`/`off`.
fn snapshots_enabled() -> bool {
    match env::var(SNAPSHOTS_ENV) {
        Ok(v) => v != "0" && !v.eq_ignore_ascii_case("off"),
        Err(_) => true,
    }
}

/// Deny reason for canonical-checkout mutation guards (HEAD detach AND
/// branch-creation), or `None` to let the op through. Scoped tightly on
/// purpose: agent-invoked (self-reported via env markers, same as
/// `agentflare-shim`'s own gate) AND an agentflare-tracked project AND the
/// canonical (non-worktree) checkout AND the command would actually move
/// HEAD off its current branch (either by detaching, or by creating a new
/// branch and checking it out). Interactive human use, any use inside an
/// isolated worktree, and any project agentflare doesn't track, are all
/// completely unaffected.
fn deny_canonical_detach_reason(
    repo_root: &Path,
    subcommand: &str,
    args: &[String],
) -> Option<String> {
    // Human/interactive use is completely unaffected, override or not --
    // and checked first, so an agent-invoked call can never reach (and
    // therefore never self-clear via) the override below.
    if !classify::agent_invocation_detected() {
        return None;
    }
    if !agentflare_shim::in_scoped_project(repo_root, dirs::home_dir().as_deref()) {
        return None;
    }
    // Which deny applies is decided before the worktree check: that check
    // spawns two `git rev-parse` processes, and most subcommands can neither
    // create a branch nor detach HEAD, so they never need it.
    let reason = if classify::is_branch_create(subcommand, args) {
        "this would create a new branch in the canonical checkout (not an isolated worktree) while agent-invoked -- feature work belongs in a worktree. Call `item(action=\"claim\", id=<item>)` to provision one."
    } else if classify::would_detach_head(repo_root, subcommand, args) {
        "this would detach HEAD in the canonical checkout (not an isolated worktree) while agent-invoked -- work in an isolated worktree instead."
    } else {
        return None;
    };
    if branch::is_linked_worktree(repo_root) {
        return None; // agent worktrees are exactly where this is expected
    }
    Some(reason.to_string())
}

#[derive(serde::Deserialize)]
struct ScopeCheckResult {
    deny: bool,
    reason: Option<String>,
    /// Set when scope-check itself couldn't classify the change (tooling
    /// limitation, e.g. the pathset exceeded its cap) rather than reaching a
    /// real policy verdict -- distinct from `deny`/`reason` (item #494).
    /// Defaulted so an older `agentflare` binary that never emits this field
    /// still deserializes.
    #[serde(default)]
    error: Option<String>,
}

/// Outcome of consulting `agentflare git scope-check`. Not a bare
/// `Option<String>` deny-reason: `main` must be able to tell a genuine
/// policy verdict (deny/pass) from a broken scope-check (crashed /
/// unavailable), because the two must NOT be surfaced the same way (item
/// #472). The scope-check protocol is: always exit 0, verdict lives in the
/// JSON. Anything else means the check did not produce a verdict.
#[derive(Debug)]
enum ScopeCheckOutcome {
    /// The check ran to completion and nothing is out of scope.
    Pass,
    /// Genuine policy denial: the check ran and returned `deny:true`.
    Deny(String),
    /// The check child ran but died before producing a verdict (e.g. an
    /// OOM/abort, non-zero exit). Not a policy decision -- passed through
    /// with a warning, since a transient tooling crash must not silently
    /// transform into a denial that bricks the agent's push.
    Crash(String),
    /// The check could not be run at all, its output was not a valid
    /// verdict (binary missing, garbage output), or it ran but couldn't
    /// classify the change (e.g. the pathset exceeded its cap, item #494).
    /// Enforcement cannot run, so the op is blocked (fail-closed, item
    /// #234) with a message that is explicit about NOT being a policy
    /// denial.
    Unavailable(String),
}

fn scope_check_crash_message(status_code: Option<i32>, stderr: &[u8]) -> String {
    let code = status_code.map_or_else(|| "signal/killed".to_string(), |c| c.to_string());
    let stderr = String::from_utf8_lossy(stderr).trim().to_string();
    if stderr.is_empty() {
        format!(
            "scope-check itself crashed before producing a verdict (exit {code}) -- this is NOT a policy denial; the git command passed through. Set AGENTFLARE_GIT_BYPASS=1 to bypass scope enforcement entirely."
        )
    } else {
        format!(
            "scope-check itself crashed before producing a verdict (exit {code}): {stderr} -- this is NOT a policy denial; the git command passed through. Set AGENTFLARE_GIT_BYPASS=1 to bypass scope enforcement entirely."
        )
    }
}

/// Interprets the child process's outcome per the scope-check contract
/// (exit 0 + one JSON line; denial lives in the JSON, never the exit code).
/// Split out from the spawning wrapper so it can be unit-tested against
/// synthetic status/stdout/stderr.
fn interpret_scope_check(
    status_success: bool,
    status_code: Option<i32>,
    stdout: &[u8],
    stderr: &[u8],
) -> ScopeCheckOutcome {
    if !status_success {
        return ScopeCheckOutcome::Crash(scope_check_crash_message(status_code, stderr));
    }
    let stdout = String::from_utf8_lossy(stdout);
    let result: ScopeCheckResult = match serde_json::from_str(stdout.trim()) {
        Ok(r) => r,
        Err(e) => {
            return ScopeCheckOutcome::Unavailable(format!(
                "scope-check returned unparseable output: {e} -- this is NOT a policy denial; set AGENTFLARE_GIT_BYPASS=1 to bypass scope enforcement entirely."
            ));
        }
    };
    if let Some(err) = result.error {
        // scope-check ran but couldn't reach a verdict (tooling limitation,
        // e.g. cap-exceeded pathset) -- not a policy decision, even though
        // `deny` is also set for backward compat with older shim builds.
        return ScopeCheckOutcome::Unavailable(format!(
            "scope-check could not produce a verdict: {err} -- this is NOT a policy denial; set AGENTFLARE_GIT_BYPASS=1 to bypass scope enforcement entirely."
        ));
    }
    if result.deny {
        ScopeCheckOutcome::Deny(
            result
                .reason
                .unwrap_or_else(|| "scope-check denied (no reason given)".to_string()),
        )
    } else {
        ScopeCheckOutcome::Pass
    }
}

/// Path-scope enforcement (item #234): shells out to `agentflare git
/// scope-check`, since this shim has no direct DB access to live claims.
/// Fail-closed on "scope-check cannot run at all" (binary missing,
/// unparseable output) -- but fail-open on a mid-run crash (item #472): a
/// crashed child never produced a policy verdict, so blocking the caller on
/// it would surface a transient tooling failure identically to a real
/// denial. The existing bypass envs (`AGENTFLARE_GIT_BYPASS` and friends,
/// checked earlier in `main`) remain the escape hatch for a persistently
/// broken `agentflare` binary, same as any other misclassification.
///
/// A plain `git commit` (no `-a`/`--include`/pathspec, see
/// `classify::commit_includes_unstaged`) commits exactly the index, so the
/// check is told `--staged-only`: another agent's unstaged edits in a
/// shared checkout are not part of this commit and must not deny it (item
/// #770 theme e). An `agentflare` binary predating that flag rejects it
/// with a clap error -> `Crash` -> warned passthrough, the same handling as
/// any other version skew between the two binaries.
fn scope_check_outcome(subcommand: &str, args: &[String]) -> ScopeCheckOutcome {
    // Test-only override for the scope-check binary, compiled out of release
    // builds entirely (so the override can never exist in a shipped binary,
    // regardless of env vars) and, in debug builds, honored only alongside
    // `AGENTFLARE_HOME_OVERRIDE` (which is itself the test-mode marker this
    // crate's tests set to keep the audit log out of the real home
    // directory) so a stray env var can never silently redirect production
    // scope-checks at an arbitrary binary. The integration tests use it to
    // point the check at this shim binary itself, producing a genuine
    // "child died without a verdict" crash.
    #[cfg(debug_assertions)]
    let bin = match (
        env::var("AGENTFLARE_GIT_SCOPE_CHECK_BIN"),
        env::var_os("AGENTFLARE_HOME_OVERRIDE"),
    ) {
        (Ok(b), Some(_)) if !b.is_empty() => b,
        _ => "agentflare".to_string(),
    };
    #[cfg(not(debug_assertions))]
    let bin = "agentflare".to_string();
    let mut cmd = std::process::Command::new(&bin);
    cmd.args(["git", "scope-check", "--subcommand", subcommand]);
    if subcommand == "commit" && !classify::commit_includes_unstaged(args) {
        cmd.arg("--staged-only");
    }
    // Runs on every git invocation through this shim; without the no-window
    // flag, whenever the invoking parent has no inherited console (e.g.
    // spawned by an IDE/editor extension), Windows auto-allocates one for
    // this child — visible as a brief flashing terminal window.
    flare_process::no_window(&mut cmd);
    let output = match cmd.output() {
        Ok(o) => o,
        Err(e) => {
            return ScopeCheckOutcome::Unavailable(format!(
                "scope-check could not run ('agentflare' on PATH?): {e} -- this is NOT a policy denial; set AGENTFLARE_GIT_BYPASS=1 to bypass scope enforcement entirely."
            ));
        }
    };
    interpret_scope_check(
        output.status.success(),
        output.status.code(),
        &output.stdout,
        &output.stderr,
    )
}

/// Hands off to the real git binary, first clearing `RECURSION_ENV`.
///
/// The depth counter must stay incremented for the remainder of *this*
/// process (so any internal `git` shell-outs this shim's own classify/
/// branch/snapshot logic makes still count toward the backstop) but once
/// we've decided to exec the real binary for the caller's actual command,
/// that subtree is a fresh, independent invocation -- e.g. an unrelated
/// `git` call later in the same long-lived test/build process, or a git
/// hook the real binary spawns. Without this reset those get charged
/// against a counter left over from a previous, unrelated hop, which is
/// exactly what tripped the guard on legitimate `cargo test --workspace`
/// runs (item #379).
fn exec_real(tool: &str, filtered_path: Option<&OsString>, args: &[OsString]) -> ! {
    // SAFETY: single-threaded at this point, immediately before exec.
    unsafe {
        env::remove_var(RECURSION_ENV);
    }
    run_real(tool, filtered_path, args)
}

fn main() {
    let depth: u32 = env::var(RECURSION_ENV)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if depth >= MAX_RECURSION_DEPTH {
        eprintln!(
            "flare-git-shim: recursion guard tripped (depth {depth}) -- refusing to spawn further. This should never happen; please report it."
        );
        exit(1);
    }
    // SAFETY: single-threaded at this point in main(), before any spawn.
    unsafe {
        env::set_var(RECURSION_ENV, (depth + 1).to_string());
    }

    let exe = match env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("flare-git-shim: failed to determine executable path: {e}");
            exit(1);
        }
    };
    let Some(tool) = tool_name_from_exe(&exe) else {
        eprintln!("flare-git-shim: failed to determine tool name from executable path");
        exit(1);
    };
    let shim_dir: PathBuf = exe.parent().map_or_else(PathBuf::new, Path::to_path_buf);
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    let filtered_path = path_without_shim_dir(&shim_dir);

    // Only actually policing `git` -- if this binary ever ends up
    // hardlinked/copied under another name (it shouldn't be), fall
    // straight through rather than guessing at a policy for it.
    if tool != "git" {
        exec_real(&tool, filtered_path.as_ref(), &args);
    }

    // Agent-only gate, same catalog `agentflare-shim`'s own dispatcher and
    // `classify::agent_invocation_detected` already use -- this shim's whole
    // policy (protected-branch checkout/switch/delete/rename, trust-root
    // push, plumbing block, worktree block, scope-check) exists to protect
    // agentflare's own orchestration from AGENT-driven git calls. A regular
    // human interactively running git in a tracked repo must see zero
    // restrictions from this shim, not just the narrower canonical-detach
    // guard inside `classify` that already carried this same check alone.
    if !classify::agent_invocation_detected() {
        run_real(&tool, filtered_path.as_ref(), &args);
    }

    // Parse global flags (and the escape-hatch flag) up front, BEFORE the
    // "not in a repo" fast path below: a `git -C <repo> commit` invoked from
    // a non-repository directory would otherwise skip straight to `exec_real`
    // and bypass the mutating-command deny (CodeRabbit finding on #527).
    let str_args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let (subcommand_idx, escape_hatch) = parse_global_flags(&str_args);

    if bypass_active() {
        if let Some(audit_path) = audit::default_path("git.jsonl") {
            let bypass_event = classify::Event {
                subcommand: "*".to_string(),
                args: args
                    .iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect(),
                disposition: classify::Disposition::SilentExempt,
            };
            let _ = audit::log_event(&audit_path, &bypass_event);
        }
        exec_real(&tool, filtered_path.as_ref(), &args);
    }

    if escape_hatch {
        let is_read_only = subcommand_idx
            .is_some_and(|idx| escape_hatch_read_only(&str_args[idx], &str_args[idx + 1..]));
        // `diff`/`log`/`show` are nominally read-only, but each accepts
        // `--output=<file>`, which writes the filesystem -- a "read-only"
        // escape can't be allowed to mutate anything (CodeRabbit finding).
        let writes_file = str_args
            .iter()
            .any(|a| a == "--output" || a.starts_with("--output="));
        if is_read_only && !writes_file {
            exec_real(&tool, filtered_path.as_ref(), &args);
        }
        let reason = format!(
            "this invocation uses -C/--git-dir/--work-tree to target a different repository, which this shim cannot classify safely. Read-only subcommands ({}; plus `worktree list`, listing-only `branch`, and `remote -v|show|get-url`) are let through; for anything else `cd` into that repository and run the command there instead.",
            READ_ONLY_ESCAPE_SUBCOMMANDS.join(", ")
        );
        // Audited like every other deny -- this one used to exit without a
        // trace, leaving nothing to reconcile a "shim blocked me" report
        // against (item #770 theme f).
        if let Some(audit_path) = audit::default_path("git.jsonl") {
            let event = classify::Event {
                subcommand: subcommand_idx.map_or_else(|| "*".to_string(), |i| str_args[i].clone()),
                args: str_args.clone(),
                disposition: classify::Disposition::Deny {
                    reason: reason.clone(),
                },
            };
            let _ = audit::log_event(&audit_path, &event);
        }
        eprintln!("agentflare git shim: denied — {reason}");
        exit(1);
    }

    let cwd = env::current_dir().unwrap_or_default();

    // A read can't be denied: `classify` passes it through, the
    // canonical-detach guard only looks at checkout/switch, and no
    // scope-check/snapshot/reset warning applies. So skip the `git
    // rev-parse --show-toplevel` spawn every agent read used to pay and
    // only find out whether we're in a work tree, to audit exactly what the
    // full path would. Repo-selecting env vars take the full path.
    if let Some(idx) = subcommand_idx
        && classify::is_read_only_subcommand(&str_args[idx])
        && !classify::is_destructive(&str_args[idx], &str_args[idx + 1..])
        && !flare_git_core::shell::GIT_LOCATION_ENV
            .iter()
            .any(|v| env::var_os(v).is_some())
    {
        if cwd.ancestors().any(|d| d.join(".git").exists())
            && let Some(audit_path) = audit::default_path("git.jsonl")
        {
            let event = classify::Event {
                subcommand: str_args[idx].clone(),
                args: str_args[idx + 1..].to_vec(),
                disposition: classify::Disposition::Passthrough,
            };
            let _ = audit::log_event(&audit_path, &event);
        }
        exec_real(&tool, filtered_path.as_ref(), &args);
    }

    let Some(repo_root) = branch::repo_toplevel(&cwd) else {
        // Not inside a git repo at all -- nothing to classify (e.g. `git
        // init`, `git clone` into a fresh directory, `git --version`).
        exec_real(&tool, filtered_path.as_ref(), &args);
    };

    let Some(idx) = subcommand_idx else {
        exec_real(&tool, filtered_path.as_ref(), &args); // e.g. bare `git --version`
    };
    let subcommand = str_args[idx].clone();
    let rest: Vec<String> = str_args[idx + 1..].to_vec();

    if let Some(reason) = deny_canonical_detach_reason(&repo_root, &subcommand, &rest) {
        let event = classify::Event {
            subcommand: subcommand.clone(),
            args: rest.clone(),
            disposition: classify::Disposition::Deny {
                reason: reason.clone(),
            },
        };
        if let Some(audit_path) = audit::default_path("git.jsonl") {
            let _ = audit::log_event(&audit_path, &event);
        }
        eprintln!("agentflare git shim: denied — {reason}");
        exit(1);
    }

    let event = classify::classify(&repo_root, &subcommand, &rest);

    if let Some(audit_path) = audit::default_path("git.jsonl") {
        let _ = audit::log_event(&audit_path, &event);
    }

    // Stranded-canonical-checkout recovery (item #441 / vent #386 residual):
    // a merged worktree leaves the canonical checkout unable to `git switch`
    // back to the default branch -- that's denied by classify_pure's
    // protected-branch guard. ALLOW_CANONICAL_MUTATE is the escape hatch for
    // exactly this class of canonical-checkout mutation, so when it's set in
    // the canonical checkout, downgrade a checkout/switch deny to passthrough.
    // Still audited (the original event was already logged above).
    let canonical_recovery = agentflare_shim::is_set(ALLOW_CANONICAL_MUTATE_ENV)
        && !branch::is_linked_worktree(&repo_root)
        && matches!(subcommand.as_str(), "checkout" | "switch");

    match &event.disposition {
        classify::Disposition::Deny { reason } if !canonical_recovery => {
            eprintln!("agentflare git shim: denied — {reason}");
            exit(1);
        }
        classify::Disposition::RedirectToWorktree { path } => {
            // Unreachable in v1 (see classify.rs's doc comment) -- fail
            // closed with a clear message rather than pretending to
            // execute a redirect this policy version never produces.
            eprintln!(
                "agentflare git shim: internal error — classify() returned RedirectToWorktree({}), which this shim version does not implement executing.",
                path.display()
            );
            exit(1);
        }
        classify::Disposition::ScopeCheckError { message } => {
            // classify() never produces this disposition -- only the shim's
            // own scope-check handling constructs it. If one ever leaks
            // through here, fail closed with the message rather than guess.
            eprintln!("agentflare git shim: denied — {message}");
            exit(1);
        }
        classify::Disposition::Deny { .. }
        | classify::Disposition::Passthrough
        | classify::Disposition::SilentExempt => {
            if matches!(subcommand.as_str(), "commit" | "push")
                && agentflare_shim::in_scoped_project(&repo_root, dirs::home_dir().as_deref())
            {
                match scope_check_outcome(&subcommand, &rest) {
                    ScopeCheckOutcome::Pass => {}
                    ScopeCheckOutcome::Deny(reason) => {
                        let scope_event = classify::Event {
                            subcommand: subcommand.clone(),
                            args: rest.clone(),
                            disposition: classify::Disposition::Deny {
                                reason: reason.clone(),
                            },
                        };
                        if let Some(audit_path) = audit::default_path("git.jsonl") {
                            let _ = audit::log_event(&audit_path, &scope_event);
                        }
                        eprintln!("agentflare git shim: denied — {reason}");
                        exit(1);
                    }
                    ScopeCheckOutcome::Crash(msg) => {
                        // The check died before reaching a verdict (item
                        // #472) -- NOT a policy decision. Pass the op
                        // through but surface + audit it so the failure is
                        // not silent.
                        let scope_event = classify::Event {
                            subcommand: subcommand.clone(),
                            args: rest.clone(),
                            disposition: classify::Disposition::ScopeCheckError {
                                message: msg.clone(),
                            },
                        };
                        if let Some(audit_path) = audit::default_path("git.jsonl") {
                            let _ = audit::log_event(&audit_path, &scope_event);
                        }
                        eprintln!("agentflare git shim: warning -- {msg}");
                    }
                    ScopeCheckOutcome::Unavailable(msg) => {
                        // Scope enforcement cannot run at all (binary
                        // missing, unparseable output) or ran but couldn't
                        // classify the change (cap-exceeded pathset, item
                        // #494): fail closed (item #234), but audited as
                        // `ScopeCheckError`, not `Deny` -- this was never a
                        // policy verdict on the changes, just enforcement
                        // that couldn't run.
                        let scope_event = classify::Event {
                            subcommand: subcommand.clone(),
                            args: rest.clone(),
                            disposition: classify::Disposition::ScopeCheckError {
                                message: msg.clone(),
                            },
                        };
                        if let Some(audit_path) = audit::default_path("git.jsonl") {
                            let _ = audit::log_event(&audit_path, &scope_event);
                        }
                        eprintln!("agentflare git shim: denied — {msg}");
                        exit(1);
                    }
                }
            }
            if snapshots_enabled() && classify::is_destructive(&subcommand, &rest) {
                let reason = format!("pre-{subcommand} snapshot ({})", rest.join(" "));
                match snapshot::snapshot_before(&repo_root, &reason) {
                    Ok(id) => eprintln!(
                        "agentflare git shim: snapshotted before destructive '{subcommand}' (id {}) -- restore with `agentflare git snapshot restore`.",
                        id.0
                    ),
                    Err(e) => eprintln!(
                        "agentflare git shim: warning -- snapshot before destructive '{subcommand}' failed: {e}"
                    ),
                }
            }
            if let Some(msg) =
                classify::reset_soft_divergence_warning(&repo_root, &subcommand, &rest)
            {
                eprintln!("agentflare git shim: warning -- {msg}");
            }
            exec_real(&tool, filtered_path.as_ref(), &args);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_zero_and_deny_false_is_a_pass() {
        match interpret_scope_check(true, Some(0), br#"{"deny":false}"#, b"") {
            ScopeCheckOutcome::Pass => {}
            other => panic!("expected Pass, got {other:?}"),
        }
    }

    #[test]
    fn exit_zero_and_deny_true_returns_the_reason() {
        match interpret_scope_check(
            true,
            Some(0),
            br#"{"deny":true,"reason":"overlapping claim"}"#,
            b"",
        ) {
            ScopeCheckOutcome::Deny(reason) => assert_eq!(reason, "overlapping claim"),
            other => panic!("expected Deny, got {other:?}"),
        }
    }

    #[test]
    fn exit_zero_and_deny_true_without_reason_has_a_default() {
        match interpret_scope_check(true, Some(0), br#"{"deny":true}"#, b"") {
            ScopeCheckOutcome::Deny(reason) => {
                assert!(reason.contains("no reason given"), "{reason}")
            }
            other => panic!("expected Deny, got {other:?}"),
        }
    }

    #[test]
    fn non_zero_exit_is_a_crash_not_a_policy_denial() {
        // The exact regression from issue #483 bug #2: the scope-check child
        // OOM'd ("memory allocation of 6176784 bytes failed") and the shim
        // surfaced it as if the policy had denied the push.
        let stderr = b"memory allocation of 6176784 bytes failed";
        match interpret_scope_check(false, None, b"", stderr) {
            ScopeCheckOutcome::Crash(msg) => {
                assert!(msg.contains("NOT a policy denial"), "{msg}");
                assert!(msg.contains("memory allocation"), "{msg}");
                assert!(msg.contains("passed through"), "{msg}");
            }
            other => panic!("expected Crash, got {other:?}"),
        }
    }

    #[test]
    fn crash_message_without_stderr_still_explains_the_outcome() {
        match interpret_scope_check(false, Some(134), b"", b"") {
            ScopeCheckOutcome::Crash(msg) => {
                assert!(msg.contains("exit 134"), "{msg}");
                assert!(msg.contains("NOT a policy denial"), "{msg}");
            }
            other => panic!("expected Crash, got {other:?}"),
        }
    }

    #[test]
    fn exit_zero_with_garbage_stdout_is_unavailable_not_a_pass() {
        match interpret_scope_check(true, Some(0), b"garbage", b"") {
            ScopeCheckOutcome::Unavailable(msg) => {
                assert!(msg.contains("NOT a policy denial"), "{msg}");
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }
    }

    /// Item #494: a response carrying `error` (e.g. changed_paths() hit
    /// `MAX_CHANGED_PATHS`) must classify as `Unavailable`, not `Deny` --
    /// even though `deny:true` is also set for backward compat -- because
    /// this is a scope-check tooling limitation, not a real policy verdict.
    #[test]
    fn exit_zero_with_error_field_is_unavailable_not_a_deny() {
        match interpret_scope_check(
            true,
            Some(0),
            br#"{"deny":true,"reason":"x","error":"the changed pathset exceeds the 50000-path scope-check limit and cannot be classified; shrink this commit/push and retry"}"#,
            b"",
        ) {
            ScopeCheckOutcome::Unavailable(msg) => {
                assert!(msg.contains("NOT a policy denial"), "{msg}");
                assert!(msg.contains("50000-path"), "{msg}");
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }
    }

    /// A response with `error: null` (or omitted, for backward compat with
    /// an older `agentflare` binary) must still classify by `deny` as before.
    #[test]
    fn exit_zero_with_null_error_field_falls_back_to_deny() {
        match interpret_scope_check(
            true,
            Some(0),
            br#"{"deny":true,"reason":"overlapping claim","error":null}"#,
            b"",
        ) {
            ScopeCheckOutcome::Deny(reason) => assert_eq!(reason, "overlapping claim"),
            other => panic!("expected Deny, got {other:?}"),
        }
    }

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn escape_hatch_grep_rejects_pager_execution() {
        assert!(escape_hatch_read_only("grep", &a(&["-n", "pattern"])));
        assert!(!escape_hatch_read_only(
            "grep",
            &a(&["--open-files-in-pager=sh", "pattern"])
        ));
        assert!(!escape_hatch_read_only(
            "grep",
            &a(&["--open-files-in-pager"])
        ));
        assert!(!escape_hatch_read_only("grep", &a(&["-Osh", "pattern"])));
        assert!(!escape_hatch_read_only("grep", &a(&["-nO", "pattern"])));
    }

    #[test]
    fn escape_hatch_read_only_covers_arg_dependent_listing_forms() {
        assert!(escape_hatch_read_only("rev-parse", &a(&["HEAD"])));
        assert!(escape_hatch_read_only(
            "worktree",
            &a(&["list", "--porcelain"])
        ));
        assert!(escape_hatch_read_only("branch", &a(&[])));
        assert!(escape_hatch_read_only("branch", &a(&["--show-current"])));
        assert!(escape_hatch_read_only("branch", &a(&["-a", "-vv"])));
        assert!(escape_hatch_read_only(
            "branch",
            &a(&["--list", "feature/*"])
        ));
        assert!(escape_hatch_read_only("remote", &a(&[])));
        assert!(escape_hatch_read_only("remote", &a(&["get-url", "origin"])));
    }

    #[test]
    fn escape_hatch_read_only_rejects_anything_that_writes() {
        assert!(!escape_hatch_read_only("worktree", &a(&["add", "../x"])));
        assert!(!escape_hatch_read_only("worktree", &a(&["prune"])));
        assert!(!escape_hatch_read_only("branch", &a(&["feature/x"])));
        assert!(!escape_hatch_read_only("branch", &a(&["-D", "feature/x"])));
        assert!(!escape_hatch_read_only(
            "branch",
            &a(&["--list", "-f", "x", "HEAD"])
        ));
        assert!(!escape_hatch_read_only(
            "branch",
            &a(&["--set-upstream-to=origin/x"])
        ));
        assert!(!escape_hatch_read_only("remote", &a(&["add", "up", "url"])));
        assert!(!escape_hatch_read_only(
            "remote",
            &a(&["set-url", "origin", "url"])
        ));
        assert!(!escape_hatch_read_only("commit", &a(&["-m", "x"])));
        assert!(!escape_hatch_read_only(
            "config",
            &a(&["--get", "user.name"])
        ));
    }
}
