//! Scheduler service: tick, create task_runs with dedup, push to orchestrator (spec 37_scheduler_design)

use akasha_core::{EventEnvelope, EventType};
use akasha_store::{
    platform_extras::WakeupStore, Schedule, ScheduleExceptionType, ScheduleStore, Task, TaskRun,
    TaskRunStatus, TaskStatus, TaskStore,
};
use chrono::{Duration, Utc};
use rrule::{RRuleSet, Tz as RruleTz};
use std::str::FromStr;
use std::path::PathBuf;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::agents::OrchestratorTask;

const TICK_INTERVAL_SECS: u64 = 30;
/// Maximum number of missed occurrences to catch up per schedule per tick.
const MAX_CATCHUP: usize = 10;

/// Pending item: (run_id, task_id, message, session_id) — sent to orchestrator then run marked Running.
type PendingRun = (Uuid, Uuid, String, String);

pub(crate) fn tool_arguments(args: &[String]) -> (String,String,String) {
    let cron=args.first().map(|arg|arg.trim().to_owned()).unwrap_or_default();
    let mut title="Agent scheduled task".to_owned();
    let mut prompt=Vec::new();
    let mut index=1;
    while index<args.len() {
        if args[index]=="--title" {
            if let Some(value)=args.get(index+1) {title=value.clone();index+=2;continue;}
        }
        prompt.push(args[index].as_str());index+=1;
    }
    (cron,prompt.join(" ").trim().to_owned(),title)
}

pub(crate) fn execution_context(schedule: &Schedule) -> (String, String) {
    let mut message=if schedule.name.trim().is_empty() {"Exécution planifiée.".to_owned()}else{schedule.name.clone()};
    let mut session_id=format!("schedule:{}",schedule.id);
    if let Some(context)=schedule.channel_context.as_deref().map(str::trim).filter(|s|!s.is_empty()) {
        match serde_json::from_str::<serde_json::Value>(context) {
            Ok(value)=>{
                if let Some(text)=value.as_str().or_else(||value.get("message").and_then(|v|v.as_str())).map(str::trim).filter(|s|!s.is_empty()) {message=text.to_owned();}
                if let Some(session)=value.get("session_id").and_then(|v|v.as_str()).map(str::trim).filter(|s|!s.is_empty()) {session_id=session.to_owned();}
            }
            Err(_)=>message=context.to_owned(),
        }
    }
    (message,session_id)
}

/// Run the scheduler loop: every TICK_INTERVAL_SECS, evaluate enabled schedules,
/// create task_runs with dedup_key, create tasks and push to orchestrator.
/// Stores are opened per tick and never held across await so the future stays Send.
pub async fn run_scheduler(
    store_path: PathBuf,
    orch_tx: mpsc::Sender<OrchestratorTask>,
    bus: crate::agents::EventBus,
) {
    run_with_sessions(store_path, orch_tx, bus, None).await;
}

pub(crate) async fn run_with_sessions(
    store_path: PathBuf,
    orch_tx: mpsc::Sender<OrchestratorTask>,
    bus: crate::agents::EventBus,
    sessions: Option<std::sync::Arc<crate::memory::ShortTermStore>>,
) {
    // A watch may wait for a long-running task or a full queue. Give
    // reminders an independent clock and skip elapsed ticks on resume.
    let schedules = async {
        let mut interval =
            tokio::time::interval(std::time::Duration::from_secs(TICK_INTERVAL_SECS));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;
        loop {
            interval.tick().await;
            if let Err(e) =
                process_schedules(&store_path, &orch_tx, &bus, sessions.as_deref()).await
            {
                tracing::warn!(error = %e, "Scheduler tick failed");
            }
        }
    };
    let reminders = async {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            if let Err(e) =
                process_due_wakeups(&store_path, &orch_tx, &bus, Utc::now(), sessions.as_deref())
                    .await
            {
                tracing::warn!(error = %e, "Wakeup scan failed");
            }
        }
    };
    tokio::join!(reminders, schedules);
}

#[cfg(test)]
async fn tick(
    path: &PathBuf,
    tx: &mpsc::Sender<OrchestratorTask>,
    bus: &crate::agents::EventBus,
) -> anyhow::Result<()> {
    tick_with_sessions(path, tx, bus, None).await
}

#[cfg(test)]
pub(crate) async fn tick_with_sessions(
    store_path: &PathBuf,
    orch_tx: &mpsc::Sender<OrchestratorTask>,
    bus: &crate::agents::EventBus,
    sessions: Option<&crate::memory::ShortTermStore>,
) -> anyhow::Result<()> {
    process_due_wakeups(store_path, orch_tx, bus, Utc::now(), sessions).await?;
    process_schedules(store_path, orch_tx, bus, sessions).await
}

async fn process_schedules(
    store_path: &PathBuf,
    orch_tx: &mpsc::Sender<OrchestratorTask>,
    bus: &crate::agents::EventBus,
    sessions: Option<&crate::memory::ShortTermStore>,
) -> anyhow::Result<()> {
    let now = Utc::now();

    // Do all DB work and collect pending (run_id, task_id, message, session_id). No await here
    // so we never hold ScheduleStore/TaskStore (non-Send) across an await.
    let (pending, terminals): (Vec<PendingRun>, Vec<TerminalTaskRun>) = {
        let schedule_store = ScheduleStore::open(store_path)?;
        let task_store = TaskStore::open(store_path)?;

        let terminals = sync_terminal_task_run_statuses(&schedule_store, &task_store, now)?;
        // Heartbeat/lease watchdog: interrupted tasks whose lease expired.
        if let Ok(expired) = task_store.expired_leases(now, 100) {
            for task_id in expired {
                if !task_store.interrupt_expired_lease(task_id, now)? {
                    continue;
                }
                let _ = bus.send(
                    EventEnvelope::new(
                        EventType::ProgressUpdate,
                        Some(serde_json::json!({
                            "task_id": task_id.to_string(),
                            "progress_pct": 0,
                            "message": "Task lease expired; marked interrupted for recovery."
                        })),
                    )
                    .with_correlation(task_id),
                );
            }
        }

        let _ = bus.send(EventEnvelope::new(
            EventType::SchedulerTick,
            Some(serde_json::json!({ "at": now.to_rfc3339() })),
        ));

        let enabled = schedule_store.list_enabled_schedules()?;
        let mut pending = Vec::new();
        for schedule in enabled {
            let slots = if schedule.rrule.trim().is_empty() {
                let Some(interval_secs) = schedule.interval_seconds else {
                    continue;
                };
                due_slots_interval(&schedule_store, &schedule, now, interval_secs)?
            } else {
                match due_slots_rrule(&schedule_store, &schedule, now) {
                    Ok(s) => s,
                    Err(e) => {
                        tracing::warn!(schedule_id = %schedule.id, error = %e, "Scheduler: RRULE parse failed, skipping schedule");
                        continue;
                    }
                }
            };
            let exceptions = schedule_store.get_exceptions_for_schedule(schedule.id)?;
            let tz_for_exceptions: RruleTz = chrono_tz::Tz::from_str(&schedule.timezone)
                .map(RruleTz::from)
                .unwrap_or(RruleTz::UTC);
            for planned_for in slots
                .into_iter()
                .take(MAX_CATCHUP)
            {
                let date=planned_for.with_timezone(&tz_for_exceptions).date_naive();
                if exceptions.iter().any(|e|e.type_==ScheduleExceptionType::Skip && e.date==date) {
                    schedule_store.record_resume_cursor(schedule.id,planned_for)?;
                    continue;
                }
                let dedup_key = format!("{}:{}", schedule.id, planned_for.timestamp());
                if schedule_store.dedup_key_exists(&dedup_key)? {
                    continue;
                }
                let task_id = Uuid::new_v4();
                let run_id = Uuid::new_v4();
                // Resolve the final message/session_id first so both `initial_message` (stored
                // on the Task) and the orchestrator payload use the same human-readable string.
                let (message, session_id) = execution_context(&schedule);
                let initial_message = Some(message.clone()).filter(|s| !s.is_empty());
                let task = Task {
                    id: task_id,
                    parent_task_id: None,
                    status: TaskStatus::Pending,
                    assigned_agent: "conversation".to_string(),
                    created_at: now,
                    updated_at: now,
                    initial_message,
                    studio_project_id: None,
                };
                task_store.insert(&task)?;
                let task_run = TaskRun {
                    id: run_id,
                    schedule_id: Some(schedule.id),
                    task_id,
                    status: TaskRunStatus::Queued,
                    planned_for,
                    started_at: None,
                    ended_at: None,
                    dedup_key: dedup_key.clone(),
                };
                schedule_store.insert_task_run(&task_run)?;
                if cfg!(feature="consumer-beta") && !schedule.rrule.trim().is_empty(){schedule_store.record_resume_cursor(schedule.id,now)?;}
                let data_dir = store_path
                    .parent()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("."));
                crate::lifecycle_hooks::fire_on_schedule_fire_async(&data_dir, schedule.id, task_id);
                let hook_payload = serde_json::json!({
                    "schedule_id": schedule.id.to_string(),
                    "task_id": task_id.to_string(),
                    "planned_for": planned_for.to_rfc3339(),
                    "dedup_key": dedup_key,
                });
                let hook_data_dir = data_dir.clone();
                let payload = hook_payload.to_string();
                tokio::task::spawn_blocking(move || {
                    crate::plugin_hook_bus::dispatch_hook_event(
                        &hook_data_dir,
                        "on_schedule_fire",
                        &payload,
                    );
                });
                let _ = bus.send(
                    EventEnvelope::new(
                        EventType::TaskRunCreated,
                        Some(serde_json::json!({
                            "task_run_id": run_id.to_string(),
                            "schedule_id": schedule.id.to_string(),
                            "task_id": task_id.to_string(),
                            "planned_for": planned_for.to_rfc3339(),
                            "dedup_key": dedup_key
                        })),
                    )
                    .with_correlation(task_id),
                );
                pending.push((run_id, task_id, message, session_id));
            }
        }
        (pending, terminals)
    };

    // Send to orchestrator (await) — no store references held.
    // Only track runs whose send succeeded so we don't mark failed sends as Running.
    let mut successful_run_ids: Vec<uuid::Uuid> = Vec::new();
    for (run_id, task_id, message, session_id) in &pending {
        if let Some(id) = session_id.strip_prefix(crate::temporal_chat::LOCAL_WATCH) {
            let result = match Uuid::parse_str(id) {
                Ok(watch) => crate::temporal_chat::run_local(store_path, watch, *run_id, *task_id, sessions, bus).await,
                Err(error) => Err(error.into()),
            };
            if let Err(error) = result {
                tracing::warn!(%run_id, %error, "Local search could not run");
                if let Err(error) = crate::temporal_chat::fail_local(store_path, *run_id, *task_id) {
                    tracing::warn!(%run_id, %error, "Local search outcome could not be recorded");
                }
            }
            continue;
        }
        if let Some(watch)=session_id.strip_prefix("consumer:watch:").and_then(|id|Uuid::parse_str(id).ok()) {
            let tasks=TaskStore::open(store_path)?;tasks.update_status(*task_id,TaskStatus::Running)?;tasks.update_assigned_agent(*task_id,"personal_watch")?;
            ScheduleStore::open(store_path)?.update_task_run_status(*run_id,TaskRunStatus::Running,Some(now),None)?;
            crate::consumer_watch::spawn(store_path.parent().unwrap_or(store_path).into(),store_path.clone(),*task_id,watch);
            continue;
        }
        match orch_tx
            .send(crate::agents::OrchestratorTask {
                task_id: *task_id,
                message: message.clone(),
                session_id: session_id.clone(),
                image_data_urls: None,
                execution_mode: None,
                preferred_task_type: None,
                incognito: false,
                omissions: Default::default(),
            })
            .await
        {
            Ok(()) => {
                successful_run_ids.push(*run_id);
            }
            Err(_) => {
                tracing::warn!(task_id = %task_id, "Scheduler: orchestrator channel closed");
            }
        }
    }

    // P6-B3: schedule exit/condition → wakeup subscriptions.
    for t in &terminals {
        crate::cron_watch::on_task_run_terminal(
            t.schedule_id,
            &t.schedule_name,
            t.task_id,
            t.task_run_id,
            &t.status,
        )
        .await;
    }
    let notify_completed: Vec<(Uuid, Uuid)> = terminals
        .into_iter()
        .filter(|t| t.status == TaskRunStatus::Completed)
        .map(|t| (t.schedule_id, t.task_id))
        .collect();

    // Reopen schedule_store only to mark successfully sent runs as Running.
    if !successful_run_ids.is_empty() {
        let schedule_store = ScheduleStore::open(store_path)?;
        for run_id in successful_run_ids {
            if let Err(e) = schedule_store.update_task_run_status(
                run_id,
                TaskRunStatus::Running,
                Some(now),
                None,
            ) {
                tracing::warn!(run_id = %run_id, error = %e, "Scheduler: failed to update task_run status to Running");
            }
        }
    }

    // Life layer: push completed schedule results to preferred channel (Telegram).
    if !notify_completed.is_empty() {
        let data_dir = store_path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let store_path = store_path.clone();
        for (schedule_id, task_id) in notify_completed {
            let data_dir = data_dir.clone();
            let store_path = store_path.clone();
            tokio::spawn(async move {
                crate::life_layer::maybe_notify_completed_schedule(
                    &data_dir,
                    &store_path,
                    schedule_id,
                    task_id,
                )
                .await;
            });
        }
    }

    Ok(())
}

/// Fire pending wakeups: inject orchestrator message into session (lighter than full schedule).
async fn process_due_wakeups(
    store_path: &PathBuf,
    orch_tx: &mpsc::Sender<OrchestratorTask>,
    bus: &crate::agents::EventBus,
    now: chrono::DateTime<Utc>,
    sessions: Option<&crate::memory::ShortTermStore>,
) -> anyhow::Result<()> {
    let path = store_path.clone();
    let tx = orch_tx.clone();
    let events = bus.clone();
    // Never hold the async runtime up while SQLite waits for a concurrent
    // writer. Claim due reminders before delivering to chat.
    let chat_available = sessions.is_some();
    let fired = tokio::task::spawn_blocking(move || {
        dispatch_wakeups(&path, &tx, &events, now, chat_available)
    })
    .await??;
    for reminder in fired {
        reminder.send(store_path, sessions, bus).await;
    }
    Ok(())
}

fn dispatch_wakeups(
    store_path: &std::path::Path,
    orch_tx: &mpsc::Sender<OrchestratorTask>,
    bus: &crate::agents::EventBus,
    now: chrono::DateTime<Utc>,
    chat_available: bool,
) -> anyhow::Result<Vec<crate::temporal_chat::ReminderDelivery>> {
    let mut store = WakeupStore::open(store_path)?;
    let mut fired = Vec::new();
    // Recover claims made before an interrupted delivery. Snapshot before
    // claiming new wakeups so each reminder is queued only once per scan.
    if chat_available {
        for id in store.pending_chat_deliveries()? {
            match crate::temporal_chat::ReminderDelivery::prepare(store_path, id) {
                Ok(delivery) if delivery.thread_only => fired.push(delivery),
                _ => tracing::warn!(wakeup_id=%id, "Waiting for chat delivery plan"),
            }
        }
    }
    let mut agent_fired = false;
    for w in store.list_pending_before(now)? {
        let consumer =
            cfg!(feature = "consumer-beta") || w.session_id.starts_with("consumer:reminder:");
        let agent = if consumer {
            None
        } else {
            // A full queue is retried on the next scan, without blocking
            // unrelated reminders or marking the wakeup as delivered.
            let Ok(permit) = orch_tx.try_reserve() else {
                tracing::debug!(wakeup_id=%w.id, "Wakeup deferred before claim");
                continue;
            };
            Some((permit, Uuid::new_v4()))
        };
        let delivery = if w.session_id.starts_with(crate::temporal_chat::REMINDER) {
            match crate::temporal_chat::ReminderDelivery::prepare(store_path, w.id) {
                Ok(delivery) => Some(delivery),
                Err(_) => {
                    tracing::warn!(wakeup_id=%w.id, "Chat reminder plan unavailable, retrying later");
                    continue;
                }
            }
        } else {
            None
        };
        let started = std::time::Instant::now();
        let result = match &agent {
            None if delivery.as_ref().is_some_and(|d| d.thread_only) => {
                if !chat_available {
                    continue;
                }
                store.claim_chat_only(w.id, now)
            }
            None => store.fire_notification(w.id, now),
            Some((_, task_id)) => store.fire_agent_notification(w.id, now, *task_id),
        };
        match result {
            Err(e) => {
                tracing::warn!(wakeup_id=%w.id,error=%e,"Wakeup failed, leaving pending for retry");
                continue;
            }
            Ok(false) => continue,
            Ok(true) => {}
        }
        tracing::debug!(wakeup_id=%w.id, agent=agent.is_some(), elapsed_ms=started.elapsed().as_millis() as u64, delay_ms=(now-w.fire_at).num_milliseconds(), "Wakeup persisted");
        let Some((permit, task_id)) = agent else {
            if let Some(delivery) = delivery {
                fired.push(delivery);
            }
            continue;
        };
        agent_fired = true;
        let msg = format!("[Agent wakeup] {}", w.message);
        permit.send(OrchestratorTask {
            task_id,
            message: msg.clone(),
            session_id: w.session_id.clone(),
            image_data_urls: None,
            execution_mode: None,
            preferred_task_type: None,
            incognito: false,
            omissions: Default::default(),
        });
        tracing::debug!(wakeup_id=%w.id, %task_id, "Wakeup enqueued");
        let _ = bus.send(
            EventEnvelope::new(
                EventType::ProgressUpdate,
                Some(serde_json::json!({
                    "task_id": task_id.to_string(),
                    "message": msg,
                    "session_id": w.session_id,
                    "wakeup_id": w.id.to_string()
                })),
            )
            .with_correlation(task_id),
        );
    }
    if agent_fired {
        if let Ok(store) = akasha_store::platform_extras::NotificationStore::open(store_path) {
            let _ = store.purge_older_than_days(30);
        }
    }
    Ok(fired)
}

/// Terminal schedule exits for Life layer notify + P6-B3 cron watch wakeups.
struct TerminalTaskRun {
    schedule_id: Uuid,
    task_id: Uuid,
    task_run_id: Uuid,
    status: TaskRunStatus,
    schedule_name: String,
}

/// Returns newly terminal (schedule, task) runs for Life layer notify and cron watch.
fn sync_terminal_task_run_statuses(
    schedule_store: &ScheduleStore,
    task_store: &TaskStore,
    now: chrono::DateTime<Utc>,
) -> anyhow::Result<Vec<TerminalTaskRun>> {
    let mut terminals = Vec::new();
    let task_runs = schedule_store.list_task_runs(None, 1_000)?;
    for run in task_runs {
        if run.status != TaskRunStatus::Running {
            continue;
        }
        let Some(task) = task_store.get(run.task_id)? else {
            continue;
        };
        let terminal_status = match task.status {
            TaskStatus::Completed => Some(TaskRunStatus::Completed),
            TaskStatus::Failed => Some(TaskRunStatus::Failed),
            TaskStatus::Cancelled => Some(TaskRunStatus::Cancelled),
            _ => None,
        };
        if let Some(status) = terminal_status {
            schedule_store.update_task_run_status(run.id, status.clone(), None, Some(now))?;
            if let Some(sid) = run.schedule_id {
                let schedule_name = schedule_store
                    .get_schedule(sid)?
                    .map(|s| s.name)
                    .unwrap_or_default();
                terminals.push(TerminalTaskRun {
                    schedule_id: sid,
                    task_id: run.task_id,
                    task_run_id: run.id,
                    status,
                    schedule_name,
                });
            }
        }
    }
    Ok(terminals)
}

/// Returns due slots from RRULE (iCal): occurrences between last run (or start_at) and now.
/// Bounded by MAX_CATCHUP at call site.
fn due_slots_rrule(
    schedule_store: &ScheduleStore,
    schedule: &Schedule,
    now: chrono::DateTime<Utc>,
) -> anyhow::Result<Vec<chrono::DateTime<Utc>>> {
    if let Some(end_at) = schedule.end_at {
        if end_at < now {
            return Ok(vec![]);
        }
    }
    let runs = schedule_store.list_task_runs(Some(schedule.id), 1)?;
    let last_planned = runs.into_iter().next().map(|r| r.planned_for);
    let mut after = last_planned.unwrap_or_else(|| schedule.start_at - Duration::seconds(1));
    if let Some(cursor)=schedule_store.resume_cursor(schedule.id)?{after=after.max(cursor);}
    let before = now + Duration::seconds(1);
    let chrono_tz = chrono_tz::Tz::from_str(&schedule.timezone)
        .map_err(|e| anyhow::anyhow!("invalid schedule timezone {}: {:?}", schedule.timezone, e))?;
    let tz: RruleTz = RruleTz::from(chrono_tz);
    let after_tz = after.with_timezone(&tz);
    let before_tz = before.with_timezone(&tz);
    let start_at_tz = schedule.start_at.with_timezone(&tz);
    // Use UTC format (Z suffix) for UTC-equivalent timezones, TZID format for all others.
    let tz_name = chrono_tz.name();
    let is_utc_equiv = matches!(tz_name, "UTC" | "Etc/UTC" | "Etc/GMT" | "GMT");
    let dtstart = if is_utc_equiv {
        format!("DTSTART:{}Z", schedule.start_at.format("%Y%m%dT%H%M%S"))
    } else {
        format!("DTSTART;TZID={}:{}", tz_name, start_at_tz.format("%Y%m%dT%H%M%S"))
    };
    let rrule_set_str = format!("{}\nRRULE:{}", dtstart, schedule.rrule.trim());
    let rrule_set: RRuleSet = rrule_set_str.parse().map_err(|e| anyhow::anyhow!("{:?}", e))?;
    let limit = (MAX_CATCHUP * 2).min(u16::MAX as usize) as u16;
    let result = rrule_set.after(after_tz).before(before_tz).all(limit);
    let slots: Vec<chrono::DateTime<Utc>> = result
        .dates
        .into_iter()
        .map(|dt| dt.with_timezone(&Utc))
        .filter(|dt| *dt <= now && *dt>after)
        .filter(|dt| schedule.end_at.map(|e| *dt <= e).unwrap_or(true))
        .take(MAX_CATCHUP)
        .collect();
    if cfg!(feature="consumer-beta") {
        if let Some(first)=slots.first(){let count=slots.len().saturating_sub(1)+usize::from(now-*first>Duration::minutes(1));schedule_store.record_missed_window(schedule.id,*first,now,count as u64,now,false)?;return Ok(vec![*first]);}
    }
    Ok(slots)
}

/// Returns all due slots (<= now) for interval-based schedules.
fn due_slots_interval(
    schedule_store: &ScheduleStore,
    schedule: &Schedule,
    now: chrono::DateTime<Utc>,
    interval_secs: u64,
) -> anyhow::Result<Vec<chrono::DateTime<Utc>>> {
    let interval_secs=i64::try_from(interval_secs).ok().filter(|seconds|*seconds>0).ok_or_else(||anyhow::anyhow!("schedule interval must be positive and representable"))?;
    if let Some(end_at) = schedule.end_at {
        if end_at < now {
            return Ok(vec![]);
        }
    }
    let runs = schedule_store.list_task_runs(Some(schedule.id), 1)?;
    let last_run = runs.into_iter().next();
    let base = last_run
        .as_ref()
        .map(|r| r.planned_for)
        .unwrap_or(schedule.start_at);
    if base > now {
        return Ok(vec![]);
    }
    let delta = Duration::seconds(interval_secs);
    // If there are existing runs, start from the slot after the last known run.
    // If there are no runs yet, the first candidate is start_at itself (the schedule's first
    // occurrence is at start_at, not start_at + delta).
    let mut first_candidate = if last_run.is_some() { base + delta } else { base };
    if let Some(cursor)=schedule_store.resume_cursor(schedule.id)? {
        if cursor>=first_candidate {
            let steps=(cursor-first_candidate).num_seconds()/interval_secs+1;
            let seconds=steps.checked_mul(interval_secs).ok_or_else(||anyhow::anyhow!("schedule cursor overflow"))?;
            let advance=Duration::try_seconds(seconds).ok_or_else(||anyhow::anyhow!("schedule cursor out of range"))?;
            first_candidate=first_candidate.checked_add_signed(advance).ok_or_else(||anyhow::anyhow!("schedule cursor date overflow"))?;
        }
    }
    if first_candidate>now {return Ok(vec![]);}
    let consumer_watch=schedule.channel_context.as_deref().is_some_and(|context|context.contains("consumer:watch:"));
    if cfg!(feature="consumer-beta")||consumer_watch {
        let missed=(now-first_candidate).num_seconds()/interval_secs;
        let latest=first_candidate+Duration::seconds(missed*interval_secs);
        let late=now-latest>Duration::minutes(1);let missed_count=missed+if late{1}else{0};
        schedule_store.record_missed(schedule.id,first_candidate,if late{latest}else{latest-delta},missed_count as u64,now)?;
        return Ok(vec![latest]);
    }
    let mut slots = Vec::new();
    let mut candidate = first_candidate;
    // Include slots up to and including now: a slot at exactly `now` is considered due.
    while candidate <= now && slots.len()<MAX_CATCHUP {
        slots.push(candidate);
        candidate = candidate + delta;
    }
    Ok(slots)
}

#[cfg(test)]
mod tests {
    use akasha_store::platform_extras::{NotificationStore, Wakeup};

    fn reminder(session: &str, at: chrono::DateTime<Utc>) -> Wakeup {
        Wakeup {
            id: Uuid::new_v4(),
            session_id: session.to_owned(),
            fire_at: at,
            message: session.to_owned(),
            status: "pending".into(),
            created_by_task_id: None,
            rrule: None,
            created_at: at,
        }
    }

    #[tokio::test]
    async fn wakeup_failure_rolls_back_without_blocking_others() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("wakeups.db");
        let store = WakeupStore::open(&path)?;
        let db = akasha_store::memory_protection::open_connection(&path)?;
        let notifications = NotificationStore::open(&path)?;
        let now = Utc::now();
        let bad = reminder("consumer:reminder:retry", now - Duration::minutes(2));
        let next = reminder("consumer:reminder:next", now);
        store.insert(&bad)?;
        store.insert(&next)?;
        // Fail after INSERT to exercise rollback. A malformed third record
        // must not abort the scan either.
        db.execute_batch(
            "CREATE TRIGGER fail_one BEFORE UPDATE ON wakeups
             WHEN OLD.session_id='consumer:reminder:retry'
             BEGIN SELECT RAISE(ABORT,'retry'); END;
             INSERT INTO wakeups(id,session_id,fire_at,message,created_at)
             VALUES('bad','invalid','0000','x','0000');",
        )?;
        let (tx, mut rx) = mpsc::channel(1);
        let (bus, _) = crate::agents::new_event_bus();
        process_due_wakeups(&path, &tx, &bus, now, None).await?;
        let pending = store.list_pending_before(now)?;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, bad.id);
        let first = notifications.list(false, 10)?;
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].id, next.id);
        db.execute_batch("DROP TRIGGER fail_one;")?;
        for _ in 0..2 {
            process_due_wakeups(&path, &tx, &bus, now, None).await?;
        }
        let all = notifications.list(false, 10)?;
        assert_eq!(all.len(), 2);
        assert!(all
            .iter()
            .any(|r| r.id == bad.id && r.type_ == "consumer_reminder_late"));
        assert!(rx.try_recv().is_err());
        Ok(())
    }

    #[cfg(not(feature = "consumer-beta"))]
    #[tokio::test]
    async fn full_agent_queue_defers_only_agent_wakeups() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("wakeups.db");
        let store = WakeupStore::open(&path)?;
        let now = Utc::now();
        store.insert(&reminder("agent", now - Duration::seconds(1)))?;
        store.insert(&reminder("consumer:reminder:user", now))?;
        let (tx, mut rx) = mpsc::channel(1);
        let (bus, _) = crate::agents::new_event_bus();
        let reserved = tx.try_reserve().unwrap();
        dispatch_wakeups(&path, &tx, &bus, now, false)?;
        let pending = store.list_pending_before(now)?;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].session_id, "agent");
        drop(reserved);
        dispatch_wakeups(&path, &tx, &bus, now, false)?;
        let task = rx.try_recv().unwrap();
        assert_eq!(task.session_id, "agent");
        dispatch_wakeups(&path, &tx, &bus, now, false)?;
        assert!(rx.try_recv().is_err());
        let all = NotificationStore::open(&path)?.list(false, 10)?;
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|r| r.task_id == Some(task.task_id)));
        Ok(())
    }

    #[test]
    fn manual_and_automatic_runs_resolve_the_same_message_and_session() {
        let now=chrono::Utc::now();let id=uuid::Uuid::new_v4();
        let mut schedule=akasha_store::Schedule{id,name:"Default task".into(),description:String::new(),enabled:true,timezone:"UTC".into(),rrule:"FREQ=HOURLY".into(),interval_seconds:None,start_at:now,end_at:None,channel_context:None,created_at:now,updated_at:now};
        assert_eq!(super::execution_context(&schedule),("Default task".into(),format!("schedule:{id}")));
        schedule.channel_context=Some(r#"{"message":"Reply SCHEDULE_OK","session_id":"original-session","created_by_task_id":"metadata-only"}"#.into());
        assert_eq!(super::execution_context(&schedule),("Reply SCHEDULE_OK".into(),"original-session".into()));
        schedule.channel_context=Some("Legacy plain prompt".into());
        assert_eq!(super::execution_context(&schedule).0,"Legacy plain prompt");
        schedule.channel_context=Some(r#""Legacy JSON string""#.into());
        assert_eq!(super::execution_context(&schedule).0,"Legacy JSON string");
    }
    use super::*;
    #[cfg(not(feature="consumer-beta"))]
    #[tokio::test]
    async fn hourly_catchup_advances_past_more_than_ten_skipped_occurrences() {
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("akasha.db");let store=ScheduleStore::open(&path).unwrap();let now=Utc::now();
        let start=(now.date_naive()-Duration::days(1)).and_hms_opt(0,0,0).unwrap().and_utc();let id=Uuid::new_v4();
        store.insert_schedule(&Schedule{id,name:"Synthetic hourly task".into(),description:String::new(),enabled:true,timezone:"UTC".into(),rrule:String::new(),interval_seconds:Some(3600),start_at:start,end_at:None,channel_context:None,created_at:now,updated_at:now}).unwrap();
        store.insert_exception(&akasha_store::ScheduleException{id:Uuid::new_v4(),schedule_id:id,type_:ScheduleExceptionType::Skip,date:start.date_naive(),override_payload:None}).unwrap();
        let (tx,mut rx)=mpsc::channel(16);let (bus,_)=crate::agents::new_event_bus();
        tick(&path,&tx,&bus).await.unwrap();assert!(rx.try_recv().is_err());
        tick(&path,&tx,&bus).await.unwrap();assert!(rx.try_recv().is_err());
        tick(&path,&tx,&bus).await.unwrap();assert!(rx.try_recv().is_ok());
        let runs=store.list_task_runs(Some(id),100).unwrap();assert!(!runs.is_empty());
        assert!(runs.iter().all(|run|run.planned_for.date_naive()>start.date_naive()));
        assert_eq!(runs.iter().map(|run|run.dedup_key.clone()).collect::<std::collections::HashSet<_>>().len(),runs.len());
    }
    #[cfg(feature="consumer-beta")]
    #[tokio::test]
    async fn skipped_rrule_occurrence_advances_without_losing_the_next_run() {
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("akasha.db");
        let store=ScheduleStore::open(&path).unwrap();let now=Utc::now();
        let start=(now.date_naive()-Duration::days(1)).and_hms_opt(0,0,0).unwrap().and_utc();
        let id=Uuid::new_v4();
        store.insert_schedule(&Schedule{id,name:"Synthetic recurring task".into(),description:String::new(),enabled:true,timezone:"UTC".into(),rrule:"FREQ=DAILY".into(),interval_seconds:None,start_at:start,end_at:None,channel_context:None,created_at:now,updated_at:now}).unwrap();
        store.insert_exception(&akasha_store::ScheduleException{id:Uuid::new_v4(),schedule_id:id,type_:ScheduleExceptionType::Skip,date:start.date_naive(),override_payload:None}).unwrap();
        let (tx,mut rx)=mpsc::channel(4);let (bus,_)=crate::agents::new_event_bus();
        tick(&path,&tx,&bus).await.unwrap();assert!(rx.try_recv().is_err());
        assert_eq!(store.resume_cursor(id).unwrap(),Some(start));
        tick(&path,&tx,&bus).await.unwrap();assert!(rx.try_recv().is_ok());
        assert_eq!(store.list_task_runs(Some(id),10).unwrap().len(),1);
        tick(&path,&tx,&bus).await.unwrap();assert!(rx.try_recv().is_err());
        assert_eq!(store.list_task_runs(Some(id),10).unwrap().len(),1);
    }
    use tempfile::NamedTempFile;
    #[cfg(feature="consumer-beta")]
    #[test]fn rrule_resume_cursor_prevents_replaying_the_offline_backlog(){
        let db=NamedTempFile::new().unwrap();let store=ScheduleStore::open(db.path()).unwrap();let now=Utc::now();let schedule=Schedule{id:Uuid::new_v4(),name:"Récurrence synthétique".into(),description:String::new(),enabled:true,timezone:"UTC".into(),rrule:"FREQ=DAILY".into(),interval_seconds:None,start_at:now-Duration::days(40),end_at:None,channel_context:None,created_at:now,updated_at:now};store.insert_schedule(&schedule).unwrap();assert_eq!(due_slots_rrule(&store,&schedule,now).unwrap().len(),1);store.record_resume_cursor(schedule.id,now).unwrap();assert!(due_slots_rrule(&store,&schedule,now).unwrap().is_empty());assert!(store.missed(schedule.id).unwrap().unwrap()["count"].as_u64().unwrap()>0);
    }

    #[test]
    fn personal_watch_resumes_once_after_many_missed_deadlines() {
        let db=NamedTempFile::new().unwrap();let store=ScheduleStore::open(db.path()).unwrap();let now=Utc::now();let id=Uuid::new_v4();
        let schedule=Schedule{id,name:"Veille synthétique".into(),description:String::new(),enabled:true,timezone:"Europe/Paris".into(),rrule:String::new(),interval_seconds:Some(86400),start_at:now-Duration::days(24),end_at:None,channel_context:Some(format!("consumer:watch:{id}")),created_at:now,updated_at:now};
        store.insert_schedule(&schedule).unwrap();let slots=due_slots_interval(&store,&schedule,now,86400).unwrap();assert_eq!(slots,vec![now]);assert_eq!(store.missed(id).unwrap().unwrap()["count"],24);
        store.insert_task_run(&TaskRun{id:Uuid::new_v4(),schedule_id:Some(id),task_id:Uuid::new_v4(),status:TaskRunStatus::Completed,planned_for:slots[0],started_at:Some(now),ended_at:Some(now),dedup_key:"resume-synthetic".into()}).unwrap();
        assert!(due_slots_interval(&store,&schedule,now,86400).unwrap().is_empty());assert!(due_slots_interval(&store,&schedule,now,0).is_err());
    }

    #[test]
    fn sync_terminal_task_run_statuses_marks_completed_runs() {
        let db = NamedTempFile::new().expect("temp db");
        let schedule_store = ScheduleStore::open(db.path()).expect("open schedule store");
        let task_store = TaskStore::open(db.path()).expect("open task store");
        let now = Utc::now();

        let task_id = Uuid::new_v4();
        task_store
            .insert(&Task {
                id: task_id,
                parent_task_id: None,
                status: TaskStatus::Completed,
                assigned_agent: "conversation".to_string(),
                created_at: now,
                updated_at: now,
                initial_message: None,
                studio_project_id: None,
            })
            .expect("insert task");

        let run_id = Uuid::new_v4();
        schedule_store
            .insert_task_run(&TaskRun {
                id: run_id,
                schedule_id: Some(Uuid::new_v4()),
                task_id,
                status: TaskRunStatus::Running,
                planned_for: now,
                started_at: Some(now),
                ended_at: None,
                dedup_key: "dedup".to_string(),
            })
            .expect("insert task run");

        sync_terminal_task_run_statuses(&schedule_store, &task_store, now).expect("sync task runs");

        let updated_run = schedule_store
            .get_task_run(run_id)
            .expect("get task run")
            .expect("task run exists");
        assert_eq!(updated_run.status, TaskRunStatus::Completed);
        assert_eq!(updated_run.ended_at, Some(now));
    }
}
