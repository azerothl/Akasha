//! Routing config — load from YAML, task_type -> primary + fallback_chain.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Per-model metadata from Ollama /api/show (context max, num_ctx, family, etc.).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelOption {
    pub context_length_max: Option<u64>,
    pub num_ctx: Option<u64>,
    pub family: Option<String>,
    pub parameter_size: Option<String>,
    #[serde(default)]
    pub capabilities: Option<Vec<String>>,
    pub modified_at: Option<String>,
    /// Extra fields from Ollama show (e.g. details, parameters preview).
    #[serde(default)]
    pub extra: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutingConfig {
    #[serde(default)]
    pub free_models: crate::free_models::FreeModeConfig,
    #[serde(default)]
    pub global: GlobalConfig,
    #[serde(default)]
    pub task_types: HashMap<String, TaskTypeConfig>,
    #[serde(default)]
    pub providers: HashMap<String, ProviderConfig>,
    /// Optional per-model metadata (from Ollama show); used by CLI/config, router ignores.
    #[serde(default)]
    pub model_options: HashMap<String, ModelOption>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GlobalConfig {
    pub enable_metrics: Option<bool>,
    pub enable_fallback: Option<bool>,
    pub default_timeout_secs: Option<u64>,
    pub default_max_retries: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskTypeConfig {
    pub primary: Option<RouteEntry>,
    #[serde(default)]
    pub fallback: Vec<RouteEntry>,
    #[serde(default)]
    pub constraints: Option<RouteConstraints>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteEntry {
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub config: Option<serde_json::Value>,
}

impl RouteEntry {
    /// Extract model config from serde_json::Value and apply to CompletionRequest.
    /// Supports: temperature, top_p, top_k, frequency_penalty, presence_penalty, repeat_penalty,
    /// num_ctx, num_gpu, max_tokens, thinking_level.
    pub fn apply_config_to_request(&self, request: &mut crate::provider::CompletionRequest) {
        if let Some(ref config) = self.config {
            // Accept both YAML styles:
            // 1) config: { max_tokens: 40960, temperature: 0.7 }
            // 2) config: [ { max_tokens: 40960 }, { temperature: 0.7 } ]
            // The second style is not ideal, but we support it for backward compatibility.
            let get_value = |key: &str| -> Option<&serde_json::Value> {
                match config {
                    serde_json::Value::Object(map) => map.get(key),
                    serde_json::Value::Array(arr) => arr.iter().find_map(|item| item.get(key)),
                    _ => None,
                }
            };

            if let Some(temp) = get_value("temperature").and_then(|v| v.as_f64()) {
                request.temperature = Some(temp as f32);
            }
            if let Some(tp) = get_value("top_p").and_then(|v| v.as_f64()) {
                request.top_p = Some(tp as f32);
            }
            if let Some(tk) = get_value("top_k").and_then(|v| v.as_u64()) {
                request.top_k = Some(tk.min(u32::MAX as u64) as u32);
            }
            if let Some(fp) = get_value("frequency_penalty").and_then(|v| v.as_f64()) {
                request.frequency_penalty = Some(fp as f32);
            }
            if let Some(pp) = get_value("presence_penalty").and_then(|v| v.as_f64()) {
                request.presence_penalty = Some(pp as f32);
            }
            if let Some(rp) = get_value("repeat_penalty").and_then(|v| v.as_f64()) {
                request.repeat_penalty = Some(rp as f32);
            }
            if let Some(nc) = get_value("num_ctx")
                .or_else(|| (!self.provider.eq_ignore_ascii_case("ollama")).then(|| get_value("context_length")).flatten())
                .and_then(|v| v.as_u64()).filter(|n| *n > 0) {
                request.num_ctx = Some(nc.min(u32::MAX as u64) as u32);
            }
            if let Some(ng) = get_value("num_gpu").and_then(|v| v.as_u64()) {
                request.num_gpu = Some(ng.min(u32::MAX as u64) as u32);
            }
            // Accept both max_tokens (preferred) and max_token (legacy typo).
            if let Some(mt) = get_value("max_tokens")
                .and_then(|v| v.as_u64())
                .or_else(|| get_value("max_token").and_then(|v| v.as_u64()))
            {
                request.max_tokens = Some(mt.min(u32::MAX as u64) as u32);
            }
            if let Some(level) = get_value("thinking_level")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                request.thinking_level = Some(level.to_string());
            }
        }
    }
}

/// Explicit allocation only. Native model capacity is not an allocation request.
pub fn configured_ollama_num_ctx(provider: &str, model: &str, model_options: &HashMap<String, ModelOption>) -> Option<u32> {
    if !provider.eq_ignore_ascii_case("ollama") { return None; }
    let key = model.trim();
    model_options.get(key).or_else(|| model_options.get(&format!("ollama/{key}")))
        .and_then(|options| options.num_ctx).filter(|value| *value > 0)
        .or_else(|| std::env::var("AKASHA_OLLAMA_NUM_CTX").ok()?.parse::<u64>().ok().filter(|value| *value >= 512))
        .map(|value| value.min(u32::MAX as u64) as u32)
}

/// Legacy synchronous estimate for callers without runtime metadata.
/// Completion preparation uses explicit settings only, then discovers Ollama's allocation.
pub fn resolve_ollama_num_ctx(
    provider: &str,
    model: &str,
    model_options: &HashMap<String, ModelOption>,
) -> Option<u32> {
    if !provider.eq_ignore_ascii_case("ollama") {
        return None;
    }
    if let Some(explicit) = configured_ollama_num_ctx(provider, model, model_options) { return Some(explicit); }
    let cap = std::env::var("AKASHA_OLLAMA_NUM_CTX")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&n| n >= 512)
        .unwrap_or(8192);
    let key = model.trim();
    let opt = model_options
        .get(key)
        .or_else(|| model_options.get(&format!("ollama/{key}")));
    if let Some(o) = opt {
        if let Some(max) = o.context_length_max.filter(|&n| n > 0) {
            return Some(max.min(cap).min(u32::MAX as u64) as u32);
        }
    }
    // Heuristic: mid/large local models benefit from an explicit 8k window in Akasha.
    let m = key.to_ascii_lowercase();
    let looks_tiny = m.contains("tinyllama")
        || m.contains("smollm")
        || m.contains(":0.5b")
        || m.contains(":0.6b")
        || m.contains(":1b")
        || m.contains("-1b")
        || m.contains(":1.5b");
    if looks_tiny {
        return None;
    }
    Some(cap.min(u32::MAX as u64) as u32)
}

/// Apply route config, then explicit model_options / environment allocation when unset.
/// Caller-provided `thinking_level` (e.g. compact local `off`) wins over route YAML.
pub fn prepare_ollama_request(
    entry: &RouteEntry,
    request: &mut crate::provider::CompletionRequest,
    model_options: &HashMap<String, ModelOption>,
) {
    let caller_budget = request.max_tokens;
    let caller_thinking = request.thinking_level.clone();
    let caller_num_ctx = request.num_ctx;
    entry.apply_config_to_request(request);
    // Keep the historical short-answer ceiling on all providers. Longer
    // tool-free replies also have a per-call ceiling on local Ollama routes.
    let bounded_answer = request.preferred_task_type.as_deref() == Some("conversation")
        && caller_thinking.as_deref() == Some("off")
        && request.tools.as_ref().is_none_or(Vec::is_empty)
        && caller_budget.is_some_and(|budget| {
            if budget <= 256 {
                return true;
            }
            let model = entry.model.to_ascii_lowercase();
            !request.require_tool
                && entry.provider.eq_ignore_ascii_case("ollama")
                && !model.contains(":cloud")
                && !model.ends_with("-cloud")
        });
    if bounded_answer || request.preferred_task_type.as_deref() == Some("system") {
        if let Some(limit) = caller_budget {
            request.max_tokens = Some(request.max_tokens.unwrap_or(limit).min(limit));
        }
    }
    let route_window = request.num_ctx;
    if let Some(t) = caller_thinking {
        request.thinking_level = Some(t);
    }
    if caller_num_ctx.is_some() {
        request.num_ctx = caller_num_ctx;
    } else if request.num_ctx.is_none() {
        if let Some(nc) = configured_ollama_num_ctx(&entry.provider, &entry.model, model_options) {
            request.num_ctx = Some(nc);
        }
    }
    // Remote budgets belong to a specific provider/model pair. A bare
    // Ollama key (or the local machine's hardware) cannot describe it.
    if !entry.provider.eq_ignore_ascii_case("ollama") {
        let declared = model_options.get(&format!("{}/{}", entry.provider, entry.model))
            .and_then(|o| o.context_length_max).filter(|n| *n > 0)
            .map(|n| n.min(u32::MAX as u64) as u32);
        for limit in [declared, route_window].into_iter().flatten() {
            request.num_ctx = Some(request.num_ctx.map_or(limit, |n| n.min(limit)));
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteConstraints {
    pub max_cost_per_request: Option<f64>,
    pub max_latency_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub api_key_ref: Option<String>,
    pub base_url: Option<String>,
    pub organization: Option<String>,
    pub version: Option<String>,
    #[serde(default)]
    pub always_available: Option<bool>,
    /// Optional site URL for OpenRouter (HTTP-Referer header).
    #[serde(default)]
    pub site_url: Option<String>,
    /// Optional app/site name for OpenRouter (X-OpenRouter-Title header).
    #[serde(default)]
    pub app_title: Option<String>,
}

impl Default for TaskTypeConfig {
    fn default() -> Self {
        Self {
            primary: None,
            fallback: vec![],
            constraints: None,
        }
    }
}

impl RoutingConfig {
    pub fn load_from_path(path: &Path) -> anyhow::Result<Self> {
        let s = std::fs::read_to_string(path)?;
        Self::from_yaml_str(&s)
    }

    pub fn from_yaml_str(s: &str) -> anyhow::Result<Self> {
        let config: Self = serde_yaml::from_str(s)?;
        Ok(config)
    }

    /// Default routing: embedded model (akasha_embedded) as primary for all task types.
    /// Users can switch to Ollama/OpenAI/etc. via `akasha config models set <category> <provider> <model>`.
    pub fn default_config() -> Self {
        let internal = RouteEntry {
            provider: "akasha_embedded".into(),
            model: "default".into(),
            config: None,
        };
        let fallback_entry = RouteEntry {
            provider: "akasha_core".into(),
            model: "core".into(),
            config: None,
        };
        let mut task_types = HashMap::new();
        for name in ["conversation", "code_generation", "system_diagnostic", "system"] {
            task_types.insert(
                name.into(),
                TaskTypeConfig {
                    primary: Some(internal.clone()),
                    fallback: vec![fallback_entry.clone()],
                    constraints: None,
                },
            );
        }
        Self {
            global: GlobalConfig {
                enable_metrics: Some(true),
                enable_fallback: Some(true),
                default_timeout_secs: Some(300),
                default_max_retries: Some(2),
            },
            free_models: Default::default(),
            task_types,
            providers: HashMap::new(),
            model_options: HashMap::new(),
        }
    }

    pub fn save_to_path(&self, path: &Path) -> anyhow::Result<()> {
        let s = serde_yaml::to_string(self)?;
        std::fs::write(path, s)?;
        Ok(())
    }

    pub fn get_route(&self, task_type: &str) -> Option<&TaskTypeConfig> {
        self.task_types.get(task_type)
    }

    /// Set the primary provider/model for a task type (e.g. from TUI or API). Creates the entry if missing.
    /// If there was already a primary, it is moved to the front of the fallback list (no duplicate added if already present).
    pub fn set_primary_route(&mut self, task_type: &str, entry: RouteEntry) {
        let tt = self.task_types.entry(task_type.to_string()).or_insert_with(|| TaskTypeConfig {
            primary: None,
            fallback: vec![
                RouteEntry { provider: "akasha_embedded".into(), model: "default".into(), config: None },
                RouteEntry { provider: "akasha_core".into(), model: "core".into(), config: None },
            ],
            constraints: None,
        });
        if let Some(old) = tt.primary.take() {
            if old != entry {
                let already_in_fallback = tt.fallback.iter().any(|e| e.provider == old.provider && e.model == old.model);
                if !already_in_fallback {
                    tt.fallback.insert(0, old);
                }
            }
        }
        tt.primary = Some(entry);
    }

    /// Append a provider/model to the fallback chain for a task type (creates entry if missing).
    pub fn add_fallback_route(&mut self, task_type: &str, entry: RouteEntry) {
        let tt = self.task_types.entry(task_type.to_string()).or_insert_with(|| TaskTypeConfig {
            primary: None,
            fallback: vec![
                RouteEntry { provider: "akasha_embedded".into(), model: "default".into(), config: None },
                RouteEntry { provider: "akasha_core".into(), model: "core".into(), config: None },
            ],
            constraints: None,
        });
        if tt.primary.as_ref() == Some(&entry) {
            return;
        }
        if tt
            .fallback
            .iter()
            .any(|e| e.provider == entry.provider && e.model == entry.model)
        {
            return;
        }
        tt.fallback.push(entry);
    }

    /// Collect all (provider, model) from routing config for listing in UI.
    pub fn list_models_by_provider(&self) -> std::collections::HashMap<String, Vec<String>> {
        let mut by_provider: HashMap<String, HashSet<String>> = HashMap::new();
        for tc in self.task_types.values() {
            if let Some(ref p) = tc.primary {
                by_provider
                    .entry(p.provider.clone())
                    .or_default()
                    .insert(p.model.clone());
            }
            for entry in &tc.fallback {
                by_provider
                    .entry(entry.provider.clone())
                    .or_default()
                    .insert(entry.model.clone());
            }
        }
        for model_name in self.model_options.keys() {
            by_provider
                .entry("ollama".to_string())
                .or_default()
                .insert(model_name.clone());
        }
        by_provider
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect::<Vec<_>>()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::CompletionRequest;

    fn empty_request() -> CompletionRequest {
        CompletionRequest {
            require_tool: false,
            conversation: None,
            tools: None,
            prompt: "test".into(),
            max_tokens: None,
            temperature: None,
            top_p: None,
            top_k: None,
            frequency_penalty: None,
            presence_penalty: None,
            repeat_penalty: None,
            num_ctx: None,
            num_gpu: None,
            thinking_level: None,
            preferred_task_type: None,
            system_prompt: None,
            image_data_urls: None,
        }
    }

    fn route_entry_with_config(config_json: serde_json::Value) -> RouteEntry {
        RouteEntry {
            provider: "ollama".into(),
            model: "test".into(),
            config: Some(config_json),
        }
    }

    #[test]
    fn apply_config_max_tokens_normal_value() {
        let entry = route_entry_with_config(serde_json::json!({ "max_tokens": 4096u64 }));
        let mut req = empty_request();
        entry.apply_config_to_request(&mut req);
        assert_eq!(req.max_tokens, Some(4096));
    }

    #[test]
    fn apply_config_max_tokens_clamps_at_u32_max() {
        // Values above u32::MAX must be clamped to u32::MAX, not truncate/wrap.
        let large: u64 = u32::MAX as u64 + 1;
        let entry = route_entry_with_config(serde_json::json!({ "max_tokens": large }));
        let mut req = empty_request();
        entry.apply_config_to_request(&mut req);
        assert_eq!(req.max_tokens, Some(u32::MAX),
            "max_tokens exceeding u32::MAX must clamp to u32::MAX, not truncate");
    }

    #[test]
    fn apply_config_top_k_clamps_at_u32_max() {
        let large: u64 = u32::MAX as u64 + 100;
        let entry = route_entry_with_config(serde_json::json!({ "top_k": large }));
        let mut req = empty_request();
        entry.apply_config_to_request(&mut req);
        assert_eq!(req.top_k, Some(u32::MAX),
            "top_k exceeding u32::MAX must clamp to u32::MAX");
    }

    #[test]
    fn apply_config_num_ctx_clamps_at_u32_max() {
        let large: u64 = u32::MAX as u64 + 1;
        let entry = route_entry_with_config(serde_json::json!({ "num_ctx": large }));
        let mut req = empty_request();
        entry.apply_config_to_request(&mut req);
        assert_eq!(req.num_ctx, Some(u32::MAX),
            "num_ctx exceeding u32::MAX must clamp to u32::MAX");
    }

    #[test]
    fn apply_config_num_gpu_clamps_at_u32_max() {
        let large: u64 = u32::MAX as u64 + 1;
        let entry = route_entry_with_config(serde_json::json!({ "num_gpu": large }));
        let mut req = empty_request();
        entry.apply_config_to_request(&mut req);
        assert_eq!(req.num_gpu, Some(u32::MAX),
            "num_gpu exceeding u32::MAX must clamp to u32::MAX");
    }

    #[test]
    fn apply_config_normal_values_not_clamped() {
        let entry = route_entry_with_config(serde_json::json!({
            "max_tokens": 8192,
            "top_k": 40,
            "num_ctx": 4096,
            "num_gpu": 32
        }));
        let mut req = empty_request();
        entry.apply_config_to_request(&mut req);
        assert_eq!(req.max_tokens, Some(8192));
        assert_eq!(req.top_k, Some(40));
        assert_eq!(req.num_ctx, Some(4096));
        assert_eq!(req.num_gpu, Some(32));
    }

    #[test]
    fn apply_config_accepts_array_style_config() {
        // Backward-compat: config as array of objects
        let entry = route_entry_with_config(serde_json::json!([
            { "max_tokens": 2048 },
            { "temperature": 0.7 }
        ]));
        let mut req = empty_request();
        entry.apply_config_to_request(&mut req);
        assert_eq!(req.max_tokens, Some(2048));
        assert_eq!(req.temperature, Some(0.7f32));
    }

    #[test]
    fn add_fallback_route_dedupes() {
        let mut cfg = RoutingConfig::default_config();
        let entry = RouteEntry {
            provider: "ollama".into(),
            model: "llama3.2".into(),
            config: None,
        };
        cfg.add_fallback_route("conversation", entry.clone());
        cfg.add_fallback_route("conversation", entry);
        let tt = cfg.get_route("conversation").unwrap();
        assert_eq!(
            tt.fallback
                .iter()
                .filter(|e| e.provider == "ollama" && e.model == "llama3.2")
                .count(),
            1
        );
    }

    #[test]
    fn resolve_ollama_num_ctx_defaults_8k_for_mid_models() {
        let opts = HashMap::new();
        assert_eq!(
            resolve_ollama_num_ctx("ollama", "qwen3.5:9b", &opts),
            Some(8192)
        );
        assert_eq!(resolve_ollama_num_ctx("ollama", "tinyllama", &opts), None);
        assert_eq!(resolve_ollama_num_ctx("openai", "gpt-4o", &opts), None);
    }

    #[test]
    fn background_model_budget_is_a_ceiling() {
        let mut req = empty_request();
        req.preferred_task_type = Some("system".into());
        req.max_tokens = Some(256);
        let mut entry = RouteEntry {
            provider: "ollama".into(),
            model: "test".into(),
            config: Some(serde_json::json!({"max_tokens": 2048})),
        };
        prepare_ollama_request(&entry, &mut req, &HashMap::new());
        assert_eq!(req.max_tokens, Some(256));
        req.preferred_task_type = Some("conversation".into());
        req.thinking_level = Some("off".into());
        prepare_ollama_request(&entry, &mut req, &HashMap::new());
        assert_eq!(req.max_tokens, Some(256));
        entry.config = Some(serde_json::json!({"max_tokens": 64}));
        prepare_ollama_request(&entry, &mut req, &HashMap::new());
        assert_eq!(req.max_tokens, Some(64));
    }

    #[test]
    fn local_ollama_answer_budget_is_per_call_and_never_raises_the_route_limit() {
        let entry = route_entry_with_config(serde_json::json!({
            "max_tokens": 4096, "thinking_level": "medium"
        }));
        for (budget, expected) in [
            (Some(512), 512),
            (Some(3200), 3200),
            (None, 4096),
            (Some(8192), 4096),
        ] {
            let mut req = empty_request();
            req.preferred_task_type = Some("conversation".into());
            req.thinking_level = Some("off".into());
            req.max_tokens = budget;
            prepare_ollama_request(&entry, &mut req, &HashMap::new());
            assert_eq!(req.max_tokens, Some(expected));
            assert_eq!(req.thinking_level.as_deref(), Some("off"));
        }
    }

    #[test]
    fn longer_answer_ceiling_is_limited_to_tool_free_local_ollama_with_thinking_off() {
        let mut entry = route_entry_with_config(serde_json::json!([{"max_token": 4096}]));
        let mut base = empty_request();
        base.preferred_task_type = Some("conversation".into());
        base.thinking_level = Some("off".into());
        base.tools = Some(vec![]);
        base.max_tokens = Some(512);
        let budget = |entry: &RouteEntry, mut req: CompletionRequest| {
            prepare_ollama_request(entry, &mut req, &HashMap::new());
            req.max_tokens
        };
        assert_eq!(budget(&entry, base.clone()), Some(512));
        for req in [
            CompletionRequest {
                tools: Some(vec![serde_json::json!({"name":"read"})]),
                ..base.clone()
            },
            CompletionRequest { require_tool: true, ..base.clone() },
            CompletionRequest { thinking_level: Some("high".into()), ..base.clone() },
            CompletionRequest { thinking_level: None, ..base.clone() },
            CompletionRequest { preferred_task_type: Some("coding".into()), ..base.clone() },
        ] {
            assert_eq!(budget(&entry, req), Some(4096));
        }
        for (provider, model) in [
            ("ollama", "test:cloud"),
            ("ollama", "test:9b-cloud"),
            ("openai", "test"),
        ] {
            entry.provider = provider.into();
            entry.model = model.into();
            assert_eq!(budget(&entry, base.clone()), Some(4096));
            let short = CompletionRequest { max_tokens: Some(256), ..base.clone() };
            assert_eq!(budget(&entry, short), Some(256));
        }
    }

    #[test]
    fn prepare_ollama_request_preserves_caller_thinking_off() {
        let entry = route_entry_with_config(serde_json::json!({
            "thinking_level": "medium",
            "num_ctx": 4096
        }));
        let mut req = empty_request();
        req.thinking_level = Some("off".into());
        prepare_ollama_request(&entry, &mut req, &HashMap::new());
        assert_eq!(req.thinking_level.as_deref(), Some("off"));
        assert_eq!(req.num_ctx, Some(4096));
    }

    #[test]
    fn remote_limit_is_scoped_to_the_provider_and_capped_by_the_declared_window() {
        let options: HashMap<String, ModelOption> = serde_json::from_value(serde_json::json!({
            "test": {"num_ctx":4096}, "openrouter/test": {"context_length_max":16384}
        })).unwrap();
        let mut entry = RouteEntry { provider:"openrouter".into(), model:"test".into(),
            config:Some(serde_json::json!([{"context_length":32768}])) };
        let mut request = empty_request();
        prepare_ollama_request(&entry, &mut request, &options);
        assert_eq!(request.num_ctx, Some(16384));
        request.num_ctx = Some(8192);
        prepare_ollama_request(&entry, &mut request, &options);
        assert_eq!(request.num_ctx, Some(8192));
        entry.provider = "openai".into();
        entry.config = None;
        request.num_ctx = None;
        prepare_ollama_request(&entry, &mut request, &options);
        assert_eq!(request.num_ctx, None);
    }

    #[test]
    fn explicit_large_context_is_not_capped_by_the_old_default() {
        let options: HashMap<String, ModelOption> = serde_json::from_value(serde_json::json!({
            "test": {"num_ctx":32768,"context_length_max":131072}
        })).unwrap();
        assert_eq!(configured_ollama_num_ctx("ollama", "test", &options), Some(32768));
        let entry = RouteEntry { provider:"ollama".into(), model:"test".into(), config:None };
        let mut request = empty_request();
        prepare_ollama_request(&entry, &mut request, &options);
        assert_eq!(request.num_ctx, Some(32768));
    }
}
