use crate::api_http::json_response;
use akasha_llm::LLMRouter;
#[cfg(any(feature = "embedded", test))]
use akasha_llm::{config::RouteEntry, CompletionRequest, CompletionResponse};
use serde_json::{json, Value};
use std::sync::Arc;
#[cfg(any(feature = "embedded", test))]
use std::{future::Future, time::Duration};
#[cfg(any(feature = "embedded", test))]
use tokio::sync::Semaphore;

pub(crate) const PATH: &str = "/api/router/embedded/first-message";

#[cfg(any(feature = "embedded", test))]
const PROVIDER: &str = "akasha_embedded";
#[cfg(any(feature = "embedded", test))]
const MODEL: &str = "default";
#[cfg(any(feature = "embedded", test))]
const RESPONSE_LIMIT: usize = 4096;
#[cfg(any(feature = "embedded", test))]
const WAIT: Duration = Duration::from_secs(300);
#[cfg(feature = "embedded")]
static SLOT: Semaphore = Semaphore::const_new(1);

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Busy,
    Timeout,
    Unavailable,
    NoEvidence,
    UnmeasuredBackend,
    Worker,
}

#[cfg(any(feature = "embedded", test))]
async fn wait_for_one<T: Send + 'static>(
    slot: &'static Semaphore,
    wait: Duration,
    run: impl Future<Output = T> + Send + 'static,
) -> Result<T, Failure> {
    let permit = slot.try_acquire().map_err(|_| Failure::Busy)?;
    // The blocking embedded worker cannot necessarily be cancelled.
    // Keep the permit until the generation itself ends, not until HTTP times out.
    let worker = tokio::spawn(async move {
        let _permit = permit;
        run.await
    });
    tokio::time::timeout(wait, worker)
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(|_| Failure::Worker)
}

#[cfg(any(feature = "embedded", test))]
async fn complete(router: &LLMRouter) -> Result<CompletionResponse, Failure> {
    let route = RouteEntry {
        provider: PROVIDER.into(),
        model: MODEL.into(),
        config: None,
    };
    let request: CompletionRequest = serde_json::from_value(json!({
        "prompt": "Bonjour ! Réponds par une courte phrase de salutation.",
        "max_tokens": 64,
        "temperature": 0.0,
        "thinking_level": "off"
    }))
    .map_err(|_| Failure::Worker)?;
    // The endpoint accepts no input. This method has no fallback, does not
    // classify the prompt, and never enters the chat/tool or utility loops.
    router
        .complete_for_entry(&request, &route)
        .await
        .map_err(|_| Failure::Unavailable)
}

#[cfg(any(feature = "embedded", test))]
fn evidence(
    response: CompletionResponse,
    backend: Option<&str>,
    loaded: bool,
) -> Result<Value, Failure> {
    // Baguettotron does not yet report its actual prompt/completion tokens.
    // The local model remains usable elsewhere; this probe cannot verify it.
    if backend == Some("baguettotron") {
        return Err(Failure::UnmeasuredBackend);
    }
    let backend = backend
        .filter(|backend| matches!(*backend, "candle" | "llama_cpp"))
        .filter(|_| loaded)
        .ok_or(Failure::NoEvidence)?;
    let tokens = response
        .usage
        .filter(|usage| usage.prompt_tokens > 0 && usage.completion_tokens > 0)
        .ok_or(Failure::NoEvidence)?;
    if response.model_used != MODEL
        || response
            .provider_used
            .as_deref()
            .is_some_and(|provider| provider != PROVIDER)
        || response.text.trim().is_empty()
        || response.text.len() > RESPONSE_LIMIT
    {
        return Err(Failure::NoEvidence);
    }
    Ok(json!({
        "ok": true,
        "reply": response.text,
        "provider": PROVIDER,
        "model": MODEL,
        "backend": backend,
        "fallback": false,
        "prompt_tokens": tokens.prompt_tokens,
        "completion_tokens": tokens.completion_tokens
    }))
}

pub(crate) async fn handle(router: &Arc<LLMRouter>) -> String {
    #[cfg(feature = "embedded")]
    let result = {
        let router = router.clone();
        wait_for_one(&SLOT, WAIT, async move {
            if !router.embedded_status().embedded_available {
                return Err(Failure::Unavailable);
            }
            let response = complete(&router).await?;
            let status = router.embedded_status();
            evidence(response, status.backend.as_deref(), status.embedded_loaded)
        })
        .await
        .and_then(|result| result)
    };
    #[cfg(not(feature = "embedded"))]
    let result: Result<Value, Failure> = {
        let _ = router;
        Err(Failure::Unavailable)
    };

    let (status, error) = match result {
        Ok(proof) => return json_response("200 OK", &proof.to_string()),
        Err(Failure::Busy) => ("409 Conflict", "embedded_busy"),
        Err(Failure::Timeout) => ("504 Gateway Timeout", "embedded_timeout"),
        Err(Failure::Unavailable) => ("503 Service Unavailable", "embedded_unavailable"),
        Err(Failure::UnmeasuredBackend) => ("422 Unprocessable Content", "embedded_backend_unmeasured"),
        Err(Failure::NoEvidence) => ("502 Bad Gateway", "embedded_unverified"),
        Err(Failure::Worker) => ("500 Internal Server Error", "embedded_unverified"),
    };
    json_response(status, &json!({"ok": false, "error": error}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use akasha_llm::{provider::ProviderError, LLMProvider};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn model_response() -> CompletionResponse {
        serde_json::from_value(json!({
            "text":"Bonjour !",
            "model_used":"default",
            "usage": {"prompt_tokens":14,"completion_tokens":3}
        }))
        .unwrap()
    }

    #[test]
    fn only_a_loaded_local_answer_with_real_tokens_is_success() {
        let output = evidence(model_response(), Some("llama_cpp"), true).unwrap();
        assert_eq!(output["reply"], "Bonjour !");
        assert_eq!(output["fallback"], false);
        assert!(output.get("device").is_none());
        assert_eq!(
            evidence(model_response(), Some("baguettotron"), true),
            Err(Failure::UnmeasuredBackend)
        );
        for backend in [None, Some("cuda"), Some("remote")] {
            assert_eq!(
                evidence(model_response(), backend, true),
                Err(Failure::NoEvidence)
            );
        }
        assert_eq!(
            evidence(model_response(), Some("candle"), false),
            Err(Failure::NoEvidence)
        );
        for change in [
            |r: &mut CompletionResponse| r.usage = None,
            |r: &mut CompletionResponse| r.usage.as_mut().unwrap().prompt_tokens = 0,
            |r: &mut CompletionResponse| r.usage.as_mut().unwrap().completion_tokens = 0,
            |r: &mut CompletionResponse| r.text = " ".into(),
            |r: &mut CompletionResponse| r.model_used = "wrong".into(),
            |r: &mut CompletionResponse| r.provider_used = Some("openai".into()),
        ] {
            let mut response = model_response();
            change(&mut response);
            assert_eq!(
                evidence(response, Some("candle"), true),
                Err(Failure::NoEvidence)
            );
        }
    }

    struct TrackingProvider {
        id: &'static str,
        calls: Arc<AtomicUsize>,
        fail: bool,
    }

    #[serenity::async_trait]
    impl LLMProvider for TrackingProvider {
        fn name(&self) -> &str {
            self.id
        }
        fn is_available(&self) -> bool {
            true
        }
        fn is_local(&self) -> bool {
            self.id == PROVIDER
        }
        async fn complete(
            &self,
            request: &CompletionRequest,
            _: Duration,
            model: Option<&str>,
        ) -> Result<CompletionResponse, ProviderError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(self.id, PROVIDER);
            assert_eq!(model, Some(MODEL));
            assert_eq!(request.max_tokens, Some(64));
            assert!(request.tools.is_none());
            assert!(request.conversation.is_none());
            assert!(!request.require_tool);
            if self.fail {
                Err(ProviderError::Unavailable)
            } else {
                Ok(model_response())
            }
        }
    }

    #[tokio::test]
    async fn test_never_uses_utility_or_remote_even_when_local_is_unavailable() {
        let local = Arc::new(AtomicUsize::new(0));
        let remote = Arc::new(AtomicUsize::new(0));
        for fail in [false, true] {
            let mut config = akasha_llm::RoutingConfig::default_config();
            for category in ["utility", "conversation"] {
                config.set_primary_route(
                    category,
                    RouteEntry {
                        provider: "openai".into(),
                        model: "remote".into(),
                        config: None,
                    },
                );
            }
            let mut router = LLMRouter::new(config);
            for (id, calls, fail) in [
                (PROVIDER, local.clone(), fail),
                ("openai", remote.clone(), false),
            ] {
                router.register_provider(Arc::new(TrackingProvider { id, calls, fail }));
            }
            assert_eq!(complete(&router).await.is_ok(), !fail);
        }
        assert_eq!(local.load(Ordering::SeqCst), 2);
        assert_eq!(remote.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn timed_out_worker_keeps_exclusive_slot_until_actual_completion() {
        static TEST_SLOT: Semaphore = Semaphore::const_new(1);
        let (finish, held) = tokio::sync::oneshot::channel::<()>();
        let (started, began) = tokio::sync::oneshot::channel();
        let first = tokio::spawn(wait_for_one(
            &TEST_SLOT,
            Duration::from_millis(100),
            async {
                started.send(()).unwrap();
                let _ = held.await;
            },
        ));
        began.await.unwrap();
        for _ in 0..3 {
            assert_eq!(
                wait_for_one(&TEST_SLOT, WAIT, async { panic!("ran twice") }).await,
                Err(Failure::Busy)
            );
        }
        assert_eq!(first.await.unwrap(), Err(Failure::Timeout));
        assert_eq!(
            wait_for_one(&TEST_SLOT, WAIT, async {}).await,
            Err(Failure::Busy)
        );
        finish.send(()).unwrap();
        drop(
            tokio::time::timeout(Duration::from_secs(2), TEST_SLOT.acquire())
                .await
                .unwrap()
                .unwrap(),
        );
        assert_eq!(wait_for_one(&TEST_SLOT, WAIT, async { 7 }).await, Ok(7));
    }
}
