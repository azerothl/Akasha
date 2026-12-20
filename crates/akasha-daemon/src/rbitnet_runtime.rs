//! Install a pinned release of the standalone Rbitnet CLI and supervise its server.
use sha2::{Digest, Sha256};
use std::{
    io::{self, Seek},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    process::{Child, Command},
    sync::Mutex,
};

const VERSION: &str = "v0.3.2";
const CLI: &str = if cfg!(windows) {
    "rbitnet.exe"
} else {
    "rbitnet"
};
static SERVER: Mutex<Option<Child>> = Mutex::const_new(None);
// A blocking extractor outlives its JoinHandle if the request is cancelled.
static EXTRACTING: Mutex<()> = Mutex::const_new(());
static STOPPING: std::sync::LazyLock<tokio::sync::watch::Sender<bool>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::channel(false).0);

pub fn enable_startup() {
    STOPPING.send_replace(false);
}

pub async fn shutdown() {
    // Cancel downloads and readiness probes before waiting for the startup lock.
    STOPPING.send_replace(true);
    let mut server = SERVER.lock().await;
    let _extraction = EXTRACTING.lock().await;
    stop_child(&mut server).await;
}

async fn stop_child(server: &mut Option<Child>) {
    if let Some(child) = server.as_mut() {
        // Tokio's kill() also waits for the child to exit.
        if let Err(error) = child.kill().await {
            if !matches!(child.try_wait(), Ok(Some(_))) {
                tracing::warn!(%error, "Retrying managed Rbitnet shutdown");
                if let Err(retry_error) = child.kill().await {
                    tracing::warn!(%retry_error, "Could not stop managed Rbitnet server");
                }
            }
        }
        // Keep the handle visible across awaits, then always drop it so
        // kill_on_drop can make a final attempt and the slot cannot go stale.
        *server = None;
    }
}

fn compatible(cap: &str, banner: &str) -> bool {
    fn version(s: &str) -> Option<(u32, u32)> {
        let (major, minor) = s.trim().split_once('.')?;
        Some((major.parse().ok()?, minor.parse().ok()?))
    }
    let driver = ["CUDA UMD Version:", "CUDA Version:"]
        .iter()
        .find_map(|key| {
            banner
                .split_once(key)?
                .1
                .split_whitespace()
                .next()
                .and_then(version)
        });
    version(cap) >= Some((7, 5)) && driver >= Some((13, 3))
}

pub fn cuda() -> bool {
    static DETECTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DETECTED.get_or_init(|| {
        if !cfg!(all(windows, target_arch = "x86_64"))
            || std::env::var("RBITNET_BACKEND").as_deref() == Ok("cpu")
        {
            return false;
        }
        let smi = |args: &[&str]| {
            let mut cmd = std::process::Command::new("nvidia-smi");
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
            }
            let out = cmd.args(args).output().ok()?;
            out.status
                .success()
                .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        };
        match (
            smi(&["--query-gpu=compute_cap", "--format=csv,noheader"]),
            smi(&[]),
        ) {
            (Some(cap), Some(banner)) => {
                compatible(cap.lines().next().unwrap_or_default(), &banner)
            }
            _ => false,
        }
    })
}

fn release() -> Option<(&'static str, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") if cuda() => Some((
            "windows-x86_64-cuda.zip",
            "d9be63d35e0352410c4999d36558502383cca3b5b8f38512c6b2cf0b324e9176",
        )),
        ("windows", "x86_64") => Some((
            "windows-x86_64.zip",
            "f22b77770d0874a8a94363d4a109a73e3a2f65b19b4e69ecd5fbeff61c6a4a66",
        )),
        ("linux", "x86_64") => Some((
            "linux-x86_64.tar.gz",
            "3c9b7b1686ca4dcdcc908a8ea71d7ade5f6c7068a9acf6e11b328f1eb14da82e",
        )),
        ("macos", "aarch64") => Some((
            "macos-arm64.tar.gz",
            "84653274e57a63fa34baa5ac0f23bfeb0d9dbbf3d8f32abc9b58ecf70f4ff3cf",
        )),
        _ => None,
    }
}

pub(crate) fn bind_address(base: &str) -> Option<std::net::SocketAddr> {
    let url = reqwest::Url::parse(base).ok()?;
    if url.scheme() != "http"
        || !matches!(url.path().trim_end_matches('/'), "" | "/v1")
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let host = match url.host_str()? {
        "localhost" | "127.0.0.1" => "127.0.0.1",
        "[::1]" => "::1",
        _ => return None,
    };
    Some(std::net::SocketAddr::new(
        host.parse().ok()?,
        url.port().filter(|p| *p > 0)?,
    ))
}

fn destination(data: &Path) -> PathBuf {
    let root = data.join("runtimes/rbitnet").join(VERSION);
    if cuda() {
        root.join("cuda-win64").join(CLI)
    } else {
        root.join(CLI)
    }
}

pub fn executable(data: &Path) -> Option<PathBuf> {
    let path = destination(data);
    if cuda() {
        return cuda_complete(path.parent()?).then_some(path);
    }
    path.is_file()
        .then_some(path)
        .or_else(|| which::which(CLI).ok())
}

pub fn can_start(data: &Path, base: &str) -> bool {
    bind_address(base).is_some() && (release().is_some() || executable(data).is_some())
}

fn cuda_complete(dir: &Path) -> bool {
    [
        CLI,
        "cuda/rbitnet_cuda_quant64.dll",
        "cuda/cublas64_13.dll",
        "cuda/cublasLt64_13.dll",
    ]
    .iter()
    .all(|file| dir.join(file).is_file())
}

fn extract(bytes: std::fs::File, mut out: impl io::Write) -> io::Result<()> {
    if cfg!(windows) {
        let mut archive = zip::ZipArchive::new(bytes)?;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?;
            if file.is_file() && Path::new(file.name()).file_name() == Some(CLI.as_ref()) {
                return io::copy(&mut file, &mut out).map(|_| ());
            }
        }
    } else {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
        for entry in archive.entries()? {
            let mut file = entry?;
            if file.header().entry_type().is_file()
                && file.path()?.file_name() == Some(CLI.as_ref())
            {
                return io::copy(&mut file, &mut out).map(|_| ());
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "Rbitnet CLI missing",
    ))
}

use std::sync::atomic::{AtomicU64, Ordering};
static RECEIVED: AtomicU64 = AtomicU64::new(0);
static TOTAL: AtomicU64 = AtomicU64::new(0);

pub fn progress() -> serde_json::Value {
    serde_json::json!({"received":RECEIVED.load(Ordering::Relaxed),"total":TOTAL.load(Ordering::Relaxed)})
}

struct Artifact {
    name: &'static str,
    url: &'static str,
    digest: &'static str,
    bytes: u64,
}

#[derive(Clone, Copy)]
struct Model {
    size: &'static str,
    directory: &'static str,
    files: &'static [Artifact],
}

const LLAMA_TOKENIZER: Artifact = Artifact {
    name: "tokenizer.json",
    url: "https://huggingface.co/unsloth/Llama-3.2-1B-Instruct/resolve/5a8abab4a5d6f164389b1079fb721cfab8d7126c/tokenizer.json",
    digest: "6b9e4e7fb171f92fd137b777cc2714bf87d11576700a1dcd7a399e7bbe39537b",
    bytes: 17209920,
};

const SMALL: Model = Model {
    size: "1B",
    directory: "llama-3.2-1B-instruct-q4_k_m",
    files: &[
        Artifact {
            name: "model.gguf",
            url: "https://huggingface.co/unsloth/Llama-3.2-1B-Instruct-GGUF/resolve/b69aef112e9f895e6f98d7ae0949f72ff09aa401/Llama-3.2-1B-Instruct-Q4_K_M.gguf",
            digest: "3f5a22426976ab26cfe84dba63c1d08391717abb1af893e10f1b2968d862dcc1",
            bytes: 807694368,
        },
        LLAMA_TOKENIZER,
    ],
};

const LARGE: Model = Model {
    size: "3B",
    directory: "llama-3.2-3B-instruct-q4_k_m",
    files: &[
        Artifact {
            name: "model.gguf",
            url: "https://huggingface.co/unsloth/Llama-3.2-3B-Instruct-GGUF/resolve/e7d0997e49c9cb00d88b4c1a6a16aa894b0bbc31/Llama-3.2-3B-Instruct-Q4_K_M.gguf",
            digest: "6c99cc00ae910f6a532a80022cb4bc1939094527a089c29294b841c0bd87f74d",
            bytes: 2019377600,
        },
        LLAMA_TOKENIZER,
    ],
};

const QWEN: Model = Model {
    size: "35B-A3B",
    directory: "qwen4-35b-a3b-ud-iq2-xxs",
    files: &[
        Artifact {
            name: "Qwen4-35B-A3B-UD-IQ2_XXS-00001-of-00002.gguf",
            url: "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/3260a77d6f04ad2a5b227b1915b6a1d148140fad/UD-IQ2_XXS/Qwen4-35B-A3B-UD-IQ2_XXS-00001-of-00002.gguf",
            digest: "a3279790ac5ed52479275f9d7877f473f98261620541184d51a46d4414e2cc3b",
            bytes: 11876524128,
        },
        Artifact {
            name: "Qwen4-35B-A3B-UD-IQ2_XXS-00002-of-00002.gguf",
            url: "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/3260a77d6f04ad2a5b227b1915b6a1d148140fad/UD-IQ2_XXS/Qwen4-35B-A3B-UD-IQ2_XXS-00002-of-00002.gguf",
            digest: "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4",
            bytes: 11520258240,
        },
        Artifact {
            name: "tokenizer.json",
            url: "https://huggingface.co/Qwen/Qwen4-35B-A3B/resolve/c93e56b88723044caa5fb44d752795e41f7a0cc8/tokenizer-compat/tokenizer.json",
            digest: "acfb8b5f1aefe5b6705cb33f4bd82e0525efcd6c26658f26a15397696983262e",
            bytes: 13305274,
        },
    ],
};

fn select_model(free_mib: u64, ram_gib: u64) -> Model {
    if free_mib >= 12288 && ram_gib >= 32 {
        QWEN
    } else if free_mib >= 8192 {
        LARGE
    } else {
        SMALL
    }
}

fn free_vram() -> u64 {
    if !cuda() {
        return 0;
    }
    let mut cmd = std::process::Command::new("nvidia-smi");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args(["--query-gpu=memory.free", "--format=csv,noheader,nounits"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()?
                .trim()
                .parse()
                .ok()
        })
        .unwrap_or_default()
}

fn model_dir(data: &Path, model: Model) -> PathBuf {
    data.join("models/rbitnet").join(model.directory)
}

pub fn profile_id(data: &Path) -> String {
    format!("{:x}", Sha256::digest(data.as_os_str().as_encoded_bytes()))
}

fn complete(dir: &Path, f: &Artifact) -> bool {
    dir.join(f.name)
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == f.bytes)
}

fn partial_path(dir: &Path, digest: &str) -> PathBuf {
    dir.join(format!("{digest}.part"))
}

fn missing_bytes(data: &Path, model: Model) -> u64 {
    let dir = model_dir(data, model);
    model
        .files
        .iter()
        .filter(|f| !complete(&dir, f))
        .map(|f| {
            let saved = partial_path(&dir, f.digest)
                .symlink_metadata()
                .ok()
                .filter(|m| m.is_file() && m.len() <= f.bytes)
                .map_or(0, |m| m.len());
            f.bytes - saved
        })
        .sum()
}

pub fn recommendation(data: &Path) -> Option<serde_json::Value> {
    if ["RBITNET_MODEL", "RBITNET_MODEL_REGISTRY"]
        .iter()
        .any(|k| std::env::var_os(k).is_some())
    {
        return None;
    }
    let free = free_vram();
    let model = select_model(free, crate::cookbook_models::detect_host_ram_gb());
    let remaining = missing_bytes(data, model);
    Some(
        serde_json::json!({"size":model.size,"cuda":free>=4096,"cached":remaining==0,
        "remaining":{"1B":missing_bytes(data,SMALL),"3B":missing_bytes(data,LARGE),"35B-A3B":missing_bytes(data,QWEN)}}),
    )
}

async fn prepare_model(
    data: &Path,
    model: Model,
    command: &mut Command,
    restoring: bool,
    gpu: bool,
) -> Result<(), String> {
    let dir = model_dir(data, model);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let remaining = missing_bytes(data, model);
    if remaining > 0 && fs2::available_space(&dir).map_err(|e| e.to_string())? < remaining {
        return Err(format!(
            "Insufficient disk space: {remaining} bytes required"
        ));
    }
    TOTAL.store(model.files.iter().map(|f| f.bytes).sum(), Ordering::Relaxed);
    RECEIVED.store(
        model
            .files
            .iter()
            .filter(|f| complete(&dir, f))
            .map(|f| f.bytes)
            .sum(),
        Ordering::Relaxed,
    );
    let downloads = model
        .files
        .iter()
        .filter(|f| !complete(&dir, f))
        .map(|f| async {
            if restoring {
                return Err("Model files missing. Restart installation from the Cookbook.".into());
            }
            let file = download(&dir, f.url, f.digest, f.bytes, true).await?;
            file.persist(dir.join(f.name)).map_err(|e| e.to_string())?;
            Ok::<(), String>(())
        });
    futures_util::future::try_join_all(downloads).await?;
    command
        .env("RBITNET_MODEL", dir.join(model.files[0].name))
        .env("RBITNET_TOKENIZER", dir.join("tokenizer.json"));
    if model.size == QWEN.size {
        command
            .env("RBITNET_MAX_CONCURRENT", "1")
            .env("RBITNET_MAX_SEQ", "2048");
        if !gpu || free_vram() < 12288 {
            if restoring && crate::cookbook_models::detect_host_ram_gb() >= 32 {
                tracing::warn!("Restoring Qwen4 on CPU because hybrid CUDA is unavailable");
                command.env("RBITNET_BACKEND", "cpu");
                return Ok(());
            }
            return Err("Qwen4 requires hybrid CUDA with 12 GiB free VRAM or 32 GiB RAM for CPU restoration".into());
        }
        command.env("RBITNET_BACKEND", "hybrid");
        // Rbitnet v0.3.2 Windows CUDA profile for UD-IQ2_XXS.
        for (key, value) in [
            ("CHUNK_TOKENS", "512"),
            ("MMQ", "1"),
            ("MMQ_TILE", "16"),
            ("MMQ_SHARED", "0"),
            ("DENSE_MMA", "1"),
            ("EXPERT_MMA", "1"),
            ("MMA_TILE", "32"),
            ("IQ_PIPELINE", "1"),
            ("IQ_PREPACK", "0"),
            ("GRAPHS", "1"),
            ("PREFILL_GRAPHS", "0"),
        ] {
            command.env(format!("RBITNET_QWEN4_CUDA_{key}"), value);
        }
    } else {
        command.env("RBITNET_CHAT_FORMAT", "llama3");
    }
    Ok(())
}

// Each 32-byte record is the SHA-256 of the entire prefix through that block.
// Only the pinned digest below can authorize installation of the finished file.
const CHECKPOINT_BYTES: usize = 16 * 1024 * 1024;

async fn recover_prefix(
    stream: &mut tokio::fs::File,
    checkpoints: &mut tokio::fs::File,
    limit: u64,
    url: &str,
) -> io::Result<(Sha256, u64)> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
    let len = stream.metadata().await?.len();
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buf = vec![0; CHECKPOINT_BYTES];
    let records = checkpoints.metadata().await?.len() / 32;
    let mut index = 0;
    while size < len && len <= limit {
        let n = (len - size).min(CHECKPOINT_BYTES as u64) as usize;
        stream.read_exact(&mut buf[..n]).await?;
        let mut next = hash.clone();
        next.update(&buf[..n]);
        if n == CHECKPOINT_BYTES {
            let actual = next.clone().finalize();
            if index < records {
                let mut expected = [0; 32];
                checkpoints.read_exact(&mut expected).await?;
                if expected[..] != actual[..] {
                    break;
                }
            } else {
                // Older downloads may predate the checkpoint file.
                checkpoints.write_all(&actual).await?;
            }
            index += 1;
        }
        hash = next;
        size += n as u64;
        RECEIVED.fetch_add(n as u64, Ordering::Relaxed);
    }
    if size != len {
        tracing::warn!(url, len, size, "Discarding corrupt Rbitnet partial suffix");
        stream.set_len(size).await?;
        stream.seek(io::SeekFrom::Start(size)).await?;
    }
    checkpoints.flush().await?;
    checkpoints.set_len(index * 32).await?;
    checkpoints.seek(io::SeekFrom::End(0)).await?;
    Ok((hash, size))
}

async fn download(
    dir: &Path,
    url: &str,
    digest: &str,
    limit: u64,
    track: bool,
) -> Result<tempfile::NamedTempFile, String> {
    let client = reqwest::Client::new();
    let deadline =
        tokio::time::Instant::now() + Duration::from_secs(if track { 5400 } else { 900 });
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut file = if track {
        open_partial(dir, digest).map_err(|e| e.to_string())?
    } else {
        tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?
    };
    let sidecar = file.path().with_extension("part.sha256");
    let mut checkpoints = if track {
        if sidecar.symlink_metadata().is_ok_and(|m| !m.is_file()) {
            return Err("Invalid Rbitnet checkpoint file".into());
        }
        Some(
            tokio::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&sidecar)
                .await
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let mut stream =
        tokio::fs::File::from_std(file.as_file().try_clone().map_err(|e| e.to_string())?);
    let (mut hash, mut size) = if let Some(records) = &mut checkpoints {
        let (hash, size) = recover_prefix(&mut stream, records, limit, url)
            .await
            .map_err(|e| e.to_string())?;
        if size > 0 {
            tracing::info!(url, size, "Recovered Rbitnet partial download from disk");
        }
        (hash, size)
    } else {
        (Sha256::new(), 0)
    };
    let mut archive = tokio::io::BufWriter::with_capacity(1024 * 1024, stream);

    // Keep the temporary file and the running SHA-256 across interrupted model transfers.
    const MAX_MODEL_RETRIES: u64 = 10;
    let max_retries = if track { MAX_MODEL_RETRIES } else { 0 };
    let mut repaired = false;
    let mut retries = 0;
    loop {
        if size == limit {
            tokio::io::AsyncWriteExt::flush(&mut archive)
                .await
                .map_err(|e| e.to_string())?;
            if format!("{:x}", hash.clone().finalize()) == digest || !track || repaired {
                break;
            }
            // Corrupt tail or legacy partial without a checkpoint. Bound the full retry.
            use tokio::io::AsyncSeekExt;
            tracing::warn!(
                url,
                size,
                "Rbitnet SHA-256 mismatch; retrying this file from zero"
            );
            archive
                .get_mut()
                .set_len(0)
                .await
                .map_err(|e| e.to_string())?;
            archive.rewind().await.map_err(|e| e.to_string())?;
            if let Some(records) = &mut checkpoints {
                records.set_len(0).await.map_err(|e| e.to_string())?;
                records.rewind().await.map_err(|e| e.to_string())?;
            }
            RECEIVED.fetch_sub(size, Ordering::Relaxed);
            size = 0;
            hash = Sha256::new();
            repaired = true;
        }
        if retries > 0 {
            tracing::warn!(
                url,
                size,
                retries,
                "Resuming interrupted Rbitnet model download"
            );
            tokio::time::sleep_until(
                deadline.min(tokio::time::Instant::now() + Duration::from_secs(retries)),
            )
            .await;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("Rbitnet download timed out".into());
        }
        let mut request = client
            .get(url)
            .timeout(deadline.saturating_duration_since(tokio::time::Instant::now()));
        if size > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={size}-"));
        }
        let mut response = match request.send().await.and_then(|r| r.error_for_status()) {
            Ok(response) => response,
            Err(e)
                if retries < max_retries
                    && (e.is_connect()
                        || e.is_timeout()
                        || e.status().is_some_and(|s| s.is_server_error())) =>
            {
                retries += 1;
                continue;
            }
            Err(e) => return Err(e.without_url().to_string()),
        };
        if size > 0 {
            let range = format!("bytes {size}-{}/{limit}", limit - 1);
            if response.status() != reqwest::StatusCode::PARTIAL_CONTENT
                || response
                    .headers()
                    .get(reqwest::header::CONTENT_RANGE)
                    .and_then(|h| h.to_str().ok())
                    != Some(range.as_str())
            {
                return Err("Rbitnet: invalid download resume range".into());
            }
            tracing::info!(url, range, retries, "Rbitnet resume range confirmed");
        }
        loop {
            use tokio::io::AsyncWriteExt;
            let chunk = match response.chunk().await {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(_) if size < limit && retries < max_retries => break,
                Err(e) => return Err(e.without_url().to_string()),
            };
            if chunk.len() as u64 > limit - size {
                return Err("Rbitnet download too large".into());
            }
            let mut rest = &chunk[..];
            while !rest.is_empty() {
                let left = CHECKPOINT_BYTES - (size % CHECKPOINT_BYTES as u64) as usize;
                let (part, tail) = rest.split_at(left.min(rest.len()));
                archive.write_all(part).await.map_err(|e| e.to_string())?;
                hash.update(part);
                size += part.len() as u64;
                if let Some(records) = &mut checkpoints {
                    RECEIVED.fetch_add(part.len() as u64, Ordering::Relaxed);
                    if part.len() == left {
                        archive.flush().await.map_err(|e| e.to_string())?;
                        records
                            .write_all(&hash.clone().finalize())
                            .await
                            .map_err(|e| e.to_string())?;
                        records.flush().await.map_err(|e| e.to_string())?;
                    }
                }
                rest = tail;
            }
            // Model lengths are exact. A missing HTTP trailer after the last
            // byte must not bypass the pinned digest or the repair attempt.
            if track && size == limit {
                break;
            }
        }
        if !track {
            break;
        }
        if size == limit {
            continue;
        }
        if retries == max_retries {
            return Err(format!(
                "Rbitnet model download incomplete after {max_retries} retries"
            ));
        }
        retries += 1;
    }
    tokio::io::AsyncWriteExt::flush(&mut archive)
        .await
        .map_err(|e| e.to_string())?;
    drop(archive);
    drop(checkpoints);
    if track {
        let _ = tokio::fs::remove_file(sidecar).await;
    }
    if format!("{:x}", hash.finalize()) != digest {
        file.disable_cleanup(false);
        return Err("Rbitnet SHA-256 mismatch".into());
    }
    tracing::info!(
        url,
        bytes = size,
        sha256 = digest,
        "Rbitnet download verified"
    );
    Ok(file)
}

// A digest pins the partial to one artifact even if a published filename is reused.
fn open_partial(dir: &Path, digest: &str) -> io::Result<tempfile::NamedTempFile> {
    let path = partial_path(dir, digest);
    if path.symlink_metadata().is_ok_and(|m| !m.is_file()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid Rbitnet partial file",
        ));
    }
    let handle = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    fs2::FileExt::try_lock_exclusive(&handle)?;
    let mut temp = tempfile::TempPath::try_from_path(path)?;
    temp.disable_cleanup(true);
    Ok(tempfile::NamedTempFile::from_parts(handle, temp))
}

fn install_cuda_stage(stage: &Path, dir: &Path) -> io::Result<()> {
    if !cuda_complete(stage) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Incomplete CUDA package",
        ));
    }
    if !dir.try_exists()? {
        return std::fs::rename(stage, dir);
    }
    if cuda_complete(dir) {
        return Ok(());
    }
    // Windows cannot rename over a directory. Keep the old package available
    // for rollback until the verified replacement is in place.
    let backup = tempfile::tempdir_in(dir.parent().unwrap())?;
    let previous = backup.path().join("previous");
    std::fs::rename(dir, &previous)?;
    if let Err(error) = std::fs::rename(stage, dir) {
        if let Err(restore) = std::fs::rename(&previous, dir) {
            let saved = backup.keep();
            return Err(io::Error::new(
                restore.kind(),
                format!(
                    "CUDA installation failed ({error}), rollback failed ({restore}), backup at {}",
                    saved.display()
                ),
            ));
        }
        return Err(error);
    }
    Ok(())
}

async fn install(path: PathBuf) -> Result<PathBuf, String> {
    let (suffix, digest) = release().ok_or("Unsupported platform")?;
    let url = format!("https://github.com/azerothl/Rbitnet/releases/download/{VERSION}/rbitnet-server-{VERSION}-{suffix}");
    let dir = if cuda() {
        path.parent().unwrap().parent().unwrap()
    } else {
        path.parent().unwrap()
    };
    let limit = if cuda() { 512 } else { 40 } * 1024 * 1024;
    let archive = download(dir, &url, digest, limit, false).await?;
    let mut bytes = archive.reopen().map_err(|e| e.to_string())?;
    let extraction = EXTRACTING.lock().await;
    tokio::task::spawn_blocking(move || -> io::Result<PathBuf> {
        let _extraction = extraction;
        bytes.rewind()?;
        let dir = path.parent().unwrap();
        if cuda() {
            let stage = tempfile::tempdir_in(dir.parent().unwrap())?;
            zip::ZipArchive::new(bytes)?.extract(stage.path())?;
            install_cuda_stage(stage.path(), dir)?;
            return Ok(path);
        }
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        extract(bytes, &mut tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tmp.as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o700))?;
        }
        tmp.persist_noclobber(&path)?;
        Ok(path)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
struct ManagedModel {
    address: std::net::SocketAddr,
    model: String,
    size: Option<String>,
    configured_path_id: Option<String>,
    executable_id: String,
}

fn configured_path_id() -> Option<String> {
    std::env::var_os("RBITNET_MODEL")
        .filter(|p| !p.is_empty())
        .map(|p| profile_id(Path::new(&p)))
}

fn managed_path(data: &Path) -> PathBuf {
    data.join("runtimes/rbitnet/managed.json")
}

fn save_managed(data: &Path, model: &ManagedModel) -> io::Result<()> {
    let path = managed_path(data);
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut tmp, model)?;
    tmp.persist(path)?;
    Ok(())
}

fn read_managed(data: &Path) -> Option<ManagedModel> {
    serde_json::from_slice(&std::fs::read(managed_path(data)).ok()?).ok()
}

fn clear_managed(data: &Path) -> Result<(), String> {
    match std::fs::remove_file(managed_path(data)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

// A custom CLI can support backends the packaged CUDA probe cannot detect.
// Only choose a fallback when the user left backend selection to Akasha.
fn configured_backend(explicit: bool, cuda_package: bool, restoring: bool) -> Option<&'static str> {
    if explicit {
        None
    } else if cuda_package {
        Some("cuda")
    } else {
        restoring.then_some("cpu")
    }
}

fn saved_executable(data: &Path, saved: &ManagedModel) -> Option<PathBuf> {
    let root = data.join("runtimes/rbitnet").join(VERSION);
    // The CUDA distribution also supports CPU inference. A failed GPU probe
    // must not redirect a saved installation to a different PATH executable.
    let cuda_dir = root.join("cuda-win64");
    let mut candidates = vec![root.join(CLI)];
    if cuda_complete(&cuda_dir) {
        candidates.push(cuda_dir.join(CLI));
    }
    candidates.extend(executable(data));
    candidates
        .into_iter()
        .find(|p| p.is_file() && profile_id(p) == saved.executable_id)
}

pub async fn restore(data: PathBuf, router: std::sync::Arc<akasha_llm::LLMRouter>) {
    let Some(saved) = read_managed(&data) else {
        return;
    };
    let base = crate::cookbook_models::resolve_rbitnet_base_url(&router);
    if bind_address(&base) != Some(saved.address)
        || saved.configured_path_id != configured_path_id()
        || (saved.size.is_none() && saved.configured_path_id.is_none())
        || !router.routes_by_category().values().any(|route| {
            route
                .primary
                .as_ref()
                .is_some_and(|p| p.provider == "bitnet" && p.model == saved.model)
        })
    {
        return;
    }
    if let Err(error) = launch(&data, &base, saved.size.as_deref(), Some(&saved)).await {
        tracing::warn!(%error, "Could not restore managed Rbitnet model");
    }
}

pub async fn start(data: &Path, base: &str, requested: Option<&str>) -> Result<(), String> {
    launch(data, base, requested, None).await
}

async fn launch(
    data: &Path,
    base: &str,
    requested: Option<&str>,
    restore: Option<&ManagedModel>,
) -> Result<(), String> {
    let mut stopping = STOPPING.subscribe();
    if *stopping.borrow() {
        return Err("Daemon shutting down".into());
    }
    tokio::select! {
        biased;
        _ = stopping.changed() => Err("Daemon shutting down".into()),
        result = start_inner(data, base, requested, restore) => result,
    }
}

async fn model_ready(client: &reqwest::Client, base: &str) -> Result<bool, String> {
    let root = base.trim_end_matches('/').trim_end_matches("/v1");
    match client.get(format!("{root}/ready")).send().await {
        Ok(r) if r.status().is_success() => Ok(true),
        Ok(r) if r.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE => Ok(false),
        Err(e) if e.is_timeout() || e.is_connect() => Ok(false),
        Err(e) => Err(e.to_string()),
        Ok(r) => Err(format!("Rbitnet: {}", r.text().await.unwrap_or_default())),
    }
}

async fn start_inner(
    data: &Path,
    base: &str,
    requested: Option<&str>,
    restore: Option<&ManagedModel>,
) -> Result<(), String> {
    let address = bind_address(base).ok_or("Expected a local Rbitnet URL with port")?;
    // A reopened WebView can rejoin a transfer still owned by the daemon.
    let mut server = SERVER.lock().await;
    let previous = read_managed(data);
    if restore.is_some() && previous.as_ref() != restore {
        // An explicit Cookbook install superseded this queued startup.
        return Ok(());
    }
    // A previous request may have been dropped during extraction.
    drop(EXTRACTING.lock().await);
    RECEIVED.store(0, Ordering::Relaxed);
    TOTAL.store(0, Ordering::Relaxed);
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| e.to_string())?;
    let needs_model = requested.is_some()
        || std::env::var_os("RBITNET_MODEL").is_some_and(|path| !path.is_empty());
    let owned = match server.as_mut() {
        Some(child) => child.try_wait().map_err(|e| e.to_string())?.is_none(),
        None => false,
    };
    let switching =
        requested.is_some() && previous.as_ref().and_then(|m| m.size.as_deref()) != requested;
    if crate::cookbook_models::probe_rbitnet(&client, base).await.0 {
        if !needs_model {
            return Ok(());
        }
        if !switching {
            let actual = wait_until_ready(None, &client, base, true).await?;
            if let Some(saved) = previous.as_ref() {
                if actual.as_deref() != Some(saved.model.as_str()) {
                    return Err("Rbitnet is serving a different model".into());
                }
            }
            return Ok(());
        }
        if !owned {
            return Err("A different Rbitnet server is already running".into());
        }
    } else if owned {
        return Err("Rbitnet is running but not responding".into());
    }
    let selected = if let Some(size) = requested {
        let plan = recommendation(data).ok_or("Existing Rbitnet configuration")?;
        let model = match size {
            "1B" => SMALL,
            "3B" if restore.is_some() || plan["size"] != "1B" => LARGE,
            "35B-A3B" if restore.is_some() || plan["size"] == QWEN.size => QWEN,
            _ => return Err("Model unavailable. Refresh the catalogue.".into()),
        };
        let gpu = plan["cuda"] == true && (size != "3B" || plan["size"] != "1B");
        Some((model, gpu))
    } else {
        None
    };
    if switching && owned {
        stop_child(&mut server).await;
    }
    std::net::TcpListener::bind(address).map_err(|e| format!("{address}: {e}"))?;
    if restore.is_none() && needs_model {
        // Never revive an older route while the new model is partially downloaded.
        clear_managed(data)?;
    }
    let cli = match restore {
        Some(saved) => saved_executable(data, saved).ok_or("Rbitnet is no longer installed")?,
        None => match executable(data) {
            Some(path) => path,
            None => install(destination(data)).await?,
        },
    };
    // The hardware can change between installation and restore. Only the
    // packaged CUDA executable is known to support automatic GPU selection.
    let cuda_package = cuda() && cli == destination(data);
    let executable_id = profile_id(&cli);
    let mut command = Command::new(cli);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    if let Some((model, gpu)) = selected {
        let gpu = gpu && cuda_package;
        command.env("RBITNET_BACKEND", if gpu { "cuda" } else { "cpu" });
        prepare_model(data, model, &mut command, restore.is_some(), gpu).await?;
    } else if let Some(backend) = configured_backend(
        std::env::var_os("RBITNET_BACKEND").is_some(),
        cuda_package,
        restore.is_some(),
    ) {
        command.env("RBITNET_BACKEND", backend);
    }
    let child = command
        .arg("serve")
        .env("RBITNET_BIND", address.to_string())
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    // Register the child before the first await so shutdown can reap it even
    // when the readiness future is cancelled.
    let child = server.insert(child);
    let result = wait_until_ready(Some(child), &client, base, needs_model)
        .await
        .and_then(|model| {
            if let Some(model) = model.filter(|_| needs_model) {
                if let Some(saved) = restore {
                    if saved.model != model {
                        return Err("Rbitnet loaded a different model".into());
                    }
                } else {
                    save_managed(
                        data,
                        &ManagedModel {
                            address,
                            model,
                            size: requested.map(str::to_owned),
                            configured_path_id: configured_path_id(),
                            executable_id,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        });
    if result.is_err() {
        stop_child(&mut server).await;
    }
    result
}

async fn wait_until_ready(
    mut child: Option<&mut Child>,
    client: &reqwest::Client,
    base: &str,
    needs_model: bool,
) -> Result<Option<String>, String> {
    // Loading a 23 GB model from disk on CPU can take several minutes.
    let deadline =
        tokio::time::Instant::now() + Duration::from_secs(if needs_model { 600 } else { 60 });
    while tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Some(child) = child.as_mut() {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                return Err(format!("Rbitnet exited ({status})"));
            }
        }
        let (running, models) = crate::cookbook_models::probe_rbitnet(client, base).await;
        if running {
            if needs_model && (models.is_empty() || !model_ready(client, base).await?) {
                continue;
            }
            return Ok(models.into_iter().next());
        }
    }
    Err("Rbitnet startup timeout".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_backend_preserves_overrides_and_falls_back_on_restore() {
        for cuda in [false, true] {
            for restoring in [false, true] {
                assert_eq!(configured_backend(true, cuda, restoring), None);
            }
        }
        assert_eq!(configured_backend(false, false, false), None);
        assert_eq!(configured_backend(false, false, true), Some("cpu"));
        assert_eq!(configured_backend(false, true, true), Some("cuda"));
        assert_eq!(configured_backend(false, true, false), Some("cuda"));
    }

    #[tokio::test]
    async fn restore_preserves_model_choice_and_never_downloads_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let saved = ManagedModel {
            address: "127.0.0.1:8080".parse().unwrap(),
            model: "rbitnet-llama".into(),
            size: Some(SMALL.size.into()),
            configured_path_id: None,
            executable_id: "test".into(),
        };
        save_managed(dir.path(), &saved).unwrap();
        let stored = read_managed(dir.path()).unwrap();
        assert_eq!(stored.size.as_deref(), Some("1B"));
        clear_managed(dir.path()).unwrap();
        assert!(read_managed(dir.path()).is_none());
        let mut command = Command::new(CLI);
        let error = prepare_model(dir.path(), SMALL, &mut command, true, false)
            .await
            .unwrap_err();
        assert!(error.contains("Model files missing"));
        assert_eq!(
            std::fs::read_dir(model_dir(dir.path(), SMALL))
                .unwrap()
                .count(),
            0
        );
    }

    #[test]
    fn incomplete_cuda_install_can_be_replaced() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("cuda-win64");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(CLI), b"old").unwrap();
        let stage = tempfile::tempdir_in(root.path()).unwrap();
        assert!(install_cuda_stage(stage.path(), &dir).is_err());
        assert_eq!(std::fs::read(dir.join(CLI)).unwrap(), b"old");
        std::fs::create_dir(stage.path().join("cuda")).unwrap();
        for file in [
            CLI,
            "cuda/rbitnet_cuda_quant64.dll",
            "cuda/cublas64_13.dll",
            "cuda/cublasLt64_13.dll",
        ] {
            std::fs::write(stage.path().join(file), b"new").unwrap();
        }
        install_cuda_stage(stage.path(), &dir).unwrap();
        assert!(cuda_complete(&dir));
        assert_eq!(std::fs::read(dir.join(CLI)).unwrap(), b"new");
    }

    #[tokio::test]
    async fn loading_model_can_be_polled_until_ready() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let models = ("GET /v1/models ", "200 OK", r#"{"data":[{"id":"local"}]}"#);
            for (request, status, body) in [
                models,
                ("GET /ready ", "503 Service Unavailable", ""),
                models,
                ("GET /ready ", "200 OK", ""),
            ] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut lines = BufReader::new(&mut socket).lines();
                assert!(lines
                    .next_line()
                    .await
                    .unwrap()
                    .unwrap()
                    .starts_with(request));
                while let Some(line) = lines.next_line().await.unwrap() {
                    if line.is_empty() {
                        break;
                    }
                }
                socket
                    .write_all(
                        format!(
                            "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            }
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        tokio::time::timeout(
            Duration::from_secs(5),
            wait_until_ready(None, &client, &base, true),
        )
        .await
        .unwrap()
        .unwrap();
        server.await.unwrap();
    }

    #[test]
    fn model_selection() {
        assert_eq!(select_model(12288, 32).size, QWEN.size);
        assert_eq!(select_model(12287, 64).size, LARGE.size);
        assert_eq!(select_model(16384, 16).size, LARGE.size);
        assert_eq!(select_model(0, 64).size, "1B");
        assert_eq!(select_model(8191, 64).size, "1B");
        assert_eq!(select_model(8192, 64).size, "3B");
    }

    #[test]
    fn qwen_download_counts_both_shards_and_tokenizer() {
        let data = tempfile::tempdir().unwrap();
        let dir = model_dir(data.path(), QWEN);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(missing_bytes(data.path(), QWEN), 23_410_087_642);
        assert!(QWEN.files[0].name.ends_with("00001-of-00002.gguf"));
        assert!(QWEN.files[1].name.ends_with("00002-of-00002.gguf"));
        let tokenizer = dir.join("tokenizer.json");
        let file = std::fs::File::create(tokenizer).unwrap();
        file.set_len(10).unwrap();
        assert_eq!(missing_bytes(data.path(), QWEN), 23_410_087_642);
        file.set_len(13_305_274).unwrap();
        assert_eq!(missing_bytes(data.path(), QWEN), 23_396_782_368);
    }

    #[test]
    fn gpu_requirements() {
        assert!(compatible("8.9", "| CUDA UMD Version: 13.3 |"));
        assert!(compatible("7.5", "CUDA Version: 13.4"));
        assert!(!compatible("7.0", "CUDA Version: 13.3"));
        assert!(!compatible("8.9", "CUDA Version: 13.2"));
        assert!(!compatible("N/A", "unknown"));
    }

    #[test]
    fn local_only() {
        assert_eq!(
            bind_address("http://localhost:9000/v1/")
                .unwrap()
                .to_string(),
            "127.0.0.1:9000"
        );
        for url in [
            "http://0.0.0.0:8080",
            "http://example.org:8080",
            "http://localhost:8080/proxy",
            "https://localhost:8080",
        ] {
            assert!(bind_address(url).is_none());
        }
    }

    #[tokio::test]
    async fn restart_hashes_partial_and_requests_only_the_suffix() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let dir = tempfile::tempdir().unwrap();
        let digest = format!("{:x}", Sha256::digest(b"abcdef"));
        let mut partial = open_partial(dir.path(), &digest).unwrap();
        std::io::Write::write_all(&mut partial, b"abc").unwrap();
        drop(partial);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/model", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut lines = BufReader::new(&mut socket).lines();
            let mut resumed = false;
            while let Some(line) = lines.next_line().await.unwrap() {
                if line.is_empty() {
                    break;
                }
                resumed |= line.eq_ignore_ascii_case("range: bytes=3-");
            }
            assert!(resumed);
            socket.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-5/6\r\nContent-Length: 3\r\n\r\ndef").await.unwrap();
        });
        let file = download(dir.path(), &url, &digest, 6, true).await.unwrap();
        server.await.unwrap();
        drop(file);
        // A restart after the last write but before rename must need no network.
        let file = download(dir.path(), &url, &digest, 6, true).await.unwrap();
        let path = dir.path().join("model.gguf");
        file.persist(&path).unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"abcdef");
        assert!(!partial_path(dir.path(), &digest).exists());
    }

    #[tokio::test]
    async fn corrupt_completed_partial_restarts_once_and_checks_replacement() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for valid in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let digest = format!("{:x}", Sha256::digest(b"abcdef"));
            let path = partial_path(dir.path(), &digest);
            std::fs::write(&path, b"broken").unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/model", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 1024];
                let n = socket.read(&mut request).await.unwrap();
                assert!(!String::from_utf8_lossy(&request[..n])
                    .to_lowercase()
                    .contains("range:"));
                let body = if valid { "abcdef" } else { "broken" };
                socket
                    .write_all(
                        // Drop the connection after the data, before the zero-length chunk.
                        format!(
                            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n6\r\n{body}\r\n"
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            });
            let result = download(dir.path(), &url, &digest, 6, true).await;
            server.await.unwrap();
            if valid {
                drop(result.unwrap());
                assert_eq!(std::fs::read(path).unwrap(), b"abcdef");
            } else {
                assert!(result.unwrap_err().contains("SHA-256"));
                assert!(!path.exists());
            }
        }
    }

    #[tokio::test]
    async fn corrupt_checkpoint_rolls_back_to_last_matching_block() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.part");
        let index = dir.path().join("model.part.sha256");
        let mut bytes = vec![1; CHECKPOINT_BYTES * 2 + 19];
        let mut records = Sha256::digest(&bytes[..CHECKPOINT_BYTES]).to_vec();
        records.extend_from_slice(&Sha256::digest(&bytes[..2 * CHECKPOINT_BYTES]));
        bytes[CHECKPOINT_BYTES + 7] ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        std::fs::write(&index, records).unwrap();
        let mut file = tokio::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .await
            .unwrap();
        let mut checkpoints = tokio::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(index)
            .await
            .unwrap();
        let (hash, size) = recover_prefix(&mut file, &mut checkpoints, bytes.len() as u64, "test")
            .await
            .unwrap();
        assert_eq!(size, CHECKPOINT_BYTES as u64);
        assert_eq!(file.metadata().await.unwrap().len(), size);
        assert_eq!(checkpoints.metadata().await.unwrap().len(), 32);
        assert_eq!(hash.finalize(), Sha256::digest(&bytes[..CHECKPOINT_BYTES]));
    }

    #[tokio::test]
    async fn interrupted_model_resumes_after_five_cuts() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/model", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for (offset, body) in "abcdef".chars().enumerate() {
                let status = if offset == 0 {
                    "200 OK".to_owned()
                } else {
                    format!("206 Partial Content\r\nContent-Range: bytes {offset}-5/6")
                };
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut lines = BufReader::new(&mut socket).lines();
                let mut resume = false;
                while let Some(line) = lines.next_line().await.unwrap() {
                    if line.is_empty() {
                        break;
                    }
                    resume |= line.eq_ignore_ascii_case(&format!("range: bytes={offset}-"));
                }
                assert_eq!(resume, offset > 0);
                // Advertise the remaining bytes, then close after just one.
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    6 - offset
                );
                socket.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let digest = format!("{:x}", Sha256::digest(b"abcdef"));
        let file = download(dir.path(), &url, &digest, 6, true).await.unwrap();
        server.await.unwrap();
        let path = file.path().to_owned();
        drop(file);
        assert_eq!(std::fs::read(path).unwrap(), b"abcdef");
    }

    #[tokio::test]
    async fn shutdown_cancels_pending_start_and_releases_server() {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { start(dir.path(), &base, None).await });
        let (_socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let extraction = EXTRACTING.lock().await;
        let mut shutdown = Box::pin(shutdown());
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut shutdown)
                .await
                .is_err()
        );
        drop(extraction);
        tokio::time::timeout(Duration::from_secs(1), shutdown)
            .await
            .unwrap();
        assert_eq!(task.await.unwrap().unwrap_err(), "Daemon shutting down");
        assert!(SERVER.lock().await.is_none());
        enable_startup();
    }

    #[tokio::test]
    #[ignore = "downloads and runs the official Rbitnet release"]
    async fn live_release() {
        let dir = tempfile::tempdir().unwrap();
        let cli = install(destination(dir.path())).await.unwrap();
        assert_eq!(executable(dir.path()), Some(cli));
        let addr = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let base = format!("http://{addr}");
        start(dir.path(), &base, None).await.unwrap();
        start(dir.path(), &base, None).await.unwrap();
        shutdown().await;
        assert!(SERVER.lock().await.is_none());
        assert!(std::net::TcpStream::connect(addr).is_err());
        enable_startup();
    }
}
