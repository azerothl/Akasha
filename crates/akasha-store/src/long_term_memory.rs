//! Long-term memory store (spec 06): persistent entries with embeddings for similarity search.

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryEntry {
    pub id: Uuid,
    pub content: String,
    /// Embedding as little-endian f32 bytes (e.g. from akasha_embeddings::embedding_to_bytes).
    #[serde(skip_serializing)]
    pub embedding: Vec<u8>,
    pub created_at: DateTime<Utc>,
    pub source: String, // e.g. "compaction", "promote", "explicit"
    /// Importance (Phase 1). None for legacy entries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub importance: Option<i64>,
    /// Scope: global_user, project, task, channel, plugin, session, agent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// When this memory expires (Phase 1). None = never.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
    /// Retrieval confidence (maintenance boost/decay). Default 1.0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f32>,
}

/// Metadata for hybrid search re-ranking.
#[derive(Debug, Clone)]
pub struct MemorySearchMetadata {
    pub id: String,
    pub content: String,
    pub embedding: Vec<u8>,
    pub created_at: DateTime<Utc>,
    pub importance: Option<i64>,
    pub confidence: f32,
}

/// Cosine similarity between two vectors (result in [-1, 1]). Public for hybrid rerank in daemon.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    let norm_a: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let norm_b: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm_a <= 0.0 || norm_b <= 0.0 {
        return 0.0;
    }
    dot / (norm_a * norm_b)
}

// --- Automatic graph edges from embedding similarity (tiers; documented in spec/46_memory_facts_knowledge_graph.md) ---

/// Below this cosine similarity, no automatic semantic edge is created (reduces noise).
pub const AUTO_RELATION_MIN_COSINE: f32 = 0.35;
/// Cosine at or above: edge kind `similar` (strong topical match).
pub const AUTO_RELATION_SIMILAR_THRESHOLD: f32 = 0.82;
/// Cosine in \[AUTO_RELATION_RELATES_THRESHOLD, AUTO_RELATION_SIMILAR_THRESHOLD): `relates_to`.
pub const AUTO_RELATION_RELATES_THRESHOLD: f32 = 0.55;

/// Map embedding cosine similarity to a relation `kind` for automatic links, or `None` to skip.
pub fn relation_kind_from_embedding_similarity(cosine: f32) -> Option<&'static str> {
    if cosine < AUTO_RELATION_MIN_COSINE {
        return None;
    }
    if cosine >= AUTO_RELATION_SIMILAR_THRESHOLD {
        Some("similar")
    } else if cosine >= AUTO_RELATION_RELATES_THRESHOLD {
        Some("relates_to")
    } else {
        None
    }
}

/// Maximum embedding blob size (bytes). Prevents huge allocation from corrupted/oversized DB blobs.
/// 1M f32s = 4 MiB; real models use 384–4096 dimensions.
const MAX_EMBEDDING_BYTES: usize = 4 * 1024 * 1024;

/// Decode embedding bytes (little-endian f32) to vector. Public for hybrid rerank in daemon.
/// Returns empty vec if blob is oversized (corrupt or wrong data); callers treat empty as no embedding.
pub fn decode_embedding_bytes(b: &[u8]) -> Vec<f32> {
    let n = b.len() / 4;
    if b.len() > MAX_EMBEDDING_BYTES {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let mut bytes = [0u8; 4];
        bytes.copy_from_slice(&b[i * 4..(i + 1) * 4]);
        out.push(f32::from_le_bytes(bytes));
    }
    out
}

/// Recency score for retrieval fusion (Phase 1). Newer = higher. Normalized roughly to [0, 1].
pub fn recency_score(created_at: &DateTime<Utc>) -> f32 {
    let age_secs = (Utc::now() - *created_at).num_seconds().max(0) as f32;
    // Decay: 1.0 at now, ~0.37 after 7 days
    (-age_secs / (7.0 * 24.0 * 3600.0)).exp()
}

/// Importance score for retrieval fusion (Phase 1). Maps importance level to [0, 1].
pub fn importance_score(importance: Option<i64>) -> f32 {
    match importance.unwrap_or(1) {
        0 => 0.2,
        1 => 0.4,
        2 => 0.6,
        3 => 0.8,
        4 => 1.0,
        _ => 0.4,
    }
}

pub struct LongTermStore {
    conn: Connection,
}

/// Importance level for memory entries (Phase 1 — Mémoire 4 couches).
/// banal=0, utile=1, important=2, critique=3, permanent=4
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MemoryImportance(pub i64);

impl MemoryImportance {
    pub const BANAL: Self = Self(0);
    pub const UTILE: Self = Self(1);
    pub const IMPORTANT: Self = Self(2);
    pub const CRITIQUE: Self = Self(3);
    pub const PERMANENT: Self = Self(4);
}

/// Optional attribution filter for search (plan: court terme 3).
/// Extended with scope and include_expired (Phase 1).
/// When session_id/entity_id/process_id/scope are set, only rows matching those values are
/// returned (strict attribution). Set `include_global` to also include unattributed (NULL) rows.
#[derive(Debug, Clone, Default)]
pub struct MemorySearchFilter {
    pub entity_id: Option<String>,
    pub process_id: Option<String>,
    pub session_id: Option<String>,
    /// Filter by scope: global_user, project, task, channel, plugin, session, agent
    pub scope: Option<String>,
    /// If true, include entries that have expired (expires_at < now). Default false.
    pub include_expired: bool,
    /// If true, also include unattributed (NULL) rows when filtering by session_id/entity_id/etc.
    /// Session filters only admit unassigned rows explicitly scoped to global_user.
    /// Default false (strict attribution).
    pub include_global: bool,
}

impl LongTermStore {
    pub fn open<P: AsRef<Path>>(path: P) -> anyhow::Result<Self> {
        let conn = crate::memory_protection::open_connection(path)?;
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS memory_entries (
                id TEXT PRIMARY KEY,
                content TEXT NOT NULL,
                embedding BLOB NOT NULL,
                created_at TEXT NOT NULL,
                source TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_memory_entries_created ON memory_entries(created_at);
            "#,
        )?;
        // Migration: add attribution columns if missing (plan court terme 3).
        let has_col = |name: &str| -> anyhow::Result<bool> {
            let mut stmt = conn
                .prepare("SELECT name FROM pragma_table_info('memory_entries') WHERE name = ?1")?;
            let exists: bool = stmt.exists(rusqlite::params![name])?;
            Ok(exists)
        };
        for col in ["entity_id", "process_id", "session_id", "title", "tags"] {
            if !has_col(col)? {
                conn.execute(
                    &format!("ALTER TABLE memory_entries ADD COLUMN {} TEXT", col),
                    [],
                )?;
            }
        }
        // Phase 1 — Mémoire 4 couches: importance, scope, expires_at
        if !has_col("importance")? {
            conn.execute(
                "ALTER TABLE memory_entries ADD COLUMN importance INTEGER",
                [],
            )?;
        }
        if !has_col("scope")? {
            conn.execute("ALTER TABLE memory_entries ADD COLUMN scope TEXT", [])?;
        }
        if !has_col("expires_at")? {
            conn.execute("ALTER TABLE memory_entries ADD COLUMN expires_at TEXT", [])?;
        }
        // Phase 1 roadmap: maintenance / confidence
        if !has_col("confidence")? {
            conn.execute(
                "ALTER TABLE memory_entries ADD COLUMN confidence REAL DEFAULT 1.0",
                [],
            )?;
        }
        if !has_col("last_recalled_at")? {
            conn.execute(
                "ALTER TABLE memory_entries ADD COLUMN last_recalled_at TEXT",
                [],
            )?;
        }
        if !has_col("recall_count")? {
            conn.execute(
                "ALTER TABLE memory_entries ADD COLUMN recall_count INTEGER DEFAULT 0",
                [],
            )?;
        }
        if !has_col("useful_count")? {
            conn.execute(
                "ALTER TABLE memory_entries ADD COLUMN useful_count INTEGER DEFAULT 0",
                [],
            )?;
        }
        // Graph RAG: relations between memory entries (from_id, to_id, kind).
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS memory_relations (
                from_id TEXT NOT NULL,
                to_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                PRIMARY KEY (from_id, to_id, kind),
                FOREIGN KEY (from_id) REFERENCES memory_entries(id) ON DELETE CASCADE,
                FOREIGN KEY (to_id) REFERENCES memory_entries(id) ON DELETE CASCADE
            );
            CREATE INDEX IF NOT EXISTS idx_memory_relations_from ON memory_relations(from_id);
            CREATE INDEX IF NOT EXISTS idx_memory_relations_to ON memory_relations(to_id);
            "#,
        )?;
        crate::memory_lineage::install(&conn)?;
        Ok(Self { conn })
    }

    pub fn insert(&self, content: &str, embedding: &[u8], source: &str) -> anyhow::Result<Uuid> {
        self.insert_with_attribution(
            content, embedding, source, None, None, None, None, None, None, None, None,
        )
    }

    /// Insert with optional attribution and metadata (plan long terme 4: title, tags).
    /// Phase 1: importance, scope, expires_at. Defaults: importance=UTILE, scope from session/process/entity, no expiry.
    pub fn insert_with_attribution(
        &self,
        content: &str,
        embedding: &[u8],
        source: &str,
        entity_id: Option<&str>,
        process_id: Option<&str>,
        session_id: Option<&str>,
        title: Option<&str>,
        tags: Option<&str>,
        importance: Option<i64>,
        scope: Option<&str>,
        expires_at: Option<&DateTime<Utc>>,
    ) -> anyhow::Result<Uuid> {
        let id = Uuid::new_v4();
        let now = Utc::now();
        let expires_at_s = expires_at.map(|t| t.to_rfc3339());
        self.conn.execute(
            r#"
            INSERT INTO memory_entries (id, content, embedding, created_at, source, entity_id, process_id, session_id, title, tags, importance, scope, expires_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
            "#,
            rusqlite::params![
                id.to_string(),
                content,
                embedding,
                now.to_rfc3339(),
                source,
                entity_id,
                process_id,
                session_id,
                title,
                tags,
                importance,
                scope,
                expires_at_s,
            ],
        )?;
        Ok(id)
    }

    /// Delete an entry by id. Returns true if a row was deleted.
    /// Also removes any relations where this entry is from_id or to_id.
    pub fn delete_by_id(&self, id: Uuid) -> anyhow::Result<bool> {
        let id_s = id.to_string();
        let n = self.conn.execute(
            "DELETE FROM memory_entries WHERE id = ?1",
            rusqlite::params![id_s],
        )?;
        Ok(n > 0)
    }

    /// Insert a relation between two memory entries. Ignores if duplicate (same from_id, to_id, kind).
    pub fn insert_relation(&self, from_id: Uuid, to_id: Uuid, kind: &str) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO memory_relations (from_id, to_id, kind) VALUES (?1, ?2, ?3)",
            rusqlite::params![from_id.to_string(), to_id.to_string(), kind],
        )?;
        Ok(())
    }

    /// Get related entry ids (to_id) for a given entry. Optionally filter by kind. Limited to `limit` results.
    pub fn get_related_ids(
        &self,
        from_id: &str,
        kind: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<String>> {
        let limit = limit as i64;
        if let Some(k) = kind {
            let mut stmt = self.conn.prepare(
                "SELECT to_id FROM memory_relations WHERE from_id = ?1 AND kind = ?2 LIMIT ?3",
            )?;
            let rows = stmt.query_map(rusqlite::params![from_id, k, limit], |row| {
                row.get::<_, String>(0)
            })?;
            rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
        } else {
            let mut stmt = self
                .conn
                .prepare("SELECT to_id FROM memory_relations WHERE from_id = ?1 LIMIT ?2")?;
            let rows = stmt.query_map(rusqlite::params![from_id, limit], |row| {
                row.get::<_, String>(0)
            })?;
            rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
        }
    }

    /// Remove all relations where the given entry is from_id or to_id.
    pub fn delete_relations_for_entry(&self, entry_id: &str) -> anyhow::Result<()> {
        self.conn.execute(
            "DELETE FROM memory_relations WHERE from_id = ?1 OR to_id = ?1",
            rusqlite::params![entry_id],
        )?;
        Ok(())
    }

    /// Load (id, content) for given ids, without embeddings. For graph expansion at recall.
    pub fn get_entries_content_by_ids(
        &self,
        ids: &[String],
    ) -> anyhow::Result<Vec<(String, String)>> {
        self.get_filtered_entries_content_by_ids(ids, None)
    }

    pub fn get_filtered_entries_content_by_ids(
        &self,
        ids: &[String],
        filter: Option<&MemorySearchFilter>,
    ) -> anyhow::Result<Vec<(String, String)>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let (clause, params) = Self::filter_clause(filter);
        let join = if clause.is_empty() { "WHERE" } else { "AND" };
        let placeholders = vec!["?"; ids.len()].join(", ");
        let sql = format!(
            "SELECT id, content FROM memory_entries {clause} {join} id IN ({placeholders})"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut param_refs: Vec<&dyn rusqlite::ToSql> =
            params.iter().map(|p| p.as_ref()).collect();
        param_refs.extend(ids.iter().map(|s| s as &dyn rusqlite::ToSql));
        let rows = stmt.query_map(param_refs.as_slice(), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Get relations for a batch of entry ids. Returns map from_id -> [(to_id, kind)].
    pub fn get_relations_for_entries(
        &self,
        ids: &[String],
    ) -> anyhow::Result<std::collections::HashMap<String, Vec<(String, String)>>> {
        if ids.is_empty() {
            return Ok(std::collections::HashMap::new());
        }
        let placeholders = ids
            .iter()
            .enumerate()
            .map(|(i, _)| format!("?{}", i + 1))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT from_id, to_id, kind FROM memory_relations WHERE from_id IN ({})",
            placeholders
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let param_refs: Vec<&dyn rusqlite::ToSql> =
            ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let rows = stmt.query_map(param_refs.as_slice(), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut out: std::collections::HashMap<String, Vec<(String, String)>> =
            std::collections::HashMap::new();
        for r in rows {
            let (from_id, to_id, kind) = r?;
            out.entry(from_id).or_default().push((to_id, kind));
        }
        Ok(out)
    }

    /// Recompute semantic relations for all entries: for each entry, find up to `max_per_entry`
    /// most similar other entries by embedding and insert relations with kinds `similar` or `relates_to`
    /// (see [`relation_kind_from_embedding_similarity`]).
    /// Duplicates are ignored (INSERT OR IGNORE). Returns the number of new relations inserted.
    pub fn rebuild_similar_relations(&self, max_per_entry: usize) -> anyhow::Result<u64> {
        let rows = self.get_all_with_embedding(None)?;
        let entries: Vec<(String, Vec<f32>)> = rows
            .into_iter()
            .filter_map(|(id, _, emb, _, _, _, _, _)| {
                let vec = decode_embedding_bytes(&emb);
                if vec.is_empty() {
                    None
                } else {
                    Some((id, vec))
                }
            })
            .collect();
        let n_entries = entries.len();
        if n_entries == 0 {
            return Ok(0);
        }
        let mut inserted: u64 = 0;
        for (i, (from_id, from_vec)) in entries.iter().enumerate() {
            let from_uuid = match Uuid::parse_str(from_id) {
                Ok(u) => u,
                Err(_) => continue,
            };
            let mut scored: Vec<(f32, &str)> = entries
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, (id, vec))| (cosine_similarity(from_vec, vec), id.as_str()))
                .filter(|(sim, _)| *sim > 0.0)
                .collect();
            scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
            let mut n = 0usize;
            for (sim, to_id) in scored {
                if n >= max_per_entry {
                    break;
                }
                let Some(kind) = relation_kind_from_embedding_similarity(sim) else {
                    continue;
                };
                if let Ok(to_uuid) = Uuid::parse_str(to_id) {
                    let _ = self.insert_relation(from_uuid, to_uuid, kind);
                    inserted += self.conn.changes() as u64;
                    n += 1;
                }
            }
        }
        Ok(inserted)
    }

    /// Delete entries whose `source` column starts with the given prefix (e.g. `project:<id>`).
    pub fn delete_by_source_prefix(&self, prefix: &str) -> anyhow::Result<u64> {
        let p = prefix.trim();
        if p.is_empty() {
            return Ok(0);
        }
        let pattern = format!(
            "{}%",
            p.replace('%', "\\%")
                .replace('_', "\\_")
                .replace('\\', "\\\\")
        );
        let n = self.conn.execute(
            "DELETE FROM memory_entries WHERE source LIKE ?1 ESCAPE '\\'",
            rusqlite::params![pattern],
        )?;
        Ok(n as u64)
    }

    /// Delete entries matching a keyword query (same logic as search_by_keywords). Returns number of deleted rows (plan moyen terme 9).
    pub fn delete_by_keywords(&self, query: &str) -> anyhow::Result<u64> {
        let words: Vec<String> = query
            .split_whitespace()
            .map(|s| s.trim())
            .filter(|s| s.len() >= 2)
            .map(|s| {
                s.replace('%', "\\%")
                    .replace('_', "\\_")
                    .replace('\\', "\\\\")
            })
            .collect();
        if words.is_empty() {
            return Ok(0);
        }
        let mut sql = String::from("DELETE FROM memory_entries WHERE ");
        for (i, _) in words.iter().enumerate() {
            if i > 0 {
                sql.push_str(" AND ");
            }
            sql.push_str("content LIKE ? ESCAPE '\\'");
        }
        let patterns: Vec<String> = words.iter().map(|w| format!("%{}%", w)).collect();
        let param_refs: Vec<&dyn rusqlite::ToSql> =
            patterns.iter().map(|p| p as &dyn rusqlite::ToSql).collect();
        let n = self.conn.execute(&sql, param_refs.as_slice())?;
        Ok(n as u64)
    }

    /// Return (entry_count, approximate_size_bytes) for the memory DB (plan moyen terme 9).
    pub fn stats(&self) -> anyhow::Result<(u64, u64)> {
        let count: u64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM memory_entries", [], |row| row.get(0))?;
        let size: Option<i64> = self.conn.query_row(
            "SELECT SUM(LENGTH(content) + LENGTH(embedding) + LENGTH(created_at) + LENGTH(source)) FROM memory_entries",
            [],
            |row| row.get(0),
        )?;
        Ok((count, size.unwrap_or(0) as u64))
    }

    /// Delete entries older than retention_days. If protect_sources is Some(list), never delete rows with source in list. Returns deleted count (plan moyen terme 9).
    pub fn gc(
        &self,
        retention_days: u32,
        protect_sources: Option<&[String]>,
    ) -> anyhow::Result<u64> {
        let cutoff = Utc::now() - chrono::Duration::days(retention_days as i64);
        let cutoff_s = cutoff.to_rfc3339();
        let n = if let Some(protect) = protect_sources {
            if protect.is_empty() {
                self.conn.execute(
                    "DELETE FROM memory_entries WHERE created_at < ?1",
                    rusqlite::params![cutoff_s],
                )?
            } else {
                let placeholders = protect
                    .iter()
                    .enumerate()
                    .map(|(i, _)| format!("?{}", i + 2))
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!(
                    "DELETE FROM memory_entries WHERE created_at < ?1 AND source NOT IN ({})",
                    placeholders
                );
                let mut params: Vec<&dyn rusqlite::ToSql> = vec![&cutoff_s];
                for s in protect.iter() {
                    params.push(s);
                }
                self.conn.execute(&sql, params.as_slice())?
            }
        } else {
            self.conn.execute(
                "DELETE FROM memory_entries WHERE created_at < ?1",
                rusqlite::params![cutoff_s],
            )?
        };
        Ok(n as u64)
    }

    /// Return true if an entry with the exact same content already exists.
    pub fn content_exists(&self, content: &str) -> anyhow::Result<bool> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM memory_entries WHERE content = ?1)",
            rusqlite::params![content],
            |row| row.get(0),
        )?;
        Ok(exists)
    }

    /// Return true if a daily summary (source "daily_summary") already exists for the given date (YYYY-MM-DD).
    /// Content format is "Résumé du {date} : ...".
    pub fn has_daily_summary_for_date(&self, date: &str) -> anyhow::Result<bool> {
        let pattern = format!("Résumé du {} :%", date);
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM memory_entries WHERE source = 'daily_summary' AND content LIKE ?1)",
            rusqlite::params![pattern],
            |row| row.get(0),
        )?;
        Ok(exists)
    }

    /// Retrieve all entries with their embeddings for similarity search in memory.
    /// When filter is provided, only rows matching entity_id/process_id/session_id/scope and not expired are returned.
    fn get_all_with_embedding(
        &self,
        filter: Option<&MemorySearchFilter>,
    ) -> anyhow::Result<
        Vec<(
            String,
            String,
            Vec<u8>,
            String,
            String,
            Option<i64>,
            Option<String>,
            Option<String>,
        )>,
    > {
        let (where_clause, params) = Self::filter_clause(filter);
        let sql = format!(
            "SELECT id, content, embedding, created_at, source, importance, scope, expires_at FROM memory_entries {} ORDER BY created_at",
            where_clause
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|b| b.as_ref()).collect();
        let rows = stmt.query_map(param_refs.as_slice(), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Vec<u8>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    fn filter_clause(
        filter: Option<&MemorySearchFilter>,
    ) -> (String, Vec<Box<dyn rusqlite::ToSql>>) {
        let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        let mut conditions = Vec::new();
        if let Some(f) = filter {
            if let Some(ref e) = f.entity_id {
                if f.include_global {
                    conditions.push("(entity_id IS NULL OR entity_id = ?)");
                } else {
                    conditions.push("entity_id = ?");
                }
                params.push(Box::new(e.clone()));
            }
            if let Some(ref p) = f.process_id {
                if f.include_global {
                    conditions.push("(process_id IS NULL OR process_id = ?)");
                } else {
                    conditions.push("process_id = ?");
                }
                params.push(Box::new(p.clone()));
            }
            if let Some(ref s) = f.session_id {
                if f.include_global {
                    conditions.push("((session_id IS NULL AND scope = 'global_user') OR session_id = ?)");
                } else {
                    conditions.push("session_id = ?");
                }
                params.push(Box::new(s.clone()));
            }
            if let Some(ref sc) = f.scope {
                if f.include_global {
                    conditions.push("(scope IS NULL OR scope = ?)");
                } else {
                    conditions.push("scope = ?");
                }
                params.push(Box::new(sc.clone()));
            }
            if !f.include_expired {
                conditions.push("(expires_at IS NULL OR datetime(expires_at) > datetime('now'))");
            }
        } else {
            conditions.push("(expires_at IS NULL OR datetime(expires_at) > datetime('now'))");
        }
        let where_clause = if conditions.is_empty() {
            "".to_string()
        } else {
            format!("WHERE {}", conditions.join(" AND "))
        };
        (where_clause, params)
    }

    /// List most recent entries (no embedding). For display in UI. Returns (id, content, created_at_rfc3339, source).
    /// offset: skip this many rows (for pagination).
    pub fn list_recent(
        &self,
        limit: usize,
        offset: usize,
    ) -> anyhow::Result<Vec<(String, String, String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, content, created_at, source FROM memory_entries ORDER BY created_at DESC LIMIT ?1 OFFSET ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![limit as i64, offset as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Total number of long-term memory entries (for pagination).
    pub fn count_entries(&self) -> anyhow::Result<u64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM memory_entries", [], |row| {
                row.get::<_, i64>(0).map(|n| n as u64)
            })
            .map_err(Into::into)
    }

    /// Test / migration helper: override `created_at` for an entry.
    #[doc(hidden)]
    pub fn set_created_at(&self, id: &Uuid, created_at: DateTime<Utc>) -> anyhow::Result<bool> {
        let n = self.conn.execute(
            "UPDATE memory_entries SET created_at = ?1 WHERE id = ?2",
            rusqlite::params![created_at.to_rfc3339(), id.to_string()],
        )?;
        Ok(n > 0)
    }

    /// List entries whose `source` starts with `prefix` (e.g. `project:`). Returns (id, content, source).
    pub fn list_by_source_prefix(
        &self,
        prefix: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<(String, String, String)>> {
        let p = prefix.trim();
        if p.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = format!(
            "{}%",
            p.replace('%', "\\%")
                .replace('_', "\\_")
                .replace('\\', "\\\\")
        );
        let mut stmt = self.conn.prepare(
            "SELECT id, content, source FROM memory_entries WHERE source LIKE ?1 ESCAPE '\\' ORDER BY created_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![pattern, limit as i64], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// List entries attributed to a session. Returns (id, content, source).
    pub fn list_entries_by_session(
        &self,
        session_id: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<(String, String, String)>> {
        let sid = session_id.trim();
        if sid.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT id, content, source FROM memory_entries WHERE session_id = ?1 ORDER BY created_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![sid, limit as i64], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Entries older than `days` (for rollup / archival jobs). Returns (id, content, source).
    pub fn list_entries_older_than(
        &self,
        days: u32,
        limit: usize,
    ) -> anyhow::Result<Vec<(String, String, String)>> {
        let cutoff = Utc::now() - chrono::Duration::days(days as i64);
        let cutoff_s = cutoff.to_rfc3339();
        let mut stmt = self.conn.prepare(
            "SELECT id, content, source FROM memory_entries WHERE created_at < ?1 AND source NOT LIKE 'memory_rollup%' ORDER BY created_at ASC LIMIT ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![cutoff_s, limit as i64], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Load search metadata for hybrid fusion re-rank.
    pub fn get_entries_search_metadata_by_ids(
        &self,
        ids: &[String],
    ) -> anyhow::Result<Vec<MemorySearchMetadata>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = ids
            .iter()
            .enumerate()
            .map(|(i, _)| format!("?{}", i + 1))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT id, content, embedding, created_at, importance, confidence FROM memory_entries WHERE id IN ({})",
            placeholders
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let param_refs: Vec<&dyn rusqlite::ToSql> =
            ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let rows = stmt.query_map(param_refs.as_slice(), |row| {
            let created_at_s: String = row.get(3)?;
            let created_at = DateTime::parse_from_rfc3339(&created_at_s)
                .map(|dt| dt.with_timezone(&Utc))
                .unwrap_or_else(|_| Utc::now());
            Ok(MemorySearchMetadata {
                id: row.get(0)?,
                content: row.get(1)?,
                embedding: row.get(2)?,
                created_at,
                importance: row.get(4)?,
                confidence: row.get::<_, Option<f64>>(5)?.unwrap_or(1.0) as f32,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Boost confidence after a successful recall (bounded per call).
    pub fn record_recall_boost(&self, ids: &[String]) -> anyhow::Result<u64> {
        if ids.is_empty() {
            return Ok(0);
        }
        let now = Utc::now().to_rfc3339();
        let mut n = 0u64;
        for id in ids {
            let changed = self.conn.execute(
                r#"
                UPDATE memory_entries SET
                    recall_count = COALESCE(recall_count, 0) + 1,
                    last_recalled_at = ?2,
                    confidence = MIN(1.0, COALESCE(confidence, 1.0) + 0.05)
                WHERE id = ?1
                "#,
                rusqlite::params![id, now],
            )?;
            n += changed as u64;
        }
        Ok(n)
    }

    /// Decay confidence for entries recalled often but never marked useful.
    pub fn record_recall_decay(&self, ids: &[String], threshold: i64) -> anyhow::Result<u64> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut n = 0u64;
        for id in ids {
            let changed = self.conn.execute(
                r#"
                UPDATE memory_entries SET
                    confidence = MAX(0.0, COALESCE(confidence, 1.0) - 0.02)
                WHERE id = ?1
                  AND COALESCE(recall_count, 0) >= ?2
                  AND COALESCE(useful_count, 0) = 0
                "#,
                rusqlite::params![id, threshold],
            )?;
            n += changed as u64;
        }
        Ok(n)
    }

    pub fn mark_useful(&self, ids: &[String]) -> anyhow::Result<u64> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut n = 0u64;
        for id in ids {
            let changed = self.conn.execute(
                "UPDATE memory_entries SET useful_count = COALESCE(useful_count, 0) + 1 WHERE id = ?1",
                rusqlite::params![id],
            )?;
            n += changed as u64;
        }
        Ok(n)
    }

    /// Delete entries past expires_at.
    pub fn purge_expired_entries(&self) -> anyhow::Result<u64> {
        let n = self.conn.execute(
            "DELETE FROM memory_entries WHERE expires_at IS NOT NULL AND datetime(expires_at) <= datetime('now')",
            [],
        )?;
        Ok(n as u64)
    }

    /// Delete entries below confidence threshold (janitor).
    pub fn purge_low_confidence(&self, threshold: f32) -> anyhow::Result<u64> {
        let n = self.conn.execute(
            "DELETE FROM memory_entries WHERE COALESCE(confidence, 1.0) < ?1 AND COALESCE(importance, 1) < 4",
            rusqlite::params![threshold],
        )?;
        Ok(n as u64)
    }

    /// Update entry content and embedding; returns false if id not found.
    pub fn update_entry_content(
        &self,
        id: Uuid,
        content: &str,
        embedding: &[u8],
    ) -> anyhow::Result<bool> {
        let n = self.conn.execute(
            "UPDATE memory_entries SET content = ?2, embedding = ?3 WHERE id = ?1",
            rusqlite::params![id.to_string(), content, embedding],
        )?;
        Ok(n > 0)
    }

    /// Load (id, content, embedding) for given ids (for hybrid rerank, plan moyen terme 2).
    pub fn get_entries_with_embeddings_by_ids(
        &self,
        ids: &[String],
    ) -> anyhow::Result<Vec<(String, String, Vec<u8>)>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = ids
            .iter()
            .enumerate()
            .map(|(i, _)| format!("?{}", i + 1))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT id, content, embedding FROM memory_entries WHERE id IN ({})",
            placeholders
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let param_refs: Vec<&dyn rusqlite::ToSql> =
            ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let rows = stmt.query_map(param_refs.as_slice(), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Search by keywords (lexical fallback when embedder is unavailable).
    /// Optionally filter by entity_id/process_id/session_id.
    pub fn search_by_keywords(
        &self,
        query: &str,
        top_k: usize,
        filter: Option<&MemorySearchFilter>,
    ) -> anyhow::Result<Vec<(String, String)>> {
        let words: Vec<String> = query
            .split_whitespace()
            .map(|s| s.trim())
            .filter(|s| s.len() >= 2)
            .map(|s| {
                s.replace('%', "\\%")
                    .replace('_', "\\_")
                    .replace('\\', "\\\\")
            })
            .collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let (filter_where, filter_params) = Self::filter_clause(filter);
        let like_conditions: String = words
            .iter()
            .enumerate()
            .map(|(i, _)| {
                if i > 0 {
                    " AND content LIKE ? ESCAPE '\\'"
                } else {
                    "content LIKE ? ESCAPE '\\'"
                }
            })
            .collect();
        let filter_conditions = filter_where.trim_start_matches("WHERE ").trim();
        let where_sql = if filter_conditions.is_empty() {
            like_conditions
        } else {
            format!("{} AND {}", like_conditions, filter_conditions)
        };
        let sql = format!(
            "SELECT id, content FROM memory_entries WHERE {} ORDER BY created_at DESC LIMIT ?",
            where_sql
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let patterns: Vec<String> = words.iter().map(|w| format!("%{}%", w)).collect();
        let limit = top_k as i64;
        let mut param_refs: Vec<&dyn rusqlite::ToSql> =
            patterns.iter().map(|p| p as &dyn rusqlite::ToSql).collect();
        for p in &filter_params {
            param_refs.push(p.as_ref());
        }
        param_refs.push(&limit);
        let mut rows = stmt.query(param_refs.as_slice())?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let content: String = row.get(1)?;
            out.push((id, content));
        }
        Ok(out)
    }

    /// Search by embedding: returns up to `top_k` entries ordered by cosine similarity (desc).
    /// Optionally filter by entity_id/process_id/session_id/scope; excludes expired unless filter.include_expired.
    pub fn search_by_embedding(
        &self,
        query_embedding: &[f32],
        top_k: usize,
        filter: Option<&MemorySearchFilter>,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        Ok(self
            .search_by_embedding_with_scores(query_embedding, top_k, filter)?
            .into_iter()
            .map(|(_, e)| e)
            .collect())
    }

    /// Same as [`Self::search_by_embedding`], but each entry includes its cosine score (for tiered relation kinds).
    pub fn search_by_embedding_with_scores(
        &self,
        query_embedding: &[f32],
        top_k: usize,
        filter: Option<&MemorySearchFilter>,
    ) -> anyhow::Result<Vec<(f32, MemoryEntry)>> {
        let rows = self.get_all_with_embedding(filter)?;
        let mut scored: Vec<(
            f32,
            (
                String,
                String,
                Vec<u8>,
                String,
                String,
                Option<i64>,
                Option<String>,
                Option<String>,
            ),
        )> = rows
            .into_iter()
            .map(|row| {
                let vec = decode_embedding_bytes(&row.2);
                let sim = cosine_similarity(query_embedding, &vec);
                (sim, row)
            })
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let out: Vec<(f32, MemoryEntry)> = scored
            .into_iter()
            .take(top_k)
            .map(
                |(
                    sim,
                    (id, content, embedding, created_at, source, importance, scope, expires_at_s),
                )| {
                    let created_at = DateTime::parse_from_rfc3339(&created_at)
                        .map(|dt| dt.with_timezone(&Utc))
                        .unwrap_or_else(|_| Utc::now());
                    let expires_at = expires_at_s
                        .as_ref()
                        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                        .map(|dt| dt.with_timezone(&Utc));
                    let entry = MemoryEntry {
                        id: Uuid::parse_str(&id).unwrap_or_else(|_| Uuid::nil()),
                        content,
                        embedding,
                        created_at,
                        source,
                        importance,
                        scope,
                        expires_at,
                        confidence: None,
                    };
                    (sim, entry)
                },
            )
            .collect();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;

    fn embedding_f32_to_bytes(v: &[f32]) -> Vec<u8> {
        let mut out = Vec::with_capacity(v.len() * 4);
        for &f in v {
            out.extend_from_slice(&f.to_le_bytes());
        }
        out
    }

    #[test]
    fn cosine_similarity_identical() {
        let v = [1.0f32, 0.0, 0.0];
        assert!((cosine_similarity(&v, &v) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn cosine_similarity_orthogonal() {
        let a = [1.0f32, 0.0, 0.0];
        let b = [0.0f32, 1.0, 0.0];
        assert!((cosine_similarity(&a, &b) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn cosine_similarity_length_mismatch() {
        assert_eq!(cosine_similarity(&[1.0], &[1.0, 0.0]), 0.0);
    }

    #[test]
    fn cosine_similarity_empty() {
        assert_eq!(cosine_similarity(&[], &[]), 0.0);
    }

    #[test]
    fn relation_kind_from_embedding_similarity_tiers() {
        assert_eq!(relation_kind_from_embedding_similarity(0.34), None);
        assert_eq!(relation_kind_from_embedding_similarity(0.5), None);
        assert_eq!(
            relation_kind_from_embedding_similarity(0.6),
            Some("relates_to")
        );
        assert_eq!(
            relation_kind_from_embedding_similarity(0.85),
            Some("similar")
        );
        assert_eq!(
            relation_kind_from_embedding_similarity(1.0),
            Some("similar")
        );
    }

    #[test]
    fn decode_embedding_bytes_roundtrip() {
        let v = [1.0f32, -0.5, 0.0, 2.5];
        let bytes = embedding_f32_to_bytes(&v);
        let decoded = decode_embedding_bytes(&bytes);
        assert_eq!(decoded.len(), v.len());
        for (a, b) in v.iter().zip(decoded.iter()) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[cfg(not(feature = "memory-sqlcipher"))]
    #[test]
    fn memory_db_content_readable_without_encryption_key() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("memory.db");
        let marker = "akasha-plaintext-audit-marker-issue-190";
        let embedding = embedding_f32_to_bytes(&[0.25, -0.5, 1.0]);
        let store = LongTermStore::open(&db_path).unwrap();
        store
            .insert(marker, &embedding, "plaintext_audit_test")
            .unwrap();
        drop(store);

        let conn = Connection::open(&db_path).unwrap();
        let (content, stored_embedding): (String, Vec<u8>) = conn
            .query_row(
                "SELECT content, embedding FROM memory_entries WHERE content = ?1",
                rusqlite::params![marker],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(content, marker);
        assert_eq!(stored_embedding, embedding);
        drop(conn);

        let backup_path = dir.path().join("memory-backup.db");
        std::fs::copy(&db_path, &backup_path).unwrap();
        let backup = Connection::open(backup_path).unwrap();
        let backup_content: String = backup
            .query_row(
                "SELECT content FROM memory_entries WHERE content = ?1",
                rusqlite::params![marker],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(backup_content, marker);
    }

    #[cfg(not(feature = "memory-sqlcipher"))]
    #[test]
    fn memory_db_remains_plaintext_with_and_without_encryption_flag() {
        const CHILD: &str = "AKASHA_MEMORY_ENCRYPT_PLAINTEXT_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let dir = tempfile::tempdir().unwrap();
            let db_path = dir.path().join("memory.db");
            let marker = "akasha-plaintext-with-encryption-flag-marker";
            let embedding = embedding_f32_to_bytes(&[0.5, -0.25]);
            let store = LongTermStore::open(&db_path).unwrap();
            store
                .insert(marker, &embedding, "plaintext_audit_test")
                .unwrap();
            drop(store);

            let conn = Connection::open(db_path).unwrap();
            let (content, stored_embedding): (String, Vec<u8>) = conn
                .query_row(
                    "SELECT content, embedding FROM memory_entries WHERE content = ?1",
                    rusqlite::params![marker],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(content, marker);
            assert_eq!(stored_embedding, embedding);
            return;
        }

        for flag in [None, Some("1")] {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "long_term_memory::tests::memory_db_remains_plaintext_with_and_without_encryption_flag",
                ])
                .env(CHILD, "1");
            if let Some(value) = flag {
                command.env("AKASHA_MEMORY_ENCRYPT", value);
            } else {
                command.env_remove("AKASHA_MEMORY_ENCRYPT");
            }
            let output = command.output().unwrap();
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("running 1 test"),
                "child test did not run: {}",
                String::from_utf8_lossy(&output.stdout)
            );
            assert!(
                output.status.success(),
                "child test failed: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[test]
    fn open_creates_schema() {
        let f = NamedTempFile::new().unwrap();
        let store = LongTermStore::open(f.path()).unwrap();
        let (count, _) = store.stats().unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn insert_and_list() {
        let f = NamedTempFile::new().unwrap();
        let store = LongTermStore::open(f.path()).unwrap();
        let emb = embedding_f32_to_bytes(&[1.0, 0.0, 0.0]);
        let id = store.insert("hello world", &emb, "test").unwrap();
        let list = store.list_recent(10, 0).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].0, id.to_string());
        assert_eq!(list[0].1, "hello world");
    }

    #[test]
    fn insert_with_attribution_and_search_filter() {
        let f = NamedTempFile::new().unwrap();
        let store = LongTermStore::open(f.path()).unwrap();
        let emb = embedding_f32_to_bytes(&[1.0, 0.0, 0.0]);
        store
            .insert_with_attribution(
                "s1 entry",
                &emb,
                "test",
                None,
                None,
                Some("s1"),
                None,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        store
            .insert_with_attribution(
                "s2 entry",
                &emb,
                "test",
                None,
                None,
                Some("s2"),
                None,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        let filter = MemorySearchFilter {
            session_id: Some("s1".to_string()),
            ..Default::default()
        };
        let results = store
            .search_by_embedding(&[1.0, 0.0, 0.0], 10, Some(&filter))
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].content, "s1 entry");
    }

    #[test]
    fn session_recall_only_includes_own_and_explicit_global_entries() {
        let f = NamedTempFile::new().unwrap();
        let store = LongTermStore::open(f.path()).unwrap();
        let emb = 1.0_f32.to_le_bytes();
        let mut ids = Vec::new();
        for (text, session, scope) in [
            ("token owned", Some("A"), Some("session")),
            ("token private", Some("B"), Some("session")),
            ("token legacy", None, None),
            ("token shared", None, Some("global_user")),
        ] {
            let id = store.insert_with_attribution(
                text, &emb, "test", None, None, session, None, None, None, scope, None,
            ).unwrap();
            ids.push(id.to_string());
        }
        let filter = MemorySearchFilter {
            session_id: Some("A".into()),
            include_global: true,
            ..Default::default()
        };
        let expected = vec!["token owned".to_owned(), "token shared".to_owned()];
        let mut hits = store.search_by_embedding(&[1.0], 10, Some(&filter)).unwrap()
            .into_iter().map(|hit| hit.content).collect::<Vec<_>>();
        hits.sort();
        assert_eq!(hits, expected);
        for rows in [
            store.search_by_keywords("token", 10, Some(&filter)).unwrap(),
            store.get_filtered_entries_content_by_ids(&ids, Some(&filter)).unwrap(),
        ] {
            let mut hits = rows.into_iter().map(|(_, text)| text).collect::<Vec<_>>();
            hits.sort();
            assert_eq!(hits, expected);
        }
    }

    #[test]
    fn search_by_embedding_order_and_top_k() {
        let f = NamedTempFile::new().unwrap();
        let store = LongTermStore::open(f.path()).unwrap();
        // [1,0,0] is closest to query [0.99, 0.01, 0], then [0.5,0.5,0], then [0,1,0]
        store
            .insert(
                "projet X",
                &embedding_f32_to_bytes(&[1.0, 0.0, 0.0]),
                "test",
            )
            .unwrap();
        store
            .insert(
                "météo Paris",
                &embedding_f32_to_bytes(&[0.0, 1.0, 0.0]),
                "test",
            )
            .unwrap();
        store
            .insert(
                "projet X suite",
                &embedding_f32_to_bytes(&[0.99, 0.01, 0.0]),
                "test",
            )
            .unwrap();
        let query = [0.99f32, 0.01, 0.0];
        let results = store.search_by_embedding(&query, 10, None).unwrap();
        assert!(results.len() >= 2);
        assert_eq!(results[0].content, "projet X suite");
        assert_eq!(results[1].content, "projet X");

        let top2 = store.search_by_embedding(&query, 2, None).unwrap();
        assert_eq!(top2.len(), 2);
    }

    #[test]
    fn search_by_keywords() {
        let f = NamedTempFile::new().unwrap();
        let store = LongTermStore::open(f.path()).unwrap();
        let emb = embedding_f32_to_bytes(&[0.0; 4]);
        store.insert("apple banana", &emb, "test").unwrap();
        store.insert("banana cherry", &emb, "test").unwrap();
        let results = store.search_by_keywords("banana", 10, None).unwrap();
        assert_eq!(results.len(), 2);
    }

    #[test]
    fn stats() {
        let f = NamedTempFile::new().unwrap();
        let store = LongTermStore::open(f.path()).unwrap();
        let (c, sz) = store.stats().unwrap();
        assert_eq!(c, 0);
        assert_eq!(sz, 0);
        store
            .insert("x", &embedding_f32_to_bytes(&[0.0]), "test")
            .unwrap();
        let (c2, _) = store.stats().unwrap();
        assert_eq!(c2, 1);
    }

    #[test]
    fn delete_by_id() {
        let f = NamedTempFile::new().unwrap();
        let store = LongTermStore::open(f.path()).unwrap();
        let id = store
            .insert("to delete", &embedding_f32_to_bytes(&[0.0]), "test")
            .unwrap();
        assert!(store.delete_by_id(id).unwrap());
        assert!(!store.delete_by_id(id).unwrap());
        assert!(store.list_recent(10, 0).unwrap().is_empty());
    }

    #[test]
    fn content_exists() {
        let f = NamedTempFile::new().unwrap();
        let store = LongTermStore::open(f.path()).unwrap();
        assert!(!store.content_exists("unique content").unwrap());
        store
            .insert("unique content", &embedding_f32_to_bytes(&[0.0]), "test")
            .unwrap();
        assert!(store.content_exists("unique content").unwrap());
    }

    #[test]
    fn list_entries_older_than_finds_stale_entries_for_lt_rollup() {
        let f = NamedTempFile::new().unwrap();
        let store = LongTermStore::open(f.path()).unwrap();
        let emb = embedding_f32_to_bytes(&[1.0, 0.0, 0.0]);
        let id = store
            .insert("stale memory for rollup", &emb, "session_checkpoint_l1")
            .unwrap();
        let old_ts = Utc::now() - chrono::Duration::days(120);
        assert!(store.set_created_at(&id, old_ts).unwrap());
        let old = store.list_entries_older_than(90, 20).unwrap();
        assert_eq!(old.len(), 1);
        assert_eq!(old[0].0, id.to_string());
        assert!(!old[0].2.contains("memory_rollup"));
    }

    #[test]
    fn list_by_source_prefix_groups_project_entries() {
        let f = NamedTempFile::new().unwrap();
        let store = LongTermStore::open(f.path()).unwrap();
        let emb = embedding_f32_to_bytes(&[0.0; 4]);
        store.insert("alpha", &emb, "project:demo").unwrap();
        store.insert("beta", &emb, "project:demo").unwrap();
        store.insert("other", &emb, "user_preference").unwrap();
        let rows = store.list_by_source_prefix("project:", 10).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|(_, _, src)| src.starts_with("project:")));
    }

    #[test]
    fn list_entries_by_session_filters_attribution() {
        let f = NamedTempFile::new().unwrap();
        let store = LongTermStore::open(f.path()).unwrap();
        let emb = embedding_f32_to_bytes(&[0.0; 4]);
        store
            .insert_with_attribution(
                "branch a",
                &emb,
                "test",
                None,
                None,
                Some("sess-a"),
                None,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        store
            .insert_with_attribution(
                "branch b",
                &emb,
                "test",
                None,
                None,
                Some("sess-b"),
                None,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        let rows = store.list_entries_by_session("sess-a", 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, "branch a");
    }

    #[test]
    fn memory_relations_insert_get_delete_cascade() {
        let f = NamedTempFile::new().unwrap();
        let store = LongTermStore::open(f.path()).unwrap();
        let emb = embedding_f32_to_bytes(&[0.0]);
        let a = store.insert("entry a", &emb, "test").unwrap();
        let b = store.insert("entry b", &emb, "test").unwrap();
        let c = store.insert("entry c", &emb, "test").unwrap();

        store.insert_relation(a, b, "related").unwrap();
        store.insert_relation(a, c, "related").unwrap();
        store.insert_relation(b, c, "same_session").unwrap();
        store.insert_relation(a, b, "related").unwrap(); // duplicate ignored

        let related = store.get_related_ids(&a.to_string(), None, 10).unwrap();
        assert_eq!(related.len(), 2);
        assert!(related.contains(&b.to_string()));
        assert!(related.contains(&c.to_string()));

        let by_kind = store
            .get_related_ids(&a.to_string(), Some("related"), 10)
            .unwrap();
        assert_eq!(by_kind.len(), 2);

        let contents = store
            .get_entries_content_by_ids(&[b.to_string(), c.to_string()])
            .unwrap();
        assert_eq!(contents.len(), 2);

        let rel_map = store
            .get_relations_for_entries(&[a.to_string(), b.to_string()])
            .unwrap();
        assert_eq!(rel_map.get(&a.to_string()).map(|v| v.len()).unwrap_or(0), 2);
        assert_eq!(rel_map.get(&b.to_string()).map(|v| v.len()).unwrap_or(0), 1);

        assert!(store.delete_by_id(a).unwrap());
        let after = store.get_relations_for_entries(&[b.to_string()]).unwrap();
        assert!(after.get(&b.to_string()).map(|v| v.len()).unwrap_or(0) == 1);
        let from_a = store.get_related_ids(&a.to_string(), None, 10).unwrap();
        assert!(from_a.is_empty());
    }
}
