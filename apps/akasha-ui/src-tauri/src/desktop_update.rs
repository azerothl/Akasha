use crate::desktop_update_core::{package_for, CheckedRelease};
use crate::desktop_update_transfer::{self, Download, Progress};
use semver::Version;
#[cfg(windows)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{ipc::Channel as ProgressChannel, AppHandle, Manager, Runtime};

static DOWNLOADING: AtomicBool = AtomicBool::new(false);

struct DownloadGuard;

impl Drop for DownloadGuard {
    fn drop(&mut self) {
        DOWNLOADING.store(false, Ordering::Release);
    }
}

#[cfg(windows)]
async fn installed_windows_target(port: Option<u16>) -> Result<String, String> {
    let status = crate::get_update_status(port).await?;
    let runtime = &status["runtime_update"];
    let installation = runtime["install_dir"].as_str().map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("The Akasha runtime is not ready or this is not a managed Windows installation")?;
    let marker: serde_json::Value = serde_json::from_slice(
        &tokio::fs::read(installation.join("akasha-install.json")).await.map_err(|error| error.to_string())?,
    ).map_err(|error| error.to_string())?;
    if runtime["supported"] != true
        || marker["schema_version"] != 1
        || marker["target"] != runtime["target"]
        || marker["version"] != runtime["installed_version"]
    {
        return Err("The Windows installation marker does not match the Akasha runtime".into());
    }
    marker["target"].as_str().map(str::to_owned).ok_or("Missing Windows package variant".into())
}

async fn inspect_release(port: Option<u16>) -> Result<Option<CheckedRelease>, String> {
    let current = Version::parse(env!("CARGO_PKG_VERSION")).map_err(|error| error.to_string())?;
    #[cfg(windows)]
    let target = tokio::time::timeout(std::time::Duration::from_secs(2), installed_windows_target(port))
        .await.ok().and_then(Result::ok);
    #[cfg(not(windows))]
    let target: Option<String> = { let _ = port; None };
    let package = package_for(std::env::consts::OS, std::env::consts::ARCH, target.as_deref()).ok();
    desktop_update_transfer::inspect_release(&current, package).await
}

#[tauri::command]
pub async fn check_desktop_release(port: Option<u16>) -> Result<Option<CheckedRelease>, String> {
    inspect_release(port).await
}

#[tauri::command]
pub async fn download_desktop_update<R: Runtime>(
    app: AppHandle<R>,
    port: Option<u16>,
    version: String,
    on_progress: ProgressChannel<Progress>,
) -> Result<Download, String> {
    if DOWNLOADING.swap(true, Ordering::AcqRel) {
        return Err("A Desktop update download is already running".into());
    }
    let _guard = DownloadGuard;
    // Re-fetch trusted metadata. Never accept a URL, digest or destination from the UI.
    let offer = match inspect_release(port).await? {
        Some(CheckedRelease::Download(offer)) if offer.version == version => offer,
        _ => return Err("The offered version or compatible Desktop package has changed. Check for updates again.".into()),
    };
    let cache = app.path().app_cache_dir().map_err(|error| error.to_string())?;
    desktop_update_transfer::ensure_archive(&cache, &offer, move |progress| {
        let _ = on_progress.send(progress);
    }).await
}
