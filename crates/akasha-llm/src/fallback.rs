//! Fallback engine — try primary then chain, retry policy, log switches.

use crate::config::{prepare_ollama_request, ModelOption, RouteEntry, TaskTypeConfig};
use crate::metrics::MetricsCollector;
use crate::provider::{
    format_fallback_chain_failure, format_provider_error,
    provider_error_is_context_window_exceeded, provider_error_is_tool_incompatible,
    CompletionRequest, CompletionResponse, LLMProvider,
};
use crate::retry::{RetryClass, RetryPolicy};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::warn;

fn looks_like_tool_only_reply(text: &str) -> bool {
    let t = text.trim();
    let normalized = t
        .strip_prefix("- ")
        .unwrap_or(t)
        .trim_start_matches('*')
        .trim_start()
        .to_ascii_lowercase();
    normalized.starts_with("tool:")
        || normalized.starts_with("tool :")
        || normalized.starts_with("tool\t:")
}

pub struct FallbackEngine {
    pub max_retries: u32,
    pub timeout_per_call: Duration,
    pub retry_policy: RetryPolicy,
}

impl Default for FallbackEngine {
    fn default() -> Self {
        Self {
            max_retries: 2,
            timeout_per_call: Duration::from_secs(300),
            retry_policy: RetryPolicy::default(),
        }
    }
}

/// Resolve provider by name to a dyn LLMProvider. Caller passes a registry.
pub type ProviderResolver = Arc<dyn Fn(&str) -> Option<Arc<dyn LLMProvider>> + Send + Sync>;

impl FallbackEngine {
    pub async fn complete(
        &self,
        request: &CompletionRequest,
        task_config: &TaskTypeConfig,
        resolve: &ProviderResolver,
        metrics: &MetricsCollector,
        degraded_only: bool,
        model_options: &HashMap<String, ModelOption>,
    ) -> Result<CompletionResponse, String> {
        self.complete_with_startup(request, task_config, resolve, metrics, degraded_only, model_options, None).await
    }

    pub(crate) async fn complete_with_startup(
        &self,
        request: &CompletionRequest,
        task_config: &TaskTypeConfig,
        resolve: &ProviderResolver,
        metrics: &MetricsCollector,
        degraded_only: bool,
        model_options: &HashMap<String, ModelOption>,
        startup: Option<(&str, Duration)>,
    ) -> Result<CompletionResponse, String> {
        let mut chain: Vec<&RouteEntry> = vec![];
        if let Some(ref p) = task_config.primary {
            chain.push(p);
        }
        chain.extend(task_config.fallback.iter());

        let mut last_error: Option<String> = None;
        for (i, entry) in chain.iter().enumerate() {
            if degraded_only && !self.is_local_provider(entry.provider.as_str(), resolve) {
                continue;
            }
            let provider = match resolve(entry.provider.as_str()) {
                Some(p) => p,
                None => {
                    warn!(provider = %entry.provider, "Provider not found, skip");
                    last_error = Some(format!("{}: provider not registered", entry.provider));
                    continue;
                }
            };
            let mut disable_thinking_after_empty = false;
            // Do not call provider.is_available() here: OllamaProvider uses blocking reqwest
            // which would block the async runtime and cause "response ended prematurely".
            // Zero disables retries; it must not suppress the initial provider call.
            for attempt in 0..self.max_retries.max(1) {
                let start = Instant::now();
                // Clone request and apply model-specific config from routing entry.
                let mut request_with_config = request.clone();
                prepare_ollama_request(entry, &mut request_with_config, model_options);
                if disable_thinking_after_empty {
                    request_with_config.thinking_level = Some("off".to_string());
                }
                let allowance = startup
                    .filter(|(model, _)| i == 0 && attempt == 0 && entry.provider == "ollama" && entry.model == *model)
                    .map(|(_, duration)| duration)
                    .unwrap_or_default();
                match provider
                    .complete(
                        &request_with_config,
                        self.timeout_per_call.saturating_add(allowance),
                        Some(&entry.model),
                    )
                    .await
                {
                    Ok(resp) => {
                        // Treat empty/whitespace-only responses as failure so we can retry/fallback.
                        // This happens in practice when a model is still loading or returns an empty completion.
                        if resp.text.trim().is_empty() {
                            let had_thinking = resp
                                .thinking
                                .as_ref()
                                .map(|t| !t.trim().is_empty())
                                .unwrap_or(false);
                            let thinking_was_on = request_with_config
                                .thinking_level
                                .as_deref()
                                .map(|s| !s.eq_ignore_ascii_case("off"))
                                .unwrap_or(false);

                            metrics.record_failure(entry.provider.as_str(), &entry.model);
                            if i > 0 {
                                metrics.record_fallback_triggered(
                                    entry.provider.as_str(),
                                    &entry.model,
                                );
                            }
                            warn!(
                                provider = %entry.provider,
                                model = %entry.model,
                                attempt = attempt + 1,
                                "Provider returned empty text"
                            );
                            last_error = Some(format!("{}: empty response", entry.provider));

                            // Some reasoning-capable models may emit long `thinking` but empty final text.
                            // Retry once with thinking disabled before moving to next provider.
                            if had_thinking && thinking_was_on {
                                disable_thinking_after_empty = true;
                                warn!(
                                    provider = %entry.provider,
                                    model = %entry.model,
                                    attempt = attempt + 1,
                                    "Empty response with non-empty thinking; retrying with thinking disabled"
                                );
                            }

                            if attempt + 1 < self.max_retries {
                                tokio::time::sleep(self.retry_policy.delay_for_attempt(attempt))
                                    .await;
                                continue;
                            }
                            // Give next provider in chain a chance.
                            break;
                        }

                        // Log detailed response metadata for performance analysis and debugging
                        {
                            let max_tokens_used = request_with_config.max_tokens;
                            let thinking_len = resp.thinking.as_ref().map(|t| t.len()).unwrap_or(0);
                            let text_len = resp.text.len();
                            let is_truncated = resp.done_reason.as_deref() == Some("length");
                            let eval_count = resp.eval_count.unwrap_or(0);
                            let task_type_label = request_with_config
                                .preferred_task_type
                                .as_deref()
                                .filter(|s| !s.is_empty())
                                .unwrap_or("(classifier)");
                            let is_system_task = request_with_config
                                .preferred_task_type
                                .as_deref()
                                .map(|s| s.eq_ignore_ascii_case("system"))
                                .unwrap_or(false);

                            if is_truncated {
                                tracing::warn!(
                                    provider = %entry.provider,
                                    model = %entry.model,
                                    task_type = task_type_label,
                                    max_tokens = ?max_tokens_used,
                                    done_reason = %resp.done_reason.as_deref().unwrap_or("N/A"),
                                    text_length = text_len,
                                    thinking_length = thinking_len,
                                    eval_count = eval_count,
                                    "Model response truncated due to max_tokens limit; response may be incomplete"
                                );
                            } else if text_len < 50 {
                                if is_system_task {
                                    tracing::debug!(
                                        provider = %entry.provider,
                                        model = %entry.model,
                                        task_type = task_type_label,
                                        max_tokens = ?max_tokens_used,
                                        done_reason = %resp.done_reason.as_deref().unwrap_or("stop"),
                                        text_length = text_len,
                                        thinking_length = thinking_len,
                                        eval_count = eval_count,
                                        "Brief LLM output for task_type=system (memory/fact extraction etc.); this is not the user-facing streamed reply"
                                    );
                                } else if looks_like_tool_only_reply(&resp.text) {
                                    tracing::debug!(
                                        provider = %entry.provider,
                                        model = %entry.model,
                                        task_type = task_type_label,
                                        max_tokens = ?max_tokens_used,
                                        done_reason = %resp.done_reason.as_deref().unwrap_or("stop"),
                                        text_length = text_len,
                                        thinking_length = thinking_len,
                                        eval_count = eval_count,
                                        "Brief LLM output is tool-only; short-response warning suppressed"
                                    );
                                } else {
                                    tracing::warn!(
                                        provider = %entry.provider,
                                        model = %entry.model,
                                        task_type = task_type_label,
                                        max_tokens = ?max_tokens_used,
                                        done_reason = %resp.done_reason.as_deref().unwrap_or("stop"),
                                        text_length = text_len,
                                        thinking_length = thinking_len,
                                        eval_count = eval_count,
                                        "Short response from model for this task_type (may indicate issues)"
                                    );
                                }
                            } else {
                                tracing::debug!(
                                    provider = %entry.provider,
                                    model = %entry.model,
                                    task_type = task_type_label,
                                    max_tokens = ?max_tokens_used,
                                    done_reason = %resp.done_reason.as_deref().unwrap_or("stop"),
                                    text_length = text_len,
                                    thinking_length = thinking_len,
                                    eval_count = eval_count,
                                    "Model response completed successfully"
                                );
                            }
                        }

                        let latency_ms = start.elapsed().as_millis() as u64;
                        let tokens = resp
                            .usage
                            .as_ref()
                            .map(|u| u.prompt_tokens + u.completion_tokens)
                            .unwrap_or(0);
                        let cost = provider.get_cost(resp.usage.as_ref().unwrap_or(
                            &crate::provider::TokenUsage {
                                prompt_tokens: 0,
                                completion_tokens: 0,
                            },
                        ));
                        if i > 0 {
                            metrics.record_success_with_fallback(
                                entry.provider.as_str(),
                                &entry.model,
                                latency_ms,
                                tokens,
                                cost,
                                true,
                                true,
                            );
                        } else {
                            metrics.record_success(
                                entry.provider.as_str(),
                                &entry.model,
                                latency_ms,
                                tokens,
                                cost,
                            );
                        }
                        let mut out = resp;
                        out.provider_used = Some(entry.provider.clone());
                        out.cost_usd = Some(cost);
                        return Ok(out);
                    }
                    Err(e) => {
                        if matches!(e,crate::provider::ProviderError::ConsentRequired(_)) {
                            // Authorization is user state, not provider health.
                        } else if i > 0 {
                            metrics.record_failure_with_fallback(
                                entry.provider.as_str(),
                                &entry.model,
                                true,
                            );
                        } else {
                            metrics.record_failure(entry.provider.as_str(), &entry.model);
                        }
                        last_error = Some(format_provider_error(entry.provider.as_str(), &e));
                        let retry = matches!(
                            RetryPolicy::classify_provider_error(&e),
                            RetryClass::Transient | RetryClass::RateLimited
                        );
                        if retry && attempt + 1 < self.max_retries {
                            tokio::time::sleep(self.retry_policy.delay_for_attempt(attempt)).await;
                            continue;
                        }
                        warn!(
                            provider = %entry.provider,
                            model = %entry.model,
                            attempt = attempt + 1,
                            max_retries = self.max_retries,
                            timeout_per_call_secs = self.timeout_per_call.as_secs(),
                            error = %e,
                            "Attempt failed, try next in chain"
                        );
                        if provider_error_is_tool_incompatible(&e) {
                            break;
                        }
                        if provider_error_is_context_window_exceeded(&e) {
                            warn!(
                                provider = %entry.provider,
                                model = %entry.model,
                                error = %e,
                                "Prompt exceeds this provider's context window; trying next provider in chain (may have larger context)"
                            );
                            break; // exit retry loop for this provider; let the chain continue
                        }
                    }
                }
            }
        }
        Err(format_fallback_chain_failure(last_error.as_deref()))
    }

    fn is_local_provider(&self, name: &str, resolve: &ProviderResolver) -> bool {
        resolve(name).map(|p| p.is_local()).unwrap_or(false)
    }
}
