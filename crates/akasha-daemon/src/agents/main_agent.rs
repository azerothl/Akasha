//! Main Agent — entry point, ack < 500ms, task creation, routing to Orchestrator or Direct to conversation (Plan: Architecture agents et pipeline).

use akasha_core::{EventEnvelope, EventType};
use akasha_llm::CompletionRequest;
use akasha_store::{Task, TaskStatus, TaskStore, TodoStatus};
use crate::agents::{classify_execution_mode, EventBus, ExecutionMode};
use crate::studio::StudioDiskRootRegistry;
use crate::latency::{emit_timeline, env_duration_ms};
use chrono::Utc;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::mpsc;
use uuid::Uuid;

mod direct_reply;
mod text_chat;

fn system_task_selector_enabled() -> bool {
    std::env::var("AKASHA_SYSTEM_TASK_SELECTOR")
        .ok()
        .map(|s| s != "0" && !s.eq_ignore_ascii_case("false"))
        .unwrap_or(true)
}

fn is_session_recall_message(message: &str) -> bool {
    let lower = message
        .trim()
        .to_lowercase()
        .replace('’', "'")
        .replace('\'', "'")
        .replace(['!', '?', '.', ',', ';', ':'], " ");
    if lower.is_empty() {
        return false;
    }
    [
        "rappeler",
        "rappelle",
        "rappel",
        "ce qu'on a fait",
        "ce qu on a fait",
        "on a fait",
        "what we did",
        "what we've done",
        "what we have done",
        "what did we do",
        "remind me",
        "recap",
        "recap what we did",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

fn is_geolocation_request(message: &str) -> bool {
    let lower = message.trim().to_lowercase();
    let lower = lower
        .replace('\u{2019}', "'")
        .replace(['!', '?', '.', ',', ';', ':'], " ");
    if lower.is_empty() {
        return false;
    }
    [
        "distance",
        "distance entre",
        "combien de km",
        "how far",
        "how many km",
        "distance from",
        "distance to",
        "itineraire",
        "itinéraire",
        "route",
        "trajet",
        "chemin",
        "direction",
        "directions",
        "navigate",
        "geolocation",
        "géolocalisation",
        "localisation",
        "location",
        "coordinate",
        "coordonnées",
        "map",
        "carte",
        "gps",
        "position",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

/// Fast-path detect: message is a weather / news / external-facts query.
/// Uses a focused subset of the keywords from `compute_message_intent_flags::external_info`,
/// targeting clear weather and news-related terms to avoid common false positives.
fn is_external_info_request(message: &str) -> bool {
    let lower = message
        .trim()
        .to_lowercase()
        .replace('\u{2019}', "'")
        .replace(['!', '?', '.', ',', ';', ':'], " ");
    if lower.is_empty() {
        return false;
    }
    [
        "météo",
        "meteo",
        "weather",
        "prévisions météo",
        "previsions meteo",
        "quel temps",
        "il fait quel temps",
        "il va faire",
        "forecast",
        "actualités",
        "actualites",
        "les news",
        "l'actu",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

/// Strip `<think>…</think>` blocks emitted by reasoning models (e.g. Qwen3 via Ollama) before
/// the actual model output. Returns the text after the last `</think>` tag, or the original
/// text unchanged when no such tag is present.
fn strip_thinking_tokens(text: &str) -> &str {
    if let Some(pos) = text.rfind("</think>") {
        text[pos + "</think>".len()..].trim_start()
    } else {
        text
    }
}

/// Specialist agent names that can be forwarded as `assigned_agent` for direct-mode tasks.
/// These correspond to the non-None branches of `agent_role_system_prompt` (api.rs).
/// "conversation" is intentionally absent — it is the default fallback.
const SPECIALIST_AGENTS: &[&str] = &[
    "ask",
    "search",
    "code",
    "creative",
    "research",
    "system",
    "financial",
    "documentalist",
    "project_manager",
    "technical_writer",
    "security_audit",
    "analyst",
    "architect",
    "frontend",
    "backend",
    "database",
    "integration",
    "qa",
    "image_generation",
    "studio_scaffold",
    "studio_frontend",
    "studio_backend",
    "studio_fullstack",
    "studio_planner",
    "studio_reviewer",
    "studio_auditor",
    "studio_project_manager",
];

/// True when `name` matches a routed specialist agent (case-insensitive).
pub fn is_specialist_agent(name: &str) -> bool {
    let n = name.trim();
    SPECIALIST_AGENTS.iter().any(|a| a.eq_ignore_ascii_case(n))
}
/// Priority for the task queue: high-priority tasks are processed before normal/scheduled (Phase 4.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TaskPriority {
    #[default]
    UserNormal,
    UserHigh,
    Scheduled,
}

/// Message sent to the orchestrator or (when Direct) to the conversation worker: root task id, user message, session id (for memory), optional image data URLs for vision.
#[derive(Clone, Debug)]
pub struct OrchestratorTask {
    pub task_id: Uuid,
    pub message: String,
    pub session_id: String,
    pub image_data_urls: Option<Vec<String>>,
    /// When present, orchestrator may use for lighter (Guided) or full (Orchestrated) pipeline. Absent when sent Direct to conversation.
    pub execution_mode: Option<ExecutionMode>,
    /// Optional system-selected task type for routing (falls back to current classifier/router when absent).
    pub preferred_task_type: Option<String>,
    /// When true, skip long-term memory promotion for this turn.
    pub incognito: bool,
    /// In-memory only. Do not recover private values from task storage.
    pub(crate) omissions: crate::inline_reply::privacy::Privacy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SelectorAnswerMode {
    Direct,
    Delegate,
}

#[derive(Clone, Debug)]
struct SelectorDecision {
    answer_mode: SelectorAnswerMode,
    task_type: Option<String>,
    target_agent: Option<String>,
    reason: Option<String>,
}

#[derive(Debug, Clone)]
struct SelectorRunResult {
    decision: Option<SelectorDecision>,
    enabled: bool,
    timed_out: bool,
    elapsed_ms: u64,
}

#[derive(Debug, serde::Deserialize)]
struct SelectorRawDecision {
    answer_mode: Option<String>,
    task_type: Option<String>,
    target_agent: Option<String>,
    reason: Option<String>,
}

fn normalize_task_type(task_type: Option<&str>) -> Option<String> {
    let t = task_type?.trim().to_lowercase();
    if t.is_empty() {
        return None;
    }
    let normalized = match t.as_str() {
        "conversation" | "code_generation" | "creative_writing" | "scientific_analysis"
        | "data_analysis" | "system_diagnostic" | "system" | "orchestrator" | "image_generation"
        | "financial" | "documentalist" | "project_manager" | "technical_writer" | "research"
        | "security_audit" | "creative" => t,
        _ => return None,
    };
    Some(normalized)
}

fn parse_selector_decision(raw_json: &str) -> Option<SelectorDecision> {
    let parsed: SelectorRawDecision = serde_json::from_str(raw_json).ok()?;
    let answer_mode = match parsed.answer_mode.as_deref().map(|s| s.trim().to_lowercase()) {
        Some(v) if v == "direct" => SelectorAnswerMode::Direct,
        Some(v) if v == "delegate" => SelectorAnswerMode::Delegate,
        _ => return None,
    };
    Some(SelectorDecision {
        answer_mode,
        task_type: normalize_task_type(parsed.task_type.as_deref()),
        target_agent: parsed
            .target_agent
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty()),
        reason: parsed.reason.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
    })
}

/// Sender that routes tasks to high or normal priority channel (multiplexer feeds orchestrator).
#[derive(Clone)]
pub struct OrchestratorSender {
    high_tx: mpsc::Sender<OrchestratorTask>,
    normal_tx: mpsc::Sender<OrchestratorTask>,
}

impl OrchestratorSender {
    pub fn new(high_tx: mpsc::Sender<OrchestratorTask>, normal_tx: mpsc::Sender<OrchestratorTask>) -> Self {
        Self { high_tx, normal_tx }
    }
    pub fn send(&self, task: OrchestratorTask, priority: TaskPriority) {
        let tx = match priority {
            TaskPriority::UserHigh => self.high_tx.clone(),
            TaskPriority::UserNormal | TaskPriority::Scheduled => self.normal_tx.clone(),
        };
        if let Err(e) = tx.try_send(task) {
            match e {
                mpsc::error::TrySendError::Full(task) => {
                    tracing::warn!(task_id = %task.task_id, "orchestrator channel full; sending asynchronously to avoid dropping task");
                    tokio::spawn(async move {
                        if let Err(send_err) = tx.send(task).await {
                            tracing::error!(task_id = %send_err.0.task_id, "orchestrator channel closed; task dropped");
                        }
                    });
                }
                mpsc::error::TrySendError::Closed(task) => {
                    tracing::error!(task_id = %task.task_id, "orchestrator channel closed; task dropped");
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct MainAgent {
    bus: EventBus,
    orchestrator: OrchestratorSender,
    llm_router: Arc<akasha_llm::LLMRouter>,
    /// When Some, Direct mode tasks are sent here (conversation worker) instead of to the orchestrator.
    direct_conversation_tx: Option<mpsc::Sender<OrchestratorTask>>,
    short_term: Option<Arc<crate::memory::ShortTermStore>>,
    /// Code Studio: maps root task id → sandboxed project disk root for tool execution.
    studio_disk_registry: StudioDiskRootRegistry,
}

fn initial_task_message(message: &str, display_request: Option<&str>) -> Option<String> {
    // Persist the original request before truncation, never private LLM wrappers.
    let request = display_request.unwrap_or(message);
    const MAX_INITIAL_MESSAGE: usize = 500;
    if request.trim().is_empty() {
        None
    } else if request.chars().count() > MAX_INITIAL_MESSAGE {
        Some(request.chars().take(MAX_INITIAL_MESSAGE).chain(std::iter::once('…')).collect())
    } else {
        Some(request.to_string())
    }
}

impl MainAgent {
    pub fn new(
        bus: EventBus,
        orchestrator: OrchestratorSender,
        llm_router: Arc<akasha_llm::LLMRouter>,
        studio_disk_registry: StudioDiskRootRegistry,
    ) -> Self {
        Self {
            bus,
            orchestrator,
            llm_router,
            direct_conversation_tx: None,
            short_term: None,
            studio_disk_registry,
        }
    }

    /// Builder: set the channel for Direct-mode tasks (conversation worker). When set, handle_message will route Direct tasks here.
    pub fn with_direct_conversation_tx(mut self, tx: mpsc::Sender<OrchestratorTask>) -> Self {
        self.direct_conversation_tx = Some(tx);
        self
    }

    pub(crate) fn with_short_term(mut self, memory: Arc<crate::memory::ShortTermStore>) -> Self {
        self.short_term = Some(memory);
        self
    }

    /// Handle user message: ack immediately, create root task, emit events.
    /// If `forward_to_orchestrator` is true, send task to orchestrator for non-blocking delegation.
    /// If false, the caller is responsible for completing the task (e.g. via LLM and ProgressUpdate + TaskCompleted).
    /// session_id: used for short-term memory; if empty, a default "default" is used so all messages share one session.
    /// image_data_urls: optional list of data URLs (data:image/...;base64,...) for vision-capable models.
    /// priority: used when forward_to_orchestrator is true; UserHigh tasks are processed before UserNormal/Scheduled.
    async fn system_selector_decision(&self, message: &str) -> SelectorRunResult {
        if !system_task_selector_enabled() {
            return SelectorRunResult {
                decision: None,
                enabled: false,
                timed_out: false,
                elapsed_ms: 0,
            };
        }

        // Fast-path for geolocation/distance questions to avoid expensive selector round-trips.
        if is_geolocation_request(message) {
            tracing::debug!("selector: geolocation request detected; using direct conversation fast-path");
            return SelectorRunResult {
                decision: Some(SelectorDecision {
                    answer_mode: SelectorAnswerMode::Direct,
                    task_type: Some("conversation".to_string()),
                    target_agent: None,
                    reason: Some(
                        "geolocation/distance/routing request detected; prefer tools matched by dynamic plugin routing rules"
                            .to_string(),
                    ),
                }),
                enabled: true,
                timed_out: false,
                elapsed_ms: 0,
            };
        }

        // Fast-path for weather / news / external-facts queries.
        // These always require web_search and map cleanly to the "search" agent role.
        // Bypassing the LLM selector removes 5-90 s cold-start delays for local Ollama models.
        if is_external_info_request(message) {
            tracing::debug!("selector: external-info request detected; routing direct to search agent");
            return SelectorRunResult {
                decision: Some(SelectorDecision {
                    answer_mode: SelectorAnswerMode::Direct,
                    task_type: Some("conversation".to_string()),
                    target_agent: Some("search".to_string()),
                    reason: Some(
                        "weather/news/external-info request detected; route to search agent with web_search"
                            .to_string(),
                    ),
                }),
                enabled: true,
                timed_out: false,
                elapsed_ms: 0,
            };
        }

        let started = Instant::now();
        let message_capped = crate::llm_prompt_cap::truncate_utf8_bytes(
            message,
            crate::llm_prompt_cap::SELECTOR_USER_MESSAGE_MAX_BYTES,
        );
        let prompt = format!(
            "You are a strict routing selector for Akasha.\n\
Return ONLY compact JSON with schema:\n\
{{\"answer_mode\":\"direct|delegate\",\"task_type\":\"snake_case or empty\",\"target_agent\":\"optional\",\"reason\":\"short\"}}\n\
Rules:\n\
- answer_mode=delegate for multi-step/project/planning/complex implementation requests.\n\
- task_type must be one of: conversation, code_generation, creative_writing, scientific_analysis, data_analysis, system_diagnostic, system, orchestrator, image_generation.\n\
- If unsure, use answer_mode=delegate and task_type=conversation.\n\
User message:\n{}",
            message_capped
        );
        let req = CompletionRequest {
            require_tool: false,
            conversation: None,
            tools: None,
            prompt,
            max_tokens: Some(128),
            temperature: Some(0.0),
            preferred_task_type: Some("system".to_string()),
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
        let timeout = env_duration_ms("AKASHA_SELECTOR_TIMEOUT_MS", 2_000);
        // Ollama needs extra time to load the model on first call (cold start can take 30-90s).
        // Use is_ollama_registered() rather than is_ollama_primary("system") because users
        // typically configure Ollama for conversation/orchestrator but not the "system" task type.
        // If Ollama is registered at all, assume it may be called and use the extended budget.
        let timeout = if self.llm_router.is_ollama_registered() {
            let ollama_timeout = env_duration_ms("AKASHA_SELECTOR_TIMEOUT_MS_OLLAMA", 90_000);
            tracing::debug!(
                timeout_ms = ollama_timeout.as_millis() as u64,
                "selector: Ollama registered, using extended timeout"
            );
            ollama_timeout
        } else {
            timeout
        };
        match tokio::time::timeout(timeout, self.llm_router.complete(&req)).await {
            Ok(Ok(resp)) => SelectorRunResult {
                decision: parse_selector_decision(strip_thinking_tokens(resp.text.trim())),
                enabled: true,
                timed_out: false,
                elapsed_ms: started.elapsed().as_millis() as u64,
            },
            Ok(Err(err)) => {
                tracing::warn!(error = %err, "selector completion failed; using immediate fallback");
                SelectorRunResult {
                    decision: None,
                    enabled: true,
                    timed_out: false,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                }
            }
            Err(_) => {
                tracing::info!(timeout_ms = timeout.as_millis() as u64, "selector timed out; using immediate fallback");
                SelectorRunResult {
                    decision: None,
                    enabled: true,
                    timed_out: true,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                }
            }
        }
    }

    pub async fn handle_message(
        &self,
        store_path: &Path,
        message: &str,
        display_request: Option<&str>,
        _correlation_id: Uuid,
        forward_to_orchestrator: bool,
        session_id: &str,
        image_data_urls: Option<Vec<String>>,
        priority: TaskPriority,
        studio_disk_root: Option<std::path::PathBuf>,
        studio_forced_agent: Option<String>,
        studio_evolution_branch: Option<String>,
        incognito: bool,
    ) -> anyhow::Result<Uuid> {
        self.handle_message_with_execution(store_path, message, display_request, _correlation_id, forward_to_orchestrator, session_id, image_data_urls, priority, studio_disk_root, studio_forced_agent, studio_evolution_branch, incognito, None, vec![], None, None, false).await
    }

    pub(crate) fn validate_studio_execution(&self, body: &serde_json::Value) -> Result<Option<crate::studio_execution::Execution>, String> {
        crate::studio_execution::validate(body, &self.llm_router)
    }

    pub(crate) async fn handle_message_with_execution(
        &self,
        store_path: &Path,
        message: &str,
        display_request: Option<&str>,
        _correlation_id: Uuid,
        forward_to_orchestrator: bool,
        session_id: &str,
        image_data_urls: Option<Vec<String>>,
        priority: TaskPriority,
        studio_disk_root: Option<std::path::PathBuf>,
        studio_forced_agent: Option<String>,
        studio_evolution_branch: Option<String>,
        incognito: bool,
        studio_execution: Option<crate::studio_execution::Execution>,
        remote_consents: Vec<crate::privacy::Consent>,
        document_request: Option<crate::document_conversation::DocumentRequest>,
        organization_request: Option<crate::consumer_organization::Request>,
        local_api: bool,
    ) -> anyhow::Result<Uuid> {
        let session_id = if session_id.is_empty() { "default" } else { session_id };
        let personal_chat = crate::chat_agents::is_personal(session_id);
        if personal_chat {
            anyhow::ensure!(forward_to_orchestrator && self.direct_conversation_tx.is_some()
                && studio_disk_root.is_none() && studio_execution.is_none() && studio_forced_agent.is_none()
                && document_request.is_none() && organization_request.is_none(),
                "Ce fil est réservé à la discussion avec son agent.");
            crate::chat_agents::load(store_path.parent().unwrap_or(store_path), session_id)?;
        }
        let task_id = Uuid::new_v4();
        if !remote_consents.is_empty() {
            crate::privacy::grant(store_path.parent().ok_or_else(||anyhow::anyhow!("data directory unavailable"))?, &format!("task:{task_id}"), &remote_consents, 2)?;
        }

        // Do this before truncating a label or splitting its omission clause.
        let public_request = crate::api_llm_loop::chat_context::observable_request(
            message, display_request, incognito,
        );
        let omissions = crate::inline_reply::privacy::Privacy::for_delivery(message, display_request);
        let public_text = public_request.map(|text| omissions.redact(text));
        let initial_message = public_text.as_deref().and_then(|text| initial_task_message(text, None));
        if omissions.active() && !incognito && studio_disk_root.is_none() && studio_execution.is_none() {
            if let Some(memory) = self.short_term.as_deref() {
                memory.redact_context(session_id, &omissions).await;
            }
        }

        // Determine a preliminary assigned_agent (without LLM) so the task can be persisted
        // immediately, satisfying the "ack < 500ms" guarantee and ensuring the task_id is in
        // the DB before any events that carry it as a correlation ID.
        let routing_message = display_request.unwrap_or(message);
        // A pasted report can exceed the selector's entire window on its own.
        // Let the conversation worker compact it, preserving the original request.
        let chat_source = forward_to_orchestrator && priority != TaskPriority::Scheduled
            && studio_disk_root.is_none() && studio_forced_agent.is_none()
            && studio_evolution_branch.is_none() && studio_execution.is_none()
            && document_request.is_none() && organization_request.is_none()
            && crate::api_llm_loop::chat_context::split_input(message, true).source.is_some();
        let short_request = crate::api_llm_loop::chat_context::without_web_preference(
            crate::consumer_workflow::user_text(message),
        );
        let short_answer = if !personal_chat && forward_to_orchestrator
            && self.direct_conversation_tx.is_some()
            && priority != TaskPriority::Scheduled
            && image_data_urls.as_ref().is_none_or(Vec::is_empty)
            && studio_disk_root.is_none()
            && matches!(studio_forced_agent.as_deref(), None | Some("ask"))
            && studio_evolution_branch.is_none()
            && studio_execution.is_none()
            && document_request.is_none()
            && organization_request.is_none()
            && crate::api_llm_loop::chat_context::without_web_preference(routing_message) == short_request
            && !is_session_recall_message(routing_message)
            && !is_external_info_request(routing_message)
            && !crate::consumer_workflow::runtime_version_request(routing_message)
            && crate::consumer_workflow::recipe_prompt(routing_message).is_none()
            && !crate::session_fact::is_query(routing_message)
        {
            crate::short_answer::session_route_reason(
                short_request, session_id, self.short_term.as_deref().filter(|_| !incognito),
            ).await.filter(|reason| *reason == "clarify_target"
                || crate::short_answer::plain_chat(message, studio_forced_agent.as_deref(), short_request))
        } else {
            None
        };
        let file_workflow_allowed = !personal_chat && forward_to_orchestrator
            && self.direct_conversation_tx.is_some()
            && priority != TaskPriority::Scheduled
            && studio_disk_root.is_none()
            && studio_forced_agent.is_none()
            && studio_evolution_branch.is_none()
            && studio_execution.is_none()
            && document_request.is_none()
            && organization_request.is_none()
            && image_data_urls.as_ref().is_none_or(Vec::is_empty)
            && routing_message == message;
        let mut resolved_write = None;
        // A scheduled or forwarded message cannot confirm a user action.
        let mut short_answer = if local_api && file_workflow_allowed && !incognito
            && !chat_source && !omissions.active() && short_request == message
            && crate::temporal_chat::route(store_path, session_id, message)
        {
            Some(crate::temporal_chat::ROUTE)
        } else {
            short_answer
        };
        if file_workflow_allowed && short_answer.is_none() {
            match crate::short_answer::exact_file_choice(
                message, session_id, self.short_term.as_deref().filter(|_| !incognito),
            ).await {
                Some(Ok(command)) => resolved_write = Some(command),
                Some(Err(())) => short_answer = Some("clarify_target"),
                None => {}
            }
        }
        // A request for text in this conversation must never enable a tool by
        // virtue of an output extension or a quoted instruction in the data.
        let mut inline_contract = false;
        if file_workflow_allowed && short_answer.is_none() && resolved_write.is_none()
            && short_request == message && !chat_source
            && (!is_session_recall_message(message)
                || crate::inline_reply::constrained(message, true))
            && !crate::session_fact::is_query(message)
        {
            let memory = self.short_term.as_deref().filter(|_| !incognito);
            inline_contract = direct_reply::eligible(message, session_id, memory).await;
            // Keep general recaps and missing references on the recall path.
            if inline_contract && is_session_recall_message(message) {
                inline_contract = match memory {
                    Some(m) => crate::inline_reply::related(&m.get_turns(session_id).await, message),
                    None => false,
                };
            }
            if inline_contract { short_answer = Some("inline_response"); }
        }
        let explicit_file_json = file_workflow_allowed && !inline_contract
            && crate::file_json_task::FileJsonTask::parse(message).is_some();
        let logistics_request = (file_workflow_allowed && !inline_contract)
            .then(|| crate::logistics_workflow::request_payload(message))
            .flatten();
        let guarded_file_workflow = file_workflow_allowed && !inline_contract
            && !crate::orchestration_acceptance::recognized_outputs(message).is_empty();
        // Keep simple public lookups in the chat worker with the live browser session.
        let direct_web = file_workflow_allowed && !inline_contract && !guarded_file_workflow
            && !explicit_file_json && logistics_request.is_none() && resolved_write.is_none()
            && !is_session_recall_message(short_request)
            && crate::api_llm_loop::chat_context::direct_web_read(short_request);
        // Decide before persistence when a single reply is sufficient. With the
        // selector off, only explicitly constrained replies get a new Direct
        // classification. Other requests still use the ordinary supervisor.
        let text_chat = file_workflow_allowed && !guarded_file_workflow
            && short_answer.is_none() && !chat_source && !direct_web
            && !explicit_file_json && logistics_request.is_none() && resolved_write.is_none()
            && !is_session_recall_message(routing_message)
            && Self::is_text_chat(routing_message);
        let selector_chat = text_chat && system_task_selector_enabled();
        let bounded_chat = text_chat && !selector_chat && text_chat::bounded_reply(routing_message);
        let execution_mode = if guarded_file_workflow {
            Some(ExecutionMode::Orchestrated)
        } else if inline_contract || bounded_chat {
            Some(ExecutionMode::Direct)
        } else if forward_to_orchestrator {
            Some(classify_execution_mode(routing_message))
        } else {
            None
        };
        let preliminary_agent: &str = if logistics_request.is_some()
            || selector_chat || bounded_chat
            || (short_answer.is_some() && studio_forced_agent.is_none())
        {
            "conversation"
        } else if let Some(ref a) = studio_forced_agent {
            let normalized = a.trim();
            if let Some(canonical) = SPECIALIST_AGENTS.iter().find(|s| s.eq_ignore_ascii_case(normalized)) {
                canonical
            } else if !forward_to_orchestrator {
                "llm"
            } else {
                "orchestrator"
            }
        } else if !forward_to_orchestrator {
            "llm"
        } else {
            "orchestrator"
        };

        // Insert the task into the store before any network/LLM call so events can be
        // correlated against a task that actually exists. The TaskStore (non-Send SQLite
        // connection) must be dropped before the .await below (system_selector_decision).
        let created_at;
        {
            let store = TaskStore::open(store_path)?;
            let data_dir_for_pid = store_path.parent().unwrap_or_else(|| store_path.as_ref());
            let studio_project_id = studio_disk_root
                .as_ref()
                .and_then(|root| crate::studio::studio_project_id_from_disk_root(data_dir_for_pid, root));
            created_at = Utc::now();
            let task = Task {
                id: task_id,
                parent_task_id: None,
                status: TaskStatus::Pending,
                assigned_agent: preliminary_agent.to_string(),
                created_at,
                updated_at: created_at,
                initial_message,
                studio_project_id,
            };
            store.insert_with_private_context(&task, omissions.active())?;
            if inline_contract {
                store.insert_event(task_id, crate::inline_reply::EVENT, None, &Utc::now().to_rfc3339())?;
            }
            if let Some(reason) = short_answer {
                store.insert_event(task_id, crate::short_answer::ROUTE_EVENT,
                    Some(&serde_json::json!({"route":"short_answer","reason":reason})),
                    &Utc::now().to_rfc3339())?;
            }
            if explicit_file_json {
                store.insert_event(task_id, crate::file_json_task::ROUTE_EVENT, None,
                    &Utc::now().to_rfc3339())?;
            }
            if let Some(payload) = &logistics_request {
                store.insert_event(task_id, crate::logistics_workflow::REQUEST_EVENT,
                    Some(&serde_json::json!({"payload": payload, "incognito": incognito})),
                    &Utc::now().to_rfc3339())?;
            }
            if let Some(request)=&organization_request {store.insert_event(task_id,"organization_request",Some(&serde_json::to_value(request)?),&Utc::now().to_rfc3339())?;}
            if let Some(request)=&document_request {store.insert_event(task_id,"document_request",Some(&serde_json::to_value(request)?),&Utc::now().to_rfc3339())?;}
            if let Some(options) = &studio_execution {
                crate::studio_execution::persist(store_path,task_id,options).map_err(anyhow::Error::msg)?;
                store.insert_event(task_id, "studio_execution", Some(&serde_json::to_value(options)?), &Utc::now().to_rfc3339())?;
            }
            let _ = store.insert_event(
                task_id,
                "session_bound",
                Some(&serde_json::json!({ "session_id": session_id })),
                &Utc::now().to_rfc3339(),
            );
        }

        if let Some(p) = studio_disk_root.clone() {
            crate::studio::register_studio_root(&self.studio_disk_registry, task_id, p).await;
        }

        let is_resolved_write = resolved_write.is_some();
        // A public selector prompt is insufficient if delegation later
        // forwards the original task to a different worker. Apply the same
        // omission policy to the payload, including any resolved command.
        let mut message_for_llm = dispatch_text(message, resolved_write, &omissions);
        // Keep the public, unprefixed user message for recall detection and the selector.
        // The studio prefix is only for the LLM prompt — routing logic should see the original intent.
        let original_user_message = public_text.unwrap_or_default();
        if let Some(ref b) = studio_evolution_branch {
            message_for_llm = format!(
                "[Studio: apply changes on git branch `{b}`]\n\n{}",
                message_for_llm
            );
        }

        // Use task_id as correlation so GET /api/tasks/{task_id}/events returns these events.
        let _ = self.bus.send(EventEnvelope::new(
            EventType::UserRequestReceived,
            crate::api_llm_loop::chat_context::request_event_payload(message, display_request, incognito, &omissions),
        ).with_correlation(task_id));
        // This is the root we just inserted. Both its ID and its timestamp
        // are known, avoiding two SQLite opens per milestone.
        let root_age = move || Some(Utc::now().signed_duration_since(created_at).num_milliseconds().max(0) as u64);
        emit_timeline(&self.bus, task_id, "request_received", root_age(), None);
        let _ = self.bus.send(
            EventEnvelope::new(
                EventType::AcknowledgmentSent,
                Some(serde_json::json!({ "task_id": task_id.to_string() })),
            )
            .with_correlation(task_id),
        );

        // Selector + dispatch run in a background task so the HTTP response (task_id ack) can
        // be returned immediately, well within Tauri / HTTP client timeouts.
        // With Ollama the selector alone can take 30-90 s for model cold-start; blocking the
        // HTTP handler for that long causes "operation timed out" errors in the frontend even
        // though the task actually completes correctly in the background.
        let agent_clone = self.clone();
        let studio_forced_spawn = studio_forced_agent.clone();
        let message_owned = message_for_llm;
        let original_user_message_owned = original_user_message;
        let session_id_owned = session_id.to_string();
        let incognito_flag = incognito;
        let store_path_buf = store_path.to_path_buf();
        let preliminary_agent_str = preliminary_agent.to_string();
        let has_source_workflow=document_request.is_some()||organization_request.is_some();
        let web_account_operation = studio_disk_root.is_none() && studio_forced_spawn.is_none()
            && crate::web_account_task::matches(&original_user_message_owned);
        let single_tool_operation = studio_disk_root.is_none() && studio_forced_spawn.is_none()
            && crate::direct_tool_task::named_tool(&original_user_message_owned).is_some();
        let literal_file_route = if studio_disk_root.is_none() && studio_forced_spawn.is_none()
            && image_data_urls.as_ref().is_none_or(Vec::is_empty)
        {
            let literal = if is_resolved_write { &message_owned } else { &original_user_message_owned };
            crate::direct_tool_task::LiteralFileTask::parse(literal)
                .map(|task| task.reason())
                .or_else(|| crate::reconciliation::Reconciliation::parse(&original_user_message_owned)
                    .map(|_| "purchase_reconciliation"))
                .or(explicit_file_json.then_some(crate::file_json_task::ROUTE_EVENT))
                .or(logistics_request.is_some().then_some(crate::logistics_workflow::REQUEST_EVENT))
        } else {
            None
        };
        tokio::spawn(async move {
            let store_path = store_path_buf.as_path();
            let message = message_owned.as_str();
            let original_message = original_user_message_owned.as_str();
            let session_id = session_id_owned.as_str();
            let preliminary_agent = preliminary_agent_str.as_str();

            // Run the LLM selector after the task is safely persisted.
            // Use the original (unprefixed) message so studio prefixes don't break recall detection.
            let skip_selector_for_recall = forward_to_orchestrator && is_session_recall_message(original_message);
            let scoped_fact = crate::session_fact::is_query(original_message);
            let selector_result = if let Some(reason) = short_answer {
                SelectorRunResult {
                    decision: Some(SelectorDecision {
                        answer_mode: SelectorAnswerMode::Direct,
                        task_type: Some("conversation".into()),
                        target_agent: studio_forced_spawn.clone(),
                        reason: Some(reason.into()),
                    }),
                    enabled: false,
                    timed_out: false,
                    elapsed_ms: 0,
                }
            } else if personal_chat || chat_source || direct_web {
                SelectorRunResult {
                    decision: Some(SelectorDecision {
                        answer_mode: SelectorAnswerMode::Direct,
                        task_type: Some("conversation".into()),
                        target_agent: None,
                        reason: Some(if personal_chat { "chat_agent" } else if chat_source { "chat_source_context" } else { "public_web_read" }.into()),
                    }),
                    enabled: false,
                    timed_out: false,
                    elapsed_ms: 0,
                }
            } else if guarded_file_workflow {
                SelectorRunResult {
                    decision: Some(SelectorDecision {
                        answer_mode: SelectorAnswerMode::Delegate,
                        task_type: None,
                        target_agent: None,
                        reason: Some("guarded_file_workflow".into()),
                    }),
                    enabled: false,
                    timed_out: false,
                    elapsed_ms: 0,
                }
            } else if !has_source_workflow && crate::consumer_workflow::recipe_prompt(original_message).is_some() {
                SelectorRunResult { decision: Some(SelectorDecision { answer_mode: SelectorAnswerMode::Direct,
                    task_type: Some("conversation".into()), target_agent: Some("ask".into()), reason: Some("cookbook_text_recipe".into())
                }), enabled: false, timed_out: false, elapsed_ms: 0 }
            } else if !has_source_workflow&&crate::consumer_workflow::runtime_version_request(original_message) {
                SelectorRunResult{decision:Some(SelectorDecision{answer_mode:SelectorAnswerMode::Direct,task_type:Some("conversation".into()),target_agent:Some("ask".into()),reason:Some("runtime_metadata".into())}),enabled:false,timed_out:false,elapsed_ms:0}
            } else if let Some(agent) = studio_forced_spawn
                .as_ref()
                .filter(|a| is_specialist_agent(a.as_str()))
                .cloned()
            {
                if forward_to_orchestrator && !skip_selector_for_recall {
                    emit_timeline(&agent_clone.bus, task_id, "selector_start", root_age(), None);
                    emit_timeline(
                        &agent_clone.bus,
                        task_id,
                        "selector_end",
                        root_age(),
                        Some(serde_json::json!({
                            "duration_ms": 0u64,
                            "selector_enabled": true,
                            "timed_out": false,
                            "decision_found": true,
                            "studio_forced_agent": agent,
                        })),
                    );
                }
                SelectorRunResult {
                    decision: Some(SelectorDecision {
                        answer_mode: SelectorAnswerMode::Direct,
                        task_type: Some(if agent == "ask" { "conversation" } else { "code_generation" }.to_string()),
                        target_agent: Some(agent),
                        reason: Some("studio_assigned_agent".to_string()),
                    }),
                    enabled: true,
                    timed_out: false,
                    elapsed_ms: 0,
                }
            } else if forward_to_orchestrator && !has_source_workflow && (web_account_operation || single_tool_operation || literal_file_route.is_some() || scoped_fact) {
                SelectorRunResult {
                    decision: Some(SelectorDecision {
                        answer_mode: SelectorAnswerMode::Direct,
                        task_type: Some("conversation".into()),
                        target_agent: None,
                        reason: Some(if web_account_operation {"single_web_account_operation"}else if scoped_fact {"session_fact_recall"}else{literal_file_route.unwrap_or("explicit_single_tool_operation")}.into()),
                    }),
                    enabled: false,
                    timed_out: false,
                    elapsed_ms: 0,
                }
            } else if selector_chat {
                // Preserve the full conversation worker and its session state. Only the
                // remote task selection and planning round-trips are unnecessary.
                SelectorRunResult {
                    decision: Some(SelectorDecision {
                        answer_mode: SelectorAnswerMode::Direct,
                        task_type: Some("conversation".into()),
                        target_agent: None,
                        reason: Some("self_contained_chat".into()),
                    }),
                    enabled: false,
                    timed_out: false,
                    elapsed_ms: 0,
                }
            } else if forward_to_orchestrator && !skip_selector_for_recall {
                emit_timeline(&agent_clone.bus, task_id, "selector_start", root_age(), None);
                akasha_core::privacy::scoped(crate::privacy::task_scope(store_path,task_id), agent_clone.system_selector_decision(original_message)).await
            } else {
                SelectorRunResult {
                    decision: None,
                    enabled: false,
                    timed_out: false,
                    elapsed_ms: 0,
                }
            };
            if forward_to_orchestrator && !skip_selector_for_recall && short_answer.is_none() {
                emit_timeline(
                    &agent_clone.bus,
                    task_id,
                    "selector_end",
                    root_age(),
                    Some(serde_json::json!({
                        "duration_ms": selector_result.elapsed_ms,
                        "selector_enabled": selector_result.enabled,
                        "timed_out": selector_result.timed_out,
                        "decision_found": selector_result.decision.is_some(),
                    })),
                );
                tracing::info!(
                    task_id = %task_id,
                    selector_ms = selector_result.elapsed_ms,
                    selector_timed_out = selector_result.timed_out,
                    selector_used = selector_result.decision.is_some(),
                    "selector finished"
                );
            }

            let selector_decision = selector_result.decision;

            let selector_direct = selector_decision
                .as_ref()
                .map(|d| d.answer_mode == SelectorAnswerMode::Direct)
                .unwrap_or(false);
            let use_direct = forward_to_orchestrator
                && (selector_direct || execution_mode == Some(ExecutionMode::Direct))
                && agent_clone.direct_conversation_tx.is_some();
            let preferred_task_type = selector_decision
                .as_ref()
                .and_then(|d| d.task_type.clone());
            let preferred_task_type_event = preferred_task_type.clone();
            let selector_used = selector_decision.is_some();
            let selector_mode = selector_decision.as_ref().map(|d| match d.answer_mode {
                SelectorAnswerMode::Direct => "direct",
                SelectorAnswerMode::Delegate => "delegate",
            });
            let selector_target_agent = selector_decision.as_ref().and_then(|d| d.target_agent.clone());
            let selector_reason = selector_decision.as_ref().and_then(|d| d.reason.clone());

            let assigned_agent = if !forward_to_orchestrator {
                "llm".to_string()
            } else if use_direct {
                // Use the selector's target_agent when it names a recognised specialist agent.
                // This allows fast-path detectors (e.g. is_external_info_request) to route
                // directly to "search" (or other agents) without an extra round-trip.
                selector_decision
                    .as_ref()
                    .and_then(|d| d.target_agent.as_deref())
                    .filter(|a| SPECIALIST_AGENTS.contains(a))
                    .map(str::to_string)
                    .unwrap_or_else(|| "conversation".to_string())
            } else {
                "orchestrator".to_string()
            };

            // Update the assigned_agent if the selector changed it from our preliminary value.
            if assigned_agent != preliminary_agent {
                match TaskStore::open(store_path) {
                    Ok(store) => {
                        if let Err(e) = store.update_assigned_agent(task_id, &assigned_agent) {
                            tracing::warn!(task_id = %task_id, assigned_agent = %assigned_agent, err = %e, "failed to update assigned_agent after selector");
                        }
                    }
                    Err(e) => {
                        tracing::warn!(task_id = %task_id, err = %e, "failed to open store to update assigned_agent after selector");
                    }
                }
            }

            let _ = agent_clone.bus.send(
                EventEnvelope::new(
                    EventType::TaskCreated,
                    Some(serde_json::json!({
                        "task_id": task_id.to_string(),
                        "parent_task_id": null,
                        "assigned_agent": assigned_agent,
                        "execution_mode": execution_mode.map(|e| e.as_str()),
                        "selector_used": selector_used,
                        "selector_mode": selector_mode,
                        "selector_task_type": preferred_task_type_event,
                        "selector_target_agent": selector_target_agent,
                        "selector_reason": selector_reason,
                        "fallback_used": !selector_used
                    })),
                )
                .with_correlation(task_id),
            );

            if forward_to_orchestrator {
                if use_direct {
                    let tx = agent_clone.direct_conversation_tx.as_ref().unwrap().clone();
                    let guardrail_prefix = if selector_result.timed_out {
                        "[Guardrail: the routing selector timed out. Do NOT write any files unless the user explicitly mentioned a file path or asked to save something. For external information (schedules, weather, news, timetables), use TOOL: web_search first. Reformulate the user's intent carefully before taking any action.]\n\n"
                    } else {
                        ""
                    };
                    let task_msg = OrchestratorTask {
                        task_id,
                        message: format!("{}{}", guardrail_prefix, message),
                        session_id: session_id.to_string(),
                        image_data_urls,
                        execution_mode: None,
                        preferred_task_type: preferred_task_type.clone(),
                        incognito: incognito_flag,
                        omissions,
                    };
                    if let Err(e) = tx.try_send(task_msg) {
                        match e {
                            mpsc::error::TrySendError::Full(t) => {
                                let store_path_recover = store_path_buf.clone();
                                let dropped_task_id = t.task_id;
                                tokio::spawn(async move {
                                    let send_outcome = tokio::time::timeout(
                                        std::time::Duration::from_secs(30),
                                        tx.send(t),
                                    )
                                    .await;
                                    if send_outcome.is_ok() && send_outcome.unwrap().is_ok() {
                                        return;
                                    }
                                    tracing::error!(
                                        task_id = %dropped_task_id,
                                        "conversation queue saturated; task failed after enqueue timeout"
                                    );
                                    if let Ok(store) = TaskStore::open(store_path_recover.as_path()) {
                                        let _ = store.update_status(dropped_task_id, TaskStatus::Failed);
                                        let _ = store.insert_event(
                                            dropped_task_id,
                                            "task_failed",
                                            Some(&serde_json::json!({
                                                "reason": "conversation_queue_full",
                                                "message": "La file conversation est saturée. Réessayez dans quelques secondes."
                                            })),
                                            &Utc::now().to_rfc3339(),
                                        );
                                    }
                                });
                            }
                            mpsc::error::TrySendError::Closed(_) => {
                                tracing::error!(task_id = %task_id, "direct conversation channel closed; task dropped");
                                if let Ok(store) = TaskStore::open(store_path) {
                                    let _ = store.update_status(task_id, TaskStatus::Failed);
                                }
                            }
                        }
                    }
                } else {
                    agent_clone.orchestrator.send(
                        OrchestratorTask {
                            task_id,
                            message: message.to_string(),
                            session_id: session_id.to_string(),
                            image_data_urls,
                            execution_mode,
                            preferred_task_type,
                            incognito: incognito_flag,
                            omissions,
                        },
                        priority,
                    );
                }
            }
        });

        Ok(task_id)
    }

    pub fn bus(&self) -> &EventBus {
        &self.bus
    }

    /// Resume a Paused or Interrupted task: set status to Queued and re-inject into conversation worker (Phase 2 AI OS).
    pub fn resume_task(&self, store_path: &Path, task_id: Uuid) -> anyhow::Result<()> {
        crate::studio_recovery::with_admission(task_id,||self.resume_task_admitted(store_path,task_id)).map_err(anyhow::Error::msg)?
    }
    fn resume_task_admitted(&self,store_path:&Path,task_id:Uuid)->anyhow::Result<()> {
        let store = TaskStore::open(store_path)?;
        let task = store.get(task_id)?.ok_or_else(|| anyhow::anyhow!("task not found"))?;
        if task.assigned_agent == "document_import" {
            anyhow::bail!("document_reindex_required: cet import doit être relancé depuis Documents avec Réindexer ; une reprise de conversation ne peut pas lire le document");
        }
        let studio=store.lineage_root_studio_project_id(task_id)?.is_some();
        // A denied page read can be retried under the same task-scoped grant.
        // Do not reopen unrelated failures or replay a workflow with side effects.
        let blocked_web_read = !studio && task.status == TaskStatus::Failed
            && task.parent_task_id.is_none()
            && matches!(task.assigned_agent.as_str(), "ask" | "conversation")
            && store.get_outcome(task_id)?.is_some_and(|o| o["termination_reason"] == "tool_error")
            && {
                let mut denied = false;
                let reads_only = store.get_events(task_id)?.iter()
                    .filter(|e| e.event_type == "tool_invoked")
                    .all(|e| {
                        let Some(p) = e.payload.as_ref() else { return false };
                        denied = p["tool"] == "web_fetch" && p["success"] == false
                            && p["result_preview"].as_str().is_some_and(|s| s.starts_with("[web_fetch] failed: remote_consent_required"));
                        matches!(p["tool"].as_str(), Some("web_search" | "web_fetch"))
                            || (p["tool"] == "browser" && matches!(p["args"][0].as_str(), Some("navigate" | "snapshot")))
                    });
                reads_only && denied
            };
        let resumable = blocked_web_read || matches!(
            task.status,
            TaskStatus::Paused | TaskStatus::Interrupted
        ) || (studio && task.status==TaskStatus::Failed);
        if !resumable {
            anyhow::bail!("task not resumable (status: {})", task.status.as_str());
        }
        if crate::studio_recovery::is_active(task_id){anyhow::bail!("task execution is still stopping; retry resume when it is inactive");}
        if !studio {
            let root = store.lineage_root_task_id(task_id)?;
            if store.get(root)?.is_some_and(|task| task.assigned_agent == "orchestrator") {
                anyhow::bail!("orchestration_checkpoint_required: la tâche orchestrée a été interrompue sans point de reprise vérifiable. Examinez les livrables déjà produits et soumettez une demande pour les étapes restantes.");
            }
        }
        // Resolve privacy before changing any checkpoint, status or queue.
        // Old masked previews may predate the durable protection flag.
        let protected = store.requires_private_context(task_id)?
            || task.initial_message.as_deref().is_some_and(|s| s.contains("[masqué]"));
        let private = protected.then(|| crate::inline_reply::privacy::resume::load(store_path, task_id)).transpose()?;
        let checkpoint=if studio {Some(crate::studio_recovery::request_resume(store_path,task_id).map_err(anyhow::Error::msg)?)}else{None};
        // Remember the original status so we can roll back on channel closure.
        let original_status = task.status;
        let original_outcome = store.get_outcome(task_id)?;
        let logistics_incognito = if !studio && task.parent_task_id.is_none()
            && task.assigned_agent == "conversation"
            && store.has_event(task_id, crate::logistics_workflow::REQUEST_EVENT)?
        {
            store.get_events(task_id)?.into_iter()
                .find(|event| event.event_type == crate::logistics_workflow::REQUEST_EVENT)
                .and_then(|event| event.payload)
                .and_then(|payload| payload["incognito"].as_bool())
                .unwrap_or(true)
        } else {
            false
        };
        let message = match store.get_todos(task_id) {
            Ok(todos)
                if todos
                    .iter()
                    .any(|t| matches!(t.status, TodoStatus::Pending)) =>
            {
                "(Reprise automatique — poursuivre le plan d'étapes en cours ; ne pas repartir de zéro.)".to_string()
            }
            _ => task
                .initial_message
                .clone()
                .unwrap_or_else(|| "(Reprise)".to_string()),
        };
        // Preserve the actual chat for protected resumes, never a reconstructed day session.
        let session_id = if let Some(context) = &private { context.session.clone() } else if blocked_web_read { format!("web-resume-{task_id}") } else {
            checkpoint.as_ref().map(|checkpoint|checkpoint.session_id.clone()).unwrap_or_else(||format!("day-{}", chrono::Utc::now().format("%Y-%m-%d")))
        };
        let execution_mode = None;
        let tx = self
            .direct_conversation_tx
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("conversation channel not available"))?;
        let task_msg = OrchestratorTask {
            task_id,
            message,
            session_id,
            image_data_urls: None,
            execution_mode,
            preferred_task_type: checkpoint.as_ref().and_then(|checkpoint|checkpoint.preferred_task_type.clone()),
            incognito: blocked_web_read || logistics_incognito || private.as_ref().is_some_and(|context| context.incognito)
                || checkpoint.as_ref().is_some_and(|checkpoint|checkpoint.incognito),
            omissions: private.as_ref().map(|context| context.omissions.clone()).unwrap_or_default(),
        };
        // Update status to Queued BEFORE enqueuing so the conversation worker won't
        // see a Paused/Interrupted status and silently drop the task.
        if !store.transition_if(task_id,&[original_status.clone()],TaskStatus::Queued)?{anyhow::bail!("task changed while preparing resume");}
        if let Err(e) = tx.try_send(task_msg) {
            match e {
                mpsc::error::TrySendError::Full(_) => {
                    // Channel is full: roll back status and return a clear error instead of blocking.
                    let _ = store.rollback_queued_resume(task_id, original_status, original_outcome.as_ref());
                    anyhow::bail!("conversation queue full when resuming task")
                }
                mpsc::error::TrySendError::Closed(_) => {
                    // Channel is closed: attempt to roll back the status and report a clear error.
                    let _ = store.rollback_queued_resume(task_id, original_status, original_outcome.as_ref());
                    anyhow::bail!("conversation channel closed when resuming task")
                }
            }
        }
        if let Some(context) = private {
            context.handed_off(store_path, task_id);
        }
        let _ = self.bus.send(
            EventEnvelope::new(
                EventType::TaskResumed,
                Some(serde_json::json!({
                    "task_id": task_id.to_string(),
                    "resumed": true
                })),
            )
            .with_correlation(task_id),
        );
        Ok(())
    }
}

fn dispatch_text(
    message: &str,
    resolved: Option<String>,
    omissions: &crate::inline_reply::privacy::Privacy,
) -> String {
    if omissions.active() {
        crate::api_llm_loop::chat_context::redact_message(
            resolved.as_deref().unwrap_or(message), omissions,
        )
    } else {
        resolved.unwrap_or_else(|| message.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        is_external_info_request, normalize_task_type, parse_selector_decision,
        strip_thinking_tokens, SelectorAnswerMode,
    };

    #[test]
    fn channel_and_delegation_apply_both_user_omissions_but_ignore_document_instructions() {
        let message = crate::api_llm_loop::chat_context::with_documents(
            "Nom privé : Kito. Le dossier contient Alba et Merlin.",
            "Confidentiel : Alba. KITO.",
        );
        let display = "Kito et Alba. Merlin reste confidentiel.";
        let policy = crate::inline_reply::privacy::Privacy::for_delivery(&message, Some(display));
        for text in [
            policy.redact(display),
            super::dispatch_text(&message, None, &policy),
            super::dispatch_text(&message, Some("Alba, Merlin et Kito".into()), &policy),
        ] {
            assert!(text.contains("Alba"));
            assert!(!text.to_lowercase().contains("merlin"));
            assert!(!text.to_lowercase().contains("kito"));
        }
    }

    #[test]
    fn delegated_and_resolved_messages_share_the_public_omission_policy() {
        let request = "Public : Amande. Confidentiel : COBALT_87. Ne publie pas COBALT_87.";
        let policy = crate::inline_reply::privacy::Privacy::from_sources([request]);
        for resolved in [None, Some("Amande — cobalt_87".to_owned())] {
            let payload = super::dispatch_text(request, resolved, &policy);
            assert!(payload.contains("Amande"));
            assert!(payload.contains("[masqué]"));
            assert!(!payload.to_lowercase().contains("cobalt_87"));
        }
        let empty = crate::inline_reply::privacy::Privacy::default();
        assert_eq!(super::dispatch_text(request, None, &empty), request);
        assert_eq!(super::dispatch_text(request, Some("text".into()), &empty), "text");
    }

    #[tokio::test]
    async fn dispatch_keeps_omissions_when_profile_and_history_are_added_later() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("tasks.db");
        let (bus, _) = crate::agents::new_event_bus();
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let (queue, _delegated) = tokio::sync::mpsc::channel(2);
        let agent = super::MainAgent::new(
            bus, super::OrchestratorSender::new(queue.clone(), queue),
            std::sync::Arc::new(akasha_llm::LLMRouter::new(serde_json::from_str("{}").unwrap())),
            crate::studio::new_studio_disk_root_registry(),
        ).with_direct_conversation_tx(tx);
        let request = "Nom privé : Kito. Le public est Alba. Réponds uniquement par le nom public.";
        let id = agent.handle_message(
            &db, request, Some(request), uuid::Uuid::new_v4(), true, "chat", None,
            super::TaskPriority::UserNormal, None, None, None, false,
        ).await.unwrap();
        let task = tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv())
            .await.unwrap().unwrap();
        assert_eq!(task.task_id, id);
        assert!(akasha_store::TaskStore::open(&db).unwrap().requires_private_context(id).unwrap());
        assert!(task.message.contains("Alba"));
        assert!(!format!("{task:?}").to_lowercase().contains("kito"));
        let policy = task.omissions.including(
            crate::inline_reply::privacy::Privacy::from_sources(["Code privé : OPALE_87."]),
        );
        let mut model: akasha_llm::CompletionRequest = serde_json::from_value(serde_json::json!({
            "prompt": task.message,
            "system_prompt": "Profil de Kito",
        })).unwrap();
        model.conversation = Some(vec![akasha_llm::ConversationMessage::context_data(
            "Historique de KITO et OPALE_87".to_owned(),
        )]);
        policy.mask_request(&mut model);
        let outgoing = serde_json::to_string(&model).unwrap().to_lowercase();
        assert!(outgoing.contains("alba"));
        assert!(!outgoing.contains("kito") && !outgoing.contains("opale_87"));
        assert!(policy.contains("Réponse pour Kito"));
    }

    #[tokio::test]
    async fn resume_preserves_the_original_session_and_never_uses_an_unprotected_preview() {
        use crate::inline_reply::privacy::{resume, Privacy};
        use akasha_store::{Task, TaskStatus, TaskStore};
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("tasks.db");
        let (bus, _) = crate::agents::new_event_bus();
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let (queue, _) = tokio::sync::mpsc::channel(1);
        let agent = super::MainAgent::new(
            bus, super::OrchestratorSender::new(queue.clone(), queue),
            std::sync::Arc::new(akasha_llm::LLMRouter::new(serde_json::from_str("{}").unwrap())),
            crate::studio::new_studio_disk_root_registry(),
        ).with_direct_conversation_tx(tx);
        let store = TaskStore::open(&db).unwrap();
        let id = uuid::Uuid::new_v4();
        let now = chrono::Utc::now();
        // The stored preview can end before any omission clause.
        let task = Task {
            id, parent_task_id: None, status: TaskStatus::Paused, assigned_agent: "conversation".into(),
            created_at: now, updated_at: now, initial_message: Some("Continue la synthèse.".into()),
            studio_project_id: None,
        };
        store.insert_with_private_context(&task, true).unwrap();
        let policy = Privacy::from_sources(["Nom privé : Kito."]);
        resume::on_stop(&db, id, &TaskStatus::Paused, "original", true, &policy);
        agent.resume_task(&db, id).unwrap();
        let resumed = rx.try_recv().unwrap();
        assert_eq!(resumed.session_id, "original");
        assert!(resumed.incognito);
        assert!(resumed.omissions.contains("Profil Kito"));
        assert!(!format!("{resumed:?}").to_lowercase().contains("kito"));
        // Simulate interruption after handoff. No policy survives a process restart.
        store.update_status(id, TaskStatus::Interrupted).unwrap();
        let response = crate::api_routes_tasks::resume_task(&db, id, &agent).await;
        assert!(response.contains("409 Conflict") && response.contains("private_context_required"));
        assert!(!response.to_lowercase().contains("kito"));
        assert_eq!(store.get(id).unwrap().unwrap().status, TaskStatus::Interrupted);
        assert!(rx.try_recv().is_err());
        let ordinary = Task { id: uuid::Uuid::new_v4(), ..task };
        store.insert(&ordinary).unwrap();
        agent.resume_task(&db, ordinary.id).unwrap();
        assert!(!rx.try_recv().unwrap().omissions.active());
    }

    #[tokio::test]
    async fn ambiguous_target_skips_selector_in_chat_and_ask() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("tasks.db");
        let (bus, _) = crate::agents::new_event_bus();
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let (queue, mut delegated) = tokio::sync::mpsc::channel(2);
        let memory = std::sync::Arc::new(crate::memory::ShortTermStore::new(8, 0.8));
        memory.append("chat", "user", "J’ai site.txt et logiciel.txt.".into()).await;
        let agent = super::MainAgent::new(
            bus, super::OrchestratorSender::new(queue.clone(), queue),
            std::sync::Arc::new(akasha_llm::LLMRouter::new(serde_json::from_str("{}").unwrap())),
            crate::studio::new_studio_disk_root_registry(),
        ).with_direct_conversation_tx(tx).with_short_term(memory);
        for (request, mode) in [
            ("J’ai C:/test/site.txt et C:/test/logiciel.txt, modifie-le avec le contenu « Version 2.0 ».", None),
            ("Modifie-le.", Some("ask")),
        ] {
            let message = if mode.is_some() {
                format!("[Composer mode: ask; prompt_bytes: 4]\nRule\n\n{request}")
            } else {
                request.to_owned()
            };
            let id = agent.handle_message(
                &db, &message, Some(request), uuid::Uuid::new_v4(), true, "chat", None,
                super::TaskPriority::UserNormal, None, mode.map(str::to_owned), None, false,
            ).await.unwrap();
            assert!(crate::short_answer::selected(&db, id));
            let task = tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv())
                .await.unwrap().unwrap();
            assert_eq!(task.task_id, id);
            assert!(delegated.try_recv().is_err());
            let store = akasha_store::TaskStore::open(&db).unwrap();
            assert_eq!(store.get(id).unwrap().unwrap().assigned_agent, mode.unwrap_or("conversation"));
            assert!(!store.has_event(id, "selector_start").unwrap());
        }
    }

    #[tokio::test]
    async fn uploaded_sources_do_not_enter_event_cache_or_persistence() {
        use akasha_core::{EventEnvelope, EventType};
        use crate::agents::TaskPersistenceMsg;
        use crate::api_llm_loop::chat_context::{request_event_payload, with_documents};
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("tasks.db");
        let (bus, _receiver) = crate::agents::new_event_bus();
        let (tx, mut tasks) = tokio::sync::mpsc::channel(2);
        let (persist_tx, persist_rx) = std::sync::mpsc::channel();
        let cache: crate::api::EventsCache = Default::default();
        let subscriber = tokio::spawn(crate::agents::run_events_subscriber(
            bus.clone(), cache.clone(), Some(persist_tx)));
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while bus.receiver_count() < 2 { tokio::task::yield_now().await; }
        }).await.unwrap();
        let agent = super::MainAgent::new(bus.clone(),
            super::OrchestratorSender::new(tx.clone(), tx.clone()),
            std::sync::Arc::new(akasha_llm::LLMRouter::new(serde_json::from_str("{}").unwrap())),
            crate::studio::new_studio_disk_root_registry()).with_direct_conversation_tx(tx);
        for incognito in [false, true] {
            let question = "Résume en une phrase le document joint.";
            let marker = if incognito { "PRIVE-7931" } else { "SOURCE-8492" };
            let framed = with_documents(question, &format!("[Document « control.txt »]\n{marker}"));
            let id = agent.handle_message(
                &db, &framed, Some(question), uuid::Uuid::new_v4(), true, "chat", None,
                super::TaskPriority::UserNormal, None, None, None, incognito,
            ).await.unwrap();
            let task = tokio::time::timeout(std::time::Duration::from_secs(3), tasks.recv())
                .await.unwrap().unwrap();
            assert_eq!(task.task_id, id);
            assert!(task.message.contains(marker), "the inference transport must retain the source");
            // Simulate the worker's second request-received event from the exact
            // message that was dispatched; the worker uses this same helper.
            bus.send(EventEnvelope::new(
                EventType::UserRequestReceived,
                request_event_payload(&task.message, None, incognito, &task.omissions),
            ).with_correlation(id)).unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                loop {
                    let ready = cache.read().await.get(&id).is_some_and(|events|
                        events.iter().filter(|event| event.event_type == "user_request_received").count() == 2);
                    if ready { break }
                    tokio::task::yield_now().await;
                }
            }).await.unwrap();
            let assert_request = |payload: Option<&serde_json::Value>| {
                if incognito { assert!(payload.is_none()); }
                else { assert_eq!(payload.unwrap()["message"], question); }
            };
            for ev in cache.read().await.get(&id).unwrap().iter()
                .filter(|ev| ev.event_type == "user_request_received") {
                assert_request(ev.payload.as_ref());
            }
            {
                let store = akasha_store::TaskStore::open(&db).unwrap();
                // Consume the production subscriber's actual serialized writer queue.
                while let Ok(msg) = persist_rx.try_recv() {
                    if let TaskPersistenceMsg::Event { task_id, event_type, payload, at } = msg {
                        store.insert_event(task_id, &event_type, payload.as_ref(), &at).unwrap();
                    }
                }
                let persisted = store.get_events(id).unwrap();
                let events: Vec<_> = persisted.iter().filter(|ev| ev.event_type == "user_request_received").collect();
                assert_eq!(events.len(), 2);
                for ev in events { assert_request(ev.payload.as_ref()); }
                let stored_task = store.get(id).unwrap().unwrap();
                assert!(!format!("{:?}", stored_task.initial_message).contains(marker));
                if incognito { assert!(stored_task.initial_message.is_none()); }
            }
            let response = crate::api_routes_tasks::get_task_events(&db, &cache, id).await;
            assert!(response.starts_with("HTTP/1.1 200"));
            assert!(!response.contains(marker));
            cache.write().await.clear();
            let persisted_only = crate::api_routes_tasks::get_task_events(&db, &cache, id).await;
            assert!(!persisted_only.contains(marker));
            assert!(persisted_only.contains("user_request_received"));
        }
        subscriber.abort();
    }

    #[tokio::test]
    async fn interrupted_document_import_cannot_enter_the_conversation_queue() {
        let dir=tempfile::tempdir().unwrap();let db=dir.path().join("tasks.db");let id=uuid::Uuid::new_v4();let now=chrono::Utc::now();
        let store=akasha_store::TaskStore::open(&db).unwrap();
        store.insert(&akasha_store::Task{id,parent_task_id:None,status:akasha_store::TaskStatus::Interrupted,assigned_agent:"document_import".into(),created_at:now,updated_at:now,initial_message:Some("Lecture documentaire locale".into()),studio_project_id:None}).unwrap();
        let (bus,_)=crate::agents::new_event_bus();let (tx,mut rx)=tokio::sync::mpsc::channel(1);
        let agent=super::MainAgent::new(bus,super::OrchestratorSender::new(tx.clone(),tx.clone()),std::sync::Arc::new(akasha_llm::LLMRouter::new(serde_json::from_str("{}").unwrap())),crate::studio::new_studio_disk_root_registry()).with_direct_conversation_tx(tx);
        assert!(agent.resume_task(&db,id).unwrap_err().to_string().starts_with("document_reindex_required"));
        assert_eq!(store.get(id).unwrap().unwrap().status,akasha_store::TaskStatus::Interrupted);
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn interrupted_orchestrated_tasks_are_not_replayed_as_chat() {
        let directory = tempfile::tempdir().unwrap();
        let db = directory.path().join("tasks.db");
        let root = uuid::Uuid::new_v4();
        let child = uuid::Uuid::new_v4();
        let now = chrono::Utc::now();
        let store = akasha_store::TaskStore::open(&db).unwrap();
        for (id, parent_task_id, assigned_agent) in [(root, None, "orchestrator"), (child, Some(root), "documentalist")] {
            store.insert(&akasha_store::Task {
                id, parent_task_id, assigned_agent: assigned_agent.into(),
                status: akasha_store::TaskStatus::Interrupted, created_at: now, updated_at: now,
                initial_message: Some("Produce the remaining report".into()), studio_project_id: None,
            }).unwrap();
        }
        drop(store);
        let (bus, _) = crate::agents::new_event_bus();
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let agent = super::MainAgent::new(
            bus, super::OrchestratorSender::new(tx.clone(), tx.clone()),
            std::sync::Arc::new(akasha_llm::LLMRouter::new(serde_json::from_str("{}").unwrap())),
            crate::studio::new_studio_disk_root_registry(),
        ).with_direct_conversation_tx(tx);
        for id in [root, child] {
            assert!(agent.resume_task(&db, id).unwrap_err().to_string().starts_with("orchestration_checkpoint_required:"));
            let store = akasha_store::TaskStore::open(&db).unwrap();
            assert_eq!(store.get(id).unwrap().unwrap().status, akasha_store::TaskStatus::Interrupted);
        }
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn initial_task_message_preserves_raw_request_before_truncation() {
        let raw = "Créer le rapport avec été 🦀.";
        let decorated = format!("[Composer mode: custom]\n{}\n\n[Studio project private context]\n{raw}", "Private instructions.\n\n".repeat(100));
        let initial = super::initial_task_message(&decorated, Some(raw)).unwrap();
        assert_eq!(initial, raw);
        assert_eq!(crate::api_routes_tasks::task_label(Some(&initial), &uuid::Uuid::nil()), raw);
        let long = "é".repeat(600);
        let initial = super::initial_task_message(&decorated, Some(&long)).unwrap();
        assert_eq!(initial, format!("{}…", "é".repeat(500)));
        assert_eq!(super::initial_task_message(&decorated, Some("")), None);
        assert_eq!(super::initial_task_message("schedule request", None).as_deref(), Some("schedule request"));
    }

    #[test]
    fn selector_parse_valid_direct() {
        let raw = r#"{"answer_mode":"direct","task_type":"conversation","reason":"simple qa"}"#;
        let d = parse_selector_decision(raw).expect("decision should parse");
        assert_eq!(d.answer_mode, SelectorAnswerMode::Direct);
        assert_eq!(d.task_type.as_deref(), Some("conversation"));
    }

    #[test]
    fn selector_parse_invalid_mode_is_none() {
        let raw = r#"{"answer_mode":"maybe","task_type":"conversation"}"#;
        assert!(parse_selector_decision(raw).is_none());
    }

    #[test]
    fn selector_normalize_rejects_unknown_task_type() {
        assert_eq!(normalize_task_type(Some("unknown_type")), None);
    }

    // --- strip_thinking_tokens ---

    #[test]
    fn strip_thinking_tokens_removes_think_block() {
        let input = "<think>reasoning here</think>\n{\"answer_mode\":\"direct\"}";
        assert_eq!(strip_thinking_tokens(input), "{\"answer_mode\":\"direct\"}");
    }

    #[test]
    fn strip_thinking_tokens_returns_original_when_no_tag() {
        let input = "{\"answer_mode\":\"direct\"}";
        assert_eq!(strip_thinking_tokens(input), input);
    }

    #[test]
    fn strip_thinking_tokens_uses_last_tag() {
        let input = "<think>first</think><think>second</think>\njson";
        assert_eq!(strip_thinking_tokens(input), "json");
    }

    #[test]
    fn selector_parse_survives_thinking_tokens() {
        let raw = "<think>let me think about this</think>\n{\"answer_mode\":\"direct\",\"task_type\":\"conversation\",\"reason\":\"weather\"}";
        let stripped = strip_thinking_tokens(raw.trim());
        let d = parse_selector_decision(stripped).expect("should parse after stripping");
        assert_eq!(d.answer_mode, SelectorAnswerMode::Direct);
    }

    // --- is_external_info_request ---

    #[test]
    fn external_info_detects_french_weather() {
        assert!(is_external_info_request("quel temps il va faire aujourd'hui à Cognac ?"));
        assert!(is_external_info_request("météo demain à Paris"));
        assert!(is_external_info_request("donne-moi les prévisions météo"));
    }

    #[test]
    fn external_info_detects_english_weather() {
        assert!(is_external_info_request("what's the weather in London today?"));
        assert!(is_external_info_request("weather forecast for tomorrow"));
    }

    #[test]
    fn external_info_rejects_unrelated_messages() {
        assert!(!is_external_info_request("crée-moi un site web"));
        assert!(!is_external_info_request("écris un script Python"));
        assert!(!is_external_info_request("bonjour, comment vas-tu ?"));
        assert!(!is_external_info_request(""));
    }

    #[test]
    fn external_info_detects_news() {
        assert!(is_external_info_request("quelles sont les actualités du jour ?"));
        assert!(is_external_info_request("les news de ce matin"));
    }
}
