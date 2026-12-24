use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

// The Desktop archive includes the runtime and GUI. It is not a component update
// for the Windows CLI/daemon (which has its own update state and installer).
pub const RELEASE_REPO_URL: &str = "https://github.com/azerothl/Akasha_app";
const MAX_ARCHIVE_BYTES: u64 = 8 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Stable,
    Preview,
}

impl Channel {
    pub fn from_version(version: &Version) -> Self {
        if version.pre.is_empty() { Self::Stable } else { Self::Preview }
    }
}

#[derive(Deserialize)]
pub struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub version: String,
    pub package: &'static str,
    pub channel: &'static str,
    pub size: u64,
    pub release_url: String,
    #[serde(skip)]
    pub(crate) digest: String,
    #[serde(skip)]
    pub(crate) archive_url: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseNotice {
    version: String,
    channel: &'static str,
    release_url: String,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CheckedRelease {
    Download(Offer),
    Notice(ReleaseNotice),
}

pub fn package_for(os: &str, arch: &str, windows_target: Option<&str>) -> Result<&'static str, &'static str> {
    match (os, arch, windows_target) {
        ("windows", "x86_64", Some("windows-x86_64")) => Ok("akasha-full-windows-x86_64.zip"),
        ("windows", "x86_64", Some("windows-x86_64-cuda")) => Ok("akasha-full-windows-x86_64-cuda.zip"),
        ("windows", "x86_64", _) => Err("Akasha could not verify the installed Windows CPU/CUDA package"),
        ("linux", "x86_64", _) => Ok("akasha-full-linux-x86_64.zip"),
        ("macos", "x86_64", _) => Ok("akasha-full-macos-x86_64.zip"),
        ("macos", "aarch64", _) => Ok("akasha-full-macos-aarch64.zip"),
        _ => Err("No Akasha Desktop update package for this platform"),
    }
}

fn candidate<'a>(current: &Version, releases: &'a [Release]) -> Option<(Version, &'a Release)> {
    let channel = Channel::from_version(current);
    releases
        .iter()
        .filter(|release| !release.draft && release.prerelease == (channel == Channel::Preview))
        .filter_map(|release| {
            let tag = release.tag_name.strip_prefix('v')?;
            let version = Version::parse(tag).ok()?;
            // Only canonical release path segments; build metadata is not used by packaging.
            (version.to_string() == tag && version.build.is_empty()
                && Channel::from_version(&version) == channel
                && version.cmp_precedence(current).is_gt())
            .then_some((version, release))
        })
        .max_by(|(a, _), (b, _)| a.cmp_precedence(b))
}

fn channel_name(version: &Version) -> &'static str {
    match Channel::from_version(version) {
        Channel::Stable => "stable",
        Channel::Preview => "preview",
    }
}

pub fn check_release(
    current: &Version,
    package: Option<&'static str>,
    releases: &[Release],
) -> Result<Option<CheckedRelease>, &'static str> {
    if let Some(package) = package {
        select_offer(current, package, releases).map(|offer| offer.map(CheckedRelease::Download))
    } else {
        Ok(candidate(current, releases).map(|(version, release)| CheckedRelease::Notice(ReleaseNotice {
            version: version.to_string(),
            channel: channel_name(&version),
            release_url: format!("{RELEASE_REPO_URL}/releases/tag/{}", release.tag_name),
        })))
    }
}

pub fn select_offer(
    current: &Version,
    package: &'static str,
    releases: &[Release],
) -> Result<Option<Offer>, &'static str> {
    let Some((version, release)) = candidate(current, releases) else { return Ok(None); };
    let mut matching_assets = release.assets.iter().filter(|asset| asset.name == package);
    let asset = matching_assets.next().ok_or("The new release does not provide the matching Desktop package")?;
    if matching_assets.next().is_some() || !(1..=MAX_ARCHIVE_BYTES).contains(&asset.size) {
        return Err("Invalid Desktop package metadata");
    }
    let digest = asset.digest.as_deref().and_then(|value| value.strip_prefix("sha256:"))
        .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or("The Desktop package does not have a published SHA-256 digest")?;
    let release_url = format!("{RELEASE_REPO_URL}/releases/tag/{}", release.tag_name);
    let archive_url = format!("{RELEASE_REPO_URL}/releases/download/{}/{package}", release.tag_name);
    if asset.browser_download_url != archive_url {
        return Err("The Desktop package is not hosted at the expected release URL");
    }
    Ok(Some(Offer {
        version: version.to_string(),
        package,
        channel: channel_name(&version),
        size: asset.size,
        digest: digest.to_ascii_lowercase(),
        release_url,
        archive_url,
    }))
}

pub(crate) struct PackageVerifier<'a> {
    offer: &'a Offer,
    count: u64,
    hash: Sha256,
}

impl<'a> PackageVerifier<'a> {
    pub fn new(offer: &'a Offer) -> Self { Self { offer, count: 0, hash: Sha256::new() } }

    pub fn add(&mut self, bytes: &[u8]) -> Result<u64, &'static str> {
        self.count = self.count.checked_add(bytes.len() as u64)
            .filter(|size| *size <= self.offer.size)
            .ok_or("The download exceeded the published package size")?;
        self.hash.update(bytes);
        Ok(self.count)
    }

    pub fn finish(self) -> Result<(), &'static str> {
        if self.count != self.offer.size {
            return Err("The downloaded package is incomplete");
        }
        if format!("{:x}", self.hash.finalize()) != self.offer.digest {
            return Err("The downloaded package does not match the published SHA-256");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CPU: &str = "akasha-full-windows-x86_64.zip";
    const CUDA: &str = "akasha-full-windows-x86_64-cuda.zip";
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn release(version: &str, preview: bool, draft: bool, package: &str) -> Release {
        serde_json::from_value(json!({
            "tag_name": format!("v{version}"),
            "draft": draft,
            "prerelease": preview,
            "assets": [{
                "name": package,
                "size": 3,
                "digest": format!("sha256:{ABC}"),
                "browser_download_url": format!("{RELEASE_REPO_URL}/releases/download/v{version}/{package}")
            }]
        })).unwrap()
    }

    #[test]
    fn selects_only_matching_package_and_never_guesses_cuda() {
        assert_eq!(package_for("windows", "x86_64", Some("windows-x86_64-cuda")), Ok(CUDA));
        assert_eq!(package_for("windows", "x86_64", Some("windows-x86_64")), Ok(CPU));
        assert!(package_for("windows", "x86_64", None).is_err());
        assert!(package_for("windows", "aarch64", Some("windows-x86_64")).is_err());
        assert_eq!(package_for("macos", "aarch64", None), Ok("akasha-full-macos-aarch64.zip"));
        assert_eq!(package_for("macos", "x86_64", None), Ok("akasha-full-macos-x86_64.zip"));
        assert_eq!(package_for("linux", "x86_64", None), Ok("akasha-full-linux-x86_64.zip"));
        assert!(select_offer(&Version::new(0, 13, 1), CUDA, &[release("0.13.2", false, false, CPU)]).is_err());
    }

    #[test]
    fn unknown_edition_announces_only_a_newer_release_on_the_same_channel() {
        let releases = [
            release("0.14.0-beta.1", true, false, CUDA),
            release("0.13.2", false, false, CPU),
        ];
        let notice = check_release(&Version::new(0, 13, 1), None, &releases).unwrap().unwrap();
        let notice = serde_json::to_value(notice).unwrap();
        assert_eq!(notice["kind"], "notice");
        assert_eq!(notice["version"], "0.13.2");
        assert_eq!(notice["channel"], "stable");
        assert_eq!(notice["releaseUrl"], format!("{RELEASE_REPO_URL}/releases/tag/v0.13.2"));
        assert!(notice.get("package").is_none() && notice.get("archiveUrl").is_none());
        assert!(check_release(&Version::new(0, 13, 2), None, &releases).unwrap().is_none());

        let valid = check_release(&Version::new(0, 13, 1), Some(CPU), &releases).unwrap().unwrap();
        let valid = serde_json::to_value(valid).unwrap();
        assert_eq!(valid["kind"], "download");
        assert_eq!(valid["package"], CPU);
        assert!(valid.get("digest").is_none() && valid.get("archiveUrl").is_none());
    }

    #[test]
    fn keeps_channels_separate_and_rejects_drafts_and_downgrades() {
        let releases = [
            release("0.14.0-beta.10", true, false, CPU),
            release("0.14.0-beta.9", true, false, CPU),
            release("0.20.0", false, true, CPU),
            release("0.13.2", false, false, CPU),
            release("0.90.0", true, false, CPU),
        ];
        let stable = select_offer(&Version::new(0, 13, 1), CPU, &releases).unwrap().unwrap();
        assert_eq!((stable.version.as_str(), stable.channel), ("0.13.2", "stable"));
        let preview = select_offer(&Version::parse("0.14.0-beta.2").unwrap(), CPU, &releases).unwrap().unwrap();
        assert_eq!((preview.version.as_str(), preview.channel), ("0.14.0-beta.10", "preview"));
        assert!(select_offer(&Version::new(0, 13, 2), CPU, &releases).unwrap().is_none());
    }

    #[test]
    fn refuses_missing_or_ambiguous_metadata_and_untrusted_urls() {
        let current = Version::new(0, 13, 1);
        let mut no_digest = release("0.13.2", false, false, CPU);
        no_digest.assets[0].digest = None;
        assert!(select_offer(&current, CPU, &[no_digest]).is_err());
        let mut wrong_url = release("0.13.2", false, false, CPU);
        wrong_url.assets[0].browser_download_url = "https://github.example.com/v0.13.2/archive.zip".into();
        assert!(select_offer(&current, CPU, &[wrong_url]).is_err());
        let mut duplicate = release("0.13.2", false, false, CPU);
        let duplicate_asset = serde_json::from_value(json!({
            "name": CPU,
            "size": 3,
            "digest": format!("sha256:{ABC}"),
            "browser_download_url": format!("{RELEASE_REPO_URL}/releases/download/v0.13.2/{CPU}")
        })).unwrap();
        duplicate.assets.push(duplicate_asset);
        assert!(select_offer(&current, CPU, &[duplicate]).is_err());
    }

    #[test]
    fn rejects_truncated_oversized_and_corrupt_downloads() {
        let offer = select_offer(&Version::new(0, 13, 1), CPU, &[release("0.13.2", false, false, CPU)]).unwrap().unwrap();
        let mut complete = PackageVerifier::new(&offer);
        assert_eq!(complete.add(b"a"), Ok(1));
        assert_eq!(complete.add(b"bc"), Ok(3));
        assert_eq!(complete.finish(), Ok(()));
        let mut short = PackageVerifier::new(&offer);
        short.add(b"ab").unwrap();
        assert!(short.finish().is_err());
        let mut long = PackageVerifier::new(&offer);
        assert!(long.add(b"abcd").is_err());
        let mut corrupt = PackageVerifier::new(&offer);
        corrupt.add(b"abd").unwrap();
        assert!(corrupt.finish().is_err());
    }
}
