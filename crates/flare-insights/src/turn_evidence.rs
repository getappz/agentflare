use std::collections::HashMap;

use rusqlite::{params, params_from_iter, types::Value};
use serde::Serialize;

use crate::store::InsightsStore;
use crate::store_query::{collect_roots, push_session_filters, SearchFilters};

const CANDIDATES: usize = 40;
const REPLY_BYTES: usize = 20 * 1024;
const TURN_BYTES: usize = 4 * 1024;
const EMBEDDING_DIM: usize = 384;

#[derive(Debug, Serialize)]
pub struct TurnEvidence {
    /// Archived transcript identifier accepted by Insights recall.
    pub transcript_id: String,
    pub turn_id: String,
    pub turn_seq: u32,
    pub timestamp: Option<String>,
    pub user_text: Option<String>,
    pub assistant_text: Option<String>,
    pub truncated: bool,
}

fn truncate(text: &mut Option<String>, remaining: &mut usize) -> bool {
    let Some(text) = text else { return false };
    let mut end = text.len().min(*remaining);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let truncated = end < text.len();
    text.truncate(end);
    *remaining -= end;
    truncated
}

fn rank_fusion(lexical: Vec<i64>, dense: Vec<i64>) -> Vec<i64> {
    let mut scores = HashMap::new();
    for lane in [lexical, dense] {
        for (rank, id) in lane.into_iter().enumerate() {
            *scores.entry(id).or_insert(0.0_f64) += 1.0 / (61 + rank) as f64;
        }
    }
    let mut ranks: Vec<_> = scores.into_iter().collect();
    ranks.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranks.into_iter().map(|(id, _)| id).collect()
}

fn scoped(sql: &mut String, values: &mut Vec<Value>, filters: &SearchFilters) {
    let roots = collect_roots(filters.project_prefix.as_deref(), &filters.project_aliases);
    if filters.source.is_some() || !roots.is_empty() || filters.since.is_some() {
        // Resolve project aliases once per session instead of for every FTS or vector hit.
        sql.push_str(" AND t.session_id IN (SELECT s.id FROM sessions s WHERE 1 = 1");
        push_session_filters(
            sql,
            values,
            filters.source.as_deref(),
            &roots,
            filters.since,
        );
        sql.push(')');
    }
}

fn search_term(word: &str) -> bool {
    word.chars().count() >= 3
        && !matches!(
            word.to_ascii_lowercase().as_str(),
            "about"
                | "and"
                | "are"
                | "can"
                | "could"
                | "did"
                | "does"
                | "for"
                | "from"
                | "how"
                | "now"
                | "our"
                | "should"
                | "the"
                | "was"
                | "were"
                | "what"
                | "when"
                | "where"
                | "which"
                | "who"
                | "why"
                | "will"
                | "with"
                | "would"
        )
}

impl InsightsStore {
    /// Ranked turns for answer retrieval, scoped before candidate selection.
    pub fn evidence_search(
        &self,
        query: &str,
        filters: &SearchFilters,
        embed_query: impl FnOnce(&str) -> Option<Vec<f32>>,
    ) -> anyhow::Result<Vec<TurnEvidence>> {
        let query = query.trim();
        if query.is_empty() || filters.limit == 0 {
            return Ok(Vec::new());
        }
        let _snapshot = self.conn.unchecked_transaction()?;
        let terms = query
            .split_whitespace()
            .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
            .filter(|word| search_term(word))
            .take(32)
            .collect::<Vec<_>>()
            .join(" ");
        let lexical = if let Some(query) =
            flare_search_kit::fts_query(&terms, flare_search_kit::MatchMode::Any)
        {
            let mut sql = String::from(
                "SELECT turns_fts.rowid FROM turns_fts
                 CROSS JOIN turns t ON t.rowid = turns_fts.rowid
                 WHERE turns_fts MATCH ?",
            );
            let mut values = vec![Value::Text(format!(
                "{{user_text assistant_text}} : ({query})"
            ))];
            scoped(&mut sql, &mut values, filters);
            sql.push_str(" ORDER BY rank LIMIT ?");
            values.push(Value::Integer(CANDIDATES as i64));
            self.conn
                .prepare(&sql)?
                .query_map(params_from_iter(values), |r| r.get(0))?
                .collect::<Result<Vec<i64>, _>>()?
        } else {
            let mut sql = String::from(
                "SELECT t.rowid FROM turns t JOIN sessions s ON s.id = t.session_id
                 WHERE (instr(lower(t.user_text), lower(?)) > 0
                        OR instr(lower(t.assistant_text), lower(?)) > 0)",
            );
            let mut values = vec![Value::Text(query.into()), Value::Text(query.into())];
            scoped(&mut sql, &mut values, filters);
            sql.push_str(" ORDER BY s.updated_at DESC, t.rowid DESC LIMIT ?");
            values.push(Value::Integer(CANDIDATES as i64));
            self.conn
                .prepare(&sql)?
                .query_map(params_from_iter(values), |r| r.get(0))?
                .collect::<Result<Vec<i64>, _>>()?
        };

        let dense = self.evidence_dense(query, filters, embed_query)?;
        let ranked = rank_fusion(lexical, dense);
        let mut statement = self.conn.prepare(
            "SELECT session_id, id, seq, COALESCE(ended_at, started_at),
                    user_text, assistant_text FROM turns WHERE rowid = ?",
        )?;
        let mut reply_bytes = REPLY_BYTES;
        let mut hits = Vec::new();
        for rowid in ranked.into_iter().take(filters.limit.min(20)) {
            let mut hit = statement.query_row([rowid], |r| {
                Ok(TurnEvidence {
                    transcript_id: r.get(0)?,
                    turn_id: r.get(1)?,
                    turn_seq: r.get(2)?,
                    timestamp: r.get(3)?,
                    user_text: r.get(4)?,
                    assistant_text: r.get(5)?,
                    truncated: false,
                })
            })?;
            let mut budget = reply_bytes.min(TURN_BYTES);
            let before = budget;
            hit.truncated = truncate(&mut hit.user_text, &mut budget);
            hit.truncated |= truncate(&mut hit.assistant_text, &mut budget);
            reply_bytes -= before - budget;
            hits.push(hit);
            if reply_bytes == 0 {
                break;
            }
        }
        Ok(hits)
    }

    fn evidence_dense(
        &self,
        query: &str,
        filters: &SearchFilters,
        embed_query: impl FnOnce(&str) -> Option<Vec<f32>>,
    ) -> anyhow::Result<Vec<i64>> {
        let has_index: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'insights_turn_vectors')",
            [],
            |r| r.get(0),
        )?;
        if !has_index {
            return Ok(Vec::new());
        }
        let mut sql = String::from(
            "SELECT t.rowid, v.embedding FROM insights_turn_vectors v
             JOIN turns t ON t.id = v.turn_id
             WHERE length(v.embedding) > 0",
        );
        let mut values = Vec::new();
        scoped(&mut sql, &mut values, filters);
        let mut statement = self.conn.prepare(&sql)?;
        let mut rows = statement.query(params_from_iter(values))?;
        let Some(mut row) = rows.next()? else {
            return Ok(Vec::new());
        };
        let Some(query) = embed_query(query).filter(|q| q.len() == EMBEDDING_DIM) else {
            return Ok(Vec::new());
        };
        let mut scores = Vec::new();
        loop {
            let vector = row.get_ref(1)?.as_blob()?;
            let best = vector
                .as_chunks::<{ EMBEDDING_DIM * 4 }>()
                .0
                .iter()
                .map(|passage| {
                    passage
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(&query)
                        .map(|(bytes, q)| f32::from_le_bytes(*bytes) * q)
                        .sum::<f32>()
                })
                .max_by(f32::total_cmp);
            if let Some(score) = best.filter(|score| score.is_finite()) {
                scores.push((row.get::<_, i64>(0)?, score));
            }
            let Some(next) = rows.next()? else { break };
            row = next;
        }
        scores.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(scores
            .into_iter()
            .take(CANDIDATES)
            .map(|(id, _)| id)
            .collect())
    }

    /// Index new and edited turns in small batches. Text is rechecked before committing vectors.
    pub fn index_turn_evidence(
        &self,
        filters: &SearchFilters,
        split: impl Fn(&str) -> Vec<String>,
        embed: impl Fn(&[String]) -> Option<Vec<Vec<f32>>>,
    ) -> anyhow::Result<usize> {
        let mut sql = String::from(
            "SELECT t.id, t.user_text, t.assistant_text, t.rowid FROM turns t
             WHERE t.rowid > ? AND NOT EXISTS (SELECT 1 FROM insights_turn_vectors v WHERE v.turn_id = t.id)",
        );
        let mut values = Vec::new();
        scoped(&mut sql, &mut values, filters);
        sql.push_str(" ORDER BY t.rowid LIMIT 16");
        let mut pending = self.conn.prepare(&sql)?;
        let mut indexed = 0;
        let mut cursor = i64::MIN;
        loop {
            let after = Value::Integer(cursor);
            let turns = pending
                .query_map(
                    params_from_iter(std::iter::once(&after).chain(values.iter())),
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<String>>(2)?,
                            r.get::<_, i64>(3)?,
                        ))
                    },
                )?
                .collect::<Result<Vec<_>, _>>()?;
            if turns.is_empty() {
                return Ok(indexed);
            }
            cursor = turns.last().unwrap().3;
            let mut texts = Vec::new();
            let mut counts = Vec::new();
            for (_, user, assistant, _) in &turns {
                let start = texts.len();
                for text in [user, assistant].into_iter().flatten() {
                    texts.extend(split(text));
                }
                counts.push(texts.len() - start);
            }
            let mut vectors = Vec::new();
            for batch in texts.chunks(32) {
                let batch_vectors = embed(batch)
                    .filter(|vectors| vectors.len() == batch.len()
                        && vectors.iter().all(|v| v.len() == EMBEDDING_DIM))
                    .ok_or_else(|| anyhow::anyhow!(
                        "turn embeddings unavailable; use a semantic-enabled build with a local model"
                    ))?;
                vectors.extend(batch_vectors);
            }
            let tx = self.conn.unchecked_transaction()?;
            let mut offset = 0;
            for ((id, user, assistant, _), count) in turns.into_iter().zip(counts) {
                let bytes: Vec<u8> = vectors[offset..offset + count]
                    .iter()
                    .flatten()
                    .flat_map(|v| v.to_le_bytes())
                    .collect();
                offset += count;
                indexed += tx.execute(
                    "INSERT OR IGNORE INTO insights_turn_vectors(turn_id, embedding)
                     SELECT id, ? FROM turns WHERE id = ? AND user_text IS ? AND assistant_text IS ?",
                    params![bytes, id, user, assistant],
                )?;
            }
            tx.commit()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migrations::tests::session;
    use crate::model::Turn;

    fn turn(session_id: &str, seq: u32, text: &str) -> Turn {
        Turn {
            id: format!("{session_id}:{seq}"),
            session_id: session_id.into(),
            seq,
            user_text: None,
            assistant_text: Some(text.into()),
            started_at: None,
            ended_at: None,
            tokens: None,
            cost_usd: None,
        }
    }

    fn unit(axis: usize) -> Vec<f32> {
        let mut vector = vec![0.0; EMBEDDING_DIM];
        vector[axis] = 1.0;
        vector
    }

    #[test]
    fn evidence_search_preserves_same_session_turns_and_scope() {
        let store = InsightsStore::open_in_memory().unwrap();
        let mut outside = session("outside");
        outside.cwd = Some("/outside".into());
        outside.project_path = Some("/outside".into());
        let mut inside = session("inside");
        inside.cwd = Some("/inside".into());
        inside.project_path = Some("/inside".into());
        store.upsert_session(&inside).unwrap();
        store.upsert_session(&outside).unwrap();
        store
            .upsert_turns_batch(&[
                turn("inside", 1, "The retention limit is seven days."),
                turn(
                    "inside",
                    2,
                    "The retention limit was updated to eight days.",
                ),
                turn("outside", 1, "Retention retention retention."),
            ])
            .unwrap();
        let filters = SearchFilters {
            project_prefix: Some("/inside".into()),
            limit: 5,
            ..Default::default()
        };
        let hits = store
            .evidence_search("What was the retention limit?", &filters, |_| None)
            .unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().all(|hit| hit.transcript_id == "inside"));
        assert!(hits.iter().any(|hit| hit
            .assistant_text
            .as_deref()
            .unwrap()
            .contains("eight days")));
    }

    #[test]
    fn semantic_index_reuses_unchanged_turns_and_invalidates_edits() {
        let store = InsightsStore::open_in_memory().unwrap();
        store.upsert_session(&session("s")).unwrap();
        store
            .upsert_turn(&turn("s", 1, "A one-time email link for recovery."))
            .unwrap();
        let filters = SearchFilters {
            limit: 5,
            ..Default::default()
        };
        let split = |text: &str| vec![text.to_string()];
        let embed = |text: &[String]| Some(text.iter().map(|_| unit(0)).collect());
        assert_eq!(
            store.index_turn_evidence(&filters, split, embed).unwrap(),
            1
        );
        assert_eq!(
            store.index_turn_evidence(&filters, split, embed).unwrap(),
            0
        );
        let hits = store
            .evidence_search("Forgotten password", &filters, |_| Some(unit(0)))
            .unwrap();
        assert_eq!(hits[0].turn_id, "s:1");

        store
            .upsert_turn(&turn("s", 1, "Recovery changed to a phone call."))
            .unwrap();
        assert!(store
            .evidence_search("Forgotten password", &filters, |_| Some(unit(0)))
            .unwrap()
            .is_empty());
        assert_eq!(
            store.index_turn_evidence(&filters, split, embed).unwrap(),
            1
        );
        let hits = store
            .evidence_search("Forgotten password", &filters, |_| Some(unit(0)))
            .unwrap();
        assert!(hits[0]
            .assistant_text
            .as_deref()
            .unwrap()
            .contains("phone call"));
    }
}
