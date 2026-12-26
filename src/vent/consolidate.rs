use crate::vent::capture::VentLine;
use crate::vent::classify::{classify, severity_rank, topic_key};
use crate::vent::paths;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, Default)]
pub struct ConsolidateReport {
    pub consolidated: usize,
    pub items_created: Vec<String>,
    pub noise: usize,
    pub buffered_no_project: usize,
    pub escalated: usize,
    pub acknowledged: usize,
    pub resolved: usize,
    pub held: usize,
}

fn cursor_offset(cursor_path: &Path) -> u64 {
    std::fs::read_to_string(cursor_path)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

/// Whether the log holds bytes past the cursor (or was truncated below it):
/// the same test `read_new_lines` makes, without reading any lines.
fn has_unread(log_path: &Path, cursor_path: &Path) -> bool {
    std::fs::metadata(log_path).is_ok_and(|m| m.len() != cursor_offset(cursor_path))
}

pub fn read_new_lines(log_path: &Path, cursor_path: &Path) -> (Vec<VentLine>, u64) {
    let mut offset = cursor_offset(cursor_path);
    let Ok(mut file) = std::fs::File::open(log_path) else {
        return (Vec::new(), offset);
    };
    let meta_len = file.metadata().map_or(0, |m| m.len());
    if meta_len < offset {
        offset = 0;
    }
    if meta_len == offset {
        return (Vec::new(), offset);
    }
    let _ = file.seek(SeekFrom::Start(offset));
    let reader = BufReader::new(&file);
    let mut lines = Vec::new();
    let mut bytes_read: u64 = 0;
    for line in reader.lines() {
        let Ok(line) = line else { break };
        bytes_read += line.len() as u64 + 1;
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<VentLine>(&line) {
            lines.push(v);
        }
    }
    (lines, offset + bytes_read)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn truncate(s: &str, max: usize) -> String {
    let one_line = s.split('\n').next().unwrap_or(s).trim();
    if one_line.chars().count() <= max {
        one_line.to_string()
    } else {
        format!("{}…", one_line.chars().take(max).collect::<String>())
    }
}

pub fn consolidate_core(
    conn: &rusqlite::Connection,
    project_id: &str,
    default_state_id: &str,
    log_path: &Path,
    cursor_path: &Path,
) -> std::io::Result<ConsolidateReport> {
    let (lines, new_offset) = read_new_lines(log_path, cursor_path);
    let mut report = ConsolidateReport::default();
    if !lines.is_empty() {
        consolidate_lines(conn, project_id, default_state_id, &lines, &mut report);
        let _ = std::fs::write(cursor_path, new_offset.to_string());
    }

    let sweep = sweep_escalations(conn, project_id, now());
    report.escalated = sweep.escalated;
    report.acknowledged = sweep.acknowledged;
    report.resolved = sweep.resolved;
    report.held = sweep.held;
    Ok(report)
}

fn consolidate_lines(
    conn: &rusqlite::Connection,
    project_id: &str,
    default_state_id: &str,
    lines: &[VentLine],
    report: &mut ConsolidateReport,
) {
    struct Group {
        message: String,
        severity: String,
        count: i64,
        first_event: String,
        tags: Vec<String>,
    }
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    for l in lines {
        let key = topic_key(&l.message);
        let g = groups.entry(key).or_insert_with(|| Group {
            message: l.message.clone(),
            severity: l.severity.clone(),
            count: 0,
            first_event: l.event_id.clone(),
            // Seeded empty, not `l.tags.clone()` -- the dedup loop below
            // runs for every line including this first one, so seeding
            // with the raw (possibly internally-duplicated) tags here
            // would let a duplicate in a single line's own tags array
            // survive untouched by that loop's `contains` check.
            tags: Vec::new(),
        });
        g.count += 1;
        g.message = l.message.clone();
        for t in &l.tags {
            if !g.tags.contains(t) {
                g.tags.push(t.clone());
            }
        }
        if severity_rank(&l.severity) > severity_rank(&g.severity) {
            g.severity = l.severity.clone();
        }
    }

    for (key, g) in groups {
        report.consolidated += g.count as usize;
        let tags_json = serde_json::to_string(&g.tags).unwrap_or_else(|_| "[]".to_string());
        let out = match agentflare_backend::vent::upsert(
            conn,
            project_id,
            &g.message,
            &g.severity,
            &tags_json,
            &key,
            &g.first_event,
            g.count,
            now(),
        ) {
            Ok(o) => o,
            Err(e) => {
                eprintln!("[vent] upsert failed: {e}");
                continue;
            }
        };
        let actionable = classify(&g.severity, out.seen_count, &g.message);
        let _ = agentflare_backend::vent::set_actionable(conn, &out.id, actionable);
        if !actionable {
            report.noise += g.count as usize;
            continue;
        }
        // Critical/high severities open a resolvable escalation the first
        // time they become actionable, whether that's on this vent's first
        // item or a later re-consolidate of an already-filed one (e.g. a
        // severity bump). `ensure_escalation_open` is a no-op once already
        // open/resolved.
        if crate::vent::classify::escalation_sla_secs(&g.severity).is_some() {
            let _ = agentflare_backend::vent::ensure_escalation_open(conn, &out.id, now());
        }
        if out.existing_item_id.is_some() {
            continue;
        }
        let metadata = serde_json::json!({
            "source": "vent",
            "topic_key": key,
            "severity": g.severity,
            "seen_count": out.seen_count,
            "first_event_id": g.first_event,
        })
        .to_string();
        let input = agentflare_backend::item::CreateItem {
            project_id: project_id.to_string(),
            state_id: default_state_id.to_string(),
            name: format!("[vent] {}", truncate(&g.message, 72)),
            description: Some(format!(
                "{}\n\n---\nsource: vent · severity: {} · seen: {}",
                g.message, g.severity, out.seen_count
            )),
            priority: crate::vent::classify::escalation_priority(&g.severity)
                .map(|p| p.to_string()),
            parent_id: None,
            assignee_agent: None,
            sort_order: None,
            external_source: None,
            external_id: None,
            metadata: Some(metadata),
            label_ids: vec![],
            assignee_ids: vec![],
            dependency_ids: vec![],
            start_date: None,
            due_date: None,
        };
        match agentflare_backend::item::create(conn, input) {
            Ok(item) => {
                let _ = agentflare_backend::vent::link_item(conn, &out.id, &item.id);
                report.items_created.push(item.id);
            }
            Err(e) => eprintln!("[vent] item::create failed: {e}"),
        }
    }
}

#[derive(Debug, Default)]
struct EscalationSweep {
    escalated: usize,
    acknowledged: usize,
    resolved: usize,
    held: usize,
}

/// An item carrying a `duplicate` or `relates_to` relation has already been
/// looked at by a human or agent and deliberately tied to another item's
/// fate -- that relation *is* the triage record. Re-escalating it on every
/// SLA tick regardless (item #484: 71 comments over three weeks after it was
/// folded into #483) treats "not yet closed" as "never triaged", which isn't
/// the same thing.
fn has_triage_relation(
    conn: &rusqlite::Connection,
    item_id: &str,
) -> agentflare_backend::Result<bool> {
    for relation_type in ["duplicate", "relates_to"] {
        if !agentflare_backend::item::list_relations_by_type(conn, item_id, relation_type)?
            .is_empty()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Runs on every consolidate pass (even with zero new vent lines, since
/// staleness alone must be able to trigger it) over every vent still in an
/// active escalation tier. Per row: an item that reached completed/
/// cancelled resolves the escalation; one carrying a duplicate/relates_to
/// relation is held regardless of state (checked before started/in_review,
/// since a related item claimed into progress is still triaged, not newly
/// claimed); one claimed into started/in_review with no triage relation
/// acknowledges it (pausing further staleness checks); otherwise, once it's
/// sat unclaimed past its severity's SLA, it re-escalates -- bumping the
/// tier, re-forcing the item's priority, and leaving a comment so the
/// staleness itself is visible on the item, not just in the vents table.
fn sweep_escalations(conn: &rusqlite::Connection, project_id: &str, now: i64) -> EscalationSweep {
    let mut sweep = EscalationSweep::default();
    let rows = match agentflare_backend::vent::list_open_escalations(conn, project_id) {
        Ok(r) => r,
        Err(_) => return sweep,
    };
    for row in rows {
        let Ok(item) = agentflare_backend::item::get(conn, &row.item_id) else {
            continue;
        };
        let Ok(state) = agentflare_backend::state::get(conn, &item.state_id) else {
            continue;
        };
        if row.escalation_state == "open"
            && !matches!(state.group_name.as_str(), "completed" | "cancelled")
        {
            match has_triage_relation(conn, &row.item_id) {
                Ok(true) => {
                    sweep.held += 1;
                    continue;
                }
                Ok(false) => {}
                // Fail closed: a lookup error must not be read as "no relation" --
                // that would let this row re-escalate or have its priority
                // clobbered while its triage status is actually unknown.
                Err(_) => continue,
            }
        }
        match state.group_name.as_str() {
            "completed" | "cancelled" => {
                let _ = agentflare_backend::vent::resolve_escalation(conn, &row.id, now);
                sweep.resolved += 1;
            }
            "started" | "in_review" if row.escalation_state == "open" => {
                let _ = agentflare_backend::vent::acknowledge_escalation(conn, &row.id, now);
                sweep.acknowledged += 1;
            }
            _ if row.escalation_state == "open" => {
                let Some(sla) = crate::vent::classify::escalation_sla_secs(&row.severity) else {
                    continue;
                };
                let last = row.escalated_at.unwrap_or(item.created_at);
                if now - last < sla {
                    continue;
                }
                let new_level = row.escalation_level + 1;
                let _ = agentflare_backend::vent::bump_escalation(conn, &row.id, new_level, now);
                if let Some(priority) = crate::vent::classify::escalation_priority(&row.severity) {
                    let _ = agentflare_backend::item::update(
                        conn,
                        &row.item_id,
                        agentflare_backend::item::UpdateItem {
                            priority: Some(priority.to_string()),
                            ..Default::default()
                        },
                    );
                }
                let _ = agentflare_backend::comment::create(
                    conn,
                    &row.item_id,
                    "agentflare:escalation",
                    &format!(
                        "re-escalated to tier {new_level} — {} vent unclaimed for {}m with no owner",
                        row.severity,
                        (now - last) / 60,
                    ),
                );
                sweep.escalated += 1;
            }
            _ => {}
        }
    }
    sweep
}

/// Minimum gap between escalation sweeps run from the prompt hook. The
/// tightest SLA (`escalation_sla_secs`) is 15 minutes, so a minute's delay
/// changes nothing a human would see.
const SWEEP_INTERVAL_SECS: u64 = 60;

/// Hot-path entry for UserPromptSubmit. A full pass opens and migrates the
/// backend db and re-reads every open escalation: ~1.8 s per prompt even
/// with nothing to do. This skips all of it unless vent lines are waiting
/// or a sweep is due (tracked by the mtime of a `.swept` file beside the
/// cursor, since each hook is a fresh process).
pub fn consolidate_if_due() -> ConsolidateReport {
    consolidate_if_due_at(&paths::log_path())
}

fn consolidate_if_due_at(log: &Path) -> ConsolidateReport {
    let cursor = paths::cursor_path_for(log);
    let stamp = paths::swept_path_for(log);
    let sweep_due = std::fs::metadata(&stamp)
        .and_then(|m| m.modified())
        .map_or(true, |t| {
            t.elapsed()
                .map_or(false, |d| d.as_secs() >= SWEEP_INTERVAL_SECS)
        });
    if !sweep_due && !has_unread(log, &cursor) {
        return ConsolidateReport::default();
    }
    // Stamped before the pass, so hooks racing in behind this one skip it.
    if let Some(dir) = stamp.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&stamp, b"");
    consolidate_at(log, &cursor)
}

pub fn consolidate() -> ConsolidateReport {
    let log = paths::log_path();
    consolidate_at(&log, &paths::cursor_path_for(&log))
}

fn consolidate_at(log: &Path, cursor: &Path) -> ConsolidateReport {
    let empty = ConsolidateReport::default();
    let conn = match agentflare_backend::db::open_db(&paths::backend_db_path()) {
        Ok(c) => c,
        Err(_) => return empty,
    };
    let link_file = paths::repo_root().join(".agentflare").join("project.json");
    let Ok(bytes) = std::fs::read(&link_file) else {
        let (lines, _) = read_new_lines(log, cursor);
        return ConsolidateReport {
            buffered_no_project: lines.len(),
            ..empty
        };
    };
    let Ok(link) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return empty;
    };
    let Some(project_id) = link.get("project_id").and_then(|v| v.as_str()) else {
        return empty;
    };
    let Ok(project) = agentflare_backend::project::get(&conn, project_id) else {
        return empty;
    };
    let default_state = agentflare_backend::state::list_by_project(&conn, &project.id)
        .ok()
        .and_then(|states| states.into_iter().find(|s| s.is_default));
    let Some(state) = default_state else {
        return empty;
    };
    consolidate_core(&conn, &project.id, &state.id, log, cursor).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentflare_backend::db::open_in_memory;

    fn seed(conn: &rusqlite::Connection) -> (String, String) {
        conn.execute(
            "INSERT INTO workspaces (id,name,slug,item_label,created_at,updated_at) VALUES ('w','W','w','Item',1,1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO projects (id,workspace_id,name,identifier,created_at,updated_at) VALUES ('p','w','P','P',1,1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO states (id,project_id,name,group_name,sequence,is_default,created_at,updated_at) VALUES ('s','p','Backlog','backlog',1.0,1,1,1)",
            [],
        )
        .unwrap();
        ("p".into(), "s".into())
    }

    fn write_lines(log: &std::path::Path, msgs: &[(&str, &str)]) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .unwrap();
        for (sev, m) in msgs {
            let line = crate::vent::capture::VentLine {
                event_id: crate::vent::event_id(m),
                ts: "t".into(),
                session: None,
                severity: (*sev).to_string(),
                tags: vec![],
                message: (*m).to_string(),
            };
            writeln!(f, "{}", serde_json::to_string(&line).unwrap()).unwrap();
        }
    }

    #[test]
    fn actionable_creates_one_item_noise_creates_none() {
        let conn = open_in_memory().unwrap();
        let (p, s) = seed(&conn);
        let dir = tempfile::tempdir().unwrap();
        let (log, cur) = (dir.path().join("v.jsonl"), dir.path().join("v.cursor"));
        write_lines(
            &log,
            &[
                ("high", "server crash on boot"),
                ("low", "just a calm note"),
            ],
        );
        let rep = consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        assert_eq!(rep.items_created.len(), 1, "only the actionable one");
        assert_eq!(rep.noise, 1);
        let items: i64 = conn
            .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(items, 1);
    }

    #[test]
    fn consolidate_is_idempotent_via_cursor() {
        let conn = open_in_memory().unwrap();
        let (p, s) = seed(&conn);
        let dir = tempfile::tempdir().unwrap();
        let (log, cur) = (dir.path().join("v.jsonl"), dir.path().join("v.cursor"));
        write_lines(&log, &[("high", "boom happened")]);
        let r1 = consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        let r2 = consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        assert_eq!(r1.items_created.len(), 1);
        assert_eq!(r2.consolidated, 0, "cursor consumed the line");
        let items: i64 = conn
            .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(items, 1, "no duplicate item on rerun");
    }

    #[test]
    fn within_turn_spiral_collapses_to_one_item() {
        let conn = open_in_memory().unwrap();
        let (p, s) = seed(&conn);
        let dir = tempfile::tempdir().unwrap();
        let (log, cur) = (dir.path().join("v.jsonl"), dir.path().join("v.cursor"));
        let spiral: Vec<(&str, &str)> =
            std::iter::repeat_n(("high", "the same broken thing"), 43).collect();
        write_lines(&log, &spiral);
        let rep = consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        assert_eq!(rep.items_created.len(), 1, "43 identical vents → one item");
        let seen: i64 = conn
            .query_row("SELECT seen_count FROM vents", [], |r| r.get(0))
            .unwrap();
        assert_eq!(seen, 43);
    }

    #[test]
    fn tags_survive_consolidation_instead_of_being_dropped() {
        let conn = open_in_memory().unwrap();
        let (p, s) = seed(&conn);
        let dir = tempfile::tempdir().unwrap();
        let (log, cur) = (dir.path().join("v.jsonl"), dir.path().join("v.cursor"));
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();
        let line = crate::vent::capture::VentLine {
            event_id: crate::vent::event_id("tagged failure"),
            ts: "t".into(),
            session: None,
            severity: "high".to_string(),
            tags: vec!["dx".to_string()],
            message: "tagged failure".to_string(),
        };
        writeln!(f, "{}", serde_json::to_string(&line).unwrap()).unwrap();
        drop(f);
        consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        let tags: String = conn
            .query_row("SELECT tags FROM vents", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            tags, r#"["dx"]"#,
            "tags must flow through, not be hardcoded to []"
        );
    }

    fn write_tagged_line(log: &std::path::Path, message: &str, tags: &[&str]) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .unwrap();
        let line = crate::vent::capture::VentLine {
            event_id: crate::vent::event_id(&format!("{message}{}", tags.join(","))),
            ts: "t".into(),
            session: None,
            severity: "high".to_string(),
            tags: tags.iter().map(|t| (*t).to_string()).collect(),
            message: message.to_string(),
        };
        writeln!(f, "{}", serde_json::to_string(&line).unwrap()).unwrap();
    }

    #[test]
    fn same_topic_lines_union_tags_within_one_batch() {
        let conn = open_in_memory().unwrap();
        let (p, s) = seed(&conn);
        let dir = tempfile::tempdir().unwrap();
        let (log, cur) = (dir.path().join("v.jsonl"), dir.path().join("v.cursor"));
        write_tagged_line(&log, "same broken thing", &["dx"]);
        write_tagged_line(&log, "same broken thing", &["perf"]);
        consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        let tags_json: String = conn
            .query_row("SELECT tags FROM vents", [], |r| r.get(0))
            .unwrap();
        let mut tags: Vec<String> = serde_json::from_str(&tags_json).unwrap();
        tags.sort();
        assert_eq!(
            tags,
            vec!["dx".to_string(), "perf".to_string()],
            "tags from every same-topic line in the batch must union, not just the last line's"
        );
    }

    #[test]
    fn duplicate_tags_within_and_across_lines_are_deduped_in_order() {
        let conn = open_in_memory().unwrap();
        let (p, s) = seed(&conn);
        let dir = tempfile::tempdir().unwrap();
        let (log, cur) = (dir.path().join("v.jsonl"), dir.path().join("v.cursor"));
        // "dx" duplicated within the first line's own tags array, "perf"
        // repeated across lines -- neither must survive into the stored set.
        write_tagged_line(&log, "same broken thing", &["dx", "dx"]);
        write_tagged_line(&log, "same broken thing", &["perf", "dx"]);
        write_tagged_line(&log, "same broken thing", &["perf"]);
        consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        let tags_json: String = conn
            .query_row("SELECT tags FROM vents", [], |r| r.get(0))
            .unwrap();
        let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap();
        assert_eq!(
            tags,
            vec!["dx".to_string(), "perf".to_string()],
            "duplicates (within a line's own tags and across lines) must be deduped, \
             in first-seen order"
        );
    }

    #[test]
    fn later_untagged_consolidation_does_not_erase_prior_tags() {
        let conn = open_in_memory().unwrap();
        let (p, s) = seed(&conn);
        let dir = tempfile::tempdir().unwrap();
        let (log, cur) = (dir.path().join("v.jsonl"), dir.path().join("v.cursor"));
        write_tagged_line(&log, "recurring topic", &["dx"]);
        consolidate_core(&conn, &p, &s, &log, &cur).unwrap();

        write_tagged_line(&log, "recurring topic", &[]);
        consolidate_core(&conn, &p, &s, &log, &cur).unwrap();

        let tags_json: String = conn
            .query_row("SELECT tags FROM vents", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            tags_json, r#"["dx"]"#,
            "an untagged run must not erase tags a prior run already persisted"
        );
    }

    fn insert_state(conn: &rusqlite::Connection, id: &str, group: &str, seq: f64) {
        conn.execute(
            "INSERT INTO states (id,project_id,name,group_name,sequence,is_default,created_at,updated_at)
             VALUES (?1,'p',?1,?2,?3,0,1,1)",
            rusqlite::params![id, group, seq],
        )
        .unwrap();
    }

    fn escalation_row(conn: &rusqlite::Connection) -> (String, i64, Option<i64>, String) {
        conn.query_row(
            "SELECT escalation_state, escalation_level, escalated_at,
                    (SELECT priority FROM items WHERE items.id = vents.item_id)
             FROM vents",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
    }

    #[test]
    fn high_severity_vent_opens_escalation_and_forces_item_priority() {
        let conn = open_in_memory().unwrap();
        let (p, s) = seed(&conn);
        let dir = tempfile::tempdir().unwrap();
        let (log, cur) = (dir.path().join("v.jsonl"), dir.path().join("v.cursor"));
        write_lines(&log, &[("high", "the deploy pipeline is down")]);
        consolidate_core(&conn, &p, &s, &log, &cur).unwrap();

        let (state, level, escalated_at, priority) = escalation_row(&conn);
        assert_eq!(state, "open");
        assert_eq!(level, 0);
        assert!(escalated_at.is_some());
        assert_eq!(
            priority, "high",
            "high severity forces the item to high priority"
        );
    }

    #[test]
    fn stale_open_escalation_re_escalates_and_leaves_a_comment() {
        let conn = open_in_memory().unwrap();
        let (p, s) = seed(&conn);
        let dir = tempfile::tempdir().unwrap();
        let (log, cur) = (dir.path().join("v.jsonl"), dir.path().join("v.cursor"));
        write_lines(&log, &[("critical", "prod database is unreachable")]);
        let rep = consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        let item_id = rep.items_created[0].clone();

        // Backdate past the critical SLA (15m) so the next sweep re-escalates.
        conn.execute("UPDATE vents SET escalated_at = escalated_at - 1000", [])
            .unwrap();
        let rep2 = consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        assert_eq!(rep2.escalated, 1);

        let (state, level, _, priority) = escalation_row(&conn);
        assert_eq!(
            state, "open",
            "still unclaimed -- stays open, just re-escalated"
        );
        assert_eq!(level, 1, "staleness bumped the tier");
        assert_eq!(priority, "urgent");

        let comments = agentflare_backend::comment::list_by_item(&conn, &item_id).unwrap();
        assert_eq!(
            comments.len(),
            1,
            "re-escalation leaves a visible trail on the item"
        );
    }

    #[test]
    fn claiming_the_item_acknowledges_and_pauses_escalation() {
        let conn = open_in_memory().unwrap();
        let (p, s) = seed(&conn);
        insert_state(&conn, "started", "started", 2.0);
        let dir = tempfile::tempdir().unwrap();
        let (log, cur) = (dir.path().join("v.jsonl"), dir.path().join("v.cursor"));
        write_lines(&log, &[("high", "flaky CI runner")]);
        let rep = consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        let item_id = rep.items_created[0].clone();

        agentflare_backend::item::update_state(&conn, &item_id, "started").unwrap();
        let rep2 = consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        assert_eq!(rep2.acknowledged, 1);

        let (state, _, _, _) = escalation_row(&conn);
        assert_eq!(state, "acknowledged");
    }

    #[test]
    fn duplicate_relation_holds_escalation_without_clobbering_priority() {
        let conn = open_in_memory().unwrap();
        let (p, s) = seed(&conn);
        let dir = tempfile::tempdir().unwrap();
        let (log, cur) = (dir.path().join("v.jsonl"), dir.path().join("v.cursor"));
        write_lines(&log, &[("high", "worktree got wiped again")]);
        let rep = consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        let item_id = rep.items_created[0].clone();

        conn.execute(
            "INSERT INTO items (id,project_id,state_id,name,created_at,updated_at) VALUES ('other','p','s','x',1,1)",
            [],
        )
        .unwrap();
        agentflare_backend::item::add_relation(&conn, &item_id, "other", "duplicate").unwrap();

        // A manual priority downgrade during triage must survive the sweep
        // instead of being force-reset back to the severity-derived value.
        agentflare_backend::item::update(
            &conn,
            &item_id,
            agentflare_backend::item::UpdateItem {
                priority: Some("low".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        // Backdate past the high-severity SLA so a non-held row would re-escalate.
        conn.execute("UPDATE vents SET escalated_at = escalated_at - 1000000", [])
            .unwrap();
        let rep2 = consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        assert_eq!(rep2.held, 1);
        assert_eq!(
            rep2.escalated, 0,
            "the duplicate relation pauses re-escalation"
        );

        let (state, level, _, priority) = escalation_row(&conn);
        assert_eq!(state, "open", "held, not resolved -- the item stays open");
        assert_eq!(level, 0, "no tier bump while held");
        assert_eq!(
            priority, "low",
            "held sweep must not clobber a manual priority change"
        );
    }

    #[test]
    fn duplicate_relation_holds_even_when_item_is_started() {
        let conn = open_in_memory().unwrap();
        let (p, s) = seed(&conn);
        insert_state(&conn, "started", "started", 2.0);
        let dir = tempfile::tempdir().unwrap();
        let (log, cur) = (dir.path().join("v.jsonl"), dir.path().join("v.cursor"));
        write_lines(&log, &[("high", "flaky CI runner, again")]);
        let rep = consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        let item_id = rep.items_created[0].clone();

        conn.execute(
            "INSERT INTO items (id,project_id,state_id,name,created_at,updated_at) VALUES ('other','p','s','x',1,1)",
            [],
        )
        .unwrap();
        agentflare_backend::item::add_relation(&conn, &item_id, "other", "duplicate").unwrap();
        agentflare_backend::item::update_state(&conn, &item_id, "started").unwrap();

        let rep2 = consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        assert_eq!(
            rep2.held, 1,
            "a triage relation must hold the escalation even once the item is claimed"
        );
        assert_eq!(rep2.acknowledged, 0);

        let (state, _, _, _) = escalation_row(&conn);
        assert_eq!(
            state, "open",
            "held, not acknowledged -- a related item must stay open, not be treated as claimed"
        );
    }

    #[test]
    fn completing_the_item_resolves_escalation() {
        let conn = open_in_memory().unwrap();
        let (p, s) = seed(&conn);
        insert_state(&conn, "done", "completed", 2.0);
        let dir = tempfile::tempdir().unwrap();
        let (log, cur) = (dir.path().join("v.jsonl"), dir.path().join("v.cursor"));
        write_lines(&log, &[("high", "flaky CI runner")]);
        let rep = consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        let item_id = rep.items_created[0].clone();

        agentflare_backend::item::update_state(&conn, &item_id, "done").unwrap();
        let rep2 = consolidate_core(&conn, &p, &s, &log, &cur).unwrap();
        assert_eq!(rep2.resolved, 1);

        let (state, _, _, _) = escalation_row(&conn);
        assert_eq!(state, "resolved");
    }

    #[test]
    fn consolidate_if_due_skips_the_db_while_idle_and_runs_once_a_sweep_is_due() {
        crate::paths::test_support::with_temp_home(|| {
            // An explicit log path: `paths::log_path()` derives the repo
            // from cwd, which other tests change concurrently.
            let dir = tempfile::tempdir().unwrap();
            let log = dir.path().join("repo.jsonl");
            let stamp = paths::swept_path_for(&log);
            std::fs::write(&stamp, b"").unwrap();
            consolidate_if_due_at(&log);
            assert!(
                !paths::backend_db_path().exists(),
                "no vent lines and a fresh sweep must not open the db"
            );

            let old = std::time::SystemTime::now()
                - std::time::Duration::from_secs(SWEEP_INTERVAL_SECS + 5);
            std::fs::File::options()
                .write(true)
                .open(&stamp)
                .unwrap()
                .set_modified(old)
                .unwrap();
            consolidate_if_due_at(&log);
            assert!(
                paths::backend_db_path().exists(),
                "a due sweep must run the pass"
            );
        });
    }
}
