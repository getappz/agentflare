use super::*;
use skill::types::{ParsedSource, Skill, SourceType};
use skill_registry::MatchMode;

pub(crate) fn github_source(input: &str) -> Option<ParsedSource> {
    // A URL copied from the browser may carry ?query or #fragment; in the
    // gh:/github: shorthands `#` is a git ref, so only strip it from URLs.
    let input = match input.strip_prefix("https://github.com/") {
        Some(_) => input.split(['?', '#']).next().unwrap_or(input),
        None => input,
    };
    let input = input.trim_end_matches('/');
    if !(input.starts_with("https://github.com/")
        || input.starts_with("gh:")
        || input.starts_with("github:"))
    {
        return None;
    }
    let input = input
        .strip_suffix("/SKILL.md")
        .unwrap_or(input)
        .replacen("/blob/", "/tree/", 1);
    let parsed = parse_source(&normalize_source_shorthand(&input));
    (parsed.source_type == SourceType::Github).then_some(parsed)
}

/// `skill::git::clone_repo`, but spawned without a console (a console-less
/// MCP server's git otherwise hung at startup) and with the whole process
/// tree killed on timeout instead of left running.
async fn clone_repo(url: &str, git_ref: Option<&str>) -> Result<tempfile::TempDir, SkillError> {
    let dir = tempfile::TempDir::new().map_err(|e| SkillError::io(std::env::temp_dir(), e))?;
    let (url_owned, git_ref, dest) = (
        url.to_owned(),
        git_ref.map(str::to_owned),
        dir.path().to_string_lossy().into_owned(),
    );
    let output = tokio::task::spawn_blocking(move || {
        let mut args = vec!["clone", "--depth", "1", "--single-branch"];
        if let Some(r) = git_ref.as_deref() {
            args.extend(["--branch", r]);
        }
        args.extend([url_owned.as_str(), dest.as_str()]);
        flare_git_core::worktree::run_output_timeout_env(
            "git",
            &args,
            &std::env::temp_dir(),
            60,
            &[
                ("GIT_TERMINAL_PROMPT", "0".as_ref()),
                ("GCM_INTERACTIVE", "never".as_ref()),
                ("GIT_LFS_SKIP_SMUDGE", "1".as_ref()),
            ],
        )
    })
    .await
    .map_err(|e| SkillError::InvalidSource(e.to_string()))?;
    let fail = |message: String| SkillError::GitClone {
        url: url.to_owned(),
        message,
    };
    let output = output.map_err(fail)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let auth = [
            "Authentication failed",
            "could not read Username",
            "Repository not found",
        ]
        .iter()
        .any(|s| stderr.contains(s));
        return Err(fail(if auth {
            format!(
                "authentication failed or repository not found; for private repos check `gh auth status`: {stderr}"
            )
        } else {
            stderr
        }));
    }
    Ok(dir)
}

/// Discover the skills in `source`. Returns the checkout guard (remote
/// sources), the canonical source root, and the skills found under it.
pub(super) async fn entries(
    source: &ParsedSource,
) -> Result<(Option<tempfile::TempDir>, PathBuf, Vec<Skill>), SkillError> {
    let checkout = if source.source_type == SourceType::Local {
        None
    } else {
        Some(
            clone_repo(&source.url, source.git_ref.as_deref())
                .await
                .map_err(redact_skill_error)?,
        )
    };
    let root = checkout
        .as_ref()
        .map(|dir| dir.path())
        .or(source.local_path.as_deref())
        .ok_or_else(|| SkillError::InvalidSource("missing skill source directory".into()))?;
    let options = DiscoverOptions {
        full_depth: source.subpath.is_none(),
        ..Default::default()
    };
    let skills = discover_skills(root, source.subpath.as_deref(), &options).await?;
    let root = root.canonicalize().map_err(|e| SkillError::io(root, e))?;
    for skill in &skills {
        let file = skill.path.join("SKILL.md");
        if !file
            .canonicalize()
            .map_err(|e| SkillError::io(&file, e))?
            .starts_with(&root)
        {
            return Err(SkillError::PathTraversal {
                context: "skill source",
                path: file.display().to_string(),
            });
        }
    }
    Ok((checkout, root, skills))
}

// Publish a complete directory on the same filesystem, including companion
// files. `root` is the canonical source root that symlinks must stay inside.
pub(super) fn stage(skill: &Skill, root: &Path) -> Result<(), SkillError> {
    if !is_plain_skill_name(&skill.name) {
        return Err(SkillError::InvalidSource(
            "invalid skill name in frontmatter".into(),
        ));
    }
    let skills = home_skills();
    let dest = skills.join(&skill.name);
    if dest.exists() && !dest.join("SKILL.md").is_file() {
        return Err(SkillError::InvalidSource(format!(
            "{} exists without a SKILL.md; remove it and retry",
            dest.display()
        )));
    }
    std::fs::create_dir_all(&skills).map_err(|e| SkillError::io(&skills, e))?;
    let tmp = tempfile::Builder::new()
        .prefix(".install-")
        .tempdir_in(&skills)
        .map_err(|e| SkillError::io(&skills, e))?;
    copy_contents(&skill.path, tmp.path(), root, 0, &mut CopyBudget::default())
        .map_err(|e| SkillError::io(&skill.path, e))?;
    match std::fs::rename(tmp.path(), &dest) {
        Ok(()) => Ok(()),
        // A concurrent install of the same skill won the rename.
        Err(_) if dest.join("SKILL.md").is_file() => Ok(()),
        Err(e) => Err(SkillError::io(dest, e)),
    }
}

const MAX_COPY_ENTRIES: usize = 10_000;
const MAX_COPY_BYTES: u64 = 128 * 1024 * 1024;
const MAX_COPY_DEPTH: usize = 64;

#[derive(Default)]
struct CopyBudget {
    entries: usize,
    bytes: u64,
}

fn copy_limit_error() -> std::io::Error {
    std::io::Error::other("skill exceeds the installation size or nesting limit")
}

/// Copy one skill directory. Nested directories holding their own SKILL.md are
/// separate skills and are left out. Symlinks are followed only when their
/// target stays inside `root`. A shared budget bounds expansion through aliases.
fn copy_contents(
    from: &Path,
    to: &Path,
    root: &Path,
    depth: usize,
    budget: &mut CopyBudget,
) -> std::io::Result<()> {
    if depth > MAX_COPY_DEPTH {
        return Err(copy_limit_error());
    }
    let here = from.canonicalize()?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        budget.entries += 1;
        if budget.entries > MAX_COPY_ENTRIES {
            return Err(copy_limit_error());
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.')
            || matches!(name.as_ref(), "__pycache__" | "__pypackages__")
            || (depth == 0 && name == "metadata.json")
        {
            continue;
        }
        let path = entry.path();
        let mut kind = entry.file_type()?;
        if kind.is_symlink() {
            let target = match path.canonicalize() {
                Ok(t) if t.starts_with(root) && !here.starts_with(&t) => t,
                _ => {
                    eprintln!(
                        "skipping symlink outside the skill source: {}",
                        path.display()
                    );
                    continue;
                }
            };
            kind = std::fs::metadata(&target)?.file_type();
        }
        let dest = to.join(entry.file_name());
        if kind.is_dir() {
            if path.join("SKILL.md").is_file() {
                continue;
            }
            std::fs::create_dir(&dest)?;
            copy_contents(&path, &dest, root, depth + 1, budget)?;
        } else if kind.is_file() {
            budget.bytes = budget.bytes.saturating_add(std::fs::metadata(&path)?.len());
            if budget.bytes > MAX_COPY_BYTES {
                return Err(copy_limit_error());
            }
            std::fs::copy(&path, dest)?;
        }
    }
    Ok(())
}

async fn by_name(name: &str) -> Result<Option<(String, Option<String>)>, SkillError> {
    if !is_plain_skill_name(name) {
        return Err(SkillError::InvalidSource(
            "expected a plain skill name or a GitHub skill URL".into(),
        ));
    }
    if home_skills().join(name).join("SKILL.md").is_file() {
        return Ok(Some((name.into(), None)));
    }
    Ok(install_from_registries(name)
        .await?
        .map(|source| (name.into(), Some(source))))
}

/// Return the installed name and, only on a new installation, its source.
/// `skills_sh` allows resolving an unknown plain name through the public
/// skills.sh directory; only an explicit `skill install` passes it, since a
/// typo or squatted name would otherwise inject third-party instructions.
pub(crate) async fn ensure_installed(
    input: &str,
    skills_sh: bool,
) -> Result<(String, Option<String>), SkillError> {
    let Some(source) = github_source(input) else {
        // A failing registry propagates: it may hold the skill, so falling
        // through to the public directory could install a different one.
        if let Some(hit) = by_name(input).await? {
            return Ok(hit);
        }
        let miss = SkillError::SkillNotFound(input.into());
        if !skills_sh {
            return Err(miss);
        }
        let name = input.to_owned();
        let remote = tokio::task::spawn_blocking(move || {
            skill_registry::skills_sh::exact_github_source(&name)
        })
        .await
        .map_err(|e| SkillError::InvalidSource(e.to_string()))?;
        if let Some(repo) = remote
            && try_install_from_source(&repo, input).await?
        {
            return Ok((input.into(), Some(repo)));
        }
        return Err(miss);
    };
    let wildcard = source.skill_filter.as_deref() == Some("*");
    let filter = source.skill_filter.as_deref().filter(|_| !wildcard);
    // Only an explicit `@NAME` is known before cloning. A directory or repo
    // name can differ from the frontmatter name, so it must not pick a
    // registry skill on its own.
    // A display name may hold spaces, so only a plain name goes to the
    // registry; any `@NAME` is still matched against the cloned skills.
    if let Some(name) = filter.filter(|n| is_plain_skill_name(n))
        && let Some(hit) = registry_or_fallback(name).await
    {
        return Ok(hit);
    }
    let hint = filter
        .or_else(|| source.subpath.as_deref()?.rsplit('/').next())
        .or_else(|| source.url.trim_end_matches(".git").rsplit('/').next())
        .unwrap_or("");

    let (_checkout, root, mut skills) = entries(&source).await?;
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    // Matched like skills.sh `--skill`: case-insensitive, name or display name.
    // A `<name>-skills` repo's entry skill is usually `<name>`.
    let find = |n: &str| skill::skills::filter_skills(&skills, &[n.to_owned()]).pop();
    let primary = find(hint).or_else(|| {
        filter
            .is_none()
            .then(|| hint.strip_suffix("-skills").and_then(find))
            .flatten()
    });
    // Like skills.sh `add -y`: `@*`, or a source holding several skills with
    // no `@NAME`, installs all of them; the primary one is returned to load.
    if wildcard || (filter.is_none() && skills.len() > 1) {
        for skill in &skills {
            stage(skill, &root)?;
        }
        let name = primary
            .or_else(|| skills.first().cloned())
            .ok_or_else(|| SkillError::SkillNotFound(hint.into()))?
            .name;
        return Ok((name, Some(source.url)));
    }
    let selected = match primary {
        Some(skill) => skill,
        None if filter.is_none() && skills.len() == 1 => skills.remove(0),
        None => return Err(SkillError::SkillNotFound(hint.into())),
    };
    if filter != Some(selected.name.as_str())
        && let Some(hit) = registry_or_fallback(&selected.name).await
    {
        return Ok(hit);
    }
    stage(&selected, &root)?;
    Ok((selected.name, Some(source.url)))
}

async fn registry_or_fallback(name: &str) -> Option<(String, Option<String>)> {
    match by_name(name).await {
        Ok(hit) => hit,
        Err(e) => {
            eprintln!("registry lookup failed; trying the supplied GitHub source: {e}");
            None
        }
    }
}

/// Skills from configured registries (and optionally installed ones) whose
/// name or description matches the query words. `remote: false` skips
/// registries that need a git clone, for latency-sensitive callers.
pub(crate) async fn catalog_hits(
    query: &str,
    limit: usize,
    mode: MatchMode,
    include_installed: bool,
    remote: bool,
) -> Vec<skill_registry::SkillHit> {
    let words: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut hits = Vec::new();
    if words.is_empty() || limit == 0 {
        return hits;
    }
    let mut seen = HashSet::new();
    let mut sources = load_registries();
    if include_installed && home_skills().is_dir() {
        sources.insert(0, home_skills().to_string_lossy().into_owned());
    }
    for source in sources {
        let parsed = parse_source(&normalize_source_shorthand(&source));
        if !remote && parsed.source_type != SourceType::Local {
            continue;
        }
        match entries(&parsed).await {
            Ok((_checkout, _root, skills)) => {
                for skill in skills {
                    let text = format!("{} {}", skill.name, skill.description).to_lowercase();
                    let matches = match mode {
                        MatchMode::All => words.iter().all(|word| text.contains(word)),
                        MatchMode::Any => words.iter().any(|word| text.contains(word)),
                    };
                    if is_plain_skill_name(&skill.name)
                        && matches
                        && seen.insert(skill.name.clone())
                    {
                        let hint = format!("agentflare skills get {}", skill.name);
                        hits.push(skill_registry::SkillHit::external(
                            skill.name,
                            redact_url_credentials(&source),
                            skill.description,
                            Some(hint),
                            None,
                        ));
                        if hits.len() == limit {
                            return hits;
                        }
                    }
                }
            }
            Err(error) => eprintln!("{}: {error}", redact_url_credentials(&source)),
        }
    }
    hits
}

pub(super) async fn search(query: &str) {
    let mut hits = catalog_hits(query, usize::MAX, MatchMode::All, true, true).await;
    if hits.is_empty() {
        hits = skill_registry::skills_sh::search_skills_sh(query, 10);
    }
    if hits.is_empty() {
        crate::ui::info("no matching skills found");
    }
    for hit in hits {
        println!(
            "{} — {}\n  {}",
            hit.name,
            hit.description,
            hit.install_hint.unwrap_or_default()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_budget_is_shared_across_subdirectories() {
        let root = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        for name in ["one", "two"] {
            let subdir = root.path().join(name);
            std::fs::create_dir(&subdir).unwrap();
            std::fs::write(subdir.join("data"), b"ab").unwrap();
        }
        let mut budget = CopyBudget {
            bytes: MAX_COPY_BYTES - 3,
            ..Default::default()
        };
        let error =
            copy_contents(root.path(), dest.path(), root.path(), 0, &mut budget).unwrap_err();
        assert_eq!(error.to_string(), copy_limit_error().to_string());
        assert_eq!(
            ["one", "two"]
                .into_iter()
                .filter(|name| dest.path().join(name).join("data").is_file())
                .count(),
            1
        );
    }
}
