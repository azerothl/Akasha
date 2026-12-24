//! Embedded LLM: Candle (Qwen3), Baguettotron, or llama-cpp-4 (GGUF).
//!
//! See `spec/34_embedded_small_model.md` and `spec/dev/roadmap/embedded-llama-cpp-rfc.md`.

#[cfg(feature = "baguettotron")]
mod baguettotron;
#[cfg(all(feature = "llama-cpp", feature = "download"))]
pub mod calibrate;
#[cfg(feature = "candle")]
mod candle_backend;
pub mod capabilities;
pub mod config;
#[cfg(feature = "download")]
pub mod download;
pub mod hardware;
#[cfg(feature = "llama-cpp")]
mod llama_cpp_backend;
pub mod profiles;
pub mod runtime;

use once_cell::sync::Lazy;
use std::sync::{Mutex, RwLock};

static INFERENCE_MUTEX: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));
static RESOLVED_BACKEND: Lazy<RwLock<Option<config::ResolvedBackend>>> =
    Lazy::new(|| RwLock::new(None));

pub type Result<T> = std::result::Result<T, EmbeddedLlmError>;

#[derive(Debug, thiserror::Error)]
pub enum EmbeddedLlmError {
    #[error("embedded LLM not available on this platform")]
    UnsupportedPlatform,
    #[error("model load failed: {0}")]
    Load(String),
    #[error("inference failed: {0}")]
    Inference(String),
    #[error("configuration error: {0}")]
    Config(String),
}

/// Token and timing measurements available from the embedded inference backend.
#[derive(Debug, Clone, Default)]
pub struct EmbeddedInferenceMetrics {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub ttft_ns: Option<u64>,
    pub load_duration_ns: Option<u64>,
    pub generation_duration_ns: Option<u64>,
    pub total_duration_ns: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct EmbeddedCompletion {
    pub text: String,
    pub metrics: EmbeddedInferenceMetrics,
}

/// Public status snapshot for `/api/router/embedded-status`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct EmbeddedStatus {
    pub embedded_available: bool,
    pub embedded_loaded: bool,
    pub backend: Option<String>,
    pub device: Option<String>,
    pub model_path: Option<String>,
    pub compiled_backends: Vec<String>,
    pub hint: String,
    /// llama-cpp feature compiled into this binary.
    pub llama_cpp_compiled: bool,
    /// A GGUF file exists at the resolved path.
    pub gguf_present: bool,
    /// Chat can proceed (backend resolves, possibly Candle fallback).
    pub ready_for_chat: bool,
    /// Recommended CLI/API action when GGUF missing on CUDA builds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// Static hardware tier (`cpu_only`, `gpu_low_4gb`, …).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hardware_tier: Option<String>,
    /// Model id recommended by static profile or calibration.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recommended_model_id: Option<String>,
    /// Active engine policy (`llama_cpp_cpu` / `llama_cpp_cuda`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_engine_policy: Option<String>,
    /// Whether micro-bench calibration completed (`embedded_runtime.json`).
    pub calibration_done: bool,
    /// Last calibration winner tok/s.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_bench_tok_per_s: Option<f64>,
    /// Active manifest model id (runtime or first GGUF on disk).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_model_id: Option<String>,
    /// User-facing engine mode: `auto`, `cpu`, or `cuda`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_mode: Option<String>,
    /// Effective GPU layer offload count for llama-cpp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n_gpu_layers: Option<u32>,
}

#[derive(Clone)]
pub struct EmbeddedLlm {
    require_full_prompt: bool,
}

impl EmbeddedLlm {
    pub fn new() -> Self {
        Self {
            require_full_prompt: false,
        }
    }

    /// Require the GGUF backend to admit the complete tokenized prompt.
    /// This is per instance/request, never a global environment change.
    pub fn with_full_prompt_required(mut self, required: bool) -> Self {
        self.require_full_prompt = required;
        self
    }

    pub fn complete(
        &self,
        prompt: &str,
        max_tokens: Option<usize>,
        temperature: Option<f64>,
    ) -> Result<String> {
        self.complete_for_router_model(None, prompt, max_tokens, temperature)
    }

    /// Complete using an optional router model id (compare / explicit route model field).
    pub fn complete_for_router_model(
        &self,
        router_model: Option<&str>,
        prompt: &str,
        max_tokens: Option<usize>,
        temperature: Option<f64>,
    ) -> Result<String> {
        Ok(self
            .complete_for_router_model_with_metrics(router_model, prompt, max_tokens, temperature)?
            .text)
    }

    /// Complete with token and timing measurements where the selected backend exposes them.
    pub fn complete_for_router_model_with_metrics(
        &self,
        router_model: Option<&str>,
        prompt: &str,
        max_tokens: Option<usize>,
        temperature: Option<f64>,
    ) -> Result<EmbeddedCompletion> {
        self.complete_for_router_model_with_reasoning(
            router_model,
            prompt,
            max_tokens,
            temperature,
            true,
        )
    }

    /// Preserve the caller's explicit reasoning choice in the native template.
    pub fn complete_for_router_model_with_reasoning(
        &self,
        router_model: Option<&str>,
        prompt: &str,
        max_tokens: Option<usize>,
        temperature: Option<f64>,
        thinking_enabled: bool,
    ) -> Result<EmbeddedCompletion> {
        let started = std::time::Instant::now();
        let _guard = acquire_inference_lock()?;
        #[cfg(not(feature = "llama-cpp"))]
        let _ = router_model;
        #[cfg(feature = "llama-cpp")]
        if config::llama_cpp_compiled() {
            let path = router_model
                .and_then(|m| config::resolve_gguf_path_for_router_model(m))
                .or_else(config::resolve_gguf_path);
            if let Some(path) = path {
                return llama_cpp_backend::complete_with_reasoning(
                    &path,
                    prompt,
                    max_tokens,
                    temperature,
                    thinking_enabled,
                    self.require_full_prompt,
                );
            }
        }
        let backend = resolve_backend()?;
        let mut metrics = EmbeddedInferenceMetrics::default();
        let text = dispatch_complete(
            &backend,
            prompt,
            max_tokens,
            temperature,
            thinking_enabled,
            self.require_full_prompt,
            &mut metrics,
        )?;
        metrics.total_duration_ns = Some(started.elapsed().as_nanos() as u64);
        Ok(EmbeddedCompletion { text, metrics })
    }

    pub fn complete_stream<F>(
        &self,
        prompt: &str,
        max_tokens: Option<usize>,
        temperature: Option<f64>,
        on_chunk: F,
    ) -> Result<String>
    where
        F: FnMut(&str),
    {
        Ok(self
            .complete_stream_with_metrics(None, prompt, max_tokens, temperature, on_chunk)?
            .text)
    }

    /// Stream a completion while retaining the same token and timing measurements as the
    /// non-streaming path.
    pub fn complete_stream_with_metrics<F>(
        &self,
        router_model: Option<&str>,
        prompt: &str,
        max_tokens: Option<usize>,
        temperature: Option<f64>,
        on_chunk: F,
    ) -> Result<EmbeddedCompletion>
    where
        F: FnMut(&str),
    {
        self.complete_stream_with_reasoning(
            router_model,
            prompt,
            max_tokens,
            temperature,
            true,
            on_chunk,
        )
    }

    pub fn complete_stream_with_reasoning<F>(
        &self,
        router_model: Option<&str>,
        prompt: &str,
        max_tokens: Option<usize>,
        temperature: Option<f64>,
        thinking_enabled: bool,
        on_chunk: F,
    ) -> Result<EmbeddedCompletion>
    where
        F: FnMut(&str),
    {
        let started = std::time::Instant::now();
        let _guard = acquire_inference_lock()?;
        #[cfg(not(feature = "llama-cpp"))]
        let _ = router_model;
        #[cfg(feature = "llama-cpp")]
        if config::llama_cpp_compiled() {
            let path = router_model
                .and_then(|m| config::resolve_gguf_path_for_router_model(m))
                .or_else(config::resolve_gguf_path);
            if let Some(path) = path {
                return llama_cpp_backend::complete_stream_with_reasoning(
                    &path,
                    prompt,
                    max_tokens,
                    temperature,
                    thinking_enabled,
                    self.require_full_prompt,
                    on_chunk,
                );
            }
        }
        let backend = resolve_backend()?;
        let mut metrics = EmbeddedInferenceMetrics::default();
        let text = dispatch_complete_stream(
            &backend,
            prompt,
            max_tokens,
            temperature,
            on_chunk,
            thinking_enabled,
            self.require_full_prompt,
            &mut metrics,
        )?;
        metrics.total_duration_ns = Some(started.elapsed().as_nanos() as u64);
        Ok(EmbeddedCompletion { text, metrics })
    }

    pub fn is_available() -> bool {
        if compiled_backends().is_empty() {
            return false;
        }
        match config::resolve_backend_choice() {
            Ok(backend) => match backend {
                #[cfg(feature = "llama-cpp")]
                config::ResolvedBackend::LlamaCpp(_) => llama_cpp_backend::is_available(),
                #[cfg(feature = "candle")]
                config::ResolvedBackend::Candle => true,
                #[cfg(feature = "baguettotron")]
                config::ResolvedBackend::Baguettotron => true,
                #[allow(unreachable_patterns)]
                _ => false,
            },
            Err(_) => false,
        }
    }

    pub fn is_loaded() -> bool {
        match active_resolved_backend() {
            #[cfg(feature = "llama-cpp")]
            Some(config::ResolvedBackend::LlamaCpp(_)) => llama_cpp_backend::is_loaded(),
            #[cfg(feature = "candle")]
            Some(config::ResolvedBackend::Candle) => candle_backend::is_loaded(),
            #[cfg(feature = "baguettotron")]
            Some(config::ResolvedBackend::Baguettotron) => baguettotron::is_loaded(),
            None => false,
            #[allow(unreachable_patterns)]
            _ => false,
        }
    }

    pub fn preload() -> Result<()> {
        let _guard = acquire_inference_lock()?;
        let backend = resolve_backend()?;
        match &backend {
            #[cfg(feature = "llama-cpp")]
            config::ResolvedBackend::LlamaCpp(path) => llama_cpp_backend::preload(path),
            #[cfg(feature = "candle")]
            config::ResolvedBackend::Candle => candle_backend::preload(),
            #[cfg(feature = "baguettotron")]
            config::ResolvedBackend::Baguettotron => baguettotron::preload(),
            #[allow(unreachable_patterns)]
            _ => Ok(()),
        }
    }

    pub fn unload() {
        if let Ok(_guard) = acquire_inference_lock() {
            #[cfg(feature = "llama-cpp")]
            llama_cpp_backend::unload();
            #[cfg(feature = "candle")]
            candle_backend::unload();
            #[cfg(feature = "baguettotron")]
            baguettotron::unload();
            if let Ok(mut g) = RESOLVED_BACKEND.write() {
                *g = None;
            }
        }
    }

    pub fn active_backend() -> Option<String> {
        active_resolved_backend().map(|b| b.id().to_string())
    }

    pub fn device_hint() -> Option<String> {
        match active_resolved_backend()? {
            #[cfg(feature = "llama-cpp")]
            config::ResolvedBackend::LlamaCpp(_) => {
                Some(llama_cpp_backend::device_hint().to_string())
            }
            #[cfg(feature = "candle")]
            config::ResolvedBackend::Candle => Some(candle_backend::device_hint().to_string()),
            #[cfg(feature = "baguettotron")]
            config::ResolvedBackend::Baguettotron => Some("cpu".to_string()),
            #[allow(unreachable_patterns)]
            _ => None,
        }
    }

    pub fn model_path() -> Option<String> {
        #[cfg(feature = "llama-cpp")]
        if let Some(p) = llama_cpp_backend::model_path() {
            return Some(p.display().to_string());
        }
        None
    }

    pub fn compiled_backends() -> Vec<String> {
        compiled_backends()
    }

    pub fn status_snapshot() -> EmbeddedStatus {
        let compiled = compiled_backends();
        let llama_cpp_compiled = config::llama_cpp_compiled();
        let gguf_present = config::resolve_gguf_path().is_some();
        let calibration_done = runtime::calibration_done();
        let profile = hardware::detect_hardware();
        let ready_for_chat = config::resolve_backend_choice().is_ok();
        let needs_gguf = llama_cpp_compiled && !gguf_present;
        let needs_calibrate = gguf_present && llama_cpp_compiled && !calibration_done;
        let loaded = Self::is_loaded();
        let backend = Self::active_backend();
        let device = Self::device_hint();
        let model_path = Self::model_path();
        let action = if needs_gguf {
            Some("embedded-download".to_string())
        } else if needs_calibrate {
            Some("embedded-calibrate".to_string())
        } else {
            None
        };
        let hint = if compiled.is_empty() {
            "Compile daemon with embedded feature; for llama_cpp run: akasha config models embedded-download".into()
        } else if needs_gguf {
            "llama_cpp compiled but GGUF missing — run: akasha config models embedded-download (or use wizard)".into()
        } else if needs_calibrate {
            "GGUF present — run embedded calibration (wizard) to pick the best engine and model for this machine".into()
        } else if loaded {
            format!(
                "Embedded model loaded ({}, device {})",
                backend.as_deref().unwrap_or("?"),
                device.as_deref().unwrap_or("?")
            )
        } else if llama_cpp_compiled && gguf_present {
            "GGUF present — model will load on first message (may take 1–3 min)".into()
        } else {
            "Embedded model will load on first use (Candle CPU: first call may take 1–3 min)".into()
        };
        let last_bench_tok_per_s = runtime::load_runtime().and_then(|r| r.winner_tok_per_s);
        EmbeddedStatus {
            embedded_available: !compiled.is_empty() && ready_for_chat,
            embedded_loaded: loaded,
            backend,
            device,
            model_path,
            compiled_backends: compiled,
            hint,
            llama_cpp_compiled,
            gguf_present,
            ready_for_chat,
            action,
            hardware_tier: Some(profile.tier_id),
            recommended_model_id: config::recommended_model_id(),
            active_engine_policy: Some(config::active_engine_policy()),
            calibration_done,
            last_bench_tok_per_s,
            active_model_id: config::active_model_id(),
            engine_mode: Some(config::active_engine_mode()),
            n_gpu_layers: Some(config::n_gpu_layers()),
        }
    }
}

impl Default for EmbeddedLlm {
    fn default() -> Self {
        Self::new()
    }
}

pub fn compiled_backends() -> Vec<String> {
    let mut v = Vec::new();
    #[cfg(feature = "llama-cpp")]
    v.push("llama_cpp".to_string());
    #[cfg(feature = "candle")]
    v.push("candle".to_string());
    #[cfg(feature = "baguettotron")]
    v.push("baguettotron".to_string());
    v
}

fn acquire_inference_lock() -> Result<std::sync::MutexGuard<'static, ()>> {
    INFERENCE_MUTEX
        .lock()
        .map_err(|e| EmbeddedLlmError::Inference(format!("inference lock poisoned: {e}")))
}

fn resolve_backend() -> Result<config::ResolvedBackend> {
    if let Ok(g) = RESOLVED_BACKEND.read() {
        if let Some(ref b) = *g {
            return Ok(b.clone());
        }
    }
    let resolved = config::resolve_backend_choice().map_err(EmbeddedLlmError::Config)?;
    if let Ok(mut g) = RESOLVED_BACKEND.write() {
        *g = Some(resolved.clone());
    }
    Ok(resolved)
}

fn active_resolved_backend() -> Option<config::ResolvedBackend> {
    // A router-selected GGUF can be loaded without resolving the default backend.
    // Inspect the resident pipeline without modifying later dispatch decisions.
    #[cfg(feature = "llama-cpp")]
    if let Some(path) = llama_cpp_backend::model_path() {
        return Some(config::ResolvedBackend::LlamaCpp(path));
    }
    let cached = RESOLVED_BACKEND.read().ok()?.clone();
    #[cfg(feature = "llama-cpp")]
    if matches!(cached, Some(config::ResolvedBackend::LlamaCpp(_))) {
        // A selected path alone is not proof of a load (e.g. failed preload).
        return None;
    }
    cached
}

fn dispatch_complete(
    backend: &config::ResolvedBackend,
    prompt: &str,
    max_tokens: Option<usize>,
    temperature: Option<f64>,
    _thinking_enabled: bool,
    _require_full_prompt: bool,
    _metrics: &mut EmbeddedInferenceMetrics,
) -> Result<String> {
    match backend {
        #[cfg(feature = "llama-cpp")]
        config::ResolvedBackend::LlamaCpp(path) => {
            if _require_full_prompt {
                llama_cpp_backend::complete_with_reasoning(path, prompt, max_tokens, temperature, _thinking_enabled, true).map(|result| result.text)
            } else {
                llama_cpp_backend::complete(path, prompt, max_tokens, temperature)
            }
        }
        #[cfg(feature = "candle")]
        config::ResolvedBackend::Candle => {
            candle_backend::complete(prompt, max_tokens, temperature, _thinking_enabled, _metrics)
        }
        #[cfg(feature = "baguettotron")]
        config::ResolvedBackend::Baguettotron => {
            baguettotron::complete(prompt, max_tokens, temperature)
        }
        #[allow(unreachable_patterns)]
        _ => Err(EmbeddedLlmError::UnsupportedPlatform),
    }
}

fn dispatch_complete_stream<F>(
    backend: &config::ResolvedBackend,
    prompt: &str,
    max_tokens: Option<usize>,
    temperature: Option<f64>,
    on_chunk: F,
    _thinking_enabled: bool,
    _require_full_prompt: bool,
    _metrics: &mut EmbeddedInferenceMetrics,
) -> Result<String>
where
    F: FnMut(&str),
{
    match backend {
        #[cfg(feature = "llama-cpp")]
        config::ResolvedBackend::LlamaCpp(path) => {
            if _require_full_prompt {
                llama_cpp_backend::complete_stream_with_reasoning(path, prompt, max_tokens, temperature, _thinking_enabled, true, on_chunk).map(|result| result.text)
            } else {
                llama_cpp_backend::complete_stream(path, prompt, max_tokens, temperature, on_chunk)
            }
        }
        #[cfg(feature = "candle")]
        config::ResolvedBackend::Candle => candle_backend::complete_stream(
            prompt,
            max_tokens,
            temperature,
            on_chunk,
            _thinking_enabled,
            _metrics,
        ),
        #[cfg(feature = "baguettotron")]
        config::ResolvedBackend::Baguettotron => {
            baguettotron::complete_stream(prompt, max_tokens, temperature, on_chunk)
        }
        #[allow(unreachable_patterns)]
        _ => Err(EmbeddedLlmError::UnsupportedPlatform),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_llm_default_constructs() {
        let _ = EmbeddedLlm::default();
    }

    #[test]
    fn compiled_backends_lists_features() {
        let b = compiled_backends();
        #[cfg(feature = "candle")]
        assert!(b.contains(&"candle".to_string()));
    }

    #[test]
    fn status_snapshot_has_hint() {
        let s = EmbeddedLlm::status_snapshot();
        assert!(!s.hint.is_empty());
    }

    #[test]
    fn embedded_llm_unload_clears_state() {
        EmbeddedLlm::unload();
        assert!(!EmbeddedLlm::is_loaded());
    }
}
