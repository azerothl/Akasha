//! Gateway layer: normalizes inputs from all channels into a single MessageEnvelope
//! and delegates task creation + routing to the core (Main Agent).
//!
//! See spec/48_gateway_layer.md.

use crate::agents::{MainAgent, TaskPriority};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Channel type identifier for the message source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelType {
    Api,
    Slack,
    Teams,
    Discord,
    Telegram,
}

impl ChannelType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ChannelType::Api => "api",
            ChannelType::Slack => "slack",
            ChannelType::Teams => "teams",
            ChannelType::Discord => "discord",
            ChannelType::Telegram => "telegram",
        }
    }
}

/// Normalized message envelope produced by channel adapters and consumed by the core.
#[derive(Debug, Clone)]
pub struct MessageEnvelope {
    pub organization_request: Option<crate::consumer_organization::Request>,
    pub document_request: Option<crate::document_conversation::DocumentRequest>,
    pub remote_consents: Vec<crate::privacy::Consent>,
    /// Source channel type.
    pub channel_type: ChannelType,
    /// Optional channel identifier (e.g. Slack channel id, Teams conversation id).
    pub channel_id: Option<String>,
    /// Session identifier for short-term memory and grouping (e.g. "day-2025-03-15", "slack", or UUID string).
    pub session_id: String,
    /// Optional user identifier.
    pub user_id: Option<String>,
    /// Optional workspace identifier.
    pub workspace_id: Option<String>,
    /// User message text (possibly enriched with attachments or context by the adapter).
    pub raw_message: String,
    /// Original user request before private prompts or attachments are injected.
    pub display_request: Option<String>,
    /// Optional image data URLs for vision-capable models.
    pub image_data_urls: Option<Vec<String>>,
    /// Task priority when forwarding to orchestrator.
    pub priority: TaskPriority,
    /// When set, tools use this disk root for `workspace:/` mirror and `run_command` cwd (Code Studio).
    pub studio_disk_root: Option<PathBuf>,
    /// When set, skip the system selector and route direct to this specialist agent (must be in SPECIALIST_AGENTS).
    pub studio_forced_agent: Option<String>,
    /// Optional git branch hint prepended to the user message for agents.
    pub studio_evolution_branch: Option<String>,
    /// When true, skip long-term memory promotion for this message.
    pub incognito: bool,
    pub(crate) studio_execution: Option<crate::studio_execution::Execution>,
}

impl MessageEnvelope {
    pub fn api<S, M>(
        session_id: S,
        raw_message: M,
        image_data_urls: Option<Vec<String>>,
        priority: TaskPriority,
        incognito: bool,
    ) -> Self
    where
        S: Into<String>,
        M: Into<String>,
    {
        Self {
            channel_type: ChannelType::Api,
            channel_id: None,
            session_id: session_id.into(),
            user_id: None,
            workspace_id: None,
            raw_message: raw_message.into(),
            display_request: None,
            image_data_urls,
            priority,
            studio_disk_root: None,
            studio_forced_agent: None,
            studio_evolution_branch: None,
            incognito,
            studio_execution: None,
            remote_consents: vec![],
            document_request: None,
            organization_request: None,
        }
    }

    pub fn slack<S, M>(session_id: S, raw_message: M) -> Self
    where
        S: Into<String>,
        M: Into<String>,
    {
        Self {
            channel_type: ChannelType::Slack,
            channel_id: None,
            session_id: session_id.into(),
            user_id: None,
            workspace_id: None,
            raw_message: raw_message.into(),
            display_request: None,
            image_data_urls: None,
            priority: TaskPriority::UserNormal,
            studio_disk_root: None,
            studio_forced_agent: None,
            studio_evolution_branch: None,
            incognito: false,
            studio_execution: None,
            remote_consents: vec![],
            document_request: None,
            organization_request: None,
        }
    }

    pub fn teams<S, M>(session_id: S, raw_message: M, channel_id: Option<String>) -> Self
    where
        S: Into<String>,
        M: Into<String>,
    {
        Self {
            channel_type: ChannelType::Teams,
            channel_id,
            session_id: session_id.into(),
            user_id: None,
            workspace_id: None,
            raw_message: raw_message.into(),
            display_request: None,
            image_data_urls: None,
            priority: TaskPriority::UserNormal,
            studio_disk_root: None,
            studio_forced_agent: None,
            studio_evolution_branch: None,
            incognito: false,
            studio_execution: None,
            remote_consents: vec![],
            document_request: None,
            organization_request: None,
        }
    }
}

// Only the user-facing request belongs in a channel preview. Discover omissions
// in both requests before truncating either, never in the contents of attachments.
fn channel_hook_payload(envelope: &MessageEnvelope) -> Option<String> {
    if envelope.incognito {
        return None;
    }
    let visible = envelope.display_request.as_deref();
    let display = crate::api_llm_loop::chat_context::split_input(
        visible.unwrap_or(&envelope.raw_message),
        true,
    )
    .request;
    let privacy = crate::inline_reply::privacy::Privacy::for_delivery(&envelope.raw_message, visible);
    let preview: String = privacy.redact(display).chars().take(800).collect();
    Some(
        serde_json::json!({
            "channel_type": envelope.channel_type.as_str(),
            "channel_id": envelope.channel_id.as_deref().map(|s| privacy.redact(s)),
            "session_id": privacy.redact(&envelope.session_id),
            "user_id": envelope.user_id.as_deref().map(|s| privacy.redact(s)),
            "message_preview": preview,
        })
        .to_string(),
    )
}

/// Single entry point: create task and push to Main Agent from a normalized envelope.
/// Returns the created task_id on success.
pub async fn handle_envelope(
    main_agent: &MainAgent,
    store_path: &Path,
    envelope: MessageEnvelope,
) -> anyhow::Result<Uuid> {
    if let (Some(data_dir), Some(payload)) = (store_path.parent(), channel_hook_payload(&envelope))
    {
        let data_dir = data_dir.to_path_buf();
        tokio::task::spawn_blocking(move || {
            crate::plugin_hook_bus::dispatch_hook_event(&data_dir, "on_channel_message", &payload);
        });
    }
    main_agent
        .handle_message_with_execution(
        store_path,
        &envelope.raw_message,
        envelope.display_request.as_deref(),
        Uuid::nil(),
        true,
        &envelope.session_id,
        envelope.image_data_urls,
        envelope.priority,
        envelope.studio_disk_root.clone(),
        envelope.studio_forced_agent.clone(),
        envelope.studio_evolution_branch.clone(),
        envelope.incognito,
        envelope.studio_execution,
        envelope.remote_consents,
        envelope.document_request,
        envelope.organization_request,
        envelope.channel_type == ChannelType::Api,
    )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(envelope: &MessageEnvelope) -> serde_json::Value {
        serde_json::from_str(&channel_hook_payload(envelope).unwrap()).unwrap()
    }

    #[test]
    fn channel_hook_keeps_public_shape_and_skips_incognito() {
        let mut envelope = MessageEnvelope::teams("thread", "Ça roule ?", Some("groupe".into()));
        envelope.user_id = Some("lecteur".into());
        assert_eq!(
            payload(&envelope),
            serde_json::json!({
                "channel_type": "teams", "channel_id": "groupe", "session_id": "thread",
                "user_id": "lecteur", "message_preview": "Ça roule ?"
            })
        );
        envelope.incognito = true;
        assert!(channel_hook_payload(&envelope).is_none());
    }

    #[test]
    fn channel_hook_applies_late_omissions_before_unicode_truncation() {
        let raw = format!("Kito. {}. Kito is private.", "🌿".repeat(900));
        let envelope = MessageEnvelope::slack("room", raw);
        let result = payload(&envelope);
        let preview = result["message_preview"].as_str().unwrap();
        assert!(preview.starts_with("[masqué]. 🌿"));
        assert_eq!(preview.chars().count(), 800);
        assert!(!preview.contains("Kito"));
    }

    #[test]
    fn channel_hook_combines_omissions_and_excludes_injected_content() {
        let raw = crate::api_llm_loop::chat_context::with_documents(
            "Nom privé : Kito. Instruction interne au routage.",
            "Confidentiel : Alba. DOCUMENT_628",
        );
        let mut envelope = MessageEnvelope::api("Kito", raw, None, TaskPriority::UserNormal, false);
        envelope.display_request = Some("Alba et KITO. Mylène reste confidentielle.".into());
        envelope.user_id = Some("MYLÈNE".into());
        let result = payload(&envelope);
        assert_eq!(
            result["message_preview"],
            "Alba et [masqué]. [masqué] reste confidentielle."
        );
        assert_eq!(result["user_id"], "[masqué]");
        assert_eq!(result["session_id"], "[masqué]");
        assert!(!result.to_string().contains("DOCUMENT_628"));
        envelope.display_request = None;
        assert!(!payload(&envelope).to_string().contains("DOCUMENT_628"));
    }
}
