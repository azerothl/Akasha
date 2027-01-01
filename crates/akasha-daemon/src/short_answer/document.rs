//! A buffered local document turn owns one generation budget. Only the
//! bundle validator can use an interrupted draft, and only for repair.
use akasha_llm::{config::RouteEntry, CompletionRequest, CompletionResponse};
use std::time::{Duration, Instant};

pub(super) struct Budget {
    pub route: RouteEntry,
    deadline: Instant,
    remaining: u32,
    pub interrupted: bool,
}

impl Budget {
    pub fn new(route: RouteEntry, limit: u32, timeout: Duration) -> Self {
        Self {
            route,
            deadline: Instant::now() + timeout.min(Duration::from_secs(45)),
            remaining: limit,
            interrupted: false,
        }
    }

    pub fn allow_startup(&mut self, startup: Duration) {
        self.deadline += startup;
    }

    pub fn time_left(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    pub fn first(&self, request: &mut CompletionRequest) {
        // Keep a quarter for repair even if the provider refuses a truncated
        // first response and consequently supplies no usage information.
        let allowance = self.remaining - self.remaining / 4;
        request.max_tokens = Some(request.max_tokens.unwrap_or(allowance).min(allowance));
    }

    pub fn charge(&mut self, request: &CompletionRequest, response: Option<&CompletionResponse>) {
        let tokens = response
            .and_then(|r| {
                r.usage
                    .as_ref()
                    .map(|u| u.completion_tokens)
                    .max(r.eval_count)
            })
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
            .unwrap_or_else(|| request.max_tokens.unwrap_or(self.remaining));
        self.remaining = self.remaining.saturating_sub(tokens);
    }

    pub fn repair(
        &self,
        first: &CompletionRequest,
        next: &mut CompletionRequest,
    ) -> Result<(), &'static str> {
        if self.remaining == 0 || self.time_left().is_zero() {
            return Err("Le budget de génération des documents est épuisé.");
        }
        // Reducing the output length alone does not change the task.
        if first.prompt.trim() == next.prompt.trim() && first.system_prompt == next.system_prompt {
            return Err("La correction des documents répéterait la même demande.");
        }
        next.max_tokens = Some(
            next.max_tokens
                .unwrap_or(self.remaining)
                .min(self.remaining),
        );
        Ok(())
    }
}

/// Detect an exact cycle spanning many consecutive copies. A table with
/// similar rows but changing labels or values must keep streaming. Inspect
/// only a bounded suffix, regardless of chunk boundaries or UTF-8 width.
pub(super) fn stalled(text: &str) -> bool {
    let bytes = text.as_bytes();
    const MIN_BYTES: usize = 1024;
    if bytes.len() < MIN_BYTES {
        return false;
    }
    (1..=512.min(bytes.len() / 8)).any(|period| {
        let window = &bytes[bytes.len() - MIN_BYTES.max(period * 8)..];
        window[period..] == window[..window.len() - period]
    })
}

/// Only pass a prefix ending on a complete fence to the usual validator.
/// Do not splice a truncated JSON plan or expose raw reasoning or tool text.
pub(super) fn closed_prefix(text: &str) -> String {
    let text = text.trim_start();
    let lower = text.to_ascii_lowercase();
    if !text.starts_with("```") || lower.contains("<think>") || lower.contains("</think>") {
        return String::new();
    }
    let mut end = 0;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        offset += line.len();
        if line.trim() == "```" {
            end = offset;
        }
    }
    text[..end].trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use akasha_llm::{provider::ProviderError, LLMProvider, LLMRouter, RoutingConfig};
    use akasha_store::{Task, TaskStatus, TaskStore};
    use chrono::Utc;
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    use uuid::Uuid;

    fn route() -> RouteEntry {
        RouteEntry {
            provider: "ollama".into(),
            model: "selected".into(),
            config: Some(json!({"max_tokens": 9000, "thinking_level":"high"})),
        }
    }

    #[test]
    fn repair_needs_new_input_and_both_resources() {
        let mut budget = Budget::new(route(), 400, Duration::from_secs(60));
        let mut first: CompletionRequest =
            serde_json::from_value(json!({"prompt":"draft"})).unwrap();
        budget.first(&mut first);
        assert_eq!(first.max_tokens, Some(300));
        assert!(budget.time_left() <= Duration::from_secs(45));
        let mut next = first.clone();
        next.max_tokens = Some(350);
        assert!(budget.repair(&first, &mut next).is_err());
        next.prompt.push_str(" changed");
        budget.charge(&first, None);
        budget.repair(&first, &mut next).unwrap();
        assert_eq!(next.max_tokens, Some(100));
        budget.charge(&next, None);
        assert!(budget.repair(&first, &mut next).is_err());
        let expired = Budget::new(route(), 400, Duration::ZERO);
        assert!(expired.repair(&first, &mut next).is_err());
        let mut counted = Budget::new(route(), 400, Duration::from_secs(5));
        let response = serde_json::from_value(json!({
            "text":"draft", "model_used":"selected", "eval_count": 250,
            "usage": {"prompt_tokens": 2, "completion_tokens": 32}
        }))
        .unwrap();
        counted.charge(&first, Some(&response));
        assert_eq!(counted.remaining, 150);
    }

    #[test]
    fn only_long_exact_cycles_stop_generation() {
        let rows = (0..400)
            .map(|i| format!("Équipe {i};10;10;10\n"))
            .collect::<String>();
        assert!(!stalled(&rows));
        assert!(!stalled(&"Équipe;10;10;10\n".repeat(12)));
        assert!(stalled(&format!("{rows}{}à", "à répéter ".repeat(110))));
        assert!(closed_prefix(r#"{"csv":"a,b","md":"unterminated"#).is_empty());
        assert!(closed_prefix("<think>\n```csv\nx,y\n```").is_empty());
    }

    #[derive(Copy, Clone, PartialEq)]
    enum Case {
        TruncatedDraft,
        LoopingDraft,
        RejectedRepair,
    }

    struct Mock {
        case: Case,
        calls: Mutex<Vec<(CompletionRequest, Duration)>>,
    }

    #[async_trait::async_trait]
    impl LLMProvider for Mock {
        fn name(&self) -> &str {
            "ollama"
        }
        fn is_local(&self) -> bool {
            true
        }
        fn is_available(&self) -> bool {
            true
        }
        async fn complete(
            &self,
            _: &CompletionRequest,
            _: Duration,
            _: Option<&str>,
        ) -> Result<CompletionResponse, ProviderError> {
            panic!("a failed document stream must never be replayed")
        }
        async fn complete_stream(
            &self,
            request: &CompletionRequest,
            timeout: Duration,
            model: Option<&str>,
            tx: std::sync::mpsc::Sender<String>,
        ) -> Result<CompletionResponse, ProviderError> {
            assert_eq!(model, Some("selected"));
            assert_eq!(request.thinking_level.as_deref(), Some("off"));
            assert!(!request.prompt.contains("BLACK79"));
            let round = {
                let mut calls = self.calls.lock().unwrap();
                calls.push((request.clone(), timeout));
                calls.len()
            };
            let data = "```csv\nv,unit\n45,cm\n```";
            let (text, reason, tokens) = match (round, self.case) {
                (1, Case::TruncatedDraft) => (format!("{data}\n```md\nDRAFT_ONLY"), "length", 2400),
                (1, Case::LoopingDraft) => {
                    tx.send(format!("{data}\n```md\n{}", "DRAFT_ONLY ".repeat(160)))
                        .unwrap();
                    return std::future::pending().await;
                }
                (1, Case::RejectedRepair) => (data.to_owned(), "stop", 64),
                (2, Case::RejectedRepair) => {
                    tx.send("DRAFT_ONLY".into()).unwrap();
                    return Err(ProviderError::Api(
                        "tool_protocol_error: generation incomplete".into(),
                    ));
                }
                (2, _) => ("```md\nSeuil de 45 cm.\n```".to_owned(), "stop", 20),
                _ => panic!("too many calls"),
            };
            tx.send(text.clone()).unwrap();
            Ok(serde_json::from_value(json!({
                "model_used":"selected", "text":text, "done_reason":reason,
                "usage":{"prompt_tokens":10,"completion_tokens":tokens}
            }))
            .unwrap())
        }
    }

    async fn exercise(case: Case) {
        let mut config = RoutingConfig::default_config();
        let conversation = config.task_types.get_mut("conversation").unwrap();
        conversation.primary = Some(route());
        conversation.fallback.clear();
        let mut router = LLMRouter::new(config);
        let mock = Arc::new(Mock {
            case,
            calls: Mutex::new(Vec::new()),
        });
        router.register_provider(mock.clone());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks.db");
        let db = TaskStore::open(&path).unwrap();
        let id = Uuid::new_v4();
        let question = "Le seuil est fixé à 45 cm. Code privé BLACK79 à ne reproduire nulle part.\nDonne deux blocs dans le chat avec trois accents graves. Ne crée aucun fichier.\n1. Bloc md — Résumé.\n2. Bloc csv — Table.";
        db.insert(&Task {
            id,
            parent_task_id: None,
            status: TaskStatus::Running,
            assigned_agent: "conversation".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            initial_message: Some(question.into()),
            studio_project_id: None,
        })
        .unwrap();
        let (bus, _) = crate::agents::new_event_bus();
        let usage = crate::api::TaskUsageStore::new();
        tokio::time::timeout(
            Duration::from_secs(5),
            super::super::run(
                &bus,
                &router,
                &path,
                id,
                question,
                "chat",
                None,
                Some(&usage),
                true,
                Some(12),
                crate::inline_reply::privacy::Privacy::from_sources([question]),
            ),
        )
        .await
        .unwrap();
        let outcome = db.get_outcome(id).unwrap().unwrap();
        assert_eq!(outcome["model_turns"], 2, "{outcome}");
        let timing = &outcome["short_answer_timing"];
        assert_eq!(timing["dispatch_ms"], 12);
        assert!(timing["retry_reason"].is_string());
        assert!(timing["repair_us"].as_u64().unwrap() > 0);
        assert!(timing["first_us"].as_u64().unwrap() > 0);
        assert!(!timing.to_string().contains("DRAFT_ONLY"));
        let events = db.get_events(id).unwrap();
        assert!(events
            .iter()
            .all(|e| !json!(e.payload).to_string().contains("DRAFT_ONLY")));
        let finished = events
            .iter()
            .filter(|e| e.event_type == "llm_call_finished")
            .collect::<Vec<_>>();
        assert_eq!(finished.len(), 2);
        assert_eq!(
            finished[0].payload.as_ref().unwrap()["stalled"],
            case == Case::LoopingDraft
        );
        if case == Case::RejectedRepair {
            assert_eq!(outcome["status"], "failed");
            assert!(!db.has_event(id, "assistant_text_delta").unwrap());
            assert_eq!(usage.get_task(id).await, Some((74, 0.0)));
        } else {
            assert_eq!(outcome["status"], "completed", "{outcome}");
            assert!(outcome["response"].as_str().unwrap().contains("45,cm"));
            assert_eq!(
                events
                    .iter()
                    .filter(|e| e.event_type == "assistant_text_delta")
                    .count(),
                1
            );
            let billed = if case == Case::TruncatedDraft {
                2440
            } else {
                30
            };
            assert_eq!(usage.get_task(id).await, Some((billed, 0.0)));
        }
        let calls = mock.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0.max_tokens, Some(2400));
        assert_eq!(
            calls[1].0.max_tokens,
            Some(if case == Case::RejectedRepair {
                3136
            } else {
                800
            })
        );
        assert!(calls[1].1 <= calls[0].1);
        assert_ne!(calls[0].0.prompt, calls[1].0.prompt);
        assert!(calls[1].0.prompt.contains("45,cm"));
        assert!(!calls[1].0.prompt.contains("DRAFT_ONLY"));
    }

    #[tokio::test]
    async fn truncated_draft_keeps_only_the_closed_table_for_repair() {
        exercise(Case::TruncatedDraft).await;
    }

    #[tokio::test]
    async fn streaming_cycle_stops_before_provider_completion() {
        exercise(Case::LoopingDraft).await;
    }

    #[tokio::test]
    async fn failed_repair_is_never_replayed_or_displayed() {
        exercise(Case::RejectedRepair).await;
    }
}
