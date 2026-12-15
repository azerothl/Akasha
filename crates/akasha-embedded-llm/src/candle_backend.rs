//! Candle (Qwen3 0.6B) embedded backend.

use crate::{EmbeddedInferenceMetrics, EmbeddedLlmError, Result};
use once_cell::sync::Lazy;
use std::sync::{Arc, RwLock};

static PIPELINE: Lazy<RwLock<Option<Arc<CandlePipeline>>>> = Lazy::new(|| RwLock::new(None));

// candle-pipelines 0.0.7 resolves sampling options at build time. Keep the
// existing sampling defaults except for an explicit zero (greedy) request.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SamplingMode {
    Default,
    Greedy,
}

impl SamplingMode {
    fn for_request(temperature: Option<f64>) -> Self {
        if temperature == Some(0.0) {
            Self::Greedy
        } else {
            Self::Default
        }
    }

    fn temperature(self) -> f64 {
        match self {
            Self::Default => 0.3,
            Self::Greedy => 0.0,
        }
    }
}

struct CandlePipeline {
    sampling: SamplingMode,
    inner: candle_pipelines::text_generation::TextGenerationPipeline<
        candle_pipelines::text_generation::Qwen3,
    >,
}

pub fn is_loaded() -> bool {
    PIPELINE.read().map(|g| g.is_some()).unwrap_or(false)
}

pub fn device_hint() -> &'static str {
    #[cfg(feature = "cuda")]
    {
        "cuda_or_cpu"
    }
    #[cfg(not(feature = "cuda"))]
    {
        "cpu"
    }
}

pub fn unload() {
    if let Ok(mut g) = PIPELINE.write() {
        *g = None;
    }
}

pub fn preload() -> Result<()> {
    get_or_load_pipeline(SamplingMode::Default)?;
    Ok(())
}

pub fn complete(
    prompt: &str,
    max_tokens: Option<usize>,
    temperature: Option<f64>,
    thinking_enabled: bool,
    metrics: &mut EmbeddedInferenceMetrics,
) -> Result<String> {
    let _ = max_tokens;
    let pipeline = get_or_load_pipeline(SamplingMode::for_request(temperature))?;
    // Generation is serialized by EmbeddedLlm. Set it for every turn, including
    // calls reusing a pipeline with a different previous reasoning setting.
    pipeline.inner.enable_reasoning(thinking_enabled);
    let output = pipeline
        .inner
        .run(prompt)
        .map_err(|e| EmbeddedLlmError::Inference(e.to_string()))?;
    // Use pipeline counters, not a word count or a re-tokenization of trimmed text.
    metrics.prompt_tokens = Some(output.stats.prompt_tokens as u64);
    metrics.completion_tokens = Some(output.stats.tokens_generated as u64);
    Ok(output.text.trim().to_string())
}

pub fn complete_stream<F>(
    prompt: &str,
    max_tokens: Option<usize>,
    temperature: Option<f64>,
    mut on_chunk: F,
    thinking_enabled: bool,
    metrics: &mut EmbeddedInferenceMetrics,
) -> Result<String>
where
    F: FnMut(&str),
{
    let out = complete(prompt, max_tokens, temperature, thinking_enabled, metrics)?;
    if !out.is_empty() {
        on_chunk(&out);
    }
    Ok(out)
}

fn get_or_load_pipeline(sampling: SamplingMode) -> Result<Arc<CandlePipeline>> {
    // EmbeddedLlm serializes preload and generation; drop the old weights before
    // changing modes. Never cache two copies or keep greedy settings on later turns.
    let mut g = PIPELINE
        .write()
        .map_err(|e| EmbeddedLlmError::Load(e.to_string()))?;
    if let Some(p) = g.as_ref().filter(|p| p.sampling == sampling) {
        return Ok(Arc::clone(p));
    }
    *g = None;
    let pipeline = load_pipeline(sampling)?;
    let arc = Arc::new(pipeline);
    *g = Some(Arc::clone(&arc));
    Ok(arc)
}

fn load_pipeline(sampling: SamplingMode) -> Result<CandlePipeline> {
    use candle_pipelines::text_generation::{Qwen3, TextGenerationPipelineBuilder};

    let builder = TextGenerationPipelineBuilder::qwen3(Qwen3::Size0_6B)
        .temperature(sampling.temperature())
        .max_len(256);
    #[cfg(feature = "cuda")]
    let pipeline = builder
        .clone()
        .cuda(0)
        .build()
        .or_else(|_| builder.cpu().build())
        .map_err(|e| EmbeddedLlmError::Load(e.to_string()))?;
    #[cfg(not(feature = "cuda"))]
    let pipeline = builder
        .cpu()
        .build()
        .map_err(|e| EmbeddedLlmError::Load(e.to_string()))?;

    Ok(CandlePipeline {
        sampling,
        inner: pipeline,
    })
}

#[cfg(test)]
mod tests {
    use super::SamplingMode;

    #[test]
    fn only_explicit_zero_requests_greedy_sampling() {
        for t in [Some(0.0), Some(-0.0)] {
            let mode = SamplingMode::for_request(t);
            assert_eq!(mode, SamplingMode::Greedy);
            assert_eq!(mode.temperature(), 0.0);
        }
    }

    #[test]
    fn nonzero_and_absent_temperature_retain_previous_defaults() {
        for t in [
            None,
            Some(0.1),
            Some(0.7),
            Some(2.0),
            Some(-1.0),
            Some(f64::NAN),
        ] {
            let mode = SamplingMode::for_request(t);
            assert_eq!(mode, SamplingMode::Default);
            assert_eq!(mode.temperature(), 0.3);
        }
    }
}
