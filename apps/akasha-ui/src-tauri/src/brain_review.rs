//! Native-only approval. No key, receipt payload or signer is exposed to MCP.
use serde_json::{json, Value};

#[tauri::command]
pub async fn brain_review(window: tauri::Window, request: Value) -> Result<Value, String> {
    #[cfg(windows)]
    if window.label() == "main" && option_env!("AKASHA_BRAIN_WINDOWS_HELLO") == Some("1") {
        if let Some(python) = option_env!("AKASHA_BRAIN_REVIEW_PYTHON") {
            return tokio::time::timeout(
                std::time::Duration::from_secs(110),
                native::review(window, request, python),
            )
            .await
            .map_err(|_| "Review timeout")?
            .map_err(String::from);
        }
    }
    let _ = (window, request);
    Ok(json!({"status":"unavailable"}))
}

#[cfg(windows)]
mod native {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ring::{
        digest::{digest, SHA256},
        rand::SystemRandom,
        signature::{Ed25519KeyPair, KeyPair},
    };
    use std::{path::Path, process::Stdio, sync::OnceLock};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use windows::{
        core::{factory, HSTRING},
        Security::Credentials::UI::{
            UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
        },
        Win32::System::WinRT::IUserConsentVerifierInterop,
    };
    use windows_future::IAsyncOperation;

    type Result<T> = std::result::Result<T, &'static str>;
    static KEY: OnceLock<Option<Ed25519KeyPair>> = OnceLock::new();
    static ACTIVE: tokio::sync::Mutex<Option<Value>> = tokio::sync::Mutex::const_new(None);

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    async fn verify(window: &tauri::Window, message: String) -> Result<bool> {
        use windows_future::AsyncStatus;
        let (send, receive) = tokio::sync::oneshot::channel();
        let parent = window.clone();
        window
            .run_on_main_thread(move || {
                let start = || -> Result<IAsyncOperation<UserConsentVerificationResult>> {
                    let verifier = factory::<UserConsentVerifier, IUserConsentVerifierInterop>()
                        .map_err(|_| "No verifier")?;
                    let hwnd = parent.hwnd().map_err(|_| "No parent window")?;
                    // SAFETY: this is the owning thread of the live Tauri window.
                    // The operation interface matches RequestVerificationForWindowAsync.
                    unsafe {
                        verifier.RequestVerificationForWindowAsync(hwnd, &HSTRING::from(message))
                    }
                    .map_err(|_| "Verification unavailable")
                };
                let _ = send.send(start());
            })
            .map_err(|_| "Window unavailable")?;
        let op = receive.await.map_err(|_| "Verification interrupted")??;
        // Don't rely on a completion callback reaching a particular COM
        // apartment. Stop the prompt before the 90-second receipt expires.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(85);
        loop {
            match op.Status().map_err(|_| "Verification interrupted")? {
                AsyncStatus::Started if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                }
                AsyncStatus::Completed => {
                    return Ok(op.GetResults().map_err(|_| "No verification result")?
                        == UserConsentVerificationResult::Verified)
                }
                AsyncStatus::Started => {
                    let _ = op.Cancel();
                    return Err("expired");
                }
                _ => return Ok(false),
            }
        }
    }

    fn now() -> Result<i64> {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .map_err(|_| "Clock unavailable")
    }

    // Never strip or normalize the name of the file being authorized.
    // Reject invisible formatting (including bidi marks), line separators
    // and default-ignorable characters instead of displaying a different path.
    fn safe_prompt_text(text: &str) -> bool {
        static HIDDEN: OnceLock<regex::Regex> = OnceLock::new();
        let hidden = HIDDEN.get_or_init(|| {
            regex::Regex::new(r"[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}]")
                .expect("valid Unicode character classes")
        });
        !text.trim().is_empty() && !hidden.is_match(text)
    }

    fn validate(
        request: &Value,
        c: &Value,
        reviewed: &Value,
        at: i64,
    ) -> Result<(Vec<u8>, String, i64)> {
        let raw = STANDARD
            .decode(c["payload"].as_str().ok_or("Missing payload")?)
            .map_err(|_| "Invalid encoding")?;
        let receipt: Value = serde_json::from_slice(&raw).map_err(|_| "Invalid receipt")?;
        let view = &c["view"];
        let diff = c["diff"].as_str().ok_or("Missing diff")?;
        let hash = hex(digest(&SHA256, diff.as_bytes()).as_ref());
        let expires = receipt["expires_at"].as_i64().ok_or("Missing expiry")?;
        let limit = chrono::DateTime::parse_from_rfc3339(
            view["approval_expires_at"].as_str().ok_or("No deadline")?,
        )
        .map_err(|_| "Invalid deadline")?
        .timestamp();
        let nonce = receipt["nonce"].as_str().ok_or("Missing nonce")?;
        uuid::Uuid::parse_str(nonce).map_err(|_| "Invalid nonce")?;
        let context = &reviewed["context"];
        if request["action"] != "approve"
            || !request["ticket"].is_string()
            || request["ticket"] != reviewed["ticket"]
            || request["view"] != *view
            || reviewed["view"] != *view
            || reviewed["project"] != c["project"]
            || expires <= at
            || expires > (at + 90).min(limit)
            || receipt["user"] != reviewed["user"]
            || [
                "user",
                "scope",
                "proposal_sha256",
                "proposal_id",
                "diff_sha256",
            ]
            .iter()
            .any(|k| context[*k].as_str().is_none_or(str::is_empty) || receipt[*k] != context[*k])
            || receipt.as_object().map(|o| o.len()) != Some(10)
            || receipt["version"] != 1
            || receipt["host"] != "akasha"
            || receipt["decision"] != "approve"
            || receipt["proposal_id"] != request["proposal_id"]
            || receipt["proposal_id"] != view["proposal_id"]
            || receipt["diff_sha256"] != hash
            || view["diff_sha256"] != hash
        {
            return Err("Invalid approval challenge");
        }
        let target = view["file"].as_str().ok_or("Missing file")?;
        let project = c["project"].as_str().ok_or("Missing project")?;
        if !safe_prompt_text(target) || !safe_prompt_text(project) {
            return Err("Invalid prompt text");
        }
        let message = format!("Akasha Brain · Appliquer {target} ?\nSHA-256 {hash}\n{project}");
        Ok((raw, message, expires))
    }

    pub(super) async fn review(
        window: tauri::Window,
        mut request: Value,
        python: &str,
    ) -> Result<Value> {
        let mut active = ACTIVE.try_lock().map_err(|_| "Review in progress")?;
        // Never reconstruct the previous review from webview-supplied data.
        // Consume it even on cancellation, timeout or lost acknowledgement.
        let reviewed = active.take();
        if !matches!(request["action"].as_str(), Some("approve" | "status"))
            || !Path::new(python).is_absolute()
            || !Path::new(python).is_file()
        {
            return Err("Invalid review");
        }
        if UserConsentVerifier::CheckAvailabilityAsync()
            .map_err(|_| "No verifier")?
            .await
            .map_err(|_| "No verifier")?
            != UserConsentVerifierAvailability::Available
        {
            return Ok(json!({"status":"unavailable"}));
        }
        let key = KEY
            .get_or_init(|| {
                let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).ok()?;
                Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).ok()
            })
            .as_ref()
            .ok_or("Key unavailable")?;
        request["public_key"] = Value::String(hex(key.public_key().as_ref()));
        let bytes = format!("{request}\n");
        if bytes.len() > 32768 {
            return Err("Review metadata too large");
        }
        let mut child = tokio::process::Command::new(python)
            .creation_flags(0x08000000)
            .args(["-I", "-B", "-c", include_str!("brain_review.py")])
            .current_dir(Path::new(python).parent().ok_or("Missing directory")?)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Review unavailable")?;
        let mut input = child.stdin.take().ok_or("No input")?;
        let mut output = BufReader::new(
            child
                .stdout
                .take()
                .ok_or("No output")?
                .take(2 * 1024 * 1024),
        )
        .lines();
        input
            .write_all(bytes.as_bytes())
            .await
            .map_err(|_| "Review interrupted")?;
        let mut line = output
            .next_line()
            .await
            .ok()
            .flatten()
            .ok_or("Review interrupted")?;
        let first: Value = serde_json::from_str(&line).map_err(|_| "Invalid review")?;
        if let Some(c) = first.get("challenge") {
            let (raw, message, expires) = validate(
                &request,
                c,
                reviewed.as_ref().ok_or("Refresh required")?,
                now()?,
            )?;
            let signature = match verify(&window, message).await {
                Ok(true) if now()? >= expires => return Ok(json!({"status":"expired"})),
                Ok(true) => Some(STANDARD.encode(key.sign(&raw).as_ref())),
                Ok(false) => None,
                Err("expired") => return Ok(json!({"status":"expired"})),
                Err(_) => return Ok(json!({"status":"unavailable"})),
            };
            let reply = json!({"signature":signature});
            input
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .map_err(|_| "Review interrupted")?;
            line = output
                .next_line()
                .await
                .ok()
                .flatten()
                .ok_or("Missing result")?;
        }
        drop(input);
        if line.len() > 32768
            || !child
                .wait()
                .await
                .map_err(|_| "Review interrupted")?
                .success()
        {
            return Err("Review interrupted");
        }
        let mut result: Value = serde_json::from_str(&line).map_err(|_| "Invalid result")?;
        if !result["status"].is_string() || result.get("challenge").is_some() {
            return Err("Invalid result");
        }
        if request["action"] == "status" && result["status"] == "awaiting_approval" {
            if [
                &result["project"],
                &result["user"],
                &request["view"]["file"],
                &request["view"]["test"],
                &request["view"]["proposal_path"],
            ]
            .iter()
            .any(|field| !field.as_str().is_some_and(safe_prompt_text))
            {
                return Ok(json!({"status":"mismatch"}));
            }
            let mut snapshot = result.clone();
            snapshot["view"] = request["view"].clone();
            *active = Some(snapshot);
            result
                .as_object_mut()
                .ok_or("Invalid result")?
                .remove("context");
        }
        Ok(result)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn prompt_paths_reject_invisible_and_directional_controls() {
            for ch in [
                '\u{061c}', '\u{200b}', '\u{200c}', '\u{200d}', '\u{200e}', '\u{200f}', '\u{202e}',
                '\u{2060}', '\u{2069}', '\u{feff}', '\u{034f}', '\u{fe0f}', '\u{2028}', '\u{2029}',
                '\r', '\n', '\0',
            ] {
                assert!(!safe_prompt_text(&format!("value{ch}.py")));
                assert!(!safe_prompt_text(&format!("C:/pilot{ch}/project")));
            }
            for path in [
                "value.py",
                "C:/Données/Mon projet",
                "ファイル.py",
                "العربية.py",
            ] {
                assert!(safe_prompt_text(path));
            }
        }

        #[test]
        fn signer_checks_native_snapshot_deadlines_and_prompt_text() {
            let hash = hex(digest(&SHA256, b"diff").as_ref());
            let view = json!({"proposal_id":"id","file":"value.py","diff_sha256":hash,
                "approval_expires_at":"1970-01-01T00:02:30Z"});
            let ctx = json!({"user":"session","host":"akasha","scope":"scope","proposal_sha256":"manifest",
                "proposal_id":"id","diff_sha256":hash});
            let mut receipt = ctx.clone();
            receipt["version"] = json!(1);
            receipt["decision"] = json!("approve");
            receipt["nonce"] = json!("550e8400-e29b-41d4-a716-446655440000");
            receipt["expires_at"] = json!(150);
            let request = json!({"ticket":"t","action":"approve","view":view,"proposal_id":"id"});
            let reviewed = json!({"ticket":"t","project":"C:/pilot","view":view,"context":ctx,"user":"session"});
            let encode = |r: &Value| {
                json!({"view":view,"project":"C:/pilot","diff":"diff",
                "payload":STANDARD.encode(r.to_string())})
            };
            let good = encode(&receipt);
            assert!(validate(&request, &good, &reviewed, 60).is_ok());
            for field in [
                "user",
                "scope",
                "proposal_sha256",
                "diff_sha256",
                "host",
                "proposal_id",
                "nonce",
            ] {
                let mut changed = receipt.clone();
                changed[field] = json!("changed");
                assert!(
                    validate(&request, &encode(&changed), &reviewed, 60).is_err(),
                    "{field}"
                );
            }
            assert!(validate(&request, &good, &reviewed, 59).is_err());
            assert!(validate(&request, &good, &reviewed, 150).is_err());
            receipt["expires_at"] = json!(151);
            assert!(validate(&request, &encode(&receipt), &reviewed, 61).is_err());
            let mut prompt = good.clone();
            prompt["project"] = json!("C:/other");
            assert!(validate(&request, &prompt, &reviewed, 60).is_err());
            let mut unsafe_review = reviewed.clone();
            unsafe_review["project"] = json!("C:/pilot\nanother prompt");
            prompt["project"] = unsafe_review["project"].clone();
            assert!(validate(&request, &prompt, &unsafe_review, 60).is_err());
        }
    }
}
