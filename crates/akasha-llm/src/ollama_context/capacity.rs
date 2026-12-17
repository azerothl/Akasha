//! Conservative upper bound for one local NVIDIA device, not a native context limit.
use super::{same_model, OllamaContextLimits};
use serde_json::Value;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MIB: u64 = 1 << 20;
const WINDOWS: [u32; 4] = [32_768, 24_576, 16_384, 12_288];

pub(super) fn eligible(limits: &OllamaContextLimits, model: &str) -> bool {
    limits.model_default.is_none()
        && limits
            .native_max
            .is_some_and(|max| max > limits.effective(None).0)
        && limits.running_context.unwrap_or(0) < WINDOWS[0]
        && !model.contains(":cloud")
        && !model.ends_with("-cloud")
        && std::env::var_os("OLLAMA_CONTEXT_LENGTH").is_none()
        && std::env::var_os("OLLAMA_NUM_PARALLEL").is_none_or(|value| value == "1")
}

fn remote(row: &Value) -> bool {
    ["remote_model", "remote_host"].iter().any(|key| {
        row.get(key)
            .is_some_and(|value| !value.is_null() && value != "")
    })
}

/// Count the GGUF file when cold. When warm, count only the *additional*
/// KV cache, provided Ollama reports the model is fully GPU-resident.
pub(super) fn weights(tags: &Value, running: &Value, model: &str) -> Option<u64> {
    let matches = |row: &&Value| {
        ["name", "model"]
            .iter()
            .any(|key| row[key].as_str().is_some_and(|s| same_model(s, model)))
    };
    let tag = tags["models"].as_array()?.iter().find(matches)?;
    if remote(tag) {
        return None;
    }
    let size = tag["size"].as_u64().filter(|n| *n > 0)?;
    if let Some(row) = running["models"].as_array()?.iter().find(matches) {
        let resident = row["size_vram"].as_u64()?;
        if remote(row)
            || resident == 0
            || resident != row["size"].as_u64()?
            || row["context_length"].as_u64()? == 0
        {
            return None;
        }
        return Some(0);
    }
    Some(size)
}

/// FP16 keys and values for every block. Counting all layers deliberately
/// overestimates hybrid architectures and sliding-window attention.
pub(super) fn kv_bytes_per_token(show: &Value) -> Option<u64> {
    if remote(show) {
        return None;
    }
    let info = &show["model_info"];
    let arch = info["general.architecture"].as_str()?;
    let dim = |key: &str| info[format!("{arch}.{key}")].as_u64().filter(|n| *n > 0);
    let width = dim("attention.key_length")?.checked_add(dim("attention.value_length")?)?;
    dim("block_count")?
        .checked_mul(dim("attention.head_count_kv")?)?
        .checked_mul(width)?
        .checked_mul(2)
}

pub(super) fn recommend(
    limits: &OllamaContextLimits,
    weights: u64,
    kv: u64,
    (total, free): (u64, u64),
) -> Option<u32> {
    let maximum = limits.native_max?;
    let running = limits.running_context.unwrap_or(0);
    // Reserve room for display/compute buffers and pad KV by another 25%.
    // Never count memory occupied by other models as reclaimable.
    let reserve = (total / 16).max(1024 * MIB);
    let available = free.checked_sub(weights)?.checked_sub(reserve)?;
    let per_token = kv.checked_add(kv.div_ceil(4))?;
    let tokens = available
        .checked_div(per_token)?
        .saturating_add(u64::from(running));
    WINDOWS
        .into_iter()
        .find(|&n| n <= maximum && n > running && u64::from(n) <= tokens)
}

fn single_gpu(bytes: &[u8]) -> Option<(u64, u64)> {
    let (total, free) = std::str::from_utf8(bytes).ok()?.trim().split_once(',')?;
    let mib = |text: &str| text.trim().parse::<u64>().ok()?.checked_mul(MIB);
    let (total, free) = (mib(total)?, mib(free)?);
    (total > 0 && free <= total).then_some((total, free))
}

pub(super) async fn gpu_memory(budget: Duration) -> Option<(u64, u64)> {
    // Never resolve an executable from a workspace or PATH. At most one
    // probe can run even if a driver stalls past the caller's timeout.
    static PROBE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let deadline = Instant::now() + budget;
    tokio::task::spawn_blocking(move || {
        let _guard = PROBE.try_lock().ok()?;
        if Instant::now() >= deadline {
            return None;
        }
        let exe = if cfg!(windows) {
            r"C:\Windows\System32\nvidia-smi.exe"
        } else {
            "/usr/bin/nvidia-smi"
        };
        let mut command = Command::new(exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = command
            .current_dir(std::path::Path::new(exe).parent()?)
            .args([
                "--query-gpu=memory.total,memory.free",
                "--format=csv,noheader,nounits",
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => {
                    let mut buf = [0; 256];
                    let n = child.stdout.take()?.read(&mut buf).ok()?;
                    return single_gpu(&buf[..n]);
                }
                Ok(Some(_)) => return None,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.try_wait();
                    return None;
                }
            }
        }
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cold_weights_and_kv_must_fit_without_evicting_anything() {
        let show = json!({"model_info":{
            "general.architecture":"gptoss", "gptoss.context_length":131072,
            "gptoss.block_count":24, "gptoss.attention.head_count_kv":8,
            "gptoss.attention.key_length":64, "gptoss.attention.value_length":64
        }});
        let ps = json!({"models":[]});
        let tags = json!({"models":[{"name":"gpt-oss:20b", "size":13793441244u64}]});
        let mut limits = OllamaContextLimits::from_metadata(&show, &ps, "gpt-oss:20b");
        let size = weights(&tags, &ps, "gpt-oss:20b").unwrap();
        let kv = kv_bytes_per_token(&show).unwrap();
        assert_eq!(kv, 49_152);
        let gpu = (16376 * MIB, 15400 * MIB);
        assert_eq!(recommend(&limits, size, kv, gpu), Some(16_384));
        assert_eq!(recommend(&limits, size, kv, (gpu.0, 7_000 * MIB)), None);
        limits.native_max = Some(14_000);
        assert_eq!(recommend(&limits, size, kv, gpu), Some(12_288));
        limits.native_max = None;
        assert_eq!(recommend(&limits, size, kv, gpu), None);
    }

    #[test]
    fn resident_weights_are_not_charged_twice_or_assumed_for_partial_offload() {
        let show = json!({"model_info":{
            "general.architecture":"qwen35", "qwen35.context_length":262144,
            "qwen35.block_count":33, "qwen35.attention.head_count_kv":4,
            "qwen35.attention.key_length":256, "qwen35.attention.value_length":256
        }});
        let mut ps = json!({"models":[{"name":"qwen3.5:9b","context_length":8192,
            "size":5762732522u64,"size_vram":5762732522u64}]});
        let tags = json!({"models":[{"name":"qwen3.5:9b","size":6603314868u64}]});
        let limits = OllamaContextLimits::from_metadata(&show, &ps, "qwen3.5:9b");
        let size = weights(&tags, &ps, "qwen3.5:9b").unwrap();
        assert_eq!(size, 0);
        let kv = kv_bytes_per_token(&show).unwrap();
        assert_eq!(kv, 135_168);
        assert_eq!(
            recommend(&limits, size, kv, (16376 * MIB, 7092 * MIB)),
            Some(32_768)
        );
        ps["models"][0]["size_vram"] = json!(123);
        assert_eq!(weights(&tags, &ps, "qwen3.5:9b"), None);
    }

    #[test]
    fn ambiguous_hardware_missing_metadata_and_cloud_aliases_do_not_enable_growth() {
        assert_eq!(
            single_gpu(b"16376, 7092\r\n"),
            Some((16376 * MIB, 7092 * MIB))
        );
        for output in ["8192, 1000\n8192, 900", "2048, N/A", "1024, 4096", ""] {
            assert_eq!(single_gpu(output.as_bytes()), None);
        }
        assert_eq!(kv_bytes_per_token(&json!({"model_info":{}})), None);
        let remote = json!({"models":[{"name":"alias:latest", "size":1, "remote_host":"https://example.invalid"}]});
        assert_eq!(weights(&remote, &json!({"models":[]}), "alias"), None);
    }
}
