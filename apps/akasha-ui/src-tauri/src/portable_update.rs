//! Portable archives never enter the Windows installer or execute downloaded code.
use crate::desktop_update_core::{package_for, CheckedRelease};
use crate::desktop_update_transfer::{self, Download, Progress};
use semver::Version;
use tauri::{ipc::Channel, AppHandle, Manager, Runtime};

pub fn package(status: &serde_json::Value) -> Option<&'static str> {
    if status["runtime_update"]["supported"] != false {
        return None;
    }
    package_for(std::env::consts::OS, std::env::consts::ARCH)
}

async fn inspect(port: Option<u16>, automatic: bool) -> Result<Option<CheckedRelease>, String> {
    let status = crate::get_update_status(port).await?;
    let package = package(&status).ok_or("Portable updates unavailable")?;
    if automatic
        && (status["portable_automatic"] != true
            || status["runtime_update"]["preferences"]["auto_check"] != true)
    {
        return Err("Automatic checks disabled".into());
    }
    let current = Version::parse(env!("CARGO_PKG_VERSION")).map_err(|e| e.to_string())?;
    desktop_update_transfer::inspect_release(&current, Some(package)).await
}

#[tauri::command]
pub async fn check_portable_release(
    port: Option<u16>,
    automatic: bool,
) -> Result<Option<CheckedRelease>, String> {
    inspect(port, automatic).await
}

#[tauri::command]
pub async fn download_portable_update<R: Runtime>(
    app: AppHandle<R>,
    port: Option<u16>,
    version: String,
    fingerprint: String,
    automatic: bool,
    on_progress: Channel<Progress>,
) -> Result<Download, String> {
    static TRANSFER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = TRANSFER
        .try_lock()
        .map_err(|_| "A download is already running")?;
    // Re-fetch the catalogue. Both the package and its expected checksum come
    // from the native lookup. Selection changes require fresh consent.
    let offer = match inspect(port, automatic).await? {
        Some(CheckedRelease::Download(offer))
            if offer.matches_selection(&version, &fingerprint) =>
        {
            offer
        }
        _ => return Err("The release changed. Check for updates again.".into()),
    };
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|error| error.to_string())?;
    desktop_update_transfer::ensure_archive(&cache, &offer, move |progress| {
        let _ = on_progress.send(progress);
    })
    .await
}
