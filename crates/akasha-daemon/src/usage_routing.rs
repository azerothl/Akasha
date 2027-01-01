//! Pick a model once per user task. This affects model choice only, never
//! permissions, agent assignment or the tools exposed to the worker.
use akasha_llm::{config::RouteEntry, LLMRouter};
use regex::Regex;
use std::{path::Path, sync::LazyLock, time::Duration};

pub(crate) fn classify(
    agent: &str,
    task: &str,
    request: &str,
    source: bool,
    studio: bool,
) -> &'static str {
    if studio {
        return "studio";
    }
    if matches!(
        agent,
        "code" | "architect" | "frontend" | "backend" | "integration"
    ) || task == "code_generation"
    {
        return "code_generation";
    }
    if source || agent == "documentalist" {
        return "document";
    }
    if matches!(agent, "search" | "research") || matches!(task, "research" | "scientific_analysis")
    {
        return "research";
    }
    if matches!(agent, "creative" | "technical_writer") || task == "creative_writing" {
        return "creative_writing";
    }
    // Only classify the current instruction, never system prompts, quoted
    // attachment data or earlier messages in the same conversation.
    static DOCUMENT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)\b(?:résume|analyse|lis|synthétise|summari[sz]e|read|analy[sz]e)\s+(?:ce|cet|le|la|mon|ma|the|this|my)\s+(?:document|fichier|rapport|pdf|contrat|file|report|contract)\b"
    ).unwrap()
    });
    static SEARCH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)\b(?:cherche|recherche|vérifie sur|search for|look up|find sources|web_search|sur (?:le web|internet)|sources? récentes?|météo|actualités|latest news)\b"
    ).unwrap()
    });
    static CODE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)\b(?:débogue|debug|refactor(?:ise)?|implément[er]+|code[- ]moi|(?:écris|génère|corrige|crée|écrire|générer|write|generate|fix|implement)\s+(?:moi\s+)?(?:(?:un|une|le|la|du|ce|cette|mon|ma|a|an|the|this|my)\s+)?(?:script|fonction|function|programme?|code|bug|classe?|requête sql|test unitaire))\b"
    ).unwrap()
    });
    static WRITE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)\b(?:rédige|reformule|réécris|compose|rewrite|draft|(?:écris|invente|write|tell)\s+(?:(?:une?|le|la|a|an|the)\s+)?(?:poème|poem|récit|histoire|story|texte|text|article|courriel|e-?mail|lettre|letter|chanson|song))\b"
    ).unwrap()
    });
    if DOCUMENT.is_match(request) {
        "document"
    } else if SEARCH.is_match(request) {
        "research"
    } else if CODE.is_match(request) {
        "code_generation"
    } else if WRITE.is_match(request) {
        "creative_writing"
    } else {
        "conversation"
    }
}

pub(crate) struct Plan {
    pub usage: &'static str,
    pub preference: Option<RouteEntry>,
    pub manual: bool,
}
impl Plan {
    pub fn target(&self) -> Option<(String, String)> {
        self.preference
            .as_ref()
            .map(|r| (r.provider.clone(), r.model.clone()))
    }
}

fn category(usage: &str) -> &str {
    match usage {
        "document" => "documentalist",
        "quick" => "conversation",
        other => other,
    }
}

fn context(r: &RouteEntry, router: &LLMRouter, task: &str) -> u64 {
    r.config
        .as_ref()
        .and_then(|c| c["num_ctx"].as_u64())
        .or_else(|| {
            router
                .ollama_windows_for_task(task)
                .into_iter()
                .find(|(model, _)| model == &r.model)
                .and_then(|(_, ctx)| ctx.map(u64::from))
        })
        .unwrap_or(0)
}

// Never probe remote hosts to classify a turn. A failed metadata probe is
// inconclusive: the configured chain still gets its normal chance to run.
struct Inventory {
    tags: serde_json::Value,
    running: Option<serde_json::Value>,
}

async fn inventory(router: &LLMRouter, prefer_loaded: bool) -> Option<Inventory> {
    let url = router
        .ollama_base_url()
        .filter(|s| akasha_core::privacy::loopback_url(s))?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let fetch = |path| {
        let request = client.get(format!("{}/api/{path}", url.trim_end_matches('/')));
        tokio::time::timeout(
            Duration::from_millis(220),
            crate::usage_models::metadata(request),
        )
    };
    let (tags, running) = tokio::join!(fetch("tags"), async {
        if prefer_loaded {
            fetch("ps").await.ok().flatten()
        } else {
            None
        }
    });
    let tags = tags.ok()??;
    tags["models"].as_array()?;
    Some(Inventory { tags, running })
}

fn available<'a>(tags: &'a serde_json::Value, model: &str) -> Option<&'a serde_json::Value> {
    tags["models"].as_array()?.iter().find(|row| {
        let name = row["name"]
            .as_str()
            .or_else(|| row["model"].as_str())
            .unwrap_or_default();
        name.trim_end_matches(":latest") == model.trim_end_matches(":latest")
            && crate::usage_models::local(row)
    })
}

// Avoid a cold load for a short request. Among models in the same residency
// state, prefer the smaller weights. Only already configured models compete.
fn quick_rank(inventory: &Inventory, model: &str) -> (bool, u64) {
    let cold = inventory
        .running
        .as_ref()
        .is_some_and(|ps| available(ps, model).is_none());
    let bytes = available(&inventory.tags, model)
        .and_then(|m| m["size"].as_u64())
        .unwrap_or(u64::MAX);
    (cold, bytes)
}

pub(crate) async fn plan(router: &LLMRouter, data: &Path, usage: &'static str, task: &str) -> Plan {
    let routes = router.routes_by_category();
    let entries = |name: &str| {
        routes
            .get(name)
            .into_iter()
            .flat_map(|route| route.primary.iter().chain(route.fallback.iter()))
    };
    let manual = crate::usage_models::selection(data, usage)
        .filter(|r| router.is_provider_registered(&r.provider))
        .filter(|r| r.provider != "openrouter_free" || router.free_mode_enabled());
    let mut automatic = Plan {
        usage,
        preference: None,
        manual: false,
    };
    let specialized = category(usage);
    let primary = routes.get(task).and_then(|route| route.primary.as_ref());
    let use_specialist = specialized != task
        && !matches!(usage, "conversation" | "quick")
        && routes
            .get(specialized)
            .and_then(|r| r.primary.as_ref())
            .is_some_and(|r| matches!(r.provider.as_str(), "ollama" | "bitnet"));
    let source = if use_specialist { specialized } else { task };
    let mut choices = entries(source)
        .filter(|r| {
            r.provider == "ollama" && !r.model.ends_with(":cloud") && !r.model.ends_with("-cloud")
        })
        .collect::<Vec<_>>();
    if !router.fallback_enabled() && !router.free_mode_enabled() {
        choices.retain(|route| routes.get(source).and_then(|r| r.primary.as_ref()) == Some(*route));
    }
    // With only the primary conversation route there is nothing to rank.
    // Leave selection to the normal router, including its per-call consent
    // check. A manual selection or any alternative still needs the inventory.
    if task == "conversation"
        && manual.is_none()
        && !use_specialist
        && !router.free_mode_enabled()
        && choices.len() == 1
        && primary == choices.first().copied()
        && routes
            .get(task)
            .is_some_and(|route| route.fallback.is_empty())
    {
        return automatic;
    }
    let inventory =
        if !choices.is_empty() || manual.as_ref().is_some_and(|r| r.provider == "ollama") {
            inventory(
                router,
                usage == "quick" && manual.is_none() && choices.len() > 1,
            )
            .await
        } else {
            None
        };
    let tags = inventory.as_ref().map(|list| &list.tags);
    if let Some(mut choice) = manual {
        if choice.provider != "ollama"
            || tags
                .as_ref()
                .is_none_or(|t| available(t, &choice.model).is_some())
        {
            if let Some(route) = entries(source)
                .chain(entries(task))
                .find(|r| r.provider == choice.provider && r.model == choice.model)
            {
                choice.config = route.config.clone();
            } else if choice.provider == "ollama" {
                choice.config = router
                    .window_for_new_ollama_route(&choice.model)
                    .map(|window| serde_json::json!({"num_ctx": window}));
            }
            return Plan {
                usage,
                preference: Some(choice),
                manual: true,
            };
        }
    }

    // Only promote configured local alternatives. Never opt a user into an
    // additional remote service or a paid fallback via the heuristic.
    let Some(inventory) = inventory else {
        return automatic;
    };
    if !router.is_ollama_registered() || choices.is_empty() {
        return automatic;
    }
    if !use_specialist
        && !router.free_mode_enabled()
        && primary.is_some_and(|r| r.provider != "ollama")
    {
        return automatic;
    }
    choices.retain(|r| available(&inventory.tags, &r.model).is_some());
    if choices.is_empty() {
        return automatic;
    }
    let metrics = router.metrics().list();
    let mut selected = choices[0];
    let score = |r: &RouteEntry| {
        let recent = metrics.get(&format!("{}::{}", r.provider, r.model));
        let failure = recent
            .filter(|m| m.last_failure > m.last_success)
            .and_then(|m| m.last_failure)
            .is_some_and(|at| chrono::Utc::now().signed_duration_since(at).num_seconds() < 60);
        let weight = match usage {
            "quick" => quick_rank(&inventory, &r.model),
            "document" | "research" => (false, u64::MAX - context(r, router, source)),
            _ => (false, 0),
        };
        (failure, weight)
    };
    for choice in choices.iter().skip(1) {
        if score(choice) < score(selected) {
            selected = choice;
        }
    }
    automatic.preference = Some(selected.clone());
    automatic
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roles_sources_and_user_intent() {
        for (msg, key) in [
            (
                "Écris un script Python pour classer les dates",
                "code_generation",
            ),
            ("Rédige un poème", "creative_writing"),
            ("Résume ce rapport", "document"),
            ("Quel est le code postal de Lille ?", "conversation"),
            ("Cherche sur le web le dernier communiqué", "research"),
        ] {
            assert_eq!(classify("ask", "conversation", msg, false, false), key);
            assert_eq!(
                classify("ask", "conversation", msg, true, false),
                "document"
            );
            assert_eq!(
                classify("code", "code_generation", msg, false, true),
                "studio"
            );
        }
        assert_eq!(
            classify("code", "conversation", "Rédige une histoire", true, false),
            "code_generation"
        );
    }
    #[tokio::test]
    async fn sole_conversation_route_needs_no_inventory() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let data = tempfile::tempdir().unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        for alternatives in [false, true] {
            let config = serde_json::json!({
                "providers": {"ollama": {"base_url": url}},
                "global": {"enable_fallback": true},
                "task_types": {"conversation": {
                    "primary": {"provider": "ollama", "model": "alpha"},
                    "fallback": if alternatives {
                        vec![serde_json::json!({"provider":"ollama", "model":"beta"})]
                    } else { vec![] }
                }}
            });
            let router = LLMRouter::new(serde_json::from_value(config).unwrap());
            let route = plan(&router, data.path(), "conversation", "conversation").await;
            assert_eq!(listener.accept().is_ok(), alternatives);
            // An unresponsive inventory must preserve the configured route.
            assert!(!route.manual && route.preference.is_none());
            assert_eq!(
                router
                    .primary_route_for_task_type("conversation")
                    .unwrap()
                    .1,
                "alpha"
            );
        }
    }

    #[test]
    fn quick_prefers_warm_then_smallest_available() {
        let mut inventory = Inventory {
            tags: serde_json::json!({"models":[{"name":"small","size":2},{"name":"large","size":9}]}),
            running: None,
        };
        assert!(quick_rank(&inventory, "small") < quick_rank(&inventory, "large"));
        inventory.running = Some(serde_json::json!({"models":[{"name":"large:latest"}]}));
        assert!(quick_rank(&inventory, "large") < quick_rank(&inventory, "small"));
        inventory.running = Some(inventory.tags.clone());
        assert!(quick_rank(&inventory, "small") < quick_rank(&inventory, "large"));
    }

    #[test]
    fn alias_and_remote_models() {
        let tags = serde_json::json!({"models":[{"name":"foo:latest"},{"name":"proxy","remote_host":"https://example.invalid"}]});
        assert!(available(&tags, "foo").is_some());
        assert!(available(&tags, "proxy").is_none());
        assert!(available(&tags, "missing").is_none());
    }
}
