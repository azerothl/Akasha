//! Run with RUN_E2E=1 cargo test -p akasha-daemon --test e2e_short_tasks -- --ignored.
mod common;

use chrono::{Local, Utc};
use common::{pick_free_port, spawn_daemon_ready, DaemonChild};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

struct Fixture {
    _daemon: DaemonChild,
    base: String,
    client: reqwest::Client,
}

impl Fixture {
    async fn start(data: &Path) -> Self {
        let port = pick_free_port();
        Self {
            _daemon: spawn_daemon_ready(data, port).await.expect("daemon ready"),
            base: format!("http://127.0.0.1:{port}"),
            client: reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(8))
                .build()
                .unwrap(),
        }
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        self.client
            .post(format!("{}{path}", self.base))
            .json(&body)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn get(&self, path: &str) -> Value {
        self.client
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn task(&self, message: &str, mode: &str, expected_status: &str) -> String {
        let submitted = self
            .post(
                "/api/message",
                json!({"message": message, "incognito": true, "composer_mode": mode}),
            )
            .await;
        let id = submitted["task_id"].as_str().unwrap();
        let endpoint = format!("/api/tasks/{id}");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
        let task = loop {
            let task = self.get(&endpoint).await;
            if matches!(
                task["status"].as_str(),
                Some("completed" | "failed" | "cancelled" | "waiting_user_input")
            ) {
                break task;
            }
            assert!(tokio::time::Instant::now() < deadline, "{message}: {task}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        let history = self.get(&format!("{endpoint}/events")).await;
        assert!(
            history["events"]
                .as_array()
                .unwrap()
                .iter()
                .all(|event| !matches!(
                    event["event_type"].as_str(),
                    Some("llm_call_started" | "consumer_model_receipt")
                )),
            "{message}: {history}"
        );
        assert_eq!(task["status"], expected_status, "{message}: {task}");
        task["outcome"]["response"]
            .as_str()
            .unwrap_or_default()
            .into()
    }
}

#[tokio::test]
#[ignore]
async fn literal_read_and_verified_copy_respect_content_and_permissions() {
    if std::env::var_os("RUN_E2E").is_none() {
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let allowed = data.path().join("allowed");
    let blocked = data.path().join("blocked");
    std::fs::create_dir(&allowed).unwrap();
    std::fs::create_dir(&blocked).unwrap();
    let policy = json!({"allowed_read_paths": [&allowed], "allowed_write_paths": [&allowed]});
    std::fs::write(data.path().join("tools_policy.yaml"), policy.to_string()).unwrap();

    let daemon = Fixture::start(data.path()).await;
    let source = allowed.join("contrat avec espaces.txt");
    let target = allowed.join("contrat copie.txt");
    let outside = blocked.join("contrat interdit.txt");
    let crlf = "Été à Cognac.\r\nPénalité de 75 € par jour.\r\n";
    std::fs::write(&source, crlf).unwrap();
    std::fs::write(&outside, "Keep this content.").unwrap();

    let verbatim = format!(
        r#"Reproduis mot pour mot le contenu du fichier "{}"."#,
        source.display()
    );
    assert_eq!(daemon.task(&verbatim, "ask", "completed").await, crlf);
    let read = format!(r#"Lis le fichier "{}"."#, source.display());
    assert_eq!(daemon.task(&read, "agent", "completed").await, crlf);
    let copy_fr = format!(
        r#"Copie le fichier "{}" vers "{}"."#,
        source.display(),
        target.display()
    );
    daemon.task(&copy_fr, "ask", "failed").await;
    assert!(!target.exists());
    assert!(daemon
        .task(&copy_fr, "agent", "completed")
        .await
        .contains("vérifié"));
    assert_eq!(std::fs::read(&target).unwrap(), crlf.as_bytes());

    let lf = "Été\nPas de saut final";
    std::fs::write(&source, lf).unwrap();
    let quote = format!(
        r#"Quote the contents of the file "{}" verbatim."#,
        source.display()
    );
    assert_eq!(daemon.task(&quote, "agent", "completed").await, lf);
    let copy_en = format!(
        r#"Copy the file "{}" to "{}"."#,
        source.display(),
        target.display()
    );
    assert!(daemon
        .task(&copy_en, "agent", "completed")
        .await
        .contains("verified"));
    assert_eq!(std::fs::read(&target).unwrap(), lf.as_bytes());

    let denied_read = format!(r#"Read the file "{}"."#, outside.display());
    daemon.task(&denied_read, "ask", "failed").await;
    let denied_copy = format!(
        r#"Copy the file "{}" to "{}"."#,
        source.display(),
        outside.display()
    );
    daemon.task(&denied_copy, "agent", "failed").await;
    assert_eq!(
        std::fs::read_to_string(&outside).unwrap(),
        "Keep this content."
    );
    assert_eq!(std::fs::read(&source).unwrap(), lf.as_bytes());
}

#[tokio::test]
#[ignore]
async fn calendar_queries_filter_period_and_account_in_both_modes() {
    if std::env::var_os("RUN_E2E").is_none() {
        return;
    }
    let today = std::env::var("TZ")
        .ok()
        .and_then(|value| value.parse::<chrono_tz::Tz>().ok())
        .map_or_else(
            || Local::now().date_naive(),
            |zone| Utc::now().with_timezone(&zone).date_naive(),
        );
    let tomorrow = today.succ_opt().unwrap().format("%Y%m%d");
    let today = today.format("%Y%m%d");
    let ics = format!(
        "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:today-demo\r\nSUMMARY:Today only\r\nDTSTART;VALUE=DATE:{today}\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:tomorrow-demo\r\nSUMMARY:Tomorrow only\r\nDTSTART;VALUE=DATE:{tomorrow}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    for allowed in [true, false] {
        let data = tempfile::tempdir().unwrap();
        std::fs::write(
            data.path().join("tools_policy.yaml"),
            format!("calendar_read_enabled: {allowed}\n"),
        )
        .unwrap();
        let daemon = Fixture::start(data.path()).await;
        if allowed {
            let empty = daemon
                .task("What's on my calendar today?", "ask", "completed")
                .await;
            assert!(empty.contains("No appointments"), "{empty}");
        }
        let imported = daemon.post("/api/calendar/ics", json!({"ics": ics})).await;
        assert_eq!(imported["imported"], 2);
        for mode in ["ask", "agent"] {
            let response = daemon
                .task(
                    "Quels sont mes rendez-vous aujourd'hui ?",
                    mode,
                    if allowed { "completed" } else { "failed" },
                )
                .await;
            if allowed {
                assert!(
                    response.contains("Today only") && response.contains("journée entière"),
                    "{response}"
                );
                assert!(!response.contains("Tomorrow only"), "{response}");
                let next = daemon
                    .task("What's on my calendar tomorrow?", mode, "completed")
                    .await;
                assert!(
                    next.contains("Tomorrow only") && !next.contains("Today only"),
                    "{next}"
                );
            } else {
                assert!(
                    response.contains("calendar_read_enabled") && !response.contains("Today only"),
                    "{response}"
                );
            }
        }
        if allowed {
            let unknown = daemon
                .task(
                    r#"What's on my calendar today in calendar "Unknown fixture"?"#,
                    "ask",
                    "failed",
                )
                .await;
            assert!(unknown.contains("Calendar not found"), "{unknown}");
            for username in ["first", "second"] {
                daemon
                    .post(
                        "/api/calendar/accounts",
                        json!({
                            "label": "Duplicate fixture",
                            "username": username,
                            "url": "https://calendar-fixture.invalid",
                            "enabled": false
                        }),
                    )
                    .await;
            }
            let ambiguous = daemon
                .task(
                    r#"What's on my calendar today in calendar "Duplicate fixture"?"#,
                    "agent",
                    "failed",
                )
                .await;
            assert!(ambiguous.contains("Ambiguous calendar name"), "{ambiguous}");
        }
    }
}
