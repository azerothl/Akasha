//! Host-independent inputs and filesystem/engine adapter for the first Create slice.
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_PNG_BYTES: u64 = 10 * 1024 * 1024;
const MAX_RECORD_BYTES: u64 = 16 * 1024;
const MODEL_ENV: &str = "AKASHA_CREATE_IMAGE_MODEL";
const ENGINE_ENV: &str = "AKASHA_CREATE_IMAGE_ENGINE";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageParams {
    pub prompt: String,
    pub negative_prompt: String,
    pub width: u32,
    pub height: u32,
    pub steps: u32,
    pub seed: Option<u32>,
}

impl ImageParams {
    pub fn validated(mut self, preset: bool) -> Result<Self, String> {
        self.prompt = self.prompt.trim().into();
        self.negative_prompt = self.negative_prompt.trim().into();
        if (!preset && self.prompt.is_empty())
            || self.prompt.len() > 4096
            || self.negative_prompt.len() > 4096
            || self.prompt.contains('\0')
            || self.negative_prompt.contains('\0')
            || ![self.width, self.height]
                .iter()
                .all(|v| (256..=1024).contains(v) && v % 64 == 0)
            || !(1..=50).contains(&self.steps)
            || self.seed.is_some_and(|v| v > i32::MAX as u32)
        {
            return Err("invalid_params".into());
        }
        Ok(self)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageRecord {
    pub id: String,
    pub created_at: u64,
    pub params: ImageParams,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ImagePreset {
    pub name: String,
    pub params: ImageParams,
}

pub struct Engine {
    binary: PathBuf,
    model: PathBuf,
}

fn configured_file(key: &str) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os(key)?);
    if !path.is_absolute() {
        return None;
    }
    let file = std::fs::canonicalize(path).ok()?;
    file.is_file().then_some(file)
}

impl Engine {
    pub fn configured() -> Option<Self> {
        let binary = configured_file(ENGINE_ENV)?;
        #[cfg(windows)]
        if !binary.extension()?.eq_ignore_ascii_case("exe") {
            return None;
        }
        Some(Self {
            binary,
            model: configured_file(MODEL_ENV)?,
        })
    }

    pub async fn generate(
        &self,
        root: &Path,
        params: ImageParams,
        mut cancel: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<ImageRecord, String> {
        std::fs::create_dir_all(root).map_err(|_| "storage_failed")?;
        let temp = tempfile::Builder::new()
            .prefix(".create-")
            .tempdir_in(root)
            .map_err(|_| "storage_failed")?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let image_path = temp.path().join("image.png");
        let mut command = tokio::process::Command::new(&self.binary);
        command
            .current_dir(temp.path())
            .arg("--model")
            .arg(&self.model)
            // sd-cli consumes the next argv token as the value; no shell is used.
            .arg("--prompt")
            .arg(&params.prompt)
            .arg("--negative-prompt")
            .arg(&params.negative_prompt)
            .arg("--width")
            .arg(params.width.to_string())
            .arg("--height")
            .arg(params.height.to_string())
            .arg("--steps")
            .arg(params.steps.to_string())
            .arg("--seed")
            .arg(params.seed.map_or_else(|| "-1".into(), |v| v.to_string()))
            .arg("--output")
            .arg(&image_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .env_clear();
        for name in [
            "PATH",
            "SystemRoot",
            "WINDIR",
            "TMP",
            "TEMP",
            "TMPDIR",
            "LD_LIBRARY_PATH",
            "DYLD_LIBRARY_PATH",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = command.spawn().map_err(|_| "engine_start_failed")?;
        let success = tokio::select! {
            biased;
            _ = &mut cancel => {
                let _ = child.kill().await;
                return Err("cancelled".into());
            }
            result = tokio::time::timeout(Duration::from_secs(900), child.wait()) => {
                match result {
                    Ok(Ok(status)) => status.success(),
                    Ok(Err(_)) => return Err("engine_failed".into()),
                    Err(_) => {
                        let _ = child.kill().await;
                        return Err("engine_timeout".into());
                    }
                }
            }
        };
        if !success {
            return Err("engine_failed".into());
        }
        if cancel.try_recv().is_ok() {
            return Err("cancelled".into());
        }
        let png = read_png(&image_path)?;
        if png[16..20] != params.width.to_be_bytes() || png[20..24] != params.height.to_be_bytes() {
            return Err("invalid_image".into());
        }
        let record = ImageRecord {
            id,
            created_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            params,
        };
        std::fs::write(
            temp.path().join("record.json"),
            serde_json::to_vec(&record).map_err(|_| "storage_failed")?,
        )
        .map_err(|_| "storage_failed")?;
        let destination = root.join(&record.id);
        std::fs::rename(temp.path(), destination).map_err(|_| "storage_failed")?;
        Ok(record)
    }
}

fn read_owned_file(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| "storage_failed")?;
    if !meta.file_type().is_file() || meta.len() > max {
        return Err("storage_failed".into());
    }
    let mut result = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| "storage_failed")?
        .take(max + 1)
        .read_to_end(&mut result)
        .map_err(|_| "storage_failed")?;
    if result.len() as u64 > max {
        return Err("storage_failed".into());
    }
    Ok(result)
}

fn read_png(path: &Path) -> Result<Vec<u8>, String> {
    let png = read_owned_file(path, MAX_PNG_BYTES).map_err(|_| "invalid_image")?;
    let decoder = png::Decoder::new_with_limits(
        std::io::Cursor::new(&png),
        png::Limits {
            bytes: 16 * 1024 * 1024,
        },
    );
    let mut reader = decoder.read_info().map_err(|_| "invalid_image")?;
    let info = reader.info();
    if !(256..=1024).contains(&info.width)
        || !(256..=1024).contains(&info.height)
        || info.animation_control.is_some()
    {
        return Err("invalid_image".into());
    }
    let size = reader
        .output_buffer_size()
        .filter(|v| *v <= 8 * 1024 * 1024)
        .ok_or("invalid_image")?;
    reader
        .next_frame(&mut vec![0; size])
        .map_err(|_| "invalid_image")?;
    Ok(png)
}

fn image_directory(root: &Path, id: &str) -> Result<PathBuf, String> {
    if id.len() != 32
        || !id
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err("invalid_id".into());
    }
    let dir = root.join(id);
    if !std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.file_type().is_dir()) {
        return Err("storage_failed".into());
    }
    Ok(dir)
}

pub fn preview(root: &Path, id: &str) -> Result<Vec<u8>, String> {
    read_png(&image_directory(root, id)?.join("image.png"))
}

pub fn history(root: &Path) -> Vec<ImageRecord> {
    let mut records: Vec<ImageRecord> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let id = entry.file_name().into_string().ok()?;
            let dir = image_directory(root, &id).ok()?;
            let record: ImageRecord = serde_json::from_slice(
                &read_owned_file(&dir.join("record.json"), MAX_RECORD_BYTES).ok()?,
            )
            .ok()?;
            (record.id == id).then_some(record)
        })
        .collect();
    records.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    records.truncate(50);
    records
}

const MAX_PRESET_BYTES: u64 = 256 * 1024;

fn load_presets(root: &Path) -> Result<Vec<ImagePreset>, String> {
    let path = root.join("presets.json");
    match std::fs::symlink_metadata(&path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(_) => Err("storage_failed".into()),
        Ok(_) => serde_json::from_slice(&read_owned_file(&path, MAX_PRESET_BYTES)?)
            .map_err(|_| "storage_failed".into()),
    }
}

pub fn presets(root: &Path) -> Vec<ImagePreset> {
    load_presets(root).unwrap_or_default()
}

pub fn save_preset(root: &Path, name: String, params: ImageParams) -> Result<(), String> {
    let name = name.trim().to_owned();
    if name.is_empty() || name.len() > 96 || name.chars().any(char::is_control) {
        return Err("invalid_preset".into());
    }
    let params = params.validated(true)?;
    let mut list = load_presets(root)?;
    list.retain(|p| p.name != name);
    if list.len() >= 20 {
        return Err("too_many_presets".into());
    }
    list.push(ImagePreset { name, params });
    list.sort_by(|a, b| a.name.cmp(&b.name));
    let bytes = serde_json::to_vec(&list).map_err(|_| "storage_failed")?;
    if bytes.len() as u64 > MAX_PRESET_BYTES {
        return Err("storage_failed".into());
    }
    std::fs::create_dir_all(root).map_err(|_| "storage_failed")?;
    let mut temp = tempfile::NamedTempFile::new_in(root).map_err(|_| "storage_failed")?;
    std::io::Write::write_all(&mut temp, &bytes).map_err(|_| "storage_failed")?;
    temp.as_file().sync_all().map_err(|_| "storage_failed")?;
    temp.persist(root.join("presets.json"))
        .map_err(|_| "storage_failed")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> ImageParams {
        ImageParams {
            prompt: "  une tasse en céramique  ".into(),
            negative_prompt: String::new(),
            width: 512,
            height: 512,
            steps: 3,
            seed: Some(5),
        }
    }

    #[test]
    fn validates_shared_params_and_persists_named_presets() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            params().validated(false).unwrap().prompt,
            "une tasse en céramique"
        );
        let mut bad = params();
        bad.width = 513;
        assert!(bad.validated(false).is_err());
        assert!(preview(root.path(), "../outside").is_err());
        save_preset(root.path(), " Carré ".into(), params()).unwrap();
        let mut updated = params();
        updated.steps = 7;
        save_preset(root.path(), "Carré".into(), updated).unwrap();
        let reopened = presets(root.path());
        assert_eq!(reopened.len(), 1);
        assert_eq!(reopened[0].params.steps, 7);
    }

    #[test]
    fn save_preserves_malformed_or_oversized_preset_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("presets.json");
        for original in [
            b"[{".to_vec(),
            b"{}".to_vec(),
            vec![b' '; MAX_PRESET_BYTES as usize + 1],
        ] {
            std::fs::write(&path, &original).unwrap();
            assert_eq!(
                save_preset(root.path(), "New".into(), params()).unwrap_err(),
                "storage_failed"
            );
            assert_eq!(std::fs::read(&path).unwrap(), original);
        }
    }

    #[test]
    fn save_preserves_readable_file_when_new_library_would_exceed_limit() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("presets.json");
        let mut existing = params();
        existing.prompt = "a".repeat(MAX_PRESET_BYTES as usize - 1024);
        let original = serde_json::to_vec(&[ImagePreset {
            name: "Existing".into(),
            params: existing,
        }])
        .unwrap();
        std::fs::write(&path, &original).unwrap();
        assert_eq!(presets(root.path()).len(), 1);
        let mut new = params();
        new.prompt = "b".repeat(4096);
        assert_eq!(
            save_preset(root.path(), "New".into(), new).unwrap_err(),
            "storage_failed"
        );
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    #[cfg(unix)]
    #[test]
    fn save_does_not_replace_a_dangling_preset_symlink() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("presets.json");
        let target = root.path().join("missing.json");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert_eq!(
            save_preset(root.path(), "New".into(), params()).unwrap_err(),
            "storage_failed"
        );
        assert_eq!(std::fs::read_link(path).unwrap(), target);
        assert!(!target.exists());
    }

    #[cfg(unix)]
    fn fixture_case(root: &Path, script: &str) -> Engine {
        use std::os::unix::fs::PermissionsExt;
        let binary = root.join("engine");
        std::fs::write(&binary, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        Engine {
            binary,
            model: root.join("test model.safetensors"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn subprocess_writes_one_owned_record_and_invalid_output_is_not_history() {
        let root = tempfile::tempdir().unwrap();
        let records = root.path().join("history");
        let png_path = root.path().join("engine-fixture.png");
        let file = std::fs::File::create(&png_path).unwrap();
        let mut writer = png::Encoder::new(file, 512, 512).write_header().unwrap();
        writer.write_image_data(&vec![128; 512 * 512]).unwrap();
        writer.finish().unwrap();
        let engine = fixture_case(
            root.path(),
            r#"
while [ "$#" -gt 0 ]; do
  case "$1" in
    --prompt) [ "$2" = '-une tasse & bol' ] || exit 3 ;;
    --output) output=$2 ;;
  esac
  shift 2
done
cp -- "$(dirname "$0")/engine-fixture.png" "$output"
"#,
        );
        let (_send, receive) = tokio::sync::oneshot::channel();
        let mut input = params();
        input.prompt = "-une tasse & bol".into();
        let result = engine.generate(&records, input, receive).await.unwrap();
        assert_eq!(history(&records)[0].id, result.id);
        assert!(preview(&records, &result.id)
            .unwrap()
            .starts_with(b"\x89PNG"));
        let invalid = fixture_case(root.path(), "exit 0");
        let (_send, receive) = tokio::sync::oneshot::channel();
        assert_eq!(
            invalid
                .generate(&records, params(), receive)
                .await
                .unwrap_err(),
            "invalid_image"
        );
        assert_eq!(history(&records).len(), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancel_kills_the_process_and_leaves_no_history_or_partial_files() {
        let root = tempfile::tempdir().unwrap();
        let engine = fixture_case(root.path(), "printf active > started; exec /bin/sleep 600");
        let records = root.path().join("history");
        let (send, receive) = tokio::sync::oneshot::channel();
        let generation = engine.generate(&records, params(), receive);
        let cancel_after_spawn = async {
            for _ in 0..100 {
                if std::fs::read_dir(&records)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .any(|entry| entry.path().join("started").is_file())
                {
                    send.send(()).unwrap();
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("test engine did not start");
        };
        let (result, _) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(generation, cancel_after_spawn)
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap_err(), "cancelled");
        assert!(history(&records).is_empty());
        assert_eq!(std::fs::read_dir(&records).unwrap().count(), 0);
    }
}
