//! The daemon never applies an update. Only the local client can authorize a restart.
use akasha_core::updates::{cache_dir, Preferences};
use std::io;
use std::path::{Path, PathBuf};

fn installation() -> Option<PathBuf> {
    if !cfg!(windows) || cfg!(feature = "consumer-beta") {
        return None;
    }
    let directory = std::env::current_exe().ok()?.parent()?.to_owned();
    (directory.join("scripts/update.ps1").is_file()
        && directory.join("akasha-install.json").is_file())
    .then_some(directory)
}

pub(crate) fn portable() -> bool {
    !cfg!(feature = "consumer-beta") && installation().is_none()
}

fn portable_preferences(auto_check: bool) -> Preferences {
    Preferences {
        auto_check,
        auto_download: false,
        ..Preferences::default()
    }
}

pub fn use_site_feed(data_dir: &Path) -> bool {
    portable() && cache_dir(data_dir).is_ok_and(|cache| Preferences::read(&cache).auto_check)
}

/// Only the daemon knows the active profile. Portable clients may toggle
/// discovery, never prepare or authorize installation of a binary.
pub(crate) fn set_portable_check(data_dir: &Path, auto_check: bool) -> io::Result<Preferences> {
    if !portable() || (auto_check && std::env::var("AKASHA_AUTO_UPDATE").as_deref() == Ok("0")) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Automatic checks disabled",
        ));
    }
    let cache = cache_dir(data_dir)?;
    std::fs::create_dir_all(&cache)?;
    let prefs = portable_preferences(auto_check);
    let mut tmp = tempfile::NamedTempFile::new_in(&cache)?;
    serde_json::to_writer(&mut tmp, &prefs)?;
    tmp.as_file().sync_all()?;
    tmp.persist(cache.join("preferences.json"))?;
    Ok(prefs)
}

pub fn status(data_dir: &Path) -> serde_json::Value {
    let Some(directory) = installation() else {
        let preferences = portable_preferences(use_site_feed(data_dir));
        return serde_json::json!({"supported": false,"preferences":preferences});
    };
    let Ok(cache) = cache_dir(&directory) else {
        return serde_json::json!({"supported": false, "error":"Invalid updater cache"});
    };
    let preferences = Preferences::read(&cache);
    let marker: serde_json::Value = match std::fs::read(directory.join("akasha-install.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
    {
        Some(value) => value,
        None => return serde_json::json!({"supported": false}),
    };
    let mut state: serde_json::Value = std::fs::read(cache.join("status.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(|value: &serde_json::Value| value.is_object()
            && (value["channel"] == serde_json::json!(preferences.channel)
                || value["recovery_required"] == true))
        .unwrap_or_else(|| serde_json::json!({"state": if preferences.auto_check {"checking"} else {"disabled"}}));
    state["channel"] = serde_json::json!(preferences.channel);
    state["preferences"] = serde_json::json!(preferences);
    state["desktop"] = serde_json::json!(directory.join("akasha-ui.exe").is_file());
    state["supported"] = serde_json::json!(true);
    state["installed_version"] = marker["version"].clone();
    state["install_dir"] = serde_json::json!(directory);
    state["target"] = marker["target"].clone();
    state
}

pub async fn prepare(data_dir: &Path) {
    #[cfg(windows)]
    {
        let Some(directory) = installation() else {
            return;
        };
        let script = directory.join("scripts/update.ps1");
        let Ok(cache) = cache_dir(&directory) else {
            return;
        };
        let preferences = Preferences::read(&cache);
        if !preferences.auto_check && !cache.join("transaction.json").exists() {
            return;
        }
        let mode = if preferences.auto_download {
            "Prepare"
        } else {
            "Check"
        };
        let mut command = tokio::process::Command::new("powershell.exe");
        command.creation_flags(0x08000000);
        command
            .args([
                "-NoLogo",
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(script)
            .args(["-Mode", mode, "-InstallDir"])
            .arg(&directory)
            .arg("-DataDir")
            .arg(data_dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Ok(base) = std::env::var("AKASHA_APP_BASE_URL") {
            command.arg("-ApiBase").arg(base);
        }
        match command.status().await {
            Ok(result) if result.success() => {}
            result => tracing::warn!(
                ?result,
                "Runtime update preparation failed; existing installation retained"
            ),
        }
    }
    #[cfg(not(windows))]
    let _ = data_dir;
}
