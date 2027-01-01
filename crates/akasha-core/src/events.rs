//! Event Envelope - Standard format for all Akasha events
//! Based on spec/09_event_model.yaml

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Event types from the specification (spec 09_event_model.yaml)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventType {
    UserRequestReceived,
    AcknowledgmentSent,
    TaskCreated,
    TaskDecomposed,
    SubAgentSpawned,
    SubagentStartupPending,
    SubagentStartupStarted,
    ProgressUpdate,
    TaskCompleted,
    TaskFailed,
    SecurityAlert,
    NodeJoinedCluster,
    NodeFailed,
    LeaderElected,
    ModelFallbackActivated,
    DegradedModeEnabled,
    PluginReputationUpdated,
    ImmutableLogEntryAdded,
    // Task lifecycle (live UX)
    TaskStarted,
    TaskProgressUpdated,
    TaskStepCompleted,
    TaskWaitingUserInput,
    TaskPaused,
    TaskResumed,
    TaskCancelRequested,
    TaskCancelled,
    // Runs / recurrence
    TaskRunCreated,
    TaskRunScheduled,
    TaskRunSkipped,
    SchedulerTick,
    // Schedules
    ScheduleCreated,
    ScheduleUpdated,
    ScheduleDeleted,
    // Phase F: tools and agent delegation (spec 33)
    ToolInvoked,
    AgentDelegated,
    AgentReplied,
    /// Phase 3.3: task ended with error; UI may show banner and offer retry.
    TaskEscalatedToHuman,
    /// Approval request for a sensitive tool expired before the user responded.
    ToolApprovalExpired,
    /// Agent updated the task todo list (write_todos, merge_todos, update_todo). Payload: { task_id, todos: [...] }.
    TodoListUpdated,
    /// Request for user to approve, reject, or edit a tool call before execution. Payload: { tool, args_redacted, task_id }.
    ToolApprovalRequest,
    /// Structured plan before execution (hybrid orchestration). Payload: schema_version, plan_id, steps[].
    PlanProposed,
    PlanCommitted,
    SubtaskStarted,
    SubtaskCompleted,
    /// Before tool execution (args redacted). Payload: call_id, tool, subtask_id optional.
    ToolCallStarted,
    ToolCallFinished,
    /// Normalized orchestration timeline marker. Payload includes `name` and timing data.
    TimelineMilestone,
    /// Session working memory (structured). Phase C.
    SessionStateSnapshot,
    SessionStateDelta,
    /// A scheduled turn is available in session history. No message content is broadcast.
    ChatDelivery,
    /// Agent reply did not match declared contract (soft validation). Phase D.
    ContractViolation,
}

impl EventType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::UserRequestReceived => "user_request_received",
            Self::AcknowledgmentSent => "acknowledgment_sent",
            Self::TaskCreated => "task_created",
            Self::TaskDecomposed => "task_decomposed",
            Self::SubAgentSpawned => "sub_agent_spawned",
            Self::SubagentStartupPending => "subagent_startup_pending",
            Self::SubagentStartupStarted => "subagent_startup_started",
            Self::ProgressUpdate => "progress_update",
            Self::TaskCompleted => "task_completed",
            Self::TaskFailed => "task_failed",
            Self::SecurityAlert => "security_alert",
            Self::NodeJoinedCluster => "node_joined_cluster",
            Self::NodeFailed => "node_failed",
            Self::LeaderElected => "leader_elected",
            Self::ModelFallbackActivated => "model_fallback_activated",
            Self::DegradedModeEnabled => "degraded_mode_enabled",
            Self::PluginReputationUpdated => "plugin_reputation_updated",
            Self::ImmutableLogEntryAdded => "immutable_log_entry_added",
            Self::TaskStarted => "task_started",
            Self::TaskProgressUpdated => "task_progress_updated",
            Self::TaskStepCompleted => "task_step_completed",
            Self::TaskWaitingUserInput => "task_waiting_user_input",
            Self::TaskPaused => "task_paused",
            Self::TaskResumed => "task_resumed",
            Self::TaskCancelRequested => "task_cancel_requested",
            Self::TaskCancelled => "task_cancelled",
            Self::TaskRunCreated => "task_run_created",
            Self::TaskRunScheduled => "task_run_scheduled",
            Self::TaskRunSkipped => "task_run_skipped",
            Self::SchedulerTick => "scheduler_tick",
            Self::ScheduleCreated => "schedule_created",
            Self::ScheduleUpdated => "schedule_updated",
            Self::ScheduleDeleted => "schedule_deleted",
            Self::ToolInvoked => "tool_invoked",
            Self::AgentDelegated => "agent_delegated",
            Self::AgentReplied => "agent_replied",
            Self::TaskEscalatedToHuman => "task_escalated_to_human",
            Self::ToolApprovalExpired => "tool_approval_expired",
            Self::TodoListUpdated => "todo_list_updated",
            Self::ToolApprovalRequest => "tool_approval_request",
            Self::PlanProposed => "plan_proposed",
            Self::PlanCommitted => "plan_committed",
            Self::SubtaskStarted => "subtask_started",
            Self::SubtaskCompleted => "subtask_completed",
            Self::ToolCallStarted => "tool_call_started",
            Self::ToolCallFinished => "tool_call_finished",
            Self::TimelineMilestone => "timeline_milestone",
            Self::SessionStateSnapshot => "session_state_snapshot",
            Self::SessionStateDelta => "session_state_delta",
            Self::ChatDelivery => "chat_delivery",
            Self::ContractViolation => "contract_violation",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "user_request_received" => Some(Self::UserRequestReceived),
            "acknowledgment_sent" => Some(Self::AcknowledgmentSent),
            "task_created" => Some(Self::TaskCreated),
            "task_decomposed" => Some(Self::TaskDecomposed),
            "sub_agent_spawned" => Some(Self::SubAgentSpawned),
            "subagent_startup_pending" => Some(Self::SubagentStartupPending),
            "subagent_startup_started" => Some(Self::SubagentStartupStarted),
            "progress_update" => Some(Self::ProgressUpdate),
            "task_completed" => Some(Self::TaskCompleted),
            "task_failed" => Some(Self::TaskFailed),
            "security_alert" => Some(Self::SecurityAlert),
            "node_joined_cluster" => Some(Self::NodeJoinedCluster),
            "node_failed" => Some(Self::NodeFailed),
            "leader_elected" => Some(Self::LeaderElected),
            "model_fallback_activated" => Some(Self::ModelFallbackActivated),
            "degraded_mode_enabled" => Some(Self::DegradedModeEnabled),
            "plugin_reputation_updated" => Some(Self::PluginReputationUpdated),
            "immutable_log_entry_added" => Some(Self::ImmutableLogEntryAdded),
            "task_started" => Some(Self::TaskStarted),
            "task_progress_updated" => Some(Self::TaskProgressUpdated),
            "task_step_completed" => Some(Self::TaskStepCompleted),
            "task_waiting_user_input" => Some(Self::TaskWaitingUserInput),
            "task_paused" => Some(Self::TaskPaused),
            "task_resumed" => Some(Self::TaskResumed),
            "task_cancel_requested" => Some(Self::TaskCancelRequested),
            "task_cancelled" => Some(Self::TaskCancelled),
            "task_run_created" => Some(Self::TaskRunCreated),
            "task_run_scheduled" => Some(Self::TaskRunScheduled),
            "task_run_skipped" => Some(Self::TaskRunSkipped),
            "scheduler_tick" => Some(Self::SchedulerTick),
            "schedule_created" => Some(Self::ScheduleCreated),
            "schedule_updated" => Some(Self::ScheduleUpdated),
            "schedule_deleted" => Some(Self::ScheduleDeleted),
            "tool_invoked" => Some(Self::ToolInvoked),
            "agent_delegated" => Some(Self::AgentDelegated),
            "agent_replied" => Some(Self::AgentReplied),
            "task_escalated_to_human" => Some(Self::TaskEscalatedToHuman),
            "tool_approval_expired" => Some(Self::ToolApprovalExpired),
            "todo_list_updated" => Some(Self::TodoListUpdated),
            "tool_approval_request" => Some(Self::ToolApprovalRequest),
            "plan_proposed" => Some(Self::PlanProposed),
            "plan_committed" => Some(Self::PlanCommitted),
            "subtask_started" => Some(Self::SubtaskStarted),
            "subtask_completed" => Some(Self::SubtaskCompleted),
            "tool_call_started" => Some(Self::ToolCallStarted),
            "tool_call_finished" => Some(Self::ToolCallFinished),
            "timeline_milestone" => Some(Self::TimelineMilestone),
            "session_state_snapshot" => Some(Self::SessionStateSnapshot),
            "session_state_delta" => Some(Self::SessionStateDelta),
            "chat_delivery" => Some(Self::ChatDelivery),
            "contract_violation" => Some(Self::ContractViolation),
            _ => None,
        }
    }
}

/// Standard event envelope for all Akasha events
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventEnvelope {
    /// Unique event identifier
    pub id: Uuid,
    /// Event type from the spec
    pub event_type: EventType,
    /// Optional payload (event-specific data)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Value>,
    /// Event timestamp (UTC)
    pub timestamp: DateTime<Utc>,
    /// Correlation ID for tracing related events
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<Uuid>,
}

impl EventEnvelope {
    pub fn new(event_type: EventType, payload: Option<serde_json::Value>) -> Self {
        Self {
            id: Uuid::new_v4(),
            event_type,
            payload,
            timestamp: Utc::now(),
            correlation_id: None,
        }
    }

    pub fn with_correlation(mut self, correlation_id: Uuid) -> Self {
        self.correlation_id = Some(correlation_id);
        self
    }

    pub fn with_payload(mut self, payload: serde_json::Value) -> Self {
        self.payload = Some(payload);
        self
    }
}
