use super::*;
use std::sync::Arc;

/// Opt in with an explicit policy path. Uses live public sites and Chromium.
#[tokio::test]
#[ignore = "requires local SearXNG, Playwright and public internet"]
async fn local_search_and_scroll() {
    let path = std::env::var("AKASHA_WEB_TEST_POLICY").unwrap();
    let policy = akasha_tools::ToolsPolicy::load_from_path(std::path::Path::new(&path)).unwrap();
    assert_eq!(policy.search_provider.as_deref(), Some("searxng"));
    assert!(policy.search_fallback_chain.is_empty());
    assert!(akasha_core::privacy::loopback_url(
        policy.searxng_url.as_deref().unwrap()
    ));
    for tool in ["web_search", "browser", "web_fetch"] {
        assert!(policy.can_use_tool(tool), "{tool} disabled");
    }
    let executor = Arc::new(akasha_tools::ToolExecutor::new(policy));
    let registry = crate::browser::BrowserSessionRegistry::default();
    let task_id = Uuid::new_v4();
    let call = |tool: &'static str, args: Vec<String>| {
        let ctx = ToolCallContext {
            task_id,
            browser_registry: Some(&registry),
            process_registry: None,
            long_term_client: None,
            store_path: None,
            conv_tx: None,
            message_webhook_url: None,
            plugin_registry: None,
            device_bridge: None,
            workspace_store: None,
            workspace_root: None,
            session_id: None,
        };
        let executor = executor.clone();
        async move {
            let (ok, output, _) = execute_tool_call(ctx, &executor, tool, &args).await;
            println!("{}", output.chars().take(170).collect::<String>());
            assert!(ok);
            output
        }
    };
    let rust = call(
        "web_search",
        vec!["site:rust-lang.org rust programming language".into()],
    )
    .await;
    assert!(rust.contains("via searxng") && rust.contains("https://rust-lang.org/"));
    // Test-only consent for the fixed, public URL. Never touch the user's grants.
    use akasha_core::privacy::{self, Grant, Scope};
    let temp = tempfile::tempdir().unwrap();
    let scope = Scope {
        id: task_id.to_string(),
        data_dir: temp.path().into(),
    };
    let now = chrono::Utc::now();
    privacy::update(temp.path(), |state| {
        state.grants.push(Grant {
            scope: scope.id.clone(),
            recipient: "web:https://rust-lang.org".into(),
            data_classes: vec!["web_url".into()],
            created_at: now.to_rfc3339(),
            expires_at: (now + chrono::Duration::minutes(1)).to_rfc3339(),
            revoked: false,
        });
        Ok(())
    })
    .unwrap();
    let article = privacy::scoped(
        scope,
        call("web_fetch", vec!["https://rust-lang.org/".into()]),
    )
    .await;
    assert!(article.contains("Rust") && !article.contains("<!DOCTYPE"));
    let hits = call(
        "web_search",
        vec!["quotes to scrape infinite scroll".into()],
    )
    .await;
    let url = hits
        .split(" | ")
        .find(|s| s.trim_end_matches('/') == "https://quotes.toscrape.com/scroll")
        .unwrap();
    call("browser", vec!["navigate".into(), url.into()]).await;
    call("browser", vec!["wait".into(), "1000".into()]).await;
    let first = call("browser", vec!["snapshot".into()]).await;
    assert!(first.contains("Albert Einstein") && !first.contains("Douglas Adams"));
    let found = call(
        "browser",
        vec!["snapshot".into(), "--scroll".into(), "Douglas Adams".into()],
    )
    .await;
    crate::browser::close_task(&registry, task_id).await;
    assert!(found.contains("Douglas Adams") && !found.contains("after 0 scrolls"));
}
