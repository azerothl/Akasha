//! Akasha Daemon - Core runtime loop with healthcheck and spec loading

use akasha_core::{load_specs, Specs};
use akasha_store::{ImmutableLog, MetricsEvent, MetricsStore, TaskStore};
use akasha_vault::Vault;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket};
use tokio::sync::{mpsc, RwLock};
use futures_util::future::Either;
use tracing::{error, info, warn, Instrument};

use crate::agents::{run_progress_subscriber, MainAgent, Orchestrator, OrchestratorTask, TaskPersistenceMsg};
use crate::api::{handle_api, new_agent_profile_cache, new_events_cache, new_progress_cache, new_human_input_store, new_steering_queue_store, new_process_registry, new_task_completion_registry, new_task_workspace_store, new_update_check_cache, parse_content_length, parse_request, run_delegation_handler, run_message_via_llm, run_update_check_once, RestartTx};
use crate::studio::new_studio_disk_root_registry;
use crate::studio_worktree::new_studio_worktree_registry;
use crate::memory::ShortTermStore;
use crate::memory_actor::start_memory_actor;
use crate::health::{HealthState, HealthStatus};
use crate::latency::env_usize;
use akasha_store::TaskStatus;
use uuid::Uuid;

const HEALTHCHECK_INTERVAL_SECS: u64 = 5;
const DEFAULT_PORT: u16 = 3876;

// #region agent log
fn agent_debug_log_daemon(location: &str, message: &str, hypothesis_id: &str, data: serde_json::Value) {
    let payload = serde_json::json!({
        "sessionId": "0d82aa",
        "timestamp": chrono::Utc::now().timestamp_millis(),
        "location": location,
        "message": message,
        "hypothesisId": hypothesis_id,
        "data": data,
    });
    let log_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../debug-0d82aa.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
    {
        use std::io::Write;
        let _ = writeln!(f, "{}", payload);
    }
}
// #endregion

fn is_recoverable_direct_agent(agent: &str) -> bool {
    // Only re-queue lightweight chat tasks — not studio/orchestrator specialists (would flood conv_rx).
    agent == "conversation" || agent == "llm"
}

/// Fail stale pending/running chat tasks after daemon restart (in-memory conv queue is lost).
fn recover_orphaned_conversation_tasks(store_path: PathBuf) {
    tokio::spawn(async move {
        let Ok(store) = TaskStore::open(store_path.as_path()) else {
            return;
        };
        let Ok(candidates) = store.get_pending_or_running() else {
            return;
        };
        let stale_fail_age = chrono::Duration::minutes(5);
        let now = chrono::Utc::now();
        for task in candidates {
            if task.parent_task_id.is_some() || !is_recoverable_direct_agent(&task.assigned_agent) {
                continue;
            }
            let age = now.signed_duration_since(task.created_at);
            if age <= stale_fail_age {
                continue;
            }
            let _ = store.update_status(task.id, TaskStatus::Failed);
            let _ = store.insert_event(
                task.id,
                "task_failed",
                Some(&serde_json::json!({
                    "reason": "stale_pending_on_startup",
                    "message": "Tâche interrompue (daemon redémarré). Renvoyez votre message."
                })),
                &now.to_rfc3339(),
            );
            // #region agent log
            agent_debug_log_daemon(
                "daemon.rs:recover_orphaned",
                "fail_stale_pending_task",
                "D",
                serde_json::json!({ "task_id": task.id.to_string(), "age_secs": age.num_seconds() }),
            );
            // #endregion
        }
    });
}

// Local Studio runs and reviews share the same limited worker pool. Allow a
// queued project to wait through several rounds without raising concurrency
// or spending any of its inference budget.
fn root_slot_wait(session: &str) -> std::time::Duration {
    let studio = session.starts_with("code-studio-") || session.starts_with("studio-kanban-");
    std::time::Duration::from_secs(if studio { 600 } else { 120 })
}

#[test]
fn studio_queue_wait_is_separate_from_chat() {
    assert_eq!(root_slot_wait("code-studio-project").as_secs(), 600);
    assert_eq!(root_slot_wait("studio-kanban-review").as_secs(), 600);
    assert_eq!(root_slot_wait("chat").as_secs(), 120);
}

fn fail_task_on_worker_slot_timeout(
    store_path: &std::path::Path,
    task_id: Uuid,
    reason: &str,
) {
    if let Ok(store) = TaskStore::open(store_path) {
        let _ = store.update_status(task_id, TaskStatus::Failed);
        let _ = store.insert_event(
            task_id,
            "task_failed",
            Some(&serde_json::json!({
                "reason": reason,
                "message": "Trop de tâches en parallèle — réessayez dans quelques instants."
            })),
            &chrono::Utc::now().to_rfc3339(),
        );
    }
}

fn bind_api_listener(port: u16) -> std::io::Result<TcpListener> {
    let host = std::env::var("AKASHA_BIND").unwrap_or_else(|_| "127.0.0.1".to_string());
    let host = host.trim();
    let host = if host.is_empty() { "127.0.0.1" } else { host };
    let addr = format!("{host}:{port}").parse().map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("invalid listen addr {host}:{port}: {e}"),
        )
    })?;
    let socket = TcpSocket::new_v4()?;
    // Windows: allow immediate rebind after shutdown even with many recent connections (TIME_WAIT).
    socket.set_reuseaddr(true)?;
    socket.bind(addr)?;
    socket.listen(1024)
}

fn log_bind_port_failure(port: u16, err: &std::io::Error) {
    let bind_host = std::env::var("AKASHA_BIND").unwrap_or_else(|_| "127.0.0.1".to_string());
    let addr_in_use = matches!(err.kind(), std::io::ErrorKind::AddrInUse);
    #[cfg(windows)]
    let win_addr_in_use = err.raw_os_error() == Some(10048);
    #[cfg(not(windows))]
    let win_addr_in_use = false;
    let likely_port_taken = addr_in_use || win_addr_in_use;

    error!(
        error = %err,
        port = port,
        bind = %bind_host,
        "Impossible d'écouter sur le port (API + santé). Le port est peut-être déjà utilisé par une autre instance du daemon."
    );
    if likely_port_taken {
        error!(
            port = port,
            "Si une ancienne instance tourne encore : exécutez « akasha stop » puis relancez (ou « akasha start --foreground »). \
             Sous Windows : « Get-NetTCPConnection -LocalPort {port} -State Listen » pour voir le PID, puis arrêtez ce processus. \
             Pour utiliser un autre port : définissez AKASHA_PORT (et le même port côté clients : UI Tauri, Code Studio / VITE_DAEMON_URL). \
             Pour le Companion ESP32 sur le LAN : AKASHA_BIND=0.0.0.0."
        );
    }
    eprintln!(
        "Akasha : échec du bind sur {bind_host}:{port} — {err}\n\
         → Une autre instance écoute peut-être déjà sur ce port. Essayez : akasha stop\n\
         → Ou changez de port : AKASHA_PORT=<port> puis relancez le daemon et les clients.\n\
         → Companion LAN : AKASHA_BIND=0.0.0.0 (défaut 127.0.0.1 uniquement).\n\
         → Windows (PID) : Get-NetTCPConnection -LocalPort {port} -State Listen"
    );
}

fn log_upgrade_heritage_reminder(data_dir: &std::path::Path) {
    let marker = data_dir.join(".daemon-version");
    let current = env!("CARGO_PKG_VERSION");
    match std::fs::read_to_string(&marker) {
        Ok(prev) => {
            let prev_trimmed = prev.trim();
            if !prev_trimmed.is_empty() && prev_trimmed != current {
                info!(
                    previous_version = prev_trimmed,
                    current_version = current,
                    "Daemon version changed; heritage reminder: review migrations and memory continuity notes."
                );
            }
        }
        Err(_) => {
            // First run or marker missing: nothing to compare.
        }
    }
    if let Err(e) = std::fs::write(&marker, format!("{current}\n")) {
        warn!(error = %e, path = %marker.display(), "Failed to persist daemon version marker");
    }
}

/// Outcome of a daemon run. Used so that main can exit with the right code (e.g. 85 for restart).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    Normal,
    RestartRequested,
}

/// Akasha Daemon
pub struct Daemon {
    spec_dir: PathBuf,
    data_dir: PathBuf,
    specs: Arc<RwLock<Option<Specs>>>,
    health: HealthStatus,
    shutdown: Arc<AtomicBool>,
}

impl Daemon {
    pub fn new(spec_dir: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            spec_dir,
            data_dir,
            specs: Arc::new(RwLock::new(None)),
            health: Arc::new(RwLock::new(HealthState::new())),
            shutdown: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Run the daemon (blocks until shutdown)
    pub async fn run(&self) -> anyhow::Result<RunOutcome> {
        crate::health::register_runtime(self.health.clone());
        log_upgrade_heritage_reminder(&self.data_dir);
        #[cfg(not(feature = "consumer-beta"))]
        crate::composio_config::restore(&self.data_dir);
        if cfg!(feature="consumer-beta") {
            crate::consumer_profile::ensure_vault_scope(&self.data_dir)?;
            std::env::set_var("AKASHA_BIND","127.0.0.1");
            std::env::set_var("AKASHA_EMBEDDINGS_OFFLINE","1");
            let memory=self.data_dir.join("memory.db");
            if !memory.exists() && !memory.with_extension("db.protection.json").exists() {
                if let Err(error)=akasha_store::memory_protection::open_connection(&memory) {warn!(%error,"Memory locked: Windows protection unavailable");}
            }
        }
        // Load specs at startup
        match load_specs(&self.spec_dir) {
            Ok(specs) => {
                info!(
                    event_model = specs.event_model.is_some(),
                    data_model = specs.data_model.is_some(),
                    state_machine = specs.state_machine.is_some(),
                    "Specs loaded"
                );
                let mut s = self.specs.write().await;
                *s = Some(specs);
            }
            Err(e) => {
                warn!(error = %e, "Failed to load some specs, continuing with partial load");
            }
        }

        let db_path = self.data_dir.join("akasha.db");
        let log_path = self.data_dir.join("audit.log");

        // Phase 3: Vault (OS keychain + fallback encrypted file)
        let vault = akasha_vault::open_vault(&self.data_dir);
        match &vault {
            Ok(_) => info!("Vault initialized"),
            Err(e) => warn!(error = %e, "Vault init failed, secrets will use file fallback only"),
        }

        crate::homeassistant_config::autofill_ha_base_url_if_needed(&self.data_dir).await;

        // Phase 4: Channel adapter config (Slack/Discord secrets from vault)
        let port = std::env::var("AKASHA_PORT")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(DEFAULT_PORT);
        let mut channel_config = crate::channels::ChannelConfig::default();
        channel_config.port = port;
        if !cfg!(feature="consumer-beta") && std::env::var("AKASHA_SLACK_ENABLED").as_deref() == Ok("1") {
            if let Ok(v) = &vault {
                if let Ok(secret) = v.get("slack_signing_secret") {
                    channel_config.slack_signing_secret = Some(secret);
                    info!("Slack adapter enabled (slash command)");
                }
            }
        }
        if !cfg!(feature="consumer-beta") && std::env::var("AKASHA_TEAMS_ENABLED").as_deref() == Ok("1") {
            if let Ok(v) = &vault {
                if let (Ok(app_id), Ok(app_password)) = (v.get("teams_app_id"), v.get("teams_app_password")) {
                    channel_config.teams_app_id = Some(app_id);
                    channel_config.teams_app_password = Some(app_password);
                    info!("Teams adapter enabled (Bot Framework webhook)");
                }
            }
        }

        // Phase 3: Trust store (plugin signing); when keys present, only signed plugins are loaded
        let trust_store_dir = self.data_dir.join("trust_store");
        let trust_store = match akasha_core::TrustStore::load_from_dir(&trust_store_dir) {
            Ok(store) if store.requires_signing() => Some(std::sync::Arc::new(store)),
            Ok(_) => None,
            Err(e) => {
                warn!(path = %trust_store_dir.display(), error = %e, "Failed to load trust store; refusing startup to avoid unsigned plugin fail-open");
                return Err(e.into());
            }
        };

        // Phase 5: Plugin registry + reputation
        let reputation = match crate::plugins::ReputationStore::open(&self.data_dir) {
            Ok(r) => Arc::new(r),
            Err(e) => {
                warn!(error = %e, "Plugin reputation store open failed");
                return Err(e.into());
            }
        };
        let plugin_state = match crate::plugins::PluginStateStore::open(&self.data_dir) {
            Ok(s) => Arc::new(s),
            Err(e) => {
                warn!(error = %e, "Plugin state store open failed");
                return Err(e.into());
            }
        };
        let plugins_dir = self.data_dir.join("plugins");
        let plugin_registry = Arc::new(crate::plugins::PluginRegistry::new(
            plugins_dir,
            reputation,
            plugin_state,
            trust_store,
        ));
        plugin_registry.load_all();

        // Phase 6: LLM Router (task classifier, providers, fallback, degraded mode)
        let project_root = self.spec_dir.parent().map(|p| p.join("llm_router.yaml"));
        let llm_config_candidates = [
            ("data_dir", self.data_dir.join("llm_router.yaml")),
            ("project_root", project_root.unwrap_or_else(|| self.data_dir.join("_"))),
        ];
        
        // Debug: log all candidate paths
        for (name, path) in &llm_config_candidates {
            info!(source = name, path = %path.display(), exists = path.exists(), "LLM router candidate path");
        }
        
        let (router_config, loaded_from) = llm_config_candidates
            .iter()
            .find(|(_, p)| p.exists())
            .and_then(|(name, p)| {
                match akasha_llm::RoutingConfig::load_from_path(p) {
                    Ok(c) => {
                        info!(source = name, path = %p.display(), "LLM router YAML parsed successfully");
                        Some((c, (*name, p.display().to_string())))
                    }
                    Err(e) => {
                        warn!(source = name, path = %p.display(), error = %e, "LLM router YAML parsing failed");
                        None
                    }
                }
            })
            .unwrap_or_else(|| {
                info!("LLM router config not found — using hardcoded defaults (timeout=300s, retries=2)");
                (akasha_llm::RoutingConfig::default_config(), ("default", String::new()))
            });
        if loaded_from.0 != "default" {
            info!(source = loaded_from.0, path = %loaded_from.1, "LLM router config loaded");
        }
        if router_config.providers.is_empty() && loaded_from.0 != "default" {
            info!("llm_router.yaml: section 'providers' vide — Ollama utilisera OLLAMA_HOST ou localhost:11434 ; ajoutez 'providers.ollama.base_url' pour expliciter l'URL.");
        }
        let ollama_url = router_config
            .providers
            .get("ollama")
            .and_then(|c| c.base_url.clone())
            .or_else(|| if cfg!(feature="consumer-beta") {None} else {std::env::var("OLLAMA_HOST").ok()});
        let ollama_url = if cfg!(feature="consumer-beta") {Some(ollama_url.unwrap_or_else(||"http://127.0.0.1:11434".into()))} else if ollama_url.is_none() {
            info!("Aucune URL Ollama configurée, lancement de la découverte (local puis réseau)…");
            let discovered = akasha_llm::discover_all().await;
            if let Some(ref u) = discovered.first() {
                info!(url = %u, "Ollama utilisé (découvert)");
            }
            discovered.into_iter().next()
        } else {
            ollama_url
        };
        let resolved_ollama_url = ollama_url.clone();
        let openai_cfg = router_config.providers.get("openai").cloned();
        let openrouter_cfg = router_config.providers.get("openrouter").cloned();
        let anthropic_cfg = router_config.providers.get("anthropic").cloned();
        let azure_openai_cfg = router_config.providers.get("azure_openai").cloned();
        let google_cfg = router_config.providers.get("google").cloned();
        let bitnet_url = router_config.providers.get("bitnet").and_then(|c| c.base_url.clone())
            .or_else(|| crate::cookbook_models::rbitnet_env_url().filter(|url| {
                crate::rbitnet_runtime::bind_address(url).is_some()
            }));
        let metrics_persistence: Option<Arc<dyn akasha_llm::MetricsPersistence>> = match MetricsStore::open(&db_path) {
            Ok(store) => {
                info!("LLM metrics persistence enabled (akasha.db)");
                Some(Arc::new(MetricsPersister(std::sync::Mutex::new(store))))
            }
            Err(e) => {
                warn!(error = %e, "Metrics store open failed, metrics will not persist");
                None
            }
        };
        let mut llm_router = akasha_llm::LLMRouter::new_with_persistence(router_config, metrics_persistence);
        llm_router.register_provider(Arc::new(akasha_llm::OllamaProvider::new(ollama_url)));
        llm_router.register_provider(Arc::new(akasha_llm::AkashaCoreProvider::new()));
        for account in [crate::account_provider::Account::Codex, crate::account_provider::Account::Claude] {
            llm_router.register_provider(Arc::new(account));
        }
        llm_router.register_provider(Arc::new(akasha_llm::AkashaEmbeddedProvider::new()));
        
        // Log global LLM configuration with sources
        let global_cfg = llm_router.global_config();
        let timeout_secs = llm_router.default_timeout_secs();
        let timeout_source = if std::env::var("AKASHA_LLM_TIMEOUT_SECS").is_ok() {
            "env (AKASHA_LLM_TIMEOUT_SECS)"
        } else if loaded_from.0 != "default" && global_cfg.default_timeout_secs.is_some() {
            "llm_router.yaml"
        } else {
            "default hardcoded"
        };
        let max_retries = global_cfg.default_max_retries.unwrap_or(2);
        let retries_source = if loaded_from.0 != "default" && global_cfg.default_max_retries.is_some() {
            "llm_router.yaml"
        } else {
            "default hardcoded"
        };
        
        info!(
            enable_metrics = global_cfg.enable_metrics.unwrap_or(true),
            enable_fallback = global_cfg.enable_fallback.unwrap_or(true),
            timeout_secs = timeout_secs,
            timeout_source = timeout_source,
            max_retries = max_retries,
            max_retries_source = retries_source,
            "LLM Router global config loaded"
        );

        let vault_ref: Option<&dyn akasha_vault::Vault> =
            vault.as_ref().ok().map(|v| v as &dyn akasha_vault::Vault);
        // Phase 6 rattrapage: cloud providers (API key from config vault ref or env).
        let openai_key = openai_cfg.as_ref().and_then(|c| {
            crate::image_generation::resolve_api_key(
                vault_ref,
                c.api_key_ref.as_ref(),
                "OPENAI_API_KEY",
            )
        });
        if let Some(k) = openai_key {
            let base_url = openai_cfg.as_ref().and_then(|c| c.base_url.clone());
            llm_router.register_provider(Arc::new(akasha_llm::OpenAIProvider::new(
                Some(k),
                base_url,
            )));
            info!("OpenAI provider registered");
        }
        // Register OpenRouter if we have an API key (vault or env).
        let openrouter_key = crate::image_generation::resolve_api_key(
                vault_ref,
                openrouter_cfg.as_ref().and_then(|c| c.api_key_ref.as_ref()),
                "OPENROUTER_API_KEY",
            );
        if openrouter_cfg.is_some() && openrouter_key.is_none() {
            warn!(
                "providers.openrouter in llm_router.yaml but API key not resolved — OpenRouter will not be registered; routes will fall back (often to embedded). Check vault ref (use vault://openrouter_api_key) or OPENROUTER_API_KEY env, then restart daemon."
            );
        }
        if let Some(k) = openrouter_key {
            let base_url = openrouter_cfg.as_ref().and_then(|c| c.base_url.clone());
            let site_url = openrouter_cfg.as_ref().and_then(|c| c.site_url.clone());
            let app_title = openrouter_cfg.as_ref().and_then(|c| c.app_title.clone());
            llm_router.register_provider(Arc::new(akasha_llm::OpenRouterProvider::new(
                Some(k.clone()), None, site_url.clone(), app_title.clone(),
            ).free_only()));
            llm_router.register_provider(Arc::new(akasha_llm::OpenRouterProvider::new(
                Some(k),
                base_url,
                site_url,
                app_title,
            )));
            info!("OpenRouter provider registered");
        }
        // Anthropic (cloud)
        let anthropic_key = anthropic_cfg.as_ref().and_then(|c| {
            crate::image_generation::resolve_api_key(
                vault_ref,
                c.api_key_ref.as_ref(),
                "ANTHROPIC_API_KEY",
            )
        });
        if let Some(k) = anthropic_key {
            let base_url = anthropic_cfg.as_ref().and_then(|c| c.base_url.clone());
            llm_router.register_provider(Arc::new(akasha_llm::AnthropicProvider::new(Some(k), base_url)));
            info!("Anthropic provider registered");
        }
        // Azure OpenAI (cloud)
        let azure_key = azure_openai_cfg.as_ref().and_then(|c| {
            crate::image_generation::resolve_api_key(
                vault_ref,
                c.api_key_ref.as_ref(),
                "AZURE_OPENAI_API_KEY",
            )
        });
        if let Some(k) = azure_key {
            let base_url = azure_openai_cfg.as_ref().and_then(|c| c.base_url.clone());
            llm_router.register_provider(Arc::new(akasha_llm::AzureOpenAIProvider::new(Some(k), base_url)));
            info!("Azure OpenAI provider registered");
        }
        // Google AI (Gemini)
        let google_key = google_cfg.as_ref().and_then(|c| {
            crate::image_generation::resolve_api_key(
                vault_ref,
                c.api_key_ref.as_ref(),
                "GOOGLE_AI_API_KEY",
            )
        });
        if let Some(k) = google_key {
            let base_url = google_cfg.as_ref().and_then(|c| c.base_url.clone());
            llm_router.register_provider(Arc::new(akasha_llm::GoogleAIProvider::new(Some(k), base_url)));
            info!("Google AI provider registered");
        }
        // BitNet (local llama-server / BitNet inference, OpenAI-compatible API)
        llm_router.register_provider(Arc::new(akasha_llm::BitNetProvider::new(bitnet_url.clone())));
        if bitnet_url.is_some() {
            info!("BitNet provider registered (base_url from config)");
        }
        for (task_type, route) in llm_router.routes_by_category() {
            if let Some(primary) = &route.primary {
                if !llm_router.is_provider_registered(&primary.provider) {
                    warn!(
                        task_type = %task_type,
                        provider = %primary.provider,
                        model = %primary.model,
                        "Route primary provider not registered at startup — requests will skip to fallback chain"
                    );
                }
            }
        }
        if std::env::var("AKASHA_DEGRADED_MODE").as_deref() == Ok("1") {
            llm_router.set_degraded_mode(true);
            info!("LLM Router: degraded mode (local providers only)");
        }
        let llm_router = Arc::new(llm_router);
        llm_router.start_free_model_refresh(self.data_dir.clone());
        llm_router.embedded_apply_runtime();

        // Preload embedded model only when explicitly opted in via AKASHA_EMBEDDED_PRELOAD=1.
        // Default is OFF: loading the model at startup (~1-2 GB) wastes RAM when an external
        // LLM provider (Ollama, OpenAI, etc.) is configured. The model still loads lazily on
        // first use if needed. Set AKASHA_EMBEDDED_PRELOAD=1 in degraded/offline deployments.
        if llm_router.embedded_available() && std::env::var("AKASHA_EMBEDDED_PRELOAD").as_deref() == Ok("1") {
            let router_preload = llm_router.clone();
            tokio::task::spawn_blocking(move || {
                if let Err(e) = router_preload.embedded_preload() {
                    warn!(error = %e, "Embedded model preload failed (first request may be slow)");
                } else {
                    info!("Embedded model preloaded and ready");
                }
            });
        } else if llm_router.embedded_available() {
            info!("Embedded model available but not preloaded (set AKASHA_EMBEDDED_PRELOAD=1 to preload)");
        }

        // Phase 8: RAG pack (spec + runbooks) for diagnostic advice
        let runbooks_dir = self.spec_dir.join("runbooks");
        let rag_pack = akasha_rag::RagPack::load(
            &self.spec_dir,
            runbooks_dir.exists().then(|| runbooks_dir.as_path()),
        )
        .unwrap_or_else(|e| {
            warn!(error = %e, "RAG pack load failed, diagnostic advice disabled");
            akasha_rag::RagPack::new()
        });
        let rag_pack = Arc::new(rag_pack);
        if !rag_pack.is_empty() {
            info!(chunks = rag_pack.len(), "RAG pack loaded for diagnostic");
        }

        // Initialize store and restore tasks (Phase 1). Phase 2 AI OS: mark Running tasks as Interrupted (recoverable) instead of Failed.
        let interrupted_ids: Vec<uuid::Uuid> = if let Ok(store) = TaskStore::open(&db_path) {
            let tasks=store.get_all().unwrap_or_default().into_iter().filter(|task|matches!(task.status,akasha_store::TaskStatus::Pending|akasha_store::TaskStatus::Queued|akasha_store::TaskStatus::Running|akasha_store::TaskStatus::WaitingUserInput)).collect::<Vec<_>>();
            info!(count = tasks.len(), "Restored tasks from persistence");
            let mut ids = Vec::new();
            for t in &tasks {
                // The in-memory Studio channel does not survive process termination.
                let orphaned_studio = t.parent_task_id.is_none()
                    && t.studio_project_id.is_some()
                    && matches!(t.assigned_agent.as_str(), "studio_fullstack" | "studio_reviewer")
                    && store.has_event(t.id, "studio_ticket_link").unwrap_or(false)
                    && matches!(t.status, akasha_store::TaskStatus::Pending | akasha_store::TaskStatus::Queued | akasha_store::TaskStatus::Running);
                let undispatched_logistics = matches!(
                    t.status, akasha_store::TaskStatus::Pending | akasha_store::TaskStatus::Queued
                ) && t.parent_task_id.is_none()
                    && t.assigned_agent == "conversation"
                    && store.has_event(t.id, crate::logistics_workflow::REQUEST_EVENT).unwrap_or(false);
                if matches!(t.status, akasha_store::TaskStatus::Running | akasha_store::TaskStatus::WaitingUserInput)
                    || orphaned_studio || undispatched_logistics
                    || t.status == akasha_store::TaskStatus::Queued
                        && crate::studio_recovery::load(&db_path, t.id, false).ok().flatten().is_some()
                {
                    match store.update_status(t.id, akasha_store::TaskStatus::Interrupted) {
                        Ok(_) => {
                            ids.push(t.id);
                            if orphaned_studio {
                                let _ = store.insert_event(t.id, "studio_restart_interrupted", Some(&serde_json::json!({"previous":t.status.as_str()})), &chrono::Utc::now().to_rfc3339());
                            }
                            if let Err(error)=crate::studio_recovery::mark_interrupted(&db_path,t.id){warn!(task_id=%t.id,%error,"Cannot mark Studio checkpoint interrupted");}
                            info!(task_id = %t.id, "Task marked interrupted (daemon restart); can be resumed");
                        }
                        Err(e) => {
                            warn!(task_id = %t.id, error = %e, "Failed to mark task as interrupted on daemon restart");
                            // Keep existing behavior of collecting ids, even if persistence failed.
                            ids.push(t.id);
                        }
                    }
                }
            }
            ids
        } else {
            vec![]
        };
        let cluster_enabled = !cfg!(feature="consumer-beta") && std::env::var("AKASHA_CLUSTER_ENABLED").as_deref() == Ok("1");
        if !cluster_enabled {
            if let Ok(log) = ImmutableLog::open(&log_path) {
                if log.verify().unwrap_or(false) {
                    let _ = log.append("daemon_started");
                    // Phase 4 AI OS: record recovery window (interrupted task ids) in audit log.
                    if !interrupted_ids.is_empty() {
                        let payload = format!(
                            "recovery_started|{}",
                            interrupted_ids.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(",")
                        );
                        let _ = log.append(&payload);
                    }
                }
            }
        }
        let nats_client_opt: Option<async_nats::Client> = if cluster_enabled {
            let config = akasha_cluster::ClusterConfig::load(&self.data_dir);
            match akasha_cluster::connect_nats(&config).await {
                Ok(c) => {
                    info!("Cluster: NATS connected for replication");
                    Some(c)
                }
                Err(e) => {
                    warn!(error = %e, "Cluster: NATS connect failed, replication disabled");
                    None
                }
            }
        } else {
            None
        };
        let mut leader_rx_opt: Option<tokio::sync::mpsc::Receiver<bool>> = if cluster_enabled {
            let config = akasha_cluster::ClusterConfig::load(&self.data_dir);
            if config.tls_ca.is_some() || config.tls_client_cert.is_some() {
                info!("Cluster: mTLS enabled for NATS");
            }
            let result = akasha_cluster::run_leader_election(config).await?;
            info!("Cluster mode: leader election started");
            Some(result.leader_rx)
        } else {
            None
        };

        loop {
            if let Some(ref mut rx) = leader_rx_opt {
                while rx.recv().await != Some(true) {}
                info!("Elected as leader, starting daemon");
                if let Ok(log) = ImmutableLog::open(&log_path) {
                    if log.verify().unwrap_or(false) {
                        if let Ok(entry) = log.append("daemon_started") {
                            if let Some(ref client) = nats_client_opt {
                                let _ = akasha_cluster::publish_log_entry(
                                    client,
                                    &entry.payload,
                                    entry.index,
                                )
                                .await;
                                info!("Replication: published daemon_started log entry");
                            }
                        }
                    }
                }
            }

            let listener = match bind_api_listener(port) {
                Ok(l) => l,
                Err(e) => {
                    log_bind_port_failure(port, &e);
                    return Err(e.into());
                }
            };
            let bind_host = std::env::var("AKASHA_BIND").unwrap_or_else(|_| "127.0.0.1".to_string());
            info!(port = port, bind = %bind_host, "Daemon listening for health checks and API");
            if !cfg!(feature="consumer-beta") {crate::companion_discovery::spawn_companion_lan_discovery(
                port,
                env!("CARGO_PKG_VERSION").to_string(),
            );}

            // Phase A: Tools policy (agent machine tools)
            let data_dir = db_path.parent().unwrap_or_else(|| db_path.as_path());
            let tools_policy_path = data_dir.join("tools_policy.yaml");
            if !tools_policy_path.exists() {
                let example = self.spec_dir.join("tools_policy.example.yaml");
                if example.exists() {
                    if std::fs::copy(&example, &tools_policy_path).is_ok() {
                        info!(path = %tools_policy_path.display(), "Tools policy created from example (edit to allow paths)");
                    }
                }
            }
            let tools_executor: Option<Arc<tokio::sync::RwLock<Arc<akasha_tools::ToolExecutor>>>> = {
                match crate::studio_policy::load(&tools_policy_path, &self.data_dir) {
                    Ok(mut policy) => {
                        if let Ok(v) = &vault {
                            policy.apply_vault_api_keys(|k| v.get(k).ok());
                        }
                        policy.workspace_root = Some(self.data_dir.clone());
                        Some(Arc::new(tokio::sync::RwLock::new(Arc::new(
                            akasha_tools::ToolExecutor::new(policy),
                        ))))
                    }
                    Err(_) => None,
                }
            };
            if let Some(executor) = &tools_executor {
                crate::deep_research::watch::start(crate::deep_research::build_research_context(llm_router.clone(), executor.clone(), data_dir));
                info!(path = %tools_policy_path.display(), "Tools policy loaded");
            }

            // Phase D: Skills registry (Agent Skills spec: SKILL.md dirs + flat .yaml)
            let skill_registry = Arc::new(crate::skills::SkillRegistry::new());
            if let Ok(n) = skill_registry.load_all(&data_dir, &self.spec_dir).await {
                if n > 0 {
                    info!(count = n, "Skills loaded");
                }
            }

            // Phase 2: Event bus, agents, progress cache, events cache (Phase F). Memory (spec 06): short-term + long-term store, embedder (in-process).
            let (bus, _) = crate::agents::new_event_bus();
            if let Some(ref nats) = nats_client_opt {
                let nats_pub = nats.clone();
                let bus_rep = bus.clone();
                let db_rep = db_path.clone();
                tokio::spawn(async move {
                    crate::replication::run_replication_publisher(bus_rep, nats_pub, &db_rep).await;
                });
                crate::replication::spawn_replication_subscriber(nats.clone(), db_path.clone());
            }
            let progress = new_progress_cache();
            let events = new_events_cache();
            let agent_profile_cache = new_agent_profile_cache();
            let update_check_cache = new_update_check_cache();
            let device_bridge = std::sync::Arc::new(crate::device_bridge::DeviceBridge::new());
            let process_registry = new_process_registry();
            let human_input_store = new_human_input_store();
            let steering_queue = new_steering_queue_store();
            let workspace_store = new_task_workspace_store();
            let studio_disk_registry = new_studio_disk_root_registry();
            let studio_worktree_registry = new_studio_worktree_registry();
            let browser_registry: crate::browser::BrowserSessionRegistry =
                Arc::new(RwLock::new(std::collections::HashMap::new()));
            let task_usage_store = std::sync::Arc::new(crate::api::TaskUsageStore::new());
            let user_rag_store = crate::user_rag::UserRagStore::new_shared(&data_dir);
            let notes_store = crate::notes::NotesStore::new_shared(&data_dir);
            let autonomous_mission = match crate::autonomous_mission_config::load_and_sync_db(data_dir, db_path.as_path()) {
                Ok(c) => Some(c),
                Err(e) => {
                    warn!(error = %e, "autonomous_mission: failed to load/sync");
                    None
                }
            };
            let (task_persistence_tx, task_persistence_rx) =
                std::sync::mpsc::channel::<TaskPersistenceMsg>();
            {
                let store_path = db_path.clone();
                std::thread::spawn(move || {
                    let store = match akasha_store::TaskStore::open(&store_path) {
                        Ok(s) => s,
                        Err(e) => {
                            tracing::error!(error = %e, "Task persistence thread: failed to open TaskStore");
                            return;
                        }
                    };
                    while let Ok(msg) = task_persistence_rx.recv() {
                        let res = match &msg {
                            TaskPersistenceMsg::Progress {
                                task_id,
                                progress_pct,
                                message,
                            } => store.insert_progress(*task_id, *progress_pct, message),
                            TaskPersistenceMsg::Event {
                                task_id,
                                event_type,
                                payload,
                                at,
                            } => store.insert_event(*task_id, event_type, payload.as_ref(), at),
                        };
                        if let Err(e) = res {
                            match &msg {
                                TaskPersistenceMsg::Progress { task_id, .. } => {
                                    tracing::warn!(
                                        task_id = %task_id,
                                        error = %e,
                                        "Progress persistence: insert failed"
                                    );
                                }
                                TaskPersistenceMsg::Event {
                                    task_id,
                                    event_type,
                                    ..
                                } => {
                                    tracing::warn!(
                                        task_id = %task_id,
                                        event_type = %event_type,
                                        error = %e,
                                        "Event persistence: insert failed"
                                    );
                                }
                            }
                        }
                    }
                });
            }
            let short_term_dir = data_dir.join("short_term");
            let short_term = Arc::new(ShortTermStore::with_persistence(
                128, // 64 exchanges, independently of the prompt budget
                0.75,
                Some(short_term_dir.clone()),
            ));
            let today_session = format!("day-{}", chrono::Utc::now().format("%Y-%m-%d"));
            short_term.load_day_from_disk(&today_session).await;
            let memory_db_path = data_dir.join("memory.db");
            let embedding_cache = std::env::current_exe().ok().and_then(|path|path.parent().map(|parent|parent.join("embedding_model"))).filter(|path|path.join("embedding-lock.json").is_file()).unwrap_or_else(||data_dir.join("embedding_model"));
            let long_term_client = start_memory_actor(&memory_db_path, &embedding_cache)
                .ok()
                .map(|(client, _handle)| {
                    info!(path = %memory_db_path.display(), "Long-term memory actor started");
                    client
                });
            if let Some(ref lt) = long_term_client {
                crate::memory_hygiene::spawn_scheduler(Some(lt.clone()), Some(llm_router.clone()));
                crate::memory_agent_identity::bootstrap_agent_identity(&data_dir, Some(lt));
            }
            if long_term_client.is_some() {
                crate::memory_fact_extract::init_fact_extract_worker(
                    llm_router.clone(),
                    memory_db_path.clone(),
                );
            }
            if long_term_client.is_some() {
                let st_dir = short_term_dir.clone();
                let router = llm_router.clone();
                let lt_client = long_term_client.clone();
                tokio::spawn(async move {
                    crate::api::summarize_yesterday_and_promote(st_dir, router, lt_client).await;
                });
            }
            let (orch_tx, orch_rx) = mpsc::channel::<OrchestratorTask>(64);
            let (high_tx, high_rx) = mpsc::channel::<OrchestratorTask>(64);
            let (normal_tx, normal_rx) = mpsc::channel::<OrchestratorTask>(64);
            tokio::spawn({
                let mut high_rx = high_rx;
                let mut normal_rx = normal_rx;
                let orch_tx = orch_tx.clone();
                async move {
                    loop {
                        tokio::select! {
                            Some(task) = high_rx.recv() => {
                                if orch_tx.send(task).await.is_err() {
                                    break;
                                }
                            }
                            Some(task) = normal_rx.recv() => {
                                if orch_tx.send(task).await.is_err() {
                                    break;
                                }
                            }
                            else => break,
                        }
                    }
                }
            });
            let (conv_tx, mut conv_rx) = mpsc::channel::<OrchestratorTask>(64);
            let (delegation_tx, delegation_rx) = mpsc::channel::<crate::api::DelegationRequest>(32);
            let task_completion = new_task_completion_registry();
            let db_path_for_delegation = db_path.clone();
            let max_delegations = std::env::var("AKASHA_MAX_CONCURRENT_DELEGATIONS")
                .ok()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(15)
                .max(1);
            let delegation_sem = std::sync::Arc::new(tokio::sync::Semaphore::new(max_delegations));
            tokio::spawn({
                let conv_tx = conv_tx.clone();
                let bus = bus.clone();
                let progress = progress.clone();
                let task_completion = task_completion.clone();
                let delegation_sem = delegation_sem.clone();
                let studio_disk_registry = studio_disk_registry.clone();
                let studio_worktree_registry = studio_worktree_registry.clone();
                async move {
                    run_delegation_handler(
                        delegation_rx,
                        conv_tx,
                        db_path_for_delegation,
                        bus,
                        progress,
                        task_completion,
                        delegation_sem,
                        studio_disk_registry,
                        studio_worktree_registry,
                    )
                    .await;
                }
            });
            let orchestrator_sender = crate::agents::OrchestratorSender::new(high_tx, normal_tx.clone());
            let main_agent = MainAgent::new(
                bus.clone(),
                orchestrator_sender,
                llm_router.clone(),
                studio_disk_registry.clone(),
            )
                .with_direct_conversation_tx(conv_tx.clone())
                .with_short_term(short_term.clone());
            crate::studio_kanban_dispatch::spawn(
                self.data_dir.clone(),
                db_path.clone(),
                main_agent.clone(),
            );
            let orchestrator = Arc::new(Orchestrator::new(
                bus.clone(),
                db_path.clone(),
                self.spec_dir.clone(),
                self.data_dir.clone(),
                conv_tx.clone(),
                progress.clone(),
                llm_router.clone(),
                task_completion.clone(),
                human_input_store.clone(),
                long_term_client.clone(),
                Some(short_term.clone()),
            ));
            tokio::spawn({
                let orch = orchestrator.clone();
                async move {
                    orch.run(orch_rx).await;
                }
            });
            // Conversation worker: receives (task_id, message, session_id) from orchestrator, runs LLM with memory + optional tools, pushes progress/completion.
            let spec_dir = self.spec_dir.clone();
            let tools_policy_path = tools_policy_path.clone();
            let device_bridge_for_worker = device_bridge.clone();
            let max_parallel_subtasks = env_usize("AKASHA_MAX_PARALLEL_SUBTASKS", 4).max(1);
            let max_parallel_root_tasks = env_usize("AKASHA_MAX_PARALLEL_ROOT_TASKS", 2).max(1);
            let subtask_llm_sem = std::sync::Arc::new(tokio::sync::Semaphore::new(max_parallel_subtasks));
            let root_llm_sem = std::sync::Arc::new(tokio::sync::Semaphore::new(max_parallel_root_tasks));
            tokio::spawn({
                let bus = bus.clone();
                let llm_router = llm_router.clone();
                let store_path = db_path.clone();
                let spec_dir = spec_dir.clone();
                let tools_executor = tools_executor.clone();
                let tools_policy_path = tools_policy_path.clone();
                let skill_registry = skill_registry.clone();
                let plugin_registry = plugin_registry.clone();
                let process_registry = process_registry.clone();
                let conv_tx = conv_tx.clone();
                let short_term = short_term.clone();
                let long_term_client = long_term_client.clone();
                let human_input_store = human_input_store.clone();
                let workspace_store = workspace_store.clone();
                let browser_registry = browser_registry.clone();
                let task_completion = task_completion.clone();
                let agent_profile_cache = agent_profile_cache.clone();
                let task_usage_store = task_usage_store.clone();
                let device_bridge = device_bridge_for_worker.clone();
                let root_llm_sem = root_llm_sem.clone();
                let subtask_llm_sem = subtask_llm_sem.clone();
                let delegation_tx = delegation_tx.clone();
                let autonomous_mission_worker = autonomous_mission.clone();
                let studio_disk_registry = studio_disk_registry.clone();
                let studio_worktree_registry = studio_worktree_registry.clone();
                let steering_queue = steering_queue.clone();
                async move {
                    while let Some(task) = conv_rx.recv().await {
                        // #region agent log
                        agent_debug_log_daemon(
                            "daemon.rs:conv_worker",
                            "conv_worker_dequeued",
                            "D",
                            serde_json::json!({
                                "task_id": task.task_id.to_string(),
                                "session_id": task.session_id,
                            }),
                        );
                        // #endregion
                        // Phase 4: skip if task was cancelled (e.g. via POST /api/tasks/:id/cancel) before worker started.
                        // Phase 2 AI OS: skip if task was paused.
                        if let Ok(store) = akasha_store::TaskStore::open(store_path.as_path()) {
                            if let Ok(Some(t)) = store.get(task.task_id) {
                                if t.status == akasha_store::TaskStatus::Cancelled {
                                    let _ = bus.send(
                                        akasha_core::EventEnvelope::new(
                                            akasha_core::EventType::TaskCancelled,
                                            Some(serde_json::json!({ "task_id": task.task_id.to_string() })),
                                        )
                                        .with_correlation(task.task_id),
                                    );
                                    continue;
                                }
                                if t.status == akasha_store::TaskStatus::Paused {
                                    continue;
                                }
                            }
                        }
                        let span = tracing::info_span!(
                            "task",
                            task_id = %task.task_id,
                            session_id = %task.session_id,
                            otel.name = "akasha.task.llm"
                        );
                        let is_subagent = akasha_store::TaskStore::open(store_path.as_path())
                            .ok()
                            .and_then(|s| s.get(task.task_id).ok().flatten())
                            .map(|t| t.parent_task_id.is_some())
                            .unwrap_or(false);
                        if is_subagent {
                            let subtask_llm_sem = subtask_llm_sem.clone();
                            let bus = bus.clone();
                            let llm_router = llm_router.clone();
                            let store_path = store_path.clone();
                            let spec_dir = spec_dir.clone();
                            let short_term = short_term.clone();
                            let long_term_client = long_term_client.clone();
                            let tools_executor = tools_executor.clone();
                            let tools_policy_path = tools_policy_path.clone();
                            let skill_registry = skill_registry.clone();
                            let plugin_registry = plugin_registry.clone();
                            let process_registry = process_registry.clone();
                            let conv_tx = conv_tx.clone();
                            let human_input_store = human_input_store.clone();
                            let steering_queue = steering_queue.clone();
                            let task_completion = task_completion.clone();
                            let agent_profile_cache = agent_profile_cache.clone();
                            let task_usage_store = task_usage_store.clone();
                            let device_bridge = device_bridge.clone();
                            let workspace_store = workspace_store.clone();
                            let browser_registry = browser_registry.clone();
                            let delegation_tx = delegation_tx.clone();
                            let studio_reg = studio_disk_registry.clone();
                            let studio_worktree_registry = studio_worktree_registry.clone();
                            let task_id = task.task_id;
                            let message = task.message;
                            let session_id = task.session_id;
                            let image_data_urls = task.image_data_urls;
                            let preferred_task_type_override = task.preferred_task_type.clone();
                            let incognito = task.incognito;
                            let autonomous_mission = autonomous_mission_worker.clone();
                            tokio::spawn(async move {
                                // #region agent log
                                agent_debug_log_daemon(
                                    "daemon.rs:conv_worker",
                                    "conv_worker_sem_wait_start",
                                    "D",
                                    serde_json::json!({ "task_id": task_id.to_string(), "is_subagent": true }),
                                );
                                // #endregion
                                let permit = match tokio::time::timeout(
                                    std::time::Duration::from_secs(120),
                                    subtask_llm_sem.acquire_owned(),
                                )
                                .await
                                {
                                    Ok(Ok(p)) => {
                                        agent_debug_log_daemon(
                                            "daemon.rs:conv_worker",
                                            "conv_worker_sem_acquired",
                                            "D",
                                            serde_json::json!({ "task_id": task_id.to_string(), "is_subagent": true }),
                                        );
                                        p
                                    }
                                    _ => {
                                        agent_debug_log_daemon(
                                            "daemon.rs:conv_worker",
                                            "conv_worker_sem_timeout",
                                            "D",
                                            serde_json::json!({ "task_id": task_id.to_string(), "is_subagent": true }),
                                        );
                                        fail_task_on_worker_slot_timeout(
                                            store_path.as_path(),
                                            task_id,
                                            "subtask_llm_sem_timeout",
                                        );
                                        return;
                                    }
                                };
                                let privacy_scope = crate::privacy::task_scope(&store_path, task_id);
                                akasha_core::privacy::scoped(privacy_scope, run_message_via_llm(
                                    bus,
                                    llm_router,
                                    store_path,
                                    spec_dir,
                                    task_id,
                                    message,
                                    session_id,
                                    image_data_urls,
                                    preferred_task_type_override,
                                    Some(short_term),
                                    long_term_client,
                                    tools_executor,
                                    Some(tools_policy_path),
                                    Some(skill_registry),
                                    Some(plugin_registry),
                                    Some(process_registry),
                                    Some(conv_tx),
                                    Some(human_input_store),
                                    Some(steering_queue),
                                    Some(delegation_tx),
                                    Some(task_completion),
                                    Some(agent_profile_cache),
                                    Some(task_usage_store),
                                    Some(device_bridge),
                                    Some(workspace_store),
                                    Some(browser_registry),
                                    autonomous_mission,
                                    studio_reg,
                                    studio_worktree_registry,
                                    incognito,
                                ))
                                .instrument(span)
                                .await;
                                drop(permit);
                            });
                        } else {
                            let root_llm_sem = root_llm_sem.clone();
                            let bus = bus.clone();
                            let llm_router = llm_router.clone();
                            let store_path = store_path.clone();
                            let spec_dir = spec_dir.clone();
                            let short_term = short_term.clone();
                            let long_term_client = long_term_client.clone();
                            let tools_executor = tools_executor.clone();
                            let tools_policy_path = tools_policy_path.clone();
                            let skill_registry = skill_registry.clone();
                            let plugin_registry = plugin_registry.clone();
                            let process_registry = process_registry.clone();
                            let conv_tx = conv_tx.clone();
                            let human_input_store = human_input_store.clone();
                            let steering_queue = steering_queue.clone();
                            let task_completion = task_completion.clone();
                            let agent_profile_cache = agent_profile_cache.clone();
                            let task_usage_store = task_usage_store.clone();
                            let device_bridge = device_bridge.clone();
                            let workspace_store = workspace_store.clone();
                            let browser_registry = browser_registry.clone();
                            let delegation_tx = delegation_tx.clone();
                            let studio_reg = studio_disk_registry.clone();
                            let studio_worktree_registry = studio_worktree_registry.clone();
                            let task_id = task.task_id;
                            let message = task.message;
                            let session_id = task.session_id;
                            let image_data_urls = task.image_data_urls;
                            let preferred_task_type_override = task.preferred_task_type.clone();
                            let incognito = task.incognito;
                            let autonomous_mission = autonomous_mission_worker.clone();
                            tokio::spawn(async move {
                                // #region agent log
                                agent_debug_log_daemon(
                                    "daemon.rs:conv_worker",
                                    "conv_worker_sem_wait_start",
                                    "D",
                                    serde_json::json!({ "task_id": task_id.to_string(), "is_subagent": false }),
                                );
                                // #endregion
                                let permit = match tokio::time::timeout(
                                    root_slot_wait(&session_id),
                                    root_llm_sem.acquire_owned(),
                                )
                                .await
                                {
                                    Ok(Ok(p)) => {
                                        agent_debug_log_daemon(
                                            "daemon.rs:conv_worker",
                                            "conv_worker_sem_acquired",
                                            "D",
                                            serde_json::json!({ "task_id": task_id.to_string(), "is_subagent": false }),
                                        );
                                        p
                                    }
                                    _ => {
                                        agent_debug_log_daemon(
                                            "daemon.rs:conv_worker",
                                            "conv_worker_sem_timeout",
                                            "D",
                                            serde_json::json!({ "task_id": task_id.to_string(), "is_subagent": false }),
                                        );
                                        fail_task_on_worker_slot_timeout(
                                            store_path.as_path(),
                                            task_id,
                                            "root_llm_sem_timeout",
                                        );
                                        return;
                                    }
                                };
                                let privacy_scope = crate::privacy::task_scope(&store_path, task_id);
                                akasha_core::privacy::scoped(privacy_scope, run_message_via_llm(
                                    bus,
                                    llm_router,
                                    store_path,
                                    spec_dir,
                                    task_id,
                                    message,
                                    session_id,
                                    image_data_urls,
                                    preferred_task_type_override,
                                    Some(short_term),
                                    long_term_client,
                                    tools_executor,
                                    Some(tools_policy_path),
                                    Some(skill_registry),
                                    Some(plugin_registry),
                                    Some(process_registry),
                                    Some(conv_tx),
                                    Some(human_input_store),
                                    Some(steering_queue),
                                    Some(delegation_tx),
                                    Some(task_completion),
                                    Some(agent_profile_cache),
                                    Some(task_usage_store),
                                    Some(device_bridge),
                                    Some(workspace_store),
                                    Some(browser_registry),
                                    autonomous_mission,
                                    studio_reg,
                                    studio_worktree_registry,
                                    incognito,
                                ))
                                .instrument(span)
                                .await;
                                drop(permit);
                            });
                        }
                    }
                }
            });
            recover_orphaned_conversation_tasks(db_path.clone());
            tokio::spawn({
                let bus = bus.clone();
                let progress = progress.clone();
                let persistence_tx = Some(task_persistence_tx.clone());
                async move {
                    run_progress_subscriber(bus, progress, persistence_tx).await;
                }
            });
            tokio::spawn({
                let bus = bus.clone();
                let events = events.clone();
                let persistence_tx = Some(task_persistence_tx);
                async move {
                    crate::agents::run_events_subscriber(bus, events, persistence_tx).await;
                }
            });

            // Background cache eviction: purge ProgressCache and EventsCache entries for
            // finished tasks every 5 minutes to prevent unbounded HashMap growth.
            tokio::spawn({
                let progress = progress.clone();
                let events = events.clone();
                let store_path = db_path.clone();
                async move {
                    let mut interval = tokio::time::interval(std::time::Duration::from_secs(300));
                    loop {
                        interval.tick().await;
                        let task_ids: Vec<uuid::Uuid> = progress.read().await.keys().copied().collect();
                        if task_ids.is_empty() {
                            continue;
                        }
                        let store = match akasha_store::TaskStore::open(store_path.as_path()) {
                            Ok(s) => s,
                            Err(_) => continue,
                        };
                        let mut p = progress.write().await;
                        let mut e = events.write().await;
                        for id in task_ids {
                            if let Ok(Some(task)) = store.get(id) {
                                if matches!(
                                    task.status,
                                    akasha_store::TaskStatus::Completed
                                    | akasha_store::TaskStatus::Failed
                                    | akasha_store::TaskStatus::Cancelled
                                ) {
                                    p.remove(&id);
                                    e.remove(&id);
                                }
                            }
                        }
                    }
                }
            });
            tokio::spawn({
                let studio_worktree_registry = studio_worktree_registry.clone();
                async move {
                    let mut interval = tokio::time::interval(std::time::Duration::from_secs(900));
                    loop {
                        interval.tick().await;
                        crate::studio_worktree::gc_stale_worktrees(&studio_worktree_registry, 24).await;
                    }
                }
            });

            if let Some(am) = autonomous_mission.as_ref().filter(|_|!cfg!(feature="consumer-beta")) {
                let store_path = db_path.clone();
                let dd = self.data_dir.clone();
                let cfg = am.clone();
                let tx = normal_tx.clone();
                tokio::spawn(async move {
                    crate::autonomous_heartbeat::run_autonomous_heartbeat(store_path, dd, cfg, tx).await;
                });
            }

            // Event triggers: developer integrations have not been qualified for personal data.
            if !cfg!(feature="consumer-beta") {
                let (trigger_fire_tx, trigger_fire_rx) = tokio::sync::mpsc::channel(64);
                let trigger_dispatch =
                    crate::event_trigger_engine::TriggerDispatch::new(trigger_fire_tx);
                let trigger_orch_tx = normal_tx.clone();
                crate::event_trigger_engine::init_trigger_engine(
                    crate::event_trigger_engine::TriggerEngineHandles {
                        store_path: db_path.clone(),
                        dispatch: trigger_dispatch,
                        orch_tx: trigger_orch_tx.clone(),
                        bus: bus.clone(),
                    },
                );
                tokio::spawn({
                    let store_path = db_path.clone();
                    let orch_tx = trigger_orch_tx.clone();
                    let bus = bus.clone();
                    async move {
                        crate::event_trigger_engine::run_trigger_dispatch_worker(
                            store_path,
                            orch_tx,
                            bus,
                            trigger_fire_rx,
                        )
                        .await;
                    }
                });
                tokio::spawn({
                    let store_path = db_path.clone();
                    let orch_tx = trigger_orch_tx.clone();
                    let bus = bus.clone();
                    async move {
                        crate::event_trigger_engine::run_trigger_event_subscriber(
                            store_path, orch_tx, bus,
                        )
                        .await;
                    }
                });
                tokio::spawn({
                    let store_path = db_path.clone();
                    let orch_tx = trigger_orch_tx.clone();
                    let bus = bus.clone();
                    async move {
                        crate::event_trigger_engine::run_filesystem_trigger_poller(
                            store_path, orch_tx, bus,
                        )
                        .await;
                    }
                });
                tokio::spawn({
                    let store_path = db_path.clone();
                    let orch_tx = trigger_orch_tx;
                    let bus = bus.clone();
                    let llm_router = llm_router.clone();
                    async move {
                        crate::event_trigger_engine::run_model_catalog_poller(
                            store_path, orch_tx, bus, llm_router,
                        )
                        .await;
                    }
                });
            }

            // Scheduler: tick, create task_runs, push to orchestrator (normal priority queue).
            tokio::spawn({
                let store_path = db_path.clone();
                let bus = bus.clone();
                let scheduler_tx = normal_tx;
                async move {
                    crate::process_watch::configure_store_path(store_path.clone()).await;
                    crate::cron_watch::configure_store_path(store_path.clone()).await;
                    crate::scheduler::run_scheduler(store_path, scheduler_tx, bus).await;
                }
            });

            // The desktop helper owns the integrated feed. Never combine it with the site version.
            const UPDATE_CHECK_INTERVAL_SECS: u64 = 86_400;
            if !cfg!(feature="consumer-beta") {tokio::spawn({
                let cache = update_check_cache.clone();
                let update_data_dir = self.data_dir.clone();
                let base_url = std::env::var("AKASHA_APP_BASE_URL")
                    .unwrap_or_else(|_| "https://azerothl.github.io/Akasha_app".to_string());
                async move {
                    let mut interval =
                        tokio::time::interval(std::time::Duration::from_secs(UPDATE_CHECK_INTERVAL_SECS));
                    loop {
                        interval.tick().await;
                        if crate::runtime_update::use_site_feed(&update_data_dir) {
                            run_update_check_once(&cache, &base_url).await;
                        } else {
                            crate::runtime_update::prepare(&update_data_dir).await;
                        }
                    }
                }
            });}

            // Phase 4: Discord bot (optional)
            let discord_enabled = if !cfg!(feature="consumer-beta") && std::env::var("AKASHA_DISCORD_ENABLED").as_deref() == Ok("1") {
                if let Ok(v) = &vault {
                    if let Ok(token) = v.get("discord_bot_token") {
                        let discord_port = port;
                        tokio::spawn(async move {
                            if let Err(e) = crate::channels::discord::run_discord_bot(token, discord_port).await {
                                warn!(error = %e, "Discord bot failed");
                            }
                        });
                        info!("Discord adapter enabled");
                        true
                    } else {
                        warn!("Discord adapter requested but discord_bot_token not found in vault");
                        false
                    }
                } else {
                    warn!("Discord adapter requested but vault unavailable");
                    false
                }
            } else {
                false
            };

            // Phase 4 rattrapage: Telegram bot (optional)
            let telegram_enabled = if !cfg!(feature="consumer-beta") && std::env::var("AKASHA_TELEGRAM_ENABLED").as_deref() == Ok("1") {
                if let Ok(v) = &vault {
                    if let Ok(token) = v.get("telegram_bot_token") {
                        let daemon_url = format!("http://127.0.0.1:{}", port);
                        let notify_chat_id = std::env::var("AKASHA_TELEGRAM_NOTIFY_CHAT_ID")
                            .ok()
                            .and_then(|s| s.parse::<i64>().ok())
                            .or_else(|| {
                                v.get("telegram_notify_chat_id").ok().and_then(|s| s.parse::<i64>().ok())
                            });
                        if notify_chat_id.is_some() {
                            info!("Telegram startup notification enabled (NOTIFY_CHAT_ID set)");
                        }
                        let telegram_data_dir = self.data_dir.clone();
                        tokio::spawn(async move {
                            if let Err(e) =
                                crate::channels::telegram::run_telegram_bot(token, daemon_url, notify_chat_id, telegram_data_dir).await
                            {
                                warn!(error = %e, "Telegram bot failed");
                            }
                        });
                        info!("Telegram adapter enabled");
                        true
                    } else {
                        warn!("Telegram adapter requested but telegram_bot_token not found in vault");
                        false
                    }
                } else {
                    warn!("Telegram adapter requested but vault unavailable");
                    false
                }
            } else {
                false
            };

            let slack_enabled = channel_config.slack_signing_secret.is_some();
            info!(
                slack = slack_enabled,
                discord = discord_enabled,
                telegram = telegram_enabled,
                "Channel adapters status"
            );

            // Background heartbeat task (healthcheck every 5s)
            let healthcheck_handle = {
                let health = self.health.clone();
                let shutdown = self.shutdown.clone();
                tokio::spawn(async move {
                    let mut interval =
                        tokio::time::interval(std::time::Duration::from_secs(HEALTHCHECK_INTERVAL_SECS));
                    interval.tick().await;
                    while !shutdown.load(std::sync::atomic::Ordering::Relaxed) {
                        interval.tick().await;
                        let mut h: tokio::sync::RwLockWriteGuard<'_, HealthState> = health.write().await;
                        h.tick();
                        tracing::debug!("Healthcheck tick");
                    }
                })
            };

            let shutdown = self.shutdown.clone();
            let progress = progress.clone();
            let spec_dir = self.spec_dir.clone();
            let (restart_tx, mut restart_rx) = tokio::sync::mpsc::channel::<()>(1);

            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            enum ShutdownReason {
                Normal,
                RestartRequested,
                LostLeadership,
            }
            crate::rbitnet_runtime::enable_startup();
            let restore_rbitnet = tokio::spawn(crate::rbitnet_runtime::restore(
                self.data_dir.clone(), llm_router.clone(),
            ));
            let reason = loop {
                let recv_fut = match &mut leader_rx_opt {
                    Some(rx) => Either::Left(rx.recv()),
                    None => Either::Right(std::future::pending::<Option<bool>>()),
                };
                tokio::pin!(recv_fut);

                tokio::select! {
                    result = listener.accept() => {
                        match result {
                            Ok((mut stream, _addr)) => {
                                // Clone resources before spawning so the accept loop is not blocked
                                // waiting on body I/O (especially large document uploads).
                                let db_path = db_path.clone();
                                let progress = progress.clone();
                                let events_clone = events.clone();
                                let channel_config = channel_config.clone();
                                let ollama_url = resolved_ollama_url.clone();
                                let main_agent = main_agent.clone();
                                let plugin_registry = plugin_registry.clone();
                                let llm_router = llm_router.clone();
                                let rag_pack = rag_pack.clone();
                                let spec_dir = spec_dir.clone();
                                let restart_tx: RestartTx = Some(restart_tx.clone());
                let tools_executor = tools_executor.clone();
                let skill_registry = skill_registry.clone();
                let short_term = short_term.clone();
                let long_term_client = long_term_client.clone();
                let human_input_store = human_input_store.clone();
                let steering_queue = steering_queue.clone();
                let user_rag_store = user_rag_store.clone();
                let notes_store = notes_store.clone();
                let agent_profile_cache = agent_profile_cache.clone();
                let task_usage_store = task_usage_store.clone();
                                let autonomous_mission_http = autonomous_mission.clone();
                                let device_bridge = device_bridge.clone();
                                let bus_clone = bus.clone();
                                // Body reading is done inside the spawned task so slow/large uploads
                                                // don't block the accept loop from handling other connections or signals.
                                                let update_check_cache_clone = update_check_cache.clone();
                                                tokio::spawn(async move {
                                    const INITIAL_READ: usize = 65536;
                                    const MAX_BODY: usize = 36 * 1024 * 1024; // 36 MiB (one 25 MiB base64 document plus metadata) for POST body (e.g. documents in base64)
                                    let mut buf = vec![0u8; INITIAL_READ];
                                    let n = stream.read(&mut buf).await.unwrap_or(0);
                                    buf.truncate(n);
                                    let peer_is_loopback = stream.peer_addr().is_ok_and(|peer| peer.ip().is_loopback());
                                    let probe_framing_approved = if peer_is_loopback {
                                        match crate::api_security::receive_embedded_probe(
                                            &mut stream, &mut buf, std::time::Duration::from_secs(2),
                                        ).await {
                                            Ok(approved) => approved,
                                            Err(response) => {
                                                let _ = stream.write_all(response.as_bytes()).await;
                                                return;
                                            }
                                        }
                                    } else {
                                        if crate::api_security::is_embedded_probe_request(&buf) {
                                            let response = crate::api_http::json_response(
                                                "403 Forbidden", r#"{"error":"loopback_required"}"#,
                                            );
                                            let _ = stream.write_all(response.as_bytes()).await;
                                            return;
                                        }
                                        false
                                    };
                                    let full_buf: Vec<u8> = match parse_content_length(&buf) {
                                        Some((header_end, content_length)) if content_length <= MAX_BODY => {
                                            let total_needed = header_end.saturating_add(4).saturating_add(content_length);
                                            if buf.len() >= total_needed {
                                                buf
                                            } else {
                                                buf.reserve(total_needed.saturating_sub(buf.len()));
                                                while buf.len() < total_needed {
                                                    let mut chunk = [0u8; 8192];
                                                    match stream.read(&mut chunk).await {
                                                        Ok(0) => break,
                                                        Ok(k) => buf.extend_from_slice(&chunk[..k]),
                                                        Err(_) => break,
                                                    }
                                                }
                                                buf
                                            }
                                        }
                                        _ => buf,
                                    };
                                    let (method, path, body, headers) = parse_request(&full_buf);
                                    let (path_only, _) = crate::api_security::split_path_query(&path);
                                    // The parsed target must not reach dispatch if the raw
                                    // permit was not issued, even if request parsing evolves.
                                    if path_only == crate::embedded_first_message::PATH {
                                        let rejection = if !peer_is_loopback {
                                            Some(crate::api_http::json_response(
                                                "403 Forbidden", r#"{"error":"loopback_required"}"#,
                                            ))
                                        } else if !probe_framing_approved {
                                            Some(crate::api_http::json_response(
                                                "400 Bad Request", r#"{"error":"embedded_probe_invalid_framing"}"#,
                                            ))
                                        } else {
                                            None
                                        };
                                        if let Some(response) = rejection {
                                            let _ = stream.write_all(response.as_bytes()).await;
                                            return;
                                        }
                                    }
                                    if method == "GET" && path_only == "/api/events" {
                                        if let Some(response)=crate::api_security::csrf_reject_response(&method,&path,&headers) {let _=stream.write_all(response.as_bytes()).await;return;}

                                        let (_, query) = crate::api_security::split_path_query(&path);
                                        let filter = crate::api::parse_sse_event_filter(query);
                                        let _ =
                                            crate::api::stream_sse_events(&bus_clone, &mut stream, filter)
                                                .await;
                                        return;
                                    }
                                    let response = if method == "OPTIONS" {
                                        "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, PUT, DELETE, PATCH, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nConnection: close\r\n\r\n".to_string()
                                    } else {
                                        let mut resp = handle_api(
                                            &method,
                                            &path,
                                            body,
                                            &headers,
                                            &db_path,
                                            &progress,
                                            &events_clone,
                                            &main_agent,
                                            &channel_config,
                                            &plugin_registry,
                                            &llm_router,
                                            &rag_pack,
                                            ollama_url.as_deref(),
                                            &spec_dir,
                                            restart_tx,
                                            tools_executor.as_ref(),
                                            &skill_registry,
                                            Some(short_term),
                                            long_term_client,
                                            Some(human_input_store),
                                            Some(steering_queue.clone()),
                                            &user_rag_store,
                                            &notes_store,
                                            &agent_profile_cache,
                                            &update_check_cache_clone,
                                            task_usage_store.as_ref(),
                                            Some(&device_bridge),
                                            autonomous_mission_http,
                                        )
                                        .await;
                                        if let Some(idx) = resp.find("\r\n") {
                                            resp = format!(
                                                "{}\r\nAccess-Control-Allow-Origin: *{}",
                                                &resp[..idx],
                                                &resp[idx..]
                                            );
                                        }
                                        resp
                                    };
                                    let _ = stream.write_all(response.as_bytes()).await;
                                    let _ = stream.shutdown().await;
                                });
                            }
                            Err(e) => {
                                if !shutdown.load(std::sync::atomic::Ordering::Relaxed) {
                                    error!(error = %e, "Accept error");
                                }
                                break ShutdownReason::Normal;
                            }
                        }
                    }
                    msg = &mut recv_fut => {
                        if msg == Some(false) {
                            info!("Lost leadership");
                            break ShutdownReason::LostLeadership;
                        }
                    }
                    _ = restart_rx.recv() => {
                        info!("Restart requested via API");
                        shutdown.store(true, std::sync::atomic::Ordering::Relaxed);
                        break ShutdownReason::RestartRequested;
                    }
                    _ = tokio::signal::ctrl_c() => {
                        info!("Received Ctrl+C, shutting down");
                        shutdown.store(true, std::sync::atomic::Ordering::Relaxed);
                        break ShutdownReason::Normal;
                    }
                }
            };

            self.shutdown.store(true, std::sync::atomic::Ordering::Relaxed);
            healthcheck_handle.abort();
            crate::rbitnet_runtime::shutdown().await;
            let _ = restore_rbitnet.await;

            if cluster_enabled && reason == ShutdownReason::LostLeadership {
                continue;
            }
            return Ok(match reason {
                ShutdownReason::RestartRequested => RunOutcome::RestartRequested,
                _ => RunOutcome::Normal,
            });
        }
        #[allow(unreachable_code)]
        Ok(RunOutcome::Normal)
    }
}

/// Persists LLM metrics to SQLite for GET /api/router/metrics with period filter and survival across restarts.
struct MetricsPersister(std::sync::Mutex<MetricsStore>);

impl akasha_llm::MetricsPersistence for MetricsPersister {
    fn record_event(
        &self,
        at: chrono::DateTime<chrono::Utc>,
        provider: &str,
        model: &str,
        success: bool,
        latency_ms: u64,
        tokens: u64,
        cost_usd: f64,
        fallback_triggered: bool,
        fallback_success: bool,
    ) {
        let e = MetricsEvent {
            at,
            provider: provider.to_string(),
            model: model.to_string(),
            success,
            latency_ms,
            tokens,
            cost_usd,
            fallback_triggered,
            fallback_success,
        };
        if let Ok(store) = self.0.lock() {
            let _ = store.insert(&e);
        }
    }
}
