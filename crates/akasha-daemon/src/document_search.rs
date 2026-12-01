use super::{RetrievedPassage, UserDocMeta, UserRagStore, MANIFEST_WRITE};
use anyhow::{Context, Result};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use std::{collections::BTreeSet, time::Duration};

const INDEX_FILE: &str = "passage-search-v1.sqlite3";
const FULL_BUDGET: usize = 24_000;
const FOCUSED_BUDGET: usize = 12_000;
const SHORT_BUDGET: usize = 3_000;
const CANDIDATE_LIMIT: usize = 64;
const FULL_LIMIT: usize = 100_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RetrievalMode {
    #[default]
    Auto,
    Focused,
    Full,
}

impl UserRagStore {
    fn passage_index(&self) -> Result<Connection> {
        let db = Connection::open(self.base_dir.join(INDEX_FILE))?;
        db.busy_timeout(Duration::from_secs(3))?;
        db.pragma_update(None, "secure_delete", true)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS indexed_documents(
                id TEXT PRIMARY KEY, revision TEXT NOT NULL, characters INTEGER NOT NULL,
                passages INTEGER NOT NULL
            );
            CREATE VIRTUAL TABLE IF NOT EXISTS searchable_passages USING fts5(
                content, id UNINDEXED, position UNINDEXED, reference UNINDEXED,
                tokenize='unicode61 remove_diacritics 2'
            );",
        )?;
        Ok(db)
    }

    pub(super) fn remove_from_passage_index(&self, id: &str) -> Result<()> {
        if !self.base_dir.join(INDEX_FILE).is_file() {
            return Ok(());
        }
        let mut db = self.passage_index()?;
        let tx = db.transaction()?;
        let deleted = tx.execute("DELETE FROM searchable_passages WHERE id = ?1", [id])?;
        tx.execute("DELETE FROM indexed_documents WHERE id = ?1", [id])?;
        if deleted > 0 {
            rebuild_index(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn scoped_passages(
        &self,
        ids: &[String],
        question: &str,
        mode: RetrievalMode,
    ) -> Result<(Vec<RetrievedPassage>, Vec<UserDocMeta>, usize)> {
        // Lock the snapshot against deletion and reindexing. Only the derived
        // index is updated here. The JSON passages remain the source of truth.
        let _lock = MANIFEST_WRITE.lock().map_err(|_| anyhow::anyhow!("manifest lock poisoned"))?;
        let manifest = self.load_manifest()?;
        let docs = ids.iter().map(|id| {
            let doc = manifest.documents.iter().find(|doc| &doc.id == id)
                .context("Document introuvable")?;
            anyhow::ensure!(
                doc.index_version == super::INDEX_VERSION
                    && matches!(doc.index_status.as_str(), "ready" | "partial"),
                "Réindexez les documents et attendez leur lecture avant de poser une question"
            );
            Ok(doc.clone())
        }).collect::<Result<Vec<_>>>()?;

        let mut db = self.passage_index()?;
        let tx = db.transaction()?;
        let mut sizes = Vec::with_capacity(docs.len());
        let mut removed_passages = false;
        for doc in &docs {
            let version = doc.indexed_at.as_deref().unwrap_or("legacy");
            let cached: Option<(usize, usize)> = tx.query_row(
                "SELECT characters, passages FROM indexed_documents WHERE id = ?1 AND revision = ?2",
                params![doc.id, version],
                |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            let size = if let Some(size) = cached {
                size
            } else {
                let passages = self.passages_for_document(doc)?;
                let mut characters = 0;
                removed_passages |=
                    tx.execute("DELETE FROM searchable_passages WHERE id = ?1", [&doc.id])? > 0;
                {
                    let mut insert = tx.prepare(
                        "INSERT INTO searchable_passages(content, id, position, reference)
                         VALUES (?1, ?2, ?3, ?4)"
                    )?;
                    for (position, passage) in passages.iter().enumerate() {
                        characters += passage.content.chars().count();
                        insert.execute(params![
                            passage.content, doc.id, position, serde_json::to_string(&passage.reference)?
                        ])?;
                    }
                }
                tx.execute(
                    "INSERT OR REPLACE INTO indexed_documents VALUES(?1, ?2, ?3, ?4)",
                    params![doc.id, version, characters, passages.len()],
                )?;
                (characters, passages.len())
            };
            sizes.push(size);
        }
        if removed_passages {
            rebuild_index(&tx)?;
        }

        let total_chars: usize = sizes.iter().map(|(characters, _)| characters).sum();
        let total_passages: usize = sizes.iter().map(|(_, passages)| passages).sum();
        let mut results = Vec::new();
        let mut used = 0;
        anyhow::ensure!(
            mode != RetrievalMode::Full || total_chars <= FULL_LIMIT,
            "Le texte intégral dépasse la limite de lecture. Choisissez Passages ciblés."
        );
        let read_all = match mode {
            RetrievalMode::Auto => total_chars <= FULL_BUDGET,
            RetrievalMode::Focused => false,
            RetrievalMode::Full => true,
        };
        if read_all {
            for id in ids {
                results.extend(read_document(&tx, id)?);
            }
        } else {
            let short_ids: BTreeSet<_> = ids.iter().zip(&sizes)
                .filter(|(_, (characters, _))| *characters <= SHORT_BUDGET)
                .map(|(id, _)| id.as_str()).collect();
            let short_chars: usize = ids.iter().zip(&sizes)
                .filter(|(id, _)| short_ids.contains(id.as_str()))
                .map(|(_, (characters, _))| characters).sum();
            let preserve_short = short_chars <= FOCUSED_BUDGET / 2;
            if preserve_short {
                for id in ids.iter().filter(|id| short_ids.contains(id.as_str())) {
                    for passage in read_document(&tx, id)? {
                        used += passage.content.chars().count();
                        results.push(passage);
                    }
                }
            }
            let remaining: Vec<_> = ids.iter().filter(|id| !preserve_short || !short_ids.contains(id.as_str()))
                .map(String::as_str).collect();
            let placeholders = vec!["?"; remaining.len()].join(", ");
            let query = literal_terms(question);
            let mut candidates = if query.is_empty() || remaining.is_empty() {
                Vec::new()
            } else {
                let sql = format!(
                    "SELECT content, reference FROM searchable_passages
                     WHERE searchable_passages MATCH ? AND id IN ({placeholders})
                     ORDER BY rank, id, position LIMIT {CANDIDATE_LIMIT}"
                );
                let mut ranked = tx.prepare(&sql)?;
                let values = std::iter::once(query.as_str()).chain(remaining.iter().copied());
                let rows = ranked.query_map(params_from_iter(values), read_passage)?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            if candidates.is_empty() && !remaining.is_empty() {
                let sql = format!(
                    "SELECT content, reference FROM searchable_passages WHERE id IN ({placeholders})
                     ORDER BY position, id LIMIT {CANDIDATE_LIMIT}"
                );
                let mut ordered = tx.prepare(&sql)?;
                candidates = ordered.query_map(params_from_iter(remaining), read_passage)?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
            }
            for candidate in candidates {
                let chars = candidate.content.chars().count();
                if used + chars <= FOCUSED_BUDGET {
                    used += chars;
                    results.push(candidate);
                }
            }
        }
        tx.commit()?;
        let omitted = total_passages.saturating_sub(results.len());
        Ok((results, docs, omitted))
    }
}

fn rebuild_index(db: &Connection) -> rusqlite::Result<()> {
    // Rebuild postings after deletion using the format shared with SQLCipher's
    // SQLite 3.39, which predates the FTS5-specific secure-delete option.
    db.execute(
        "INSERT INTO searchable_passages(searchable_passages) VALUES ('rebuild')",
        [],
    )?;
    Ok(())
}

fn read_passage(row: &Row<'_>) -> rusqlite::Result<RetrievedPassage> {
    let reference: String = row.get(1)?;
    let reference = serde_json::from_str(&reference).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(RetrievedPassage { content: row.get(0)?, reference })
}

fn read_document(db: &Connection, id: &str) -> rusqlite::Result<Vec<RetrievedPassage>> {
    let mut statement = db.prepare(
        "SELECT content, reference FROM searchable_passages WHERE id = ?1 ORDER BY position"
    )?;
    let rows = statement.query_map([id], read_passage)?;
    rows.collect()
}

fn literal_terms(question: &str) -> String {
    let mut seen = BTreeSet::new();
    question.split(|ch: char| !ch.is_alphanumeric())
        .filter(|term| term.chars().count() > 2 || term.chars().any(|ch| ch.is_ascii_digit()))
        .map(str::to_lowercase)
        .filter(|term| seen.insert(term.clone()))
        .take(32)
        .map(|term| format!("\"{term}\""))
        .collect::<Vec<_>>().join(" OR ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document_worker::Page;

    #[test]
    fn modes_keep_document_scope_and_report_full_text_or_excerpts() {
        let directory = tempfile::tempdir().unwrap();
        let store = UserRagStore::new(directory.path());
        let short = add(&store, "short.txt", &[page(1, "Short source for the selected question.".into())]);
        let medium = add(&store, "medium.txt", &[
            page(1, "unrelated text ".repeat(1100)),
            page(2, "Evidence for eligibility. ".repeat(600)),
        ]);
        let large = add(&store, "large.txt", &[page(1, "too much indexed content ".repeat(4900))]);
        let scope = [short.clone(), medium.clone()];
        let full = store.scoped_passages(&scope, "eligibility", RetrievalMode::Full).unwrap();
        assert_eq!(full.2, 0);
        assert!(full.0.iter().all(|passage| scope.contains(&passage.reference.document_id)));
        let focused = store.scoped_passages(&scope, "eligibility", RetrievalMode::Focused).unwrap();
        assert!(focused.2 > 0);
        assert!(focused.0.iter().any(|passage| passage.reference.document_id == short));
        assert!(focused.0.iter().any(|passage| passage.reference.document_id == medium && passage.reference.page == Some(2)));
        let short_only = store.scoped_passages(&[short], "eligibility", RetrievalMode::Auto).unwrap();
        assert_eq!(short_only.2, 0);
        let error = store.scoped_passages(&[large], "eligibility", RetrievalMode::Full).unwrap_err();
        assert!(error.to_string().contains("Passages ciblés"));
    }

    fn page(page: u32, text: String) -> Page {
        Page { page, text, method: "utf8_text".into(), confidence: None, warning: None }
    }

    fn add(store: &UserRagStore, name: &str, pages: &[Page]) -> String {
        let id = store.add_document("VGVzdA==", name, "text/plain").unwrap();
        store.save_extracted_pages(&id, pages).unwrap();
        id
    }

    #[test]
    fn indexed_search_scopes_sources_preserves_short_text_and_refreshes() {
        let directory = tempfile::tempdir().unwrap();
        let store = UserRagStore::new(directory.path());
        let mut pages: Vec<_> = (1..=16).map(|n| page(n, "inventaire divers ".repeat(120))).collect();
        pages.push(page(17, "Échéance du contrat : le 7 juin.".into()));
        let long = add(&store, "long.txt", &pages);
        let short = add(&store, "short.txt", &[page(1, "Annexe sans rapport.".into())]);
        let unrelated = add(&store, "other.txt", &[page(1, "Échéance du contrat : le 6 mai.".into())]);
        store.scoped_passages(&[unrelated.clone()], "échéance", RetrievalMode::Auto).unwrap();

        let scope = [long.clone(), short.clone()];
        let (passages, _, omitted) = store.scoped_passages(&scope, "echeance contrat 7", RetrievalMode::Auto).unwrap();
        assert!(omitted > 0);
        assert!(passages.iter().any(|passage| passage.reference.document_id == short));
        assert!(passages.iter().all(|passage| passage.reference.document_id != unrelated));
        let exact = passages.iter().find(|passage| passage.content.contains("7 juin")).unwrap();
        assert_eq!(exact.reference.page, Some(17));
        assert_eq!(exact.reference.source_url, format!("/api/user-rag/documents/{long}/source"));
        assert!(!store.scoped_passages(&scope, "paraphrase introuvable", RetrievalMode::Auto).unwrap().0.is_empty());

        store.save_extracted_pages(&long, &[page(1, "Nouvelle date : le 8 août.".into())]).unwrap();
        let refreshed = store.scoped_passages(&[long.clone()], "date", RetrievalMode::Auto).unwrap().0;
        assert_eq!(refreshed[0].content, "Nouvelle date : le 8 août.");
        assert!(store.delete_document(&long).unwrap());
        assert!(store.scoped_passages(&[long.clone()], "date", RetrievalMode::Auto).is_err());
        assert!(read_document(&store.passage_index().unwrap(), &long).unwrap().is_empty());
    }
}
