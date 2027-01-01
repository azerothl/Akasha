//! Per-task steering / follow-up message queues (Pi-style mid-task injection).
//! See `spec/dev/runtime/agent_client_event_contract.md` and `pi_mono_alignment_priorities.md`.

use crate::inline_reply::privacy::Privacy;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueMode {
    Steering,
    FollowUp,
}

impl QueueMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "steering" | "steer" => Some(Self::Steering),
            "follow_up" | "follow-up" | "followup" => Some(Self::FollowUp),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Steering => "steering",
            Self::FollowUp => "follow_up",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueuedMessage {
    pub id: String,
    pub mode: String,
    pub text: String,
    pub queued_at: String,
}

#[derive(Debug, Default)]
struct TaskQueues {
    // Shared by both queues and independent of their flush/drain order.
    // The policy never appears in a QueuedMessage, preview or snapshot.
    omissions: Privacy,
    privacy_changed: bool,
    steering: VecDeque<QueuedMessage>,
    follow_up: VecDeque<QueuedMessage>,
}

impl TaskQueues {
    fn extend_policy(&mut self, policy: Privacy) {
        self.omissions = std::mem::take(&mut self.omissions).including(policy);
        for item in self.steering.iter_mut().chain(self.follow_up.iter_mut()) {
            item.text = self.omissions.redact(&item.text);
        }
    }
}

#[derive(Debug, Clone)]
pub struct ActiveTaskMeta {
    pub session_id: String,
    pub is_root: bool,
    pub started_at: chrono::DateTime<chrono::Utc>,
}

// Running is visible in the task store before the queue has a safe preview
// policy. Hold senders at the API boundary, without storing their messages.
struct Starting {
    session_id: String,
    ready: tokio::sync::watch::Receiver<()>,
    since: std::time::Instant,
}

pub(crate) struct QueueSetup {
    store: SteeringQueueStore,
    id: Uuid,
    // Closing this channel also wakes waiters on cancellation or early return.
    _signal: tokio::sync::watch::Sender<()>,
}

impl Drop for QueueSetup {
    fn drop(&mut self) {
        self.store
            .starting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

#[derive(Clone, Default)]
pub struct SteeringQueueStore {
    starting: Arc<std::sync::Mutex<HashMap<Uuid, Starting>>>,
    inner: Arc<RwLock<HashMap<Uuid, TaskQueues>>>,
    active: Arc<RwLock<HashMap<Uuid, ActiveTaskMeta>>>,
}

impl SteeringQueueStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn enqueue(&self, task_id: Uuid, mode: QueueMode, text: String) -> QueuedMessage {
        let policy = Privacy::for_delivery(&text, None);
        self.push(task_id, mode, text, policy).await
    }

    pub(crate) async fn enqueue_active(
        &self,
        task_id: Uuid,
        session: &str,
        mode: QueueMode,
        text: String,
        policy: Privacy,
        path: &std::path::Path,
    ) -> anyhow::Result<QueuedMessage> {
        // Keep admission atomic with the last policy read at task completion.
        let active = self.active.read().await;
        anyhow::ensure!(
            active
                .get(&task_id)
                .is_some_and(|t| t.is_root && t.session_id == session),
            "queue_target_not_running"
        );
        crate::inline_reply::privacy::resume::require(path, task_id, &policy)?;
        let item = self.push(task_id, mode, text, policy).await;
        drop(active);
        Ok(item)
    }

    async fn push(
        &self,
        task_id: Uuid,
        mode: QueueMode,
        text: String,
        policy: Privacy,
    ) -> QueuedMessage {
        let mut g = self.inner.write().await;
        let q = g.entry(task_id).or_default();
        if policy.active() {
            q.extend_policy(policy);
            q.privacy_changed = true;
        }
        let item = QueuedMessage {
            id: format!("q_{}", Uuid::new_v4().simple()),
            mode: mode.as_str().to_string(),
            text: q.omissions.redact(&text),
            queued_at: chrono::Utc::now().to_rfc3339(),
        };
        match mode {
            QueueMode::Steering => q.steering.push_back(item.clone()),
            QueueMode::FollowUp => q.follow_up.push_back(item.clone()),
        }
        item
    }

    async fn seed_policy(&self, id: Uuid, policy: &Privacy) {
        if policy.active() {
            self.inner
                .write()
                .await
                .entry(id)
                .or_default()
                .extend_policy(policy.clone());
        }
    }

    pub(crate) async fn mask_preview(&self, id: Uuid, text: String) -> String {
        let queues = self.inner.read().await;
        match queues.get(&id) {
            Some(q) if q.omissions.active() => q.omissions.redact(&text),
            _ => text,
        }
    }

    pub(crate) async fn has_new_omissions(&self, id: Uuid) -> bool {
        self.inner
            .read()
            .await
            .get(&id)
            .is_some_and(|q| q.privacy_changed)
    }

    pub(crate) async fn apply_omissions(
        &self,
        id: Uuid,
        policy: &mut Privacy,
        session: &str,
        memory: Option<&crate::memory::ShortTermStore>,
    ) {
        let queued = {
            let mut queues = self.inner.write().await;
            let Some(q) = queues.get_mut(&id).filter(|q| q.privacy_changed) else {
                return;
            };
            q.privacy_changed = false;
            q.omissions.clone()
        };
        *policy = std::mem::take(policy).including(queued);
        if let Some(memory) = memory {
            memory.redact_context(session, policy).await;
        }
    }

    pub(crate) async fn close_admission(&self, id: Uuid) {
        self.active.write().await.remove(&id);
    }

    pub async fn has_pending_steering(&self, task_id: Uuid) -> bool {
        self.inner
            .read()
            .await
            .get(&task_id)
            .is_some_and(|queue| !queue.steering.is_empty())
    }

    pub async fn drain_steering(&self, task_id: Uuid) -> Vec<QueuedMessage> {
        let mut g = self.inner.write().await;
        let Some(q) = g.get_mut(&task_id) else {
            return Vec::new();
        };
        let out: Vec<_> = q.steering.drain(..).collect();
        out
    }

    pub async fn drain_follow_up(&self, task_id: Uuid) -> Vec<QueuedMessage> {
        let mut g = self.inner.write().await;
        let Some(q) = g.get_mut(&task_id) else {
            return Vec::new();
        };
        let out: Vec<_> = q.follow_up.drain(..).collect();
        out
    }

    pub async fn flush(&self, task_id: Uuid) -> (usize, usize) {
        let mut g = self.inner.write().await;
        let Some(q) = g.get_mut(&task_id) else {
            return (0, 0);
        };
        let s = q.steering.len();
        let f = q.follow_up.len();
        q.steering.clear();
        q.follow_up.clear();
        (s, f)
    }

    pub async fn snapshot(&self, task_id: Uuid) -> serde_json::Value {
        let g = self.inner.read().await;
        let Some(q) = g.get(&task_id) else {
            return serde_json::json!({
                "task_id": task_id.to_string(),
                "steering": [],
                "follow_up": []
            });
        };
        serde_json::json!({
            "task_id": task_id.to_string(),
            "steering": q.steering.iter().collect::<Vec<_>>(),
            "follow_up": q.follow_up.iter().collect::<Vec<_>>()
        })
    }

    pub async fn remove_task(&self, task_id: Uuid) {
        let mut g = self.inner.write().await;
        g.remove(&task_id);
    }

    pub(crate) fn begin_setup(&self, id: Uuid, session: &str) -> QueueSetup {
        let (signal, ready) = tokio::sync::watch::channel(());
        self.starting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                id,
                Starting {
                    session_id: session.to_owned(),
                    ready,
                    since: std::time::Instant::now(),
                },
            );
        QueueSetup {
            store: self.clone(),
            id,
            _signal: signal,
        }
    }

    pub async fn register_active(&self, task_id: Uuid, session_id: String, is_root: bool) {
        self.register_with_policy(task_id, session_id, is_root, &Privacy::default())
            .await;
    }

    pub(crate) async fn register_with_policy(
        &self,
        task_id: Uuid,
        session_id: String,
        is_root: bool,
        policy: &Privacy,
    ) {
        self.seed_policy(task_id, policy).await;
        let mut a = self.active.write().await;
        a.insert(
            task_id,
            ActiveTaskMeta {
                session_id,
                is_root,
                started_at: chrono::Utc::now(),
            },
        );
    }

    pub async fn unregister_active(&self, task_id: Uuid) {
        {
            let mut a = self.active.write().await;
            a.remove(&task_id);
        }
        self.remove_task(task_id).await;
    }

    pub async fn resolve_running_task(
        &self,
        session_id: &str,
        explicit: Option<Uuid>,
    ) -> Option<Uuid> {
        // An implicit request belongs to an already available root. A
        // short answer or failed startup may never acquire a steering queue.
        if let Some(id) = self.active_target(session_id, explicit).await {
            return Some(id);
        }
        let pending = {
            let starting = self.starting.lock().unwrap_or_else(|e| e.into_inner());
            starting
                .iter()
                .filter(|(id, task)| {
                    task.session_id == session_id && explicit.is_none_or(|target| target == **id)
                })
                .max_by_key(|(_, task)| task.since)
                .map(|(id, task)| (*id, task.ready.clone()))
        };
        let explicit = if let Some((id, mut ready)) = pending {
            // Pin this delivery to its original target. On failure it must
            // never be rerouted to a different task in the same conversation.
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), ready.changed()).await;
            Some(id)
        } else {
            explicit
        };
        self.active_target(session_id, explicit).await
    }

    async fn active_target(&self, session_id: &str, explicit: Option<Uuid>) -> Option<Uuid> {
        self.active
            .read()
            .await
            .iter()
            .filter(|(id, task)| {
                task.session_id == session_id
                    && task.is_root
                    && explicit.is_none_or(|target| target == **id)
            })
            .max_by_key(|(_, task)| task.started_at)
            .map(|(id, _)| *id)
    }

    pub async fn pending_count(&self, task_id: Uuid) -> usize {
        let g = self.inner.read().await;
        g.get(&task_id)
            .map(|q| q.steering.len() + q.follow_up.len())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn queued_omissions_cover_both_queues_and_the_current_request() {
        let q = SteeringQueueStore::new();
        let id = Uuid::new_v4();
        let other = Uuid::new_v4();
        let memory = crate::memory::ShortTermStore::new(8, 0.8);
        let source = "Alba COBALT_87 Jade_39 ORME_87";
        memory.append("chat", "user", source.into()).await;
        memory.append("other", "user", source.into()).await;
        let mut policy = Privacy::from_sources(["Code privé : ORME_87."]);
        q.seed_policy(id, &policy).await;
        q.enqueue(id, QueueMode::FollowUp, source.into()).await;
        q.enqueue(id, QueueMode::Steering, "Ne publie pas COBALT_87.".into())
            .await;
        q.enqueue(id, QueueMode::FollowUp, "Ne cite pas Jade_39.".into())
            .await;
        assert!(q.has_new_omissions(id).await);
        assert!(!q.has_new_omissions(other).await);
        let snapshot = q.snapshot(id).await.to_string();
        let steering = q.drain_steering(id).await;
        let follow = q.drain_follow_up(id).await;
        assert_eq!((steering.len(), follow.len()), (1, 2));
        // Draining or flushing the visible instructions never drops the policy.
        q.flush(id).await;
        q.apply_omissions(id, &mut policy, "chat", Some(&memory))
            .await;
        assert!(!q.has_new_omissions(id).await);
        let mut request: akasha_llm::CompletionRequest =
            serde_json::from_value(serde_json::json!({
                "prompt": source, "system_prompt": source,
            }))
            .unwrap();
        request.conversation = Some(vec![akasha_llm::ConversationMessage::context_data(
            source.into(),
        )]);
        policy.mask_request(&mut request);
        let outgoing = serde_json::to_string(&request).unwrap();
        for secret in ["COBALT_87", "Jade_39", "ORME_87"] {
            assert!(policy.contains(secret));
            assert!(!snapshot.contains(secret));
            assert!(!outgoing.contains(secret));
            assert!(!memory.get_turns("chat").await[0].content.contains(secret));
        }
        assert!(outgoing.contains("Alba"));
        assert_eq!(memory.get_turns("other").await[0].content, source);
    }

    #[tokio::test]
    async fn final_policy_read_covers_late_guidance_and_closes_admission() {
        let q = SteeringQueueStore::new();
        let id = Uuid::new_v4();
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("tasks");
        let store = akasha_store::TaskStore::open(&db).unwrap();
        let now = chrono::Utc::now();
        store
            .insert(&akasha_store::Task {
                id,
                parent_task_id: None,
                assigned_agent: "conversation".into(),
                status: akasha_store::TaskStatus::Running,
                created_at: now,
                updated_at: now,
                initial_message: None,
                studio_project_id: None,
            })
            .unwrap();
        let history = Privacy::from_sources(["Code privé : SOLEIL_9."]);
        assert!(q.resolve_running_task("chat", Some(id)).await.is_none());
        q.register_with_policy(id, "chat".into(), true, &history)
            .await;
        let first = q
            .enqueue_active(
                id,
                "chat",
                QueueMode::FollowUp,
                "Suite SOLEIL_9".into(),
                Privacy::default(),
                &db,
            )
            .await
            .unwrap();
        assert!(!first.text.contains("SOLEIL_9"));
        assert!(!q.snapshot(id).await.to_string().contains("SOLEIL_9"));
        let text = "Ne publie pas AZUR_42.";
        let policy = Privacy::from_sources([text]);
        let item = q
            .enqueue_active(id, "chat", QueueMode::Steering, text.into(), policy, &db)
            .await
            .unwrap();
        assert!(!format!("{item:?}").contains("AZUR_42"));
        assert!(store.requires_private_context(id).unwrap());
        q.close_admission(id).await;
        let mut final_policy = Privacy::default();
        q.apply_omissions(id, &mut final_policy, "chat", None).await;
        q.remove_task(id).await;
        assert!(final_policy.contains("AZUR_42"));
        assert!(q
            .enqueue_active(
                id,
                "chat",
                QueueMode::FollowUp,
                "late".into(),
                Privacy::default(),
                &db
            )
            .await
            .is_err());
        assert_eq!(q.pending_count(id).await, 0);
    }

    #[tokio::test]
    async fn enqueue_and_snapshot_steering_and_follow_up() {
        let store = SteeringQueueStore::new();
        let task_id = Uuid::new_v4();
        let s = store
            .enqueue(task_id, QueueMode::Steering, "steer msg".into())
            .await;
        let f = store
            .enqueue(task_id, QueueMode::FollowUp, "follow msg".into())
            .await;
        assert_eq!(s.mode, "steering");
        assert_eq!(f.mode, "follow_up");
        let snap = store.snapshot(task_id).await;
        assert_eq!(snap["steering"].as_array().unwrap().len(), 1);
        assert_eq!(snap["follow_up"].as_array().unwrap().len(), 1);
        assert_eq!(store.pending_count(task_id).await, 2);
    }

    #[tokio::test]
    async fn drain_steering_then_follow_up() {
        let store = SteeringQueueStore::new();
        let task_id = Uuid::new_v4();
        assert!(!store.has_pending_steering(task_id).await);
        store
            .enqueue(task_id, QueueMode::Steering, "a".into())
            .await;
        store
            .enqueue(task_id, QueueMode::FollowUp, "b".into())
            .await;
        assert!(store.has_pending_steering(task_id).await);
        let steering = store.drain_steering(task_id).await;
        assert!(!store.has_pending_steering(task_id).await);
        assert_eq!(steering.len(), 1);
        assert_eq!(steering[0].text, "a");
        let snap = store.snapshot(task_id).await;
        assert_eq!(snap["steering"].as_array().unwrap().len(), 0);
        assert_eq!(snap["follow_up"].as_array().unwrap().len(), 1);
        let follow = store.drain_follow_up(task_id).await;
        assert_eq!(follow.len(), 1);
        assert_eq!(follow[0].text, "b");
    }

    #[tokio::test]
    async fn flush_clears_both_queues() {
        let store = SteeringQueueStore::new();
        let task_id = Uuid::new_v4();
        store
            .enqueue(task_id, QueueMode::Steering, "x".into())
            .await;
        store
            .enqueue(task_id, QueueMode::FollowUp, "y".into())
            .await;
        let (s, f) = store.flush(task_id).await;
        assert_eq!(s, 1);
        assert_eq!(f, 1);
        assert_eq!(store.pending_count(task_id).await, 0);
    }

    #[tokio::test]
    async fn delivery_waits_for_a_protected_queue_and_never_switches_target() {
        let store = SteeringQueueStore::new();
        let id = Uuid::new_v4();
        let setup = store.begin_setup(id, "chat");
        let target = store.resolve_running_task("chat", Some(id));
        tokio::pin!(target);
        tokio::select! {
            biased;
            _ = &mut target => panic!("target resolved before setup"),
            _ = tokio::task::yield_now() => {}
        }
        assert_eq!(store.resolve_running_task("other", Some(id)).await, None);
        let policy = Privacy::from_sources(["Code privé : SOLEIL_9."]);
        store
            .register_with_policy(id, "chat".into(), true, &policy)
            .await;
        drop(setup);
        assert_eq!(target.await, Some(id));
        assert!(!store
            .mask_preview(id, "Suite SOLEIL_9".into())
            .await
            .contains("SOLEIL_9"));

        let new_id = Uuid::new_v4();
        let setup = store.begin_setup(new_id, "chat");
        assert_eq!(store.resolve_running_task("chat", None).await, Some(id));
        let (target, ()) = tokio::join!(store.resolve_running_task("chat", Some(new_id)), async {
            tokio::task::yield_now().await;
            drop(setup);
        });
        assert_eq!(target, None);
    }

    #[tokio::test]
    async fn resolve_running_task_prefers_explicit_root() {
        let store = SteeringQueueStore::new();
        let task_id = Uuid::new_v4();
        let session = "sess-1".to_string();
        store.register_active(task_id, session.clone(), true).await;
        let resolved = store.resolve_running_task(&session, Some(task_id)).await;
        assert_eq!(resolved, Some(task_id));
        let other = Uuid::new_v4();
        assert!(store
            .resolve_running_task(&session, Some(other))
            .await
            .is_none());
    }

    #[test]
    fn queue_mode_parse_aliases() {
        assert_eq!(QueueMode::parse("steer"), Some(QueueMode::Steering));
        assert_eq!(QueueMode::parse("follow-up"), Some(QueueMode::FollowUp));
        assert!(QueueMode::parse("immediate").is_none());
    }

    #[tokio::test]
    async fn unregister_active_does_not_deadlock_and_releases_register() {
        let store = SteeringQueueStore::new();
        let task_id = Uuid::new_v4();
        store.register_active(task_id, "sess".into(), true).await;
        store
            .enqueue(task_id, QueueMode::Steering, "x".into())
            .await;
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            store.unregister_active(task_id),
        )
        .await
        .expect("unregister_active must not deadlock");
        let task_id2 = Uuid::new_v4();
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            store.register_active(task_id2, "sess".into(), true),
        )
        .await
        .expect("register_active after unregister must not block");
    }
}
