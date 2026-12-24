//! llama-cpp-4 GGUF embedded backend (CPU or CUDA).

use crate::capabilities::{recommended_n_batch_for_arch, resolved_n_batch_hint};
use crate::config::n_gpu_layers;
use crate::{EmbeddedLlmError, Result};
use once_cell::sync::{Lazy, OnceCell};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};
use std::time::Instant;

const DEFAULT_N_CTX: u32 = 4096;

/// Effective `n_batch` for llama.cpp context (env `AKASHA_EMBEDDED_N_BATCH`, min 256).
/// Hybrid arches (Qwen3.5) need a generous batch to avoid `n_tokens_all <= n_batch` asserts.
fn effective_n_batch() -> u32 {
    let arch = std::env::var("AKASHA_EMBEDDED_ARCH")
        .ok()
        .unwrap_or_default();
    if arch.trim().is_empty() {
        resolved_n_batch_hint()
    } else {
        recommended_n_batch_for_arch(&arch)
    }
}

static BACKEND: OnceCell<llama_cpp_4::llama_backend::LlamaBackend> = OnceCell::new();
static PIPELINE: Lazy<RwLock<Option<LlamaCppPipeline>>> = Lazy::new(|| RwLock::new(None));
static LLAMA_MUTEX: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

struct LlamaCppPipeline {
    model: llama_cpp_4::model::LlamaModel,
    path: PathBuf,
    n_gpu_layers: u32,
}

pub fn is_available() -> bool {
    crate::config::llama_cpp_ready()
}

pub fn is_loaded() -> bool {
    PIPELINE.read().map(|g| g.is_some()).unwrap_or(false)
}

pub fn model_path() -> Option<PathBuf> {
    PIPELINE.read().ok()?.as_ref().map(|p| p.path.clone())
}

pub fn device_hint() -> &'static str {
    #[cfg(feature = "llama-cpp-cuda")]
    {
        let offload_requested = PIPELINE
            .read()
            .is_ok_and(|g| g.as_ref().is_some_and(|p| p.n_gpu_layers > 0));
        if offload_requested && llama_cpp_4::supports_gpu_offload() {
            return "cuda";
        }
    }
    "cpu"
}

pub fn unload() {
    if let Ok(mut g) = PIPELINE.write() {
        *g = None;
    }
}

pub fn preload(gguf_path: &Path) -> Result<()> {
    with_lock(|| get_or_load(gguf_path).map(|_| ()))
}

pub fn complete(
    gguf_path: &Path,
    prompt: &str,
    max_tokens: Option<usize>,
    temperature: Option<f64>,
) -> Result<String> {
    Ok(complete_with_metrics(gguf_path, prompt, max_tokens, temperature)?.text)
}

pub fn complete_with_metrics(
    gguf_path: &Path,
    prompt: &str,
    max_tokens: Option<usize>,
    temperature: Option<f64>,
) -> Result<crate::EmbeddedCompletion> {
    complete_with_reasoning(gguf_path, prompt, max_tokens, temperature, true, false)
}

pub fn complete_with_reasoning(
    gguf_path: &Path,
    prompt: &str,
    max_tokens: Option<usize>,
    temperature: Option<f64>,
    thinking_enabled: bool,
    require_full_prompt: bool,
) -> Result<crate::EmbeddedCompletion> {
    with_lock(|| {
        run_generation(
            gguf_path,
            prompt,
            max_tokens,
            temperature,
            thinking_enabled,
            require_full_prompt,
            |_| {},
        )
    })
}

pub fn complete_stream<F>(
    gguf_path: &Path,
    prompt: &str,
    max_tokens: Option<usize>,
    temperature: Option<f64>,
    on_chunk: F,
) -> Result<String>
where
    F: FnMut(&str),
{
    Ok(complete_stream_with_metrics(gguf_path, prompt, max_tokens, temperature, on_chunk)?.text)
}

pub fn complete_stream_with_metrics<F>(
    gguf_path: &Path,
    prompt: &str,
    max_tokens: Option<usize>,
    temperature: Option<f64>,
    on_chunk: F,
) -> Result<crate::EmbeddedCompletion>
where
    F: FnMut(&str),
{
    complete_stream_with_reasoning(gguf_path, prompt, max_tokens, temperature, true, false, on_chunk)
}

pub fn complete_stream_with_reasoning<F>(
    gguf_path: &Path,
    prompt: &str,
    max_tokens: Option<usize>,
    temperature: Option<f64>,
    thinking_enabled: bool,
    require_full_prompt: bool,
    on_chunk: F,
) -> Result<crate::EmbeddedCompletion>
where
    F: FnMut(&str),
{
    with_lock(|| {
        run_generation(
            gguf_path,
            prompt,
            max_tokens,
            temperature,
            thinking_enabled,
            require_full_prompt,
            on_chunk,
        )
    })
}

/// Qwen's official non-thinking generation prefix; never edit source messages.
/// https://huggingface.co/Qwen/Qwen3.5-0.8B/blob/main/chat_template.jinja
fn reasoning_prefix(
    mut formatted: String,
    architecture: &str,
    thinking_enabled: bool,
) -> Result<String> {
    if thinking_enabled || !architecture.starts_with("qwen3") {
        return Ok(formatted);
    }
    const ASSISTANT: &str = "<|im_start|>assistant\n";
    let offset = formatted.rfind(ASSISTANT).ok_or_else(|| {
        EmbeddedLlmError::Inference("Qwen generation template is unsupported".into())
    })? + ASSISTANT.len();
    let suffix = formatted[offset..].trim();
    if !suffix.is_empty() && suffix != "<think>" && suffix != "<think>\n\n</think>" {
        return Err(EmbeddedLlmError::Inference(
            "Qwen generation prefix is unsupported".into(),
        ));
    }
    formatted.truncate(offset);
    formatted.push_str("<think>\n\n</think>\n\n");
    Ok(formatted)
}

#[cfg(test)]
mod reasoning_tests {
    use super::*;
    #[test]
    fn explicit_off_preserves_messages_and_closes_only_the_generation_prefix() {
        let content="<|im_start|>user\nSource littérale <think>conservée</think>\n<|im_end|>\n<|im_start|>assistant\n";
        let disabled = reasoning_prefix(content.into(), "qwen35", false).unwrap();
        assert!(disabled.starts_with(content));
        assert!(disabled.ends_with("<think>\n\n</think>\n\n"));
        assert_eq!(
            reasoning_prefix(content.into(), "qwen35", true).unwrap(),
            content
        );
        assert_eq!(
            reasoning_prefix(content.into(), "llama", false).unwrap(),
            content
        );
        assert_eq!(
            reasoning_prefix(format!("{content}<think>\n"), "qwen3", false).unwrap(),
            disabled
        );
        assert!(reasoning_prefix("unknown template".into(), "qwen35", false).is_err());
    }
}

fn with_lock<R, F: FnOnce() -> Result<R>>(f: F) -> Result<R> {
    let _guard = LLAMA_MUTEX
        .lock()
        .map_err(|e| EmbeddedLlmError::Inference(format!("llama lock poisoned: {e}")))?;
    f()
}

fn llama_backend() -> Result<&'static llama_cpp_4::llama_backend::LlamaBackend> {
    BACKEND
        .get_or_try_init(|| {
            llama_cpp_4::llama_backend::LlamaBackend::init()
                .map_err(|e| EmbeddedLlmError::Load(format!("llama backend init: {e}")))
        })
        .map_err(|e| EmbeddedLlmError::Load(e.to_string()))
}

fn get_or_load(gguf_path: &Path) -> Result<Option<u64>> {
    let load_started = Instant::now();
    let ngl = n_gpu_layers();
    let mut g = PIPELINE
        .write()
        .map_err(|e| EmbeddedLlmError::Load(e.to_string()))?;
    if g.as_ref()
        .is_some_and(|p| p.n_gpu_layers == ngl && p.path == gguf_path)
    {
        return Ok(None);
    }
    // A reload failure must not retain stale path or GPU metadata.
    *g = None;
    let backend = llama_backend()?;
    #[cfg(feature = "llama-cpp-cuda")]
    let model_params =
        llama_cpp_4::model::params::LlamaModelParams::default().with_n_gpu_layers(ngl);
    #[cfg(not(feature = "llama-cpp-cuda"))]
    let model_params = llama_cpp_4::model::params::LlamaModelParams::default();
    let model = llama_cpp_4::model::LlamaModel::load_from_file(backend, gguf_path, &model_params)
        .map_err(|e| {
        EmbeddedLlmError::Load(format!("load GGUF {}: {e}", gguf_path.display()))
    })?;
    *g = Some(LlamaCppPipeline {
        model,
        path: gguf_path.to_path_buf(),
        n_gpu_layers: ngl,
    });
    Ok(Some(load_started.elapsed().as_nanos() as u64))
}

fn fit_prompt_tokens<T>(
    mut tokens: Vec<T>,
    configured: Option<&str>,
    require_full_prompt: bool,
) -> Result<Vec<T>> {
    let configured = configured.and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n >= 256).unwrap_or(DEFAULT_N_CTX as usize - 512);
    // Leave room for at least one generation token even if the configured
    // limit exceeds the physical context. Preserve legacy non-source behavior.
    let limit = if require_full_prompt { configured.min(DEFAULT_N_CTX as usize - 1) } else { configured };
    if tokens.len() > limit {
        if require_full_prompt {
            return Err(EmbeddedLlmError::Inference(format!(
                "context_window_preflight_rejected: supplied attachment needs {} tokens but the embedded GGUF prompt limit is {limit}; choose a larger context or smaller document",
                tokens.len()
            )));
        }
        let drop_count = tokens.len() - limit;
        drop(tokens.drain(..drop_count));
    }
    Ok(tokens)
}

#[cfg(test)]
#[test]
fn attachment_token_budget_keeps_head_and_tail_or_refuses_before_decode() {
    // Abstract tokens with distinct sentinels. The production call receives
    // the actual output of model.str_to_token, not a byte or word estimate.
    let mut tokens = vec![42; 256];
    tokens[0] = 123;
    tokens[255] = 456;
    let fitting = fit_prompt_tokens(tokens.clone(), Some("256"), true).unwrap();
    assert_eq!(fitting, tokens);
    tokens.insert(128, 99);
    assert!(fit_prompt_tokens(tokens.clone(), Some("256"), true).unwrap_err().to_string()
        .contains("context_window_preflight_rejected"));
    assert_eq!(fit_prompt_tokens(tokens.clone(), Some("256"), false).unwrap(), tokens[1..]);
    assert!(fit_prompt_tokens(vec![1; DEFAULT_N_CTX as usize], Some("999999"), true).is_err());
    assert!(fit_prompt_tokens(vec![1; DEFAULT_N_CTX as usize - 512], None, true).is_ok());
    assert!(fit_prompt_tokens(vec![1; DEFAULT_N_CTX as usize - 511], Some("invalid"), true).is_err());
}

fn run_generation<F>(
    gguf_path: &Path,
    prompt: &str,
    max_tokens: Option<usize>,
    temperature: Option<f64>,
    thinking_enabled: bool,
    require_full_prompt: bool,
    mut on_piece: F,
) -> Result<crate::EmbeddedCompletion>
where
    F: FnMut(&str),
{
    use llama_cpp_4::context::params::LlamaContextParams;
    use llama_cpp_4::llama_batch::LlamaBatch;
    use llama_cpp_4::model::AddBos;
    use llama_cpp_4::model::LlamaChatMessage;
    use llama_cpp_4::model::Special;
    use llama_cpp_4::sampling::LlamaSampler;

    let request_started = Instant::now();
    let load_duration_ns = get_or_load(gguf_path)?;

    let pipeline_guard = PIPELINE
        .read()
        .map_err(|e| EmbeddedLlmError::Inference(e.to_string()))?;
    let pipeline = pipeline_guard
        .as_ref()
        .ok_or_else(|| EmbeddedLlmError::Load("llama pipeline not loaded".into()))?;

    let backend = llama_backend()?;
    let n_ctx = std::num::NonZeroU32::new(DEFAULT_N_CTX).expect("DEFAULT_N_CTX must be non-zero");
    let n_batch = effective_n_batch();
    let n_ubatch = n_batch.min(512).max(64);
    let ctx_params = LlamaContextParams::default()
        .with_n_batch(n_batch)
        .with_n_ubatch(n_ubatch)
        .with_n_ctx(Some(n_ctx));
    let mut ctx = pipeline
        .model
        .new_context(backend, ctx_params)
        .map_err(|e| EmbeddedLlmError::Load(format!("llama context: {e}")))?;

    let chat_message = LlamaChatMessage::new("user".to_string(), prompt.to_string())
        .map_err(|e| EmbeddedLlmError::Inference(format!("chat message: {e}")))?;
    let (effective_prompt, add_bos) =
        match pipeline
            .model
            .apply_chat_template(None, &[chat_message], true)
        {
            Ok(formatted) => (formatted, AddBos::Never),
            Err(_) => (prompt.to_string(), AddBos::Always),
        };
    let architecture = pipeline
        .model
        .meta_val_str("general.architecture", 256)
        .unwrap_or_default();
    let effective_prompt = reasoning_prefix(effective_prompt, &architecture, thinking_enabled)?;
    let prompt_tokens = pipeline
        .model
        .str_to_token(&effective_prompt, add_bos)
        .map_err(|e| EmbeddedLlmError::Inference(format!("tokenize: {e}")))?;

    // The limit applies to the actual model tokens, after the chat template,
    // BOS and reasoning prefix. A source-bearing request must never silently
    // lose its opening document content here.
    let configured_limit = std::env::var("AKASHA_EMBEDDED_MAX_PROMPT_TOKENS").ok();
    let prompt_tokens = fit_prompt_tokens(prompt_tokens, configured_limit.as_deref(), require_full_prompt)?;

    if prompt_tokens.is_empty() {
        return Ok(crate::EmbeddedCompletion {
            text: String::new(),
            metrics: crate::EmbeddedInferenceMetrics {
                prompt_tokens: Some(0),
                completion_tokens: Some(0),
                load_duration_ns,
                total_duration_ns: Some(request_started.elapsed().as_nanos() as u64),
                ..crate::EmbeddedInferenceMetrics::default()
            },
        });
    }

    let mut batch = LlamaBatch::new(n_batch as usize, 1);
    decode_prompt_tokens(&mut ctx, &mut batch, &prompt_tokens, n_batch)?;

    let temp = temperature.unwrap_or(0.3) as f32;
    let max_new = max_tokens.unwrap_or(256).min(2048);
    let mut sampler = if temp <= 0.0 {
        LlamaSampler::chain_simple([LlamaSampler::greedy()])
    } else {
        LlamaSampler::chain_simple([LlamaSampler::temp(temp), LlamaSampler::dist(42)])
    };

    let mut out = String::new();
    let mut n_cur = prompt_tokens.len() as i32;
    batch = LlamaBatch::new(1, 1);

    let generation_started = Instant::now();
    let mut first_token_ns = None;
    let mut completion_tokens = 0u64;
    for _ in 0..max_new {
        let token = sampler.sample(&ctx, -1);
        if pipeline.model.is_eog_token(token) {
            break;
        }
        completion_tokens += 1;
        let piece = pipeline
            .model
            .token_to_str(token, Special::Plaintext)
            .map_err(|e| EmbeddedLlmError::Inference(format!("detokenize: {e}")))?;
        if !piece.is_empty() {
            if first_token_ns.is_none() {
                first_token_ns = Some(request_started.elapsed().as_nanos() as u64);
            }
            out.push_str(&piece);
            on_piece(&piece);
        }
        sampler.accept(token);

        batch.clear();
        batch
            .add(token, n_cur, &[0], true)
            .map_err(|e| EmbeddedLlmError::Inference(format!("batch add token: {e}")))?;
        ctx.decode(&mut batch)
            .map_err(|e| EmbeddedLlmError::Inference(format!("decode token: {e}")))?;
        n_cur += 1;
    }

    Ok(crate::EmbeddedCompletion {
        text: out.trim().to_string(),
        metrics: crate::EmbeddedInferenceMetrics {
            prompt_tokens: Some(prompt_tokens.len() as u64),
            completion_tokens: Some(completion_tokens),
            ttft_ns: first_token_ns,
            load_duration_ns,
            generation_duration_ns: Some(generation_started.elapsed().as_nanos() as u64),
            total_duration_ns: Some(request_started.elapsed().as_nanos() as u64),
        },
    })
}

fn decode_prompt_tokens(
    ctx: &mut llama_cpp_4::context::LlamaContext,
    batch: &mut llama_cpp_4::llama_batch::LlamaBatch,
    prompt_tokens: &[llama_cpp_4::token::LlamaToken],
    n_batch: u32,
) -> Result<()> {
    let chunk_size = n_batch.max(1) as usize;
    let mut offset = 0usize;
    while offset < prompt_tokens.len() {
        let end = (offset + chunk_size).min(prompt_tokens.len());
        batch.clear();
        for (i, &tok) in prompt_tokens[offset..end].iter().enumerate() {
            let pos = (offset + i) as i32;
            let is_last = offset + i + 1 == prompt_tokens.len();
            batch
                .add(tok, pos, &[0], is_last)
                .map_err(|e| EmbeddedLlmError::Inference(format!("batch add: {e}")))?;
        }
        ctx.decode(batch)
            .map_err(|e| EmbeddedLlmError::Inference(format!("decode prompt: {e}")))?;
        offset = end;
    }
    Ok(())
}
