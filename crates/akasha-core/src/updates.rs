//! Shared by the daemon and the separately built Tauri client.
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Preview,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub auto_check: bool,
    pub auto_download: bool,
    pub auto_install: bool,
    pub channel: Channel,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            auto_check: true,
            auto_download: true,
            auto_install: false,
            channel: Channel::Stable,
        }
    }
}

impl Preferences {
    pub fn read(cache: &Path) -> Self {
        let mut prefs = match fs::read(cache.join("preferences.json")) {
            Ok(bytes) => serde_json::from_slice::<Self>(&bytes).ok(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(Self::default()),
            Err(_) => None,
        }
        .unwrap_or_else(|| Self {
            auto_check: false,
            auto_download: false,
            ..Self::default()
        });
        if std::env::var("AKASHA_AUTO_UPDATE").as_deref() == Ok("0") {
            prefs.auto_check = false;
        }
        prefs.auto_download &= prefs.auto_check;
        prefs.auto_install &= prefs.auto_download;
        prefs
    }
}

pub fn portable_cache() -> io::Result<PathBuf> {
    let root = std::env::var_os("AKASHA_DATA_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::home_dir().map(|p| p.join("akasha")))
        .ok_or_else(|| io::Error::other("Missing settings directory"))?;
    cache_dir(&root)
}

pub fn cache_dir(root: &Path) -> io::Result<PathBuf> {
    let path = root.join(".akasha-update");
    if let Ok(metadata) = fs::symlink_metadata(&path) {
        #[cfg(windows)]
        let link = std::os::windows::fs::MetadataExt::file_attributes(&metadata) & 0x400 != 0;
        #[cfg(not(windows))]
        let link = metadata.is_symlink();
        if !metadata.is_dir() || link {
            return Err(io::Error::other("Invalid update directory"));
        }
    }
    Ok(path)
}

/// Without an integrated updater the public site is used for discovery only.
/// A feed cannot specify a scheme, executable or arbitrary download host.
pub fn release_page(version: &str) -> Option<String> {
    let version = version.strip_prefix('v').unwrap_or(version);
    if version.split('.').count() != 3
        || !version
            .split('.')
            .all(|v| v.parse::<u32>().is_ok() && v.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(format!(
        "https://github.com/azerothl/Akasha_app/releases/tag/v{version}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn install_is_always_opt_in() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!Preferences::read(tmp.path()).auto_install);
        for malformed in [
            r#"{"channel":"foo","auto_install":true}"#,
            r#"{"auto_download":false,"auto_install":true}"#,
            r#"{"auto_check":false,"auto_install":true}"#,
            "{",
        ] {
            fs::write(tmp.path().join("preferences.json"), malformed).unwrap();
            let prefs = Preferences::read(tmp.path());
            assert!(!prefs.auto_download && !prefs.auto_install);
        }
    }
    #[test]
    fn portable_feed_only_supports_stable_releases() {
        assert_eq!(release_page("v1.2.3"), release_page("1.2.3"));
        assert!(release_page("v1.2.3").unwrap().ends_with("/tag/v1.2.3"));
        for value in [
            "1.0",
            "1.2.3-beta.1",
            "3.4.5/#",
            "file:///test",
            "1.2.3.exe",
        ] {
            assert!(release_page(value).is_none());
        }
    }
}
