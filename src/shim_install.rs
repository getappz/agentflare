//! PATH-shim installer for `agentflare init`: copies the bundled `git` shim
//! (`crates/flare-git-shim`) into `~/.agentflare/shims/`. `git` is the only
//! tool agentflare shims.
//!
//! The source binary is auto-discovered next to the currently-running
//! `agentflare` executable (`current_exe().parent()`) -- the release
//! archive is expected to bundle it there. A dev/cargo-install-only setup
//! that lacks it skips silently rather than erroring: the shim is a
//! guardrail, not required for agentflare to function.

use crate::cli::git::{ensure_on_path, install_git_shim_binary, shim_dest_name, shims_dir};
use std::path::PathBuf;

/// The bundled `git` shim binary (see `crates/flare-git-shim`'s
/// `[[bin]] name = "git"`), if present next to the current executable.
fn bundled_git_shim() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let path = dir.join(shim_dest_name());
    path.exists().then_some(path)
}

/// `true` once the `git` shim is on disk.
pub fn git_shim_present() -> bool {
    shims_dir().join(shim_dest_name()).exists()
}

/// Installs the `git` PATH shim if this build has a binary for it. Returns a
/// status message for `Component::apply`'s display.
pub fn install() -> String {
    install_checked().0
}

/// Like [`install`], but also reports whether the install failed (a skipped
/// shim, i.e. no bundled binary, is not a failure).
pub fn install_checked() -> (String, bool) {
    let Some(src) = bundled_git_shim() else {
        return ("no bundled git shim binary — skipped".to_string(), false);
    };
    let dir = shims_dir();
    let mut messages = match install_git_shim_binary(&dir, &src) {
        Ok(dest) => vec![format!("git shim -> {}", dest.display())],
        Err(e) => return (format!("git shim install failed: {e}"), true),
    };
    match ensure_on_path(&dir) {
        Ok(true) => messages.push(format!(
            "added {} to PATH — restart your terminal/IDE to pick it up",
            dir.display()
        )),
        Ok(false) => {}
        Err(e) => messages.push(format!("could not update PATH: {e}")),
    }
    (messages.join("; "), false)
}
