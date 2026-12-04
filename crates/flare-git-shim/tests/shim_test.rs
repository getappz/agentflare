//! Integration tests: spawn the actual compiled shim binary against a real
//! temp repo, same as a caller on PATH would invoke it. `AGENTFLARE_HOME_OVERRIDE`
//! keeps the audit log out of the developer's real home directory.
//!
//! Test fixture setup goes through `flare_git_core::shell` (not a bare
//! `Command::new("git")`) so it resolves the real git binary the same
//! safe way the shim itself does -- a raw `Command::new("git")` here would
//! hit the exact self-resolution hazard `shell::git_binary` exists to
//! avoid, since this test binary also runs with the shared cargo
//! target/debug dir (where the shim's own `git.exe` lives) on PATH.

use std::path::Path;
use std::process::{Command, Output};

fn init_repo() -> tempfile::TempDir {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path();
    flare_git_core::shell::run_in(path, &["init", "-b", "master"]).unwrap();
    flare_git_core::shell::run_in(path, &["config", "user.email", "test@test.com"]).unwrap();
    flare_git_core::shell::run_in(path, &["config", "user.name", "Test"]).unwrap();
    flare_git_core::shell::run_in(path, &["commit", "--allow-empty", "-m", "initial"]).unwrap();
    // All denials are now scoped to agentflare-tracked repos -- these tests
    // are about the deny logic itself, so mark this fixture as tracked.
    std::fs::create_dir_all(path.join(".agentflare")).unwrap();
    dir
}

/// Runs the compiled shim binary (built by this crate as `git`/`git.exe`)
/// against `repo`, with a scratch `AGENTFLARE_HOME_OVERRIDE` so the audit
/// log doesn't land in the developer's real `~/.agentflare/`.
///
/// Sets `CLAUDECODE=1` so every test below exercises the shim's actual
/// policy path deterministically, regardless of whether the test process
/// itself happens to inherit an ambient agent marker (it does, running
/// under Claude Code) -- without this, these tests would silently start
/// passing for the wrong reason (the agent-only gate short-circuiting to
/// real git) instead of testing the classify/deny logic they claim to.
/// Tests that specifically want to exercise *human* (non-agent) behavior
/// use `human_shim` below instead of this helper.
fn shim(repo: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_git"))
        .args(args)
        .current_dir(repo)
        .env("AGENTFLARE_HOME_OVERRIDE", home)
        .env("CLAUDECODE", "1")
        .output()
        .unwrap()
}

/// Every env var `agent-detector` 0.2.1 recognizes (`crates/flare-git-core`'s
/// pinned version) -- kept in sync manually since the crate doesn't expose
/// its catalog publicly (`agents` is a private module). `human_shim` strips
/// all of these rather than clearing the whole environment: an `env_clear`
/// attempt broke real-git resolution (`which_in`'s path filtering needs more
/// of the ambient environment than just `PATH`), and stripping only the
/// small legacy hardcoded list this crate used to check would silently miss
/// whichever of `agent-detector`'s much wider catalog (`COPILOT_*`,
/// `REPL_ID`, `CURSOR_TRACE_ID`, `CODEX_SANDBOX`, ...) happens to already be
/// set in a given CI runner, making these tests flaky for the wrong reason
/// instead of proving human passthrough actually holds. Includes both of
/// `agent-detector`'s "standard" tier vars (`AI_AGENT`, `AGENT`) -- this
/// process is itself running under Claude Code, which sets `AI_AGENT`
/// ambiently, so omitting these caused these exact tests to fail here.
const AGENT_DETECTOR_ENV_VARS: &[&str] = &[
    "AI_AGENT",
    "AGENT",
    "CURSOR_TRACE_ID",
    "CURSOR_AGENT",
    "CURSOR_EXTENSION_HOST_ROLE",
    "GEMINI_CLI",
    "CODEX_SANDBOX",
    "CODEX_CI",
    "CODEX_THREAD_ID",
    "ANTIGRAVITY_AGENT",
    "AUGMENT_AGENT",
    "OPENCODE_CLIENT",
    "CLAUDECODE",
    "CLAUDE_CODE",
    "CLINE_ACTIVE",
    "GOOSE_TERMINAL",
    "OPENCLAW_SHELL",
    "PI_CODING_AGENT",
    "ROO_ACTIVE",
    "TRAE_AI_SHELL_ID",
    "REPL_ID",
    "COPILOT_MODEL",
    "COPILOT_ALLOW_ALL",
    "COPILOT_GITHUB_TOKEN",
    "ASTRBOT_CLI",
    "AUTOHAND_CLI",
    "BASH_AGENT_HOME",
    "CLAWHUB_WORKDIR",
];

/// Same as `shim`, but for tests exercising *human* (non-agent) behavior:
/// strips every `AGENT_DETECTOR_ENV_VARS` entry plus `AGENTFLARE_AGENT` and
/// `LEAN_CTX_AGENT` (agentflare's own markers, which `agent-detector` doesn't
/// know about) from the inherited environment, rather than relying on
/// ambient absence of whichever one happens not to be set -- `LEAN_CTX_AGENT`
/// in particular IS ambient here, since this whole suite runs under lean-ctx.
/// Also sets `AGENTFLARE_GIT_ASSUME_HUMAN=1` to short-circuit
/// `flare_process::agent`'s ancestor-process walk, which scans parent processes
/// for agent markers -- a signal that survives env-var stripping when this
/// test suite itself runs under an agent-driven session
/// (opencode/claude/cursor/...), and would otherwise make these "human"
/// assertions fail for real agent sessions even though the code path being
/// exercised is correct.
fn human_shim(repo: &Path, home: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_git"));
    cmd.args(args)
        .current_dir(repo)
        .env("AGENTFLARE_HOME_OVERRIDE", home)
        .env("AGENTFLARE_GIT_ASSUME_HUMAN", "1");
    for var in AGENT_DETECTOR_ENV_VARS {
        cmd.env_remove(var);
    }
    cmd.env_remove("AGENTFLARE_AGENT");
    cmd.env_remove("LEAN_CTX_AGENT");
    cmd.output().unwrap()
}

#[test]
fn read_only_command_passes_through_and_succeeds() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let out = shim(repo.path(), home.path(), &["status"]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn untracked_repo_commit_never_runs_scope_or_secret_checks() {
    let repo = init_repo();
    std::fs::remove_dir(repo.path().join(".agentflare")).unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_git"))
        .args(["commit", "--allow-empty", "-m", "untracked"])
        .current_dir(repo.path())
        .env("CLAUDECODE", "1")
        .env("AGENTFLARE_HOME_OVERRIDE", home.path())
        .env(
            "AGENTFLARE_GIT_SCOPE_CHECK_BIN",
            home.path().join("missing-checker"),
        )
        .env_remove("AGENTFLARE_GIT_BYPASS")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn checkout_to_protected_branch_is_denied_and_real_git_never_runs() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    assert!(flare_git_core::shell::run_in_ok(
        repo.path(),
        &["checkout", "-b", "feature/x"]
    ));
    // A clean tree now passes checkout/switch to the default branch through
    // on its own, so dirty it here to actually exercise the deny path.
    std::fs::write(repo.path().join("dirty.txt"), "dirty").unwrap();

    let out = shim(repo.path(), home.path(), &["checkout", "master"]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("denied"), "{stderr}");

    // Real git must never have run -- still on feature/x.
    let branch = flare_git_core::shell::run_in(repo.path(), &["branch", "--show-current"]).unwrap();
    assert_eq!(branch.trim(), "feature/x");
}

#[test]
fn unrecognized_subcommand_passes_through_to_real_git() {
    // Fail-open: a subcommand this shim doesn't recognize is not denied by
    // the shim -- it's handed to real git unchanged, which then rejects it
    // for its OWN reason ("not a git command"), not "denied by the shim".
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let out = shim(repo.path(), home.path(), &["some-made-up-subcommand"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("denied"), "{stderr}");
}

#[test]
fn escape_hatch_denies_ls_remote_before_running_upload_pack() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let marker = repo.path().join("upload-pack-ran");
    let out = shim(
        repo.path(),
        home.path(),
        &[
            "-C",
            repo.path().to_str().unwrap(),
            "ls-remote",
            "--upload-pack=echo ran > upload-pack-ran; exit 1",
            ".",
        ],
    );
    assert!(
        !marker.exists(),
        "upload-pack helper ran through the read escape"
    );
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("denied"), "{stderr}");
    let audit = std::fs::read_to_string(home.path().join(".agentflare/audit/git.jsonl")).unwrap();
    assert!(audit.contains("ls-remote"), "{audit}");
}

#[test]
fn escape_hatch_flags_are_denied_for_mutating_subcommands() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let out = shim(
        repo.path(),
        home.path(),
        &["-C", "/tmp", "commit", "-m", "x"],
    );
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("denied"), "{stderr}");
}

#[test]
fn escape_hatch_flags_are_allowed_for_read_only_subcommands() {
    // A read-only `git -C <path> log`/`status`/`diff`/`show` can't mutate
    // anything this shim's policy protects, so it passes straight through
    // instead of being denied outright for "cannot classify safely".
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let out = shim(
        repo.path(),
        home.path(),
        &["-C", repo.path().to_str().unwrap(), "log", "-1"],
    );
    assert!(out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("denied"), "{stderr}");
}

#[test]
fn escape_hatch_read_only_with_output_is_denied() {
    // `diff`/`log`/`show` are read-only EXCEPT with `--output=<file>`, which
    // writes the filesystem -- a "read-only" escape can't be allowed to
    // mutate anything (CodeRabbit finding on #527).
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let out = shim(
        repo.path(),
        home.path(),
        &[
            "-C",
            repo.path().to_str().unwrap(),
            "diff",
            "--output=/tmp/escape-hatch.diff",
        ],
    );
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("denied"), "{stderr}");
}

#[test]
fn escape_hatch_mutating_commit_from_non_repo_dir_is_denied() {
    // A `git -C <repo> commit` invoked from a NON-repository directory must
    // still be denied -- the escape-hatch parse has to run before the
    // "not in a repo" fast path, or this would skip straight to exec_real
    // and bypass the mutating-command deny (CodeRabbit finding on #527).
    let repo = init_repo();
    let outside = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let out = shim(
        outside.path(),
        home.path(),
        &["-C", repo.path().to_str().unwrap(), "commit", "-m", "x"],
    );
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("denied"), "{stderr}");
}

/// Item #770 theme c: the benign reads agents reach for across worktrees
/// (`rev-parse`, `ls-files`, `branch --show-current`, `worktree list`,
/// `remote -v`) used to be denied outright alongside the mutating cases.
#[test]
fn escape_hatch_lets_benign_reads_through_beyond_log_status_diff_show() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let repo_path = repo.path().to_str().unwrap();
    for read in [
        &["rev-parse", "HEAD"][..],
        &["rev-parse", "--show-toplevel"],
        &["ls-files"],
        &["branch", "--show-current"],
        &["branch", "-a"],
        &["worktree", "list"],
        &["remote", "-v"],
        &["cat-file", "-t", "HEAD"],
    ] {
        let mut full = vec!["-C", repo_path];
        full.extend_from_slice(read);
        let out = shim(repo.path(), home.path(), &full);
        assert!(out.status.success(), "{read:?}: {out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("denied"), "{read:?}: {stderr}");
    }
}

#[test]
fn git_dir_selector_allows_reads_and_denies_writes() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let selector = format!("--git-dir={}", repo.path().join(".git").display());
    let read = shim(repo.path(), home.path(), &[&selector, "rev-parse", "HEAD"]);
    assert!(read.status.success(), "{selector}: {read:?}");
    let write = shim(
        repo.path(),
        home.path(),
        &[&selector, "branch", "feature/new"],
    );
    assert!(!write.status.success(), "{selector}: {write:?}");
    assert!(
        String::from_utf8_lossy(&write.stderr).contains("denied"),
        "{write:?}"
    );
}

/// The widened read-only set must not leak writes: a `branch` that creates/
/// deletes, a `worktree add`, or a `remote add` under `-C` stays denied.
#[test]
fn escape_hatch_still_denies_mutating_forms_of_the_arg_dependent_subcommands() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let repo_path = repo.path().to_str().unwrap();
    for write in [
        &["branch", "feature/new"][..],
        &["branch", "-l", "feature/new"],
        &["branch", "--list", "-Df", "master"],
        &["branch", "-D", "feature/new"],
        &["branch", "--list", "-f", "x", "HEAD"],
        &["worktree", "add", "../x"],
        &["remote", "add", "up", "https://example.invalid/r.git"],
        &["remote", "-v", "add", "up", "https://example.invalid/r.git"],
        &["update-ref", "refs/heads/master", "HEAD"],
    ] {
        let mut full = vec!["-C", repo_path];
        full.extend_from_slice(write);
        let out = shim(repo.path(), home.path(), &full);
        assert!(!out.status.success(), "{write:?}: {out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("denied"), "{write:?}: {stderr}");
    }
}

/// Item #770 theme f: the escape-hatch deny was the one deny path that left
/// no audit entry.
#[test]
fn escape_hatch_deny_is_logged_to_the_audit_log() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let out = shim(
        repo.path(),
        home.path(),
        &["-C", repo.path().to_str().unwrap(), "commit", "-m", "x"],
    );
    assert!(!out.status.success(), "{out:?}");
    let audit_log = home
        .path()
        .join(".agentflare")
        .join("audit")
        .join("git.jsonl");
    let content = std::fs::read_to_string(&audit_log).expect("audit log must exist");
    assert!(content.contains("\"commit\""), "{content}");
    assert!(content.contains("Deny"), "{content}");
    assert!(content.contains("-C/--git-dir/--work-tree"), "{content}");
}

/// Git processes a shim call spawned (itself included), via `GIT_TRACE`
/// to a file: the shim's own git calls capture stderr.
fn git_processes(repo: &Path, home: &Path, args: &[&str]) -> (Output, usize) {
    let trace = home.join("git-trace.log");
    let out = Command::new(env!("CARGO_BIN_EXE_git"))
        .args(args)
        .current_dir(repo)
        .env("CLAUDECODE", "1")
        .env("AGENTFLARE_HOME_OVERRIDE", home)
        .env("GIT_TRACE", &trace)
        .output()
        .unwrap();
    let log = std::fs::read_to_string(&trace).unwrap_or_default();
    (out, log.matches("trace: built-in").count())
}

#[test]
fn read_in_a_repo_spawns_only_the_real_git_and_is_audited() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let (out, spawned) = git_processes(repo.path(), home.path(), &["status", "--short"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        spawned, 1,
        "a read must not pay the classification preamble"
    );
    let audit_log = home
        .path()
        .join(".agentflare")
        .join("audit")
        .join("git.jsonl");
    let content = std::fs::read_to_string(&audit_log).expect("audit log must exist");
    assert!(content.contains("status"), "{content}");
    assert!(content.contains("Passthrough"), "{content}");
}

#[test]
fn read_outside_a_repo_is_not_audited() {
    let dir = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let out = shim(dir.path(), home.path(), &["config", "--global", "--list"]);
    let _ = out; // exit status depends on the host's global config
    let audit_log = home
        .path()
        .join(".agentflare")
        .join("audit")
        .join("git.jsonl");
    assert!(
        !audit_log.exists(),
        "the full path never audited non-repo reads"
    );
}

#[test]
fn outside_a_git_repo_passes_through() {
    let dir = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let out = shim(dir.path(), home.path(), &["--version"]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn worktree_add_passes_through_in_a_git_repo_with_no_agentflare_tracking() {
    // The real-world bug this closes: a standalone project with no
    // `.agentflare/` marker at all got the same "orchestrator-managed by
    // agentflare" deny as agentflare's own repo, through this exact binary.
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path();
    flare_git_core::shell::run_in(path, &["init", "-b", "master"]).unwrap();
    flare_git_core::shell::run_in(path, &["config", "user.email", "test@test.com"]).unwrap();
    flare_git_core::shell::run_in(path, &["config", "user.name", "Test"]).unwrap();
    flare_git_core::shell::run_in(path, &["commit", "--allow-empty", "-m", "initial"]).unwrap();
    // Deliberately no .agentflare/ marker -- this is an untracked project.

    let home = tempfile::TempDir::new().unwrap();
    // Absolute, uniquely-named path (its own fresh TempDir, not created yet --
    // `git worktree add` creates it) rather than a relative "../wt", which
    // risks colliding with leftover state from a previous run in the same
    // parent directory.
    let worktree_dir = tempfile::TempDir::new().unwrap();
    let worktree_path = worktree_dir.path().join("wt").to_string_lossy().to_string();
    let out = shim(
        path,
        home.path(),
        &["worktree", "add", &worktree_path, "-b", "feature/x"],
    );
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn bypass_env_var_skips_classification_even_for_a_denied_command() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    assert!(flare_git_core::shell::run_in_ok(
        repo.path(),
        &["checkout", "-b", "feature/x"]
    ));
    let out = Command::new(env!("CARGO_BIN_EXE_git"))
        .args(["checkout", "master"])
        .current_dir(repo.path())
        .env("AGENTFLARE_HOME_OVERRIDE", home.path())
        .env("CLAUDECODE", "1")
        .env("AGENTFLARE_GIT_BYPASS", "1")
        .output()
        .unwrap();
    // Without bypass this exact command is the explicit protected-branch
    // deny case (see checkout_to_protected_branch_is_denied_and_real_git_never_runs);
    // with bypass it must run unconditionally.
    assert!(out.status.success(), "{out:?}");
    let branch = flare_git_core::shell::run_in(repo.path(), &["branch", "--show-current"]).unwrap();
    assert_eq!(branch.trim(), "master");
}

#[test]
fn denied_command_is_logged_to_the_audit_log() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    assert!(flare_git_core::shell::run_in_ok(
        repo.path(),
        &["checkout", "-b", "feature/x"]
    ));
    // A clean tree now passes checkout/switch to the default branch through
    // on its own, so dirty it here to actually exercise the deny path.
    std::fs::write(repo.path().join("dirty.txt"), "dirty").unwrap();
    let out = shim(repo.path(), home.path(), &["checkout", "master"]);
    assert!(!out.status.success());

    let audit_log = home
        .path()
        .join(".agentflare")
        .join("audit")
        .join("git.jsonl");
    let content = std::fs::read_to_string(&audit_log).expect("audit log must exist");
    assert!(content.contains("checkout"), "{content}");
    assert!(content.contains("Deny"), "{content}");
}

#[test]
fn bypass_agent_env_var_bypasses_only_for_the_matching_agent() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    assert!(flare_git_core::shell::run_in_ok(
        repo.path(),
        &["checkout", "-b", "feature/x"]
    ));

    // Matching agent -- bypasses.
    let out = Command::new(env!("CARGO_BIN_EXE_git"))
        .args(["checkout", "master"])
        .current_dir(repo.path())
        .env("AGENTFLARE_HOME_OVERRIDE", home.path())
        .env("AGENTFLARE_AGENT", "claude-code")
        .env("AGENTFLARE_GIT_BYPASS_AGENT", "claude-code")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");

    // Back to feature/x, try again with a DIFFERENT agent -- must still deny.
    // A clean tree now passes checkout/switch to the default branch through
    // regardless of agent, so dirty it here to actually exercise the
    // agent-bypass gate rather than the clean-tree passthrough.
    flare_git_core::shell::run_in(repo.path(), &["checkout", "feature/x"]).unwrap();
    std::fs::write(repo.path().join("dirty.txt"), "dirty").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_git"))
        .args(["checkout", "master"])
        .current_dir(repo.path())
        .env("AGENTFLARE_HOME_OVERRIDE", home.path())
        .env("AGENTFLARE_AGENT", "some-other-agent")
        .env("AGENTFLARE_GIT_BYPASS_AGENT", "claude-code")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
}

#[test]
fn bypass_until_env_var_respects_the_deadline() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    assert!(flare_git_core::shell::run_in_ok(
        repo.path(),
        &["checkout", "-b", "feature/x"]
    ));
    // A clean tree now passes checkout/switch to the default branch through
    // on its own, so dirty it here -- both attempts below must actually
    // exercise the deadline gate, not the clean-tree passthrough.
    std::fs::write(repo.path().join("dirty.txt"), "dirty").unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();

    // Deadline in the past -- must still deny.
    let out = Command::new(env!("CARGO_BIN_EXE_git"))
        .args(["checkout", "master"])
        .current_dir(repo.path())
        .env("AGENTFLARE_HOME_OVERRIDE", home.path())
        .env("CLAUDECODE", "1")
        .env("AGENTFLARE_GIT_BYPASS_UNTIL", (now - 60).to_string())
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");

    // Deadline in the future -- bypasses.
    let out = Command::new(env!("CARGO_BIN_EXE_git"))
        .args(["checkout", "master"])
        .current_dir(repo.path())
        .env("AGENTFLARE_HOME_OVERRIDE", home.path())
        .env("CLAUDECODE", "1")
        .env("AGENTFLARE_GIT_BYPASS_UNTIL", (now + 3600).to_string())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn snapshots_disabled_env_var_skips_the_pre_destructive_snapshot() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    std::fs::write(repo.path().join("f.txt"), "dirty").unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_git"))
        .args(["reset", "--hard"])
        .current_dir(repo.path())
        .env("AGENTFLARE_HOME_OVERRIDE", home.path())
        .env("CLAUDECODE", "1")
        .env("AGENTFLARE_GIT_SNAPSHOTS", "0")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(
        flare_git_core::snapshot::list(repo.path()).is_empty(),
        "no snapshot should have been taken with AGENTFLARE_GIT_SNAPSHOTS=0"
    );
}

#[test]
fn snapshots_enabled_by_default_before_a_destructive_op() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    std::fs::write(repo.path().join("f.txt"), "dirty").unwrap();

    let out = shim(repo.path(), home.path(), &["reset", "--hard"]);
    assert!(out.status.success(), "{out:?}");
    assert!(
        !flare_git_core::snapshot::list(repo.path()).is_empty(),
        "a snapshot should have been taken by default"
    );
}

#[test]
fn canonical_repo_detach_is_denied_for_agent_invocation_but_not_human() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let sha = flare_git_core::shell::run_in(repo.path(), &["rev-parse", "HEAD"]).unwrap();

    // Agent-invoked (CLAUDECODE marker set) -- denied.
    let out = Command::new(env!("CARGO_BIN_EXE_git"))
        .args(["checkout", &sha])
        .current_dir(repo.path())
        .env("AGENTFLARE_HOME_OVERRIDE", home.path())
        .env("CLAUDECODE", "1")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("canonical checkout"), "{stderr}");

    // No agent marker -- ordinary human usage, passes through. This test
    // process itself may be running under an agent-marked environment (it
    // is, under Claude Code -- CLAUDECODE=1), so use `human_shim`, which
    // inherits the environment but strips every known agent marker, rather
    // than relying on ambient absence of whichever one happens not to be set.
    let out = human_shim(repo.path(), home.path(), &["checkout", &sha]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn canonical_repo_branch_create_is_denied_with_accurate_message() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();

    // `checkout -b` in the canonical checkout creates a feature branch --
    // blocked, but the message must say "create a new branch", NOT the
    // misleading "would detach HEAD" (vent #395 / item #441).
    let out = shim(repo.path(), home.path(), &["checkout", "-b", "feature/x"]);
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("create a new branch"), "{stderr}");
    assert!(!stderr.contains("detach HEAD"), "{stderr}");

    // Item #637: an agent-invoked caller cannot self-clear this by setting
    // the override itself -- still denied, same message, even with it set.
    let out = Command::new(env!("CARGO_BIN_EXE_git"))
        .args(["checkout", "-b", "feature/x"])
        .current_dir(repo.path())
        .env("AGENTFLARE_HOME_OVERRIDE", home.path())
        .env("CLAUDECODE", "1")
        .env("AGENTFLARE_GIT_ALLOW_CANONICAL_MUTATE", "1")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("create a new branch"), "{stderr}");
}

#[test]
fn canonical_repo_default_branch_return_is_allowed_with_escape_hatch() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    // Move the canonical checkout onto a (merged-and-deleted style) branch
    // so switching back to the default branch is a real recovery.
    assert!(flare_git_core::shell::run_in_ok(
        repo.path(),
        &["checkout", "-b", "feature/x"]
    ));
    // A clean tree now passes a switch to the default branch through on its
    // own, so dirty it here -- this test is specifically about the escape
    // hatch, not the clean-tree passthrough.
    std::fs::write(repo.path().join("dirty.txt"), "dirty").unwrap();

    // Without the escape hatch: switching to the protected default branch
    // in the canonical checkout is denied.
    let out = shim(repo.path(), home.path(), &["switch", "master"]);
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("default branch"), "{stderr}");

    // With ALLOW_CANONICAL_MUTATE: the stranded-checkout recovery works --
    // the agent can get back to the default branch instead of being stuck.
    let out = Command::new(env!("CARGO_BIN_EXE_git"))
        .args(["switch", "master"])
        .current_dir(repo.path())
        .env("AGENTFLARE_HOME_OVERRIDE", home.path())
        .env("CLAUDECODE", "1")
        .env("AGENTFLARE_GIT_ALLOW_CANONICAL_MUTATE", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let branch = flare_git_core::shell::run_in(repo.path(), &["branch", "--show-current"]).unwrap();
    assert_eq!(branch.trim(), "master");
}

#[test]
fn canonical_repo_detach_still_denied_for_agent_even_with_escape_hatch() {
    // Item #637: `deny_canonical_detach_reason` checks agent-invocation
    // before honoring `AGENTFLARE_GIT_ALLOW_CANONICAL_MUTATE`, so an
    // agent-invoked caller can no longer clear this guard on itself.
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let sha = flare_git_core::shell::run_in(repo.path(), &["rev-parse", "HEAD"]).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_git"))
        .args(["checkout", &sha])
        .current_dir(repo.path())
        .env("AGENTFLARE_HOME_OVERRIDE", home.path())
        .env("CLAUDECODE", "1")
        .env("AGENTFLARE_GIT_ALLOW_CANONICAL_MUTATE", "1")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("detach HEAD"), "{stderr}");
}

#[test]
fn canonical_repo_guard_denies_the_lean_ctx_agent_marker_even_with_escape_hatch() {
    // Item #637 follow-up (CodeRabbit on #803): `LEAN_CTX_AGENT` is the
    // marker `agentflare-shim`'s PATH dispatcher sets before routing a call
    // through `lean-ctx -c git` -- it is NOT part of `agent-detector`
    // 0.2.1's catalog (`AGENT_DETECTOR_ENV_VARS` above) and isn't
    // `AGENTFLARE_AGENT` either, so `agent_invocation_detected()` needs its
    // own explicit check for it (see `classify.rs`), or a caller reaching
    // this shim through that dispatcher would misclassify as human and
    // bypass the guard entirely. Covers both guarded operations, same as
    // the CLAUDECODE-marker tests above.
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let sha = flare_git_core::shell::run_in(repo.path(), &["rev-parse", "HEAD"]).unwrap();

    // Branch-create: denied, escape hatch does not lift it.
    let out = Command::new(env!("CARGO_BIN_EXE_git"))
        .args(["checkout", "-b", "feature/x"])
        .current_dir(repo.path())
        .env("AGENTFLARE_HOME_OVERRIDE", home.path())
        .env("LEAN_CTX_AGENT", "1")
        .env("AGENTFLARE_GIT_ALLOW_CANONICAL_MUTATE", "1")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("create a new branch"), "{stderr}");

    // HEAD-detach: denied, escape hatch does not lift it.
    let out = Command::new(env!("CARGO_BIN_EXE_git"))
        .args(["checkout", &sha])
        .current_dir(repo.path())
        .env("AGENTFLARE_HOME_OVERRIDE", home.path())
        .env("LEAN_CTX_AGENT", "1")
        .env("AGENTFLARE_GIT_ALLOW_CANONICAL_MUTATE", "1")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("detach HEAD"), "{stderr}");
}

#[test]
fn canonical_repo_detach_allowed_for_human_without_escape_hatch() {
    // The override was never needed for human/interactive use -- this guard
    // exempts non-agent-invoked calls before the override is even
    // consulted, override set or not.
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    let sha = flare_git_core::shell::run_in(repo.path(), &["rev-parse", "HEAD"]).unwrap();

    let out = human_shim(repo.path(), home.path(), &["checkout", &sha]);
    assert!(out.status.success(), "{out:?}");
}

/// The fix this test file's `CLAUDECODE=1` additions exist to guard: every
/// deny `classify()` can produce (not just the narrower canonical-detach
/// guard) must be a no-op for a regular interactive human, not just for an
/// untracked repo. Uses `human_shim` for the human half, same reasoning as
/// `canonical_repo_detach_is_denied_for_agent_invocation_but_not_human`.
#[test]
fn protected_branch_checkout_is_denied_for_agent_but_passes_through_for_a_human() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();
    assert!(flare_git_core::shell::run_in_ok(
        repo.path(),
        &["checkout", "-b", "feature/x"]
    ));
    // A clean tree now passes checkout/switch to the default branch through
    // on its own regardless of agent/human, so dirty it here -- this test
    // is about the agent-vs-human distinction, not the clean-tree check.
    std::fs::write(repo.path().join("dirty.txt"), "dirty").unwrap();

    // Agent-invoked -- denied (same assertion as
    // checkout_to_protected_branch_is_denied_and_real_git_never_runs, via
    // the shim() helper's CLAUDECODE=1).
    let out = shim(repo.path(), home.path(), &["checkout", "master"]);
    assert!(!out.status.success(), "{out:?}");

    // No agent marker at all -- ordinary human usage must pass straight
    // through to real git, unrestricted.
    let out = human_shim(repo.path(), home.path(), &["checkout", "master"]);
    assert!(out.status.success(), "{out:?}");
    let branch = flare_git_core::shell::run_in(repo.path(), &["branch", "--show-current"]).unwrap();
    assert_eq!(branch.trim(), "master");
}

/// Same distinction for the other major deny path: pushing the default
/// branch straight to a remote.
#[test]
fn push_of_default_branch_is_denied_for_agent_but_passes_through_for_a_human() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();

    // Agent-invoked -- denied.
    let out = shim(repo.path(), home.path(), &["push", "origin", "master"]);
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("denied"), "{stderr}");

    // No agent marker -- passes the shim through untouched. (The push
    // itself still fails, since `origin` isn't a real remote in this test
    // fixture -- what matters is that real git actually ran, i.e. the
    // failure is git's own "no such remote", not this shim's "denied".)
    let out = human_shim(repo.path(), home.path(), &["push", "origin", "master"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("denied"), "{stderr}");
}

/// The exact issue #483 bug #2 regression: when the `agentflare git
/// scope-check` child crashes, the shim must NOT surface it as a policy
/// denial that blocks the git operation -- it warns, audits, and passes
/// through so the legitimate commit can proceed.
///
/// The scope-check child is normally spawned as `Command::new("agentflare")`.
/// `AGENTFLARE_GIT_SCOPE_CHECK_BIN` (honored only alongside the test-mode
/// `AGENTFLARE_HOME_OVERRIDE`) repoints that spawn at this shim binary
/// itself: asked for the `git scope-check` subcommand it doesn't recognize,
/// it passes through to real git (`git git scope-check ...`), which exits
/// non-zero with an unknown-command error -- a scope-check child that died
/// without ever producing a verdict, exactly the crash shape issue #483
/// bug #2 reported.
#[test]
fn crashed_scope_check_child_passes_through_with_a_warning_not_a_denial() {
    let repo = init_repo();
    let home = tempfile::TempDir::new().unwrap();

    // Seed a tracked file, then modify it so `commit -a` has something to
    // commit (untracked files are ignored by `commit -a`).
    std::fs::write(repo.path().join("work.txt"), "v1\n").unwrap();
    flare_git_core::shell::run_in(repo.path(), &["add", "work.txt"]).unwrap();
    flare_git_core::shell::run_in(repo.path(), &["commit", "-q", "-m", "seed work"]).unwrap();
    std::fs::write(repo.path().join("work.txt"), "v2\n").unwrap();

    let shim_exe = env!("CARGO_BIN_EXE_git");
    let out = Command::new(shim_exe)
        .args(["commit", "-a", "-m", "regression commit"])
        .current_dir(repo.path())
        .env("AGENTFLARE_HOME_OVERRIDE", home.path())
        .env("CLAUDECODE", "1")
        .env("AGENTFLARE_GIT_SCOPE_CHECK_BIN", shim_exe)
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{out:?}");
    assert!(stderr.contains("NOT a policy denial"), "{stderr}");
    assert!(stderr.contains("scope-check itself crashed"), "{stderr}");
    assert!(!stderr.contains("denied"), "{stderr}");
    let log = flare_git_core::shell::run_in(repo.path(), &["log", "--oneline", "-1"]).unwrap();
    assert!(log.contains("regression commit"), "{log}");

    // The audit record must classify this as a scope-check crash, not a
    // policy `Deny` -- otherwise the audit trail can't distinguish "tooling
    // broke" from "a real denial happened", defeating the point of the
    // dedicated `ScopeCheckError` disposition.
    let audit_log = home
        .path()
        .join(".agentflare")
        .join("audit")
        .join("git.jsonl");
    let audit_content = std::fs::read_to_string(&audit_log).expect("audit log must exist");
    assert!(audit_content.contains("ScopeCheckError"), "{audit_content}");
}
