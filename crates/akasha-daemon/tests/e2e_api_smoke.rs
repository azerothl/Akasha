//! E2E: HTTP API smoke (/, /api/status, /api/docs, /api/update/status).
//! Run with: RUN_E2E=1 cargo test -p akasha-daemon --test e2e_api_smoke -- --ignored

mod common;

use common::{pick_free_port, spawn_daemon_ready, workspace_root};

fn run_e2e() -> bool {
    std::env::var("RUN_E2E").is_ok()
}

#[tokio::test]
#[ignore]
async fn e2e_api_smoke_endpoints() {
    if !run_e2e() {
        eprintln!("Skip e2e (set RUN_E2E=1 to run)");
        return;
    }
    let spec_dir = workspace_root().join("spec");
    if !spec_dir.exists() {
        eprintln!("Skip e2e: spec dir not found");
        return;
    }
    if std::env::var("CARGO_BIN_EXE_akasha_daemon").is_err() {
        eprintln!("Skip e2e: CARGO_BIN_EXE_akasha_daemon not set");
        return;
    }

    let temp = tempfile::tempdir().expect("temp dir");
    let data_dir = temp.path().to_path_buf();
    let port = pick_free_port();

    let Some(_guard) = spawn_daemon_ready(&data_dir, port).await else {
        panic!("daemon did not become ready on port {}", port);
    };

    let base = format!("http://127.0.0.1:{}", port);
    let client = reqwest::Client::new();

    let root = client
        .get(format!("{}/", base))
        .send()
        .await
        .expect("GET /");
    assert!(root.status().is_success());
    let j: serde_json::Value = root.json().await.expect("json /");
    assert_eq!(j.get("status").and_then(|v| v.as_str()), Some("ok"));

    let status = client
        .get(format!("{}/api/status", base))
        .send()
        .await
        .expect("GET /api/status");
    assert!(status.status().is_success());
    let j: serde_json::Value = status.json().await.expect("json status");
    assert_eq!(j.get("status").and_then(|v| v.as_str()), Some("ok"));

    let docs = client
        .get(format!("{}/api/docs", base))
        .send()
        .await
        .expect("GET /api/docs");
    assert!(docs.status().is_success());
    let j: serde_json::Value = docs.json().await.expect("json docs");
    let pages = j
        .get("pages")
        .and_then(|v| v.as_array())
        .expect("docs.pages");
    assert!(!pages.is_empty(), "docs index should list pages");
    let default = j
        .get("default")
        .and_then(|v| v.as_str())
        .unwrap_or("accueil");
    let page = client
        .get(format!("{}/api/docs/{}", base, default))
        .send()
        .await
        .expect("GET /api/docs/page");
    assert!(page.status().is_success());
    let j: serde_json::Value = page.json().await.expect("json docs page");
    let content = j
        .get("content")
        .and_then(|v| v.as_str())
        .expect("docs page content");
    assert!(
        !content.trim().is_empty(),
        "docs page content should not be empty"
    );

    let upd = client
        .get(format!("{}/api/update/status", base))
        .send()
        .await
        .expect("GET /api/update/status");
    assert!(upd.status().is_success());
    let j: serde_json::Value = upd.json().await.expect("json update/status");
    assert!(j.get("remote_version").is_some());
    assert!(j.get("download_url").is_some());
}

#[tokio::test]
#[ignore]
async fn local_intent_preview_and_calendar_run_without_model_calls() {
    if !run_e2e() {
        return;
    }
    use serde_json::{json, Value};

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for allowed in [true, false] {
        let data = tempfile::tempdir().unwrap();
        std::fs::write(data.path().join("tools_policy.yaml"), json!({
            "calendar_read_enabled": allowed,
            "allowed_read_paths": [data.path()],
            "allowed_write_paths": [data.path()],
        }).to_string()).unwrap();
        let port = pick_free_port();
        let _guard = spawn_daemon_ready(data.path(), port).await.expect("daemon ready");
        let base = format!("http://127.0.0.1:{port}");
        let today = chrono::Local::now().date_naive();
        let tomorrow = today.succ_opt().unwrap().format("%Y%m%d");
        let today = today.format("%Y%m%d");
        let ics = format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:local-intent\r\nSUMMARY:Synthetic appointment\r\nDTSTART;VALUE=DATE:{today}\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:next-day\r\nSUMMARY:Tomorrow only\r\nDTSTART;VALUE=DATE:{tomorrow}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        let stored: Value = client.post(format!("{base}/api/calendar/ics"))
            .json(&json!({"ics": ics})).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        assert_eq!(stored["imported"], 2);

        let command = "Quels sont mes rendez-vous aujourd’hui ?";
        let preview = |command: String| client.post(format!("{base}/api/intents/preview")).json(&json!({"command": command}));
        let intent: Value = preview(command.into()).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        assert_eq!(intent["route"], "local");
        assert_eq!(intent["parameters"]["period"], "today");
        let file = data.path().join("file with spaces.txt");
        let intent: Value = preview(format!("Read \"{}\".", file.display())).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        assert_eq!(intent["parameters"]["path"], file.to_str().unwrap());
        assert!(!file.exists());
        let intent: Value = preview("Read a file and send it".into()).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        assert_eq!(intent["status"], "unrecognized");

        for composer_mode in ["ask", "agent"] {
            let response = run_local_message(&client, &base, command, composer_mode).await;
            if allowed {
                assert!(response.contains("Synthetic appointment") && !response.contains("Tomorrow only"), "{response}");
            } else {
                assert!(!response.contains("Synthetic appointment") && response.contains("calendar_read_enabled"), "{response}");
            }
        }
        if allowed {
            let original = "Livraison le 18 décembre.\r\nPénalité : 75 EUR.\r\n";
            let copy = data.path().join("contrat copie.txt");
            std::fs::write(&file, original.as_bytes()).unwrap();
            let command = format!(r#"Reproduis mot pour mot le contenu du fichier "{}"."#, file.display());
            assert_eq!(run_local_message(&client, &base, &command, "ask").await, original);
            let command = format!(r#"Copie le fichier "{}" vers "{}"."#, file.display(), copy.display());
            let response = run_local_message(&client, &base, &command, "agent").await;
            assert!(response.contains("copié"), "{response}");
            assert_eq!(std::fs::read(&copy).unwrap(), original.as_bytes());
            assert_eq!(std::fs::read(&file).unwrap(), original.as_bytes());
        }
    }
}


async fn run_local_message(
    client: &reqwest::Client, base: &str, command: &str, composer_mode: &str,
) -> String {
    use serde_json::{json, Value};
    let submitted: Value = client.post(format!("{base}/api/message"))
        .json(&json!({"message":command,"incognito":true,"composer_mode":composer_mode})).send().await.unwrap()
        .error_for_status().unwrap().json().await.unwrap();
    let task_id = submitted["task_id"].as_str().unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(25);
    let task = loop {
        let task: Value = client.get(format!("{base}/api/tasks/{task_id}")).send().await.unwrap()
            .error_for_status().unwrap().json().await.unwrap();
        if matches!(task["status"].as_str(), Some("completed" | "failed")) {
            break task;
        }
        assert!(tokio::time::Instant::now() < deadline, "task still running: {task}");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    let history: Value = client.get(format!("{base}/api/tasks/{task_id}/events")).send().await.unwrap()
        .error_for_status().unwrap().json().await.unwrap();
    assert!(history["events"].as_array().unwrap().iter().all(|event| !matches!(
        event["event_type"].as_str(), Some("llm_call_started" | "consumer_model_receipt")
    )), "{history}");
    task["outcome"]["response"].as_str().unwrap().to_owned()
}

#[tokio::test]
#[ignore]
async fn orchestrated_restart_preserves_partial_artifact_and_refuses_replay() {
    if !run_e2e() {
        return;
    }
    use akasha_store::{Task, TaskStatus, TaskStore};
    use serde_json::Value;

    let data = tempfile::tempdir().unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let root = uuid::Uuid::new_v4();
    let child = uuid::Uuid::new_v4();
    let port = pick_free_port();
    let before = format!("http://127.0.0.1:{port}");
    let daemon = spawn_daemon_ready(data.path(), port).await.expect("daemon ready");
    {
        let store = TaskStore::open(data.path().join("akasha.db")).unwrap();
        let now = chrono::Utc::now();
        for (id, parent_task_id, agent) in [(root, None, "orchestrator"), (child, Some(root), "documentalist")] {
            store.insert(&Task {
                id,
                parent_task_id,
                assigned_agent: agent.into(),
                status: TaskStatus::Running,
                created_at: now,
                updated_at: now,
                initial_message: Some("Produce the report".into()),
                studio_project_id: None,
            }).unwrap();
            let url = format!("{before}/api/tasks/{id}");
            assert_eq!(get_task_status(&client, &url).await, "running");
        }
    }
    let partial = data.path().join("partial.txt");
    std::fs::write(&partial, b"saved before interruption").unwrap();

    drop(daemon);
    let port = pick_free_port();
    let _daemon = spawn_daemon_ready(data.path(), port).await.expect("daemon ready after restart");

    for id in [root, child] {
        let url = format!("http://127.0.0.1:{port}/api/tasks/{id}");
        assert_eq!(get_task_status(&client, &url).await, "interrupted");
        let reply = client.post(format!("{url}/resume")).send().await.unwrap();
        assert_eq!(reply.status(), reqwest::StatusCode::CONFLICT);
        let body: Value = reply.json().await.unwrap();
        assert_eq!(body["error"], "orchestration_checkpoint_required");
        assert_eq!(get_task_status(&client, &url).await, "interrupted");
    }
    assert_eq!(std::fs::read(&partial).unwrap(), b"saved before interruption");
}

async fn get_task_status(client: &reqwest::Client, url: &str) -> String {
    let task: serde_json::Value = client.get(url).send().await.unwrap()
        .error_for_status().unwrap().json().await.unwrap();
    task["status"].as_str().unwrap().to_owned()
}
