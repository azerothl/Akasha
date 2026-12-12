//! Native-only bridge. Paths come from a controlled build, never MCP or web content.
use serde_json::{json, Value};
use std::path::Path;
use tokio::io::AsyncWriteExt;

#[tauri::command]
pub async fn brain_review(window: tauri::Window, request: Value) -> Result<Value, String> {
    if window.label() != "main" || !cfg!(windows) {
        return Ok(json!({"status":"unavailable"}));
    }
    let (Some(python), Some(signer)) = (
        option_env!("AKASHA_BRAIN_REVIEW_PYTHON"),
        option_env!("AKASHA_BRAIN_REVIEW_SIGNER"),
    ) else {
        return Ok(json!({"status":"unavailable"}));
    };
    if ![python, signer]
        .iter()
        .all(|p| Path::new(p).is_absolute() && Path::new(p).is_file())
    {
        return Ok(json!({"status":"unavailable"}));
    }
    if !matches!(request["action"].as_str(), Some("status" | "approve")) {
        return Err("Invalid review action".into());
    }
    let bytes = request.to_string().into_bytes();
    if bytes.len() > 32768 {
        return Err("Review metadata too large".into());
    }
    tokio::time::timeout(std::time::Duration::from_secs(110), async {
        let mut command = tokio::process::Command::new(python);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = command
            .args(["-I", "-B", "-c", include_str!("brain_review.py"), signer])
            .current_dir(Path::new(python).parent().ok_or("Missing directory")?)
            .kill_on_drop(true)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|_| "Review unavailable")?;
        let mut input = child.stdin.take().ok_or("Review unavailable")?;
        input
            .write_all(&bytes)
            .await
            .map_err(|_| "Review interrupted")?;
        drop(input);
        let output = child
            .wait_with_output()
            .await
            .map_err(|_| "Review interrupted")?;
        if !output.status.success() || output.stdout.len() > 32768 {
            return Err("Review interrupted".to_string());
        }
        serde_json::from_slice::<Value>(&output.stdout).map_err(|_| "Invalid review result".into())
    })
    .await
    .map_err(|_| "Review timeout")?
}
