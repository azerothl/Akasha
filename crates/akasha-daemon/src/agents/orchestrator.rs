//! Orchestrator — single entry point: receive (task_id, message), decompose (LLM), delegate to workers, aggregate (Phase E).
//! Includes satisfaction check: only complete when the aggregated response is satisfactory or agents clearly could not perform the task; otherwise one refinement round.

use akasha_core::{EventEnvelope, EventType};
use akasha_llm::CompletionRequest;
use akasha_store::{PipelineState, PipelineStore, Schedule, ScheduleStore, Task, TaskStatus, TaskStore};
use chrono::Utc;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::contract::{parse_contract_from_response, user_facing_message, ContractStatus};
use super::execution_plan::{parse_plan_json, ExecutionPlan, PlanStep};
use super::orchestration_rules::OrchestrationRules;
use super::prompts::compose_orchestrated_child_message;
use super::{EventBus, ExecutionMode, OrchestratorTask};
use futures_util::future::join_all;
use crate::agent_profile::AgentProfile;
use crate::personality;
use crate::agent_contracts::ContractRegistry;
use crate::api::{learn_from_task_outcome_async, message_suggests_tool_only_action, HumanInputStore, ProgressCache, TaskCompletionRegistry};
use crate::latency::{clear_task_milestones, emit_timeline_for_task, emit_timeline_once_for_task, env_duration_ms, log_latency_metric};
use crate::session_state;
use crate::memory::ShortTermStore;
use crate::memory_actor::LongTermMemoryClient;
use crate::policy_engine::PolicyEngine;

/// Outcome of evaluating whether the aggregated sub-agent response satisfies the user request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SatisfactionOutcome {
    /// Response fully or substantially answers the request → complete task.
    Satisfactory,
    /// Agents clearly stated they could not perform the task → complete with that answer.
    CannotDo,
    /// Response is incomplete or does not directly address the request → run one refinement round.
    NeedsRefinement,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OrchestrationState {
    Received,
    ReadinessChecked,
    Planning,
    Executing,
    Evaluating,
    Completed,
    Failed,
    Paused,
    Cancelled,
    Interrupted,
    WaitingUserInput,
}

fn stable_mode_enabled(message: &str) -> bool {
    if std::env::var("AKASHA_STABLE_MODE_DEFAULT")
        .ok()
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        return true;
    }
    let lower = message.to_lowercase();
    lower.contains("[stable]") || lower.contains("/stable") || lower.contains("mode stable")
}

fn critical_review_enabled(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("[critical]") || lower.contains("critique") || lower.contains("production")
}

fn qa_gate_passed(aggregated: &str) -> bool {
    let answer = aggregated.trim();
    !answer.is_empty() && answer != "(No response)" && !answer.contains("No response from sub-agents.")
}

fn emit_orchestration_state(bus: &EventBus, task_id: Uuid, state: OrchestrationState, extra: Option<serde_json::Value>) {
    let mut payload = serde_json::json!({
        "task_id": task_id.to_string(),
        "orchestration_state": format!("{:?}", state).to_lowercase(),
    });
    if let Some(extra_obj) = extra {
        payload["extra"] = extra_obj;
    }
    let _ = bus.send(
        EventEnvelope::new(EventType::ProgressUpdate, Some(payload)).with_correlation(task_id),
    );
}

fn compute_plan_hash(plan: &ExecutionPlan) -> String {
    use std::hash::{Hash, Hasher};
    use std::collections::hash_map::DefaultHasher;
    let material = plan
        .steps
        .iter()
        .map(|s| format!("{}|{}|{}", s.step_id, s.agent_type, s.intent))
        .collect::<Vec<_>>()
        .join("\n");
    let mut hasher = DefaultHasher::new();
    material.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// One subtask from decomposition: (agent_type, message for that agent).
pub type Subtask = (String, String);

#[derive(Debug, Clone)]
struct DecomposeDiagnostics {
    task_type_used: String,
    reason: String,
    attempt: String,
}

fn resolve_decompose_task_type(llm_router: &akasha_llm::LLMRouter) -> String {
    let routes = llm_router.routes_by_category();
    if routes.contains_key("orchestrator") {
        "orchestrator".to_string()
    } else {
        "system".to_string()
    }
}

fn is_project_like_request(message: &str) -> bool {
    let lower = message.to_lowercase();
    let long = lower.chars().count() >= 600;
    let has_workspace_deliverable = lower.contains("workspace:/");
    let deliverable_or_analysis = [
        "rapport",
        "report",
        "markdown",
        ".md",
        "comparaison",
        "compare",
        "différences",
        "differences",
        "analyse",
        "analysis",
        "étude",
        "study",
        "écris",
        "ecris",
        "write",
    ]
    .iter()
    .any(|k| lower.contains(*k));
    let keywords = [
        "livrables",
        "notebook",
        "industrialisation",
        "ci/cd",
        "architecture",
        "plusieurs",
        "étapes",
        "soutenance",
        "dataset",
        "workspace:/",
        ".ipynb",
        "api sécurisée",
        "monitoring",
    ];
    let hits = keywords.iter().filter(|k| lower.contains(**k)).count();
    if has_workspace_deliverable && (deliverable_or_analysis || lower.chars().count() >= 120) {
        return true;
    }
    // A message must show explicit project signals — length alone is not enough.
    // This prevents long-but-ordinary requests (e.g. "summarise this pasted document")
    // from being misrouted into the multi-step specialist pipeline.
    hits >= 3 || (long && hits >= 1)
}

fn plan_is_single_conversation(plan: &ExecutionPlan) -> bool {
    plan.steps.len() == 1 && plan.steps[0].agent_type == "conversation"
}

fn project_min_steps() -> usize {
    std::env::var("AKASHA_ORCH_MIN_STEPS_PROJECT")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(3)
}

fn decompose_timeout() -> std::time::Duration {
    env_duration_ms("AKASHA_DECOMPOSE_TIMEOUT_MS", 15_000)
}

fn decompose_retry_timeout() -> std::time::Duration {
    env_duration_ms("AKASHA_DECOMPOSE_RETRY_TIMEOUT_MS", 8_000)
}

fn child_first_activity_timeout() -> std::time::Duration {
    env_duration_ms("AKASHA_CHILD_FIRST_ACTIVITY_TIMEOUT_MS", 15_000)
}

fn child_completion_timeout() -> std::time::Duration {
    env_duration_ms("AKASHA_CHILD_COMPLETION_TIMEOUT_MS", 180_000)
}

fn child_retry_timeout() -> std::time::Duration {
    env_duration_ms("AKASHA_CHILD_RETRY_TIMEOUT_MS", 90_000)
}

fn deliverable_retry_timeout() -> std::time::Duration {
    env_duration_ms("AKASHA_DELIVERABLE_RETRY_TIMEOUT_MS", 90_000)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChildWait {
    Finished,
    TimedOut,
    ChildStopped,
    RootStopped,
}

fn orchestration_is_active(status: &TaskStatus) -> bool {
    matches!(status, TaskStatus::Running | TaskStatus::WaitingUserInput)
}

fn operator_stopped_child(status: &TaskStatus) -> bool {
    matches!(status, TaskStatus::Cancelled | TaskStatus::Paused)
}

fn child_wait_stop_status(store_path: &Path, root_id: Uuid, child_id: Uuid) -> Option<ChildWait> {
    let store = TaskStore::open(store_path).ok()?;
    if !orchestration_is_active(&store.get(root_id).ok()??.status) {
        return Some(ChildWait::RootStopped);
    }
    let status = store.get(child_id).ok()??.status;
    matches!(status, TaskStatus::Cancelled | TaskStatus::Paused | TaskStatus::Interrupted)
        .then_some(ChildWait::ChildStopped)
}

async fn stop_orchestration_if_needed(
    store_path: &Path,
    root_id: Uuid,
    human_input: &HumanInputStore,
    completion: &TaskCompletionRegistry,
    bus: &EventBus,
) -> bool {
    let ids = {
        let Ok(store) = TaskStore::open(store_path) else { return false };
        let Ok(Some(root)) = store.get(root_id) else { return false };
        if orchestration_is_active(&root.status) {
            return false;
        }
        let next = if root.status == TaskStatus::Cancelled {
            TaskStatus::Cancelled
        } else {
            TaskStatus::Interrupted
        };
        let children = store.get_children(root_id).unwrap_or_default();
        let mut ids = Vec::new();
        for child in children {
            let changed = store.transition_if(
                child.id,
                &[TaskStatus::Pending, TaskStatus::Queued, TaskStatus::Running, TaskStatus::WaitingUserInput],
                next.clone(),
            ).unwrap_or(false);
            if changed {
                let event_type = if next == TaskStatus::Cancelled {
                    EventType::TaskCancelled
                } else {
                    EventType::TaskPaused
                };
                let _ = bus.send(EventEnvelope::new(event_type, Some(serde_json::json!({
                    "task_id": child.id, "status": next.as_str(), "root_task_id": root_id
                }))).with_correlation(child.id));
            }
            ids.push(child.id);
        }
        let _ = store.clear_lease(root_id);
        ids
    };
    {
        let mut pending = human_input.write().await;
        for id in &ids {
            pending.remove(id);
        }
    }
    {
        let mut registry = completion.write().await;
        for id in ids {
            registry.remove(&id);
        }
    }
    true
}

/// Spend the worker budget only while it can make progress. The worker's
/// own deadline still bounds a pending question independently of this wait.
async fn wait_for_child(
    notify: &tokio::sync::Notify,
    human_input: &HumanInputStore,
    store_path: &Path,
    root_id: Uuid,
    child_id: Uuid,
    budget: std::time::Duration,
) -> ChildWait {
    use tokio::time::{sleep, Instant};
    let mut remaining = budget;
    let sample = std::time::Duration::from_millis(250);
    loop {
        if let Some(stopped) = child_wait_stop_status(store_path, root_id, child_id) {
            return stopped;
        }
        let persisted_wait = || TaskStore::open(store_path).ok()
            .and_then(|store| store.get(child_id).ok().flatten())
            .is_some_and(|task| task.status == TaskStatus::WaitingUserInput);
        let start = Instant::now();
        let pending = persisted_wait() || human_input.read().await.get(&child_id)
            .is_some_and(|request| !request.response_tx.is_closed());
        let delay = if pending { sample } else { sample.min(remaining) };
        tokio::select! {
            biased;
            _ = notify.notified() => return child_wait_stop_status(store_path, root_id, child_id)
                .unwrap_or(ChildWait::Finished),
            _ = sleep(delay) => {}
        }
        let still_pending = persisted_wait() || human_input.read().await.get(&child_id)
            .is_some_and(|request| !request.response_tx.is_closed());
        if !pending && !still_pending {
            remaining = remaining.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return child_wait_stop_status(store_path, root_id, child_id)
                    .unwrap_or(ChildWait::TimedOut);
            }
        }
    }
}

fn child_output_needs_retry(content: &str) -> bool {
    let lower = content.trim().to_lowercase();
    if lower.is_empty() {
        return true;
    }
    [
        "i am ready to assist",
        "i'm ready to assist",
        "based on the instructions provided",
        "according to the instructions provided",
        "following the instructions provided",
        "i am configured as",
        "i'm configured as",
        "today, i will execute the phase 2 task",
        "phase 2 task",
        "click, fill, screenshot, and wait",
        "still working",
        "working on it",
        "action in progress",
    ]
    .iter()
    .any(|p| lower.contains(p))
}

async fn wait_for_task_activity(
    progress: &ProgressCache,
    task_id: Uuid,
    timeout: std::time::Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        {
            let guard = progress.read().await;
            let has_activity = guard
                .get(&task_id)
                .and_then(|q| q.back())
                .map(|entry| !entry.message.trim().is_empty())
                .unwrap_or(false);
            if has_activity {
                return true;
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}

/// Condense a message to at most `max_chars` characters using a head+tail strategy
/// so that workspace paths and constraints near the end of a long brief are preserved.
fn condense_message_head_tail(message: &str, max_chars: usize) -> String {
    let msg = message.trim();
    let char_count = msg.chars().count();
    if char_count <= max_chars {
        return msg.to_string();
    }
    // Reserve 20% of the budget for the tail, the rest for the head.
    let tail_chars = max_chars / 5;
    let head_chars = max_chars - tail_chars;
    let head: String = msg.chars().take(head_chars).collect();
    let tail: String = msg.chars().skip(char_count - tail_chars).collect();
    format!("{}\n[…]\n{}", head, tail)
}

/// Extracts `workspace:/…` paths mentioned anywhere in a user message.
/// Used to seed deliverables in the deterministic fallback plan so that the
/// TOOL-first prompt, per-step retry, and final disk checks are activated even
/// when the LLM decomposer failed to produce a structured plan.
fn extract_workspace_paths_from_message(message: &str) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for token in message.split_whitespace() {
        // Strip common trailing punctuation/delimiters that would corrupt the path.
        let token = token.trim_end_matches([',', '.', ';', ')', '"', '\'', '`', ':', '!', '?', ']', '}', '>']);
        if token.starts_with("workspace:/") {
            let key = token.to_lowercase();
            if seen.insert(key) {
                paths.push(token.to_string());
            }
        }
    }
    paths
}

fn deliverables_are_document_like(paths: &[String]) -> bool {
    !paths.is_empty()
        && paths.iter().all(|path| {
            let lower = path.to_lowercase();
            [".md", ".markdown", ".txt", ".rst", ".adoc", ".html"]
                .iter()
                .any(|ext| lower.ends_with(ext))
        })
}

fn request_looks_like_report_or_comparison(message: &str, paths: &[String]) -> bool {
    let lower = message.to_lowercase();
    let has_report_terms = [
        "rapport",
        "report",
        "comparaison",
        "comparison",
        "compare",
        "différences",
        "differences",
        "analyse",
        "analysis",
        "étude",
        "study",
        "markdown",
    ]
    .iter()
    .any(|k| lower.contains(*k));

    has_report_terms || deliverables_are_document_like(paths)
}

fn build_deterministic_project_fallback_plan(message: &str) -> ExecutionPlan {
    // Use a head+tail strategy so that workspace paths and constraints
    // listed anywhere in a long request are not silently dropped.
    const HEAD: usize = 1500;
    const TAIL: usize = 500;
    let msg = message.trim();
    let char_count = msg.chars().count();
    let brief: String = if char_count <= HEAD + TAIL {
        msg.to_string()
    } else {
        let head: String = msg.chars().take(HEAD).collect();
        let tail: String = msg.chars().skip(char_count - TAIL).collect();
        format!("{}\n[…]\n{}", head, tail)
    };

    // Extract workspace paths from the full original message so the backend step
    // gets a non-empty deliverables list.  A non-empty list activates:
    //   • compose_orchestrated_child_message(…, deliverables_required=true) → TOOL-first prompt
    //   • per-step deliverable retry on missing files
    //   • collect_plan_deliverable_checks() final disk check
    let extracted_paths = extract_workspace_paths_from_message(msg);
    let report_like = request_looks_like_report_or_comparison(msg, &extracted_paths);
    let step_deliverables: Option<Vec<String>> = if extracted_paths.is_empty() {
        None
    } else {
        Some(extracted_paths.clone())
    };
    // QA verifies what backend produced, so it receives the same list.
    let backend_deliverables = step_deliverables.clone();
    let qa_deliverables = step_deliverables;
    let discovery_agent = if report_like { "research" } else { "documentalist" };
    let production_agent = if report_like { "technical_writer" } else { "backend" };
    let discovery_intent = if report_like {
        "Research and structure the factual comparison points, mandatory sections, and evidence needed for the requested report. Produce a comparison outline tied to the exact deliverable path(s).".to_string()
    } else {
        "Extract and structure mandatory documentation sections, constraints, ethics/RGPD points, and required artifacts from the request. Produce a clear checklist tied to deliverables.".to_string()
    };
    let production_intent = if report_like {
        "Write the requested comparative report in the exact workspace path(s) provided. Use substantial Markdown with clear sections, concrete differences, evidence from available context, and a conclusion. Create/update the file(s) on disk.".to_string()
    } else {
        "Implement core technical deliverables (scripts/API/project structure) matching the requested artifacts and dataset workflow. Create concrete files in workspace paths when provided.".to_string()
    };
    let qa_intent = if report_like {
        "Validate that the report covers the requested comparison scope, contains concrete differences, and that every expected Markdown/document deliverable exists on disk. Report missing sections or factual gaps by severity.".to_string()
    } else {
        "Validate coverage against mandatory sections and deliverables. Report missing files/sections and propose exact fixes prioritized by severity.".to_string()
    };

    // Build a sequential chain so each step runs after the previous one finishes.
    // Without dependencies, execution_waves() would schedule all steps in wave 0
    // (parallel), meaning qa could verify before backend has produced any files.
    ExecutionPlan {
        plan_id: Uuid::new_v4(),
        steps: vec![
            PlanStep {
                step_id: "s0".to_string(),
                agent_type: "analyst".to_string(),
                intent: format!("Formalise the request into a concrete execution backlog, acceptance criteria, and deliverables. Keep workspace paths exactly as provided.\n\nRequest:\n{}", brief),
                depends_on: vec![],
                parallel_group: None,
                acceptance_criteria: None,
                deliverables: None,
            },
            PlanStep {
                step_id: "s1".to_string(),
                agent_type: discovery_agent.to_string(),
                intent: discovery_intent,
                depends_on: vec!["s0".to_string()],
                parallel_group: None,
                acceptance_criteria: None,
                deliverables: None,
            },
            PlanStep {
                step_id: "s2".to_string(),
                agent_type: production_agent.to_string(),
                intent: production_intent,
                depends_on: vec!["s1".to_string()],
                parallel_group: None,
                acceptance_criteria: None,
                deliverables: backend_deliverables,
            },
            PlanStep {
                step_id: "s3".to_string(),
                agent_type: "qa".to_string(),
                intent: qa_intent,
                depends_on: vec!["s2".to_string()],
                parallel_group: None,
                acceptance_criteria: None,
                deliverables: qa_deliverables,
            },
            PlanStep {
                step_id: "s4".to_string(),
                agent_type: "conversation".to_string(),
                intent: "Provide a concise final handoff summary: what was produced, where files are located, what's missing, and exact next steps for completion.".to_string(),
                depends_on: vec!["s3".to_string()],
                parallel_group: None,
                acceptance_criteria: None,
                deliverables: None,
            },
        ],
    }
}

fn parse_plan_or_legacy(text: &str, fallback_message: &str) -> ExecutionPlan {
    let plan = if let Some(plan) = parse_plan_json(text) {
        plan
    } else {
        let steps = parse_legacy_subtasks(text, fallback_message);
        ExecutionPlan::from_legacy(&steps)
    };
    // Echoes of the decomposer's schema are not instructions from the user.
    let encoded = serde_json::to_string(&plan).unwrap_or_default();
    if ["Full multi-sentence instructions for this step", "Optional: definition of done for this step", "workspace:/optional/path.md"]
        .iter().any(|sample| encoded.contains(sample)) {
        ExecutionPlan::from_legacy(&[("conversation".to_string(), fallback_message.to_string())])
    } else {
        plan
    }
}

#[cfg(test)]
mod chat_plan_regressions {
    #[test]
    fn invalid_evaluator_output_is_not_an_acceptance_receipt() {
        assert_eq!(super::parse_satisfaction("SATISFACTORY"), super::SatisfactionOutcome::Satisfactory);
        for text in ["", "maybe", "not SATISFACTORY", "{\"status\":\"SATISFACTORY\"}"] {
            assert_eq!(super::parse_satisfaction(text), super::SatisfactionOutcome::NeedsRefinement);
        }
    }
    #[test]
    fn coordinator_wait_cannot_turn_a_failed_worker_into_success() {
        let dir = tempfile::tempdir().unwrap();
        let store = akasha_store::TaskStore::open(&dir.path().join("tasks.db")).unwrap();
        let id = uuid::Uuid::new_v4();
        store.insert(&akasha_store::Task { id, parent_task_id:None, status:akasha_store::TaskStatus::Running,
            assigned_agent:"conversation".into(), created_at:chrono::Utc::now(), updated_at:chrono::Utc::now(),
            initial_message:Some("Test request".into()), studio_project_id:None }).unwrap();
        store.finalize_outcome(id, akasha_store::TaskStatus::Failed, serde_json::json!({"result":"failed","reason":"bad tool protocol"})).unwrap();
        super::settle_child_wait(&store, id);
        assert_eq!(store.get(id).unwrap().unwrap().status, akasha_store::TaskStatus::Failed);
        assert_eq!(store.get_outcome(id).unwrap().unwrap()["result"], "failed");
    }

    #[test]
    fn schema_echo_cannot_replace_the_actual_request() {
        for response in [
            r#"{"steps":[{"step_id":"s0","agent_type":"documentalist","intent":"Full multi-sentence instructions for this step (not a one-liner)","depends_on":[],"deliverables":["workspace:/optional/path.md"]}]}"#,
            "documentalist|Full multi-sentence instructions for this step (not a one-liner)|depends_on:[s0]",
        ] {
            let plan = super::parse_plan_or_legacy(response, "Comparer les deux documents joints.");
            assert_eq!(plan.steps.len(), 1);
            assert_eq!(plan.steps[0].agent_type, "conversation");
            assert_eq!(plan.steps[0].intent, "Comparer les deux documents joints.");
        }
    }
}

/// Applies the tool-only override: if the decomposer returned a single "code" step but the
/// step message suggests a tool-only action (camera, web search, save file, image gen),
/// re-route to conversation so the agent uses TOOL: instead of generating a script.
/// Exposed for unit tests.
pub(crate) fn apply_decomposition_override(message: &str, steps: Vec<Subtask>) -> Vec<Subtask> {
    // Do not collapse project-like requests; keep specialist decomposition intact.
    if is_project_like_request(message) {
        return steps;
    }
    if steps.len() == 1
        && steps[0].0 == "code"
        && message_suggests_tool_only_action(&steps[0].1)
    {
        vec![("conversation".to_string(), steps[0].1.clone())]
    } else {
        steps
    }
}

const DECOMPOSER_PROMPT_TEMPLATE: &str = r#"You are a task decomposer. Output one line per subtask: agent_type|message. One line per distinct user action (e.g. one for generating a report, another for creating a file).
Agent types: conversation (general chat, tools), code (code gen), search (info search), schedule (create recurring task IN THE APP), financial, documentalist (RAG, turn files into data), project_manager, technical_writer, research, security_audit, creative (text and image), analyst (formalize need, scope, acceptance criteria, backlog), architect (architecture, task list, dependencies, definition of done), frontend (UI, components), backend (APIs, server logic), database (schema, migrations, data), integration (wire components, APIs), qa (quality control, verify coherence and coverage), system (Akasha app knowledge, troubleshooting), image_generation (generate image from prompt).
- Use **conversation** when the user asks to *perform* an action using existing tools: take a photo, web search, save a file, generate an image (AI), run a command. Do NOT choose "code" for these.
- Reserve **code** only for *explicit* requests to write or generate code/script.
- Use **analyst** when the request needs formalization first (scope, criteria, backlog). Use **architect** when technical design or task breakdown is needed.
- Use **frontend** / **backend** / **database** / **integration** for production deliverables in their domain. Use **qa** for verification and quality checks. Use **system** for questions about Akasha itself.
- If the user asks to CREATE a recurring/scheduled task, output exactly ONE line: schedule|interval_seconds|name|message (interval in seconds, name short title, message reminder text).
- If the user asks for several distinct deliverables or actions, output one line per deliverable/action.
- Otherwise output agent_type|message.

User request:

"#;

const JSON_PLAN_SUFFIX: &str = r#"

You may output ONLY a JSON object (no markdown): {"steps":[{"step_id":"s0","agent_type":"documentalist","intent":"Full multi-sentence instructions for this step (not a one-liner)","depends_on":[],"parallel_group":0,"acceptance_criteria":"Optional: definition of done for this step","deliverables":["workspace:/optional/path.md"]}]}.
Each step MUST use a complete "intent" (clear actions, paths, constraints). When the user gave workspace paths (e.g. workspace:/folder/file), repeat them EXACTLY — do not rename folders (expo vs exo).
Use depends_on: ["s0"] when a step needs prior step output. For recurring reminders one step: agent_type "schedule", intent "interval_seconds|name|message".
Include acceptance_criteria and deliverables when they reduce ambiguity. Max 32 steps. If you do not use JSON, output one line per subtask as agent_type|message (legacy).
"#;

/// True if parsed agent contract marks the response as blocked.
fn response_indicates_blocked(content: &str) -> bool {
    if let Some(c) = parse_contract_from_response(content) {
        if c.status == Some(ContractStatus::Blocked) {
            return true;
        }
    }
    false
}

/// Builds the decomposer prompt string (template + message + JSON suffix). Used by benchmarks and parity with `decompose_to_plan`.
pub fn build_decomposer_prompt(message: &str) -> String {
    format!("{}{}{}", DECOMPOSER_PROMPT_TEMPLATE, message, JSON_PLAN_SUFFIX)
}

fn parse_legacy_subtasks(text: &str, fallback_message: &str) -> Vec<Subtask> {
    let mut steps = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('{') {
            continue;
        }
        if let Some((agent_type, sub_message)) = line.split_once('|') {
            let agent_type = agent_type.trim().to_lowercase();
            const RECOGNIZED: &[&str] = &[
                "code", "search", "schedule", "financial", "documentalist", "project_manager",
                "technical_writer", "research", "security_audit", "creative",
                "analyst", "architect", "frontend", "backend", "database", "integration", "qa", "system", "image_generation",
            ];
            let agent_type = if RECOGNIZED.contains(&agent_type.as_str()) {
                agent_type
            } else {
                "conversation".to_string()
            };
            steps.push((agent_type, sub_message.trim().to_string()));
        }
    }
    if steps.is_empty() {
        vec![("conversation".to_string(), fallback_message.to_string())]
    } else {
        steps
    }
}

fn plan_trace_rel_path(root_task_id: Uuid) -> String {
    format!(".akasha/plan_{}.md", root_task_id)
}

fn compute_root_status(
    any_failed: bool,
    has_missing_deliverables: bool,
    display_message_trimmed: &str,
) -> TaskStatus {
    // Readable synthesis is not proof that failed sub-tasks recovered.
    if any_failed || has_missing_deliverables || display_message_trimmed.is_empty()
        || display_message_trimmed == "No response from sub-agents." {
        TaskStatus::Failed
    } else {
        TaskStatus::Completed
    }
}

fn root_failure_message(
    any_failed: bool,
    completed_steps: usize,
    missing_deliverables: &[String],
    french: bool,
) -> String {
    let mut message = match (french, any_failed) {
        (true, true) => "La tâche n’a pas abouti. Au moins une étape requise a échoué ou n’a pas été validée.".to_owned(),
        (false, true) => "The task did not succeed. At least one required step failed or could not be verified.".to_owned(),
        (true, false) => "La tâche n’a pas fourni de résultat complet exploitable.".to_owned(),
        (false, false) => "The task did not produce a complete usable result.".to_owned(),
    };
    if completed_steps > 0 {
        let detail = if french {
            format!("Étapes terminées : {completed_steps}.")
        } else {
            format!("Completed steps: {completed_steps}.")
        };
        message.push_str("\n\n");
        message.push_str(&detail);
    }
    if !missing_deliverables.is_empty() {
        message.push_str(if french { "\n\nLivrables requis manquants ou invalides :" } else { "\n\nMissing or invalid required deliverables:" });
        for path in missing_deliverables {
            message.push_str("\n- ");
            message.push_str(path);
        }
    }
    message
}

fn reject_intermediate_result(
    store: &TaskStore, child: Uuid, detail: &str, check: &serde_json::Value,
) -> anyhow::Result<()> {
    // Replace the worker's optimistic verdict together with its status.
    // finalize_outcome preserves a concurrent cancellation or interruption.
    if store.get(child)?.is_some_and(|task| task.status == TaskStatus::Completed) {
        store.finalize_outcome(child, TaskStatus::Failed, serde_json::json!({
            "schema_version": 1, "termination_reason": "intermediate_validation_failed",
            "result": "failed", "response": detail, "reason": detail,
            "acceptance_verified": false, "verification": [check]
        }))?;
    }
    Ok(())
}

fn guarded_plan_has_gate(
    plan: &ExecutionPlan, outputs: &[String], authorized: &std::collections::BTreeSet<String>,
) -> bool {
    if outputs.len() != 1 || plan.steps.len() < 2
        || plan.steps.iter().any(|step| step.deliverables.as_ref().is_some_and(|files|
            files.iter().any(|file| !authorized.contains(file))))
    {
        return false;
    }
    let mut producers = plan.steps.iter().filter(|step| {
        step.deliverables.as_ref().is_some_and(|files| files.contains(&outputs[0]))
    });
    let Some(producer) = producers.next() else { return false };
    if producers.next().is_some() || !producer.depends_on.is_empty()
        || producer.deliverables.as_deref() != Some(outputs)
    {
        return false;
    }
    let mut gated = std::collections::HashSet::from([producer.step_id.as_str()]);
    for _ in 1..plan.steps.len() {
        for step in &plan.steps {
            if step.depends_on.iter().any(|dep| gated.contains(dep.as_str())) {
                gated.insert(step.step_id.as_str());
            }
        }
    }
    gated.len() == plan.steps.len() && plan.execution_waves().is_ok()
}

fn conditional_json_assignment(
    root: &Path, request: &str, plan: &ExecutionPlan, step: &super::execution_plan::PlanStep,
) -> Option<serde_json::Value> {
    let [output] = step.deliverables.as_deref()? else { return None };
    let resolve = |path: &str| {
        let path = crate::studio_tool_contract::bounded_path(root, path).ok()?;
        crate::api_path_utils::strip_verbatim_prefix(path).to_str().map(str::to_owned)
    };
    let mut inputs = request.lines().filter_map(|line| {
        let path = line.trim().strip_prefix('"')?.strip_suffix('"')?;
        Path::new(path).is_absolute().then_some(path)
    }).map(resolve).collect::<Option<Vec<_>>>()?;
    let predecessors = plan.steps.iter().take_while(|prior| prior.step_id != step.step_id);
    for file in predecessors.flat_map(|prior| prior.deliverables.iter().flatten()) {
        inputs.push(resolve(file)?);
    }
    let output = resolve(output)?;
    if inputs.is_empty() || inputs.len() > 6 {
        return None;
    }
    Some(serde_json::json!({"sources":inputs,"target":output,"request":step.intent}))
}

async fn append_root_exchange(
    history: Option<&ShortTermStore>, session_id: &str, request: &str, outcome: &serde_json::Value,
) {
    let Some(history) = history else { return };
    let reply = outcome["response"].as_str().unwrap_or_default().trim();
    if !request.trim().is_empty() && !reply.is_empty() {
        history.append(session_id, "user", request.trim().to_owned()).await;
        history.append(session_id, "assistant", reply.to_owned()).await;
    }
}

async fn finish_acceptance_outcome(
    history: Option<&ShortTermStore>, session_id: &str, request: &str,
    bus: &EventBus, store_path: &Path, id: Uuid, proposed: TaskStatus, reason: &str,
    response: String, checks: Vec<serde_json::Value>,
) {
    let verified = proposed == TaskStatus::Completed;
    let outcome = serde_json::json!({
        "schema_version":1, "termination_reason":reason, "response":response,
        "acceptance_verified":verified, "verification":checks,
        "result":if verified {"succeeded"} else {"failed"},
        "reason":if verified {None} else {Some(&response)},
    });
    let result = TaskStore::open(store_path).and_then(|store| {
        let result = store.finalize_outcome(id, proposed, outcome);
        let _ = store.clear_lease(id);
        result
    });
    let (status, outcome) = match result {
        Ok(value) => value,
        Err(error) => {
            tracing::error!(task_id = %id, %error, "Cannot finalize intermediate acceptance");
            return;
        }
    };
    append_root_exchange(history, session_id, request, &outcome).await;
    let event = match status {
        TaskStatus::Completed => EventType::TaskCompleted,
        TaskStatus::Cancelled => EventType::TaskCancelled,
        TaskStatus::Paused | TaskStatus::Interrupted | TaskStatus::WaitingUserInput => EventType::TaskPaused,
        _ => EventType::TaskFailed,
    };
    emit_timeline_once_for_task(bus, Some(store_path), id, "task_completed",
        Some(serde_json::json!({"status":status.as_str(),"outcome":outcome})));
    clear_task_milestones(id, None);
    let _ = bus.send(EventEnvelope::new(event, Some(serde_json::json!({
        "task_id":id,"status":status.as_str(),"response":outcome["response"],"outcome":outcome
    }))).with_correlation(id));
}

fn orchestration_verdict(
    status: &TaskStatus, synthesis: &str, steps: &HashMap<String, String>, verification: &[serde_json::Value],
) -> String {
    let is_delivery = |check: &serde_json::Value| matches!(check["kind"].as_str(), Some("deliverable_presence" | "deliverable_copy"));
    let has_file_delivery = verification.iter().any(is_delivery);
    let mut message = match status {
        TaskStatus::Completed if has_file_delivery => "Étapes terminées. Contrôles effectués sur les livrables :".into(),
        TaskStatus::Completed => synthesis.to_string(),
        _ => "Tâche incomplète. Les résultats disponibles figurent ci-dessous.".into(),
    };
    if *status != TaskStatus::Completed {
        let ordered = steps.iter().collect::<std::collections::BTreeMap<_, _>>();
        for (step, state) in ordered {
            message.push_str(&format!("\n- Étape {step} · {state}"));
        }
    }
    for check in verification.iter().filter(|check| is_delivery(check)) {
        if let Some(path) = check["path"].as_str() {
            let state = match (check["kind"].as_str(), check["status"].as_str()) {
                (Some("deliverable_copy"), Some("passed")) => "copie identique vérifiée par relecture",
                (_, Some("passed")) => "contrôle du fichier réussi",
                _ => "absent ou non conforme au contrôle",
            };
            message.push_str(&format!("\n- {path} · {state}"));
        }
    }
    message
}

fn root_work_failed(children: &[Task], step_states: &std::collections::HashMap<String, String>) -> bool {
    children.iter().any(|task| task.status != TaskStatus::Completed)
        || step_states.values().any(|state| state != "done")
}

// Bind explicit copy requests to the operator's paths, never to rewritten paths
// or file contents proposed by the planner. Other steps keep their normal tools.
fn bind_requested_copies(
    message: &str, workspace: &Path, plan: &mut ExecutionPlan,
) -> (HashMap<String, String>, HashMap<String, String>) {
    static COPIES: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(
        r#"(?ix)(?:^|[\n.;:]\s*|\b(?:then|puis|ensuite)\s+)(?:copie|copy)\s+(?:(?:à\s+l[’']identique|exacte?|exactly|le\s+fichier|the\s+file)\s+)*(?:(?:de|from)\s+)?"([^"\r\n]+)"\s+(?:vers|dans|to|into)\s+"([^"\r\n]+)""#,
    ).expect("explicit copy clause"));
    static DELEGATED_COPY: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(
        r#"(?ix)\bdélègue\s+la\s+lecture\s+de\s+"([^"\r\n]+)"[^.;\r\n"]*\bpuis\s+délègue\s+[^.;\r\n"]*\bla\s+copie\s+exacte\s+(?:dans|vers)\s+"([^"\r\n]+)""#,
    ).expect("delegated read followed by a copy"));
    let mut bindings = HashMap::new();
    let mut reads = HashMap::new();
    let mut previous_copy = None::<String>;
    let mut destinations = std::collections::HashSet::new();
    let request = crate::consumer_workflow::user_text(message);
    for (pair, needs_read) in COPIES.captures_iter(request).map(|pair| (pair, false))
        .chain(DELEGATED_COPY.captures_iter(request).map(|pair| (pair, true))) {
        let source = crate::api::resolve_tool_disk_path(&pair[1], Some(workspace));
        let target = crate::api::resolve_tool_disk_path(&pair[2], Some(workspace));
        let Ok(relative) = target.strip_prefix(workspace) else { continue };
        let relative = relative.to_string_lossy().replace('\\', "/");
        if !deliverable_rel_is_safe(&relative) || relative.is_empty() || !destinations.insert(relative.clone()) {
            continue;
        }
        let command = format!("Copie \"{}\" vers \"{}\"", source.display(), target.display());
        if crate::direct_tool_task::VerifiedCopy::parse(&command).is_none() {
            continue;
        }
        let target_label = format!("workspace:/{relative}");
        let source_key = crate::chat_contract::path_key(&pair[1]);
        let target_key = crate::chat_contract::path_key(&pair[2]);
        let target_label_key = crate::chat_contract::path_key(&target_label);
        let mentions_target = |intent: &str| {
            let intent = crate::chat_contract::path_key(intent);
            intent.contains(&target_key) || intent.contains(&target_label_key)
        };
        let prerequisite = if needs_read {
            plan.steps.iter().find(|step| {
                let intent = crate::chat_contract::path_key(&step.intent);
                !reads.contains_key(&step.step_id) && step.deliverables.as_ref().is_none_or(Vec::is_empty)
                    && intent.contains(&source_key) && !mentions_target(&intent)
            })
                .map(|step| {
                    reads.insert(step.step_id.clone(), format!("Lis \"{}\"", source.display()));
                    step.step_id.clone()
                })
        } else {
            None
        };
        let matching = plan.steps.iter().position(|step| {
            if bindings.contains_key(&step.step_id) || reads.contains_key(&step.step_id) { return false; }
            match step.deliverables.as_deref().unwrap_or_default() {
                [] => mentions_target(&step.intent),
                [path] => deliverable_workspace_rel(path).replace('\\', "/") == relative || Path::new(path) == target,
                _ => false,
            }
        });
        let step = if let Some(index) = matching {
            &mut plan.steps[index]
        } else {
            plan.steps.push(PlanStep {
                step_id: format!("copy-{}", Uuid::new_v4()),
                agent_type: "code".into(), intent: command.clone(),
                depends_on: previous_copy.iter().cloned().collect(), parallel_group: None,
                acceptance_criteria: None, deliverables: None,
            });
            plan.steps.last_mut().expect("copy step just inserted")
        };
        if let Some(dependency) = prerequisite {
            if !step.depends_on.contains(&dependency) {
                step.depends_on.push(dependency);
            }
        }
        step.deliverables = Some(vec![target_label]);
        previous_copy = Some(step.step_id.clone());
        let copy_id = step.step_id.clone();
        bindings.insert(copy_id.clone(), command);
        if needs_read {
            for step in &plan.steps {
                let intent = step.intent.to_lowercase();
                if step.depends_on.contains(&copy_id)
                    && step.deliverables.as_ref().is_none_or(Vec::is_empty)
                    && mentions_target(&step.intent)
                    && ["read", "verify", "compare", "relis", "vérifi", "re-read"]
                        .iter().any(|verb| intent.starts_with(verb))
                {
                    reads.insert(step.step_id.clone(), format!("Lis \"{}\"", target.display()));
                }
            }
        }
    }
    (bindings, reads)
}

fn settle_child_wait(store: &TaskStore, id: Uuid) {
    // Only the worker can attest completion. A wait returning is not a success;
    // preserve its actual failed/cancelled/paused outcome and stop active work
    // when the coordinator's bounded wait has expired.
    if store.get(id).ok().flatten().is_some_and(|task| matches!(task.status, TaskStatus::Pending | TaskStatus::Running)) {
        let _ = store.finalize_outcome(id, TaskStatus::Interrupted, serde_json::json!({
            "schema_version":1,"termination_reason":"timeout","result":"failed","acceptance_verified":false,
            "reason":"Le délai d’attente du sous-agent a expiré ; sa réussite n’est pas validée.","verification":[]
        }));
    }
}

/// Preserves **Fait (agent):** / **Reste (agent):** bodies per `### step_id` when the orchestrator rewrites the plan file.
fn parse_agent_fait_reste_from_plan(content: &str) -> HashMap<String, (String, String)> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Neutral,
        Fait,
        Reste,
    }
    let mut out: HashMap<String, (String, String)> = HashMap::new();
    let mut cur_step: Option<String> = None;
    let mut mode = Mode::Neutral;
    let mut fait = String::new();
    let mut reste = String::new();

    let flush = |out: &mut HashMap<String, (String, String)>,
                     cur_step: &Option<String>,
                     fait: &mut String,
                     reste: &mut String| {
        if let Some(sid) = cur_step {
            if !fait.trim().is_empty() || !reste.trim().is_empty() {
                out.insert(
                    sid.clone(),
                    (fait.trim().to_string(), reste.trim().to_string()),
                );
            }
        }
        fait.clear();
        reste.clear();
    };

    for line in content.lines() {
        if let Some(h) = line.strip_prefix("### ") {
            flush(&mut out, &cur_step, &mut fait, &mut reste);
            mode = Mode::Neutral;
            cur_step = h.split_whitespace().next().map(std::string::ToString::to_string);
            continue;
        }
        match line.trim() {
            "**Fait (agent):**" => {
                mode = Mode::Fait;
                continue;
            }
            "**Reste (agent):**" => {
                mode = Mode::Reste;
                continue;
            }
            _ => {}
        }
        match mode {
            Mode::Fait => {
                if !fait.is_empty() {
                    fait.push('\n');
                }
                fait.push_str(line);
            }
            Mode::Reste => {
                if !reste.is_empty() {
                    reste.push('\n');
                }
                reste.push_str(line);
            }
            Mode::Neutral => {}
        }
    }
    flush(&mut out, &cur_step, &mut fait, &mut reste);
    out
}

async fn load_agent_fait_reste_from_disk(workspace_root: &Path, rel_path: &str) -> HashMap<String, (String, String)> {
    let path = workspace_root.join(rel_path);
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return HashMap::new();
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return HashMap::new();
    };
    parse_agent_fait_reste_from_plan(&text)
}

fn missing_deliverables_for_step(step: &PlanStep, workspace_root: &Path) -> Vec<String> {
    let Some(list) = step.deliverables.as_ref() else {
        return Vec::new();
    };
    let mut missing = Vec::new();
    for d in list {
        let raw = d.trim();
        if raw.is_empty() {
            continue;
        }
        if !workspace_deliverable_satisfied(workspace_root, raw) {
            missing.push(raw.to_string());
        }
    }
    missing
}

fn render_plan_trace_markdown(
    root_task_id: Uuid,
    user_message: &str,
    plan: &ExecutionPlan,
    step_states: &std::collections::HashMap<String, String>,
    step_notes: &std::collections::HashMap<String, String>,
    agent_fait_reste: &HashMap<String, (String, String)>,
) -> String {
    const DEFAULT_FAIT: &str = "_(À remplir : ce qui est réellement accompli pour cette étape, après `read_file` sur ce plan.)_";
    const DEFAULT_RESTE: &str = "_(À remplir : ce qu'il reste à faire. Indiquer « rien » ou laisser vide seulement si l'étape est à 100 % — l'orchestrateur vérifie les livrables sur disque.)_";

    let mut out = String::new();
    out.push_str("# Orchestrator Plan Trace\n\n");
    out.push_str(&format!("- root_task_id: `{}`\n", root_task_id));
    out.push_str(&format!("- updated_at: `{}`\n\n", Utc::now().to_rfc3339()));
    out.push_str("## User request (excerpt)\n\n");
    out.push_str(&user_message.chars().take(1200).collect::<String>());
    out.push_str("\n\n## Steps\n\n");
    for s in &plan.steps {
        let status = step_states
            .get(&s.step_id)
            .cloned()
            .unwrap_or_else(|| "pending".to_string());
        out.push_str(&format!("### {} ({})\n\n", s.step_id, s.agent_type));
        out.push_str(&format!("- status: `{}`\n", status));
        if !s.depends_on.is_empty() {
            out.push_str(&format!("- depends_on: {}\n", s.depends_on.join(", ")));
        }
        if let Some(ref d) = s.deliverables {
            if !d.is_empty() {
                out.push_str("- deliverables:\n");
                for item in d {
                    out.push_str(&format!("  - `{}`\n", item));
                }
            }
        }
        let note = step_notes.get(&s.step_id).cloned().unwrap_or_default();
        if !note.is_empty() {
            out.push_str(&format!("- note: {}\n", note));
        }
        let (fait_body, reste_body) = agent_fait_reste
            .get(&s.step_id)
            .cloned()
            .unwrap_or_default();
        let fait_display = if fait_body.trim().is_empty() {
            DEFAULT_FAIT.to_string()
        } else {
            fait_body
        };
        let reste_display = if reste_body.trim().is_empty() {
            DEFAULT_RESTE.to_string()
        } else {
            reste_body
        };
        out.push_str("\n#### Suivi agent (maintenir via `read_file` / `edit_file` / `search_replace` sur ce fichier)\n\n");
        out.push_str("**Fait (agent):**\n");
        out.push_str(&fait_display);
        out.push_str("\n\n**Reste (agent):**\n");
        out.push_str(&reste_display);
        out.push_str("\n\n");
    }
    out
}

async fn persist_plan_trace(workspace_root: &Path, rel_path: &str, content: &str) {
    let path = workspace_root.join(rel_path);
    if let Some(parent) = path.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    let _ = tokio::fs::write(path, content).await;
}

/// Re-reads the plan file from disk so agent edits under **Fait (agent):** / **Reste (agent):** are preserved across orchestrator refreshes.
async fn persist_plan_trace_merged(
    workspace_root: &Path,
    plan_trace_rel: &str,
    root_task_id: Uuid,
    user_message: &str,
    plan: &ExecutionPlan,
    step_states: &std::collections::HashMap<String, String>,
    step_notes: &std::collections::HashMap<String, String>,
) {
    let merged = load_agent_fait_reste_from_disk(workspace_root, plan_trace_rel).await;
    let md = render_plan_trace_markdown(
        root_task_id,
        user_message,
        plan,
        step_states,
        step_notes,
        &merged,
    );
    persist_plan_trace(workspace_root, plan_trace_rel, &md).await;
}

fn deliverable_workspace_rel(d: &str) -> String {
    let t = d.trim();
    // Strip `workspace:/` prefix → path is workspace-relative (no leading slash expected after it)
    if let Some(rest) = t.strip_prefix("workspace:/") {
        return rest.replace('\\', "/");
    }
    // Strip `workspace:` prefix, then any leading slash that follows it
    if let Some(rest) = t.strip_prefix("workspace:") {
        return rest.trim_start_matches('/').replace('\\', "/");
    }
    // For all other paths (relative paths only; absolute paths are rejected by
    // deliverable_rel_is_safe before reaching this function) preserve as-is.
    t.replace('\\', "/")
}

/// Returns `true` when a deliverable path is safe to use (workspace-relative only).
/// Rejects absolute paths (Unix `/` or Windows drive-letter prefix), backslash-rooted
/// paths, and paths containing `..` components.  Deliverables must be relative paths
/// so that disk checks are always resolved against the task workspace and cannot be
/// satisfied by pre-existing system files.
fn deliverable_rel_is_safe(rel: &str) -> bool {
    if rel.trim().is_empty() {
        return false;
    }
    // Reject Unix absolute paths (starting with `/`)
    if rel.starts_with('/') {
        return false;
    }
    // Reject backslash-rooted paths (Windows-style absolute paths)
    if rel.starts_with('\\') {
        return false;
    }
    // Reject Windows drive-letter prefixes like C: or c: (both upper and lower case)
    if rel.len() >= 2 {
        let bytes = rel.as_bytes();
        if bytes[1] == b':' && bytes[0].to_ascii_lowercase().is_ascii_alphabetic() {
            return false;
        }
    }
    // Reject any `..` path component; split on both `/` and `\` for defence in depth
    for component in rel.split(['/', '\\']) {
        if component == ".." {
            return false;
        }
    }
    true
}

/// Deliverable lists a directory when the path ends with `/` or `\` (e.g. `workspace:/proj/scripts/`).
fn deliverable_targets_directory(raw: &str, rel: &str) -> bool {
    let t = raw.trim();
    t.ends_with('/') || t.ends_with('\\') || rel.ends_with('/') || rel.ends_with('\\')
}

fn deliverable_rel_normalized_dir(rel: &str) -> String {
    rel.trim_end_matches('/')
        .trim_end_matches('\\')
        .replace('\\', "/")
}

fn workspace_deliverable_satisfied(workspace_root: &Path, raw: &str) -> bool {
    let rel = deliverable_workspace_rel(raw);
    if rel.trim().is_empty() {
        return false;
    }
    if !deliverable_rel_is_safe(&rel) {
        return false;
    }
    let norm = deliverable_rel_normalized_dir(&rel);
    let Ok(root) = workspace_root.canonicalize() else { return false };
    let Ok(path) = root.join(&norm).canonicalize() else { return false };
    if !path.starts_with(&root) {
        return false;
    }
    if deliverable_targets_directory(raw, &rel) {
        return path.is_dir();
    }
    let Ok(metadata) = path.metadata() else { return false };
    if !metadata.is_file() || metadata.len() == 0 {
        return false;
    }
    use std::io::BufRead;
    let Ok(file) = std::fs::File::open(&path) else { return false };
    let mut reader = std::io::BufReader::new(file);
    let Ok(prefix) = reader.fill_buf() else { return false };
    let ext = Path::new(&norm).extension().and_then(|ext| ext.to_str()).unwrap_or_default();
    if ext.eq_ignore_ascii_case("pdf") {
        return prefix.starts_with(b"%PDF-");
    }
    if ext.eq_ignore_ascii_case("pptx") {
        return prefix.starts_with(b"PK\x03\x04");
    }
    // Older versions created these placeholders when a worker failed. They are
    // not evidence that the workspace operation produced the requested result.
    let prefix = String::from_utf8_lossy(prefix);
    if prefix.starts_with("# Deliverable (auto)\n\n**Root task:**")
        || prefix.starts_with("# Akasha auto-deliverable ")
        || prefix.contains(r#""_akasha_auto_deliverable":true"#) && prefix.contains("Placeholder JSON")
        || prefix.contains(r#""akasha_auto_deliverable":true"#) && prefix.contains("Akasha placeholder")
    {
        return false;
    }
    if ext.eq_ignore_ascii_case("json") || ext.eq_ignore_ascii_case("ipynb") {
        if metadata.len() > 8 * 1024 * 1024 { return false; }
        let Ok(value) = serde_json::from_reader::<_, serde_json::Value>(reader) else { return false };
        return value["_akasha_auto_deliverable"] != true && value["akasha_auto_deliverable"] != true;
    }
    true
}

/// Check each distinct declared workspace artifact (first spelling wins).
fn collect_plan_deliverable_checks(plan: &ExecutionPlan, workspace_root: &Path) -> Vec<(String, bool)> {
    use std::collections::HashSet;
    let mut seen_keys = HashSet::new();
    let mut checks = Vec::new();
    for step in &plan.steps {
        let Some(deliverables) = step.deliverables.as_ref() else {
            continue;
        };
        for d in deliverables {
            let raw = d.trim();
            if raw.is_empty() {
                continue;
            }
            let rel = deliverable_workspace_rel(raw);
            let logical_path = deliverable_rel_normalized_dir(&rel);
            let logical_path = if cfg!(windows) { logical_path.to_lowercase() } else { logical_path };
            if seen_keys.insert((logical_path, deliverable_targets_directory(raw, &rel))) {
                checks.push((raw.to_string(), workspace_deliverable_satisfied(workspace_root, raw)));
            }
        }
    }
    checks
}

fn append_present_deliverables(message: &mut String, checks: &[(String, bool)], french: bool) {
    if checks.iter().any(|(_, present)| *present) {
        message.push_str(if french { "\n\nFichiers ou dossiers présents sur disque :" } else { "\n\nFiles or directories present on disk:" });
        for (path, present) in checks {
            if *present {
                message.push_str("\n- ");
                message.push_str(path);
            }
        }
    }
}

fn artifact_observations(checks: &[(String, bool)]) -> Vec<serde_json::Value> {
    checks.iter().map(|(path, present)| serde_json::json!({
        "name": "workspace_artifact",
        "path": path,
        "status": if *present { "present" } else { "missing_or_invalid" }
    })).collect()
}

fn collect_missing_safe_deliverables(plan: &ExecutionPlan, workspace_root: &Path) -> Vec<String> {
    collect_plan_deliverable_checks(plan, workspace_root).into_iter()
        .filter_map(|(path, present)| (!present && deliverable_rel_is_safe(&deliverable_workspace_rel(&path))).then_some(path))
        .collect()
}

/// Decompose a user request into one or more subtasks via LLM. Falls back to single "conversation" on error, timeout or empty.
#[allow(dead_code)]
async fn decompose_request(
    llm_router: &Arc<akasha_llm::LLMRouter>,
    message: &str,
) -> Vec<Subtask> {
    decompose_to_plan(llm_router, message, Path::new("."), None)
        .await
        .0
        .to_subtasks()
}

async fn decompose_to_plan(
    llm_router: &Arc<akasha_llm::LLMRouter>,
    message: &str,
    data_dir: &Path,
    preferred_task_type_override: Option<&str>,
) -> (ExecutionPlan, DecomposeDiagnostics) {
    let rules = OrchestrationRules::load(data_dir);
    if let Some((agent, msg)) = rules.match_message(message) {
        return (
            ExecutionPlan::from_legacy(&[(agent, msg)]),
            DecomposeDiagnostics {
                task_type_used: "rules".to_string(),
                reason: "rules_match".to_string(),
                attempt: "primary".to_string(),
            },
        );
    }
    let project_like = is_project_like_request(message);
    let preferred_task_type = preferred_task_type_override
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| resolve_decompose_task_type(llm_router));
    let prompt = format!(
        "{}{}{}",
        DECOMPOSER_PROMPT_TEMPLATE,
        message,
        JSON_PLAN_SUFFIX
    );
    let system_max_tokens = std::env::var("AKASHA_SYSTEM_TASK_MAX_TOKENS")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(4096);
    let request = CompletionRequest {
        require_tool: false,
        conversation: None,
        tools: None,
        prompt,
        max_tokens: Some(system_max_tokens),
        temperature: Some(0.2),
        preferred_task_type: Some(preferred_task_type.clone()),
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
    let decompose_timeout = {
        let base = decompose_timeout();
        // Ollama needs extra time on first call (model cold-start). Push the decompose budget
        // up when Ollama is registered as a provider, so the decomposer has a realistic chance
        // to respond instead of always timing out.
        if llm_router.is_ollama_registered() {
            let ollama_timeout = env_duration_ms("AKASHA_DECOMPOSE_TIMEOUT_MS_OLLAMA", 120_000);
            tracing::debug!(
                timeout_ms = ollama_timeout.as_millis() as u64,
                "decompose: Ollama registered, using extended timeout"
            );
            ollama_timeout
        } else {
            base
        }
    };
    let primary = tokio::time::timeout(decompose_timeout, llm_router.complete(&request)).await;
    if let Ok(Ok(ref resp)) = primary {
        let plan = parse_plan_or_legacy(resp.text.trim(), message);
        let reject_single = project_like
            && plan_is_single_conversation(&plan)
            && plan.steps.len() < project_min_steps();
        if !reject_single {
            return (
                plan,
                DecomposeDiagnostics {
                    task_type_used: preferred_task_type,
                    reason: "ok".to_string(),
                    attempt: "primary".to_string(),
                },
            );
        }
    }

    // Retry with condensed prompt to reduce failure rate on very long requests.
    // Use head+tail so workspace paths and deliverables near the end of the brief
    // are not silently dropped even when the retry succeeds.
    let condensed_req = condense_message_head_tail(message, 5000);
    let retry_prompt = format!(
        "{}\n{}\n\n{}\n\nRetry rules: output strict JSON with >= {} steps for project-like requests; avoid single conversation fallback unless user explicitly asks only for a conversational summary.",
        DECOMPOSER_PROMPT_TEMPLATE,
        condensed_req,
        JSON_PLAN_SUFFIX,
        project_min_steps()
    );
    let retry_request = CompletionRequest {
        require_tool: false,
        conversation: None,
        tools: None,
        prompt: retry_prompt,
        max_tokens: Some(system_max_tokens),
        temperature: Some(0.1),
        preferred_task_type: Some(preferred_task_type.clone()),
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
    let retry_timeout = {
        let base = decompose_retry_timeout();
        if llm_router.is_ollama_registered() {
            let ollama_retry = env_duration_ms("AKASHA_DECOMPOSE_RETRY_TIMEOUT_MS_OLLAMA", 60_000);
            ollama_retry
        } else {
            base
        }
    };
    let retry = tokio::time::timeout(retry_timeout, llm_router.complete(&retry_request)).await;
    if let Ok(Ok(resp)) = retry {
        let plan = parse_plan_or_legacy(resp.text.trim(), message);
        let reject_single = project_like
            && plan_is_single_conversation(&plan)
            && plan.steps.len() < project_min_steps();
        if !reject_single {
            return (
                plan,
                DecomposeDiagnostics {
                    task_type_used: preferred_task_type,
                    reason: "retry_ok".to_string(),
                    attempt: "retry".to_string(),
                },
            );
        } else {
            let plan = build_deterministic_project_fallback_plan(message);
            return (
                plan,
                DecomposeDiagnostics {
                    task_type_used: preferred_task_type,
                    reason: "guardrail_reject_single_conversation".to_string(),
                    attempt: "deterministic_fallback".to_string(),
                },
            );
        }
    }

    if project_like {
        let plan = build_deterministic_project_fallback_plan(message);
        return (
            plan,
            DecomposeDiagnostics {
                task_type_used: preferred_task_type,
                reason: "retry_failed".to_string(),
                attempt: "deterministic_fallback".to_string(),
            },
        );
    }

    match primary {
        Ok(Err(e)) => {
            tracing::debug!(error = %e, "Decompose LLM failed, using single conversation step");
            (
                ExecutionPlan::from_legacy(&[("conversation".to_string(), message.to_string())]),
                DecomposeDiagnostics {
                    task_type_used: preferred_task_type,
                    reason: "llm_error".to_string(),
                    attempt: "primary".to_string(),
                },
            )
        }
        Err(_) => {
            tracing::debug!("Decompose LLM timed out, using single conversation step");
            (
                ExecutionPlan::from_legacy(&[("conversation".to_string(), message.to_string())]),
                DecomposeDiagnostics {
                    task_type_used: preferred_task_type,
                    reason: "timeout".to_string(),
                    attempt: "primary".to_string(),
                },
            )
        }
        Ok(Ok(_)) => {
            // Primary returned but violated guardrails and retry failed.
            (
                ExecutionPlan::from_legacy(&[("conversation".to_string(), message.to_string())]),
                DecomposeDiagnostics {
                    task_type_used: preferred_task_type,
                    reason: "guardrail_or_retry_failure".to_string(),
                    attempt: "primary".to_string(),
                },
            )
        }
    }
}

/// Asks the LLM whether the aggregated response satisfies the user request or agents clearly could not do the task.
/// An unavailable or invalid evaluator cannot attest that the request is fulfilled.
async fn check_satisfaction(
    llm_router: &Arc<akasha_llm::LLMRouter>,
    user_request: &str,
    aggregated_response: &str,
) -> SatisfactionOutcome {
    let prompt = format!(
        r#"You are an evaluator. Given the user's request and the combined response from sub-agents, output exactly one word:

SATISFACTORY — the response fully or substantially answers the user's request.
CANNOT_DO — the agents clearly stated they could not perform the task, lack information, or do not have the necessary tools.
NEEDS_REFINEMENT — the response is incomplete, vague, off-topic, or does not directly address the request (e.g. only a promise to do something, or partial information).

User request: "{}"

Combined response: "{}"

Output only: SATISFACTORY, CANNOT_DO, or NEEDS_REFINEMENT"#,
        user_request.trim().chars().take(500).collect::<String>(),
        aggregated_response.trim().chars().take(2000).collect::<String>()
    );
    let req = CompletionRequest {
        require_tool: false,
        conversation: None,
        tools: None,
        prompt,
        max_tokens: Some(32),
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
    match tokio::time::timeout(
        std::time::Duration::from_secs(30),
        llm_router.complete(&req),
    )
    .await
    {
        Ok(Ok(resp)) => {
            parse_satisfaction(&resp.text)
        }
        _ => SatisfactionOutcome::NeedsRefinement,
    }
}

fn parse_satisfaction(text: &str) -> SatisfactionOutcome {
    match crate::api_tool_parser::strip_redacted_reasoning_blocks(text).trim().to_uppercase().as_str() {
        "SATISFACTORY" => SatisfactionOutcome::Satisfactory,
        "CANNOT_DO" => SatisfactionOutcome::CannotDo,
        _ => SatisfactionOutcome::NeedsRefinement,
    }
}

pub struct Orchestrator {
    bus: EventBus,
    store_path: std::path::PathBuf,
    spec_dir: std::path::PathBuf,
    data_dir: std::path::PathBuf,
    conversation_tx: mpsc::Sender<OrchestratorTask>,
    progress: ProgressCache,
    llm_router: Arc<akasha_llm::LLMRouter>,
    task_completion: TaskCompletionRegistry,
    human_input: HumanInputStore,
    long_term_client: Option<LongTermMemoryClient>,
    short_term: Option<Arc<ShortTermStore>>,
}

impl Orchestrator {
    pub fn new(
        bus: EventBus,
        store_path: std::path::PathBuf,
        spec_dir: std::path::PathBuf,
        data_dir: std::path::PathBuf,
        conversation_tx: mpsc::Sender<OrchestratorTask>,
        progress: ProgressCache,
        llm_router: Arc<akasha_llm::LLMRouter>,
        task_completion: TaskCompletionRegistry,
        human_input: HumanInputStore,
        long_term_client: Option<LongTermMemoryClient>,
        short_term: Option<Arc<ShortTermStore>>,
    ) -> Self {
        Self {
            bus,
            store_path,
            spec_dir,
            data_dir,
            conversation_tx,
            progress,
            llm_router,
            task_completion,
            human_input,
            long_term_client,
            short_term,
        }
    }

    pub async fn run(
        self: Arc<Self>,
        mut rx: mpsc::Receiver<OrchestratorTask>,
    ) {
        while let Some(task) = rx.recv().await {
            let bus = self.bus.clone();
            let store_path = self.store_path.clone();
            let spec_dir = self.spec_dir.clone();
            let data_dir = self.data_dir.clone();
            let conv_tx = self.conversation_tx.clone();
            let progress = self.progress.clone();
            let llm_router = self.llm_router.clone();
            let task_completion = self.task_completion.clone();
            let human_input = self.human_input.clone();
            let long_term_client = self.long_term_client.clone();
            let short_term = self.short_term.clone().filter(|_| !task.incognito);
            let root_task_id = task.task_id;
            let message = task.message;
            let session_id = task.session_id;
            let image_data_urls = task.image_data_urls;
            let execution_mode = task.execution_mode;
            let preferred_task_type = task.preferred_task_type;
            tokio::spawn(async move {
                if let Err(e) = akasha_core::privacy::scoped(crate::privacy::task_scope(&store_path,root_task_id), process_root_task(
                    bus,
                    store_path.as_path(),
                    spec_dir.as_path(),
                    data_dir.as_path(),
                    root_task_id,
                    message,
                    session_id,
                    image_data_urls,
                    conv_tx,
                    progress,
                    llm_router,
                    task_completion,
                    human_input,
                    long_term_client,
                    short_term,
                    execution_mode,
                    preferred_task_type,
                    task.omissions,
                    task.incognito,
                ))
                .await
                {
                    tracing::error!(error = %e, task_id = %root_task_id, "Orchestrator failed");
                }
            });
        }
    }
}

async fn process_root_task(
    bus: EventBus,
    store_path: &Path,
    spec_dir: &Path,
    data_dir: &Path,
    root_task_id: Uuid,
    message: String,
    session_id: String,
    image_data_urls: Option<Vec<String>>,
    conversation_tx: mpsc::Sender<OrchestratorTask>,
    progress: ProgressCache,
    llm_router: Arc<akasha_llm::LLMRouter>,
    task_completion: TaskCompletionRegistry,
    human_input: HumanInputStore,
    long_term_client: Option<LongTermMemoryClient>,
    short_term: Option<Arc<ShortTermStore>>,
    execution_mode: Option<ExecutionMode>,
    preferred_task_type: Option<String>,
    omissions: crate::inline_reply::privacy::Privacy,
    incognito: bool,
) -> anyhow::Result<()> {
    if !akasha_core::Role::OrchestratorAgent.can_spawn_agents() {
        anyhow::bail!("RBAC: orchestrator not allowed to spawn agents");
    }
    let _active_execution=crate::studio_recovery::ActiveRun::enter(root_task_id).map_err(anyhow::Error::msg)?;
    emit_orchestration_state(&bus, root_task_id, OrchestrationState::Received, None);

    // Readiness gates (policy/budget/retries/circuit) before any expensive orchestration.
    let policy_path = data_dir.join("policy_engine.yaml");
    if let Ok(policy) = PolicyEngine::load_from_path(&policy_path) {
        let spent_usd = llm_router
            .metrics()
            .list()
            .values()
            .map(|m| m.total_cost_usd)
            .sum::<f64>();
        let attempt_count = PipelineStore::open(store_path)
            .ok()
            .and_then(|p| p.get(root_task_id).ok().flatten())
            .map(|s| s.attempt_count)
            .unwrap_or(0);
        let circuit_scope = "orchestrator/root";
        let readiness_ok = policy.budget_allows(spent_usd)
            && policy.retries_allow(attempt_count)
            && policy.circuit_allows(circuit_scope);
        if !readiness_ok {
            emit_orchestration_state(
                &bus,
                root_task_id,
                OrchestrationState::Failed,
                Some(serde_json::json!({
                    "reason": "readiness_gates_failed",
                    "spent_usd": spent_usd,
                    "attempt_count": attempt_count,
                    "escalation_mode": policy.escalation_mode(),
                })),
            );
            let store = TaskStore::open(store_path)?;
            store.update_status(root_task_id, TaskStatus::Failed)?;
            let _ = bus.send(
                EventEnvelope::new(
                    EventType::TaskFailed,
                    Some(serde_json::json!({
                        "task_id": root_task_id.to_string(),
                        "reason": "readiness_gates_failed",
                        "escalation_mode": policy.escalation_mode(),
                    })),
                )
                .with_correlation(root_task_id),
            );
            return Ok(());
        }
        emit_orchestration_state(&bus, root_task_id, OrchestrationState::ReadinessChecked, None);
    }
    if execution_mode == Some(ExecutionMode::Orchestrated) {
        if let Ok(pipeline) = PipelineStore::open(store_path) {
            let _ = pipeline.init_if_missing(root_task_id);
        }
    }
    let store = TaskStore::open(store_path)?;
    store.update_status(root_task_id, TaskStatus::Running)?;
    let _ = store.upsert_lease(root_task_id, "orchestrator", 90);
    let (lease_stop_tx, mut lease_stop_rx) = tokio::sync::oneshot::channel::<()>();
    let lease_store_path = store_path.to_path_buf();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_secs(20)) => {
                    if let Ok(s) = TaskStore::open(&lease_store_path) {
                        if !s.get(root_task_id).ok().flatten().is_some_and(|root| orchestration_is_active(&root.status)) {
                            break;
                        }
                        let _ = s.upsert_lease(root_task_id, "orchestrator", 90);
                    }
                }
                _ = &mut lease_stop_rx => break,
            }
        }
    });

    // Immediate progress so the TUI shows feedback before the first LLM call (model loading may take time).
    let _ = bus.send(
        EventEnvelope::new(
            EventType::ProgressUpdate,
            Some(serde_json::json!({
                "task_id": root_task_id.to_string(),
                "progress_pct": 0,
                "message": "Analyzing request…"
            })),
        )
        .with_correlation(root_task_id),
    );

    let _ = bus.send(
        EventEnvelope::new(
            EventType::SubagentStartupPending,
            Some(serde_json::json!({
                "task_id": root_task_id.to_string(),
                "status": "pending"
            })),
        )
        .with_correlation(root_task_id),
    );
    let (startup_watchdog_tx, mut startup_watchdog_rx) = tokio::sync::oneshot::channel();
    tokio::spawn({
        let bus = bus.clone();
        async move {
            let checkpoints = [
                (2_u64, 4_u8, "Orchestrateur en cours de routage…"),
                (5_u64, 7_u8, "Orchestrateur en cours de décomposition…"),
                (10_u64, 9_u8, "Orchestrateur toujours actif — bascule best-effort si besoin…"),
            ];
            for (secs, pct, message) in checkpoints {
                tokio::select! {
                    _ = tokio::time::sleep(std::time::Duration::from_secs(secs)) => {
                        let _ = bus.send(
                            EventEnvelope::new(
                                EventType::ProgressUpdate,
                                Some(serde_json::json!({
                                    "task_id": root_task_id.to_string(),
                                    "progress_pct": pct,
                                    "message": message,
                                })),
                            )
                            .with_correlation(root_task_id),
                        );
                    }
                    _ = &mut startup_watchdog_rx => return,
                }
            }
        }
    });
    let mut startup_watchdog_tx = Some(startup_watchdog_tx);
    emit_timeline_for_task(&bus, Some(store_path), root_task_id, "decompose_start", None);
    let decompose_started = Instant::now();
    emit_orchestration_state(&bus, root_task_id, OrchestrationState::Planning, None);

    let gated_outputs = if store.get(root_task_id)?.is_some_and(|task| task.studio_project_id.is_none()) {
        crate::orchestration_acceptance::recognized_outputs(&message)
    } else {
        Vec::new()
    };
    let conditional = gated_outputs.first()
        .filter(|output| crate::orchestration_acceptance::control_output(&message).as_ref() == Some(*output))
        .and_then(|_| super::conditional_execution::plan(&message));
    let conditional_plan = conditional.is_some();
    let (mut plan, decompose_diag) = if let Some(plan) = conditional {
        (plan, DecomposeDiagnostics {
            attempt: "explicit_steps".into(),
            reason: "conditional_file_workflow".into(),
            task_type_used: "local".into(),
        })
    } else {
        decompose_to_plan(&llm_router, &message, data_dir, preferred_task_type.as_deref()).await
    };
    let decompose_duration_ms = decompose_started.elapsed().as_millis() as u64;
    let decompose_attempt = decompose_diag.attempt.clone();
    let decompose_reason = decompose_diag.reason.clone();
    let decompose_task_type = decompose_diag.task_type_used.clone();
    emit_timeline_for_task(
        &bus,
        Some(store_path),
        root_task_id,
        "decompose_end",
        Some(serde_json::json!({
            "duration_ms": decompose_duration_ms,
            "attempt": decompose_attempt,
            "reason": decompose_reason,
            "task_type_used": decompose_task_type,
        })),
    );
    tracing::info!(
        task_id = %root_task_id,
        decompose_ms = decompose_duration_ms,
        attempt = %decompose_diag.attempt,
        reason = %decompose_diag.reason,
        task_type_used = %decompose_diag.task_type_used,
        "decompose_to_plan finished"
    );
    let steps_before = plan.to_subtasks();
    let steps_after = if conditional_plan { steps_before.clone() }
        else { apply_decomposition_override(&message, steps_before.clone()) };
    if steps_after != steps_before {
        if steps_after.len() == plan.steps.len() {
            // Preserve step metadata (depends_on, acceptance_criteria, deliverables); only
            // patch the agent_type (and intent, if changed) for each step in-place.
            for (plan_step, (new_agent, new_intent)) in
                plan.steps.iter_mut().zip(steps_after.iter())
            {
                plan_step.agent_type = new_agent.clone();
                plan_step.intent = new_intent.clone();
            }
        } else {
            // Step count changed (defensive fallback; shouldn't happen with current overrides).
            plan = ExecutionPlan::from_legacy(&steps_after);
        }
    }
    let mut steps = plan.to_subtasks();
    let stable_mode = gated_outputs.is_empty() && stable_mode_enabled(&message);
    if stable_mode {
        // Stable mode: keep deterministic order and trim to a bounded fan-out.
        let mut stable_steps = plan.steps.clone();
        stable_steps.sort_by(|a, b| a.step_id.cmp(&b.step_id));
        let cap = std::env::var("AKASHA_STABLE_MODE_MAX_STEPS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(3);
        stable_steps.truncate(cap.max(1));
        plan.steps = stable_steps;
        steps = plan.to_subtasks();
    }
    let (copy_bindings, read_bindings) = store_path.parent()
        .map(|workspace| bind_requested_copies(&message, workspace, &mut plan))
        .unwrap_or_default();
    if !copy_bindings.is_empty() {
        steps = plan.to_subtasks();
    }
    if !gated_outputs.is_empty() && !guarded_plan_has_gate(
        &plan, &gated_outputs, &crate::orchestration_acceptance::declared_json_outputs(&message),
    ) {
        if let Some(tx) = startup_watchdog_tx.take() {
            let _ = tx.send(());
        }
        finish_acceptance_outcome(short_term.as_deref(), &session_id, &message,
            &bus, store_path, root_task_id, TaskStatus::Failed,
            "intermediate_validation_plan",
            "Le plan ne sépare pas la vérification du résultat intermédiaire des étapes qui en dépendent.".into(),
            Vec::new()).await;
        let _ = lease_stop_tx.send(());
        return Ok(());
    }
    let plan_hash = compute_plan_hash(&plan);
    llm_router.metrics().record_plan_stability_score(if stable_mode { 1.0 } else { 0.7 });
    let _ = bus.send(
        EventEnvelope::new(
            EventType::TaskDecomposed,
            Some(serde_json::json!({
                "task_id": root_task_id.to_string(),
                "subtask_count": steps.len(),
                "agents": steps.iter().map(|(a, _)| a.as_str()).collect::<Vec<_>>(),
                "plan_id": plan.plan_id.to_string(),
                "decompose_model_task_type": decompose_diag.task_type_used,
                "decompose_reason": decompose_diag.reason,
                "decompose_attempt": decompose_diag.attempt,
                "stable_mode": stable_mode,
                "plan_hash": plan_hash
            })),
        )
        .with_correlation(root_task_id),
    );
    let _ = bus.send(
        EventEnvelope::new(
            EventType::PlanProposed,
            Some(serde_json::json!({
                "schema_version": 1,
                "task_id": root_task_id.to_string(),
                "plan_id": plan.plan_id.to_string(),
                "plan_hash": plan_hash,
                "steps": plan.steps.iter().map(|s| serde_json::json!({
                    "step_id": s.step_id,
                    "agent_type": s.agent_type,
                    "intent_preview": s.intent.chars().take(400).collect::<String>(),
                    "depends_on": s.depends_on,
                    "acceptance_criteria_preview": s.acceptance_criteria.as_ref().map(|a| a.chars().take(300).collect::<String>()),
                    "deliverables": s.deliverables,
                })).collect::<Vec<_>>()
            })),
        )
        .with_correlation(root_task_id),
    );
    emit_orchestration_state(
        &bus,
        root_task_id,
        OrchestrationState::Executing,
        Some(serde_json::json!({"stable_mode": stable_mode, "steps": plan.steps.len()})),
    );

    // Progress message so UIs can show "task delegated to specialized agent(s)"
    let delegation_msg = if steps.len() == 1 {
        format!("Task delegated to agent « {} ».", steps[0].0)
    } else {
        let agents: Vec<&str> = steps.iter().map(|(a, _)| a.as_str()).collect();
        format!(
            "Task split into {} subtask(s) — specialized agents: {}.",
            steps.len(),
            agents.join(", ")
        )
    };
    let _ = bus.send(
        EventEnvelope::new(
            EventType::ProgressUpdate,
            Some(serde_json::json!({
                "task_id": root_task_id.to_string(),
                "progress_pct": 0,
                "message": delegation_msg
            })),
        )
        .with_correlation(root_task_id),
    );

    // Single subtask (schedule): create recurring task in the app, no delegation to code agent.
    if steps.len() == 1 && steps[0].0 == "schedule" {
        if let Some(tx) = startup_watchdog_tx.take() {
            let _ = tx.send(());
        }
        let payload = steps[0].1.as_str();
        let parts: Vec<&str> = payload.splitn(3, '|').map(str::trim).collect();
        let (interval_secs, name, reminder_message) = if parts.len() >= 3 {
            let interval_secs = parts[0].parse::<u64>().unwrap_or(7200);
            let name = parts[1].to_string();
            let reminder_message = parts[2].to_string();
            (interval_secs, name, reminder_message)
        } else if parts.len() == 2 {
            let interval_secs = parts[0].parse::<u64>().unwrap_or(7200);
            (interval_secs, "Reminder".to_string(), parts[1].to_string())
        } else {
            (7200, "Reminder".to_string(), payload.to_string())
        };
        let schedule_store = match ScheduleStore::open(store_path) {
            Ok(s) => s,
            Err(e) => {
                let _ = bus.send(
                    EventEnvelope::new(
                        EventType::ProgressUpdate,
                        Some(serde_json::json!({
                            "task_id": root_task_id.to_string(),
                            "progress_pct": 100,
                            "message": format!("Recurrence creation error: {}", e)
                        })),
                    )
                    .with_correlation(root_task_id),
                );
                let _ = store.update_status(root_task_id, TaskStatus::Failed);
                let _ = bus.send(
                    EventEnvelope::new(EventType::TaskFailed, Some(serde_json::json!({ "task_id": root_task_id.to_string() })))
                        .with_correlation(root_task_id),
                );
                return Ok(());
            }
        };
        let now = Utc::now();
        let schedule = Schedule {
            id: Uuid::new_v4(),
            name: name.clone(),
            description: format!("Reminder every {} seconds", interval_secs),
            enabled: true,
            timezone: "UTC".to_string(),
            rrule: String::new(),
            interval_seconds: Some(interval_secs),
            start_at: now,
            end_at: None,
            channel_context: Some(reminder_message.clone()),
            created_at: now,
            updated_at: now,
        };
        if let Err(e) = schedule_store.insert_schedule(&schedule) {
            let _ = bus.send(
                EventEnvelope::new(
                    EventType::ProgressUpdate,
                    Some(serde_json::json!({
                        "task_id": root_task_id.to_string(),
                        "progress_pct": 100,
                        "message": format!("Recurrence creation error: {}", e)
                    })),
                )
                .with_correlation(root_task_id),
            );
            let _ = store.update_status(root_task_id, TaskStatus::Failed);
            let _ = bus.send(
                EventEnvelope::new(EventType::TaskFailed, Some(serde_json::json!({ "task_id": root_task_id.to_string() })))
                    .with_correlation(root_task_id),
            );
            return Ok(());
        }
        let _ = bus.send(
            EventEnvelope::new(
                EventType::ScheduleCreated,
                Some(serde_json::json!({
                    "schedule_id": schedule.id.to_string(),
                    "name": schedule.name,
                    "interval_seconds": interval_secs
                })),
            )
            .with_correlation(root_task_id),
        );
        let interval_desc = if interval_secs >= 86400 {
            format!("tous les {} jours", interval_secs / 86400)
        } else if interval_secs >= 3600 {
            format!("toutes les {} heures", interval_secs / 3600)
        } else if interval_secs >= 60 {
            format!("toutes les {} minutes", interval_secs / 60)
        } else {
            format!("toutes les {} secondes", interval_secs)
        };
        let success_msg = format!(
            "Récurrence créée : « {} ». {} — Tu peux la voir dans l'onglet Calendrier.",
            name, interval_desc
        );
        let _ = bus.send(
            EventEnvelope::new(
                EventType::ProgressUpdate,
                Some(serde_json::json!({
                    "task_id": root_task_id.to_string(),
                    "progress_pct": 100,
                    "message": success_msg
                })),
            )
            .with_correlation(root_task_id),
        );
        let _ = store.update_status(root_task_id, TaskStatus::Completed);
        let _ = lease_stop_tx.send(());
        if let Ok(s) = TaskStore::open(store_path) {
            let _ = s.clear_lease(root_task_id);
        }
        learn_from_task_outcome_async(
            long_term_client.clone(),
            root_task_id,
            message.clone(),
            "completed".to_string(),
            success_msg.clone(),
            Some(session_id.clone()),
            None,
        )
        .await;
        let _ = bus.send(
            EventEnvelope::new(
                EventType::TaskCompleted,
                Some(serde_json::json!({
                    "task_id": root_task_id.to_string(),
                    "status": "completed",
                    "model_used": Option::<String>::None
                })),
            )
            .with_correlation(root_task_id),
        );
        return Ok(());
    }

    // Single subtask (conversation): delegate to conversation worker for root (user sees reply on root_id).
    if steps.len() == 1 && steps[0].0 == "conversation" {
        let _ = store.update_assigned_agent(root_task_id, "conversation");
        // Do NOT wrap in [Task]\n/Objective scaffolding for a plain conversation step.
        // That format adds "Akasha project" framing that confuses small local models into
        // asking project clarification questions instead of answering the user's actual request.
        // The intent is exactly the user's raw message — send it directly.
        let conv_body = message.clone();
        let _ = bus.send(
            EventEnvelope::new(
                EventType::SubagentStartupStarted,
                Some(serde_json::json!({
                    "task_id": root_task_id.to_string(),
                    "status": "started",
                    "mode": "single_conversation"
                })),
            )
            .with_correlation(root_task_id),
        );
        emit_timeline_once_for_task(
            &bus,
            Some(store_path),
            root_task_id,
            "first_subagent_spawned",
            Some(serde_json::json!({ "mode": "single_conversation" })),
        );
        log_latency_metric(store_path, root_task_id, "ttfa_ms");
        if let Some(tx) = startup_watchdog_tx.take() {
            let _ = tx.send(());
        }
        drop(_active_execution);
        conversation_tx
            .send(OrchestratorTask {
                task_id: root_task_id,
                message: conv_body,
                session_id,
                image_data_urls,
                execution_mode: None,
                preferred_task_type: None,
                incognito,
                omissions: omissions.clone(),
            })
            .await
            .map_err(|_| anyhow::anyhow!("conversation channel closed"))?;
        return Ok(());
    }

    // Checkpoint for resume (Phase 7): persist plan so we can recover after crash.
    if execution_mode == Some(ExecutionMode::Orchestrated) {
        if let Ok(pipeline) = PipelineStore::open(store_path) {
            let checkpoint = serde_json::json!({
                "plan_id": plan.plan_id.to_string(),
                "steps": plan.steps.iter().map(|s| serde_json::json!({
                    "step_id": &s.step_id,
                    "agent_type": &s.agent_type,
                    "intent": &s.intent,
                    "depends_on": &s.depends_on,
                    "acceptance_criteria": &s.acceptance_criteria,
                    "deliverables": &s.deliverables,
                })).collect::<Vec<_>>(),
                "aggregated_so_far": ""
            });
            if let Ok(s) = serde_json::to_string(&checkpoint) {
                let _ = pipeline.set_checkpoint(root_task_id, &s);
            }
        }
    }

    let _ = bus.send(
        EventEnvelope::new(
            EventType::PlanCommitted,
            Some(serde_json::json!({
                "schema_version": 1,
                "task_id": root_task_id.to_string(),
                "plan_id": plan.plan_id.to_string(),
                "step_count": plan.steps.len()
            })),
        )
        .with_correlation(root_task_id),
    );

    // Multiple subtasks: waves (parallel within wave); aggregator collects all replies.
    let store_path_buf = store_path.to_path_buf();
    let spec_dir_buf = spec_dir.to_path_buf();
    let data_dir_buf = data_dir.to_path_buf();
    let steps_count = plan.steps.len();
    let plan_spawn = plan.clone();
    let root_plan_id = plan.plan_id.to_string(); // captured by aggregator spawn
    let user_message = message.clone();
    let conversation_tx_aggregator = conversation_tx.clone();
    let session_id_aggregator = session_id.clone();
    let short_term_aggregator = short_term.clone();
    let execution_mode_aggregator = execution_mode;
    let plan_trace_rel = plan_trace_rel_path(root_task_id);
    const GENERIC_MESSAGES: &[&str] = &["Done.", "Failed.", "Cancelled."];
    let per_child_timeout = child_completion_timeout();
    let per_child_retry_timeout = child_retry_timeout();
    let child_activity_timeout = child_first_activity_timeout();
    let retry_timeout = deliverable_retry_timeout();
    let mut startup_watchdog_tx = startup_watchdog_tx;
    let aggregate_scope=crate::privacy::task_scope(store_path,root_task_id);
    tokio::spawn(akasha_core::privacy::scoped(aggregate_scope,async move {
        let _active_execution = _active_execution;
        let stop_if_needed = || stop_orchestration_if_needed(
            &store_path_buf, root_task_id, &human_input, &task_completion, &bus,
        );
        if stop_if_needed().await {
            return;
        }
        let workspace_root = store_path_buf
            .parent()
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let mut step_states: std::collections::HashMap<String, String> = plan_spawn
            .steps
            .iter()
            .map(|s| (s.step_id.clone(), "pending".to_string()))
            .collect();
        let mut step_notes: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        persist_plan_trace_merged(
            &workspace_root,
            &plan_trace_rel,
            root_task_id,
            &user_message,
            &plan_spawn,
            &step_states,
            &step_notes,
        )
        .await;
        let mut waves = plan_spawn.execution_waves().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "execution_waves error");
            Vec::new()
        });
        if waves.is_empty() {
            if plan_spawn.steps.is_empty() {
                return;
            }
            waves = vec![(0..plan_spawn.steps.len()).collect::<Vec<_>>()];
        }
        let mut step_outputs: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        let mut wave_step_counter = 0usize;
        let mut first_child_spawned = false;
        let mut recovery_used = false;
        let mut cumulative_problem_sids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut child_was_stopped = false;
        let guarded = !gated_outputs.is_empty();
        let mut acceptance_checks = Vec::new();
        let mut rejected_gate = None;
        let mut verified_stop = None;
        let root_studio_project_id: Option<String> = TaskStore::open(&store_path_buf)
            .ok()
            .and_then(|st| st.get(root_task_id).ok().flatten())
            .and_then(|t| t.studio_project_id.clone());
        for (wave_idx, wave) in waves.iter().enumerate() {
            if stop_if_needed().await { return; }
            let mut batch: Vec<(Uuid, Arc<tokio::sync::Notify>, String, Vec<String>)> = Vec::new();
            for &idx in wave {
                if stop_if_needed().await {
                    return;
                }
                let step = match plan_spawn.steps.get(idx) {
                    Some(s) => s,
                    None => continue,
                };
                if step.depends_on.iter().any(|dependency| cumulative_problem_sids.contains(dependency)) {
                    cumulative_problem_sids.insert(step.step_id.clone());
                    step_states.insert(step.step_id.clone(), "blocked".into());
                    step_notes.insert(step.step_id.clone(), "A prerequisite failed; dependent work was not started.".into());
                    persist_plan_trace_merged(&workspace_root, &plan_trace_rel, root_task_id,
                        &user_message, &plan_spawn, &step_states, &step_notes).await;
                    if let Ok(store) = TaskStore::open(&store_path_buf) {
                        let _ = store.insert_event(root_task_id, "subtask_dependency_blocked", Some(&serde_json::json!({"step_id":step.step_id,"depends_on":step.depends_on,"reason":"A prerequisite failed; dependent work was not started."})), &Utc::now().to_rfc3339());
                    }
                    continue;
                }
                let step_files = step.deliverables.as_deref().unwrap_or_default();
                let writes_gate = gated_outputs.iter().any(|output| step_files.contains(output));
                let scope_writes = guarded;
                let mut sub_message = step.intent.clone();
                let mut prepared_document = None;
                if conditional_plan {
                    let document = crate::studio_policy::load(&workspace_root.join("tools_policy.yaml"), &workspace_root)
                        .and_then(|policy| {
                            if writes_gate {
                                let control = crate::orchestration_acceptance::expected_control(
                                    &workspace_root, &user_message, &policy)?;
                                anyhow::ensure!(control.as_ref().is_some_and(|(path, _)| step_files.contains(path)),
                                    "Le résultat du rapprochement ne peut pas être produit depuis les sources déclarées.");
                                Ok(control)
                            } else if let [path] = step_files {
                                crate::orchestration_acceptance::expected_follow_up(
                                    &workspace_root, &user_message, path, &policy)
                                    .map(|value| value.map(|value| (path.clone(), value)))
                            } else {
                                Ok(None)
                            }
                        });
                    match document {
                        Ok(Some((path, value))) => {
                            prepared_document = Some(serde_json::json!({
                                "path":path, "content":serde_json::to_string_pretty(&value).expect("JSON value")
                            }));
                        }
                        Ok(None) => {}
                        Err(error) => {
                            let detail = error.to_string();
                            rejected_gate = Some(detail.clone());
                            step_states.insert(step.step_id.clone(), "failed".into());
                            step_notes.insert(step.step_id.clone(), detail);
                            cumulative_problem_sids.insert(step.step_id.clone());
                            continue;
                        }
                    }
                }
                if let Some(note) = step_outputs.get("__orchestrator_recovery__") {
                    if step
                        .depends_on
                        .iter()
                        .any(|d| cumulative_problem_sids.contains(d))
                    {
                        sub_message = format!(
                            "Orchestrator recovery note (use to unblock or narrow the next actions):\n\n{}\n\n---\n\n{}",
                            note, sub_message
                        );
                    }
                }
                let json_assignment = if conditional_plan && !writes_gate && prepared_document.is_none() {
                    conditional_json_assignment(&workspace_root, &user_message, &plan_spawn, step)
                } else {
                    None
                };
                for dep in &step.depends_on {
                    if let Some(prev) = step_outputs.get(dep) {
                        sub_message = format!("Output from step {}:\n{}\n\n{}", dep, prev, sub_message);
                    }
                }
                if let Some(deliverables) = step.deliverables.as_ref() {
                    if !deliverables.is_empty() {
                        let deliverables_list = deliverables
                            .iter()
                        .map(|d| format!("- {}", d))
                        .collect::<Vec<_>>()
                        .join("\n");
                        sub_message = format!(
                            "{}\n\nMandatory deliverables for this step (create/update each path explicitly with TOOL: write_file):\n{}\n\nDo not only describe files: actually write them.",
                            sub_message, deliverables_list
                        );
                    }
                }
                let agent_type = step.agent_type.as_str();
                let shared = plan_spawn.shared_context_markdown(&user_message, step);
                let deliverables_required = step
                    .deliverables
                    .as_ref()
                    .map(|d| !d.is_empty())
                    .unwrap_or(false);
                let mut child_message = copy_bindings.get(&step.step_id).or_else(|| read_bindings.get(&step.step_id))
                    .cloned().unwrap_or_else(|| compose_orchestrated_child_message(
                    agent_type,
                    &sub_message,
                    &shared,
                    deliverables_required,
                ));
                if scope_writes {
                    child_message.push('\n');
                    child_message.push_str(crate::orchestration_acceptance::WRITE_SCOPE_MARKER);
                }
                let step_id_for_events = step.step_id.clone();
                let child_id = Uuid::new_v4();
                let task = Task {
                    id: child_id,
                    parent_task_id: Some(root_task_id),
                    status: TaskStatus::Pending,
                    assigned_agent: step.agent_type.clone(),
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                    initial_message: {
                        const MAX: usize = 500;
                        if child_message.chars().count() > MAX {
                            Some(child_message.chars().take(MAX).chain(std::iter::once('…')).collect::<String>())
                        } else if child_message.is_empty() {
                            None
                        } else {
                            Some(child_message.clone())
                        }
                    },
                    studio_project_id: root_studio_project_id.clone(),
                };
                // Open TaskStore in a short scope so it is dropped before any .await.
                {
                    let Ok(store) = TaskStore::open(&store_path_buf) else { continue };
                    if !store.insert_child_if_parent_running(&task).unwrap_or(false) {
                        continue;
                    }
                    let at = Utc::now().to_rfc3339();
                    if scope_writes && store.insert_event(
                        child_id, "orchestration_stage_write_scope",
                        Some(&serde_json::json!({"paths":step_files,"document":prepared_document,"json_assignment":json_assignment})), &at,
                    ).is_err() {
                        let _ = store.transition_if(child_id, &[TaskStatus::Pending], TaskStatus::Failed);
                        cumulative_problem_sids.insert(step.step_id.clone());
                        step_states.insert(step.step_id.clone(), "failed".into());
                        rejected_gate = Some("Le périmètre d'écriture de l'étape n'a pas pu être enregistré.".into());
                        continue;
                    }
                    let _ = store.insert_event(
                        root_task_id,
                        "worker_started",
                        Some(&serde_json::json!({
                            "worker_task_id": child_id.to_string(),
                            "assigned_agent": agent_type,
                            "step_id": &step.step_id,
                            "delegation_reason": step.intent.clone(),
                            "schema_version": 1
                        })),
                        &at,
                    );
                }
                let _ = bus.send(
                    EventEnvelope::new(
                        EventType::SubAgentSpawned,
                        Some(serde_json::json!({
                            "task_id": child_id.to_string(),
                            "parent_id": root_task_id.to_string(),
                            "agent": agent_type,
                            "step_id": &step.step_id,
                            "delegation_reason": step.intent.clone()
                        })),
                    )
                    .with_correlation(root_task_id),
                );
                let _ = bus.send(
                    EventEnvelope::new(
                        EventType::AgentDelegated,
                        Some(serde_json::json!({
                            "task_id": child_id.to_string(),
                            "parent_id": root_task_id.to_string(),
                            "agent": agent_type,
                            "reason": step.intent.clone()
                        })),
                    )
                    .with_correlation(root_task_id),
                );
                if !first_child_spawned {
                    first_child_spawned = true;
                    if let Some(tx) = startup_watchdog_tx.take() {
                        let _ = tx.send(());
                    }
                    let _ = bus.send(
                        EventEnvelope::new(
                            EventType::SubagentStartupStarted,
                            Some(serde_json::json!({
                                "task_id": root_task_id.to_string(),
                                "status": "started",
                                "child_task_id": child_id.to_string(),
                                "step_id": step_id_for_events.clone(),
                            })),
                        )
                        .with_correlation(root_task_id),
                    );
                    emit_timeline_once_for_task(
                        &bus,
                        Some(store_path_buf.as_path()),
                        root_task_id,
                        "first_subagent_spawned",
                        Some(serde_json::json!({
                            "child_task_id": child_id.to_string(),
                            "step_id": step_id_for_events,
                        })),
                    );
                    log_latency_metric(store_path_buf.as_path(), root_task_id, "ttfa_ms");
                }
                let _ = bus.send(
                    EventEnvelope::new(
                        EventType::SubtaskStarted,
                        Some(serde_json::json!({
                            "schema_version": 1,
                            "root_task_id": root_task_id.to_string(),
                            "subtask_id": child_id.to_string(),
                            "step_id": &step.step_id,
                            "agent_type": agent_type,
                            "step_index": wave_step_counter,
                        })),
                    )
                    .with_correlation(root_task_id),
                );
                wave_step_counter += 1;
                step_states.insert(step.step_id.clone(), "running".to_string());
                step_notes.insert(step.step_id.clone(), format!("Spawned subtask {}", child_id));
                persist_plan_trace_merged(
                    &workspace_root,
                    &plan_trace_rel,
                    root_task_id,
                    &user_message,
                    &plan_spawn,
                    &step_states,
                    &step_notes,
                )
                .await;
                let notify = Arc::new(tokio::sync::Notify::new());
                task_completion.write().await.insert(child_id, notify.clone());
                if stop_if_needed().await {
                    return;
                }
                if conversation_tx_aggregator
                    .send(OrchestratorTask {
                        task_id: child_id,
                        message: child_message,
                        session_id: session_id_aggregator.clone(),
                        image_data_urls: None,
                        execution_mode: None,
                        preferred_task_type: None,
                        incognito,
                        omissions: omissions.clone(),
                    })
                    .await
                    .is_err()
                {
                    tracing::error!(child_id = %child_id, "orchestrator: conv channel closed");
                }
                let progress_watch = progress.clone();
                let bus_watch = bus.clone();
                let step_id_watch = step.step_id.clone();
                tokio::spawn(async move {
                    if !wait_for_task_activity(&progress_watch, child_id, child_activity_timeout).await {
                        let _ = bus_watch.send(
                            EventEnvelope::new(
                                EventType::ProgressUpdate,
                                Some(serde_json::json!({
                                    "task_id": root_task_id.to_string(),
                                    "progress_pct": 5,
                                    "message": format!("Sous-agent {} en démarrage prolongé — poursuite en mode best-effort.", step_id_watch)
                                })),
                            )
                            .with_correlation(root_task_id),
                        );
                    }
                });
                let deliverables_for_batch = step.deliverables.clone().unwrap_or_default();
                batch.push((child_id, notify, step.step_id.clone(), deliverables_for_batch));
            }
            let futs: Vec<_> = batch
                .iter()
                .map(|(cid, n, sid, _)| {
                    let n = n.clone();
                    let cid = *cid;
                    let sid = sid.clone();
                    let human_input = &human_input;
                    let store_path = &store_path_buf;
                    async move {
                        let waited = wait_for_child(&n, human_input, store_path, root_task_id, cid, per_child_timeout).await;
                        (cid, sid, waited)
                    }
                })
                .collect();
            let wait_results = join_all(futs).await;
            if stop_if_needed().await {
                return;
            }
            let wait_by_child: std::collections::HashMap<Uuid, ChildWait> = wait_results
                .into_iter()
                .map(|(cid, _sid, waited)| (cid, waited))
                .collect();
            // Pre-collect child failed statuses in a synchronous scope before any further .await.
            let child_status: std::collections::HashMap<Uuid, TaskStatus> = {
                match TaskStore::open(&store_path_buf) {
                    Ok(s) => batch.iter().filter_map(|(cid, _, _, _)| {
                        s.get(*cid).ok().flatten().map(|task| (*cid, task.status))
                    }).collect(),
                    Err(_) => std::collections::HashMap::new(),
                }
            };
            let mut problematic_this_wave: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            for (child_id, _, sid, _deliverables) in batch {
                let step_ref = plan_spawn.steps.iter().find(|s| s.step_id == sid);
                task_completion.write().await.remove(&child_id);
                let content = {
                    let g = progress.read().await;
                    g.get(&child_id)
                        .and_then(|q| q.back().map(|e| e.message.trim().to_string()))
                        .unwrap_or_default()
                };
                let mut content = content;
                if !content.trim().is_empty() {
                    if emit_timeline_once_for_task(
                        &bus,
                        Some(store_path_buf.as_path()),
                        root_task_id,
                        "first_meaningful_progress",
                        Some(serde_json::json!({
                            "child_task_id": child_id.to_string(),
                            "step_id": sid.clone(),
                        })),
                    ) {
                        log_latency_metric(store_path_buf.as_path(), root_task_id, "ttfr_ms");
                    }
                }
                let is_copy = copy_bindings.contains_key(&sid);
                let copy_verified = is_copy && TaskStore::open(&store_path_buf).ok()
                    .and_then(|store| store.get_outcome(child_id).ok().flatten())
                    .and_then(|outcome| outcome["verification"].as_array().map(|checks|
                        checks.iter().any(|check| check["kind"] == "verified_copy" && check["status"] == "passed")))
                    .unwrap_or(false);
                let mut stopped = wait_by_child.get(&child_id) == Some(&ChildWait::ChildStopped)
                    || child_status.get(&child_id).is_some_and(operator_stopped_child);
                child_was_stopped |= stopped;
                let mut timed_out = wait_by_child.get(&child_id) == Some(&ChildWait::TimedOut);
                let mut failed = timed_out || stopped || (is_copy && !copy_verified)
                    || matches!(child_status.get(&child_id), Some(TaskStatus::Failed | TaskStatus::Interrupted));
                let needs_quality_retry = !guarded && !stopped && !is_copy && !read_bindings.contains_key(&sid) && (timed_out || child_output_needs_retry(&content));
                if needs_quality_retry {
                    if let Some(step) = step_ref {
                        let retry_agent_type = step.agent_type.clone();
                        let prior_excerpt = if content.trim().is_empty() {
                            "(no usable output captured)".to_string()
                        } else {
                            content.chars().take(1200).collect::<String>()
                        };
                        let retry_body = format!(
                            "[Recovery retry — step {sid}] The previous attempt timed out or returned non-actionable progress text. Continue the SAME step and do the actual work now.\n\nPrevious output excerpt:\n{prior_excerpt}\n\nRequirements:\n- Do not restate your role or instructions.\n- Do not answer with 'still working', 'I am ready', or generic plan text.\n- If deliverables are required, create/update them now with tools.\n- If blocked, state the exact missing input or tool failure and its impact.",
                        );
                        let retry_shared_plan = plan_spawn.shared_context_markdown(&user_message, step);
                        let retry_prompt = compose_orchestrated_child_message(
                            &retry_agent_type,
                            &retry_body,
                            &retry_shared_plan,
                            step.deliverables.as_ref().map(|d| !d.is_empty()).unwrap_or(false),
                        );
                        let retry_id = Uuid::new_v4();
                        let retry_task = Task {
                            id: retry_id,
                            parent_task_id: Some(root_task_id),
                            status: TaskStatus::Pending,
                            assigned_agent: retry_agent_type,
                            created_at: Utc::now(),
                            updated_at: Utc::now(),
                            initial_message: Some(format!("[recovery-retry {sid}]")),
                            studio_project_id: root_studio_project_id.clone(),
                        };
                        let retry_inserted = {
                            TaskStore::open(&store_path_buf)
                                .and_then(|s| s.insert_child_if_parent_running(&retry_task))
                                .unwrap_or(false)
                        };
                        if retry_inserted {
                            let notify_retry = Arc::new(tokio::sync::Notify::new());
                            task_completion.write().await.insert(retry_id, notify_retry.clone());
                            if stop_if_needed().await {
                                return;
                            }
                            let _ = conversation_tx_aggregator
                                .send(OrchestratorTask {
                                    task_id: retry_id,
                                    message: retry_prompt,
                                    session_id: session_id_aggregator.clone(),
                                    image_data_urls: None,
                                    execution_mode: None,
                                    preferred_task_type: None,
                                    incognito,
                                    omissions: omissions.clone(),
                                })
                                .await;
                            let retry_wait = wait_for_child(
                                &notify_retry, &human_input, &store_path_buf, root_task_id, retry_id, per_child_retry_timeout,
                            ).await;
                            if stop_if_needed().await {
                                return;
                            }
                            stopped |= retry_wait == ChildWait::ChildStopped;
                            child_was_stopped |= stopped;
                            task_completion.write().await.remove(&retry_id);
                            let retry_content = {
                                let g = progress.read().await;
                                g.get(&retry_id)
                                    .and_then(|q| q.back().map(|e| e.message.trim().to_string()))
                                    .unwrap_or_default()
                            };
                            if let Ok(s) = TaskStore::open(&store_path_buf) {
                                settle_child_wait(&s, retry_id);
                            }
                            if !retry_content.trim().is_empty() {
                                content = retry_content;
                            }
                            if retry_wait == ChildWait::Finished && !child_output_needs_retry(&content) {
                                timed_out = false;
                                failed = false;
                            }
                        }
                    }
                }
                step_outputs.insert(sid.clone(), content.clone());
                let missing_deliverables = step_ref.filter(|_| !is_copy)
                    .map(|st| missing_deliverables_for_step(st, &workspace_root))
                    .unwrap_or_default();
                // One-shot per-step retry: when deliverables are missing but the step
                // didn't time out, give the agent a second targeted attempt to create
                // the required files before declaring the step failed.
                // This allows downstream dependent steps to work with real files
                // before final verification.
                let missing_after_retry: Vec<String> = if !guarded && !missing_deliverables.is_empty() && !timed_out && !stopped {
                    let retry_agent_type = step_ref
                        .map(|s| s.agent_type.clone())
                        .unwrap_or_else(|| "conversation".to_string());
                    let retry_sub_message = format!(
                        "[Deliverable retry — step {sid}] Your previous response did not create the required files.\n\n\
You MUST now use TOOL: write_file (or TOOL: run_command for directories) to create each of the following paths before you finish. Do not stop until every file exists on disk.\n\n\
Missing deliverables:\n{}\n\n\
Use TOOL: write_file <exact_path> with real, substantive content for each entry above.",
                        missing_deliverables.iter().map(|d| format!("- {d}")).collect::<Vec<_>>().join("\n")
                    );
                    // Build via compose_orchestrated_child_message with deliverables_required=true so
                    // the message contains ORCH_DISK_DELIVERABLES_MARKER.  That marker enables the
                    // hardening in run_message_via_llm(): workspace-file tools are forced into the
                    // tool list, the tool-round floor is raised, and "emit TOOL lines now" re-prompts
                    // fire — exactly the behaviour that must apply on a second attempt after a step
                    // already missed its deliverables once.
                    let retry_shared_plan = step_ref
                        .map(|st| plan_spawn.shared_context_markdown(&user_message, st))
                        .unwrap_or_default();
                    let retry_prompt = compose_orchestrated_child_message(
                        &retry_agent_type,
                        &retry_sub_message,
                        &retry_shared_plan,
                        true,
                    );
                    let retry_id = Uuid::new_v4();
                    let retry_task = Task {
                        id: retry_id,
                        parent_task_id: Some(root_task_id),
                        status: TaskStatus::Pending,
                        assigned_agent: retry_agent_type,
                        created_at: Utc::now(),
                        updated_at: Utc::now(),
                        initial_message: Some(format!("[deliverable-retry {sid}]")),
                        studio_project_id: root_studio_project_id.clone(),
                    };
                    let retry_inserted = {
                        TaskStore::open(&store_path_buf)
                            .and_then(|s| s.insert_child_if_parent_running(&retry_task))
                            .unwrap_or(false)
                    };
                    if retry_inserted {
                        let notify_retry = Arc::new(tokio::sync::Notify::new());
                        task_completion.write().await.insert(retry_id, notify_retry.clone());
                        if stop_if_needed().await {
                            return;
                        }
                        let _ = conversation_tx_aggregator
                            .send(OrchestratorTask {
                                task_id: retry_id,
                                message: retry_prompt,
                                session_id: session_id_aggregator.clone(),
                                image_data_urls: None,
                                execution_mode: None,
                                preferred_task_type: None,
                                incognito,
                                omissions: omissions.clone(),
                            })
                            .await;
                        let retry_wait = wait_for_child(
                            &notify_retry, &human_input, &store_path_buf, root_task_id, retry_id, retry_timeout,
                        ).await;
                        if stop_if_needed().await {
                            return;
                        }
                        child_was_stopped |= retry_wait == ChildWait::ChildStopped;
                        task_completion.write().await.remove(&retry_id);
                        if let Ok(s) = TaskStore::open(&store_path_buf) {
                            settle_child_wait(&s, retry_id);
                        }
                    }
                    // Re-check deliverables after the retry attempt.
                    step_ref
                        .map(|st| missing_deliverables_for_step(st, &workspace_root))
                        .unwrap_or_default()
                } else {
                    missing_deliverables
                };
                let deliverables_incomplete = !missing_after_retry.is_empty();
                if deliverables_incomplete {
                    failed = true;
                    if let Ok(store) = TaskStore::open(&store_path_buf) {
                        let reason = format!("Livrables absents ou non conformes : {}", missing_after_retry.join(", "));
                        let verification = missing_after_retry.iter().map(|path| serde_json::json!({
                            "kind": "deliverable_presence", "path": path, "status": "failed",
                        })).collect::<Vec<_>>();
                        if let Err(error) = store.finalize_outcome(child_id, TaskStatus::Failed, serde_json::json!({
                            "schema_version": 1, "termination_reason": "missing_deliverables", "result": "failed",
                            "reason": reason, "response": reason, "verification": verification, "acceptance_verified": false,
                        })) {
                            tracing::error!(%child_id, %error, "Cannot persist the failed deliverable check");
                        }
                    }
                }
                let mut step_business_stop = false;
                if let Some(step) = step_ref {
                    let files = step.deliverables.as_deref().unwrap_or_default();
                    let is_prerequisite_gate = gated_outputs.iter().any(|output| files.contains(output));
                    if (conditional_plan || is_prerequisite_gate) && !stopped {
                        let gate = if failed {
                            Err(anyhow::anyhow!("Le livrable intermédiaire est absent, invalide ou son étape a échoué."))
                        } else {
                            crate::studio_policy::load(&workspace_root.join("tools_policy.yaml"), &workspace_root)
                                .and_then(|policy| crate::orchestration_acceptance::validate_step(
                                    &workspace_root, &user_message, files, &policy))
                                .and_then(|result| {
                                    anyhow::ensure!(!is_prerequisite_gate || !result.checks.is_empty(),
                                        "Aucun contrôle indépendant disponible pour le livrable intermédiaire.");
                                    Ok(result)
                                })
                        };
                        match gate {
                            Ok(result) => {
                                for check in result.checks {
                                    acceptance_checks.push(serde_json::json!({
                                        "kind":check.kind,"step_id":sid,"path":check.output,"status":"passed"
                                    }));
                                }
                                if let Some(branch) = result.branch.filter(|branch| branch.stops_dependents) {
                                    if conditional_plan {
                                        step_business_stop = true;
                                        verified_stop = Some(branch.output);
                                    } else {
                                        failed = true;
                                        rejected_gate = Some("Le contrôle impose un arrêt qui n'est pas représenté dans le plan.".into());
                                    }
                                }
                            }
                            Err(error) => {
                                failed = true;
                                let detail = error.to_string();
                                let check = serde_json::json!({
                                    "kind":"intermediate_acceptance","step_id":sid,"paths":files,
                                    "status":"failed","detail":detail
                                });
                                if let Err(error) = TaskStore::open(&store_path_buf)
                                    .and_then(|store| reject_intermediate_result(&store, child_id, &detail, &check))
                                {
                                    tracing::error!(%child_id, %error, "Cannot persist rejected intermediate result");
                                }
                                acceptance_checks.push(check);
                                rejected_gate = Some(detail);
                            }
                        }
                        if let Ok(store) = TaskStore::open(&store_path_buf) {
                            let _ = store.insert_event(root_task_id,"intermediate_validation",
                                Some(&serde_json::json!({"step_id":sid,"accepted":!failed,"checks":acceptance_checks})),
                                &Utc::now().to_rfc3339());
                        }
                    }
                }
                let worker_blocked = !step_business_stop && response_indicates_blocked(&content);
                step_states.insert(
                    sid.clone(),
                    if worker_blocked { "blocked".to_string() }
                    else if failed { "failed".to_string() } else { "done".to_string() },
                );
                step_notes.insert(
                    sid.clone(),
                    format!(
                        "Completed subtask {} (failed: {}, timed_out: {}, deliverables_missing: {:?}, content_chars: {})",
                        child_id,
                        failed,
                        timed_out,
                        missing_after_retry,
                        content.chars().count()
                    ),
                );
                persist_plan_trace_merged(
                    &workspace_root,
                    &plan_trace_rel,
                    root_task_id,
                    &user_message,
                    &plan_spawn,
                    &step_states,
                    &step_notes,
                )
                .await;
                if failed || worker_blocked {
                    problematic_this_wave.insert(sid.clone());
                }
                let success = !failed
                    && !worker_blocked
                    && !content.trim().is_empty()
                    && missing_after_retry.is_empty();
                let _ = bus.send(
                    EventEnvelope::new(
                        EventType::SubtaskCompleted,
                        Some(serde_json::json!({
                            "schema_version": 1,
                            "root_task_id": root_task_id.to_string(),
                            "subtask_id": child_id.to_string(),
                            "step_id": sid,
                            "success": success,
                        })),
                    )
                    .with_correlation(root_task_id),
                );
                let assigned_agent = step_ref
                    .map(|s| s.agent_type.as_str())
                    .unwrap_or("unknown");
                if let Ok(store) = TaskStore::open(&store_path_buf) {
                    let at = Utc::now().to_rfc3339();
                    let _ = store.insert_event(
                        root_task_id,
                        "worker_completed",
                        Some(&serde_json::json!({
                            "worker_task_id": child_id.to_string(),
                            "assigned_agent": assigned_agent,
                            "step_id": sid,
                            "success": success,
                            "failed": failed,
                            "schema_version": 1
                        })),
                        &at,
                    );
                }
            }
            cumulative_problem_sids.extend(problematic_this_wave.iter().cloned());

            if verified_stop.is_some() {
                break;
            }
            if !guarded && copy_bindings.is_empty() && !recovery_used
                && !child_was_stopped
                && !problematic_this_wave.is_empty()
                && wave_idx + 1 < waves.len()
            {
                let mut has_future_dependent = false;
                for w2 in waves.iter().skip(wave_idx + 1) {
                    for &idx2 in w2 {
                        if let Some(st2) = plan_spawn.steps.get(idx2) {
                            if st2
                                .depends_on
                                .iter()
                                .any(|d| problematic_this_wave.contains(d))
                            {
                                has_future_dependent = true;
                                break;
                            }
                        }
                    }
                    if has_future_dependent {
                        break;
                    }
                }
                if has_future_dependent {
                    recovery_used = true;
                    let summary: String = problematic_this_wave
                        .iter()
                        .map(|psid| {
                            let c = step_outputs
                                .get(psid)
                                .map(String::as_str)
                                .unwrap_or("(no text)");
                            format!(
                                "- {}: {}",
                                psid,
                                c.chars().take(1200).collect::<String>()
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    let recovery_prompt = format!(
                        r#"You are helping an orchestrator. Some sub-steps failed or reported blocked status.

User request (summary): « {} »

Problematic step outputs (excerpt):
{}

Reply with SHORT actionable guidance only: what the user should provide, which path or tool to retry, or how downstream steps should narrow scope. Do not output a JSON contract block. French or English: match the user request language."#,
                        user_message.chars().take(1500).collect::<String>(),
                        summary
                    );
                    let recovery_id = Uuid::new_v4();
                    let recovery_task = Task {
                        id: recovery_id,
                        parent_task_id: Some(root_task_id),
                        status: TaskStatus::Pending,
                        assigned_agent: "conversation".to_string(),
                        created_at: Utc::now(),
                        updated_at: Utc::now(),
                        initial_message: Some(
                            recovery_prompt
                                .chars()
                                .take(500)
                                .chain(std::iter::once('…'))
                                .collect::<String>(),
                        ),
                        studio_project_id: root_studio_project_id.clone(),
                    };
                    let recovery_ok = TaskStore::open(&store_path_buf)
                        .and_then(|s| s.insert_child_if_parent_running(&recovery_task))
                        .unwrap_or(false);
                    if recovery_ok {
                        let notify_r = Arc::new(tokio::sync::Notify::new());
                        task_completion
                            .write()
                            .await
                            .insert(recovery_id, notify_r.clone());
                        if stop_if_needed().await {
                            return;
                        }
                        let _ = conversation_tx_aggregator
                            .send(OrchestratorTask {
                                task_id: recovery_id,
                                message: recovery_prompt,
                                session_id: session_id_aggregator.clone(),
                                image_data_urls: None,
                                execution_mode: None,
                                preferred_task_type: None,
                                incognito,
                                omissions: omissions.clone(),
                            })
                            .await;
                        let recovery_wait = wait_for_child(
                            &notify_r, &human_input, &store_path_buf, root_task_id, recovery_id, per_child_timeout,
                        ).await;
                        if stop_if_needed().await {
                            return;
                        }
                        child_was_stopped |= recovery_wait == ChildWait::ChildStopped;
                        task_completion.write().await.remove(&recovery_id);
                        let recovery_text = {
                            let g = progress.read().await;
                            g.get(&recovery_id)
                                .and_then(|q| q.back().map(|e| e.message.trim().to_string()))
                                .filter(|s| !s.is_empty() && !GENERIC_MESSAGES.contains(&s.as_str()))
                        };
                        if let Ok(s) = TaskStore::open(&store_path_buf) {
                            settle_child_wait(&s, recovery_id);
                        }
                        if let Some(t) = recovery_text {
                            step_outputs.insert("__orchestrator_recovery__".to_string(), t);
                        }
                    }
                }
            }
        }
        if let Some(output) = verified_stop {
            if stop_if_needed().await { return; }
            for step in &plan_spawn.steps {
                if step_states.get(&step.step_id).is_some_and(|state| state == "done") {
                    continue;
                }
                step_states.insert(step.step_id.clone(), "skipped".into());
                step_notes.insert(step.step_id.clone(), "Skipped after the verified stopping condition.".into());
                if let Ok(store) = TaskStore::open(&store_path_buf) {
                    let _ = store.insert_event(root_task_id, "subtask_condition_skipped",
                        Some(&serde_json::json!({"step_id":step.step_id,"control":output})), &Utc::now().to_rfc3339());
                }
            }
            persist_plan_trace_merged(&workspace_root, &plan_trace_rel, root_task_id,
                &user_message, &plan_spawn, &step_states, &step_notes).await;
            finish_acceptance_outcome(short_term_aggregator.as_deref(), &session_id_aggregator, &user_message,
                &bus, &store_path_buf, root_task_id, TaskStatus::Completed,
                "verified_stop_condition",
                format!("Le rapprochement présente un écart vérifié. Arrêt prévu par la consigne. Rapport disponible dans {output}."),
                acceptance_checks).await;
            let _ = lease_stop_tx.send(());
            return;
        }
        if let Some(detail) = rejected_gate {
            if stop_if_needed().await { return; }
            finish_acceptance_outcome(short_term_aggregator.as_deref(), &session_id_aggregator, &user_message,
                &bus, &store_path_buf, root_task_id, TaskStatus::Failed,
                "intermediate_validation_failed",
                format!("Livrable rejeté. Les étapes qui en dépendent ont été bloquées. {detail}"),
                acceptance_checks).await;
            let _ = lease_stop_tx.send(());
            return;
        }
        if conditional_plan && plan_spawn.steps.iter().all(|step| {
            step_states.get(&step.step_id).is_some_and(|state| state == "done")
                && acceptance_checks.iter().any(|check| {
                    check["step_id"].as_str() == Some(step.step_id.as_str())
                        && check["status"] == "passed"
                })
        }) {
            if stop_if_needed().await { return; }
            let paths = acceptance_checks.iter().filter_map(|check| check["path"].as_str())
                .map(|path| format!("- {path}"))
                .collect::<Vec<_>>().join("\n");
            finish_acceptance_outcome(short_term_aggregator.as_deref(), &session_id_aggregator, &user_message,
                &bus, &store_path_buf, root_task_id, TaskStatus::Completed,
                "verified_workflow",
                format!("Le rapprochement est conforme. Les livrables suivants ont été vérifiés.\n\n{paths}"),
                acceptance_checks).await;
            let _ = lease_stop_tx.send(());
            return;
        }
        const REMEDIATION_ROUNDS: usize = 2;
        for _round in 0..REMEDIATION_ROUNDS {
            if stop_if_needed().await {
                return;
            }
            if guarded || child_was_stopped || !copy_bindings.is_empty() {
                break;
            }
            let missing_deliverables = collect_missing_safe_deliverables(&plan_spawn, &workspace_root);
            if missing_deliverables.is_empty() {
                break;
            }
            let remediation_body = format!(
                r#"Fix missing orchestrated deliverables. These paths are absent or invalid. Repair only these paths:

{}

You MUST use TOOL: write_file once per missing path with the EXACT prefix shown (e.g. workspace:/folder/file.md). When issuing a multiline write, end the turn after the tool calls so prose is not appended to the file. Produce substantive content that matches the original request. For .ipynb output valid JSON notebook text. Use an appropriate generator for binary formats. If that generator is unavailable, leave the file missing and explain the blocker. For paths ending with / (directory deliverables), create the directory tree (e.g. TOOL: run_command with mkdir) then optionally add a marker file inside.

Do not only describe the files — execute the tools."#,
                missing_deliverables
                    .iter()
                    .map(|d| format!("- {}", d))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            let remediation_shared = format!(
                "## Orchestrator remediation\n\n- root_task_id: `{}`\n- Create every listed path under the task workspace; this run uses the same disk checks as normal subtasks.\n\n## Original request\n{}\n",
                root_task_id, user_message
            );
            let remediation_message = compose_orchestrated_child_message(
                "code",
                &remediation_body,
                &remediation_shared,
                true,
            );
            let remediation_id = Uuid::new_v4();
            let remediation_task = Task {
                id: remediation_id,
                parent_task_id: Some(root_task_id),
                status: TaskStatus::Pending,
                assigned_agent: "code".to_string(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
                initial_message: Some(remediation_message.chars().take(500).collect()),
                studio_project_id: root_studio_project_id.clone(),
            };
            let remediation_ok = TaskStore::open(&store_path_buf)
                .and_then(|s| s.insert_child_if_parent_running(&remediation_task))
                .unwrap_or(false);
            if remediation_ok {
                let notify_r = Arc::new(tokio::sync::Notify::new());
                task_completion
                    .write()
                    .await
                    .insert(remediation_id, notify_r.clone());
                if stop_if_needed().await {
                    return;
                }
                let _ = conversation_tx_aggregator
                    .send(OrchestratorTask {
                        task_id: remediation_id,
                        message: remediation_message,
                        session_id: session_id_aggregator.clone(),
                        image_data_urls: None,
                        execution_mode: None,
                        preferred_task_type: None,
                        incognito,
                        omissions: omissions.clone(),
                    })
                    .await;
                let remediation_wait = wait_for_child(
                    &notify_r, &human_input, &store_path_buf, root_task_id, remediation_id, per_child_timeout,
                ).await;
                if stop_if_needed().await {
                    return;
                }
                child_was_stopped |= remediation_wait == ChildWait::ChildStopped;
                task_completion.write().await.remove(&remediation_id);
                if let Ok(s) = TaskStore::open(&store_path_buf) {
                    settle_child_wait(&s, remediation_id);
                }
            }
        }
        if stop_if_needed().await {
            return;
        }
        // Collect final child statuses in a synchronous scope before the await-heavy aggregation.
        // TaskStore wraps rusqlite::Connection which must not be held across .await points.
        let children = {
            let store = match TaskStore::open(&store_path_buf) {
                Ok(s) => s,
                Err(_) => return,
            };
            let children = match store.get_children(root_task_id) {
                Ok(c) => c,
                Err(_) => return,
            };
            if children.is_empty() {
                return;
            }
            let all_done = children.iter().all(|t|
                matches!(t.status, TaskStatus::Completed | TaskStatus::Failed)
                    || operator_stopped_child(&t.status)
            );
            if !all_done {
                // Persist timeout truth while preserving a concurrent operator stop.
                let checks = collect_plan_deliverable_checks(&plan_spawn, &workspace_root);
                let missing: Vec<_> = checks.iter().filter(|(_, present)| !present)
                    .map(|(path, _)| path.clone()).collect();
                let completed = step_states.values().filter(|state| state.as_str() == "done").count();
                let french = matches!(crate::api::studio_verify_detect_user_language(&user_message), crate::api::StudioVerifyUserLanguage::French);
                let mut response = if french {
                    "Le délai d’exécution d’au moins un sous-agent a expiré.\n\n".to_string()
                } else {
                    "At least one sub-agent exceeded its execution deadline.\n\n".to_string()
                };
                response.push_str(&root_failure_message(true, completed, &missing, french));
                append_present_deliverables(&mut response, &checks, french);
                let partial = completed > 0 || checks.iter().any(|(_, present)| *present);
                let proposed = serde_json::json!({
                    "schema_version": 1,
                    "termination_reason": "timeout",
                    "result": if partial { "partial" } else { "failed" },
                    "response": response,
                    "reason": response.chars().take(2_000).collect::<String>(),
                    "acceptance_verified": false,
                    "verification": artifact_observations(&checks),
                    "subtasks": children.iter().map(|child| serde_json::json!({
                        "task_id": child.id, "status": child.status
                    })).collect::<Vec<_>>()
                });
                let (status,outcome) = match store.finalize_outcome(root_task_id, TaskStatus::Failed, proposed) {
                    Ok(value)=>value,Err(error)=>{tracing::error!(%root_task_id,%error,"Cannot persist orchestration timeout");let _=store.clear_lease(root_task_id);let _=lease_stop_tx.send(());return;}
                };
                let _=store.clear_lease(root_task_id);
                let _=lease_stop_tx.send(());
                emit_timeline_once_for_task(
                    &bus,
                    Some(store_path_buf.as_path()),
                    root_task_id,
                    "task_completed",
                    Some(serde_json::json!({ "status": status.as_str(), "outcome":outcome })),
                );
                clear_task_milestones(root_task_id, None);
                let _ = bus.send(
                    EventEnvelope::new(
                        match status {TaskStatus::Cancelled=>EventType::TaskCancelled,TaskStatus::Paused|TaskStatus::Interrupted|TaskStatus::WaitingUserInput=>EventType::TaskPaused,_=>EventType::TaskFailed},
                        Some(serde_json::json!({
                            "task_id": root_task_id.to_string(),
                            "status": status.as_str(),
                            "outcome": outcome,
                            "subtasks": steps_count,
                            "model_used": Option::<String>::None
                        })),
                    )
                    .with_correlation(root_task_id),
                );
                return;
            }
            children
            // store dropped here, before any .await
        };
        let contracts = ContractRegistry::load(spec_dir_buf.as_path());
        let mut parts: Vec<String> = Vec::new();
        {
            let g = progress.read().await;
            for child in &children {
                let content = g.get(&child.id).and_then(|q| q.back().map(|e| e.message.trim().to_string()));
                let content = match content {
                    Some(ref s) if !s.is_empty() && !GENERIC_MESSAGES.contains(&s.as_str()) => {
                        if let Some(violation) = contracts.check(&child.assigned_agent, s) {
                            let _ = bus.send(
                                EventEnvelope::new(
                                    EventType::ContractViolation,
                                    Some(serde_json::json!({
                                        "schema_version": 1,
                                        "agent_type": child.assigned_agent,
                                        "subtask_id": child.id.to_string(),
                                        "reason": violation,
                                    })),
                                )
                                .with_correlation(root_task_id),
                            );
                        }
                        let mut out = s.clone();
                        if let Some(contract) = parse_contract_from_response(s) {
                            if contract.status == Some(ContractStatus::Blocked) {
                                if let Some(ref b) = contract.blocked {
                                    let cause = b.cause.as_deref().unwrap_or("");
                                    let impact = b.impact.as_deref().unwrap_or("");
                                    let workaround = b.workaround_proposal.as_deref().unwrap_or("");
                                    if !cause.is_empty() || !impact.is_empty() {
                                        out.push_str("\n[Blocage: ");
                                        if !cause.is_empty() {
                                            out.push_str(cause);
                                        }
                                        if !impact.is_empty() {
                                            out.push_str(" | Impact: ");
                                            out.push_str(impact);
                                        }
                                        if !workaround.is_empty() {
                                            out.push_str(" | Contournement: ");
                                            out.push_str(workaround);
                                        }
                                        out.push(']');
                                    }
                                }
                            }
                        }
                        out
                    }
                    _ => {
                        if child.status == TaskStatus::Failed {
                            "(Subtask failed)".to_string()
                        } else {
                            "(No response)".to_string()
                        }
                    }
                };
                parts.push(format!("[Agent {}]\n{}", child.assigned_agent, content));
            }
        }
        let raw_responses = parts.join("\n\n");
        let failed_work = root_work_failed(&children, &step_states);
        let use_evidence_verdict = failed_work || !copy_bindings.is_empty();
        // Kept for later UI failure context building (raw_responses might be moved into synthesis closures).
        let mut synthesis_model_used: Option<String> = None;
        let aggregated = if use_evidence_verdict {
            raw_responses.clone()
        } else if raw_responses.is_empty() || raw_responses.trim() == "(No response)" {
            "No response from sub-agents.".to_string()
        } else {
            // Ask the conversation LLM to synthesize all sub-agent replies into one answer that directly addresses the user's question.
            // Use the agent's personality (tone, formal/informal, name) so the synthesis speaks as the agent.
            let profile = AgentProfile::load(&data_dir_buf);
            let synthesis_system_prompt = format!(
                "{}\n\nYou synthesize sub-agent replies into a single response for the user. Reply in your name, with the same tone and form of address (formal/informal as configured). Reply in the SAME LANGUAGE as the user's question (French → French, English → English). Do not produce a JSON block at the end of your response.\n\nFor readability: format your final answer in Markdown and avoid a single unbroken paragraph when the answer is long. If the response is long (>800 characters), use multiple short paragraphs plus at least 2 Markdown sections with headings (## ...) and bullet lists for any multi-item info.",
                personality::build_personality_prompt(&spec_dir_buf, &profile, Some("conversation")).trim_end()
            );
            let synthesis_prompt = format!(
                r#"The user's question is:

« {} »

Here are the replies from specialized agents:

{}

Produce a single structured, clear response that answers the question. Integrate useful elements from the replies above without listing or citing agents; rephrase in a natural and direct way.

Formatting rules (Markdown):
- Use short paragraphs and blank lines.
- If the answer is long, include at least 2 sections with headings (## ...) and use bullet lists or numbered steps for sequences.

Reply in the SAME LANGUAGE as the user's question above. Do not add any information not present in the agents' replies. If the replies do not allow answering, simply say you did not find the information."#,
                user_message.trim(),
                raw_responses
            );
            let req = CompletionRequest {
                require_tool: false,
                conversation: None,
                tools: None,
                prompt: synthesis_prompt,
                max_tokens: Some(4096),
                temperature: Some(0.3),
                preferred_task_type: Some("conversation".to_string()),
                system_prompt: Some(synthesis_system_prompt),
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
            match tokio::time::timeout(
                std::time::Duration::from_secs(120),
                llm_router.complete(&req),
            )
            .await
            {
                Ok(Ok(resp)) if !resp.text.trim().is_empty() => {
                    synthesis_model_used = Some(resp.model_used.clone());
                    let text = resp.text.trim().to_string();
                    // If synthesis is significantly shorter than raw sub-agent outputs, it tends to drop
                    // critical file/script details. Fall back to raw replies to preserve deliverables.
                    // Only use the relative-size check: an absolute minimum would incorrectly discard
                    // brief but complete syntheses for naturally short multi-step tasks.
                    const MAX_COMPRESSION_RATIO: usize = 4;
                    let suspiciously_short_relative =
                        raw_responses.len() > text.len().saturating_mul(MAX_COMPRESSION_RATIO);
                    if suspiciously_short_relative {
                        format!("Réponses des agents :\n\n{}", raw_responses)
                    } else {
                        text
                    }
                }
                _ => {
                    // Fallback: show joined responses if synthesis fails or times out
                    if parts.len() == 1 {
                        parts.into_iter().next().unwrap_or_else(|| raw_responses)
                    } else {
                        format!("Sub-agent replies:\n\n{}", raw_responses)
                    }
                }
            }
        };
        // Satisfaction check: only complete when response is satisfactory or agents clearly could not do the task.
        let mut final_aggregated = aggregated.clone();
        let satisfaction = if use_evidence_verdict { None } else {
            Some(check_satisfaction(&llm_router, &user_message, &aggregated).await)
        };
        const MAX_REFINEMENT_ATTEMPTS: u32 = 3;
        let attempt_ok = execution_mode_aggregator != Some(ExecutionMode::Orchestrated)
            || PipelineStore::open(&store_path_buf)
                .ok()
                .and_then(|p| p.get(root_task_id).ok().flatten())
                .map(|c| c.attempt_count < MAX_REFINEMENT_ATTEMPTS)
                .unwrap_or(true);
        if !guarded && satisfaction == Some(SatisfactionOutcome::NeedsRefinement) && attempt_ok && !child_was_stopped {
            if execution_mode_aggregator == Some(ExecutionMode::Orchestrated) {
                if let Ok(pipeline) = PipelineStore::open(&store_path_buf) {
                    let _ = pipeline.increment_attempt(root_task_id);
                }
            }
            // One refinement round: ask a single conversation agent to produce a complete answer or clearly state what is missing.
            let refinement_prompt = format!(
                r#"Initial user request: « {} »

Current sub-agent replies (incomplete or insufficient):

{}

You must either: (1) produce a complete, direct response to the user's request based on the above, or (2) clearly state that you cannot perform the task and explain why (missing information, tool unavailable, etc.). Do not just promise to do something — either respond or clearly say you cannot.

Formatting rules (Markdown):
- Use short paragraphs and blank lines.
- If the answer is long, include Markdown headings (## ...) and bullet lists / numbered steps.
- Avoid a single unbroken paragraph for long answers."#,
                user_message.trim(),
                aggregated.trim()
            );
            let refinement_child_id = Uuid::new_v4();
            let refinement_task = Task {
                id: refinement_child_id,
                parent_task_id: Some(root_task_id),
                status: TaskStatus::Pending,
                assigned_agent: "conversation".to_string(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
                initial_message: Some(
                    refinement_prompt
                        .chars()
                        .take(500)
                        .chain(std::iter::once('…'))
                        .collect::<String>(),
                ),
                studio_project_id: root_studio_project_id.clone(),
            };
            // Open store in a short scope so it is dropped before the awaits below.
            let refinement_inserted = {
                TaskStore::open(&store_path_buf)
                    .and_then(|s| s.insert_child_if_parent_running(&refinement_task))
                    .unwrap_or(false)
            };
            if refinement_inserted {
                let notify_refinement = Arc::new(tokio::sync::Notify::new());
                task_completion.write().await.insert(refinement_child_id, notify_refinement.clone());
                if stop_if_needed().await {
                    return;
                }
                let _ = conversation_tx_aggregator
                    .send(OrchestratorTask {
                        task_id: refinement_child_id,
                        message: refinement_prompt,
                        session_id: session_id_aggregator.clone(),
                        image_data_urls: None,
                        execution_mode: None,
                        preferred_task_type: None,
                        incognito,
                        omissions: omissions.clone(),
                    })
                    .await;
                let refinement_wait = wait_for_child(
                    &notify_refinement, &human_input, &store_path_buf, root_task_id, refinement_child_id, per_child_timeout,
                ).await;
                if stop_if_needed().await {
                    return;
                }
                task_completion.write().await.remove(&refinement_child_id);
                if refinement_wait == ChildWait::Finished {
                    let refinement_content = {
                        let g = progress.read().await;
                        g.get(&refinement_child_id)
                            .and_then(|q| q.back().map(|e| e.message.trim().to_string()))
                            .filter(|s| !s.is_empty() && !GENERIC_MESSAGES.contains(&s.as_str()))
                    };
                    if let Some(content) = refinement_content {
                        final_aggregated = content;
                    }
                }
                if let Ok(s) = TaskStore::open(&store_path_buf) {
                    settle_child_wait(&s, refinement_child_id);
                }
            }
        }
        if stop_if_needed().await {
            return;
        }
        emit_orchestration_state(&bus, root_task_id, OrchestrationState::Evaluating, None);
        // Auto QA gate: prevent publishing clearly incomplete output.
        let qa_pass = use_evidence_verdict || qa_gate_passed(&final_aggregated);
        llm_router.metrics().record_qa_gate_result(qa_pass);

        // Critical cross-model review (best-effort): run a second evaluator pass and append verdict.
        if !use_evidence_verdict && critical_review_enabled(&user_message) {
            let review_prompt = format!(
                "You are an external reviewer. Check if the answer fully satisfies the request. Reply with:\nPASS|<short reason>\nor\nFAIL|<short reason>\n\nREQUEST:\n{}\n\nANSWER:\n{}",
                crate::llm_prompt_cap::truncate_utf8_bytes(
                    user_message.trim(),
                    crate::llm_prompt_cap::SYSTEM_PROMPT_FIELD_MAX_BYTES,
                ),
                crate::llm_prompt_cap::truncate_utf8_bytes(
                    final_aggregated.trim(),
                    crate::llm_prompt_cap::SYSTEM_PROMPT_FIELD_MAX_BYTES,
                )
            );
            let review_req = CompletionRequest {
                require_tool: false,
                conversation: None,
                tools: None,
                prompt: review_prompt,
                max_tokens: Some(256),
                temperature: Some(0.0),
                preferred_task_type: Some("system".to_string()),
                system_prompt: Some("You are strict and skeptical. Prefer FAIL when uncertain.".to_string()),
                image_data_urls: None,
                top_p: None,
                top_k: None,
                frequency_penalty: None,
                presence_penalty: None,
                repeat_penalty: None,
                num_ctx: None,
                num_gpu: None,
                thinking_level: Some("off".to_string()),
            };
            if let Ok(Ok(review_resp)) = tokio::time::timeout(
                std::time::Duration::from_secs(30),
                llm_router.complete(&review_req),
            )
            .await
            {
                let verdict = review_resp.text.trim();
                let pass = verdict.starts_with("PASS|");
                llm_router.metrics().record_qa_gate_result(pass);
                final_aggregated.push_str("\n\n---\nCross-review: ");
                final_aggregated.push_str(verdict);
            }
        }
        let synthesis = user_facing_message(&final_aggregated);
        let copies = plan_spawn.steps.iter().filter(|step| copy_bindings.contains_key(&step.step_id))
            .flat_map(|step| step.deliverables.iter().flatten().map(move |path| (path, &step.step_id)))
            .collect::<std::collections::BTreeMap<_, _>>();
        let missing_deliverables = collect_plan_deliverable_checks(&plan_spawn, &workspace_root)
            .into_iter().filter_map(|(path, present)| (!present && !copies.contains_key(&path)).then_some(path)).collect::<Vec<_>>();
        let incomplete_copy = copies.values().any(|id| step_states.get(*id).is_none_or(|status| status != "done"));
        let any_failed = root_work_failed(&children, &step_states);
        let proposed = compute_root_status(any_failed, incomplete_copy || !missing_deliverables.is_empty(),
            if !copies.is_empty() { "Copie vérifiée." } else if qa_pass { synthesis.trim() } else { "" });
        let reason = if incomplete_copy || !missing_deliverables.is_empty() { "missing_deliverables" }
            else if any_failed { "subtask_failed" }
            else if proposed == TaskStatus::Failed { "model_empty" } else { "success" };
        let observed = plan_spawn.steps.iter().flat_map(|step| step.deliverables.iter().flatten())
            .filter(|path| !path.trim().is_empty())
            .collect::<std::collections::BTreeSet<_>>();
        let mut verification = observed.into_iter().map(|path| {
            let (kind, passed) = if let Some(id) = copies.get(path) {
                ("deliverable_copy", step_states.get(*id).is_some_and(|status| status == "done"))
            } else {
                ("deliverable_presence", workspace_deliverable_satisfied(&workspace_root, path))
            };
            serde_json::json!({"kind":kind, "path":path, "status":if passed {"passed"} else {"failed"}})
        }).collect::<Vec<_>>();
        if let Ok(store) = TaskStore::open(&store_path_buf) {
            for child in &children {
                if let Ok(Some(outcome)) = store.get_outcome(child.id) {
                    if let Some(checks) = outcome["verification"].as_array() {
                        verification.extend(checks.iter().map(|check| serde_json::json!({
                            "kind": "subtask_verification", "task_id": child.id, "check": check,
                        })));
                    }
                }
            }
        }
        verification.extend(acceptance_checks);
        let display_message = orchestration_verdict(&proposed, &synthesis, &step_states, &verification);
        let partial = if copies.is_empty() {
            children.iter().any(|child| child.status == TaskStatus::Completed)
        } else {
            verification.iter().any(|check| matches!(check["kind"].as_str(), Some("deliverable_presence" | "deliverable_copy"))
                && check["status"] == "passed")
        };
        let proposed_outcome = serde_json::json!({
            "schema_version":1, "termination_reason":reason,
            "result":if proposed == TaskStatus::Completed {"succeeded"} else if partial {"partial"} else {"failed"},
            "acceptance_verified":false,
            "response":display_message,
            "reason":if proposed == TaskStatus::Failed {Some(display_message.chars().take(2000).collect::<String>())} else {None},
            "verification":verification,
            "subtasks":children.iter().map(|t| serde_json::json!({"task_id":t.id,"status":t.status})).collect::<Vec<_>>()
        });
        let (root_status, outcome) = match TaskStore::open(&store_path_buf)
            .and_then(|s| s.finalize_outcome(root_task_id, proposed, proposed_outcome)) {
            Ok(result) => result,
            Err(error) => {
                tracing::error!(%root_task_id, %error, "Cannot persist orchestration outcome");
                let _ = lease_stop_tx.send(());
                return;
            }
        };
        let reconciled;
        let display_message = if root_status == TaskStatus::Completed || root_status == TaskStatus::Failed {
            outcome["response"].as_str().or_else(||outcome["reason"].as_str()).unwrap_or("Tâche incomplète.")
        } else {
            reconciled = format!("État de la tâche · {}", root_status.as_str());
            &reconciled
        };
        let _ = bus.send(EventEnvelope::new(EventType::ProgressUpdate, Some(serde_json::json!({
            "task_id":root_task_id, "progress_pct":100, "message":display_message
        }))).with_correlation(root_task_id));
        let status_str = root_status.as_str();
        let event_type = match root_status {
            TaskStatus::Completed => EventType::TaskCompleted,
            TaskStatus::Cancelled => EventType::TaskCancelled,
            TaskStatus::Paused | TaskStatus::Interrupted | TaskStatus::WaitingUserInput => EventType::TaskPaused,
            _ => EventType::TaskFailed,
        };
        emit_timeline_once_for_task(
            &bus,
            Some(store_path_buf.as_path()),
            root_task_id,
            "task_completed",
            Some(serde_json::json!({ "status": status_str, "outcome": outcome })),
        );
        clear_task_milestones(root_task_id, None);
        if root_status == TaskStatus::Completed && execution_mode_aggregator == Some(ExecutionMode::Orchestrated) {
            if let Ok(pipeline) = PipelineStore::open(&store_path_buf) {
                let _ = pipeline.set_state(root_task_id, PipelineState::Livraison, Some(display_message));
            }
        }
        if let Ok(s) = TaskStore::open(&store_path_buf) {
            let _ = s.clear_lease(root_task_id);
        }
        let _ = lease_stop_tx.send(());
        emit_orchestration_state(
            &bus,
            root_task_id,
            match root_status {
                TaskStatus::Completed => OrchestrationState::Completed,
                TaskStatus::Paused => OrchestrationState::Paused,
                TaskStatus::Cancelled => OrchestrationState::Cancelled,
                TaskStatus::Interrupted => OrchestrationState::Interrupted,
                TaskStatus::WaitingUserInput => OrchestrationState::WaitingUserInput,
                _ => OrchestrationState::Failed,
            },
            Some(serde_json::json!({
                "status": root_status.as_str(),
                "qa_gate_failed": !qa_pass,
            })),
        );
        let summary_preview: String = outcome.get("response")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .chars().take(300).collect();
        let sid_merge = session_id_aggregator.clone();
        let plan_id_merge = root_plan_id.clone();
        if let Ok(st) = session_state::merge(&data_dir_buf, &sid_merge, |s| {
            s.last_plan_id = Some(plan_id_merge);
            let g = user_message.trim().chars().take(200).collect::<String>();
            if !g.is_empty() && s.goals.len() < 30 {
                s.goals.push(g);
            }
        }) {
            let _ = bus.send(
                EventEnvelope::new(
                    EventType::SessionStateSnapshot,
                    Some(serde_json::json!({
                        "schema_version": 1,
                        "session_id": sid_merge,
                        "state": st,
                    })),
                )
                .with_correlation(root_task_id),
            );
        }
        learn_from_task_outcome_async(
            long_term_client.clone(),
            root_task_id,
            message.clone(),
            status_str.to_string(),
            summary_preview,
            Some(session_id.clone()),
            None,
        )
        .await;
        // Persist user-visible exchange for session reload (sub-agent turns skip short_term in run_message_via_llm).
        append_root_exchange(short_term_aggregator.as_deref(), &session_id_aggregator, &user_message, &outcome).await;
        let _ = bus.send(
            EventEnvelope::new(
                event_type,
                Some(serde_json::json!({
                    "task_id": root_task_id.to_string(),
                    "status": status_str,
                    "subtasks": steps_count,
                    "model_used": synthesis_model_used,
                    "outcome": outcome
                })),
            )
            .with_correlation(root_task_id),
        );
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn verification_binds_both_explicit_copies_to_the_user_paths() {
        let workspace = tempfile::tempdir().unwrap();
        let mut plan = super::ExecutionPlan::from_legacy(&[]);
        let message = r#"Délègue en deux étapes. Premier sous-agent : copie à l’identique "workspace:/source.txt" vers "workspace:/copy.txt" et vérifie. Second sous-agent : copie "workspace:/absent.txt" vers "workspace:/second.txt"."#;
        let (copies, _) = super::bind_requested_copies(message, workspace.path(), &mut plan);
        assert_eq!(copies.len(), 2);
        assert_eq!(plan.execution_waves().unwrap(), vec![vec![0], vec![1]]);
        assert!(copies[&plan.steps[0].step_id].contains("source.txt"));
        assert!(copies[&plan.steps[1].step_id].contains("absent.txt"));
        assert_eq!(plan.steps[0].deliverables.as_deref().unwrap(), ["workspace:/copy.txt"]);
        assert!(super::bind_requested_copies(
            r#"Ne copie pas "workspace:/source.txt" vers "workspace:/copy.txt"."#,
            workspace.path(), &mut plan,
        ).0.is_empty());
    }

    #[test]
    fn delegated_exact_copy_keeps_its_literal_read_prerequisite() {
        let workspace = tempfile::tempdir().unwrap();
        let mut plan = super::ExecutionPlan::from_legacy(&[
            ("documentalist".into(), "Lire workspace:/source.txt".into()),
            ("code".into(), "Écrire workspace:/copy.txt à partir de la lecture".into()),
            ("documentalist".into(), "Read back workspace:/copy.txt and compare".into()),
        ]);
        plan.steps[2].depends_on.push("s1".into());
        let target = workspace.path().join("copy.txt");
        let message = format!(r#"Délègue la lecture de "workspace:/source.txt" à un premier sous-agent, puis délègue à un second la copie exacte dans "{}" et sa relecture."#, target.display());
        let (copies, reads) = super::bind_requested_copies(&message, workspace.path(), &mut plan);
        assert_eq!(copies.len(), 1);
        assert_eq!(reads.len(), 2);
        assert!(reads[&plan.steps[0].step_id].contains("source.txt"));
        assert!(reads[&plan.steps[2].step_id].contains("copy.txt"));
        assert_eq!(plan.execution_waves().unwrap(), vec![vec![0], vec![1], vec![2]]);
    }

    use super::{apply_decomposition_override, build_deterministic_project_fallback_plan, child_output_needs_retry, child_retry_timeout, compute_root_status, extract_workspace_paths_from_message, is_project_like_request, Subtask};
    use super::super::execution_plan::{ExecutionPlan, PlanStep};
    use akasha_store::TaskStatus;
    use uuid::Uuid;

    #[tokio::test]
    async fn early_verdict_keeps_only_the_final_exchange_in_its_session() {
        let history = super::ShortTermStore::new(8, 0.8);
        let result = serde_json::json!({"response":"Verified stop"});
        super::append_root_exchange(Some(&history), "alpha", "Check", &result).await;
        super::append_root_exchange(None, "alpha", "Incognito", &result).await;
        let turns = history.get_turns("alpha").await;
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].content, "Check");
        assert_eq!(turns[1].content, "Verified stop");
        assert!(history.get_turns("beta").await.is_empty());
    }

    #[test]
    fn rejected_step_replaces_an_optimistic_child_outcome() {
        let (_temp, path, _, child) = wait_fixture();
        let store = super::TaskStore::open(&path).unwrap();
        store.finalize_outcome(child.id, super::TaskStatus::Completed, serde_json::json!({
            "result":"succeeded","acceptance_verified":true,"response":"OK"
        })).unwrap();
        let check = serde_json::json!({"kind":"intermediate_acceptance","status":"failed"});
        super::reject_intermediate_result(&store, child.id, "wrong total", &check).unwrap();
        let outcome = store.get_outcome(child.id).unwrap().unwrap();
        assert_eq!(store.get(child.id).unwrap().unwrap().status, super::TaskStatus::Failed);
        assert_eq!(outcome["status"], "failed");
        assert_eq!(outcome["result"], "failed");
        assert_eq!(outcome["acceptance_verified"], false);
        assert_eq!(outcome["response"], "wrong total");
        assert_eq!(outcome["verification"][0], check);
    }

    fn wait_fixture() -> (tempfile::TempDir, std::path::PathBuf, Uuid, akasha_store::Task) {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("tasks.db");
        let store = akasha_store::TaskStore::open(&db_path).unwrap();
        let root = Uuid::new_v4();
        let now = chrono::Utc::now();
        let parent = akasha_store::Task {
            id: root,
            parent_task_id: None,
            status: TaskStatus::Running,
            assigned_agent: "orchestrator".into(),
            created_at: now,
            updated_at: now,
            initial_message: None,
            studio_project_id: None,
        };
        store.insert(&parent).unwrap();
        let child = akasha_store::Task {
            id: Uuid::new_v4(),
            parent_task_id: Some(root),
            assigned_agent: "conversation".into(),
            ..parent
        };
        assert!(store.insert_child_if_parent_running(&child).unwrap());
        (temp, db_path, root, child)
    }

    #[tokio::test]
    async fn live_child_question_outlasts_work_budget_and_completion_still_wakes_parent() {
        use std::time::Duration;
        let (_temp, db_path, root, child) = wait_fixture();
        let child = child.id;
        let waiting = crate::api::new_human_input_store();
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        waiting.write().await.insert(child, crate::api::PendingHumanInput {
            round_limit_expires_at: None,
            request_id: Some("continue".into()),
            question: "Continue?".into(),
            context: String::new(),
            choices: None,
            response_tx,
        });
        let notify = tokio::sync::Notify::new();
        let mut waiting_for_child = std::pin::pin!(super::wait_for_child(
            &notify, &waiting, &db_path, root, child, Duration::from_millis(20),
        ));
        assert!(tokio::time::timeout(Duration::from_millis(300), &mut waiting_for_child).await.is_err());
        waiting.write().await.remove(&child).unwrap().response_tx.send("Continue".into()).unwrap();
        assert_eq!(response_rx.await.unwrap(), "Continue");
        notify.notify_one();
        assert_eq!(waiting_for_child.await, super::ChildWait::Finished);
    }

    #[tokio::test]
    async fn abandoned_child_question_does_not_suspend_timeout() {
        use std::time::Duration;
        let (_temp, db_path, root, child) = wait_fixture();
        let child = child.id;
        let waiting = crate::api::new_human_input_store();
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        drop(response_rx);
        waiting.write().await.insert(child, crate::api::PendingHumanInput {
            round_limit_expires_at: None,
            request_id: None,
            question: "Expired".into(),
            context: String::new(),
            choices: None,
            response_tx,
        });
        let notify = tokio::sync::Notify::new();
        let result = tokio::time::timeout(Duration::from_secs(2), super::wait_for_child(
            &notify, &waiting, &db_path, root, child, Duration::from_millis(20),
        )).await.unwrap();
        assert_eq!(result, super::ChildWait::TimedOut);
    }

    #[tokio::test]
    async fn cancelled_root_stops_live_wait_and_rejects_new_child_registration() {
        use std::{sync::Arc, time::Duration};

        let (_temp, db_path, root, child) = wait_fixture();
        let waiting = crate::api::new_human_input_store();
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        waiting.write().await.insert(child.id, crate::api::PendingHumanInput {
            round_limit_expires_at: None,
            request_id: None,
            question: "Parent is about to be cancelled".into(),
            context: String::new(),
            choices: None,
            response_tx,
        });
        let bus = std::sync::Arc::new(tokio::sync::broadcast::channel(16).0);
        let registry: crate::api::TaskCompletionRegistry = Default::default();
        let notify = Arc::new(tokio::sync::Notify::new());
        registry.write().await.insert(child.id, notify.clone());
        let mut waiting_for_child = std::pin::pin!(super::wait_for_child(
            &notify, &waiting, &db_path, root, child.id, Duration::from_secs(60),
        ));
        assert!(tokio::time::timeout(Duration::from_millis(30), &mut waiting_for_child).await.is_err());
        {
            let store = akasha_store::TaskStore::open(&db_path).unwrap();
            assert!(store.transition_if(root, &[TaskStatus::Running], TaskStatus::Cancelled).unwrap());
            let next_child = akasha_store::Task { id: Uuid::new_v4(), ..child.clone() };
            assert!(!store.insert_child_if_parent_running(&next_child).unwrap());
        }
        let result = tokio::time::timeout(Duration::from_secs(2), waiting_for_child).await.unwrap();
        assert_eq!(result, super::ChildWait::RootStopped);
        assert!(super::stop_orchestration_if_needed(&db_path, root, &waiting, &registry, &bus).await);
        assert!(registry.read().await.is_empty());
        assert!(response_rx.await.is_err());
        let store = akasha_store::TaskStore::open(&db_path).unwrap();
        assert_eq!(store.get(child.id).unwrap().unwrap().status, TaskStatus::Cancelled);
        assert_eq!(store.get_children(root).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn cancelling_one_child_leaves_its_sibling_and_parent_running() {
        use std::time::Duration;

        let (_temp, db_path, root, child) = wait_fixture();
        let sibling = akasha_store::Task { id: Uuid::new_v4(), ..child.clone() };
        {
            let store = akasha_store::TaskStore::open(&db_path).unwrap();
            assert!(store.insert_child_if_parent_running(&sibling).unwrap());
            assert!(store.transition_if(child.id, &[TaskStatus::Running], TaskStatus::Cancelled).unwrap());
        }
        let waiting = crate::api::new_human_input_store();
        let notify = tokio::sync::Notify::new();
        let result = tokio::time::timeout(Duration::from_secs(2), super::wait_for_child(
            &notify, &waiting, &db_path, root, child.id, Duration::from_secs(60),
        )).await.unwrap();
        assert_eq!(result, super::ChildWait::ChildStopped);
        let bus = std::sync::Arc::new(tokio::sync::broadcast::channel(16).0);
        let registry: crate::api::TaskCompletionRegistry = Default::default();
        assert!(!super::stop_orchestration_if_needed(&db_path, root, &waiting, &registry, &bus).await);
        let store = akasha_store::TaskStore::open(&db_path).unwrap();
        assert_eq!(store.get(sibling.id).unwrap().unwrap().status, TaskStatus::Running);
        assert_eq!(store.get(root).unwrap().unwrap().status, TaskStatus::Running);
    }

    fn step(agent: &str, msg: &str) -> Subtask {
        (agent.to_string(), msg.to_string())
    }

    #[test]
    fn final_checks_keep_valid_partial_artifacts_and_reject_invalid_ones() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(workspace.path().join("report.txt"), "valid report").unwrap();
        std::fs::write(workspace.path().join("detail.json"), "not JSON").unwrap();
        std::fs::write(workspace.path().join("fake.pdf"), "Text stub").unwrap();
        std::fs::write(workspace.path().join("fake.pptx"), "Text stub").unwrap();
        std::fs::write(workspace.path().join("stub.json"),
            r#"{"_akasha_auto_deliverable":true,"note":"Placeholder JSON"}"#).unwrap();
        for path in ["fake.pdf", "fake.pptx", "stub.json"] {
            assert!(!super::workspace_deliverable_satisfied(workspace.path(), path), "{path}");
        }
        let mut plan = build_deterministic_project_fallback_plan("Build a project");
        for step in &mut plan.steps {
            step.deliverables = None;
        }
        plan.steps[0].deliverables = Some(vec![
            "workspace:/report.txt".into(),
            "workspace:/detail.json".into(),
            "workspace:/missing.txt".into(),
            "workspace:/../outside.txt".into(),
        ]);
        assert_eq!(super::collect_plan_deliverable_checks(&plan, workspace.path()), [
            ("workspace:/report.txt".into(), true),
            ("workspace:/detail.json".into(), false),
            ("workspace:/missing.txt".into(), false),
            ("workspace:/../outside.txt".into(), false),
        ]);
        let checks = super::collect_plan_deliverable_checks(&plan, workspace.path());
        assert_eq!(super::artifact_observations(&checks)[0]["status"], "present");
        assert_eq!(super::artifact_observations(&checks)[1]["status"], "missing_or_invalid");
        let mut response = String::new();
        super::append_present_deliverables(&mut response, &checks, false);
        assert!(response.contains("report.txt"));
        assert!(!response.contains("detail.json"));
        assert_eq!(super::collect_missing_safe_deliverables(&plan, workspace.path()),
            ["workspace:/detail.json", "workspace:/missing.txt"]);
        assert_eq!(std::fs::read_to_string(workspace.path().join("detail.json")).unwrap(), "not JSON");
        assert!(!workspace.path().join("missing.txt").exists());
    }

    #[test]
    fn failed_root_reports_verified_progress_and_missing_output() {
        let response = super::root_failure_message(true, 1, &["report.txt".into()], false);
        assert!(response.starts_with("The task did not succeed."));
        assert!(response.contains("Completed steps: 1."));
        assert!(response.contains("Missing or invalid required deliverables:\n- report.txt"));
    }

    #[test]
    fn override_single_code_step_tool_only_to_conversation() {
        let steps = vec![step("code", "Prends une photo")];
        let out = apply_decomposition_override("Prends une photo", steps);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, "conversation");
        assert_eq!(out[0].1, "Prends une photo");
    }

    #[test]
    fn override_keeps_code_step_when_explicit_code_request() {
        let steps = vec![step("code", "Écris un script Python")];
        let out = apply_decomposition_override("Écris un script Python", steps);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, "code");
        assert_eq!(out[0].1, "Écris un script Python");
    }

    #[test]
    fn override_leaves_multiple_steps_unchanged() {
        let steps = vec![step("code", "foo"), step("search", "bar")];
        let out = apply_decomposition_override("do both", steps);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].0, "code");
        assert_eq!(out[1].0, "search");
    }

    #[test]
    fn override_leaves_single_search_step_unchanged() {
        let steps = vec![step("search", "Quelle météo ?")];
        let out = apply_decomposition_override("Quelle météo ?", steps);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, "search");
    }

    #[test]
    fn override_does_not_collapse_project_like_single_code() {
        let steps = vec![step("code", "Prends une photo et crée tout le projet complet")];
        let out = apply_decomposition_override(
            "Dans ce projet, crée plusieurs livrables, un notebook et une API sécurisée dans workspace:/certification_ai/exo/",
            steps,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, "code");
    }

    #[test]
    fn project_like_detection_for_long_delivery_request() {
        assert!(is_project_like_request(
            "Construis un notebook .ipynb, des scripts, une API, du monitoring et place les livrables dans workspace:/certification_ai/exo/"
        ));
    }

    #[test]
    fn long_but_keyword_free_message_is_not_project_like() {
        // A 600+ char message that contains no project keywords must NOT be treated as
        // project-like; doing so would send a simple "summarise this document" request
        // through the multi-step analyst/backend/qa pipeline instead of answering directly.
        let long_summary_request = format!(
            "Please summarise the following article for me: {}",
            "This is filler text without any project keywords. ".repeat(15)
        );
        assert!(
            long_summary_request.chars().count() >= 600,
            "test message must be at least 600 chars"
        );
        assert!(!is_project_like_request(&long_summary_request));
    }

    #[test]
    fn long_message_with_one_keyword_is_project_like() {
        // A 600+ char message that mentions at least one project keyword (e.g. "monitoring")
        // should still be treated as project-like.
        let long_with_keyword = format!(
            "We need monitoring for our system. {}",
            "Additional context and detailed requirements follow here. ".repeat(12)
        );
        assert!(
            long_with_keyword.chars().count() >= 600,
            "test message must be at least 600 chars"
        );
        assert!(is_project_like_request(&long_with_keyword));
    }

    #[test]
    fn short_message_with_three_keywords_is_project_like() {
        // 3+ keyword hits are sufficient regardless of length.
        assert!(is_project_like_request(
            "Crée un notebook avec monitoring et livrables dans workspace:/"
        ));
    }

    #[test]
    fn workspace_report_request_is_project_like() {
        assert!(is_project_like_request(
            "fais moi une étude détaillée des différences entre Akasha et openClaw puis écris le rapport markdown dans workspace:/analyze/comparaison/rapport.md"
        ));
    }

    #[test]
    fn child_output_retry_detection_flags_meta_progress() {
        assert!(child_output_needs_retry(
            "Based on the instructions provided, I am ready to assist with this Phase 2 task."
        ));
        assert!(child_output_needs_retry("Still working — using a fallback path if needed…"));
        assert!(!child_output_needs_retry(
            "Voici les différences principales entre Akasha et openClaw, avec les livrables créés."
        ));
    }

    #[test]
    fn completed_children_cannot_hide_blocked_or_unexecuted_plan_steps() {
        use super::*;
        let now=Utc::now();
        let children=vec![Task{id:Uuid::new_v4(),parent_task_id:None,status:TaskStatus::Completed,assigned_agent:"conversation".into(),created_at:now,updated_at:now,initial_message:None,studio_project_id:None}];
        for state in ["blocked","pending","running","failed"] {
            let steps=std::collections::HashMap::from([("prerequisite".into(),"done".into()),("dependent".into(),state.into())]);
            assert_eq!(compute_root_status(root_work_failed(&children,&steps),false,"Résumé lisible"),TaskStatus::Failed,"{state}");
        }
        let completed=std::collections::HashMap::from([("prerequisite".into(),"done".into()),("dependent".into(),"done".into())]);
        assert_eq!(compute_root_status(root_work_failed(&children,&completed),false,"Résultat vérifié"),TaskStatus::Completed);
    }

    #[test]
    fn child_retry_timeout_has_reasonable_default() {
        assert_eq!(child_retry_timeout(), std::time::Duration::from_millis(90_000));
    }

    #[test]
    fn root_status_fails_when_deliverables_missing_even_with_message() {
        let status = compute_root_status(false, true, "Voici une synthèse partielle.");
        assert_eq!(status, TaskStatus::Failed);
    }

    #[test]
    fn deterministic_project_fallback_has_multiple_specialist_steps() {
        let p = build_deterministic_project_fallback_plan("request");
        assert!(p.steps.len() >= 5);
        assert_eq!(p.steps.first().map(|s| s.agent_type.as_str()), Some("analyst"));
        assert_eq!(p.steps.last().map(|s| s.agent_type.as_str()), Some("conversation"));
    }

    /// When apply_decomposition_override reroutes a `code` step to `conversation`, the
    /// original PlanStep metadata (depends_on, acceptance_criteria, deliverables) must be
    /// preserved by patching agent_type in-place rather than rebuilding via from_legacy.
    #[test]
    fn override_preserves_plan_step_metadata_on_code_to_conversation() {
        let mut plan = ExecutionPlan {
            plan_id: Uuid::nil(),
            steps: vec![PlanStep {
                step_id: "s0".into(),
                agent_type: "code".into(),
                intent: "Prends une photo".into(),
                depends_on: vec!["prev_step".into()],
                parallel_group: None,
                acceptance_criteria: Some("Photo saved at workspace:/out.jpg".into()),
                deliverables: Some(vec!["workspace:/out.jpg".into()]),
            }],
        };

        let steps_before = plan.to_subtasks();
        let steps_after =
            apply_decomposition_override("Prends une photo", steps_before.clone());

        // Override must have fired (code → conversation).
        assert_ne!(steps_after, steps_before);
        assert_eq!(steps_after[0].0, "conversation");

        // Apply the in-place patch (mirrors orchestrator.rs fix).
        assert_eq!(steps_after.len(), plan.steps.len());
        for (plan_step, (new_agent, new_intent)) in
            plan.steps.iter_mut().zip(steps_after.iter())
        {
            plan_step.agent_type = new_agent.clone();
            plan_step.intent = new_intent.clone();
        }

        // Agent type updated.
        assert_eq!(plan.steps[0].agent_type, "conversation");
        // Deliverables preserved (not discarded as from_legacy would have done).
        assert_eq!(
            plan.steps[0].deliverables.as_deref().map(|d| d.iter().map(String::as_str).collect::<Vec<_>>()),
            Some(vec!["workspace:/out.jpg"])
        );
        // Acceptance criteria preserved.
        assert_eq!(
            plan.steps[0].acceptance_criteria.as_deref(),
            Some("Photo saved at workspace:/out.jpg")
        );
        // depends_on preserved.
        assert_eq!(plan.steps[0].depends_on, vec!["prev_step"]);
    }

    #[test]
    fn extract_workspace_paths_finds_paths_in_message() {
        let paths = extract_workspace_paths_from_message(
            "Crée un notebook dans workspace:/proj/notebook.ipynb et une API dans workspace:/proj/api/",
        );
        assert_eq!(paths, vec!["workspace:/proj/notebook.ipynb", "workspace:/proj/api/"]);
    }

    #[test]
    fn extract_workspace_paths_strips_trailing_punctuation() {
        let paths = extract_workspace_paths_from_message("Place files in workspace:/out/, workspace:/data.csv.");
        assert_eq!(paths, vec!["workspace:/out/", "workspace:/data.csv"]);
    }

    #[test]
    fn extract_workspace_paths_deduplicates() {
        let paths = extract_workspace_paths_from_message(
            "workspace:/proj/file.py and workspace:/proj/file.py again",
        );
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0], "workspace:/proj/file.py");
    }

    #[test]
    fn extract_workspace_paths_empty_when_no_paths() {
        let paths = extract_workspace_paths_from_message("Just a plain request with no workspace paths");
        assert!(paths.is_empty());
    }

    #[test]
    fn deterministic_fallback_backend_step_has_deliverables_when_workspace_paths_present() {
        let p = build_deterministic_project_fallback_plan(
            "Construis un notebook dans workspace:/proj/notebook.ipynb et une API dans workspace:/proj/api/",
        );
        let backend = p.steps.iter().find(|s| s.agent_type == "backend").expect("backend step missing");
        let deliverables = backend.deliverables.as_ref().expect("backend deliverables must be Some");
        assert!(deliverables.contains(&"workspace:/proj/notebook.ipynb".to_string()));
        assert!(deliverables.contains(&"workspace:/proj/api/".to_string()));
    }

    #[test]
    fn deterministic_fallback_qa_step_has_deliverables_when_workspace_paths_present() {
        let p = build_deterministic_project_fallback_plan(
            "Crée un script dans workspace:/scripts/run.py",
        );
        let qa = p.steps.iter().find(|s| s.agent_type == "qa").expect("qa step missing");
        let deliverables = qa.deliverables.as_ref().expect("qa deliverables must be Some");
        assert!(deliverables.contains(&"workspace:/scripts/run.py".to_string()));
    }

    #[test]
    fn deterministic_fallback_no_deliverables_when_no_workspace_paths() {
        let p = build_deterministic_project_fallback_plan("Build a monitoring API with several deliverables");
        let backend = p.steps.iter().find(|s| s.agent_type == "backend").expect("backend step missing");
        // Without explicit workspace:/ paths, deliverables stay None — no false disk checks.
        assert!(backend.deliverables.is_none());
    }

    #[test]
    fn deterministic_fallback_report_request_uses_research_and_writer_agents() {
        let p = build_deterministic_project_fallback_plan(
            "fais moi une étude détaillée des différences entre Akasha et openClaw puis écris le rapport markdown dans workspace:/analyze/comparatif.md",
        );
        assert_eq!(p.steps[1].agent_type, "research");
        assert_eq!(p.steps[2].agent_type, "technical_writer");
        assert!(p.steps[2]
            .deliverables
            .as_ref()
            .is_some_and(|d| d.contains(&"workspace:/analyze/comparatif.md".to_string())));
    }

    #[test]
    fn deterministic_fallback_code_project_request_keeps_backend_agent() {
        let p = build_deterministic_project_fallback_plan(
            "Construis une API sécurisée et un notebook dans workspace:/proj/api/ et workspace:/proj/notebook.ipynb",
        );
        assert_eq!(p.steps[1].agent_type, "documentalist");
        assert_eq!(p.steps[2].agent_type, "backend");
    }

    // ── deliverable_workspace_rel ──────────────────────────────────────────────────────────────

    #[test]
    fn deliverable_workspace_rel_strips_workspace_slash_prefix() {
        use super::deliverable_workspace_rel;
        assert_eq!(deliverable_workspace_rel("workspace:/proj/report.md"), "proj/report.md");
        assert_eq!(deliverable_workspace_rel("workspace:proj/report.md"), "proj/report.md");
        assert_eq!(deliverable_workspace_rel("workspace:/report.md"), "report.md");
    }

    #[test]
    fn deliverable_workspace_rel_preserves_absolute_paths() {
        use super::deliverable_workspace_rel;
        // Absolute paths must NOT have their leading `/` stripped.
        assert_eq!(deliverable_workspace_rel("/tmp/report.md"), "/tmp/report.md");
        assert_eq!(deliverable_workspace_rel("/home/user/out.txt"), "/home/user/out.txt");
    }

    #[test]
    fn deliverable_workspace_rel_preserves_relative_paths() {
        use super::deliverable_workspace_rel;
        assert_eq!(deliverable_workspace_rel("output/report.md"), "output/report.md");
        assert_eq!(deliverable_workspace_rel("report.md"), "report.md");
    }

    // ── deliverable_rel_is_safe ────────────────────────────────────────────────────────────────

    #[test]
    fn deliverable_rel_is_safe_rejects_absolute_unix_paths() {
        use super::deliverable_rel_is_safe;
        // Absolute Unix paths are rejected so deliverable checks can't be satisfied by
        // pre-existing system files outside the workspace.
        assert!(!deliverable_rel_is_safe("/tmp/report.md"));
        assert!(!deliverable_rel_is_safe("/home/user/output.txt"));
    }

    #[test]
    fn deliverable_rel_is_safe_rejects_dotdot() {
        use super::deliverable_rel_is_safe;
        assert!(!deliverable_rel_is_safe("../escape.txt"));
        assert!(!deliverable_rel_is_safe("/tmp/../etc/passwd"));
        assert!(!deliverable_rel_is_safe("a/../../b"));
    }

    #[test]
    fn deliverable_rel_is_safe_rejects_windows_paths() {
        use super::deliverable_rel_is_safe;
        assert!(!deliverable_rel_is_safe("C:\\Users\\report.txt"));
        assert!(!deliverable_rel_is_safe("c:/users/report.txt"));
        assert!(!deliverable_rel_is_safe("\\\\server\\share\\file"));
    }

    #[tokio::test]
    async fn p0_coordinator_wait_does_not_spend_child_budget_during_decision() {
        use super::{wait_for_child, TaskStore, Uuid};
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("tasks.db");
        let store = TaskStore::open(&db).unwrap();
        let id = Uuid::new_v4();
        let now = chrono::Utc::now();
        store.insert(&akasha_store::Task { id, parent_task_id: None, status: TaskStatus::WaitingUserInput,
            assigned_agent: "conversation".into(), created_at: now, updated_at: now,
            initial_message: None, studio_project_id: None }).unwrap();
        let notify = tokio::sync::Notify::new();
        let decision = async {
            tokio::time::sleep(Duration::from_millis(80)).await;
            assert!(store.resume_waiting_with_lease(id, chrono::Utc::now()).unwrap());
            notify.notify_one();
        };
        let waiting = crate::api::new_human_input_store();
        let (timed_out, ()) = tokio::join!(wait_for_child(&notify, &waiting, &db, id, id, Duration::from_millis(15)), decision);
        assert_eq!(timed_out, super::ChildWait::Finished);
        assert_eq!(wait_for_child(&notify, &waiting, &db, id, id, Duration::from_millis(15)).await, super::ChildWait::TimedOut);
    }

    #[tokio::test]
    async fn p0_orchestration_verdict_survives_task_status_polling() {
        use super::{orchestration_verdict, workspace_deliverable_satisfied, TaskStore, Uuid};
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("tasks.db");
        let store = TaskStore::open(&db).unwrap();
        let id = Uuid::new_v4();
        let now = chrono::Utc::now();
        store.insert(&akasha_store::Task { id, parent_task_id: None, status: TaskStatus::Running,
            assigned_agent: "orchestrator".into(), created_at: now, updated_at: now,
            initial_message: None, studio_project_id: None }).unwrap();
        std::fs::write(dir.path().join("report.md"), "Verified first phase").unwrap();
        std::fs::write(dir.path().join("result.json"), "{invalid").unwrap();
        assert!(workspace_deliverable_satisfied(dir.path(), "report.md"));
        assert!(!workspace_deliverable_satisfied(dir.path(), "result.json"));
        let checks = [
            serde_json::json!({"kind":"deliverable_presence","path":"report.md","status":"passed"}),
            serde_json::json!({"kind":"deliverable_presence","path":"result.json","status":"failed"}),
        ];
        let steps = [("draft".into(), "done".into()), ("copy".into(), "failed".into())].into_iter().collect();
        let optimistic = "Copy complete, all files verified.";
        let message = orchestration_verdict(&TaskStatus::Failed, optimistic, &steps, &checks);
        assert!(message.contains("report.md") && message.contains("result.json") && message.contains("copy"));
        assert!(!message.contains(optimistic));
        store.finalize_outcome(id, TaskStatus::Failed, serde_json::json!({"response":message,"result":"partial","verification":checks})).unwrap();
        let progress = crate::api::new_progress_cache();
        let usage = crate::api::TaskUsageStore::new();
        let response = crate::api_routes_tasks::get_task_status(&db, &progress, &usage, id, None).await;
        let payload: serde_json::Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(payload["status"], "failed");
        assert_eq!(payload["outcome"]["result"], "partial");
        assert_eq!(payload["progress"].as_array().unwrap().last().unwrap()["message"], payload["outcome"]["response"]);
        std::fs::write(dir.path().join("result.json"), "{}").unwrap();
        assert!(workspace_deliverable_satisfied(dir.path(), "result.json"));
        let message = orchestration_verdict(&TaskStatus::Completed, "Summary", &Default::default(), &checks[..1]);
        assert!(!message.contains("Summary") && message.contains("report.md"));
    }

    // ── workspace_deliverable_satisfied ───────────────────────────────────────────────────────

    #[test]
    fn workspace_deliverable_satisfied_checks_relative_path_against_workspace() {
        use super::workspace_deliverable_satisfied;
        use std::path::Path;
        // A relative deliverable that does not exist should return false.
        assert!(!workspace_deliverable_satisfied(
            Path::new("/nonexistent_workspace_root_xyz"),
            "output/report.md"
        ));
    }

    #[test]
    fn workspace_json_deliverable_requires_a_parseable_regular_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("rapport.json");
        std::fs::create_dir(&path).unwrap();
        assert!(!super::workspace_deliverable_satisfied(root.path(), "workspace:/rapport.json"));
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, "invented response").unwrap();
        assert!(!super::workspace_deliverable_satisfied(root.path(), "workspace:/rapport.json"));
        std::fs::write(&path, r#"{"missing":180}"#).unwrap();
        assert!(super::workspace_deliverable_satisfied(root.path(), "workspace:/rapport.json"));
    }

    #[test]
    fn workspace_deliverable_satisfied_returns_true_for_existing_relative_path() {
        use super::workspace_deliverable_satisfied;
        // Create a real temp file and verify a relative deliverable is found under workspace_root.
        let dir = std::env::temp_dir();
        let workspace = dir.join("akasha_test_ws_deliverable");
        std::fs::create_dir_all(&workspace).expect("create workspace dir");
        std::fs::write(workspace.join("report.md"), b"test").expect("write temp file");
        let result = workspace_deliverable_satisfied(&workspace, "report.md");
        let _ = std::fs::remove_dir_all(&workspace);
        assert!(result, "relative deliverable that exists under workspace_root must be satisfied");
    }
}
