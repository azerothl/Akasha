//! Workspace-inspired routes: model compare, deep research, cookbook-lite (Odysseus parity).

use crate::api_http::json_response;
use akasha_llm::config::TaskTypeConfig;
use akasha_llm::provider::CompletionRequest;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

fn parse_json_body(body: Option<&[u8]>) -> Option<serde_json::Value> {
    body.and_then(|b| serde_json::from_slice::<serde_json::Value>(b).ok())
}

fn compare_timeout_for_provider(provider: &str) -> std::time::Duration {
    let embedded_secs = std::env::var("AKASHA_COMPARE_TIMEOUT_SECS_EMBEDDED")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&s| s >= 30)
        .unwrap_or(600);
    let default_secs = std::env::var("AKASHA_COMPARE_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&s| s >= 30)
        .unwrap_or(120);
    match provider {
        "akasha_embedded" | "akasha_core" => std::time::Duration::from_secs(embedded_secs),
        _ => std::time::Duration::from_secs(default_secs),
    }
}

fn compare_max_tokens_for_provider(provider: &str) -> u32 {
    match provider {
        "akasha_embedded" | "akasha_core" => std::env::var("AKASHA_EMBEDDED_MAX_TOKENS")
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|&n| n >= 16)
            .unwrap_or(512)
            .min(1024),
        _ => 1024,
    }
}

fn compare_uses_embedded(models: &[(String, String, String)]) -> bool {
    models
        .iter()
        .any(|(_, p, _)| p == "akasha_embedded" || p == "akasha_core")
}

/// Returns `Some(response)` when this module handled the route.
pub async fn handle_workspace_routes(
    method: &str,
    path_only: &str,
    query_str: Option<&str>,
    body: Option<&[u8]>,
    llm_router: &Arc<akasha_llm::LLMRouter>,
    data_dir: &std::path::Path,
) -> Option<String> {
    if method == "GET" && path_only == "/api/cookbook/hardware" {
        return Some(json_response(
            "200 OK",
            &hardware_snapshot_json().to_string(),
        ));
    }

    if method == "GET" && path_only == "/api/cookbook/recommendations" {
        let snap = hardware_snapshot_json();
        let ram = snap
            .get("total_ram_gb")
            .and_then(|v| v.as_u64())
            .unwrap_or(16);
        let gpu = snap
            .get("gpu_hint")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let client = crate::cookbook_models::http_client();
        let local_runtimes =
            crate::cookbook_models::local_runtime_status(data_dir, &client, llm_router).await;
        let ollama_models: Vec<String> = local_runtimes
            .get("ollama")
            .and_then(|o| o.get("models"))
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default();
        let rbitnet_models: Vec<String> = local_runtimes
            .get("rbitnet")
            .and_then(|o| o.get("models"))
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default();
        let catalog =
            crate::cookbook_models::build_cookbook_catalog(llm_router).await;
        let mut providers_map = catalog.providers;
        let ollama_library = crate::cookbook_models::fetch_ollama_library(&client).await;
        // Full Ollama.com library (pullable) + local tags (installed / custom).
        crate::cookbook_models::inject_live_local_models(
            &mut providers_map,
            &ollama_library,
            &[],
        );
        crate::cookbook_models::inject_live_local_models(
            &mut providers_map,
            &ollama_models,
            &rbitnet_models,
        );
        let mut huggingface_local =
            crate::cookbook_models::fetch_huggingface_local_models(&client, ram, gpu).await;
        huggingface_local = huggingface_local
            .into_iter()
            .map(|e| crate::cookbook_models::apply_local_install(e, &ollama_models, &rbitnet_models))
            .collect();
        let routes = llm_router.routes_by_category();
        let (configured, suggestions) = cookbook_recommendations(
            &snap,
            &providers_map,
            &catalog.model_meta,
            &routes,
            &ollama_models,
            &rbitnet_models,
            &ollama_library,
        );
        let mut task_categories: Vec<String> = routes.keys().cloned().collect();
        task_categories.sort();
        let mut registered_providers: Vec<String> = providers_map.keys().cloned().collect();
        registered_providers.sort();
        return Some(json_response(
            "200 OK",
            &serde_json::json!({
                "hardware": snap,
                "configured_providers": providers_map,
                "registered_providers": registered_providers,
                "task_categories": task_categories,
                "local_runtimes": local_runtimes,
                "recommendations": configured,
                "suggestions": suggestions,
                "huggingface_local": huggingface_local,
            })
            .to_string(),
        ));
    }

    if method == "GET" && path_only == "/api/cookbook/local/rbitnet/progress" {
        return Some(json_response("200 OK", &crate::rbitnet_runtime::progress().to_string()));
    }
    if method == "POST" && path_only == "/api/cookbook/local/rbitnet/start" {
        let base = crate::cookbook_models::resolve_rbitnet_base_url(llm_router);
        let request = parse_json_body(body);
        let model = request.as_ref().and_then(|v| v["auto_model"].as_str());
        return Some(match crate::rbitnet_runtime::start(data_dir, &base, model).await {
            Ok(()) => {
                crate::http_get_cache::invalidate_router_models();
                json_response("200 OK", r#"{"ok":true}"#)
            }
            Err(error) => json_response(
                "502 Bad Gateway",
                &serde_json::json!({"ok": false, "error": error}).to_string(),
            ),
        });
    }

    if method == "POST" && path_only == "/api/cookbook/local/pull" {
        let Some(v) = parse_json_body(body) else {
            return Some(json_response(
                "400 Bad Request",
                r#"{"error":"missing_body"}"#,
            ));
        };
        let runtime = v.get("runtime").and_then(|x| x.as_str()).unwrap_or("").trim();
        let model = v.get("model").and_then(|x| x.as_str()).unwrap_or("").trim();
        if model.is_empty() || (runtime != "ollama" && runtime != "rbitnet") {
            return Some(json_response(
                "400 Bad Request",
                r#"{"error":"invalid_body","hint":"runtime=ollama|rbitnet and model required"}"#,
            ));
        }
        let result = if runtime == "ollama" {
            let base = crate::cookbook_models::resolve_ollama_base_url(llm_router);
            crate::cookbook_models::pull_ollama_model(&base, model)
                .await
                .map(|msg| serde_json::json!({ "ok": true, "runtime": "ollama", "message": msg }))
                .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e }))
        } else {
            crate::cookbook_models::install_rbitnet_model(data_dir, model)
                .map(|msg| serde_json::json!({ "ok": true, "runtime": "rbitnet", "message": msg }))
                .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e }))
        };
        let status = if result.get("ok").and_then(|v| v.as_bool()) == Some(true) {
            "200 OK"
        } else {
            "502 Bad Gateway"
        };
        return Some(json_response(status, &result.to_string()));
    }

    if method == "POST" && matches!(path_only, "/api/cookbook/recipes/preview" | "/api/cookbook/recipes/import") {
        let bytes = body.unwrap_or_default();
        let importing = path_only.ends_with("/import");
        let result = if importing {
            crate::cookbook_recipes::import_recipe(data_dir, bytes)
        } else {
            crate::cookbook_recipes::shared_recipe(bytes)
        };
        let (status, payload) = match result {
            Ok(recipe) if importing => ("201 Created", serde_json::json!({"recipe": recipe})),
            Ok(recipe) => ("200 OK", serde_json::json!({
                "collision": crate::cookbook_recipes::profile_recipe(data_dir, &recipe.id).is_some(),
                "recipe": recipe,
                "requested_actions": serde_json::from_slice::<serde_json::Value>(bytes).ok()
                    .and_then(|value| value["actions"].as_array().cloned())
                    .unwrap_or_default().into_iter()
                    .filter_map(|action| action["type"].as_str().map(str::to_owned))
                    .collect::<Vec<_>>(),
            })),
            Err(err) if err.to_string() == "recipe_id_exists" => ("409 Conflict", serde_json::json!({"error": "recipe_id_exists"})),
            Err(err) => ("400 Bad Request", serde_json::json!({"error": err.to_string()})),
        };
        return Some(json_response(status, &payload.to_string()));
    }

    if method == "GET" && path_only == "/api/cookbook/recipes" {
        let q = query_str.unwrap_or("");
        let locale = crate::api_security::parse_query_param(q, "locale")
            .unwrap_or_else(|| "en".to_string());
        let category = crate::api_security::parse_query_param(q, "category");
        let tag = crate::api_security::parse_query_param(q, "tag");
        let search = crate::api_security::parse_query_param(q, "search");
        let loc = if locale.starts_with("fr") { "fr" } else { "en" };
        let recipes = crate::cookbook_recipes::filter_recipes(
            data_dir,
            category.as_deref(),
            tag.as_deref(),
            search.as_deref(),
            loc,
        );
        return Some(json_response(
            "200 OK",
            &serde_json::json!({ "recipes": recipes, "locale": loc }).to_string(),
        ));
    }

    if method == "GET" && path_only.starts_with("/api/cookbook/recipes/") {
        let q = query_str.unwrap_or("");
        let suffix = path_only.trim_start_matches("/api/cookbook/recipes/");
        let locale = crate::api_security::parse_query_param(q, "locale")
            .unwrap_or_else(|| "en".to_string());
        let loc = if locale.starts_with("fr") { "fr" } else { "en" };
        let is_context = suffix.ends_with("/context");
        let id = if is_context {
            suffix.trim_end_matches("/context").trim_end_matches('/')
        } else {
            suffix.trim_end_matches('/')
        };
        if id.is_empty() || id.contains('/') {
            return Some(json_response(
                "400 Bad Request",
                r#"{"error":"invalid_recipe_id"}"#,
            ));
        }
        let Some(recipe) = crate::cookbook_recipes::profile_recipe(data_dir, id) else {
            return Some(json_response("404 Not Found", r#"{"error":"recipe_not_found"}"#));
        };
        if !is_context || crate::cookbook_recipes::get_recipe(id).is_none() {
            return Some(json_response(
                "200 OK",
                &serde_json::json!({ "recipe": recipe, "locale": loc, "recommended_models": [] }).to_string(),
            ));
        }
        let snap = hardware_snapshot_json();
        let ram = snap
            .get("total_ram_gb")
            .and_then(|v| v.as_u64())
            .unwrap_or(16);
        let gpu = snap
            .get("gpu_hint")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let client = crate::cookbook_models::http_client();
        let local_runtimes =
            crate::cookbook_models::local_runtime_status(data_dir, &client, llm_router).await;
        let ollama_models: Vec<String> = local_runtimes
            .get("ollama")
            .and_then(|o| o.get("models"))
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default();
        let rbitnet_models: Vec<String> = local_runtimes
            .get("rbitnet")
            .and_then(|o| o.get("models"))
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default();
        let catalog = crate::cookbook_models::build_cookbook_catalog(llm_router).await;
        let mut providers_map = catalog.providers;
        let ollama_library = crate::cookbook_models::fetch_ollama_library(&client).await;
        crate::cookbook_models::inject_live_local_models(
            &mut providers_map,
            &ollama_library,
            &[],
        );
        crate::cookbook_models::inject_live_local_models(
            &mut providers_map,
            &ollama_models,
            &rbitnet_models,
        );
        let mut huggingface_local =
            crate::cookbook_models::fetch_huggingface_local_models(&client, ram, gpu).await;
        huggingface_local = huggingface_local
            .into_iter()
            .map(|e| {
                crate::cookbook_models::apply_local_install(e, &ollama_models, &rbitnet_models)
            })
            .collect();
        let routes = llm_router.routes_by_category();
        let (configured, suggestions) = cookbook_recommendations(
            &snap,
            &providers_map,
            &catalog.model_meta,
            &routes,
            &ollama_models,
            &rbitnet_models,
            &ollama_library,
        );
        let mut all_items = configured;
        all_items.extend(suggestions);
        all_items.extend(huggingface_local);
        let recommended = crate::cookbook_recipes::recommend_models_for_recipe(
            &recipe,
            &all_items,
            ram,
            8,
        );
        return Some(json_response(
            "200 OK",
            &serde_json::json!({
                "recipe": recipe,
                "locale": loc,
                "hardware": snap,
                "recommended_models": recommended,
            })
            .to_string(),
        ));
    }

    if method == "POST" && path_only == "/api/compare" {
        let Some(v) = parse_json_body(body) else {
            return Some(json_response(
                "400 Bad Request",
                r#"{"error":"missing_body","hint":"JSON body required"}"#,
            ));
        };
        let prompt = v
            .get("prompt")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim();
        if prompt.is_empty() {
            return Some(json_response(
                "400 Bad Request",
                r#"{"error":"missing_prompt"}"#,
            ));
        }
        let blind = v.get("blind").and_then(|x| x.as_bool()).unwrap_or(false);
        let models = v.get("models").and_then(|x| x.as_array()).cloned().unwrap_or_default();
        if models.is_empty() || models.len() > 6 {
            return Some(json_response(
                "400 Bad Request",
                r#"{"error":"models_required","hint":"1-6 entries with provider+model"}"#,
            ));
        }
        return Some(run_compare(llm_router, prompt, &models, blind).await);
    }

    if method == "POST" && path_only == "/api/research/deep" {
        let Some(v) = parse_json_body(body) else {
            return Some(json_response(
                "400 Bad Request",
                r#"{"error":"missing_body","hint":"JSON body required"}"#,
            ));
        };
        let topic = v
            .get("topic")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim();
        if topic.is_empty() {
            return Some(json_response(
                "400 Bad Request",
                r#"{"error":"missing_topic"}"#,
            ));
        }
        let max_steps = v
            .get("max_steps")
            .and_then(|x| x.as_u64())
            .unwrap_or(3)
            .clamp(1, 8) as u32;
        return Some(run_deep_research(llm_router, topic, max_steps).await);
    }

    if method == "POST" && path_only == "/api/research/deep/plan" {
        let Some(v) = parse_json_body(body) else {
            return Some(json_response(
                "400 Bad Request",
                r#"{"error":"missing_body"}"#,
            ));
        };
        let topic = v.get("topic").and_then(|x| x.as_str()).unwrap_or("").trim();
        if topic.is_empty() {
            return Some(json_response("400 Bad Request", r#"{"error":"missing_topic"}"#));
        }
        let max_steps = v
            .get("max_steps")
            .and_then(|x| x.as_u64())
            .unwrap_or(3)
            .clamp(1, 8) as u32;
        return Some(plan_deep_research(llm_router, topic, max_steps).await);
    }

    if method == "POST" && path_only == "/api/research/deep/step" {
        let Some(v) = parse_json_body(body) else {
            return Some(json_response(
                "400 Bad Request",
                r#"{"error":"missing_body"}"#,
            ));
        };
        let topic = v.get("topic").and_then(|x| x.as_str()).unwrap_or("").trim();
        let question = v.get("question").and_then(|x| x.as_str()).unwrap_or("").trim();
        if topic.is_empty() || question.is_empty() {
            return Some(json_response(
                "400 Bad Request",
                r#"{"error":"missing_topic_or_question"}"#,
            ));
        }
        let step = v.get("step").and_then(|x| x.as_u64()).unwrap_or(1) as u32;
        let total_steps = v
            .get("total_steps")
            .and_then(|x| x.as_u64())
            .unwrap_or(1)
            .clamp(1, 8) as u32;
        return Some(
            run_research_step(llm_router, topic, question, step, total_steps).await,
        );
    }

    if method == "POST" && path_only == "/api/research/deep/synthesize" {
        let Some(v) = parse_json_body(body) else {
            return Some(json_response(
                "400 Bad Request",
                r#"{"error":"missing_body"}"#,
            ));
        };
        let topic = v.get("topic").and_then(|x| x.as_str()).unwrap_or("").trim();
        if topic.is_empty() {
            return Some(json_response("400 Bad Request", r#"{"error":"missing_topic"}"#));
        }
        let sections = v.get("sections").and_then(|x| x.as_array()).cloned().unwrap_or_default();
        return Some(synthesize_research_report(llm_router, topic, &sections).await);
    }

    None
}

fn hardware_snapshot_json() -> serde_json::Value {
    let total_ram_gb = crate::cookbook_models::detect_host_ram_gb();
    let vram_mb = crate::cookbook_models::detect_vram_mb();
    serde_json::json!({
        "total_ram_gb": total_ram_gb,
        "vram_mb": vram_mb,
        "gpu_hint": crate::cookbook_models::resolve_gpu_hint(),
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "hint": "Set AKASHA_HOST_RAM_GB for RAM; AKASHA_COOKBOOK_GPU_HINT overrides GPU auto-detect"
    })
}

fn cookbook_recommendations(
    hw: &serde_json::Value,
    providers_map: &HashMap<String, Vec<String>>,
    provider_meta: &HashMap<String, HashMap<String, serde_json::Value>>,
    routes: &HashMap<String, TaskTypeConfig>,
    ollama_models: &[String],
    rbitnet_models: &[String],
    ollama_library: &[String],
) -> (Vec<serde_json::Value>, Vec<serde_json::Value>) {
    let ram = hw.get("total_ram_gb").and_then(|v| v.as_u64()).unwrap_or(8);
    let gpu = hw
        .get("gpu_hint")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let library_set: HashSet<String> = ollama_library.iter().cloned().collect();
    let configured = crate::cookbook_models::configured_model_entries(
        providers_map,
        routes,
        ram,
        gpu,
        provider_meta,
        ollama_models,
        rbitnet_models,
        &library_set,
    );
    let seen: HashSet<String> = configured
        .iter()
        .filter_map(|e| {
            let p = e.get("provider")?.as_str()?;
            let m = e.get("model")?.as_str()?;
            Some(format!("{p}/{m}"))
        })
        .collect();
    let suggestions = hardware_suggestions(hw, ram, gpu, provider_meta, &seen, ollama_models, rbitnet_models);
    (configured, suggestions)
}

fn hardware_suggestions(
    hw: &serde_json::Value,
    ram: u64,
    _gpu: &str,
    provider_meta: &HashMap<String, HashMap<String, serde_json::Value>>,
    already: &HashSet<String>,
    ollama_models: &[String],
    rbitnet_models: &[String],
) -> Vec<serde_json::Value> {
    let gpu = hw
        .get("gpu_hint")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let mut raw = Vec::new();
    if ram >= 32 {
        raw.push(serde_json::json!({
            "id": "rbitnet-7b",
            "label": "Rbitnet / BitNet ~7B (local)",
            "provider": "bitnet",
            "model": "default",
            "fit_score": 0.92,
            "source": "suggestion",
            "notes": "Configure bitnet.base_url in llm_router.yaml; see Rbitnet/docs/USAGE.md"
        }));
    } else if ram >= 16 {
        raw.push(serde_json::json!({
            "id": "embedded",
            "label": "Akasha embedded Qwen3 0.6B",
            "provider": "akasha_embedded",
            "model": "default",
            "fit_score": 0.95,
            "source": "suggestion",
            "notes": "Zero-config; already bundled"
        }));
    } else {
        raw.push(serde_json::json!({
            "id": "embedded",
            "label": "Akasha embedded (recommended)",
            "provider": "akasha_embedded",
            "model": "default",
            "fit_score": 0.98,
            "source": "suggestion",
            "notes": "Best fit for ≤16GB RAM"
        }));
        raw.push(serde_json::json!({
            "id": "cloud-fallback",
            "label": "OpenRouter / OpenAI API",
            "provider": "openrouter",
            "model": "gpt-4o-mini",
            "fit_score": 0.70,
            "source": "suggestion",
            "notes": "Offload inference when local RAM is limited"
        }));
    }
    raw.into_iter()
        .filter(|e| {
            let p = e.get("provider").and_then(|v| v.as_str()).unwrap_or("");
            let m = e.get("model").and_then(|v| v.as_str()).unwrap_or("");
            !already.contains(&format!("{p}/{m}"))
        })
        .map(|e| {
            crate::cookbook_models::apply_local_install(
                crate::cookbook_models::attach_model_details(
                    crate::cookbook_models::enrich_cookbook_entry(e),
                    ram,
                    gpu,
                    provider_meta,
                ),
                ollama_models,
                rbitnet_models,
            )
        })
        .collect()
}

async fn run_compare(
    llm_router: &Arc<akasha_llm::LLMRouter>,
    prompt: &str,
    models: &[serde_json::Value],
    blind: bool,
) -> String {
    let mut entries: Vec<(String, String, String)> = Vec::new();
    for (i, m) in models.iter().enumerate() {
        let provider = m.get("provider").and_then(|x| x.as_str()).unwrap_or("").trim();
        let model = m.get("model").and_then(|x| x.as_str()).unwrap_or("").trim();
        if provider.is_empty() || model.is_empty() {
            return json_response(
                "400 Bad Request",
                r#"{"error":"invalid_model_entry","hint":"each model needs provider and model"}"#,
            );
        }
        let label = if blind {
            format!("Model {}", (b'A' + (i as u8).min(25)) as char)
        } else {
            format!("{provider}/{model}")
        };
        entries.push((label, provider.to_string(), model.to_string()));
    }

    if compare_uses_embedded(&entries) {
        #[cfg(feature = "embedded")]
        {
            if let Err(e) = llm_router.embedded_preload() {
                tracing::warn!(error = %e, "compare: embedded preload failed");
            }
        }
    }

    let mut results = Vec::new();
    for (label, provider, model) in &entries {
        let route = akasha_llm::config::RouteEntry {
            provider: provider.clone(),
            model: model.clone(),
            config: None,
        };
        let req = CompletionRequest {
            require_tool: false,
            conversation: None,
            tools: None,
            prompt: prompt.to_string(),
            max_tokens: Some(compare_max_tokens_for_provider(provider)),
            temperature: Some(0.7),
            preferred_task_type: None,
            system_prompt: Some(
                "Answer the user prompt directly. Be concise unless the question requires detail."
                    .to_string(),
            ),
            image_data_urls: None,
            top_p: None,
            top_k: None,
            frequency_penalty: None,
            presence_penalty: None,
            repeat_penalty: None,
            num_ctx: None,
            num_gpu: None,
            thinking_level: None,
        };
        let timeout = compare_timeout_for_provider(provider);
        let started = std::time::Instant::now();
        let outcome = match tokio::time::timeout(timeout, llm_router.complete_for_entry(&req, &route)).await {
            Ok(Ok(resp)) => {
                let latency_ms = resp
                    .total_duration_ns
                    .map(|ns| ns / 1_000_000)
                    .unwrap_or_else(|| started.elapsed().as_millis() as u64);
                let (prompt_tokens, completion_tokens) = resp
                    .usage
                    .as_ref()
                    .map(|u| (u.prompt_tokens, u.completion_tokens))
                    .unwrap_or((0, 0));
                serde_json::json!({
                "label": label,
                "provider": if blind { serde_json::Value::Null } else { serde_json::json!(provider) },
                "model": if blind { serde_json::Value::Null } else { serde_json::json!(model) },
                "text": resp.text,
                "latency_ms": latency_ms,
                "prompt_tokens": prompt_tokens,
                "completion_tokens": completion_tokens,
                "cost_usd": resp.cost_usd,
                "model_used": resp.model_used,
                "ok": true
            })
            }
            Ok(Err(e)) => serde_json::json!({
                "label": label,
                "error": e,
                "ok": false
            }),
            Err(_) => serde_json::json!({
                "label": label,
                "error": format!("timeout after {}s", timeout.as_secs()),
                "ok": false
            }),
        };
        results.push(outcome);
    }

    // A single-model run has nothing to compare. Return its answer immediately.
    if results.len() == 1 {
        return json_response(
            "200 OK",
            &serde_json::json!({
                "prompt": prompt,
                "blind": blind,
                "results": results,
                "synthesis": ""
            })
            .to_string(),
        );
    }

    let synthesis_prompt = format!(
        "The user asked:\n{prompt}\n\nHere are {} model answers (labels may be blind):\n{}\n\nWrite a short synthesis: agreements, disagreements, and which label seems best and why.",
        results.len(),
        results
            .iter()
            .filter_map(|r| {
                let label = r.get("label")?.as_str()?;
                let text = r.get("text").and_then(|t| t.as_str()).unwrap_or("[error]");
                Some(format!("--- {label} ---\n{text}"))
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    let synth_req = CompletionRequest {
        require_tool: false,
        conversation: None,
        tools: None,
        prompt: synthesis_prompt,
        max_tokens: Some(800),
        temperature: Some(0.4),
        preferred_task_type: Some("utility".to_string()),
        system_prompt: Some("You compare model outputs fairly.".to_string()),
        image_data_urls: None,
        top_p: None,
        top_k: None,
        frequency_penalty: None,
        presence_penalty: None,
        repeat_penalty: None,
        num_ctx: None,
        num_gpu: None,
        thinking_level: None,
    };
    let synthesis = match tokio::time::timeout(
        std::time::Duration::from_secs(60),
        llm_router.complete(&synth_req),
    )
    .await
    {
        Ok(Ok(r)) => r.text,
        _ => String::new(),
    };

    json_response(
        "200 OK",
        &serde_json::json!({
            "prompt": prompt,
            "blind": blind,
            "results": results,
            "synthesis": synthesis
        })
        .to_string(),
    )
}

async fn plan_deep_research(
    llm_router: &Arc<akasha_llm::LLMRouter>,
    topic: &str,
    max_steps: u32,
) -> String {
    let sub_questions = research_plan_subquestions(llm_router, topic, max_steps).await;
    json_response(
        "200 OK",
        &serde_json::json!({
            "topic": topic,
            "max_steps": max_steps,
            "sub_questions": sub_questions
        })
        .to_string(),
    )
}

async fn research_plan_subquestions(
    llm_router: &Arc<akasha_llm::LLMRouter>,
    topic: &str,
    max_steps: u32,
) -> Vec<String> {
    let plan_prompt = format!(
        "Research topic: {topic}\n\nProduce a JSON array of {max_steps} search sub-questions (strings only, no markdown). Example: [\"q1\",\"q2\"]"
    );
    let plan_req = CompletionRequest {
        require_tool: false,
        conversation: None,
        tools: None,
        prompt: plan_prompt,
        max_tokens: Some(512),
        temperature: Some(0.3),
        preferred_task_type: Some("research".to_string()),
        system_prompt: Some("Output valid JSON array only.".to_string()),
        image_data_urls: None,
        top_p: None,
        top_k: None,
        frequency_penalty: None,
        presence_penalty: None,
        repeat_penalty: None,
        num_ctx: None,
        num_gpu: None,
        thinking_level: None,
    };
    let sub_questions: Vec<String> = match llm_router.complete(&plan_req).await {
        Ok(r) => {
            if let Ok(arr) = serde_json::from_str::<Vec<String>>(&r.text.trim()) {
                arr
            } else if let Some(start) = r.text.find('[') {
                if let Some(end) = r.text.rfind(']') {
                    serde_json::from_str(&r.text[start..=end]).unwrap_or_default()
                } else {
                    vec![topic.to_string()]
                }
            } else {
                vec![topic.to_string()]
            }
        }
        Err(_) => vec![topic.to_string()],
    };
    sub_questions
        .into_iter()
        .take(max_steps as usize)
        .collect()
}

async fn run_research_step(
    llm_router: &Arc<akasha_llm::LLMRouter>,
    topic: &str,
    question: &str,
    step: u32,
    total_steps: u32,
) -> String {
    let step_prompt = format!(
        "Research topic: {topic}\n\nResearch step {step}/{total_steps} — answer this sub-question with structured notes and cite sources as [Source: title — url] when you infer them from general knowledge:\n\n{question}"
    );
    let req = CompletionRequest {
        require_tool: false,
        conversation: None,
        tools: None,
        prompt: step_prompt,
        max_tokens: Some(1200),
        temperature: Some(0.5),
        preferred_task_type: Some("research".to_string()),
        system_prompt: None,
        image_data_urls: None,
        top_p: None,
        top_k: None,
        frequency_penalty: None,
        presence_penalty: None,
        repeat_penalty: None,
        num_ctx: None,
        num_gpu: None,
        thinking_level: None,
    };
    let body = match llm_router.complete(&req).await {
        Ok(r) => r.text,
        Err(e) => format!("(step failed: {e})"),
    };
    json_response(
        "200 OK",
        &serde_json::json!({
            "step": step,
            "question": question,
            "body": body
        })
        .to_string(),
    )
}

async fn synthesize_research_report(
    llm_router: &Arc<akasha_llm::LLMRouter>,
    topic: &str,
    sections: &[serde_json::Value],
) -> String {
    let report_prompt = format!(
        "Write a markdown research report on: {topic}\n\nUse these sections:\n{}",
        sections
            .iter()
            .filter_map(|s| {
                let q = s.get("question")?.as_str()?;
                let b = s.get("body")?.as_str()?;
                Some(format!("## {q}\n{b}"))
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    let report_req = CompletionRequest {
        require_tool: false,
        conversation: None,
        tools: None,
        prompt: report_prompt,
        max_tokens: Some(2048),
        temperature: Some(0.4),
        preferred_task_type: Some("research".to_string()),
        system_prompt: Some(
            "Produce a clear markdown report with ## headings, bullet points, and a ## Sources section."
                .to_string(),
        ),
        image_data_urls: None,
        top_p: None,
        top_k: None,
        frequency_penalty: None,
        presence_penalty: None,
        repeat_penalty: None,
        num_ctx: None,
        num_gpu: None,
        thinking_level: None,
    };
    let report_md = match llm_router.complete(&report_req).await {
        Ok(r) => r.text,
        Err(e) => format!("# Research report\n\n(report synthesis failed: {e})"),
    };
    json_response(
        "200 OK",
        &serde_json::json!({
            "topic": topic,
            "report_markdown": report_md
        })
        .to_string(),
    )
}

async fn run_deep_research(
    llm_router: &Arc<akasha_llm::LLMRouter>,
    topic: &str,
    max_steps: u32,
) -> String {
    let sub_questions = research_plan_subquestions(llm_router, topic, max_steps).await;

    let mut sections = Vec::new();
    for (i, q) in sub_questions.iter().enumerate() {
        let step = i as u32 + 1;
        let step_prompt = format!(
            "Research step {step}/{max_steps} — answer this sub-question with structured notes and cite sources as [Source: title — url] when you infer them from general knowledge:\n\n{q}"
        );
        let req = CompletionRequest {
            require_tool: false,
            conversation: None,
            tools: None,
            prompt: step_prompt,
            max_tokens: Some(1200),
            temperature: Some(0.5),
            preferred_task_type: Some("research".to_string()),
            system_prompt: None,
            image_data_urls: None,
            top_p: None,
            top_k: None,
            frequency_penalty: None,
            presence_penalty: None,
            repeat_penalty: None,
            num_ctx: None,
            num_gpu: None,
            thinking_level: None,
        };
        let body = match llm_router.complete(&req).await {
            Ok(r) => r.text,
            Err(e) => format!("(step failed: {e})"),
        };
        sections.push(serde_json::json!({
            "step": step,
            "question": q,
            "body": body
        }));
    }

    let report_prompt = format!(
        "Write a markdown research report on: {topic}\n\nUse these sections:\n{}",
        sections
            .iter()
            .filter_map(|s| {
                let q = s.get("question")?.as_str()?;
                let b = s.get("body")?.as_str()?;
                Some(format!("## {q}\n{b}"))
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    let report_req = CompletionRequest {
        require_tool: false,
        conversation: None,
        tools: None,
        prompt: report_prompt,
        max_tokens: Some(2048),
        temperature: Some(0.4),
        preferred_task_type: Some("research".to_string()),
        system_prompt: Some(
            "Produce a clear markdown report with ## headings, bullet points, and a ## Sources section."
                .to_string(),
        ),
        image_data_urls: None,
        top_p: None,
        top_k: None,
        frequency_penalty: None,
        presence_penalty: None,
        repeat_penalty: None,
        num_ctx: None,
        num_gpu: None,
        thinking_level: None,
    };
    let report_md = match llm_router.complete(&report_req).await {
        Ok(r) => r.text,
        Err(e) => format!("# Research report\n\n(report synthesis failed: {e})"),
    };

    json_response(
        "200 OK",
        &serde_json::json!({
            "topic": topic,
            "max_steps": max_steps,
            "sections": sections,
            "report_markdown": report_md
        })
        .to_string(),
    )
}
