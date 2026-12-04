//! Command classification: the policy core of the git-shim. Every `git
//! <subcommand> <args>` invocation gets classified into exactly one
//! disposition before the shim decides whether to exec real git.
//!
//! Fail-OPEN by default: a subcommand this policy doesn't explicitly
//! recognize is `Passthrough`, not `Deny`. This is a live shim sitting in
//! front of someone's daily-driver git usage -- it must never block a
//! legitimate operation just because its allowlist hasn't caught up with
//! git's full subcommand surface (submodule, bisect, notes, gc, lfs, ...).
//! Only the specific, deliberately-chosen cases below (protected-branch
//! checkout/switch/delete/rename, trust-root push, low-level plumbing,
//! mutating `worktree` subcommands) are ever denied -- those are known and
//! intentional, not "doesn't recognize it". `RedirectToWorktree` exists in
//! the `Disposition` enum for API completeness (mirroring the inspiration
//! project's 4-way model) but v1's policy never produces it — agentflare has
//! no per-agent worktree binding data available at classify time yet.
//!
//! `worktree`'s deny is further scoped: read-only subcommands (`list`,
//! `prune --dry-run`) always pass through regardless of tracking status --
//! decided right here since it only needs `args`. Mutating `worktree`
//! subcommands still classify as `Deny` from this pure function, same as
//! every other deny case above -- but `classify()` (the I/O-resolving
//! wrapper) then downgrades ANY deny to `Passthrough` when the repo isn't
//! actually agentflare-tracked (`agentflare_shim::in_scoped_project`).
//! Every one of this policy's protections exists for agentflare's own
//! orchestration; none of that rationale holds in a project agentflare
//! doesn't track, and this shim is installed globally on PATH, so without
//! that gate it would police ordinary git use in every unrelated project on
//! the machine too.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::branch::{current_branch, is_protected_branch, resolve_default_branch};
use crate::policy_config::ResolvedGitShimPolicy;

/// The exact CLI invocation the worktree-teardown deny message tells a
/// denied agent to run. Kept as a constant rather than inlined in the
/// message so the binary crate — the only place the clap definition lives —
/// can parse it against the real command tree in a test. It previously read
/// `agentflare git worktree audit --prune`, which never parsed at all: the
/// subcommand is `audit`, not `worktree audit`, and `prune` is a subcommand
/// rather than a flag. An agent following the message verbatim hit a clap
/// error, i.e. exactly the dead-end this message exists to remove.
pub const WORKTREE_PRUNE_COMMAND: &str = "agentflare git audit prune --all";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Disposition {
    Passthrough,
    RedirectToWorktree {
        path: PathBuf,
    },
    SilentExempt,
    Deny {
        reason: String,
    },
    /// The scope-check subprocess itself failed to reach a verdict (crashed,
    /// could not be spawned, or returned garbage) -- distinct from `Deny`,
    /// which is a deliberate policy verdict. Kept as its own serialized
    /// variant so the audit trail can tell "policy denied" apart from
    /// "scope-check itself broke" (item #472).
    ScopeCheckError {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub subcommand: String,
    pub args: Vec<String>,
    pub disposition: Disposition,
}

/// Trust-root paths a `push` must never carry changes to — agentflare's own
/// enforcement config, not something an agent should be able to push a
/// change to and quietly weaken. CI workflow config is included for the same
/// reason as `.githooks/`/`.agentflare/`: an agent that can silently rewrite
/// the pipeline that's supposed to catch its own mistakes has defeated that
/// check before it ever runs (the "wipes CI" scenario named in the
/// competitor audit that led to this addition).
///
/// Known limitation (confirmed empirically 2026-07-29, see item #321):
/// `resolve_trust_root_touch` diffs the pushed branch against the default
/// branch by NAME — when both are literally "master" (the ordinary bare
/// `git push`/`git push origin master` case), that's a self-diff and always
/// resolves `Clean`, so a direct push of the default branch is denied by the
/// blanket "can't push the default branch" rule regardless of what changed,
/// never by this list. This entry only changes the deny *message* once a
/// pushed branch legitimately diverges under a different name (feature
/// branch, or after #321's src:dest refspec fix) — it doesn't add new
/// protection against the direct-push case, which was already fully blocked.
pub(crate) const TRUST_ROOT_PATHS: &[&str] = &[
    ".githooks/",
    ".agentflare/",
    "Cargo.toml",
    ".github/workflows/",
    ".gitlab-ci.yml",
    ".circleci/",
];

/// `AGENTFLARE_GIT_TRUST_ROOT_PATHS`, comma-separated, appended to
/// `TRUST_ROOT_PATHS` -- e.g. `".githooks/,policy.toml"`. Empty/unset ->
/// no extra paths.
#[must_use]
pub fn extra_trust_root_paths_from_env() -> Vec<String> {
    std::env::var("AGENTFLARE_GIT_TRUST_ROOT_PATHS")
        .ok()
        .map(|v| {
            v.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// `true` if this invocation is (self-reportedly) agent-driven, not an
/// interactive human shell. Delegates to `flare_process::is_agent` (an
/// ancestor-process walk plus the `agent-detector` crate's env-marker
/// catalog, see that module's docs) rather than maintaining a second,
/// narrower hardcoded env-var list of the same kind `agentflare-shim` and
/// `flare-code::detect` each already carry -- `agent-detector` covers a much
/// wider agent catalog (opencode, codex, gemini, cursor, windsurf, aider,
/// devin, ...), not just the handful this crate used to check directly. The
/// `AGENTFLARE_AGENT` and `LEAN_CTX_AGENT` OR-clauses stay as second checks
/// alongside it: both are agentflare's own internal markers (the former set
/// by its orchestrator on subagents, the latter by `agentflare-shim`'s PATH
/// dispatcher and lean-ctx's own hook before it routes a command through
/// `lean-ctx -c git`), neither is something `agent-detector`'s external,
/// tool-agnostic catalog knows about, and `bypass_agent_env_var_bypasses_only_for_the_matching_agent`
/// (flare-git-shim's own tests) depends on `AGENTFLARE_AGENT` alone being
/// sufficient to count as agent-invoked. Without the `LEAN_CTX_AGENT` clause,
/// a caller reaching this shim through the dispatcher with only that marker
/// set (no recognized `agent-detector` marker, no `AGENTFLARE_AGENT`) would
/// be dispatched through `lean-ctx -c git` yet still classify as human here
/// -- letting it bypass the canonical-mutate guard this function backs
/// (item #637).
///
/// `AGENTFLARE_GIT_ASSUME_HUMAN`, when set to a non-empty value,
/// short-circuits this to `false` before either check runs -- but ONLY in
/// debug builds (`cfg!(debug_assertions)`). Release builds ignore it: any
/// agent could otherwise set it itself and switch off the whole agent gate
/// (item #647). Test-only escape hatch for suites that need to prove the
/// human path while running *under* an agent-driven session themselves
/// (see `flare-git-shim`'s `human_shim` test helper, which runs the debug
/// binary).
#[must_use]
pub fn agent_invocation_detected() -> bool {
    if cfg!(debug_assertions)
        && std::env::var_os("AGENTFLARE_GIT_ASSUME_HUMAN").is_some_and(|s| !s.is_empty())
    {
        return false;
    }
    flare_process::is_agent()
        || std::env::var_os("AGENTFLARE_AGENT").is_some_and(|s| !s.is_empty())
        || std::env::var_os("LEAN_CTX_AGENT").is_some_and(|s| !s.is_empty())
}

/// `true` if `subcommand`/`args` is a branch-*creating* form: `git checkout
/// -b/-B/--orphan <name>` and `git switch -c/-C/--create/--force-create/
/// --orphan <name>` -- including the attached short-option spellings
/// (`-bname`, `-Cname`, ...) and `--long=name`. These never detach HEAD
/// (the new branch is checked out instead) but they DO move the canonical
/// checkout off its current branch onto feature-branch work -- so the shim
/// keeps blocking them there, with an accurate reason rather than the
/// misleading "would detach HEAD" message (item #441 / vent #395). Scanning
/// stops at a bare `--` -- anything after it is a pathspec, not an option.
#[must_use]
pub fn is_branch_create(subcommand: &str, args: &[String]) -> bool {
    let (short_flags, long_flags): (&[&str], &[&str]) = match subcommand {
        "checkout" => (&["-b", "-B"], &["--orphan"]),
        "switch" => (&["-c", "-C"], &["--create", "--force-create", "--orphan"]),
        _ => return false,
    };
    for a in args {
        if a == "--" {
            break;
        }
        let is_short = short_flags.iter().any(|f| a.starts_with(f));
        let is_long = long_flags
            .iter()
            .any(|f| a == f || a.starts_with(&format!("{f}=")));
        if is_short || is_long {
            return true;
        }
    }
    false
}

/// `true` if `subcommand`/`args` would detach HEAD -- `git checkout
/// <target>` implicitly detaches when `target` isn't an existing local
/// branch (no `--detach` flag required for that form); `git switch` never
/// silently detaches, only `switch --detach`/`-d` does. `git checkout --
/// <pathspec>` (and any form with `--` before the target) restores files
/// and never touches HEAD at all. Branch-creating forms (`-b`/`-B`/`-c`/
/// `-C`) check out the new branch and never detach -- handled by
/// `is_branch_create` instead.
#[must_use]
pub fn would_detach_head(repo_root: &Path, subcommand: &str, args: &[String]) -> bool {
    match subcommand {
        "checkout" => {
            if args.iter().any(|a| a == "--") {
                return false; // path-restore form -- HEAD never moves
            }
            if args.iter().any(|a| a == "--detach") {
                return true;
            }
            if is_branch_create(subcommand, args) {
                return false; // `checkout -b <name>` checks out the new branch
            }
            let Some(target) = args.iter().find(|a| !a.starts_with('-')) else {
                return false; // e.g. bare `git checkout` -- doesn't move HEAD
            };
            !crate::shell::run_in_ok(
                repo_root,
                &[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{target}"),
                ],
            )
        }
        "switch" => args.iter().any(|a| a == "--detach" || a == "-d"),
        _ => false,
    }
}

/// Ordinary, non-destructive read-only subcommands — always `Passthrough`
/// regardless of args.
const READ_ONLY_SUBCOMMANDS: &[&str] = &[
    "status",
    "log",
    "diff",
    "show",
    "blame",
    "shortlog",
    "describe",
    "ls-files",
    "ls-tree",
    "cat-file",
    "grep",
    "reflog",
    "rev-parse",
    "rev-list",
    "symbolic-ref",
    "config",
    "remote",
    "tag",
    "fetch",
    "clone",
    "help",
    "version",
];

/// Whether `classify` passes `subcommand` through whatever its args, repo
/// or policy: lets the shim skip resolving a repo for it at all.
#[must_use]
pub fn is_read_only_subcommand(subcommand: &str) -> bool {
    READ_ONLY_SUBCOMMANDS.contains(&subcommand)
}

/// Ordinary mutating workflow commands, allowed by default — none of these
/// are individually dangerous the way `reset --hard`/`clean -f`/protected-
/// branch checkout/trust-root push are.
pub(crate) const ALLOWED_MUTATING_SUBCOMMANDS: &[&str] = &[
    "add",
    "commit",
    "merge",
    "rebase",
    "pull",
    "cherry-pick",
    "revert",
    "stash",
    "init",
    "restore",
    "reset",
    "clean",
];

/// Low-level plumbing that can bypass the higher-level checks above —
/// denied outright rather than reasoned about case by case.
pub(crate) const DENIED_PLUMBING_SUBCOMMANDS: &[&str] = &[
    "read-tree",
    "update-index",
    "apply",
    "hash-object",
    "mktree",
    "commit-tree",
    "update-ref",
];

/// `true` for the destructive ops that must be snapshotted before they run
/// (see `snapshot::snapshot_before`) — orthogonal to `Disposition`: a
/// destructive command is still `Passthrough`-classified (it's allowed),
/// but the shim binary must snapshot first.
#[must_use]
pub fn is_destructive(subcommand: &str, args: &[String]) -> bool {
    match subcommand {
        "reset" => args.iter().any(|a| a == "--hard"),
        "clean" => args.iter().any(|a| {
            a == "--force" || (a.starts_with('-') && !a.starts_with("--") && a.contains('f'))
        }),
        "checkout" | "switch" => args
            .iter()
            .any(|a| a == "-f" || a == "--force" || a == "-B"),
        _ => false,
    }
}

/// Commits by which `target` and `HEAD` have diverged, when a `reset
/// --soft`/`--mixed` onto `target` would stage more than the caller's
/// intended change — i.e. neither ref is an ancestor of the other.
/// `--soft`/`--mixed` leave the working tree untouched and just move HEAD,
/// so the diff that ends up staged is `old_HEAD_tree` vs `target_tree`: when
/// `target` is a strict ancestor or descendant of HEAD (a clean fast-forward
/// either direction), that diff is exactly the commit(s) between them, which
/// is what the command is for. Once they've diverged, that same diff also
/// carries every change unique to `target`'s side — unrelated drift the
/// caller likely never intended to stage (item #98's live incident: `reset
/// --soft origin/master` from a stale branch staged a phantom crate deletion
/// that was actually a refactor on master, not a removal).
///
/// `None` if there's no divergence to warn about, or if it can't be
/// determined (unresolvable target, ...) — fails open, matching this
/// policy's bias toward never warning on something it can't actually reason
/// about.
fn reset_soft_divergence(repo_root: &Path, target: &str) -> Option<u32> {
    let head_is_ancestor =
        crate::shell::run_in_ok(repo_root, &["merge-base", "--is-ancestor", "HEAD", target]);
    let target_is_ancestor =
        crate::shell::run_in_ok(repo_root, &["merge-base", "--is-ancestor", target, "HEAD"]);
    if head_is_ancestor || target_is_ancestor {
        return None; // clean fast-forward in one direction or the other
    }
    let counts = crate::shell::run_in(
        repo_root,
        &[
            "rev-list",
            "--left-right",
            "--count",
            &format!("HEAD...{target}"),
        ],
    )
    .ok()?;
    let mut counts = counts.split_whitespace();
    let unique_to_head: u32 = counts.next()?.parse().ok()?;
    let unique_to_target: u32 = counts.next()?.parse().ok()?;
    Some(unique_to_head + unique_to_target)
}

/// `Some(warning)` if `subcommand`/`args` is a `reset --soft`/`--mixed`
/// targeting a ref that's diverged from HEAD (see `reset_soft_divergence`).
/// `--hard` is deliberately excluded — that's `is_destructive`'s job (a
/// working-tree-loss concern, already snapshotted before it runs), and
/// orthogonal to this one (a staged-diff surprise concern, which `--hard`
/// can't cause since it discards the index along with everything else).
#[must_use]
pub fn reset_soft_divergence_warning(
    repo_root: &Path,
    subcommand: &str,
    args: &[String],
) -> Option<String> {
    if subcommand != "reset" || !args.iter().any(|a| a == "--soft" || a == "--mixed") {
        return None;
    }
    let target = args
        .iter()
        .take_while(|a| a.as_str() != "--")
        .find(|a| !a.starts_with('-'))?;
    let commits = reset_soft_divergence(repo_root, target)?;
    Some(format!(
        "'{target}' and HEAD have diverged by {commits} commit(s) — `reset --soft`/`--mixed` will stage the full content diff between them, not just your intended change. Consider `git cherry-pick` onto a fresh branch instead."
    ))
}

/// Pure classification core — no I/O, so it's unit-testable with fixed
/// inputs. `default_branch` is the repo's resolved default branch.
/// `trust_root_touch` and `push_targets_default_branch` are pre-resolved by
/// the caller (both require resolving the actual pushed branch, hence not
/// something a pure function can determine itself) and are only consulted
/// when `subcommand == "push"`.
#[must_use]
pub fn classify_pure(
    subcommand: &str,
    args: &[String],
    default_branch: &str,
    trust_root_touch: &TrustRootTouch,
    push_targets_default_branch: bool,
    working_tree_clean: bool,
    policy: &ResolvedGitShimPolicy,
) -> Disposition {
    if READ_ONLY_SUBCOMMANDS.contains(&subcommand)
        || policy
            .allowed_mutating_subcommands
            .iter()
            .any(|s| s.as_str() == subcommand)
    {
        return Disposition::Passthrough;
    }
    if policy
        .denied_plumbing_subcommands
        .iter()
        .any(|s| s.as_str() == subcommand)
    {
        return Disposition::Deny {
            reason: format!(
                "'git {subcommand}' is a low-level plumbing command blocked by the agentflare git shim — it can bypass the checks this shim applies to higher-level commands."
            ),
        };
    }
    match subcommand {
        // Deletion/rename lumped with checkout/switch below: `git branch
        // -D/-M <name>` is a second way to destroy or rename the protected
        // branch's local ref, not covered by the checkout/switch guard.
        // Every other `branch` usage (listing, creating a new branch,
        // --set-upstream-to, ...) stays Passthrough.
        "branch" => {
            let deletes_or_renames = args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-D" | "-d" | "--delete" | "-M" | "-m" | "--move"
                )
            });
            if !deletes_or_renames {
                return Disposition::Passthrough;
            }
            let targets: Vec<&str> = args
                .iter()
                .filter(|a| !a.starts_with('-'))
                .map(String::as_str)
                .collect();
            if targets
                .iter()
                .any(|t| is_protected_branch(t, Some(default_branch)))
            {
                Disposition::Deny {
                    reason: "this 'git branch' invocation would delete or rename the repo's default branch — blocked by the agentflare git shim.".to_string(),
                }
            } else {
                Disposition::Passthrough
            }
        }
        "checkout" | "switch" => {
            let Some(target) = args.iter().find(|a| !a.starts_with('-')) else {
                return Disposition::Passthrough; // no target arg (e.g. `git switch -`) — nothing to protect against
            };
            if is_protected_branch(target, Some(default_branch)) && !working_tree_clean {
                Disposition::Deny {
                    reason: format!(
                        "'{target}' is this repo's default branch and the working tree has uncommitted changes — switching would carry them onto '{target}', so the agentflare git shim blocked it. Commit them on a feature branch (or `git stash push -u -m <tag>`) and retry: a checkout/switch of '{target}' from a clean tree is allowed. For item work, call `item(action=\"claim\", id=<item>)` to get an isolated worktree instead (not the standalone `claim`/`mcp__flare__claim` tool, which only takes a scope lock)."
                    ),
                }
            } else {
                Disposition::Passthrough
            }
        }
        // Trust-root touches are only blocked when the push targets the
        // default branch directly. A trust-root change pushed to a feature
        // branch still has to clear a PR review before it reaches the
        // default branch — the same safety net that already applies to
        // every other kind of change — so blocking it here too just forces
        // routine work (adding a crate/dependency) through a manual push
        // every time, without adding real protection over the default-
        // branch guard below.
        "push" => match trust_root_touch {
            TrustRootTouch::Touched(paths) if push_targets_default_branch => Disposition::Deny {
                reason: format!(
                    "this push carries changes to a trust-root path ({}) and targets the repo's default branch '{default_branch}' — blocked by the agentflare git shim. Push a feature/worktree branch and open a PR instead.",
                    paths.join(", ")
                ),
            },
            TrustRootTouch::Touched(_) => Disposition::Passthrough,
            TrustRootTouch::Unknown if push_targets_default_branch => Disposition::Deny {
                reason: format!(
                    "this push's diff against trust-root paths ({}) could not be verified, and it targets the repo's default branch '{default_branch}' — blocked by the agentflare git shim as a precaution.",
                    policy.trust_root_paths.join(", ")
                ),
            },
            TrustRootTouch::Unknown => Disposition::Passthrough,
            TrustRootTouch::Clean if push_targets_default_branch => Disposition::Deny {
                reason: format!(
                    "pushing the default branch '{default_branch}' to a remote is blocked by the agentflare git shim — push a feature/worktree branch and open a PR instead."
                ),
            },
            TrustRootTouch::Clean => Disposition::Passthrough,
        },
        "worktree" => {
            let is_read_only = match args.first().map(String::as_str) {
                Some("list") => true,
                Some("prune") => args.iter().any(|a| a == "--dry-run"),
                _ => false,
            };
            if is_read_only {
                Disposition::Passthrough
            } else {
                // Distinguish provisioning (`add`) from teardown (`remove`/
                // `prune`): an agent denied mid-teardown needs the exact
                // tool+action that owns cleanup, not the provisioning call.
                let teardown = matches!(
                    args.first().map(String::as_str),
                    Some("remove") | Some("prune")
                );
                let reason = if teardown {
                    format!(
                        "'git worktree remove/prune' is orchestrator-managed by agentflare — to tear down an item's worktree call `item(action=\"check_merge\", id=<item>)` once its PR merges, or `item(action=\"release\", id=<item>)`; to prune stale worktrees run `{WORKTREE_PRUNE_COMMAND}`, or from an MCP-only session call `item(action=\"doctor\", reclaim=true)` (same scan/reclaim as `agentflare git doctor --reclaim`)."
                    )
                } else {
                    "'git worktree' is orchestrator-managed by agentflare — call `item(action=\"claim\", id=<item>)` to provision one. (Not the standalone `claim`/`mcp__flare__claim` tool -- that only takes a scope lock and does not create a worktree.)".to_string()
                };
                Disposition::Deny { reason }
            }
        }
        // Fail-open: anything not explicitly matched above is allowed through
        // unchanged. This shim must never block a git subcommand it simply
        // hasn't been taught about yet.
        _ => Disposition::Passthrough,
    }
}

/// Result of checking whether a `push` would carry changes to a trust-root
/// path — `Touched` names exactly the matched path(s) so the shim's deny
/// message doesn't have to fall back to listing every pattern it knows
/// about, forcing the caller to guess which one actually applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustRootTouch {
    Clean,
    Touched(Vec<String>),
    /// The diff couldn't be read at all — fail closed rather than assume
    /// `Clean`, but say so plainly instead of naming paths that were never
    /// actually confirmed.
    Unknown,
}

/// Resolves whether pushing would carry changes to a trust-root path —
/// inspects the diff between `branch` and `target` and names exactly which
/// configured pattern(s) matched. Fails to `Unknown` (still blocks) if that
/// diff can't be determined at all: an unreadable diff is not a safe
/// default to let through, but the caller shouldn't claim to know which
/// path caused it.
#[must_use]
pub fn resolve_trust_root_touch(
    repo_root: &Path,
    branch: &str,
    target: &str,
    trust_root_paths: &[String],
) -> TrustRootTouch {
    let range = format!("{target}...{branch}");
    // Bound large diffs before allocating the entire path listing; overflow is unverifiable.
    match crate::shell::run_in_lines_bounded(
        repo_root,
        &["diff", "--name-only", &range],
        TRUST_ROOT_DIFF_MAX_PATHS,
    ) {
        Ok(names) => {
            let mut matched: Vec<String> = names
                .into_iter()
                .filter(|f| trust_root_paths.iter().any(|p| f.starts_with(p.as_str())))
                .collect();
            matched.sort();
            matched.dedup();
            if matched.is_empty() {
                TrustRootTouch::Clean
            } else {
                TrustRootTouch::Touched(matched)
            }
        }
        Err(_) => TrustRootTouch::Unknown,
    }
}

/// Match the scope-check changed-path cap.
const TRUST_ROOT_DIFF_MAX_PATHS: usize = 50_000;

/// Commit options whose values must not be mistaken for pathspecs.
const VALUE_TAKING_COMMIT_FLAGS: &[&str] = &[
    "--message",
    "--file",
    "--reuse-message",
    "--reedit-message",
    "--fixup",
    "--squash",
    "--author",
    "--date",
    "--template",
    "--cleanup",
    "--trailer",
];

/// Whether a commit can include unstaged content. Unknown options keep the broader check.
#[must_use]
pub fn commit_includes_unstaged(args: &[String]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        i += 1;
        if a == "--" {
            return i < args.len();
        }
        if a.starts_with('-') && !a.starts_with("--") && a.len() > 1 {
            for (at, flag) in a[1..].char_indices() {
                match flag {
                    'm' | 'F' | 'C' | 'c' | 't' => {
                        // Everything after a value flag is its attached value, even `a`/`i`/`p`.
                        if at + 2 == a.len() {
                            i += 1;
                        }
                        break;
                    }
                    'S' | 'u' => break, // optional attached value
                    'q' | 'v' | 's' | 'n' | 'e' | 'z' | 'o' => {}
                    _ => return true,
                }
            }
            continue;
        }
        let name = a.split('=').next().unwrap_or(a);
        if VALUE_TAKING_COMMIT_FLAGS.contains(&name) {
            if a == name {
                i += 1;
            }
            continue;
        }
        if !matches!(
            name,
            "--quiet"
                | "--verbose"
                | "--signoff"
                | "--no-signoff"
                | "--no-verify"
                | "--amend"
                | "--no-edit"
                | "--edit"
                | "--reset-author"
                | "--only"
                | "--allow-empty"
                | "--allow-empty-message"
                | "--no-post-rewrite"
                | "--dry-run"
                | "--short"
                | "--branch"
                | "--porcelain"
                | "--long"
                | "--null"
                | "--status"
                | "--no-status"
                | "--gpg-sign"
                | "--no-gpg-sign"
                | "--untracked-files"
        ) {
            return true; // pathspec, working-tree flag, or unknown option (including abbreviations)
        }
    }
    false
}

/// One ref a `push` invocation would actually write, split into the two
/// halves classification needs separately: `source` is the local content
/// being pushed (what a trust-root diff runs against), `destination` is the
/// remote ref name being written to (what `is_protected_branch` gates on).
/// For a plain (no-colon) refspec, or the no-refspec fallback, the two are
/// the same branch name; a `src:dest` refspec is the one case they diverge.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PushRef {
    source: String,
    destination: String,
}

fn strip_ref_prefix(name: &str) -> String {
    name.strip_prefix("refs/heads/").unwrap_or(name).to_string()
}

/// Every local branch name, for `--all`/`--mirror` (which push every local
/// branch to its identically-named remote ref, not something namable from
/// `args` alone). `None` if the listing itself fails -- callers must treat
/// that as an unresolvable push, not as "no branches to worry about".
fn local_branches(repo_root: &Path) -> Option<Vec<String>> {
    crate::shell::run_in(
        repo_root,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads/"],
    )
    .ok()
    .map(|out| {
        out.lines()
            .map(str::to_string)
            .filter(|s| !s.is_empty())
            .collect()
    })
}

/// One refspec argument (e.g. `feature/x`, `feature/x:master`, `:master` for
/// a remote-delete) into its source/destination pair. A bare name with no
/// colon pushes to a remote ref of the same name. An empty source half
/// (delete form) has no local content to diff -- `destination` doubles as
/// `source` so the trust-root diff below self-diffs to `Clean` (nothing was
/// pushed), while `is_protected_branch` on `destination` still catches
/// "this deletes the default branch remotely".
fn parse_refspec(spec: &str) -> PushRef {
    // A leading `+` force-marks the whole refspec (`+master`,
    // `+feature/x:master`) -- strip it before parsing. Left in place, the
    // no-colon case below carries it straight into `source`/`destination`
    // (`"+master"`), which then silently fails to match the default branch
    // name and lets a force push of the default branch slip the
    // direct-push guard entirely.
    let spec = spec.strip_prefix('+').unwrap_or(spec);
    match spec.split_once(':') {
        Some((src, dst)) if !dst.is_empty() => {
            let dst = strip_ref_prefix(dst);
            PushRef {
                source: if src.is_empty() {
                    dst.clone()
                } else {
                    strip_ref_prefix(src)
                },
                destination: dst,
            }
        }
        _ => {
            let name = strip_ref_prefix(spec.split(':').next().unwrap_or(spec));
            PushRef {
                source: name.clone(),
                destination: name,
            }
        }
    }
}

/// `git push` flags that consume a separate following argument (as opposed
/// to the `--flag=value` form, which already reads as one token starting
/// with `-` and is dropped whole by the flag filter below). Left
/// unhandled, the value token (e.g. the `myrepo.git` in `--repo myrepo.git
/// feature/x`) reads as an ordinary positional and throws off the
/// `non_flags[0]` = remote / `non_flags[1..]` = refspecs split -- in the
/// worst case (no explicit refspec) shifting a real branch name out of
/// position and silently swapping in the flag's value as the "branch"
/// being pushed, which then never matches the default branch name.
const VALUE_TAKING_PUSH_FLAGS: &[&str] =
    &["-o", "--push-option", "--receive-pack", "--repo", "--exec"];

/// Positional (non-flag) arguments, with the value token following any
/// `VALUE_TAKING_PUSH_FLAGS` entry dropped alongside the flag itself.
fn non_flag_args(args: &[String]) -> Vec<&str> {
    let mut out = Vec::with_capacity(args.len());
    let mut skip_next = false;
    for a in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if a.starts_with('-') {
            if VALUE_TAKING_PUSH_FLAGS.contains(&a.as_str()) {
                skip_next = true;
            }
            continue;
        }
        out.push(a.as_str());
    }
    out
}

/// Resolves every ref a `push` invocation would actually write, skipping
/// flags positionally (`-u`, `--force`, `--force-with-lease`, ...) rather
/// than assuming fixed indices -- a flag before the remote/refspec (e.g.
/// `git push -u origin feature/x`) previously threw off a fixed-index read,
/// misreading the remote name (`"origin"`) as the branch being pushed.
/// Models the push shapes agentflare's own audit found `pushed_branch`
/// collapsing into a single (wrong) branch name (item #321):
/// - an explicit `src:dest` refspec (or several) -- each pair kept separate,
///   so e.g. `git push origin feature/x:master` is judged on `master` (the
///   actual write target), not `feature/x` (what was previously read as the
///   pushed branch, silently bypassing default-branch protection).
/// - `--all` -- every local branch, each to its same-named remote ref, not
///   just the one branch a positional read would find.
/// - `--mirror` -- pushes every ref (branches, tags, and deletes anything
///   present remotely but not locally), a strictly larger surface than
///   `local_branches` enumerates. Approximating it as "every local branch"
///   could miss exactly the kind of write this exists to catch, so it's
///   treated as unresolvable rather than under-approximated.
/// - `--tags` with no explicit refspec -- pushes every tag, not a branch;
///   there's nothing here for branch-protection/trust-root checks to
///   inspect, so no ref (not even a current-branch fallback) applies.
/// - no refspec at all (bare `git push`, or `git push <remote>`) -- falls
///   back to the current checked-out branch, pushed to itself.
///
/// `None` means the push's targets couldn't be resolved at all (branch
/// enumeration failed, or there's no current branch to fall back to) --
/// callers must fail closed rather than assume nothing risky is being
/// pushed.
fn pushed_refs(repo_root: &Path, args: &[String]) -> Option<Vec<PushRef>> {
    if args.iter().any(|a| a == "--mirror") {
        return None;
    }
    if args.iter().any(|a| a == "--all") {
        return local_branches(repo_root).map(|branches| {
            branches
                .into_iter()
                .map(|b| PushRef {
                    source: b.clone(),
                    destination: b,
                })
                .collect()
        });
    }
    let non_flags = non_flag_args(args);
    if args.iter().any(|a| a == "--tags") && non_flags.len() <= 1 {
        return Some(Vec::new());
    }
    if non_flags.len() <= 1 {
        let branch = current_branch(repo_root)?;
        return Some(vec![PushRef {
            source: branch.clone(),
            destination: branch,
        }]);
    }
    Some(non_flags[1..].iter().map(|r| parse_refspec(r)).collect())
}

/// Folds `resolve_trust_root_touch` over every pushed ref's `source` --
/// `Touched` wins over `Unknown` wins over `Clean`, and matched paths union
/// across refs, so a trust-root change on ANY pushed ref is caught rather
/// than only the first/only one a single-branch read would have inspected.
fn combined_trust_root_touch(
    repo_root: &Path,
    refs: &[PushRef],
    default_branch: &str,
    trust_root_paths: &[String],
) -> TrustRootTouch {
    let mut touched: Vec<String> = Vec::new();
    let mut saw_unknown = false;
    for r in refs {
        match resolve_trust_root_touch(repo_root, &r.source, default_branch, trust_root_paths) {
            TrustRootTouch::Touched(paths) => touched.extend(paths),
            TrustRootTouch::Unknown => saw_unknown = true,
            TrustRootTouch::Clean => {}
        }
    }
    if !touched.is_empty() {
        touched.sort();
        touched.dedup();
        TrustRootTouch::Touched(touched)
    } else if saw_unknown {
        TrustRootTouch::Unknown
    } else {
        TrustRootTouch::Clean
    }
}

/// I/O-resolving entry point: resolves the default branch, (for `push` with
/// a resolvable branch/target pair) whether the push touches a trust-root
/// path, and (for a checkout/switch onto the default branch) whether the
/// working tree is clean, then delegates to `classify_pure`.
#[must_use]
pub fn classify(repo_root: &Path, subcommand: &str, args: &[String]) -> Event {
    classify_with_home(repo_root, subcommand, args, dirs::home_dir().as_deref())
}

/// Same as `classify`, but with the `in_scoped_project` home boundary
/// injectable -- the real ambient home dir's exact path (short-name vs.
/// long-name forms, drive/case differences) isn't something a test should
/// depend on to stay deterministic across platforms/CI runners; a synthetic
/// `home` here mirrors how `agentflare_shim::in_scoped_project`'s own tests
/// already avoid that dependency.
#[must_use]
pub fn classify_with_home(
    repo_root: &Path,
    subcommand: &str,
    args: &[String],
    home: Option<&Path>,
) -> Event {
    // `classify_pure` passes these through before consulting anything else,
    // and the untracked-repo gate below only ever relaxes a deny -- so skip
    // the policy load and the default-branch `git symbolic-ref` spawn the
    // shim would otherwise pay on every agent read (`status`, `log`, ...).
    if is_read_only_subcommand(subcommand) {
        return Event {
            subcommand: subcommand.to_string(),
            args: args.to_vec(),
            disposition: Disposition::Passthrough,
        };
    }
    let policy = crate::policy_config::resolve(repo_root, home).unwrap_or_else(|e| {
        eprintln!(
            "WARNING: agentflare git-shim config at {} is invalid ({}) -- \
             using baseline policy only, no config-sourced additions applied. \
             Git operations are not blocked by this; fix the file to restore \
             your customizations.",
            e.path.display(),
            e.source
        );
        ResolvedGitShimPolicy::baseline()
    });
    let default_branch = resolve_default_branch(repo_root);
    // Resolve every ref the push actually writes, then derive both push
    // facts from the full set: whether ANY destination *is* the default
    // branch (direct push blocked in favour of a PR), and -- only then --
    // whether ANY of them carries trust-root changes. `classify_pure`
    // never looks at `trust_root_touch` unless `targets_default_branch` is
    // true (every match arm below it is gated on that), so checking it
    // first skips `combined_trust_root_touch`'s `git diff` subprocesses
    // entirely for the common case of a push that isn't touching the
    // default branch. An unresolvable push mode/refspec (`pushed_refs`
    // returning `None`) fails closed -- forcing `targets_default_branch`
    // true regardless of `trust_root_touch` is what actually makes that
    // closed: `classify_pure`'s `Unknown` arm only denies when paired with
    // `targets_default_branch`, so leaving it `false` here would let an
    // unresolvable push straight through.
    let (trust_root_touch, targets_default_branch) = if subcommand == "push" {
        match pushed_refs(repo_root, args) {
            Some(refs) => {
                let targets_default_branch = refs
                    .iter()
                    .any(|r| is_protected_branch(&r.destination, Some(&default_branch)));
                let trust_root_touch = if targets_default_branch {
                    combined_trust_root_touch(
                        repo_root,
                        &refs,
                        &default_branch,
                        &policy.trust_root_paths,
                    )
                } else {
                    TrustRootTouch::Clean
                };
                (trust_root_touch, targets_default_branch)
            }
            None => (TrustRootTouch::Unknown, true),
        }
    } else {
        (TrustRootTouch::Clean, false)
    };
    // Only pay for a `git status --porcelain` when it can actually change the
    // outcome: a checkout/switch onto the protected branch. Every other
    // subcommand (and a checkout/switch of anything else) leaves this `true`
    // and `classify_pure` never looks at it outside that one arm.
    //
    // `is_dirty_checked` (not `is_dirty`) so a `git status` failure fails
    // closed -- an unreadable tree state must not be treated as "clean" and
    // silently wave a protected-branch checkout through.
    let working_tree_clean = if matches!(subcommand, "checkout" | "switch")
        && args
            .iter()
            .find(|a| !a.starts_with('-'))
            .is_some_and(|target| is_protected_branch(target, Some(&default_branch)))
    {
        crate::doctor::is_dirty_checked(repo_root) == Some(false)
    } else {
        true
    };
    let mut disposition = classify_pure(
        subcommand,
        args,
        &default_branch,
        &trust_root_touch,
        targets_default_branch,
        working_tree_clean,
        &policy,
    );
    // Every deny above (protected-branch checkout/switch/delete/rename,
    // trust-root push, plumbing block, worktree) exists to protect agentflare's
    // own orchestration in a project it actually tracks. None of that rationale
    // holds in an untracked repo -- this shim is installed globally on PATH, so
    // without this gate it would police ordinary git use in every unrelated
    // project on the machine too, which is worse than the risk it's meant to
    // prevent. `in_scoped_project` is agentflare-shim's own established
    // project-detection walk-up (shared so this doesn't reinvent it).
    if matches!(disposition, Disposition::Deny { .. })
        && !agentflare_shim::in_scoped_project(repo_root, home)
    {
        disposition = Disposition::Passthrough;
    }
    Event {
        subcommand: subcommand.to_string(),
        args: args.to_vec(),
        disposition,
    }
}

#[cfg(test)]
#[path = "classify_tests.rs"]
mod tests;
