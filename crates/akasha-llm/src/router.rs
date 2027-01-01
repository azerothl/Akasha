//! LLM Router — classifier + config + fallback engine + provider registry.

use crate::classifier::classify_task_type;
use crate::config::{configured_ollama_num_ctx, prepare_ollama_request, RoutingConfig, TaskTypeConfig};
use crate::fallback::{FallbackEngine, ProviderResolver};
use crate::metrics::{MetricsCollector, MetricsPersistence};
use crate::provider::{
    provider_error_is_context_window_exceeded, provider_error_is_tool_incompatible,
    CompletionRequest, CompletionResponse, LLMProvider,
};
use crate::retry::RetryPolicy;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use tracing::{info, warn, Instrument};

fn is_custom_route(config: &TaskTypeConfig) -> bool {
    config
        .primary
        .as_ref()
        .map(|p| p.provider != "akasha_embedded" && p.provider != "akasha_core")
        .unwrap_or(false)
}

/// Agent type -> (primary task_type, fallback task_types for routing when primary has no custom route).
/// Plan: Architecture agents et pipeline — Phase 2 (new roles).
fn agent_task_type_and_fallbacks(agent: &str) -> (&'static str, &'static [&'static str]) {
    match agent {
        "financial" => ("financial", &["data_analysis", "conversation"][..]),
        "documentalist" => ("documentalist", &["conversation"][..]),
        "project_manager" => ("project_manager", &["conversation"][..]),
        "technical_writer" => (
            "technical_writer",
            &["creative_writing", "conversation"][..],
        ),
        "research" => ("research", &["scientific_analysis", "conversation"][..]),
        "security_audit" => (
            "security_audit",
            &["code_generation", "system_diagnostic", "conversation"][..],
        ),
        "creative" => ("creative", &["creative_writing", "conversation"][..]),
        "code" | "studio_scaffold" | "studio_fullstack" | "studio_frontend" | "studio_backend"
        | "studio_architect" | "studio_integration" | "studio_qa"
        | "studio_project_manager" => ("code_generation", &["conversation"][..]),
        "search" => ("conversation", &[]),
        "conversation" => ("conversation", &[]),
        "analyst" => ("conversation", &["creative_writing"][..]),
        "architect" => (
            "code_generation",
            &["system_diagnostic", "conversation"][..],
        ),
        "frontend" | "backend" | "integration" => ("code_generation", &["conversation"][..]),
        "database" => ("data_analysis", &["code_generation", "conversation"][..]),
        "qa" => (
            "system_diagnostic",
            &["code_generation", "conversation"][..],
        ),
        "system" => ("system_diagnostic", &["conversation"][..]),
        "image_generation" => (
            "image_generation",
            &["creative_writing", "conversation"][..],
        ),
        _ => ("conversation", &[]),
    }
}

fn resolve_task_type_for_agent_impl(assigned_agent: &str, config: &RoutingConfig) -> String {
    let (primary, fallbacks) = agent_task_type_and_fallbacks(assigned_agent);
    resolve_task_type_with_fallback_chain(primary, fallbacks, config)
}

/// Fallback chain for explicit `preferred_task_type` (API routes, compare synthesis, etc.).
fn preferred_task_type_fallbacks(task_type: &str) -> &'static [&'static str] {
    match task_type {
        "research" => &["scientific_analysis", "conversation"],
        _ => &[],
    }
}

fn resolve_task_type_with_fallback_chain(
    primary: &str,
    fallbacks: &[&str],
    config: &RoutingConfig,
) -> String {
    if let Some(route) = config.get_route(primary) {
        if is_custom_route(route) {
            return primary.to_string();
        }
    }
    for &fallback in fallbacks {
        if let Some(route) = config.get_route(fallback) {
            if is_custom_route(route) {
                if fallback != primary {
                    info!(
                        requested_task_type = primary,
                        resolved_task_type = fallback,
                        "Router task_type fallback"
                    );
                }
                return fallback.to_string();
            }
        }
    }
    primary.to_string()
}

fn resolve_preferred_task_type(preferred: &str, config: &RoutingConfig) -> String {
    let fallbacks = preferred_task_type_fallbacks(preferred);
    resolve_task_type_with_fallback_chain(preferred, fallbacks, config)
}

fn route_context(entry: &crate::config::RouteEntry) -> Option<u32> {
    let value = match entry.config.as_ref()? {
        serde_json::Value::Object(map) => map.get("num_ctx"),
        serde_json::Value::Array(items) => items.iter().find_map(|item| item.get("num_ctx")),
        _ => None,
    }?.as_u64()?;
    (value > 0).then_some(value.min(u32::MAX as u64) as u32)
}

// The route is the one already resolved, cost-guarded and filtered for this
// request. This check is not a second lookup of mutable route configuration.
#[cfg(any(test, all(feature = "embedded", not(feature = "embedded-llama-cpp"), not(feature = "embedded-cuda"))))]
fn cpu_candle_prefix_route(route: &TaskTypeConfig, free_mode_enabled: bool) -> bool {
    !free_mode_enabled && route.fallback.is_empty() && route.primary.as_ref().is_some_and(|entry| {
        entry.provider == "akasha_embedded"
    })
}

#[cfg(any(test, all(feature = "embedded", not(feature = "embedded-llama-cpp"), not(feature = "embedded-cuda"))))]
fn embedded_prefix_fits(request: &CompletionRequest, cap: usize) -> bool {
    // Match the exact system and conversation formatting of the embedded
    // provider. Keep the legacy request if tail truncation would drop tools.
    let system_bytes = request.system_prompt.as_deref()
        .filter(|prompt| !prompt.is_empty())
        .map_or(0, |prompt| prompt.trim_end().len() + 2);
    request.text_prompt().len().saturating_add(system_bytes) <= cap
}

// Caller has already verified the sole CPU Candle route. Being safe to
// rebuild from canonical turn text does not require changing any wire bytes.
#[cfg(any(test, all(feature = "embedded", not(feature = "embedded-llama-cpp"), not(feature = "embedded-cuda"))))]
fn candle_turn_request(
    request: &CompletionRequest,
    prompt: String,
    cap: usize,
) -> (Option<CompletionRequest>, bool) {
    if prompt == request.prompt {
        return (None, embedded_prefix_fits(request, cap));
    }
    let mut candidate = request.clone();
    candidate.prompt = prompt;
    if embedded_prefix_fits(&candidate, cap) {
        (Some(candidate), true)
    } else {
        (None, false)
    }
}

/// When `enable_fallback` is false, only the primary route is attempted.
fn task_config_for_completion(
    task_config: &TaskTypeConfig,
    enable_fallback: bool,
) -> TaskTypeConfig {
    if enable_fallback {
        return task_config.clone();
    }
    let mut cfg = task_config.clone();
    cfg.fallback.clear();
    cfg
}

fn tool_compatible_routes(
    request: &CompletionRequest,
    mut routes: Vec<crate::config::RouteEntry>,
    options: &HashMap<String, crate::config::ModelOption>,
) -> Result<Vec<crate::config::RouteEntry>, String> {
    if request.tools.as_ref().is_none_or(Vec::is_empty) {
        return Ok(routes);
    }
    let originally_empty = routes.is_empty();
    routes.retain(|entry| {
        if entry.provider != "ollama" {
            return true;
        }
        let model = &entry.model;
        let metadata = options.get(model).or_else(|| {
            if let Some(name) = model.strip_suffix(":latest") {
                options.get(name)
            } else if !model.contains(':') {
                options.get(&format!("{model}:latest"))
            } else {
                None
            }
        });
        metadata.and_then(|row| row.capabilities.as_ref())
            .filter(|capabilities| !capabilities.is_empty())
            .is_none_or(|capabilities| capabilities.iter().any(|value| value.eq_ignore_ascii_case("tools")))
    });
    if routes.is_empty() && !originally_empty {
        return Err("Aucun modèle configuré pour ce parcours ne prend en charge les appels d’outils requis.".into());
    }
    Ok(routes)
}

fn tool_compatible_config(
    request: &CompletionRequest,
    config: TaskTypeConfig,
    options: &HashMap<String, crate::config::ModelOption>,
) -> Result<TaskTypeConfig, String> {
    let mut routes = tool_compatible_routes(request, config.primary.into_iter().chain(config.fallback).collect(), options)?.into_iter();
    Ok(TaskTypeConfig { primary: routes.next(), fallback: routes.collect(), constraints: config.constraints })
}

// Checkpoints contain an identity only. Reattach the live configuration on
// every turn, including profile choices that are absent from the Studio YAML.
// Never promote a stale checkpoint to an unconfigured provider.
fn studio_turn_preference(
    configured: &[crate::config::RouteEntry],
    preference: Option<&crate::config::RouteEntry>,
    recovered: Option<&crate::config::RouteEntry>,
) -> Option<crate::config::RouteEntry> {
    recovered
        .and_then(|last| {
            preference.into_iter().chain(configured).find(|entry| {
                entry.provider == last.provider && entry.model == last.model
            })
        })
        .or(preference)
        .cloned()
}

pub struct LLMRouter {
    ollama_status_client: std::sync::OnceLock<reqwest::Client>,
    free_catalog: crate::free_models::FreeCatalog,
    config: Arc<RwLock<RoutingConfig>>,
    fallback: FallbackEngine,
    metrics: Arc<MetricsCollector>,
    providers: HashMap<String, Arc<dyn LLMProvider>>,
    degraded_mode: bool,
    studio_health: crate::studio_health::StudioHealth,
}

impl LLMRouter {
    pub fn new(config: RoutingConfig) -> Self {
        Self::new_with_persistence(config, None)
    }

    pub fn new_with_persistence(
        config: RoutingConfig,
        persistence: Option<Arc<dyn MetricsPersistence>>,
    ) -> Self {
        let timeout_secs = config.global.default_timeout_secs.unwrap_or(300);
        let max_retries = config.global.default_max_retries.unwrap_or(2);
        let fallback = FallbackEngine {
            max_retries,
            timeout_per_call: std::time::Duration::from_secs(timeout_secs),
            retry_policy: RetryPolicy {
                max_retries,
                ..RetryPolicy::default()
            },
        };
        let metrics = match persistence {
            Some(p) => Arc::new(MetricsCollector::with_persistence(p)),
            None => Arc::new(MetricsCollector::new()),
        };
        Self {
            config: Arc::new(RwLock::new(config)),
            ollama_status_client: Default::default(),
            free_catalog: Default::default(),
            fallback,
            metrics,
            providers: HashMap::new(),
            degraded_mode: false,
            studio_health: crate::studio_health::StudioHealth::default(),
        }
    }

    pub fn set_degraded_mode(&mut self, on: bool) {
        self.degraded_mode = on;
    }

    pub fn register_provider(&mut self, provider: Arc<dyn LLMProvider>) {
        self.providers.insert(provider.name().to_string(), Arc::new(crate::privacy_guard::Guard { inner:provider }));
    }

    /// Returns true if the given provider name is registered with the router.
    pub fn is_provider_registered(&self, provider: &str) -> bool {
        self.providers.contains_key(provider)
    }

    /// Check the registered transport without probing it. Ollama still verifies
    /// the actual model destination and its consent before each inference.
    pub fn supports_private_drafts(&self, provider: &str, model: &str) -> bool {
        provider == "ollama"
            && !model.contains(":cloud")
            && !model.ends_with("-cloud")
            && self.providers.get(provider).is_some_and(|p| p.is_local())
    }

    pub fn fallback_enabled(&self) -> bool {
        self.config.read().unwrap_or_else(|e| e.into_inner()).global.enable_fallback.unwrap_or(true)
    }

    pub fn metrics(&self) -> Arc<MetricsCollector> {
        self.metrics.clone()
    }

    pub fn privacy_services(&self) -> Vec<serde_json::Value> {
        let mut services=self.providers.iter().map(|(name,provider)| {
            let endpoint=provider.endpoint().map(akasha_core::privacy::endpoint_identity).unwrap_or_else(||"default".into());
            serde_json::json!({"name":name,"provider":name,"endpoint":endpoint,"recipient":format!("model:{name}:{endpoint}"),"local":provider.is_local(),"data_classes":["message","history","memory","documents","tool_results"]})
        }).collect::<Vec<_>>();
        services.sort_by_key(|value|value["provider"].as_str().unwrap_or("").to_owned());services
    }

    /// Global per-call timeout (seconds) from routing config.
    /// Priority: env AKASHA_LLM_TIMEOUT_SECS -> llm_router.yaml global.default_timeout_secs -> 300s
    pub fn default_timeout_secs(&self) -> u64 {
        if let Ok(env_val) = std::env::var("AKASHA_LLM_TIMEOUT_SECS") {
            if let Ok(secs) = env_val.parse::<u64>() {
                return secs;
            }
        }
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .global
            .default_timeout_secs
            .unwrap_or(300)
    }

    /// Get the global configuration settings (timeout, retries, metrics, fallback).
    pub fn global_config(&self) -> crate::config::GlobalConfig {
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .global
            .clone()
    }

    /// Stable identity of all routing options; never expose the configuration's
    /// credentials as qualification evidence.
    pub fn configuration_sha256(&self) -> String {
        use sha2::{Digest, Sha256};
        let config=self.config.read().unwrap_or_else(|error|error.into_inner());
        let canonical=serde_json::to_value(&*config).expect("serializable routing config").to_string();
        format!("{:x}",Sha256::digest(canonical.as_bytes()))
    }

    /// List models per provider from routing config (for GET /api/router/models).
    pub fn provider_configs(
        &self,
    ) -> std::collections::HashMap<String, crate::config::ProviderConfig> {
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .providers
            .clone()
    }

    /// List models per provider from routing config (for GET /api/router/models).
    pub fn list_models_from_config(&self) -> std::collections::HashMap<String, Vec<String>> {
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .list_models_by_provider()
    }

    /// Return the effective configured context window for a selectable model.
    /// For Ollama this returns explicit route/model/environment settings only;
    /// runtime allocation is discovered asynchronously by the provider. Other providers do not expose
    /// a reliable configured window through the routing contract.
    pub fn effective_context_window(&self, provider: &str, model: &str) -> Option<u32> {
        if !provider.eq_ignore_ascii_case("ollama") {
            return None;
        }
        let config = self.config.read().unwrap_or_else(|e| e.into_inner()).clone();
        let mut routes = config.task_types.into_iter().collect::<Vec<_>>();
        routes.sort_by_key(|(name, _)| (name != "studio", name != "code_generation", name.clone()));
        let route_context = routes
            .into_iter()
            .flat_map(|(_, route)| route.primary.into_iter().chain(route.fallback))
            .filter(|entry| entry.provider.eq_ignore_ascii_case(provider) && entry.model == model)
            .find_map(|entry| route_context(&entry));
        route_context.or_else(|| configured_ollama_num_ctx(provider, model, &config.model_options))
    }

    /// For an explicit local choice with no entry in the target category, keep
    /// model-level settings first, then reuse a window configured for the same
    /// model. Never import another category's sampling or tool settings.
    pub fn window_for_new_ollama_route(&self, model: &str) -> Option<u32> {
        let config = self.config.read().unwrap_or_else(|e| e.into_inner());
        configured_ollama_num_ctx("ollama", model, &config.model_options).or_else(|| {
            let fallback = config.free_models.enabled || config.global.enable_fallback.unwrap_or(true);
            config.task_types.values()
                .flat_map(|route| route.primary.iter().chain(route.fallback.iter().filter(|_| fallback)))
                .filter(|entry| entry.provider == "ollama" && entry.model == model)
                .filter_map(route_context)
                .max()
        })
    }

    /// Prompt planning only. Use this task's settings, even if Studio uses
    /// the same model with a different context. Runtime discovery stays final.
    pub fn ollama_windows_for_task(&self, task: &str) -> Vec<(String, Option<u32>)> {
        let config = self.config.read().unwrap_or_else(|e| e.into_inner());
        let category = resolve_preferred_task_type(task, &config);
        let Some(route) = config.get_route(&category) else { return Vec::new() };
        let fallback = config.free_models.enabled || config.global.enable_fallback.unwrap_or(true);
        route.primary.iter().chain(route.fallback.iter().filter(|_| fallback))
            .filter(|entry| entry.provider.eq_ignore_ascii_case("ollama"))
            .map(|entry| {
                let window = route_context(entry).or_else(||
                    configured_ollama_num_ctx(&entry.provider, &entry.model, &config.model_options));
                (entry.model.clone(), window)
            })
            .collect()
    }

    /// Routes by category (primary + fallback) for GET /api/router/routes and CLI/TUI.
    pub fn routes_by_category(&self) -> HashMap<String, TaskTypeConfig> {
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .task_types
            .clone()
    }

    /// Resolve which task_type to use for routing given an assigned_agent. If the agent's task_type
    /// has no custom route, tries similar task_types in order until one has a custom route.
    pub fn resolve_task_type_for_agent(&self, assigned_agent: &str) -> String {
        let config = self.config.read().unwrap_or_else(|e| e.into_inner());
        resolve_task_type_for_agent_impl(assigned_agent, &config)
    }

    /// Resolve explicit preferred task type with category fallbacks (e.g. research → scientific_analysis → conversation).
    pub fn resolve_preferred_task_type(&self, preferred: &str) -> String {
        let config = self.config.read().unwrap_or_else(|e| e.into_inner());
        resolve_preferred_task_type(preferred, &config)
    }

    /// Primary route `(provider, model)` for a task type from routing config (for token estimates, metrics labels).
    pub fn primary_route_for_task_type(&self, task_type: &str) -> Option<(String, String)> {
        let config = self.config.read().unwrap_or_else(|e| e.into_inner());
        config
            .get_route(task_type)
            .and_then(|c| c.primary.as_ref())
            .map(|p| (p.provider.clone(), p.model.clone()))
    }

    /// Base URL of the Ollama provider from config (if set).
    pub fn ollama_base_url(&self) -> Option<String> {
        if let Some(endpoint)=self.providers.get("ollama").and_then(|provider|provider.endpoint()) {
            return Some(endpoint.to_string());
        }
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .providers
            .get("ollama")
            .and_then(|c| c.base_url.clone()).filter(|url|!url.trim().is_empty())
    }

    /// Report a cold local Ollama model using only server status metadata.
    pub async fn ollama_model_is_cold(&self, provider: &str, model: &str) -> bool {
        if provider != "ollama" || model.is_empty() || model.ends_with(":cloud") {
            return false;
        }
        let Some(endpoint) = self.ollama_base_url() else { return false };
        let Ok(url) = reqwest::Url::parse(&endpoint) else { return false };
        if !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]" | "::1")) {
            return false;
        }
        let probe = async {
            // Keep the loopback transport hot, but fetch fresh residency status
            // on every turn. A model can be evicted between two requests.
            let client = match self.ollama_status_client.get() {
                Some(client) => client,
                None => {
                    let client = reqwest::Client::builder()
                        .no_proxy()
                        .redirect(reqwest::redirect::Policy::none())
                        .build().ok()?;
                    self.ollama_status_client.get_or_init(|| client)
                }
            };
            let mut response = client.get(format!("{}/api/ps", endpoint.trim_end_matches('/')))
                .send().await.ok()?.error_for_status().ok()?;
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.ok()? {
                if bytes.len() + chunk.len() > 1024 * 1024 { return None; }
                bytes.extend_from_slice(&chunk);
            }
            let metadata: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            let entries = metadata["models"].as_array()?;
            Some(ollama_model_missing(entries, model))
        };
        tokio::time::timeout(std::time::Duration::from_millis(300), probe).await.ok().flatten().unwrap_or(false)
    }

    /// Returns true when the primary provider for `task_type` is Ollama.
    /// Used to inflate per-operation timeouts and account for Ollama model loading time.
    pub fn is_ollama_primary(&self, task_type: &str) -> bool {
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get_route(task_type)
            .and_then(|c| c.primary.as_ref())
            .map(|p| p.provider == "ollama")
            .unwrap_or(false)
    }

    /// Returns true when Ollama is registered as a provider (regardless of which task types use it).
    /// Used as a broadbrush signal that Ollama model cold-start latency must be accounted for.
    pub fn is_ollama_registered(&self) -> bool {
        self.providers.contains_key("ollama")
    }

    /// Whether the embedded provider (akasha_embedded) is registered and available.
    pub fn embedded_available(&self) -> bool {
        self.providers
            .get("akasha_embedded")
            .map(|p| p.is_available())
            .unwrap_or(false)
    }

    /// Whether the embedded model is already loaded in memory (after first successful completion).
    /// If false, the next request will trigger download+load and may exceed the usual timeout.
    #[cfg(feature = "embedded")]
    pub fn embedded_loaded(&self) -> bool {
        akasha_embedded_llm::EmbeddedLlm::is_loaded()
    }

    #[cfg(not(feature = "embedded"))]
    pub fn embedded_loaded(&self) -> bool {
        false
    }

    /// Unload the embedded model from memory. Next completion will load it again.
    #[cfg(feature = "embedded")]
    pub fn embedded_unload(&self) {
        akasha_embedded_llm::EmbeddedLlm::unload();
    }

    #[cfg(not(feature = "embedded"))]
    pub fn embedded_unload(&self) {}

    /// Preload the embedded model in the current thread (blocking). Call from spawn_blocking at daemon startup to reduce first-request latency.
    #[cfg(feature = "embedded")]
    pub fn embedded_preload(&self) -> Result<(), String> {
        akasha_embedded_llm::EmbeddedLlm::preload().map_err(|e| e.to_string())
    }

    #[cfg(not(feature = "embedded"))]
    pub fn embedded_preload(&self) -> Result<(), String> {
        Ok(())
    }

    /// Status snapshot for `/api/router/embedded-status`.
    #[cfg(feature = "embedded")]
    pub fn embedded_status(&self) -> akasha_embedded_llm::EmbeddedStatus {
        akasha_embedded_llm::EmbeddedLlm::status_snapshot()
    }

    /// Resolve the installed candidate without requiring a prior inference.
    /// A Candle inference must never be attributed to an unrelated GGUF file.
    #[cfg(feature = "embedded")]
    pub fn embedded_qualification_model_path(&self, model:&str) -> Result<std::path::PathBuf,String> {
        #[cfg(feature="embedded-llama-cpp")]
        if matches!(akasha_embedded_llm::config::resolve_backend_choice(),Ok(akasha_embedded_llm::config::ResolvedBackend::LlamaCpp(_))) {
            return akasha_embedded_llm::config::resolve_gguf_path_for_model(model).ok_or_else(||"GGUF absent : préparez le modèle choisi avant les essais.".into());
        }
        let _=model;
        Err("La qualification du catalogue GGUF nécessite le moteur llama-cpp actif ; Candle ne qualifie pas un fichier GGUF.".into())
    }

    /// Camelid-style evidence-gated capabilities for `/api/capabilities`.
    #[cfg(feature = "embedded")]
    pub fn embedded_capabilities(&self) -> serde_json::Value {
        let _ = self;
        akasha_embedded_llm::capabilities::build_capabilities()
    }

    /// List models from embedded_models.json manifest.
    #[cfg(all(feature = "embedded", feature = "embedded-download"))]
    pub fn embedded_models_manifest(
        &self,
    ) -> Result<akasha_embedded_llm::download::Manifest, String> {
        akasha_embedded_llm::download::load_manifest()
    }

    /// Start GGUF download on a background thread.
    #[cfg(all(feature = "embedded", feature = "embedded-download"))]
    pub fn embedded_start_download(&self, model_id: Option<String>) -> Result<(), String> {
        let _ = self;
        akasha_embedded_llm::download::start_download_background(model_id)
    }

    /// Poll download progress.
    #[cfg(all(feature = "embedded", feature = "embedded-download"))]
    pub fn embedded_download_status(&self) -> akasha_embedded_llm::download::DownloadProgress {
        let _ = self;
        akasha_embedded_llm::download::download_progress_snapshot()
    }

    /// Hardware profile + static calibration candidates.
    #[cfg(feature = "embedded")]
    pub fn embedded_hardware(&self) -> Result<serde_json::Value, String> {
        let _ = self;
        let profile = akasha_embedded_llm::hardware::detect_hardware();
        let candidates =
            akasha_embedded_llm::profiles::calibration_candidates(&profile, 3).unwrap_or_default();
        let models_for_tier =
            akasha_embedded_llm::profiles::models_for_tier(&profile.tier_id).unwrap_or_default();
        Ok(serde_json::json!({
            "profile": profile,
            "static_candidates": candidates,
            "models_for_tier": models_for_tier,
        }))
    }

    /// Start embedded micro-bench calibration (background thread).
    #[cfg(all(
        feature = "embedded",
        feature = "embedded-download",
        feature = "embedded-llama-cpp"
    ))]
    pub fn embedded_start_calibrate(&self, max_configs: usize) -> Result<(), String> {
        let _ = self;
        akasha_embedded_llm::calibrate::start_calibration_background(max_configs)
    }

    /// Poll calibration progress.
    #[cfg(all(
        feature = "embedded",
        feature = "embedded-download",
        feature = "embedded-llama-cpp"
    ))]
    pub fn embedded_calibrate_status(&self) -> akasha_embedded_llm::calibrate::CalibrateProgress {
        let _ = self;
        akasha_embedded_llm::calibrate::calibrate_progress_snapshot()
    }

    /// Apply persisted runtime config (call at daemon startup).
    #[cfg(feature = "embedded")]
    pub fn embedded_apply_runtime(&self) {
        let _ = self;
        akasha_embedded_llm::config::apply_persisted_runtime();
    }

    #[cfg(not(feature = "embedded"))]
    pub fn embedded_apply_runtime(&self) {}

    /// Runtime settings snapshot (model, engine mode, tier).
    #[cfg(feature = "embedded")]
    pub fn embedded_settings_view(
        &self,
    ) -> Result<akasha_embedded_llm::runtime::EmbeddedSettingsView, String> {
        let _ = self;
        akasha_embedded_llm::runtime::settings_view()
    }

    /// Persist manual model + engine mode and unload for reload.
    #[cfg(all(feature = "embedded", feature = "embedded-download"))]
    pub fn embedded_set_runtime(
        &self,
        model_id: &str,
        engine_mode: &str,
    ) -> Result<akasha_embedded_llm::runtime::EmbeddedRuntime, String> {
        let _ = self;
        akasha_embedded_llm::runtime::apply_manual_runtime(model_id, engine_mode)
    }

    /// Replace in-memory routing config (task_types, providers metadata, global) from disk or API reload.
    /// Registered provider clients (Ollama, OpenRouter, etc.) are unchanged — route/model switches take effect immediately.
    pub fn reload_routing_config(&self, config: RoutingConfig) {
        self.studio_health.clear();
        match self.config.write() {
            Ok(mut cfg) => *cfg = config,
            Err(poisoned) => *poisoned.into_inner() = config,
        }
    }

    /// Complete using a single route entry — no fallback chain (model compare slots).
    fn studio_route(&self, provider: &str, model: &str) -> Result<crate::config::RouteEntry,String> {
        let config=self.config.read().unwrap_or_else(|e|e.into_inner());
        let mut routes=config.task_types.iter().collect::<Vec<_>>();
        routes.sort_by_key(|(name,_)| (*name!="studio",*name!="code_generation",(*name).clone()));
        routes.into_iter().flat_map(|(_,route)|route.primary.iter().chain(route.fallback.iter()))
            .find(|entry|entry.provider==provider && entry.model==model).cloned()
            .ok_or_else(||"studio_model_not_configured: choisissez une route existante du catalogue".into())
    }
    pub fn studio_model_qualification(&self, provider: &str, model: &str) -> Option<crate::Qualification> {
        let route=self.studio_route(provider,model).ok()?;
        let options=self.config.read().unwrap_or_else(|e|e.into_inner()).model_options.clone();
        self.studio_health.snapshot(&route,&options)
    }
    /// Explicit setup check: no user files or project tools are executed.
    pub async fn qualify_studio_model(&self, provider: &str, model: &str) -> Result<crate::Qualification,String> {
        let route=self.studio_route(provider,model)?;
        if self.free_mode_enabled() { return Err("free_mode_qualification_blocked: la qualification distante doit être effectuée hors mode gratuit ; aucun appel envoyé".into()); }
        let options=self.config.read().unwrap_or_else(|e|e.into_inner()).model_options.clone();
        let client=self.providers.get(provider).ok_or("studio_provider_not_registered")?;
        if self.degraded_mode && !client.is_local() {return Err("mode dégradé : qualification distante désactivée".into());}
        self.studio_health.ensure(&route,&options,client.as_ref(),std::time::Duration::from_secs(20),true).await
    }
    pub async fn complete_for_entry(
        &self,
        request: &CompletionRequest,
        entry: &crate::config::RouteEntry,
    ) -> Result<CompletionResponse, String> {
        let guarded = self.strict_entry(request, entry).await?;
        let entry = &guarded;
        let resolve = self.resolve();
        let provider = resolve(entry.provider.as_str())
            .ok_or_else(|| format!("provider '{}' is not registered", entry.provider))?;
        if self.degraded_mode && !provider.is_local() {
            return Err(format!(
                "degraded mode: provider '{}' unavailable",
                entry.provider
            ));
        }
        let timeout_secs = self
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .global
            .default_timeout_secs
            .unwrap_or(300);
        let timeout = std::time::Duration::from_secs(timeout_secs);
        let mut req = request.clone();
        let model_options = self
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .model_options
            .clone();
        entry.apply_config_to_request(&mut req);
        prepare_ollama_request(entry, &mut req, &model_options);
        provider
            .complete(&req, timeout, Some(entry.model.as_str()))
            .await
            .map_err(|e| crate::provider::format_provider_error(entry.provider.as_str(), &e))
    }

    /// Stream using one explicitly selected route; never silently fall back.
    pub async fn complete_stream_for_entry(
        &self,
        request: &CompletionRequest,
        entry: &crate::config::RouteEntry,
        chunk_tx: std::sync::mpsc::Sender<String>,
    ) -> Result<CompletionResponse, String> {
        self.stream_entry(request, entry, chunk_tx, None).await
    }

    /// One accounted attempt on a pinned route. The caller owns the deadline
    /// and any repair. Never replay a failed stream as a new completion.
    pub async fn complete_stream_once(
        &self,
        request: &CompletionRequest,
        entry: &crate::config::RouteEntry,
        chunk_tx: std::sync::mpsc::Sender<String>,
        remaining: std::time::Duration,
    ) -> Result<CompletionResponse, String> {
        self.stream_entry(request, entry, chunk_tx, Some(remaining)).await
    }

    async fn stream_entry(
        &self,
        request: &CompletionRequest,
        entry: &crate::config::RouteEntry,
        chunk_tx: std::sync::mpsc::Sender<String>,
        remaining: Option<std::time::Duration>,
    ) -> Result<CompletionResponse, String> {
        let guarded = self.strict_entry(request, entry).await?;
        let entry = &guarded;
        let resolve = self.resolve();
        let provider = resolve(entry.provider.as_str()).ok_or_else(|| {
            format!(
                "provider '{}' is not registered",
                entry.provider
            )
        })?;
        if self.degraded_mode && !provider.is_local() {
            return Err(format!(
                "degraded mode: provider '{}' unavailable",
                entry.provider
            ));
        }
        let timeout_secs = self
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .global
            .default_timeout_secs
            .unwrap_or(300);
        let timeout = remaining.unwrap_or_else(|| std::time::Duration::from_secs(timeout_secs));
        let mut req = request.clone();
        let model_options = self
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .model_options
            .clone();
        // Comparison slots use route defaults. Budgeted conversation turns
        // preserve the caller's thinking mode just like complete_stream_for_usage.
        if remaining.is_none() {
            entry.apply_config_to_request(&mut req);
        }
        prepare_ollama_request(entry, &mut req, &model_options);
        if let Some(limit)=request.max_tokens { req.max_tokens=Some(req.max_tokens.unwrap_or(limit).min(limit)); }
        let started = std::time::Instant::now();
        let result = provider
            .complete_stream(&req, timeout, Some(entry.model.as_str()), chunk_tx)
            .await;
        if remaining.is_some() {
            match result {
                Ok(mut response) => {
                    response.provider_used = Some(entry.provider.clone());
                    if let Some(usage) = &response.usage {
                        response.cost_usd.get_or_insert_with(|| provider.get_cost(usage));
                    }
                    self.metrics.record_success(
                        &entry.provider, &entry.model, started.elapsed().as_millis() as u64,
                        response.usage.as_ref().map_or(0, |u| u.prompt_tokens + u.completion_tokens),
                        response.cost_usd.unwrap_or_default(),
                    );
                    return Ok(response);
                }
                Err(crate::provider::ProviderError::ConsentRequired(_)) => (),
                Err(_) => self.metrics.record_failure(&entry.provider, &entry.model),
            }
        }
        result.map_err(|e| crate::provider::format_provider_error(entry.provider.as_str(), &e))
    }

    /// Set the primary provider/model for a task type (e.g. conversation, code_generation). Applied immediately.
    pub fn set_primary_route(&self, task_type: &str, entry: crate::config::RouteEntry) {
        match self.config.write() {
            Ok(mut cfg) => {
                cfg.set_primary_route(task_type, entry);
            }
            Err(poisoned) => {
                let mut cfg = poisoned.into_inner();
                cfg.set_primary_route(task_type, entry);
            }
        }
    }

    /// Append provider/model to fallback chain for a task type. Applied immediately.
    pub fn add_fallback_route(&self, task_type: &str, entry: crate::config::RouteEntry) {
        match self.config.write() {
            Ok(mut cfg) => {
                cfg.add_fallback_route(task_type, entry);
            }
            Err(poisoned) => {
                let mut cfg = poisoned.into_inner();
                cfg.add_fallback_route(task_type, entry);
            }
        }
    }

    fn resolve(&self) -> ProviderResolver {
        let providers = self.providers.clone();
        let config = self.config.clone();
        Arc::new(move |name: &str| {
            if config.read().unwrap_or_else(|e|e.into_inner()).free_models.enabled
                && !matches!(name,"openrouter_free"|"ollama"|"bitnet"|"akasha_core"|"akasha_embedded") { return None; }
            providers.get(name).cloned()
        })
    }

    /// Complete using preferred_task_type if set, else classifier on prompt; then routing config and fallback.
    pub async fn complete(
        &self,
        request: &CompletionRequest,
    ) -> Result<CompletionResponse, String> {
        self.complete_with_startup(request, None).await
    }

    /// Apply a measured startup allowance to the first attempt for the selected local model.
    pub async fn complete_with_startup(
        &self,
        request: &CompletionRequest,
        startup: Option<(&str, std::time::Duration)>,
    ) -> Result<CompletionResponse, String> {
        self.complete_for_usage(request, startup, None).await
    }

    /// Apply a per-request preference without rewriting the shared route table.
    pub async fn complete_for_usage(
        &self,
        request: &CompletionRequest,
        startup: Option<(&str, std::time::Duration)>,
        preference: Option<&crate::config::RouteEntry>,
    ) -> Result<CompletionResponse, String> {
        let preferred = request
            .preferred_task_type
            .as_deref()
            .filter(|s| !s.is_empty());
        let task_type_str = if let Some(p) = preferred {
            let config = self.config.read().unwrap_or_else(|e| e.into_inner());
            resolve_preferred_task_type(p, &config)
        } else {
            let (task_type, _) = classify_task_type(&request.prompt);
            task_type.as_str().to_string()
        };
        let task_type_str = task_type_str.as_str();
        let span = tracing::info_span!("llm_call", task_type = task_type_str);
        if preferred.is_some() {
            info!(
                task_type = task_type_str,
                "Router using preferred task type (system/memory)"
            );
        } else {
            info!(task_type = task_type_str, "Router classify");
        }

        let task_config = self
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get_route(task_type_str)
            .cloned()
            .unwrap_or_else(|| crate::config::TaskTypeConfig {
                primary: Some(crate::config::RouteEntry {
                    provider: "akasha_embedded".into(),
                    model: "default".into(),
                    config: None,
                }),
                fallback: vec![crate::config::RouteEntry {
                    provider: "akasha_core".into(),
                    model: "core".into(),
                    config: None,
                }],
                constraints: None,
            });

        let enable_fallback = self
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .global
            .enable_fallback
            .unwrap_or(true);
        let task_config = self.strict_task_config(request, &task_config, preference).await?;
        let task_config = task_config_for_completion(&task_config, enable_fallback);

        let resolve = self.resolve();
        let model_options = self
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .model_options
            .clone();
        let task_config = tool_compatible_config(request, task_config, &model_options)?;
        self.fallback
            .complete_with_startup(
                request,
                &task_config,
                &resolve,
                self.metrics.as_ref(),
                self.degraded_mode,
                &model_options,
                startup,
            )
            .instrument(span)
            .await
    }

    /// Studio's outer task deadline is shared by all provider attempts. Only
    /// configured alternatives are used; a selected route never changes models.
    pub async fn complete_stream_bounded(
        &self,
        request: &CompletionRequest,
        selected: Option<&crate::config::RouteEntry>,
        recovered: Option<&crate::config::RouteEntry>,
        chunk_tx: std::sync::mpsc::Sender<String>,
        budget: std::time::Duration,
        observe: crate::AttemptObserver,
    ) -> Result<CompletionResponse, String> {
        self.complete_stream_bounded_for_usage(request, selected, recovered, chunk_tx, budget, observe, None).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn complete_stream_bounded_for_usage(
        &self,
        request: &CompletionRequest,
        selected: Option<&crate::config::RouteEntry>,
        recovered: Option<&crate::config::RouteEntry>,
        chunk_tx: std::sync::mpsc::Sender<String>,
        budget: std::time::Duration,
        observe: crate::AttemptObserver,
        preference: Option<&crate::config::RouteEntry>,
    ) -> Result<CompletionResponse, String> {
        let (routes, options, allow_same_retry) = {
            let config = self.config.read().unwrap_or_else(|e|e.into_inner());
            let routes = if let Some(entry) = selected { vec![entry.clone()] } else {
                let task_type = request.preferred_task_type.as_deref().map(|t|resolve_preferred_task_type(t, &config))
                    .unwrap_or_else(||classify_task_type(&request.prompt).0.as_str().to_string());
                let route = config.get_route("studio").or_else(||config.get_route(&task_type)).cloned().unwrap_or_else(||crate::config::TaskTypeConfig {
                    primary: Some(crate::config::RouteEntry {provider:"akasha_embedded".into(),model:"default".into(),config:None}),
                    fallback:vec![],constraints:None,
                });
                let route = task_config_for_completion(&route, config.global.enable_fallback.unwrap_or(true));
                route.primary.into_iter().chain(route.fallback).collect()
            };
            (routes, config.model_options.clone(), config.global.default_max_retries.unwrap_or(2)>0)
        };
        let routes = if selected.is_some() {
            self.strict_routes(request, routes, true).await?
        } else {
            let priority = studio_turn_preference(&routes, preference, recovered);
            self.preferred_routes(request, routes, priority.as_ref()).await?
        };
        let resolve = self.resolve();
        let routes = routes.into_iter().filter(|entry| !self.degraded_mode || resolve(&entry.provider).is_some_and(|provider|provider.is_local())).collect();
        crate::bounded::complete_stream(request, routes, &resolve, &options, &self.metrics, chunk_tx, budget, allow_same_retry, &self.studio_health, selected.is_some(), observe).await
    }

    /// Complete with streaming: chunks are sent to `chunk_tx`. Uses preferred_task_type if set, else classifier.
    pub async fn complete_stream(
        &self,
        request: &CompletionRequest,
        chunk_tx: std::sync::mpsc::Sender<String>,
    ) -> Result<CompletionResponse, String> {
        self.complete_stream_with_startup(request, chunk_tx, std::time::Duration::ZERO).await
    }

    /// Give a confirmed cold local model a bounded startup allowance in the
    /// same streaming request, before any tool can be executed.
    pub async fn complete_stream_with_startup(
        &self,
        request: &CompletionRequest,
        chunk_tx: std::sync::mpsc::Sender<String>,
        startup: std::time::Duration,
    ) -> Result<CompletionResponse, String> {
        self.complete_stream_with_candle_prompt(request, chunk_tx, startup, None)
            .await
            .map(|(response, _)| response)
    }

    /// The optional prompt is an alternate layout of the same tool context
    /// and user text. It is considered only for the already resolved CPU
    /// Candle stream. Explicit routes and other providers use the legacy text.
    /// The boolean permits repair from canonical turn text on the resolved
    /// Candle route, including when both layouts had identical wire bytes.
    /// No rendered prompt leaves the router.
    #[doc(hidden)]
    pub async fn complete_stream_with_candle_prompt(
        &self,
        request: &CompletionRequest,
        chunk_tx: std::sync::mpsc::Sender<String>,
        startup: std::time::Duration,
        candle_prompt: Option<String>,
    ) -> Result<(CompletionResponse, bool), String> {
        self.complete_stream_for_usage(request, chunk_tx, startup, candle_prompt, None).await
    }

    pub async fn complete_stream_for_usage(
        &self,
        request: &CompletionRequest,
        chunk_tx: std::sync::mpsc::Sender<String>,
        startup: std::time::Duration,
        candle_prompt: Option<String>,
        preference: Option<&crate::config::RouteEntry>,
    ) -> Result<(CompletionResponse, bool), String> {
        self.stream_for_usage(request, Some(chunk_tx), startup, candle_prompt, preference).await
    }

    /// First pass only. A capped draft is billable and may be discarded by
    /// the caller. Transport failures still use the ordinary local retry path.
    pub async fn complete_private_draft(
        &self,
        request: &CompletionRequest,
        startup: std::time::Duration,
        preference: Option<&crate::config::RouteEntry>,
    ) -> Result<CompletionResponse, String> {
        self.stream_for_usage(request, None, startup, None, preference).await.map(|r| r.0)
    }

    async fn stream_for_usage(
        &self,
        request: &CompletionRequest,
        chunk_tx: Option<std::sync::mpsc::Sender<String>>,
        startup: std::time::Duration,
        candle_prompt: Option<String>,
        preference: Option<&crate::config::RouteEntry>,
    ) -> Result<(CompletionResponse, bool), String> {
        let task_type = match request.preferred_task_type.as_deref().filter(|s| !s.is_empty()) {
            Some(p) => self.resolve_preferred_task_type(p),
            None => classify_task_type(&request.prompt).0.as_str().to_owned(),
        };
        let task_type_str = task_type.as_str();
        info!(task_type = task_type_str, "Router classify (stream)");

        let task_config = self
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get_route(task_type_str)
            .cloned()
            .unwrap_or_else(|| crate::config::TaskTypeConfig {
                primary: Some(crate::config::RouteEntry {
                    provider: "akasha_embedded".into(),
                    model: "default".into(),
                    config: None,
                }),
                fallback: vec![crate::config::RouteEntry {
                    provider: "akasha_core".into(),
                    model: "core".into(),
                    config: None,
                }],
                constraints: None,
            });

        let enable_fallback = self
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .global
            .enable_fallback
            .unwrap_or(true);
        let task_config = self.strict_task_config(request, &task_config, preference).await?;
        let task_config = task_config_for_completion(&task_config, enable_fallback);

        let resolve = self.resolve();
        let model_options = self
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .model_options
            .clone();
        let mut task_config = tool_compatible_config(request, task_config, &model_options)?;
        if chunk_tx.is_none() {
            // A preference can move the configured primary into the fallback chain.
            // Keep legitimate local retries, never forward a draft to a remote route.
            let local = |entry: &crate::config::RouteEntry| {
                self.supports_private_drafts(&entry.provider, &entry.model)
            };
            if request.require_tool || request.tools.is_some()
                || !task_config.primary.as_ref().is_some_and(local)
            {
                return Err("Private drafts require a local tool-free route".into());
            }
            task_config.fallback.retain(local);
        }
        // A non-streaming provider goes through a fresh route resolution
        // below, so that path must always use the original request.
        let legacy_request = request;
        #[cfg(all(feature = "embedded", not(feature = "embedded-llama-cpp"), not(feature = "embedded-cuda")))]
        let (candle_request, canonical_candle_turn) = candle_prompt.map_or((None, false), |prompt| {
            use akasha_embedded_llm::{config, EmbeddedLlm};

            if !cpu_candle_prefix_route(&task_config, self.free_mode_enabled()) {
                return (None, false);
            }
            let is_candle = EmbeddedLlm::active_backend().map_or_else(
                || config::resolve_backend_choice().is_ok_and(|backend| backend.id() == "candle"),
                |backend| backend == "candle",
            );
            if !is_candle {
                return (None, false);
            }
            candle_turn_request(request, prompt, config::embedded_max_prompt_chars())
        });
        #[cfg(all(feature = "embedded", not(feature = "embedded-llama-cpp"), not(feature = "embedded-cuda")))]
        let request = candle_request.as_ref().unwrap_or(request);
        #[cfg(any(not(feature = "embedded"), feature = "embedded-llama-cpp", feature = "embedded-cuda"))]
        let canonical_candle_turn = {
            let _ = candle_prompt;
            false
        };
        let primary_entry = task_config.primary.as_ref();
        if let Some(entry) = primary_entry {
            if let Some(provider) = resolve(entry.provider.as_str()) {
                if provider.supports_streaming() {
                    let timeout = self
                        .config
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .global
                        .default_timeout_secs
                        .unwrap_or(300);
                    let timeout = std::time::Duration::from_secs(timeout).saturating_add(
                        if entry.provider == "ollama" { startup } else { std::time::Duration::ZERO }
                    );
                    // Apply route config + Ollama num_ctx (stream path previously skipped this).
                    let mut stream_req = request.clone();
                    prepare_ollama_request(entry, &mut stream_req, &model_options);
                    let started = std::time::Instant::now();
                    let (result, any_chunk_sent) = if let Some(tx) = chunk_tx.clone() {
                        // Drain the bridge before deciding whether fallback text can be sent.
                        let (proxy_tx, proxy_rx) = std::sync::mpsc::channel();
                        let bridge = tokio::task::spawn_blocking(move || {
                            let mut sent = false;
                            for chunk in proxy_rx {
                                sent = true;
                                let _ = tx.send(chunk);
                            }
                            sent
                        });
                        let result = provider.complete_stream(&stream_req, timeout, Some(&entry.model), proxy_tx).await;
                        (result, bridge.await.unwrap_or(true))
                    } else {
                        (provider.complete_private_draft(&stream_req, timeout, Some(&entry.model)).await, false)
                    };
                    match result {
                        Ok(mut resp) => {
                            resp.provider_used = Some(entry.provider.clone());
                            if let Some(usage) = resp.usage.as_ref() {
                                resp.cost_usd.get_or_insert_with(|| provider.get_cost(usage));
                            }
                            self.metrics.record_success(
                                &entry.provider,
                                &entry.model,
                                started.elapsed().as_millis() as u64,
                                resp.usage.as_ref().map_or(0, |u| u.prompt_tokens + u.completion_tokens),
                                resp.cost_usd.unwrap_or_default(),
                            );
                            return Ok((resp, canonical_candle_turn));
                        }
                        Err(e) => {
                            let detail = e.to_string();
                            if entry.provider == "ollama"
                                && request.tools.as_ref().is_some_and(|tools| !tools.is_empty())
                                && detail.contains("error parsing tool call")
                                && detail.contains("string escape code")
                            {
                                // The unchanged native schema will repeat this parse failure.
                                // Let the agent repair its transport before trying again.
                                return Err(crate::provider::format_provider_error(&entry.provider, &e));
                            }
                            let context_exceeded = provider_error_is_context_window_exceeded(&e);
                            // Transport diagnostics may quote private generated content.
                            let diagnostic = if chunk_tx.is_some() { detail.as_str() } else { "private draft failed" };
                            if context_exceeded {
                                warn!(
                                    error = %diagnostic,
                                    provider = %entry.provider,
                                    model = %entry.model,
                                    "Streaming failed: prompt exceeds this model's context window; falling back to non-streaming chain which may include larger-context providers."
                                );
                            } else {
                                warn!(
                                    error = %diagnostic,
                                    provider = %entry.provider,
                                    model = %entry.model,
                                    "Streaming failed; falling back to non-streaming completion (retries + fallback providers)"
                                );
                            }
                            let mut task_config = task_config.clone();
                            let incompatible = request.tools.as_ref().is_some_and(|tools| !tools.is_empty())
                                && provider_error_is_tool_incompatible(&e);
                            if incompatible || context_exceeded {
                                task_config.primary = None;
                                // Streaming and non-streaming have the same context
                                // guard. A separately configured larger window on the
                                // same model is still a valid fallback.
                                task_config.fallback.retain(|route| {
                                    if incompatible {
                                        route.provider != entry.provider || route.model != entry.model
                                    } else {
                                        route != entry
                                    }
                                });
                                if context_exceeded {
                                    self.metrics.record_failure(&entry.provider, &entry.model);
                                }
                                if task_config.fallback.is_empty() {
                                    return Err(crate::provider::format_provider_error(&entry.provider, &e));
                                }
                            }
                            let response = self
                                .fallback
                                .complete(
                                    request,
                                    &task_config,
                                    &resolve,
                                    self.metrics.as_ref(),
                                    self.degraded_mode,
                                    &model_options,
                                )
                                .await?;
                            // Only forward the fallback as a chunk if streaming emitted nothing;
                            // otherwise partial chunks + full fallback would duplicate content.
                            if let Some(tx) = chunk_tx.filter(|_| !any_chunk_sent) {
                                let _ = tx.send(response.text.clone());
                            }
                            return Ok((response, canonical_candle_turn));
                        }
                    }
                }
            }
        }

        // A private draft must never be resubmitted to a freshly resolved route.
        let chunk_tx = chunk_tx.ok_or("Private draft route unavailable")?;
        // Primary does not support streaming: complete then send full text once
        let response = self.complete_for_usage(legacy_request, None, preference).await?;
        let _ = chunk_tx.send(response.text.clone());
        Ok((response, false))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn known_ollama_tool_capabilities_filter_only_native_requests() {
        let mut request: CompletionRequest = serde_json::from_value(serde_json::json!({"prompt":"test","tools":[{}]})).unwrap();
        let route = |model: &str| crate::config::RouteEntry { provider: "ollama".into(), model: model.into(), config: None };
        let options = HashMap::from([
            ("phi4".into(), crate::config::ModelOption { capabilities: Some(vec!["completion".into()]), ..Default::default() }),
            ("known".into(), crate::config::ModelOption { capabilities: Some(vec!["completion".into(), "tools".into()]), ..Default::default() }),
        ]);
        let routes = vec![route("phi4:latest"), route("known"), route("unknown")];
        let compatible = tool_compatible_routes(&request, routes.clone(), &options).unwrap();
        assert_eq!(compatible.iter().map(|route| route.model.as_str()).collect::<Vec<_>>(), ["known", "unknown"]);
        assert!(tool_compatible_routes(&request, vec![route("phi4")], &options).is_err());
        request.tools = None;
        assert_eq!(tool_compatible_routes(&request, routes, &options).unwrap().len(), 3);
    }
    use super::*;
    use crate::config::RouteEntry;
    use crate::provider::{ProviderError, TokenUsage};
    use async_trait::async_trait;
    use std::time::Duration;

    #[test]
    fn cpu_candle_prefix_route_keeps_other_providers_and_fallbacks_unchanged() {
        let entry = |provider: &str| RouteEntry {
            provider: provider.into(), model: "default".into(), config: None,
        };
        let route = |provider: &str, fallback| TaskTypeConfig {
            primary: Some(entry(provider)), fallback, constraints: None,
        };
        let sole_embedded = route("akasha_embedded", vec![]);
        assert!(cpu_candle_prefix_route(&sole_embedded, false));
        // Even a sole embedded route does not opt in under the free-model policy.
        assert!(!cpu_candle_prefix_route(&sole_embedded, true));
        assert!(!cpu_candle_prefix_route(&route("akasha_embedded", vec![entry("ollama")]), false));
        assert!(!cpu_candle_prefix_route(&route("akasha_embedded", vec![entry("akasha_core")]), false));
        for provider in ["akasha_core", "ollama", "openai", "openrouter", "openrouter_free"] {
            assert!(!cpu_candle_prefix_route(&route(provider, vec![]), false));
        }
    }

    #[tokio::test]
    async fn alternate_candle_text_never_reaches_a_reloaded_non_candle_route() {
        struct Echo;
        #[async_trait]
        impl LLMProvider for Echo {
            fn name(&self) -> &str { "mock_other" }
            fn is_available(&self) -> bool { true }
            fn is_local(&self) -> bool { true }
            fn supports_streaming(&self) -> bool { true }
            async fn complete(&self, request: &CompletionRequest, timeout: Duration, model: Option<&str>)
                -> Result<CompletionResponse, ProviderError> {
                MockLocalProvider { response_text: request.prompt.clone() }
                    .complete(request, timeout, model).await
            }
        }

        let mut config = RoutingConfig::default_config();
        config.set_primary_route("conversation", RouteEntry {
            provider: "akasha_embedded".into(), model: "default".into(), config: None,
        });
        let mut router = LLMRouter::new(config.clone());
        router.register_provider(Arc::new(Echo));
        let request: CompletionRequest = serde_json::from_value(serde_json::json!({
            "prompt":"User:\nExact_42[tool context]", "preferred_task_type":"conversation",
        })).unwrap();
        config.set_primary_route("conversation", RouteEntry {
            provider: "mock_other".into(), model: "ready".into(), config: None,
        });
        config.task_types.get_mut("conversation").unwrap().fallback.clear();
        router.reload_routing_config(config);
        let (tx, rx) = std::sync::mpsc::channel();
        let (reply, canonical_candle_turn) = router.complete_stream_with_candle_prompt(
            &request, tx, Duration::ZERO, Some("[tool context]\n\nUser:\nExact_42".into()),
        ).await.unwrap();
        assert!(!canonical_candle_turn);
        assert_eq!(reply.provider_used.as_deref(), Some("mock_other"));
        assert_eq!(reply.text, request.prompt);
        assert_eq!(rx.recv().unwrap(), request.prompt);
    }

    #[test]
    fn canonical_candle_repair_does_not_depend_on_different_wire_bytes() {
        let request: CompletionRequest = serde_json::from_value(serde_json::json!({
            "prompt": "User:\nBonjour",
        })).unwrap();
        let same = request.prompt.clone();
        let (alternate, canonical) = candle_turn_request(&request, same.clone(), same.len());
        assert!(alternate.is_none());
        assert!(canonical);
        let (alternate, canonical) = candle_turn_request(&request, same.clone(), same.len() - 1);
        assert!(alternate.is_none());
        assert!(!canonical);

        let distinct = format!("[Tool context]\n\n{same}");
        let (alternate, canonical) = candle_turn_request(&request, distinct.clone(), distinct.len());
        assert_eq!(alternate.unwrap().prompt, distinct);
        assert!(canonical);
        let (alternate, canonical) = candle_turn_request(&request, distinct.clone(), distinct.len() - 1);
        assert!(alternate.is_none());
        assert!(!canonical);
    }

    #[test]
    fn embedded_prefix_budget_accounts_for_history_system_and_utf8() {
        let mut request: CompletionRequest = serde_json::from_value(serde_json::json!({
            "prompt": "[Runtime context]\n\nUser:\nÉté_42",
            "system_prompt": "Règles\n",
        })).unwrap();
        request.conversation = Some(vec![crate::ConversationMessage::user("Historique — outil".into())]);
        let before = format!("Règles\n\n{}", request.text_prompt());
        assert!(embedded_prefix_fits(&request, before.len()));
        assert!(!embedded_prefix_fits(&request, before.len() - 1));
    }

    #[test]
    fn studio_roles_use_code_route() {
        for role in ["studio_fullstack", "studio_frontend", "studio_backend", "studio_architect", "studio_integration", "studio_qa", "studio_project_manager"] {
            assert_eq!(agent_task_type_and_fallbacks(role).0, "code_generation");
        }
        assert_eq!(agent_task_type_and_fallbacks("conversation").0, "conversation");
    }

    #[test]
    fn effective_context_window_uses_the_code_route_override() {
        let mut config = RoutingConfig::default_config();
        config.set_primary_route(
            "code_generation",
            RouteEntry {
                provider: "ollama".into(),
                model: "qwen3.5:9b".into(),
                config: Some(serde_json::json!({"num_ctx": 12288})),
            },
        );
        let router = LLMRouter::new(config);
        assert_eq!(router.effective_context_window("ollama", "qwen3.5:9b"), Some(12288));
        assert_eq!(router.effective_context_window("openai", "gpt-x"), None);
    }

    /// Mock local provider for tests: returns a fixed response without calling any real model.
    struct MockLocalProvider {
        response_text: String,
    }

    #[async_trait]
    impl LLMProvider for MockLocalProvider {
        fn name(&self) -> &str {
            "mock_local"
        }
        fn is_available(&self) -> bool {
            true
        }
        fn is_local(&self) -> bool {
            true
        }
        async fn complete(
            &self,
            _request: &crate::provider::CompletionRequest,
            _timeout: Duration,
            _model_override: Option<&str>,
        ) -> Result<crate::provider::CompletionResponse, ProviderError> {
            Ok(crate::provider::CompletionResponse {
                text: self.response_text.clone(),
                usage: Some(TokenUsage {
                    prompt_tokens: 0,
                    completion_tokens: 1,
                }),
                model_used: "mock".into(),
                cost_usd: None,
                thinking: None,
                done_reason: None,
                eval_count: None,
                total_duration_ns: None,
                provider_used: None,
                ttft_ns: None,
                load_duration_ns: None,
                generation_duration_ns: None,
                prompt_eval_duration_ns: None,
                cached_prompt_tokens: None,
            })
        }
    }

    #[test]
    fn reload_routing_config_updates_primary_route() {
        let mut config = RoutingConfig::default_config();
        config.set_primary_route(
            "conversation",
            RouteEntry {
                provider: "akasha_embedded".into(),
                model: "default".into(),
                config: None,
            },
        );
        let router = LLMRouter::new(config);
        let mut new_config = RoutingConfig::default_config();
        new_config.set_primary_route(
            "conversation",
            RouteEntry {
                provider: "openrouter".into(),
                model: "qwen/test".into(),
                config: None,
            },
        );
        router.reload_routing_config(new_config);
        let route = router.primary_route_for_task_type("conversation");
        assert_eq!(
            route,
            Some(("openrouter".to_string(), "qwen/test".to_string()))
        );
    }

    #[test]
    fn studio_keeps_an_extra_usage_model_after_the_first_tool() {
        let route = |model: &str, window| crate::config::RouteEntry {
            provider: "ollama".into(),
            model: model.into(),
            config: Some(serde_json::json!({"num_ctx": window})),
        };
        let configured = [route("fallback", 16384)];
        let choice = route("chosen", 32768);
        let mut last = choice.clone();
        last.config = None;
        let next = studio_turn_preference(&configured, Some(&choice), Some(&last));
        assert_eq!(next.as_ref(), Some(&choice));
        last.model = "fallback".into();
        let fallback = studio_turn_preference(&configured, Some(&choice), Some(&last));
        assert_eq!(fallback.as_ref(), configured.first());
        last.model = "removed".into();
        assert_eq!(studio_turn_preference(&configured, None, Some(&last)), None);
    }

    #[test]
    fn new_usage_keeps_the_same_models_configured_context() {
        let mut config = RoutingConfig::default_config();
        config.task_types.insert("code_generation".into(), serde_json::from_value(serde_json::json!({
            "primary": {"provider":"ollama","model":"small","config":{"num_ctx":8192}}
        })).unwrap());
        config.task_types.insert("conversation".into(), serde_json::from_value(serde_json::json!({
            "primary": {"provider":"ollama","model":"small","config":[{"num_ctx":32768}]},
            "fallback": [{"provider":"other","model":"small","config":{"num_ctx":65536}}]
        })).unwrap());
        let router = LLMRouter::new(config.clone());
        let expected = configured_ollama_num_ctx("ollama", "small", &config.model_options).unwrap_or(32768);
        assert_eq!(router.window_for_new_ollama_route("small"), Some(expected));
        assert_eq!(router.ollama_windows_for_task("code_generation"), [("small".into(), Some(8192))]);
        config.model_options.insert("small".into(), serde_json::from_value(serde_json::json!({"num_ctx": 12288})).unwrap());
        assert_eq!(LLMRouter::new(config).window_for_new_ollama_route("small"), Some(12288));
    }

    #[test]
    fn private_drafts_follow_the_registered_ollama_transport() {
        use crate::provider::OllamaProvider;

        let mut router = LLMRouter::new(RoutingConfig::default_config());
        assert!(!router.supports_private_drafts("ollama", "local"));
        for (endpoint, allowed) in [
            ("http://127.0.0.1:11434", true),
            ("https://ollama.example.invalid", false),
            ("http://[::1]:11434", true),
        ] {
            router.register_provider(Arc::new(OllamaProvider::new(Some(endpoint.into()))));
            assert_eq!(router.supports_private_drafts("ollama", "local"), allowed);
        }
    }

    #[test]
    fn private_drafts_reject_cloud_names_even_on_loopback() {
        let mut router = LLMRouter::new(RoutingConfig::default_config());
        router.register_provider(Arc::new(crate::provider::OllamaProvider::new(None)));
        assert!(router.supports_private_drafts("ollama", "model:9b"));
        for name in ["model:cloud", "model:cloud-latest", "model:9b-cloud"] {
            assert!(!router.supports_private_drafts("ollama", name));
        }
        assert!(!router.supports_private_drafts("openai", "model:9b"));
    }

    #[test]
    fn prompt_planning_uses_only_enabled_routes_for_the_current_task() {
        let mut config = RoutingConfig::default_config();
        config.free_models.enabled = false;
        config.task_types.insert("conversation".into(), serde_json::from_value(serde_json::json!({
            "primary": {"provider":"openai","model":"large"},
            "fallback": [{"provider":"ollama","model":"local","config":[{"num_ctx":8192}]}]
        })).unwrap());
        config.task_types.insert("studio".into(), serde_json::from_value(serde_json::json!({
            "primary": {"provider":"ollama","model":"local","config":{"num_ctx":32768}}
        })).unwrap());
        config.global.enable_fallback = Some(true);
        let router = LLMRouter::new(config.clone());
        assert_eq!(router.ollama_windows_for_task("conversation"), [("local".into(), Some(8192))]);
        assert_eq!(router.ollama_windows_for_task("studio"), [("local".into(), Some(32768))]);
        config.global.enable_fallback = Some(false);
        assert!(LLMRouter::new(config).ollama_windows_for_task("conversation").is_empty());
    }

    #[tokio::test]
    async fn streaming_context_guard_skips_duplicate_routes_but_allows_a_larger_window() {
        struct Guarded(std::sync::Mutex<Vec<u32>>);
        #[async_trait]
        impl LLMProvider for Guarded {
            fn name(&self) -> &str { "guarded" }
            fn is_available(&self) -> bool { true }
            fn is_local(&self) -> bool { true }
            async fn complete(&self, request: &CompletionRequest, timeout: Duration, model: Option<&str>)
                -> Result<CompletionResponse, ProviderError> {
                self.0.lock().unwrap().push(request.num_ctx.unwrap());
                request.bounded_context()?;
                MockLocalProvider { response_text: "answer".into() }
                    .complete(request, timeout, model).await
            }
        }
        let route = |size| RouteEntry {
            provider: "guarded".into(), model: "same-model".into(),
            config: Some(serde_json::json!({"num_ctx":size})),
        };
        let request: CompletionRequest = serde_json::from_value(serde_json::json!({
            "prompt": "x".repeat(30_000), "preferred_task_type": "conversation",
        })).unwrap();
        for enabled in [false, true] {
            let mut config = RoutingConfig::default_config();
            config.global.enable_fallback = Some(enabled);
            config.task_types.insert("conversation".into(), TaskTypeConfig {
                primary: Some(route(8192)), fallback: vec![route(8192), route(16384)], constraints: None,
            });
            let mut router = LLMRouter::new(config);
            let provider = Arc::new(Guarded(std::sync::Mutex::new(Vec::new())));
            router.register_provider(provider.clone());
            let (tx, rx) = std::sync::mpsc::channel();
            let result = router.complete_stream(&request, tx).await;
            if enabled {
                assert_eq!(result.unwrap().text, "answer");
                assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["answer"]);
                assert_eq!(*provider.0.lock().unwrap(), [8192, 16384]);
            } else {
                assert!(result.unwrap_err().contains("context_window_preflight_rejected"));
                assert!(rx.try_recv().is_err());
                assert_eq!(*provider.0.lock().unwrap(), [8192]);
            }
        }
    }

    #[tokio::test]
    async fn router_complete_uses_registered_local_provider() {
        for retries in [0, 2] {
            let mut config = RoutingConfig::default_config();
            config.global.default_max_retries = Some(retries);
            let mut router = LLMRouter::new(config);
            let mock_text = "mock local model reply";
            router.register_provider(Arc::new(MockLocalProvider {
                response_text: mock_text.to_string(),
            }));
            router.set_primary_route(
                "conversation",
                RouteEntry {
                    provider: "mock_local".into(),
                    model: "default".into(),
                    config: None,
                },
            );
            let request = CompletionRequest {
                prompt: "Hello".into(),
                max_tokens: Some(10),
                temperature: Some(0.0),
                preferred_task_type: Some("conversation".into()),
                system_prompt: None,
                conversation: None,
                tools: None,
                require_tool: false,
                image_data_urls: None,
                top_p: None,
                top_k: None,
                frequency_penalty: None,
                presence_penalty: None,
                repeat_penalty: None,
                num_ctx: None,
                num_gpu: None,
                thinking_level: None,
            };
            let response = router
                .complete(&request)
                .await
                .expect("complete should succeed");
            assert_eq!(response.text, mock_text);
            assert_eq!(response.model_used, "mock");
        }
    }

    #[test]
    fn router_with_embedded_registered_reports_embedded_available() {
        let config = RoutingConfig::default_config();
        let mut router = LLMRouter::new(config);
        router.register_provider(Arc::new(crate::provider::AkashaEmbeddedProvider::new()));
        #[cfg(feature = "embedded")]
        assert_eq!(
            router.embedded_available(),
            akasha_embedded_llm::EmbeddedLlm::is_available(),
        );
        #[cfg(not(feature = "embedded"))]
        assert!(!router.embedded_available());
    }

    #[test]
    fn resolve_preferred_task_type_research_falls_back_to_scientific_analysis() {
        let mut config = RoutingConfig::default_config();
        config.task_types.insert(
            "scientific_analysis".into(),
            crate::config::TaskTypeConfig {
                primary: Some(RouteEntry {
                    provider: "openai".into(),
                    model: "gpt-4".into(),
                    config: None,
                }),
                fallback: vec![],
                constraints: None,
            },
        );
        assert_eq!(
            resolve_preferred_task_type("research", &config),
            "scientific_analysis"
        );
    }

    #[test]
    fn resolve_preferred_task_type_research_uses_explicit_research_route() {
        let mut config = RoutingConfig::default_config();
        config.task_types.insert(
            "research".into(),
            crate::config::TaskTypeConfig {
                primary: Some(RouteEntry {
                    provider: "ollama".into(),
                    model: "llama3.2".into(),
                    config: None,
                }),
                fallback: vec![],
                constraints: None,
            },
        );
        assert_eq!(resolve_preferred_task_type("research", &config), "research");
    }

    #[test]
    fn router_resolve_task_type_conversation_returns_conversation() {
        let config = RoutingConfig::default_config();
        let router = LLMRouter::new(config);
        assert_eq!(
            router.resolve_task_type_for_agent("conversation"),
            "conversation"
        );
    }

    #[test]
    fn router_routes_by_category_contains_orchestrator_when_configured() {
        // The decomposer uses routes_by_category() to check for an "orchestrator" route
        // and sets preferred_task_type: "orchestrator" when found (0.7.0 feature).
        let mut config = RoutingConfig::default_config();
        config.task_types.insert(
            "orchestrator".into(),
            crate::config::TaskTypeConfig {
                primary: Some(RouteEntry {
                    provider: "openai".into(),
                    model: "gpt-4o-mini".into(),
                    config: None,
                }),
                fallback: vec![],
                constraints: None,
            },
        );
        let router = LLMRouter::new(config);
        let routes = router.routes_by_category();
        assert!(
            routes.contains_key("orchestrator"),
            "routes_by_category must expose the 'orchestrator' route when it is configured"
        );
    }

    #[test]
    fn router_routes_by_category_no_orchestrator_in_default_config() {
        // Without an explicit "orchestrator" task_type, the decomposer falls back to
        // "system" for backward compatibility (pre-0.7.0 llm_router.yaml).
        let config = RoutingConfig::default_config();
        let router = LLMRouter::new(config);
        let routes = router.routes_by_category();
        assert!(
            !routes.contains_key("orchestrator"),
            "default config must NOT have an 'orchestrator' route; decomposer falls back to 'system'"
        );
    }
    struct RecordingModelProvider(Arc<std::sync::Mutex<Vec<String>>>);
    #[async_trait]
    impl LLMProvider for RecordingModelProvider {
        fn name(&self)->&str {"mock_local"}
        fn is_available(&self)->bool {true}
        fn is_local(&self)->bool {true}
        async fn complete(&self, request:&CompletionRequest, timeout:Duration, model:Option<&str>)->Result<crate::provider::CompletionResponse,ProviderError> {
            self.0.lock().unwrap().push(model.unwrap_or_default().into());
            assert_eq!(request.num_ctx,Some(4096));
            let mut response=MockLocalProvider{response_text:"selected response".into()}.complete(request,timeout,model).await?;
            response.model_used=model.unwrap_or_default().into(); Ok(response)
        }
    }
    #[tokio::test]
    async fn selected_stream_uses_exact_model_and_never_falls_back() {
        let calls=Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut router=LLMRouter::new(RoutingConfig::default_config());
        router.register_provider(Arc::new(RecordingModelProvider(calls.clone())));
            let request = CompletionRequest {
                prompt: "Hello".into(),
                max_tokens: Some(10),
                temperature: Some(0.0),
                preferred_task_type: Some("conversation".into()),
                system_prompt: None,
                conversation: None,
                tools: None,
                require_tool: false,
                image_data_urls: None,
                top_p: None,
                top_k: None,
                frequency_penalty: None,
                presence_penalty: None,
                repeat_penalty: None,
                num_ctx: None,
                num_gpu: None,
                thinking_level: None,
            };
        let (tx,rx)=std::sync::mpsc::channel();
        let route=RouteEntry{provider:"mock_local".into(),model:"chosen-v2".into(),config:Some(serde_json::json!({"num_ctx":4096}))};
        let response=router.complete_stream_for_entry(&request,&route,tx).await.unwrap();
        assert_eq!(response.model_used,"chosen-v2"); assert_eq!(rx.recv().unwrap(),"selected response");
        assert_eq!(*calls.lock().unwrap(),vec!["chosen-v2"]);
        let (tx,_)=std::sync::mpsc::channel();
        let missing=RouteEntry{provider:"unregistered".into(),..route};
        assert!(router.complete_stream_for_entry(&request,&missing,tx).await.is_err());
        assert_eq!(calls.lock().unwrap().len(),1);
    }

}

#[path = "free_routing.rs"]
mod free_routing;

fn ollama_model_missing(entries: &[serde_json::Value], model: &str) -> bool {
    fn normalized(name: &str) -> String {
        let name = name.strip_prefix("registry.ollama.ai/library/").unwrap_or(name);
        if name.rsplit('/').next().is_some_and(|tail| tail.contains(':')) {
            name.to_owned()
        } else {
            format!("{name}:latest")
        }
    }
    let requested = normalized(model);
    !entries.iter().any(|entry| {
        entry["name"].as_str().or_else(|| entry["model"].as_str())
            .is_some_and(|name| normalized(name) == requested)
    })
}

#[cfg(test)]
mod ollama_startup_tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn reused_status_transport_still_detects_eviction() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = LLMRouter::new(serde_json::from_value(json!({
            "providers": {"ollama": {"base_url":base}}
        })).unwrap());
        let server = tokio::spawn(async move {
            for body in [r#"{"models":[{"name":"demo:latest"}]}"#, r#"{"models":[]}"#] {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                assert!(line.starts_with("GET /api/ps "));
                while line != "\r\n" {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                reader.get_mut().write_all(response.as_bytes()).await.unwrap();
            }
        });
        assert!(!router.ollama_model_is_cold("ollama", "demo").await);
        assert!(router.ollama_model_is_cold("ollama", "demo").await);
        server.await.unwrap();
    }

    #[test]
    fn startup_probe_distinguishes_the_requested_model_from_other_loaded_models() {
        let loaded = [json!({"model":"registry.ollama.ai/library/qwen3:latest"}), json!({"name":"nomic-embed-text:latest"})];
        assert!(!ollama_model_missing(&loaded, "qwen3"));
        assert!(ollama_model_missing(&loaded, "qwen3:8b"));
        assert!(ollama_model_missing(&[], "qwen3"));
    }
}
