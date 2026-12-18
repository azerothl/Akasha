//! Per-profile overrides. Selecting a model never rewrites the global routes,
//! performs inference, grants consent or changes the user's cost policy.
use crate::api_http::json_response;
use akasha_llm::{config::RouteEntry, LLMRouter};
use futures_util::{stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, io, path::Path, sync::Mutex, time::Duration};

const FILE: &str = "usage-models.json";
const USAGES: &[&str] = &[
    "quick",
    "conversation",
    "code_generation",
    "research",
    "document",
    "creative_writing",
    "studio",
];
type Selections = BTreeMap<String, Model>;
type Providers = BTreeMap<String, Vec<String>>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    provider: String,
    model: String,
}

// Required fields, including when both values are null. A partial or misspelled
// request must never silently turn a manual preference back into automatic mode.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    usage: String,
    provider: Value,
    model: Value,
}

fn parse_update(bytes: &[u8]) -> Option<(String, Option<Model>)> {
    // Serde also accepts positional arrays for structs. Only the named
    // object contract is valid here, particularly for a reset to automatic.
    if bytes.len() > 4096 || !bytes.trim_ascii_start().starts_with(b"{") {
        return None;
    }
    let update: Update = serde_json::from_slice(bytes).ok()?;
    if !USAGES.contains(&update.usage.as_str()) {
        return None;
    }
    let choice = match (update.provider, update.model) {
        (Value::Null, Value::Null) => None,
        (Value::String(provider), Value::String(model)) if valid_pair(&provider, &model) => {
            Some(Model { provider, model })
        }
        _ => return None,
    };
    Some((update.usage, choice))
}

fn valid_pair(provider: &str, model: &str) -> bool {
    if provider.is_empty()
        || provider.len() > 64
        || !provider
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        || model.is_empty()
        || model.len() > 256
        || !model
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.:/+@".contains(&c))
        || model.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return false;
    }
    let lower = model.to_ascii_lowercase();
    if provider == "ollama" && (lower.contains(":cloud") || lower.ends_with("-cloud")) {
        return false;
    }
    // Some registered cloud clients only expose configured names. Do not
    // offer media generators, embeddings or provider-side routing aliases.
    !lower.starts_with("openrouter/")
        && ![
            "embed",
            "rerank",
            "dall-e",
            "dalle",
            "image",
            "diffusion",
            "flux",
            "whisper",
            "transcrib",
            "audio",
            "tts",
            "moderation",
            "sora",
            "midjourney",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
}

fn read(data_dir: &Path) -> io::Result<Selections> {
    let path = data_dir.join(FILE);
    match fs::symlink_metadata(&path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Selections::new()),
        Err(err) => return Err(err),
        Ok(meta) if !meta.is_file() || meta.len() > 16 * 1024 => {
            return Err(io::ErrorKind::InvalidData.into());
        }
        _ => {}
    }
    let selections: Selections = serde_json::from_slice(&fs::read(path)?)?;
    if !selections
        .iter()
        .all(|(usage, m)| USAGES.contains(&usage.as_str()) && valid_pair(&m.provider, &m.model))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(selections)
}

// The router still checks provider access, free mode and consent at call time.
// Keep the exact choice when offline so another model cannot impersonate it.
pub(crate) fn selection(data_dir: &Path, usage: &str) -> Option<RouteEntry> {
    let model = read(data_dir).ok()?.remove(usage)?;
    if cfg!(feature = "consumer-beta")
        && !matches!(model.provider.as_str(), "ollama" | "akasha_embedded")
    {
        return None;
    }
    Some(RouteEntry {
        provider: model.provider,
        model: model.model,
        config: None,
    })
}

fn save(data_dir: &Path, usage: String, choice: Option<Model>) -> io::Result<Selections> {
    // The daemon serves concurrent requests. Lock only the read/modify/replace
    // operation and do not hold the lock over a provider query.
    static WRITE: Mutex<()> = Mutex::new(());
    let _guard = WRITE.lock().unwrap_or_else(|err| err.into_inner());
    let mut selections = read(data_dir)?;
    if let Some(model) = choice {
        selections.insert(usage, model);
    } else {
        selections.remove(&usage);
    }
    let mut temp = tempfile::NamedTempFile::new_in(data_dir)?;
    serde_json::to_writer_pretty(&mut temp, &selections)?;
    temp.as_file().sync_all()?;
    temp.persist(data_dir.join(FILE)).map_err(|e| e.error)?;
    Ok(selections)
}

pub(super) async fn metadata(request: reqwest::RequestBuilder) -> Option<Value> {
    let mut response = request.send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).ok()
}

pub(super) fn local(row: &Value) -> bool {
    ["remote_model", "remote_host"]
        .iter()
        .all(|key| row[*key].is_null() || row[*key] == "")
}

async fn ollama(client: &reqwest::Client, base: &str) -> Vec<String> {
    let base = base.trim_end_matches('/');
    let Some(tags) = metadata(client.get(format!("{base}/api/tags"))).await else {
        return Vec::new();
    };
    let names = tags["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let name = row["name"].as_str().or_else(|| row["model"].as_str())?;
            (local(row) && valid_pair("ollama", name)).then(|| name.to_owned())
        });
    // /api/tags alone cannot distinguish a custom embedding or image model
    // from a chat model. Inspect capabilities without loading the weights.
    stream::iter(names.collect::<Vec<_>>())
        .map(|name| async move {
            let show = metadata(
                client
                    .post(format!("{base}/api/show"))
                    .json(&json!({"model":name})),
            )
            .await?;
            (local(&show)
                && show["capabilities"]
                    .as_array()?
                    .iter()
                    .any(|c| c == "completion"))
            .then_some(name)
        })
        .buffer_unordered(4)
        .filter_map(std::future::ready)
        .collect()
        .await
}

fn cloud(router: &LLMRouter) -> Providers {
    let mut providers = Providers::new();
    if cfg!(feature = "consumer-beta") {
        return providers;
    }
    if router.free_mode_enabled() {
        // Use the router's verified catalog, not a suffix or a user-entered price.
        let status = router.free_models_status();
        if status["openrouter_ready"] == true && status["openrouter_fresh"] == true {
            for row in status["catalog"]["openrouter"]["models"]
                .as_array()
                .into_iter()
                .flatten()
            {
                if row["eligible"] == true && row["context_length"].as_u64().unwrap_or(0) > 0 {
                    if let Some(id) = row["id"].as_str() {
                        providers
                            .entry("openrouter_free".into())
                            .or_default()
                            .push(id.into());
                    }
                }
            }
        }
        return providers;
    }
    for (category, routes) in router.routes_by_category() {
        if matches!(
            category.as_str(),
            "image_generation" | "image" | "embeddings" | "embedding" | "audio" | "stt" | "tts"
        ) {
            continue;
        }
        for route in routes.primary.into_iter().chain(routes.fallback) {
            if matches!(
                route.provider.as_str(),
                "ollama" | "bitnet" | "akasha_embedded" | "akasha_core" | "openrouter_free"
            ) || !router.is_provider_registered(&route.provider)
            {
                continue;
            }
            providers
                .entry(route.provider)
                .or_default()
                .push(route.model);
        }
    }
    providers
}

async fn catalog(router: &LLMRouter) -> Providers {
    let mut providers = Providers::new();
    if let Ok(client) = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
    {
        if router.is_ollama_registered() {
            if let Some(base) = router
                .ollama_base_url()
                .filter(|s| akasha_core::privacy::loopback_url(s))
            {
                if let Ok(models) =
                    tokio::time::timeout(Duration::from_secs(5), ollama(&client, &base)).await
                {
                    providers.insert("ollama".into(), models);
                }
            }
        }
        if !cfg!(feature = "consumer-beta") && router.is_provider_registered("bitnet") {
            if let Some(base) = router
                .provider_configs()
                .get("bitnet")
                .and_then(|cfg| cfg.base_url.clone())
                .filter(|s| akasha_core::privacy::loopback_url(s))
            {
                let (_, models) = crate::cookbook_models::probe_rbitnet(&client, &base).await;
                providers.insert("bitnet".into(), models);
            }
        }
    }
    #[cfg(feature = "embedded")]
    if router.embedded_available() {
        let status = router.embedded_status();
        if let Some(id) = status.active_model_id.filter(|model| {
            status.ready_for_chat && router.embedded_qualification_model_path(model).is_ok()
        }) {
            providers.insert("akasha_embedded".into(), vec![id]);
        }
    }
    providers.extend(cloud(router));
    providers.retain(|provider, models| {
        models.retain(|model| valid_pair(provider, model));
        models.sort_unstable();
        models.dedup();
        !models.is_empty()
    });
    providers
}

pub(crate) async fn handle(
    method: &str,
    body: Option<&[u8]>,
    data_dir: &Path,
    router: &LLMRouter,
) -> String {
    let update = if method == "POST" {
        let Some(update) = body.and_then(parse_update) else {
            return json_response("400 Bad Request", r#"{"error":"invalid_usage_model"}"#);
        };
        Some(update)
    } else {
        None
    };
    let providers = catalog(router).await;
    let result = if let Some((usage, choice)) = update {
        if let Some(model) = &choice {
            if !providers
                .get(&model.provider)
                .is_some_and(|models| models.contains(&model.model))
            {
                return json_response("400 Bad Request", r#"{"error":"usage_model_unavailable"}"#);
            }
        }
        save(data_dir, usage, choice)
    } else {
        read(data_dir)
    };
    match result {
        Ok(selections) => json_response(
            "200 OK",
            &json!({"selections": selections, "providers": providers}).to_string(),
        ),
        Err(_) => json_response(
            "500 Internal Server Error",
            r#"{"error":"usage_models_storage_failed"}"#,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn response(raw: &str) -> Value {
        assert!(raw.starts_with("HTTP/1.1 200 OK"), "{raw}");
        serde_json::from_str(raw.split_once("\r\n\r\n").unwrap().1).unwrap()
    }

    fn router() -> LLMRouter {
        let config = json!({
            "task_types": {
                "conversation": {
                    "primary":{"provider":"openai","model":"test-chat"},
                    "fallback":[
                        {"provider":"anthropic","model":"no-key"},
                        {"provider":"ollama","model":"missing:latest"},
                        {"provider":"openai","model":"text-embedding-3-small"},
                        {"provider":"openai","model":"gpt-image-1"}
                    ]
                },
                "image_generation":{"primary":{"provider":"openai","model":"art-generator"}}
            }
        });
        let mut router = LLMRouter::new(serde_json::from_value(config).unwrap());
        router.register_provider(Arc::new(akasha_llm::OpenAIProvider::new(
            Some("test".into()),
            None,
        )));
        router
    }

    #[test]
    fn rejects_partial_reset_unknown_usage_duplicate_and_untrusted_options() {
        for body in [
            r#"["quick",null,null]"#,
            r#"{"usage":"conversation"}"#,
            r#"{"usage":"conversation","provider":null}"#,
            r#"{"usage":"conversation","provider":"ollama","model":null}"#,
            r#"{"usage":"conversation","provider":null,"model":"abc"}"#,
            r#"{"usage":"conversation","provider":"ollama","model":"a","config":{"num_ctx":8192}}"#,
            r#"{"usage":"quick","usage":"studio","provider":null,"model":null}"#,
            r#"{"usage":"other","provider":null,"model":null}"#,
            r#"{"usage":"quick","provider":"ollama","model":"abc:cloud"}"#,
            r#"{"usage":"quick","provider":"ollama","model":"../other"}"#,
            r#"{"usage":"quick","provider":"ollama","model":"abc\nxyz"}"#,
        ] {
            assert!(parse_update(body.as_bytes()).is_none(), "{body}");
        }
    }

    #[test]
    fn concurrent_updates_do_not_drop_other_usages_and_remain_profile_local() {
        let profile = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let dir = profile.path();
        std::thread::scope(|scope| {
            for &usage in USAGES {
                scope.spawn(move || {
                    save(
                        dir,
                        usage.into(),
                        Some(Model {
                            provider: "ollama".into(),
                            model: "text:latest".into(),
                        }),
                    )
                    .unwrap();
                });
            }
        });
        assert_eq!(read(dir).unwrap().len(), USAGES.len());
        save(dir, "quick".into(), None).unwrap();
        assert!(selection(dir, "quick").is_none());
        for &usage in &USAGES[1..] {
            let model = selection(dir, usage).unwrap();
            assert_eq!(model.provider, "ollama");
            assert_eq!(model.model, "text:latest");
            assert!(model.config.is_none());
            assert!(selection(other.path(), usage).is_none());
        }
    }

    #[tokio::test]
    async fn malformed_file_is_reported_without_destroying_it() {
        let profile = tempfile::tempdir().unwrap();
        let file = profile.path().join(FILE);
        fs::write(&file, "{").unwrap();
        let response = handle(
            "POST",
            Some(br#"{"usage":"quick","provider":null,"model":null}"#),
            profile.path(),
            &router(),
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 500"));
        assert_eq!(fs::read_to_string(file).unwrap(), "{");
    }

    #[cfg(not(feature = "consumer-beta"))]
    #[tokio::test]
    async fn registered_cloud_only_and_no_paid_override_in_free_mode() {
        let profile = tempfile::tempdir().unwrap();
        let dir = profile.path();
        let router = router();
        let yaml = dir.join("llm_router.yaml");
        fs::write(&yaml, "untouched").unwrap();
        let before = router.configuration_sha256();
        let update = br#"{"usage":"studio","provider":"openai","model":"test-chat"}"#;
        let saved = response(&handle("POST", Some(update), dir, &router).await);
        assert_eq!(saved["providers"], json!({"openai":["test-chat"]}));
        assert_eq!(
            saved["selections"]["studio"],
            json!({"provider":"openai","model":"test-chat"})
        );
        assert_eq!(response(&handle("GET", None, dir, &router).await), saved);
        assert_eq!(router.configuration_sha256(), before);
        assert_eq!(fs::read_to_string(yaml).unwrap(), "untouched");

        router
            .save_free_mode(true, false, &dir.join("free.yaml"))
            .unwrap();
        assert!(handle("POST", Some(update), dir, &router)
            .await
            .contains("usage_model_unavailable"));
        let current = response(&handle("GET", None, dir, &router).await);
        assert_eq!(current["providers"], json!({}));
        assert_eq!(current["selections"], saved["selections"]);
        let cleared = response(
            &handle(
                "POST",
                Some(br#"{"usage":"studio","provider":null,"model":null}"#),
                dir,
                &router,
            )
            .await,
        );
        assert_eq!(cleared["selections"], json!({}));
        assert!(selection(dir, "studio").is_none());
        assert!(router.free_mode_enabled());
    }

    #[tokio::test]
    async fn local_picker_requires_installed_model_with_text_capability() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };
        let profile = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let mut router = LLMRouter::new(
            serde_json::from_value(json!({
                "free_models":{"enabled":true},
                "model_options":{"stale:latest":{}}
            }))
            .unwrap(),
        );
        router.register_provider(Arc::new(akasha_llm::OllamaProvider::new(Some(base))));
        let server = tokio::spawn(async move {
            for _ in 0..3 {
                let (mut client, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buf = [0; 2048];
                loop {
                    let n = client.read(&mut buf).await.unwrap();
                    assert_ne!(n, 0);
                    request.extend_from_slice(&buf[..n]);
                    let raw = String::from_utf8_lossy(&request);
                    if raw.contains("\r\n\r\n") && (raw.starts_with("GET ") || raw.ends_with('}')) {
                        break;
                    }
                }
                let request = String::from_utf8(request).unwrap();
                let body = if request.starts_with("GET /api/tags ") {
                    json!({"models":[
                        {"name":"qwen:9b"}, {"name":"custom:latest"}, {"name":"private:cloud"},
                        {"name":"remote-alias:latest","remote_host":"https://example.invalid"}
                    ]})
                } else {
                    assert!(request.starts_with("POST /api/show "));
                    if request.contains("qwen:9b") {
                        json!({"capabilities":["completion","vision","tools"]})
                    } else {
                        assert!(request.contains("custom:latest"));
                        json!({"capabilities":["embedding"]})
                    }
                }
                .to_string();
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                client.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let choice = br#"{"usage":"quick","provider":"ollama","model":"qwen:9b"}"#;
        let saved = response(&handle("POST", Some(choice), profile.path(), &router).await);
        assert_eq!(saved["providers"], json!({"ollama":["qwen:9b"]}));
        server.await.unwrap();
        // The daemon can still read the exact choice when Ollama goes offline.
        assert_eq!(selection(profile.path(), "quick").unwrap().model, "qwen:9b");
        assert!(handle("POST", Some(choice), profile.path(), &router)
            .await
            .contains("usage_model_unavailable"));
    }
}
