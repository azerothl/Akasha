use crate::provider::ProviderError;
use crate::{CompletionRequest, CompletionResponse, LLMProvider};
use std::{sync::Arc, time::Duration};

pub(crate) struct Guard {
    pub inner: Arc<dyn LLMProvider>,
}
enum Dispatch {
    Complete,
    Stream(std::sync::mpsc::Sender<String>),
    PrivateDraft,
}
impl Guard {
    fn endpoint(&self) -> Option<String> {
        self.inner.endpoint().map(str::to_owned)
    }
    fn local(&self) -> bool {
        if !self.inner.is_local() {
            return false;
        }
        if let Some(url) = self.endpoint() {
            return akasha_core::privacy::loopback_url(&url);
        }
        self.inner.is_local()
    }
    fn check(&self) -> Result<(), ProviderError> {
        if self.local() {
            return Ok(());
        }
        let endpoint = self.endpoint().ok_or_else(|| {
            ProviderError::ConsentRequired(
                "remote_consent_required: le service n’expose pas son destinataire effectif".into(),
            )
        })?;
        let recipient = format!(
            "model:{}:{}",
            self.inner.name(),
            akasha_core::privacy::endpoint_identity(&endpoint)
        );
        // Conservatively cover all context assembled by the runtime. A narrow
        // grant is never silently expanded by history, retrieval or tool results.
        akasha_core::privacy::check(
            &recipient,
            &["message", "history", "memory", "documents", "tool_results"],
        )
        .map_err(ProviderError::ConsentRequired)
    }

    // The router has already selected this exact endpoint, model, quota and
    // cost policy. Summaries must use that same transport, never invoke tools
    // or stream to the user, and re-check consent on each network call.
    async fn dispatch(
        &self,
        request: &CompletionRequest,
        timeout: Duration,
        model: Option<&str>,
        mode: Dispatch,
    ) -> Result<CompletionResponse, ProviderError> {
        self.check()?;
        let started = std::time::Instant::now();
        let counts = std::sync::Mutex::new((0_u64, 0_u64));
        let prepared;
        // Ollama has its own metadata discovery, hardware budget and reducer.
        // Unspecified remote limits must not inherit a local default.
        let final_request = if request.num_ctx.is_some() && !self.local()
            && self.inner.name() != "ollama"
            && request.image_data_urls.as_ref().is_none_or(Vec::is_empty)
        {
            prepared = crate::context_compaction::prepare(request, timeout, |part, remaining| {
                let counts = &counts;
                async move {
                    self.check()?;
                    let result = self.inner.complete(&part, remaining, model).await?;
                    if let Some(usage) = &result.usage {
                        let mut n = counts.lock().unwrap_or_else(|e| e.into_inner());
                        n.0 = n.0.saturating_add(usage.prompt_tokens);
                        n.1 = n.1.saturating_add(usage.completion_tokens);
                    }
                    Ok(result)
                }
            }).await?;
            self.check()?;
            &prepared
        } else {
            request
        };
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(ProviderError::Timeout);
        }
        let mut response = match mode {
            Dispatch::Stream(tx) => self.inner.complete_stream(final_request, remaining, model, tx).await?,
            Dispatch::Complete => self.inner.complete(final_request, remaining, model).await?,
            Dispatch::PrivateDraft => self.inner.complete_private_draft(final_request, remaining, model).await?,
        };
        let (input, output) = counts.into_inner().unwrap_or_else(|e| e.into_inner());
        if input > 0 || output > 0 {
            let usage = response.usage.get_or_insert(crate::provider::TokenUsage {
                prompt_tokens: 0, completion_tokens: 0,
            });
            usage.prompt_tokens = usage.prompt_tokens.saturating_add(input);
            usage.completion_tokens = usage.completion_tokens.saturating_add(output);
        }
        Ok(response)
    }
}
#[async_trait::async_trait]
impl LLMProvider for Guard {
    fn endpoint(&self) -> Option<&str> {
        self.inner.endpoint()
    }
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn is_local(&self) -> bool {
        self.local()
    }
    fn is_available(&self) -> bool {
        self.check().is_ok() && self.inner.is_available()
    }
    fn supports_streaming(&self) -> bool {
        self.inner.supports_streaming()
    }
    fn get_cost(&self, usage: &crate::provider::TokenUsage) -> f64 {
        self.inner.get_cost(usage)
    }
    async fn complete(
        &self,
        request: &CompletionRequest,
        timeout: Duration,
        model: Option<&str>,
    ) -> Result<CompletionResponse, ProviderError> {
        self.dispatch(request, timeout, model, Dispatch::Complete).await
    }
    async fn complete_stream(
        &self,
        request: &CompletionRequest,
        timeout: Duration,
        model: Option<&str>,
        tx: std::sync::mpsc::Sender<String>,
    ) -> Result<CompletionResponse, ProviderError> {
        self.dispatch(request, timeout, model, Dispatch::Stream(tx)).await
    }
    async fn complete_private_draft(
        &self,
        request: &CompletionRequest,
        timeout: Duration,
        model: Option<&str>,
    ) -> Result<CompletionResponse, ProviderError> {
        self.dispatch(request, timeout, model, Dispatch::PrivateDraft).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Recording {
        calls: Arc<AtomicUsize>,
    }
    #[async_trait::async_trait]
    impl LLMProvider for Recording {
        fn name(&self) -> &str {
            "remote-test"
        }
        fn endpoint(&self) -> Option<&str> {
            Some("https://service.example/v1")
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
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(serde_json::from_value(
                serde_json::json!({"text":"actual result","model_used":"test"}),
            )
            .unwrap())
        }
    }
    #[tokio::test]
    async fn remote_reduction_rechecks_permission_and_streams_only_the_final_reply() {
        let dir = tempfile::tempdir().unwrap();
        let scope = akasha_core::privacy::Scope {
            data_dir: dir.path().into(),
            id: "task:reduction".into(),
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let guard = Guard { inner: Arc::new(Recording { calls: calls.clone() }) };
        let mut request: CompletionRequest = serde_json::from_value(
            serde_json::json!({"prompt":"question", "num_ctx":8192, "max_tokens":1024})
        ).unwrap();
        request.conversation = Some(vec![crate::ConversationMessage::context_data("Source. ".repeat(6000))]);
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(akasha_core::privacy::scoped(scope.clone(),
            guard.complete_stream(&request, Duration::from_secs(3), None, tx)
        ).await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(rx.try_recv().is_err());
        akasha_core::privacy::update(dir.path(), |state| {
            state.grants.push(akasha_core::privacy::Grant {
                scope: scope.id.clone(),
                recipient: "model:remote-test:https://service.example/v1".into(),
                data_classes: vec!["message", "history", "memory", "documents", "tool_results"]
                    .into_iter().map(str::to_owned).collect(),
                created_at: chrono::Utc::now().to_rfc3339(),
                expires_at: (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
                revoked: false,
            });
            Ok(())
        }).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        akasha_core::privacy::scoped(scope,
            guard.complete_stream(&request, Duration::from_secs(3), None, tx)
        ).await.unwrap();
        assert!(calls.load(Ordering::SeqCst) >= 3);
        assert_eq!(rx.into_iter().collect::<Vec<_>>(), ["actual result"]);
    }

    #[tokio::test]
    async fn transport_is_never_called_without_scoped_consent() {
        let dir = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let guard = Guard {
            inner: Arc::new(Recording {
                calls: calls.clone(),
            }),
        };
        let request = serde_json::from_value(serde_json::json!({"prompt":"private"})).unwrap();
        assert!(guard
            .complete(&request, Duration::from_secs(1), None)
            .await
            .is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let scope = akasha_core::privacy::Scope {
            data_dir: dir.path().into(),
            id: "task:test".into(),
        };
        akasha_core::privacy::update(dir.path(), |state| {
            state.grants.push(akasha_core::privacy::Grant {
                scope: scope.id.clone(),
                recipient: "model:remote-test:https://service.example/v1".into(),
                data_classes: vec!["message", "history", "memory", "documents", "tool_results"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                created_at: chrono::Utc::now().to_rfc3339(),
                expires_at: (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
                revoked: false,
            });
            Ok(())
        })
        .unwrap();
        assert!(akasha_core::privacy::scoped(
            scope.clone(),
            guard.complete(&request, Duration::from_secs(1), None)
        )
        .await
        .is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        akasha_core::privacy::update(dir.path(), |state| {
            state.grants[0].recipient = "model:remote-test:https://different.example/v1".into();
            Ok(())
        })
        .unwrap();
        assert!(akasha_core::privacy::scoped(
            scope.clone(),
            guard.complete(&request, Duration::from_secs(1), None)
        )
        .await
        .is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        akasha_core::privacy::update(dir.path(), |state| {
            state.grants[0].revoked = true;
            Ok(())
        })
        .unwrap();
        assert!(akasha_core::privacy::scoped(
            scope,
            guard.complete(&request, Duration::from_secs(1), None)
        )
        .await
        .is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
