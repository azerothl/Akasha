//! Let a status poll arriving during a short direct generation pick up the
//! committed answer instead of making the client sleep for another poll.
//! No wait for queued tasks, tools, delegates, or established long generations.
use std::collections::{hash_map::Entry, HashMap};
use std::sync::Mutex;
use tokio::sync::watch;
use tokio::time::{timeout_at, Duration, Instant};
use uuid::Uuid;

// Cover a short structured reply as well as a one-word answer, while
// keeping status requests under half a second. A waiter is released
// immediately on completion, including for multi-field answers.
const WINDOW: Duration = Duration::from_millis(950);
const MAX_WAIT: Duration = Duration::from_millis(425);

#[derive(Default)]
pub(crate) struct Replies(Mutex<HashMap<Uuid, (Instant, watch::Receiver<()>)>>);

pub(crate) struct Generating<'a> {
    replies: &'a Replies,
    task: Uuid,
    // Closing the channel wakes every current subscriber, including ones
    // which have not polled changed() yet. Dropping the worker also wakes them.
    _sender: watch::Sender<()>,
}

impl Replies {
    pub(crate) fn begin(&self, task: Uuid) -> Option<Generating<'_>> {
        let mut map = self.0.lock().ok()?;
        let Entry::Vacant(slot) = map.entry(task) else {
            return None;
        };
        let (sender, receiver) = watch::channel(());
        slot.insert((Instant::now() + WINDOW, receiver));
        Some(Generating {
            replies: self,
            task,
            _sender: sender,
        })
    }

    pub(crate) async fn wait(&self, task: Uuid) {
        let subscription = self.0.lock().ok().and_then(|map| map.get(&task).cloned());
        if let Some((deadline, mut receiver)) = subscription {
            let now = Instant::now();
            if now < deadline {
                let _ = timeout_at(deadline.min(now + MAX_WAIT), receiver.changed()).await;
            }
        }
    }
}

impl Drop for Generating<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.replies.0.lock() {
            map.remove(&self.task);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn concurrent_readers_wake_on_release_and_other_tasks_do_not_wait() {
        let replies = Replies::default();
        let id = Uuid::new_v4();
        let active = replies.begin(id).unwrap();
        assert!(replies.begin(id).is_none());
        let readers = async {
            tokio::join!(replies.wait(id), replies.wait(id));
        };
        tokio::pin!(readers);
        tokio::select! {
            biased;
            _ = &mut readers => panic!("readers returned before generation ended"),
            _ = replies.wait(Uuid::new_v4()) => {}
        }
        drop(active);
        tokio::select! {
            biased;
            _ = &mut readers => {},
            _ = std::future::ready(()) => panic!("readers still blocked"),
        }
        assert!(replies.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn stalled_generation_is_bounded_and_never_extends_the_window() {
        let replies = Replies::default();
        let id = Uuid::new_v4();
        let _active = replies.begin(id).unwrap();
        tokio::time::timeout(Duration::from_secs(2), replies.wait(id))
            .await
            .unwrap();
        replies.0.lock().unwrap().get_mut(&id).unwrap().0 = Instant::now();
        tokio::select! {
            biased;
            _ = replies.wait(id) => {},
            _ = std::future::ready(()) => panic!("expired window was reopened"),
        }
    }
}
