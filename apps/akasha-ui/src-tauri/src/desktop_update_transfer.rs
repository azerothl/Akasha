use crate::desktop_update_core::{
    check_release, Channel, CheckedRelease, Offer, PackageVerifier, Release,
};
use semver::Version;
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const API: &str = "https://api.github.com/repos/azerothl/Akasha_app/releases";
const MAX_METADATA: usize = 2 * 1024 * 1024;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    downloaded: u64,
    total: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Download {
    directory: PathBuf,
    filename: String,
}

fn describe(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn permitted_archive_host(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
}

fn client(archive: bool) -> Result<reqwest::Client, String> {
    let redirects = if archive {
        reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 5 && permitted_archive_host(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("Unexpected Desktop package redirect")
            }
        })
    } else {
        reqwest::redirect::Policy::none()
    };
    reqwest::Client::builder()
        .user_agent(concat!("Akasha-Desktop-Update/", env!("CARGO_PKG_VERSION")))
        .redirect(redirects)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(if archive { 60 * 60 } else { 45 }))
        .build()
        .map_err(describe)
}

pub async fn inspect_release(
    current: &Version,
    package: Option<&'static str>,
) -> Result<Option<CheckedRelease>, String> {
    let channel = Channel::from_version(current);
    let endpoint = match channel {
        Channel::Stable => format!("{API}/latest"),
        Channel::Preview => format!("{API}?per_page=20"),
    };
    let mut response = client(false)?
        .get(endpoint)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| "Could not reach the Akasha release catalogue")?;
    if !response.status().is_success() {
        return Err(format!(
            "Akasha release catalogue returned HTTP {}",
            response.status().as_u16()
        ));
    }
    let mut metadata = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Could not read the Akasha release catalogue")?
    {
        if chunk.len() > MAX_METADATA - metadata.len() {
            return Err("The Akasha release catalogue was too large".into());
        }
        metadata.extend_from_slice(&chunk);
    }
    let releases: Vec<Release> = match channel {
        Channel::Stable => vec![serde_json::from_slice(&metadata).map_err(describe)?],
        Channel::Preview => serde_json::from_slice(&metadata).map_err(describe)?,
    };
    check_release(current, package, &releases).map_err(describe)
}

async fn verified_cache(root: &Path) -> Result<PathBuf, String> {
    tokio::fs::create_dir_all(root).await.map_err(describe)?;
    let root = tokio::fs::canonicalize(root).await.map_err(describe)?;
    let directory = root.join("verified-desktop-updates");
    match tokio::fs::create_dir(&directory).await {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(describe(error)),
    }
    let metadata = tokio::fs::symlink_metadata(&directory)
        .await
        .map_err(describe)?;
    if !metadata.is_dir() || has_redirect(&metadata) {
        return Err("The Desktop update cache is not a regular directory".into());
    }
    Ok(directory)
}

fn has_redirect(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

#[cfg(unix)]
fn available_bytes(path: &Path) -> std::io::Result<u64> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let path = CString::new(path.as_os_str().as_bytes())
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // The path is NUL-terminated and the output points to initialized, writable storage.
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    #[allow(clippy::unnecessary_cast)]
    Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

#[cfg(not(unix))]
fn available_bytes(_: &Path) -> std::io::Result<u64> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

#[derive(Debug, PartialEq, Eq)]
enum CachedArchive {
    Missing,
    Verified,
    Invalid,
}

async fn inspect_cached_archive(path: &Path, offer: &Offer) -> Result<CachedArchive, String> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(metadata)
            if metadata.is_file() && !has_redirect(&metadata) && metadata.len() == offer.size =>
        {
            let mut file = tokio::fs::File::open(path).await.map_err(describe)?;
            let mut buffer = vec![0_u8; 64 * 1024];
            let mut verifier = PackageVerifier::new(offer);
            loop {
                let read = file.read(&mut buffer).await.map_err(describe)?;
                if read == 0 {
                    break;
                }
                if verifier.add(&buffer[..read]).is_err() {
                    return Ok(CachedArchive::Invalid);
                }
            }
            Ok(if verifier.finish().is_ok() {
                CachedArchive::Verified
            } else {
                CachedArchive::Invalid
            })
        }
        Ok(_) => Ok(CachedArchive::Invalid),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(CachedArchive::Missing),
        Err(error) => Err(describe(error)),
    }
}

async fn select_cache_slot(
    directory: &Path,
    offer: &Offer,
) -> Result<(PathBuf, String, bool), String> {
    let identity = format!("v{}-{}", offer.version, &offer.digest[..12]);
    let mut vacant = None;
    for attempt in 0..16 {
        let filename = if attempt == 0 {
            format!("{identity}-{}", offer.package)
        } else {
            format!("{identity}-retry{attempt}-{}", offer.package)
        };
        let path = directory.join(&filename);
        match inspect_cached_archive(&path, offer).await? {
            CachedArchive::Verified => return Ok((path, filename, true)),
            CachedArchive::Invalid => {}
            CachedArchive::Missing if vacant.is_none() => vacant = Some((path, filename, false)),
            CachedArchive::Missing => {}
        }
    }
    // Never delete or overwrite a damaged cache entry. Try a fresh name even if all the
    // normal retry slots are occupied; content is verified before it is exposed.
    if let Some(slot) = vacant {
        return Ok(slot);
    }
    let filename = format!(
        "{identity}-{}-{}",
        uuid::Uuid::new_v4().simple(),
        offer.package
    );
    Ok((directory.join(&filename), filename, false))
}

fn require_download_space(available: u64, required: u64) -> Result<(), String> {
    if available < required {
        return Err(format!("Not enough free space on the download volume: {required} bytes required, {available} available"));
    }
    Ok(())
}

pub async fn ensure_archive(
    root: &Path,
    offer: &Offer,
    progress: impl Fn(Progress),
) -> Result<Download, String> {
    let directory = verified_cache(root).await?;
    let (path, filename, verified) = select_cache_slot(&directory, offer).await?;
    if !verified {
        let available = available_bytes(&directory).map_err(describe)?;
        require_download_space(available, offer.size)?;
        let response = client(true)?
            .get(&offer.archive_url)
            .send()
            .await
            .map_err(|_| "Could not download the Desktop update from GitHub")?;
        if response.status() != reqwest::StatusCode::OK || !permitted_archive_host(response.url()) {
            return Err(format!(
                "Unexpected Desktop package response (HTTP {})",
                response.status().as_u16()
            ));
        }
        stage_archive(response, &directory, &path, offer, &progress).await?;
    }
    progress(Progress {
        downloaded: offer.size,
        total: offer.size,
    });
    Ok(Download {
        directory,
        filename,
    })
}

async fn stage_archive(
    mut response: reqwest::Response,
    directory: &Path,
    path: &Path,
    offer: &Offer,
    progress: impl Fn(Progress),
) -> Result<(), String> {
    if response
        .content_length()
        .is_some_and(|length| length != offer.size)
    {
        return Err("The server advertised a different package size".into());
    }
    // Keep the part beside the final archive so publication is an atomic rename/link.
    // On interruption the RAII path is removed; an existing archive is never overwritten.
    let (file, part) = tempfile::Builder::new()
        .prefix(".akasha-download-")
        .tempfile_in(directory)
        .map_err(describe)?
        .into_parts();
    let mut file = tokio::fs::File::from_std(file);
    let mut verifier = PackageVerifier::new(offer);
    let mut last_update = Instant::now();
    progress(Progress {
        downloaded: 0,
        total: offer.size,
    });
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "The Desktop update download was interrupted")?
    {
        let count = verifier.add(&chunk)?;
        file.write_all(&chunk).await.map_err(describe)?;
        if count < offer.size && last_update.elapsed() >= Duration::from_millis(250) {
            progress(Progress {
                downloaded: count,
                total: offer.size,
            });
            last_update = Instant::now();
        }
    }
    verifier.finish()?;
    file.sync_all().await.map_err(describe)?;
    // Close before handing the name to persist_noclobber (important on Windows).
    drop(file);
    match part.persist_noclobber(path) {
        Ok(()) => {}
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            if inspect_cached_archive(path, offer).await? != CachedArchive::Verified {
                return Err("The Desktop update cache changed during download".into());
            }
        }
        Err(error) => return Err(describe(error.error)),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restricts_download_redirects() {
        for url in [
            "https://github.com/azerothl/Akasha_app/releases/download/v1.0.0/file.zip",
            "https://release-assets.githubusercontent.com/file.zip",
            "https://objects.githubusercontent.com/file.zip",
        ] {
            assert!(permitted_archive_host(&url.parse().unwrap()), "{url}");
        }
        for url in [
            "https://objects.githubusercontent.com.evil.example/file.zip",
            "http://objects.githubusercontent.com/file.zip",
            "https://objects.githubusercontent.com:8443/file.zip",
            "https://x@objects.githubusercontent.com/file.zip",
        ] {
            assert!(!permitted_archive_host(&url.parse().unwrap()), "{url}");
        }
    }

    #[tokio::test]
    async fn puts_download_cache_beside_temporary_files_without_touching_other_data() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("profile.db");
        std::fs::write(&profile, b"saved data").unwrap();
        let cache = verified_cache(&root.path().join("cache")).await.unwrap();
        assert_eq!(cache.file_name().unwrap(), "verified-desktop-updates");
        #[cfg(unix)]
        assert!(available_bytes(&cache).unwrap() > 0);
        let mut fixture = tempfile::Builder::new()
            .prefix(".akasha-download-")
            .tempfile_in(&cache)
            .unwrap();
        std::io::Write::write_all(&mut fixture, b"unpublished test").unwrap();
        let part = fixture.path().to_owned();
        drop(fixture);
        assert!(!part.exists());
        assert_eq!(std::fs::read(&profile).unwrap(), b"saved data");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn refuses_redirected_cache_and_archive() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(other.path(), root.path().join("verified-desktop-updates"))
            .unwrap();
        assert!(verified_cache(root.path()).await.is_err());
        let target = other.path().join("target");
        std::fs::write(&target, b"abc").unwrap();
        let link = other.path().join("archive");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let offer = Offer {
            version: "0.13.2".into(),
            package: "archive.zip",
            channel: "stable",
            size: 3,
            digest: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
            release_url: String::new(),
            archive_url: String::new(),
        };
        assert_eq!(
            inspect_cached_archive(&link, &offer).await.unwrap(),
            CachedArchive::Invalid
        );
    }

    #[test]
    fn preflight_uses_actual_package_bytes() {
        assert!(require_download_space(630_850_319, 630_850_319).is_ok());
        assert!(require_download_space(630_850_318, 630_850_319).is_err());
    }

    async fn synthetic_response(body: &'static [u8]) -> reqwest::Response {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            use tokio::io::AsyncBufReadExt;
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut reader = tokio::io::BufReader::new(&mut stream);
            let mut line = Vec::new();
            while reader.read_until(b'\n', &mut line).await.unwrap() > 0 && line != b"\r\n" {
                line.clear();
            }
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            stream.write_all(body).await.unwrap();
            stream.shutdown().await.unwrap();
        });
        reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn publishes_only_a_complete_verified_transfer_and_ignores_stale_parts() {
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("archive.zip");
        let offer = Offer {
            version: "0.13.2".into(),
            package: "archive.zip",
            channel: "stable",
            size: 3,
            digest: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
            release_url: String::new(),
            archive_url: String::new(),
        };
        let stale = root.path().join(".akasha-download-stale");
        std::fs::write(&stale, b"preserve").unwrap();
        for response in [
            b"2\r\nab\r\n".as_slice(),            // connection interrupted mid-transfer
            b"2\r\nab\r\n0\r\n\r\n".as_slice(),   // complete HTTP response, incomplete archive
            b"4\r\nabcd\r\n0\r\n\r\n".as_slice(), // size overflow
            b"3\r\nabd\r\n0\r\n\r\n".as_slice(),  // same size, invalid content
        ] {
            let response = synthetic_response(response).await;
            assert!(
                stage_archive(response, root.path(), &destination, &offer, |_| {})
                    .await
                    .is_err()
            );
            assert!(!destination.exists());
            let entries: Vec<_> = std::fs::read_dir(root.path()).unwrap().collect();
            assert_eq!(entries.len(), 1);
            assert_eq!(std::fs::read(&stale).unwrap(), b"preserve");
        }
        let response = synthetic_response(b"1\r\na\r\n2\r\nbc\r\n0\r\n\r\n").await;
        stage_archive(response, root.path(), &destination, &offer, |_| {})
            .await
            .unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), b"abc");
        assert_eq!(
            inspect_cached_archive(&destination, &offer).await.unwrap(),
            CachedArchive::Verified
        );

        // An existing archive is revalidated; invalid cached data is never accepted or overwritten.
        std::fs::write(&destination, b"bad").unwrap();
        assert_eq!(
            inspect_cached_archive(&destination, &offer).await.unwrap(),
            CachedArchive::Invalid
        );
        let response = synthetic_response(b"3\r\nabc\r\n0\r\n\r\n").await;
        assert!(
            stage_archive(response, root.path(), &destination, &offer, |_| {})
                .await
                .is_err()
        );
        assert_eq!(std::fs::read(&destination).unwrap(), b"bad");
    }

    #[tokio::test]
    async fn damaged_cache_uses_a_fresh_slot_without_deleting_old_entries() {
        let root = tempfile::tempdir().unwrap();
        let offer = Offer {
            version: "0.13.2".into(),
            package: "archive.zip",
            channel: "stable",
            size: 3,
            digest: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
            release_url: String::new(),
            archive_url: String::new(),
        };
        let (original, _, cached) = select_cache_slot(root.path(), &offer).await.unwrap();
        assert!(!cached);
        std::fs::write(&original, b"wrong").unwrap();
        let (retry_path, retry_name, cached) =
            select_cache_slot(root.path(), &offer).await.unwrap();
        assert!(!cached);
        assert!(retry_name.contains("-retry1-"));
        assert_ne!(original, retry_path);
        let response = synthetic_response(b"3\r\nabc\r\n0\r\n\r\n").await;
        stage_archive(response, root.path(), &retry_path, &offer, |_| {})
            .await
            .unwrap();
        assert_eq!(std::fs::read(&original).unwrap(), b"wrong");
        assert_eq!(
            select_cache_slot(root.path(), &offer).await.unwrap(),
            (retry_path, retry_name, true)
        );
    }
}
