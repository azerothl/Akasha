//! Native update commands. The webview never supplies a path, URL or process ID.
use super::{daemon_base_url, default_daemon_port, get_update_status, http_client};
use crate::updates::{cache_dir, Preferences};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) fn installation(runtime: &Value) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let directory = exe
        .parent()
        .ok_or("Missing application directory")?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let daemon = Path::new(
        runtime["install_dir"]
            .as_str()
            .ok_or("Missing daemon directory")?,
    )
    .canonicalize()
    .map_err(|e| e.to_string())?;
    if directory != daemon
        || runtime["desktop"] != true
        || !cfg!(windows)
        || !exe
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("akasha-ui.exe"))
        || !directory.join("scripts/update.ps1").is_file()
    {
        return Err(
            "Use the full Akasha installation to update the desktop and daemon together.".into(),
        );
    }
    let bytes = fs::read(directory.join("akasha-install.json")).map_err(|e| e.to_string())?;
    let marker: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if marker["schema_version"] != 1
        || marker["target"] != runtime["target"]
        || marker["version"] != runtime["installed_version"]
    {
        return Err("The installed package does not match the running daemon".into());
    }
    cache_dir(&directory).map_err(|e| e.to_string())?;
    Ok(directory)
}

fn write_json(cache: &Path, name: &str, value: &Value) -> std::io::Result<()> {
    fs::create_dir_all(cache)?;
    let mut tmp = tempfile::NamedTempFile::new_in(cache)?;
    serde_json::to_writer(&mut tmp, value)?;
    tmp.as_file().sync_all()?;
    tmp.persist(cache.join(name))?;
    Ok(())
}

// The first successful IPC exchange after React mounts proves that this exact
// executable loaded its webview and can talk to the restarted daemon.
pub fn acknowledge(runtime: &Value) {
    if runtime["desktop"] != true || runtime["state"] != "applying" {
        return;
    }
    if let Ok(directory) = installation(runtime) {
        let cache = directory.join(".akasha-update");
        if cache.join("transaction.json").exists() {
            let _ = write_json(
                &cache,
                "client-ready.json",
                &json!({
                    "pid":std::process::id(), "version":env!("CARGO_PKG_VERSION")
                }),
            );
        }
    }
}

#[tauri::command]
pub async fn set_update_preferences(
    mut preferences: Preferences,
    port: Option<u16>,
) -> Result<Preferences, String> {
    let status = get_update_status(port).await?;
    let runtime = &status["runtime_update"];
    let previous = if runtime["supported"] == true {
        let directory = installation(runtime)?;
        if matches!(runtime["state"].as_str(), Some("downloading" | "applying"))
            || runtime["recovery_required"] == true
        {
            return Err("Please finish the current update first".into());
        }
        let cache = cache_dir(&directory).map_err(|e| e.to_string())?;
        if preferences.auto_check && std::env::var("AKASHA_AUTO_UPDATE").as_deref() == Ok("0") {
            return Err("AKASHA_AUTO_UPDATE=0".into());
        }
        preferences.auto_download &= preferences.auto_check;
        preferences.auto_install &= preferences.auto_download;
        let previous = Preferences::read(&cache);
        write_json(&cache, "preferences.json", &json!(preferences)).map_err(|e| e.to_string())?;
        previous
    } else {
        // The portable daemon may use a different profile from a separately
        // launched client. Neither the webview nor the server chooses a local path.
        let previous = serde_json::from_value::<Preferences>(runtime["preferences"].clone())
            .map_err(|_| "Portable update settings are unavailable")?;
        let base = daemon_base_url(port.unwrap_or_else(default_daemon_port));
        preferences = http_client()
            .post(format!("{base}/api/update/preferences"))
            .json(&json!({"auto_check": preferences.auto_check}))
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        previous
    };
    if preferences.auto_check
        && (!previous.auto_check
            || previous.channel != preferences.channel
            || (preferences.auto_download && !previous.auto_download))
    {
        let download = preferences.auto_download;
        tauri::async_runtime::spawn(async move {
            let _ = check_runtime_update(port, download).await;
        });
    }
    Ok(preferences)
}

fn authorized(runtime: &Value, preferences: &Preferences, version: &str, automatic: bool) -> bool {
    !version.is_empty()
        && runtime["state"] == "ready"
        && runtime["remote_version"] == version
        && runtime["channel"] == json!(preferences.channel)
        && (!automatic
            || (preferences.auto_check
                && preferences.auto_download
                && preferences.auto_install
                && runtime["recovery_required"] != true
                && runtime["error"].as_str().unwrap_or("").is_empty()))
}

async fn run_helper(
    runtime: &Value,
    port: u16,
    mode: &str,
    version: Option<&str>,
) -> Result<String, String> {
    let root = installation(runtime)?;
    let health: Value = http_client()
        .get(format!("{}/api/status", daemon_base_url(port)))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    if health["service"] != "akasha-daemon"
        || (health["version"] != runtime["installed_version"]
            && runtime["recovery_required"] != true)
    {
        return Err("The running daemon does not match this installation".into());
    }
    let data = Path::new(health["data_dir"].as_str().ok_or("Missing profile path")?);
    if !data.is_absolute() {
        return Err("Invalid profile directory".into());
    }
    let mut command = tokio::process::Command::new("powershell.exe");
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    command
        .current_dir(&root)
        .env("AKASHA_PORT", port.to_string())
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(root.join("scripts/update.ps1"))
        .args(["-Mode", mode, "-InstallDir"])
        .arg(&root)
        .arg("-DataDir")
        .arg(data);
    if let Ok(base) = std::env::var("AKASHA_APP_BASE_URL") {
        command.arg("-ApiBase").arg(base);
    }
    if let Some(version) = version {
        command
            .args([
                "-ConfirmInstall",
                "-RestartDesktop",
                "-ExpectedVersion",
                version,
                "-WaitForPid",
            ])
            .arg(std::process::id().to_string());
    }
    let output = command.output().await.map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[tauri::command]
pub async fn check_runtime_update(port: Option<u16>, download: bool) -> Result<String, String> {
    let port = port.unwrap_or_else(default_daemon_port);
    let status = get_update_status(Some(port)).await?;
    let runtime = &status["runtime_update"];
    if runtime["supported"] != true {
        http_client()
            .post(format!("{}/api/update/check", daemon_base_url(port)))
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?;
        return Ok(String::new());
    }
    run_helper(
        runtime,
        port,
        if download { "Prepare" } else { "Check" },
        None,
    )
    .await
}

#[tauri::command]
pub async fn install_runtime_update(
    app: tauri::AppHandle,
    confirmed: bool,
    automatic: bool,
    version: String,
    port: Option<u16>,
) -> Result<String, String> {
    if !confirmed {
        return Err("Update installation requires confirmation".into());
    }
    let port = port.unwrap_or_else(default_daemon_port);
    let status = get_update_status(Some(port)).await?;
    let runtime = &status["runtime_update"];
    let root = installation(runtime)?;
    let preferences = Preferences::read(&root.join(".akasha-update"));
    if !authorized(runtime, &preferences, &version, automatic) {
        return Err("Update changed or was not authorized. Check again.".into());
    }
    let message = run_helper(runtime, port, "Install", Some(&version)).await?;
    if !message
        .lines()
        .any(|line| line.starts_with("Update scheduled."))
    {
        return Err("Update not scheduled. Check again.".into());
    }
    app.exit(0);
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn portable_preferences_send_only_the_checkbox_to_the_connected_daemon() {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let saved = Preferences {
            auto_check: false,
            auto_download: false,
            ..Preferences::default()
        };
        let responses = [
            (
                "GET /api/update/status",
                json!({"runtime_update":{
                    "supported": false, "preferences": Preferences::default()
                }}),
            ),
            ("POST /api/update/preferences", json!(saved)),
        ];
        let server = tokio::spawn(async move {
            for (method_path, response) in responses {
                let (socket, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(socket);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert_ne!(stream.read_line(&mut headers).await.unwrap(), 0);
                }
                assert!(headers.starts_with(method_path));
                if method_path.starts_with("POST") {
                    let length: usize = headers
                        .lines()
                        .filter_map(|line| line.split_once(':'))
                        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                        .unwrap()
                        .1
                        .trim()
                        .parse()
                        .unwrap();
                    let mut body = vec![0; length];
                    stream.read_exact(&mut body).await.unwrap();
                    assert_eq!(
                        serde_json::from_slice::<Value>(&body).unwrap(),
                        json!({"auto_check":false})
                    );
                }
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}",
                    response.to_string().len()
                );
                stream.get_mut().write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let input = Preferences {
            auto_check: false,
            auto_download: true,
            auto_install: true,
            channel: crate::updates::Channel::Preview,
        };
        assert_eq!(
            set_update_preferences(input, Some(port)).await.unwrap(),
            saved
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn consent_is_bound_to_the_prepared_release() {
        let mut status = json!({"state":"ready","remote_version":"1.0.1","channel":"stable"});
        let mut prefs = Preferences::default();
        assert!(!authorized(&status, &prefs, "1.0.1", true));
        assert!(authorized(&status, &prefs, "1.0.1", false));
        prefs.auto_install = true;
        assert!(authorized(&status, &prefs, "1.0.1", true));
        assert!(!authorized(&status, &prefs, "1.0.2", false));
        status["recovery_required"] = json!(true);
        assert!(!authorized(&status, &prefs, "1.0.1", true));
        status["channel"] = json!("preview");
        assert!(!authorized(&status, &prefs, "1.0.1", false));
    }
}
