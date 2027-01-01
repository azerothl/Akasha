//! A masked preview cannot restore the exclusions on a provider request.
//! Persist only the requirement. Keep a paused worker's policy in this
//! process until it is handed back to the worker or the pause expires.
use super::Privacy;
use akasha_store::{TaskStatus, TaskStore};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct Context {
    pub(crate) session: String,
    pub(crate) incognito: bool,
    pub(crate) omissions: Privacy,
    generation: Uuid,
    expires: std::time::Instant,
}

type Key = (PathBuf, Uuid);
static PAUSED: LazyLock<Mutex<HashMap<Key, Context>>> = LazyLock::new(Default::default);
const LIFETIME: Duration = Duration::from_secs(30 * 60);

pub(crate) fn require(path: &Path, task: Uuid, omissions: &Privacy) -> anyhow::Result<()> {
    if omissions.active() {
        let store = TaskStore::for_task(path, task)?;
        if !store.requires_private_context(task)? {
            store.require_private_context(task)?;
        }
    }
    Ok(())
}

pub(crate) fn on_stop(
    path: &Path,
    task: Uuid,
    status: &TaskStatus,
    session: &str,
    incognito: bool,
    omissions: &Privacy,
) {
    if !omissions.active()
        || !matches!(
            status,
            TaskStatus::Paused | TaskStatus::Interrupted | TaskStatus::WaitingUserInput
        )
    {
        return;
    }
    let generation = Uuid::new_v4();
    let key = (path.to_owned(), task);
    if let Ok(mut paused) = PAUSED.lock() {
        paused.insert(
            key.clone(),
            Context {
                session: session.to_owned(),
                incognito,
                omissions: omissions.clone(),
                generation,
                expires: std::time::Instant::now() + LIFETIME,
            },
        );
    }
    // Never capture the policy in the timer. A second pause is a new generation.
    tokio::spawn(async move {
        tokio::time::sleep(LIFETIME).await;
        discard(&key, generation);
    });
}

fn discard(key: &Key, generation: Uuid) {
    if let Ok(mut paused) = PAUSED.lock() {
        if paused
            .get(key)
            .is_some_and(|entry| entry.generation == generation)
        {
            paused.remove(key);
        }
    }
}

pub(crate) fn load(path: &Path, task: Uuid) -> anyhow::Result<Context> {
    PAUSED.lock().ok()
        .and_then(|paused| paused.get(&(path.to_owned(), task)).cloned())
        .filter(|entry| entry.omissions.active() && std::time::Instant::now() < entry.expires)
        .ok_or_else(|| anyhow::anyhow!("private_context_required: Les consignes de confidentialité de cette tâche ne sont plus disponibles. Relancez la demande en précisant les informations à exclure."))
}

impl Context {
    pub(crate) fn handed_off(&self, path: &Path, task: Uuid) {
        discard(&(path.to_owned(), task), self.generation);
    }
}
