//! Memory model (spec 06): short-term (session), persisted per session when persistence_dir is set; compaction when over context, optional long-term.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use tokio::sync::RwLock;

mod history;
pub(crate) mod continuity;

/// Validate that `session_id` is safe to use as a filename component.
/// Allows only alphanumeric characters, `-` and `_` to prevent path traversal.
pub fn is_safe_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// One turn in the conversation (user or assistant).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationTurn {
    pub role: String, // "user" | "assistant" | "system"
    pub content: String,
}

impl ConversationTurn {
    /// Old sessions can still contain the original note or upload envelope.
    /// Leave the persisted conversation intact, but only recall the user's part.
    pub(crate) fn context_text(&self) -> &str {
        if self.role != "user" {
            return &self.content;
        }
        let text = crate::consumer_workflow::user_text(&self.content);
        // Before message_bytes was added, only the first delimiter was reliable.
        if text.starts_with("[Pièce(s) jointe(s) à ce message :") {
            return text
                .split_once("]\n\nMessage : ")
                .and_then(|(_, rest)| rest.split_once("\n\n--- Document(s) joint(s) ---\n"))
                .map_or("", |(request, _)| request);
        }
        let input = crate::api_llm_loop::chat_context::split_input(text, true);
        // A malformed or ambiguous envelope must not turn its source into
        // statements attributed to the user on a later turn.
        if input.source.is_none()
            && [
                "[Pièce(s) jointe(s) à ce message",
                "[Note utilisateur — contexte de discussion]\n",
                "[User note — discussion context]\n",
                "[Rapport Deep Research — contexte de discussion]\n",
                "[Deep Research report — discussion context]\n",
            ]
            .iter()
            .any(|header| text.starts_with(header))
        {
            return "";
        }
        input.request
    }

    fn context_prefix(&self) -> &'static str {
        match self.role.as_str() {
            "user" => "User:\n",
            "assistant" => "Assistant:\n",
            "system" => "[Context]\n",
            _ => "\n",
        }
    }

    fn context_overhead(&self) -> usize {
        // All role labels are ASCII. Include the two trailing newlines.
        self.context_prefix().len() + 2
    }

    fn write_context(&self, out: &mut String, content_chars: usize) {
        out.push_str(self.context_prefix());
        let content = self.context_text();
        if content.len() <= content_chars || content.chars().count() <= content_chars {
            out.push_str(content);
        } else if content_chars > 0 {
            // Preserve the opening subject and any corrections at the end.
            let head = content_chars / 2;
            let tail = content_chars - head - 1;
            out.extend(content.chars().take(head));
            out.push('…');
            if tail > 0 {
                if let Some((start, _)) = content.char_indices().rev().nth(tail - 1) {
                    out.push_str(&content[start..]);
                }
            }
        }
        out.push_str("\n\n");
    }
}

/// Max compactions per session to avoid costly loops (spec observability / Phase 1.5).
pub const MAX_COMPACTIONS_PER_SESSION: u32 = 5;

/// In-memory short-term store: session_id -> last N turns.
/// When persistence_dir is set, all sessions are persisted to JSON; day-* is loaded at startup, others on demand in get_turns.
pub struct ShortTermStore {
    /// session_id -> list of turns (oldest first)
    sessions: RwLock<HashMap<String, Vec<ConversationTurn>>>,
    // Process-local only, separate from transcript, memory indexing and session forks.
    chat_documents: RwLock<VecDeque<(String, Vec<crate::chat_attachments::ChatDocument>)>>,
    /// session_id -> number of compactions already done this session (ceiling to avoid infinite compaction loops).
    compaction_count: RwLock<HashMap<String, u32>>,
    pub max_turns_per_session: usize,
    /// When estimated tokens exceed this ratio of max_context_tokens, compact.
    pub compaction_trigger_ratio: f64,
    /// If set, all sessions are saved to this dir as {session_id}.json; day-* is loaded at startup, others on demand.
    persistence_dir: Option<PathBuf>,
}

impl ShortTermStore {
    pub fn new(max_turns_per_session: usize, compaction_trigger_ratio: f64) -> Self {
        Self {
            sessions: RwLock::new(HashMap::new()),
            chat_documents: RwLock::new(VecDeque::new()),
            compaction_count: RwLock::new(HashMap::new()),
            max_turns_per_session,
            compaction_trigger_ratio,
            persistence_dir: None,
        }
    }

    /// New with optional persistence: when persistence_dir is Some, day-* sessions are persisted to JSON files.
    pub fn with_persistence(
        max_turns_per_session: usize,
        compaction_trigger_ratio: f64,
        persistence_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            sessions: RwLock::new(HashMap::new()),
            chat_documents: RwLock::new(VecDeque::new()),
            compaction_count: RwLock::new(HashMap::new()),
            max_turns_per_session,
            compaction_trigger_ratio,
            persistence_dir,
        }
    }

    pub(crate) async fn chat_documents_for(
        &self, session_id: &str, request: &str,
    ) -> Vec<crate::chat_attachments::ChatDocument> {
        self.chat_documents.read().await.iter().find(|(id, _)| id == session_id)
            .map(|(_, documents)| crate::chat_attachments::relevant(request, documents))
            .unwrap_or_default()
    }

    pub(crate) async fn set_chat_documents(
        &self, session_id: &str, documents: Vec<crate::chat_attachments::ChatDocument>,
    ) {
        if !is_safe_session_id(session_id) { return }
        let mut entries = self.chat_documents.write().await;
        entries.retain(|(id, _)| id != session_id);
        entries.push_back((session_id.to_owned(), documents));
        if entries.len() > crate::chat_attachments::MAX_CACHED_SESSIONS {
            entries.pop_front();
        }
    }

    /// Number of compactions already performed for this session (used to enforce MAX_COMPACTIONS_PER_SESSION).
    pub async fn get_compaction_count(&self, session_id: &str) -> u32 {
        let g = self.compaction_count.read().await;
        *g.get(session_id).unwrap_or(&0)
    }

    /// Increment compaction count for the session after a successful compaction.
    pub async fn increment_compaction_count(&self, session_id: &str) {
        let mut g = self.compaction_count.write().await;
        *g.entry(session_id.to_string()).or_insert(0) += 1;
    }

    /// Reset compaction counter (continuous session mode — avoid forcing a new session).
    pub async fn reset_compaction_count(&self, session_id: &str) {
        let mut g = self.compaction_count.write().await;
        g.insert(session_id.to_string(), 0);
    }

    /// Rough token estimate (chars / 4) — legacy default when provider/model unknown.
    pub fn estimate_tokens(s: &str) -> usize {
        Self::estimate_tokens_calibrated("default", "default", s)
    }

    /// Heuristic chars-per-token by provider/model family (calibrated heuristic; better than chars/4 alone).
    pub fn chars_per_token_hint(provider: &str, model: &str) -> f64 {
        let p = provider.to_ascii_lowercase();
        let m = model.to_ascii_lowercase();
        if p.contains("anthropic") || m.contains("claude") {
            return 3.5;
        }
        if p.contains("google") || m.contains("gemini") {
            return 3.8;
        }
        if p.contains("openai") || m.contains("gpt-4") || m.contains("gpt-5") || m.contains("o1") || m.contains("o3") {
            return 3.9;
        }
        if m.contains("gpt-3.5") {
            return 4.2;
        }
        if p == "ollama" || p.contains("llama") || m.contains("llama") || m.contains("mistral") || m.contains("qwen") {
            return 3.6;
        }
        if p == "akasha_embedded" || p == "akasha_core" {
            return 3.5;
        }
        4.0
    }

    /// Token estimate using [`chars_per_token_hint`](Self::chars_per_token_hint).
    pub fn estimate_tokens_calibrated(provider: &str, model: &str, s: &str) -> usize {
        let c = s.chars().count().max(1) as f64;
        let div = Self::chars_per_token_hint(provider, model).max(1.0);
        (c / div).ceil() as usize
    }

    async fn ensure_loaded(&self, session_id: &str) {
        if self.persistence_dir.is_some() && !self.sessions.read().await.contains_key(session_id) {
            self.load_session_from_disk(session_id).await;
        }
    }

    pub async fn get_turns(&self, session_id: &str) -> Vec<ConversationTurn> {
        self.ensure_loaded(session_id).await;
        let g = self.sessions.read().await;
        g.get(session_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Append a turn and trim if over max_turns_per_session.
    /// When persistence_dir is set, the session is persisted to disk.
    pub async fn append(&self, session_id: &str, role: &str, content: String) {
        // A local answer may be the first operation after restarting the daemon.
        self.ensure_loaded(session_id).await;
        let to_persist = {
            let mut g = self.sessions.write().await;
            let turns = g.entry(session_id.to_string()).or_default();
            turns.push(ConversationTurn {
                role: role.to_string(),
                content,
            });
            if turns.len() > self.max_turns_per_session {
                let excess = turns.len() - self.max_turns_per_session;
                // When a rule leaves the window, keep only its validated tag.
                // Include the additional displaced turn in case it cancels it.
                if self.max_turns_per_session >= 2 && continuity::prefix(&turns[..excess], "").is_some() {
                    let tag = continuity::prefix(&turns[..=excess], "");
                    turns.drain(..=excess);
                    if let Some(tag) = tag {
                        turns.insert(0, ConversationTurn {
                            role: "format".into(),
                            content: format!("Start every answer with {tag}."),
                        });
                    }
                } else {
                    turns.drain(..excess);
                }
            }
            if self.persistence_dir.is_some() {
                turns.clone()
            } else {
                Vec::new()
            }
        };
        if !to_persist.is_empty() {
            if let Some(ref dir) = self.persistence_dir {
                if is_safe_session_id(session_id) {
                    let path = dir.join(format!("{}.json", session_id));
                    if let Ok(json) = serde_json::to_string(&to_persist) {
                        let _ = tokio::fs::create_dir_all(dir).await;
                        let _ = tokio::fs::write(&path, json).await;
                    }
                }
            }
        }
    }

    /// Replace the oldest `count` turns with a single "system" summary turn.
    /// Persists to disk when persistence_dir is set.
    pub async fn replace_oldest_with_summary(&self, session_id: &str, summary: String, count: usize) {
        let to_persist = {
            let mut g = self.sessions.write().await;
            let turns = match g.get_mut(session_id) {
                Some(t) => t,
                None => return,
            };
            // Carry forward only a validated display token. A generated
            // summary is never parsed as a user preference.
            let tag = continuity::prefix(&turns[..count.min(turns.len())], "");
            if count >= turns.len() {
                turns.clear();
                turns.push(ConversationTurn {
                    role: "system".to_string(),
                    content: summary,
                });
            } else {
                turns.drain(0..count);
                turns.insert(
                    0,
                    ConversationTurn {
                        role: "system".to_string(),
                        content: format!("Summary of previous conversation: {}", summary),
                    },
                );
            }
            if let Some(tag) = tag {
                turns.insert(1, ConversationTurn {
                    role: "format".into(),
                    content: format!("Start every answer with {tag}."),
                });
            }
            if self.persistence_dir.is_some() {
                turns.clone()
            } else {
                Vec::new()
            }
        };
        if !to_persist.is_empty() {
            if let Some(ref dir) = self.persistence_dir {
                if is_safe_session_id(session_id) {
                    let path = dir.join(format!("{}.json", session_id));
                    if let Ok(json) = serde_json::to_string(&to_persist) {
                        let _ = tokio::fs::create_dir_all(dir).await;
                        let _ = tokio::fs::write(&path, json).await;
                    }
                }
            }
        }
    }

    /// Total estimated tokens for a list of turns.
    pub fn turns_tokens(turns: &[ConversationTurn]) -> usize {
        turns.iter().map(|t| Self::estimate_tokens(t.context_text())).sum()
    }

    /// Total estimated tokens with provider/model calibration (used for compaction triggers).
    pub fn turns_tokens_calibrated(provider: &str, model: &str, turns: &[ConversationTurn]) -> usize {
        let chars_per_token_hint = Self::chars_per_token_hint(provider, model).max(1.0);
        turns
            .iter()
            .map(|t| ((t.context_text().chars().count().max(1) as f64) / chars_per_token_hint).ceil() as usize)
            .sum()
    }

    /// Build context string from turns for the LLM prompt (oldest first).
    pub fn turns_to_context(turns: &[ConversationTurn]) -> String {
        let mut out = String::new();
        for t in turns {
            t.write_context(&mut out, usize::MAX);
        }
        out
    }

    /// Pack complete exchanges newest first, then render in chronological order.
    /// Only historical turns are passed here. A zero cap retains the uncapped format.
    pub fn turns_to_recent_context(turns: &[ConversationTurn], max_chars: usize) -> String {
        Self::recent_window(turns, max_chars).1
    }

    /// Return the index of the first included turn along with the rendered text.
    fn recent_window(turns: &[ConversationTurn], max_chars: usize) -> (usize, String) {
        // A clipped preview needs one character on either side of the ellipsis.
        const MIN_PREVIEW: usize = 3;
        if max_chars == 0 {
            return (0, Self::turns_to_context(turns));
        }
        let mut start = turns.len();
        let mut remaining = max_chars;
        while start > 0 {
            let end = start;
            let paired = end >= 2
                && turns[end - 1].role == "assistant"
                && turns[end - 2].role == "user";
            let first = end - if paired { 2 } else { 1 };
            let exchange = &turns[first..end];
            let overhead: usize = exchange.iter().map(ConversationTurn::context_overhead).sum();
            let contents: usize = exchange.iter().map(|t| t.context_text().chars().count()).sum();
            if overhead + contents > remaining {
                if end != turns.len() {
                    break;
                }
                // A very long last answer must not displace its user's request.
                let mut out = String::new();
                let budget = remaining.saturating_sub(overhead);
                if paired && budget >= 2 * MIN_PREVIEW {
                    let user_chars = exchange[0].context_text().chars().count();
                    let reply_chars = exchange[1].context_text().chars().count();
                    let user_budget = user_chars.min(budget - reply_chars.min(budget / 2));
                    exchange[0].write_context(&mut out, user_budget);
                    exchange[1].write_context(&mut out, budget - user_budget);
                } else if remaining >= exchange[0].context_overhead() + MIN_PREVIEW {
                    exchange[0].write_context(&mut out, remaining - exchange[0].context_overhead());
                }
                return (first, out);
            }
            start = first;
            remaining -= overhead + contents;
        }
        (start, Self::turns_to_context(&turns[start..]))
    }

    /// Load a session from disk ({session_id}.json). Used on demand in get_turns for any session; day-* can also be loaded at startup via load_day_from_disk.
    pub async fn load_session_from_disk(&self, session_id: &str) {
        if !is_safe_session_id(session_id) {
            return;
        }
        let dir = match &self.persistence_dir {
            Some(d) => d,
            None => return,
        };
        let path = dir.join(format!("{}.json", session_id));
        let Ok(data) = tokio::fs::read_to_string(&path).await else {
            return;
        };
        let turns: Vec<ConversationTurn> = match serde_json::from_str(&data) {
            Ok(t) => t,
            Err(_) => return,
        };
        if turns.is_empty() {
            return;
        }
        let mut g = self.sessions.write().await;
        // A concurrent first append may already have populated this session.
        g.entry(session_id.to_string()).or_insert(turns);
    }

    /// Load a day session from disk (day-YYYY-MM-DD.json). Called at daemon startup to restore today's conversation.
    pub async fn load_day_from_disk(&self, session_id: &str) {
        if !session_id.starts_with("day-") {
            return;
        }
        self.load_session_from_disk(session_id).await;
    }

    /// Read turns for a day session from disk without loading into the store (e.g. to summarize yesterday).
    pub fn read_day_from_disk(session_id: &str, persistence_dir: &std::path::Path) -> Option<Vec<ConversationTurn>> {
        if !session_id.starts_with("day-") || !is_safe_session_id(session_id) {
            return None;
        }
        let path = persistence_dir.join(format!("{}.json", session_id));
        let data = std::fs::read_to_string(&path).ok()?;
        serde_json::from_str(&data).ok()
    }

    /// Remove session from memory, compaction tracking, and delete persisted JSON if any.
    /// Returns `false` if `session_id` is not safe for storage.
    pub async fn delete_session(&self, session_id: &str) -> bool {
        if !is_safe_session_id(session_id) {
            return false;
        }
        {
            let mut g = self.sessions.write().await;
            g.remove(session_id);
        }
        self.chat_documents.write().await.retain(|(id, _)| id != session_id);
        {
            let mut g = self.compaction_count.write().await;
            g.remove(session_id);
        }
        if let Some(ref dir) = self.persistence_dir {
            let path = dir.join(format!("{}.json", session_id));
            let _ = tokio::fs::remove_file(path).await;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{ConversationTurn, ShortTermStore};

    fn turn(role: &str, content: &str) -> ConversationTurn {
        ConversationTurn { role: role.into(), content: content.into() }
    }

    #[tokio::test]
    async fn chat_upload_cache_is_per_session_and_not_transcript_or_disk() {
        use base64::Engine;
        let dir = tempfile::tempdir().unwrap();
        let store = ShortTermStore::with_persistence(10, 0.8, Some(dir.path().into()));
        let parsed = |sentinel| crate::chat_attachments::parse(Some(&serde_json::json!([{
            "name": "reference.txt",
            "mime_type": "text/plain",
            "content_base64": base64::engine::general_purpose::STANDARD.encode(sentinel),
        }]))).unwrap().documents;
        store.set_chat_documents("a", parsed("AMBRE-5728")).await;
        store.set_chat_documents("b", parsed("CITRINE-3924")).await;
        store.append("a", "user", "Lis le document joint.".into()).await;
        let a = crate::chat_attachments::context(&store.chat_documents_for("a", "Quel est le code du document joint ?").await);
        assert!(a.contains("AMBRE-5728"));
        assert!(!a.contains("CITRINE-3924"));
        assert!(store.chat_documents_for("new-thread", "Quel est le code du document joint ?").await.is_empty());
        assert!(!std::fs::read_to_string(dir.path().join("a.json")).unwrap().contains("AMBRE-5728"));
        assert!(ShortTermStore::with_persistence(10, 0.8, Some(dir.path().into()))
            .chat_documents_for("a", "Quel est le code du document joint ?").await.is_empty());
        assert!(store.delete_session("a").await);
        assert!(store.chat_documents_for("a", "Quel est le code du document joint ?").await.is_empty());
        assert!(!store.chat_documents_for("b", "Quel est le code du document joint ?").await.is_empty());
        for i in 0..crate::chat_attachments::MAX_CACHED_SESSIONS {
            store.set_chat_documents(&format!("other-{i}"), parsed("AUTRE-DOC-7843")).await;
        }
        assert!(store.chat_documents_for("b", "Que dit ce document ?").await.is_empty());
        assert!(!crate::chat_attachments::requires_upload("Que dit ce document ?"));
        assert!(crate::chat_attachments::requires_upload("Que dit le document joint ?"));
        assert!(!crate::chat_attachments::requires_upload("Quel temps fait-il ?"));
    }

    #[test]
    fn recent_context_prefers_complete_recent_exchanges_over_an_old_long_message() {
        let turns = [
            turn("user", &"Sujet précédent".repeat(200)),
            turn("assistant", "D’accord."),
            turn("user", "Le micro est-il actif ?"),
            turn("assistant", "Lequel ?"),
            turn("user", "Celui de Sonar, pas la caméra."),
            turn("assistant", "Sonar est actif."),
        ];
        let expected = ShortTermStore::turns_to_context(&turns[2..]);
        let limit = expected.chars().count();
        assert_eq!(ShortTermStore::turns_to_recent_context(&turns, limit), expected);
        assert_eq!(
            ShortTermStore::turns_to_recent_context(&turns, limit - 1),
            ShortTermStore::turns_to_context(&turns[4..]),
        );
    }

    #[test]
    fn recent_context_preserves_both_labels_and_unicode_when_last_exchange_is_oversized() {
        let turns = [
            turn("user", &format!("Début {} fin 🎙", "é".repeat(300))),
            turn("assistant", &format!("Réponse {} été", "œ".repeat(500))),
        ];
        let result = ShortTermStore::turns_to_recent_context(&turns, 80);
        assert_eq!(result.chars().count(), 80);
        assert!(result.starts_with("User:\nDébut "));
        assert!(result.contains("fin 🎙\n\nAssistant:\nRéponse "));
        assert!(result.ends_with(" été\n\n"));
        assert_eq!(result.matches('…').count(), 2);
    }

    #[test]
    fn recent_context_gives_spare_budget_to_the_longer_turn_and_keeps_plain_format() {
        let pair = [turn("user", "Corrige le titre"), turn("assistant", &"x".repeat(400))];
        let result = ShortTermStore::turns_to_recent_context(&pair, 64);
        assert!(result.starts_with("User:\nCorrige le titre\n\nAssistant:\n"));
        assert_eq!(result.chars().count(), 64);
        assert!(ShortTermStore::turns_to_recent_context(&pair, 5).is_empty());
        let summary = [turn("system", "Résumé")];
        for limit in [0, 100] {
            assert_eq!(ShortTermStore::turns_to_recent_context(&summary, limit), "[Context]\nRésumé\n\n");
        }
        assert!(ShortTermStore::turns_to_recent_context(&[], 50).is_empty());
    }
}
