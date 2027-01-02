//! First-party chat scheduling. Record a proposal, then confirm exactly that
//! proposal. Never ask a language model to guess a delay or to execute the
//! original user instruction again at delivery time.
use crate::agents::EventBus;
use crate::temporal_request::{self as request, Intent, Kind, Target, When};
use akasha_store::{
    platform_extras::{Wakeup, WakeupStore},
    Schedule, ScheduleStore, TaskRunStatus, TaskStatus, TaskStore,
};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use uuid::Uuid;

pub(super) const ROUTE: &str = "chat_time";
pub(super) const LOCAL_WATCH: &str = "chat:local_watch:";
pub(super) const REMINDER: &str = "consumer:reminder:chat:";

#[derive(Debug, Serialize, Deserialize)]
struct Plan {
    id: Uuid,
    session: String,
    original: String,
    topic: String,
    first: DateTime<Utc>,
    zone: String,
    rule: Option<String>,
    local: bool,
    #[serde(default)]
    thread_only: bool,
}

impl Plan {
    fn new(id: Uuid, session: &str, text: &str, when: When, now: DateTime<Utc>) -> Result<Self> {
        let thread_only = request::requires_thread(text);
        ensure!(
            !session.trim().is_empty() || !thread_only,
            "Une conversation est nécessaire pour cette destination."
        );
        let topic = request::topic(text);
        ensure!(
            !topic.trim().is_empty() && topic.chars().count() <= 500,
            "Objet absent ou trop long."
        );
        let (first, zone, rule) = match when {
            When::After(secs) => {
                let delta = Duration::try_seconds(secs.try_into()?).context("Durée invalide")?;
                (
                    now.checked_add_signed(delta).context("Délai invalide")?,
                    "UTC".to_owned(),
                    None,
                )
            }
            When::Daily {
                hour,
                minute,
                timezone,
                tomorrow,
            } => {
                let zone = timezone
                    .or_else(|| std::env::var("TZ").ok())
                    .or_else(|| iana_time_zone::get_timezone().ok())
                    .context("Fuseau manquant")?;
                let tz = zone.parse::<chrono_tz::Tz>()?;
                let first = request::first_daily(now, tz, hour, minute, tomorrow)
                    .context("Heure locale ambiguë ou inexistante")?;
                (
                    first,
                    zone,
                    Some(crate::life_layer::daily_rrule(hour, minute)),
                )
            }
        };
        ensure!(first > now, "Échéance passée");
        Ok(Self {
            id,
            session: session.to_owned(),
            original: text.to_owned(),
            topic,
            first,
            zone,
            rule,
            local: request::local_only(text),
            thread_only,
        })
    }
    fn kind(&self) -> Kind {
        if self.rule.is_some() {
            Kind::Daily
        } else {
            Kind::Reminder
        }
    }
    fn timing(&self) -> String {
        let tz = self.zone.parse::<chrono_tz::Tz>().unwrap_or(chrono_tz::UTC);
        let first = self.first.with_timezone(&tz);
        if self.rule.is_some() {
            format!(
                "Recherche quotidienne à {} ({}) à partir du {}",
                first.format("%H:%M"),
                self.zone,
                first.format("%d/%m/%Y")
            )
        } else {
            format!(
                "Rappel unique le {} UTC",
                first.format("%d/%m/%Y à %H:%M:%S")
            )
        }
    }
    fn preview(&self) -> Value {
        let local = self
            .first
            .with_timezone(&self.zone.parse::<chrono_tz::Tz>().unwrap_or(chrono_tz::UTC));
        json!({"name":self.topic, "description":self.timing(), "message":self.topic, "timezone":self.zone,
          "rrule":self.rule.as_deref().unwrap_or_default(), "start_at":self.first, "interval_seconds":Value::Null,
          "hour_local":local.format("%H").to_string().parse::<u32>().ok(),
          "minute_local":local.format("%M").to_string().parse::<u32>().ok(),
          "kind":if self.rule.is_none() {"once"} else {"daily"}, "local_only":self.local, "confidence":1.0})
    }

    fn install(&self, tx: &Connection, now: DateTime<Utc>) -> Result<()> {
        ensure!(now < self.first, "Échéance dépassée");
        if let Some(rule) = &self.rule {
            ensure!(
                self.local,
                "Une veille externe nécessite des sources et une autorisation"
            );
            ScheduleStore::insert_on(
                tx,
                &Schedule {
                    id: self.id,
                    name: format!("Recherche locale — {}", self.topic),
                    description: self.timing(),
                    timezone: self.zone.clone(),
                    rrule: rule.clone(),
                    interval_seconds: None,
                    start_at: self.first,
                    end_at: None,
                    enabled: true,
                    created_at: now,
                    updated_at: now,
                    channel_context: Some(
                        json!({"source":ROUTE,"session_id":format!("{LOCAL_WATCH}{}",self.id),
                    "message":"Recherche locale planifiée"})
                        .to_string(),
                    ),
                },
            )?;
        } else {
            WakeupStore::insert_on(
                tx,
                &Wakeup {
                    id: self.id,
                    session_id: format!("{REMINDER}{}", self.id),
                    fire_at: self.first,
                    message: self.topic.clone(),
                    status: "pending".into(),
                    created_by_task_id: Some(self.id),
                    created_at: now,
                    rrule: None,
                },
            )?;
        }
        Ok(())
    }
}

fn database(path: &Path) -> Result<Connection> {
    WakeupStore::open(path)?;
    ScheduleStore::open(path)?;
    let conn = akasha_store::memory_protection::open_connection(path)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_plans(
        id TEXT PRIMARY KEY, session TEXT NOT NULL, payload TEXT NOT NULL,
        expires INTEGER NOT NULL, active INTEGER NOT NULL DEFAULT 0);
        CREATE UNIQUE INDEX IF NOT EXISTS chat_proposal ON chat_plans(session) WHERE active=0;",
    )?;
    Ok(conn)
}

// At routing time the new task does not exist yet. At confirmation time
// exclude only that task, and recheck ownership under the write lock.
fn proposed(
    c: &Connection,
    session: &str,
    now: DateTime<Utc>,
    current: Option<Uuid>,
) -> Result<Option<Plan>> {
    let raw: Option<String> = c
        .query_row(
            "SELECT payload FROM chat_plans WHERE session=?1 AND active=0 AND expires>?2
             AND id=(
                SELECT CASE WHEN t.status='completed' THEN t.id END
                FROM tasks t JOIN task_events e ON t.id=e.task_id
                WHERE e.event_type='session_bound' AND json_extract(e.payload_json,'$.session_id')=?1
                AND (?3 IS NULL OR t.id<>?3) ORDER BY t.rowid DESC LIMIT 1
             )",
            params![session, now.timestamp(), current.map(|id| id.to_string())],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
}

pub(super) fn route(path: &Path, session: &str, text: &str) -> bool {
    match request::parse(text) {
        None => false,
        Some(Intent::Confirm) => {
            if request::temporal_confirmation(text) {
                return true;
            }
            // A bare assent may be for a more recent, unrelated exchange.
            let now = Utc::now();
            path.is_file()
                && akasha_store::memory_protection::open_connection(path)
                    .and_then(|c| proposed(&c, session, now, None))
                    .ok()
                    .flatten()
                    .is_some_and(|p| p.first > now && request::confirms(text, &p.original))
        }
        Some(_) => true,
    }
}

fn status(c: &Connection, session: &str, kind: Kind, now: DateTime<Utc>) -> Result<String> {
    let reminder = kind == Kind::Reminder;
    let (active, pending): (usize, usize) = c.query_row(
        "SELECT COUNT(CASE WHEN p.active=1 AND (
                 EXISTS(SELECT 1 FROM wakeups w WHERE w.id=p.id AND w.status='pending')
              OR EXISTS(SELECT 1 FROM schedules s WHERE s.id=p.id AND s.enabled=1))
                THEN 1 END),
                COUNT(CASE WHEN p.active=0 AND p.expires>?3 THEN 1 END)
         FROM chat_plans p WHERE p.session=?1 AND (json_extract(p.payload,'$.rule') IS NULL)=?2",
        params![session, reminder, now.timestamp()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let label = if reminder { "rappel" } else { "veille" };
    Ok(match (active, pending) {
        (0, 0) if reminder => "Aucun rappel programmé dans cette conversation.".into(),
        (0, 0) => "Aucune veille active dans cette conversation.".into(),
        (0, _) => {
            format!("La proposition de {label} dans cette conversation n’est pas enregistrée.")
        }
        (1, 0) if reminder => "Oui, un rappel est programmé dans cette conversation.".into(),
        (1, 0) => "Oui, une veille est programmée dans cette conversation.".into(),
        _ => format!("Plusieurs demandes de {label} dans cette conversation. Précisez le sujet."),
    })
}

fn allowed(path: &Path) -> bool {
    let file = path.parent().unwrap_or(path).join("tools_policy.yaml");
    !file.exists()
        || akasha_tools::ToolsPolicy::load_from_path(&file)
            .is_ok_and(|p| p.can_use_tool("schedule_task"))
}

fn cancel(c: &Connection, session: &str, targets: &[Target]) -> Result<String> {
    // Only named, unambiguous tasks from this local API profile can cross
    // conversations. Unqualified requests stay in the originating thread.
    let mut stmt = c.prepare(
        "SELECT payload FROM chat_plans p WHERE
        (active=0 AND session=?1) OR (active=1 AND (
        EXISTS(SELECT 1 FROM wakeups w WHERE w.id=p.id AND w.status='pending') OR
        EXISTS(SELECT 1 FROM schedules s WHERE s.id=p.id AND s.enabled=1)))",
    )?;
    let plans = stmt
        .query_map([session], |r| r.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str::<Plan>(&row?)?))
        .collect::<Result<Vec<_>>>()?;
    let mut ids = std::collections::BTreeSet::new();
    let mut missing = 0;
    for t in targets {
        let mut matched = plans.iter().filter(|p| {
            (p.session == session || !t.terms.is_empty())
                && request::matches_target(t, p.kind(), &p.original)
        });
        if let Some(p) = matched.next() {
            if matched.next().is_some() {
                return Ok(
                    "Plusieurs tâches correspondent. Précisez le sujet avant l’annulation.".into(),
                );
            }
            ids.insert(p.id.to_string());
        } else {
            missing += 1;
        }
    }
    for id in &ids {
        c.execute("DELETE FROM wakeups WHERE id=?1 AND status='pending'", [id])?;
        c.execute(
            "UPDATE schedules SET enabled=0, updated_at=?2 WHERE id=?1 AND enabled=1",
            params![id, Utc::now().to_rfc3339()],
        )?;
        c.execute("DELETE FROM chat_plans WHERE id=?1", [id])?;
    }
    Ok(format!(
        "Annulations effectuées — {}. Demandes sans correspondance — {}.",
        ids.len(),
        missing
    ))
}

fn handle(
    path: &Path,
    id: Uuid,
    session: &str,
    text: &str,
    intent: Intent,
    now: DateTime<Utc>,
) -> Result<String> {
    let mut db = database(path)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if !matches!(intent, Intent::Status(_)) {
        tx.execute(
            "DELETE FROM chat_plans WHERE active=0 AND expires<=?",
            [now.timestamp()],
        )?;
    }
    let answer = match intent {
        Intent::Status(kind) => status(&tx, session, kind, now)?,
        Intent::Cancel(targets) => cancel(&tx, session, &targets)?,
        Intent::Clarify(message) => message,
        Intent::Create(when) => {
            tx.execute(
                "DELETE FROM chat_plans WHERE session=? AND active=0",
                [session],
            )?;
            let plan = Plan::new(id, session, text, when, now)?;
            if plan.rule.is_some() && !plan.local {
                "Pour une recherche en ligne, choisissez les sources et autorisez le moteur dans Veilles. Aucune recherche programmée.".to_owned()
            } else if !allowed(path) {
                "La planification est désactivée pour ce profil.".to_owned()
            } else {
                tx.execute(
                    "INSERT INTO chat_plans(id,session,payload,expires) VALUES (?,?,?,?)",
                    params![
                        id.to_string(),
                        session,
                        serde_json::to_string(&plan)?,
                        (now + Duration::minutes(10)).timestamp()
                    ],
                )?;
                let channel = if plan.rule.is_some() {
                    "Uniquement dans les documents locaux importés. "
                } else {
                    ""
                };
                format!(
                    "{} — {}. {channel}Confirmez-vous la programmation dans cette conversation ?",
                    plan.timing(),
                    plan.topic
                )
            }
        }
        Intent::Confirm => {
            let Some(plan) = proposed(&tx, session, now, Some(id))? else {
                return Ok(
                    "Aucune proposition en attente dans cette conversation. Je n’ai rien ajouté."
                        .into(),
                );
            };
            if !request::confirms(text, &plan.original) || !allowed(path) {
                return Ok("La confirmation ne correspond pas à la proposition ou la planification est désactivée. Aucune tâche ajoutée.".into());
            }
            if now >= plan.first {
                return Ok("L’échéance est passée. Précisez une nouvelle heure.".into());
            }
            plan.install(&tx, now)?;
            ensure!(
                tx.execute(
                    "UPDATE chat_plans SET active=1 WHERE id=? AND active=0",
                    [plan.id.to_string()]
                )? == 1
            );
            let channel = if plan.rule.is_some() {
                " Les résultats seront limités aux documents importés disponibles."
            } else {
                ""
            };
            format!(
                "Programmation enregistrée dans ce fil. {} — {}.{}",
                plan.timing(),
                plan.topic,
                channel
            )
        }
    };
    tx.commit()?;
    Ok(answer)
}

pub(super) fn reply(
    path: &Path,
    id: Uuid,
    session: &str,
    text: &str,
    privacy: &crate::inline_reply::privacy::Privacy,
) -> Option<String> {
    let intent = request::parse(text)?;
    let store = TaskStore::open(path).ok()?;
    if !store.get_events(id).ok()?.iter().any(|e| {
        e.event_type == crate::short_answer::ROUTE_EVENT
            && e.payload.as_ref().is_some_and(|p| p["reason"] == ROUTE)
    }) {
        return None;
    }
    if privacy.contains(text) {
        return Some("Une donnée réservée ne peut pas être enregistrée dans une tâche.".into());
    }
    let now = store.get(id).ok()??.created_at;
    Some(handle(path,id,session,text,intent,now).unwrap_or_else(|_|"Impossible de valider la programmation. Vérifiez le sujet, l’heure et le fuseau. Aucune modification enregistrée.".into()))
}

// Keep the legacy life packs for their own commands. A relative reminder
// must never be silently converted into a daily pack by the NL endpoint.
pub(super) fn from_nl(path: &Path, text: &str, commit: bool) -> Option<String> {
    use crate::api_http::json_response;
    let intent = request::parse(text)?;
    let result = (|| -> Result<Value> {
        let Intent::Create(when) = intent else {
            anyhow::bail!("Précisez la demande et une échéance.")
        };
        let now = Utc::now();
        let id = Uuid::new_v4();
        let plan = Plan::new(id, "", text, when, now)?;
        let mut result = json!({"preview":plan.preview(),"committed":false});
        if commit {
            ensure!(allowed(path));
            let mut db = database(path)?;
            let tx = db.transaction()?;
            plan.install(&tx, now)?;
            tx.execute(
                "INSERT INTO chat_plans(id,session,payload,expires,active) VALUES (?,'',?,0,1)",
                params![id.to_string(), serde_json::to_string(&plan)?],
            )?;
            tx.commit()?;
            result["committed"] = true.into();
            result[if plan.rule.is_none() {
                "wakeup_id"
            } else {
                "schedule_id"
            }] = id.to_string().into();
        }
        Ok(result)
    })();
    Some(match result {
        Ok(v)=>json_response(if commit {"201 Created"}else{"200 OK"},&v.to_string()),
        Err(_)=>json_response("400 Bad Request",&json!({"error":"schedule_not_confirmed","detail":"Vérifiez la date, le fuseau et les autorisations de la source."}).to_string()),
    })
}

fn active_plan(path: &Path, id: Uuid) -> Result<Plan> {
    let db = akasha_store::memory_protection::open_connection(path)?;
    let body: String = db.query_row(
        "SELECT payload FROM chat_plans WHERE id=? AND active=1",
        [id.to_string()],
        |r| r.get(0),
    )?;
    serde_json::from_str(&body).map_err(Into::into)
}

async fn deliver(
    memory: Option<&crate::memory::ShortTermStore>,
    bus: &EventBus,
    session: &str,
    id: Uuid,
    message: String,
) -> bool {
    if let Some(memory) = memory.filter(|_| !session.is_empty()) {
        // The global stream carries only a hint. Clients fetch the exact
        // turn from the active session after it is visible in history.
        if !memory.append_delivery(session, message, id).await {
            return false;
        }
        let _ = bus.send(akasha_core::EventEnvelope::new(
            akasha_core::EventType::ChatDelivery,
            Some(json!({"session_id": session, "delivery_id": id})),
        ));
        return true;
    }
    false
}

/// Read the destination before consuming a wakeup. A transient lookup
/// failure must leave the reminder pending for a subsequent scheduler tick.
pub(super) struct ReminderDelivery {
    pub(super) thread_only: bool,
    id: Uuid,
    session: String,
    topic: String,
}

impl ReminderDelivery {
    pub(super) fn prepare(path: &Path, id: Uuid) -> Result<Self> {
        let plan = active_plan(path, id)?;
        ensure!(plan.id == id && plan.rule.is_none());
        ensure!(!plan.thread_only || !plan.session.trim().is_empty());
        Ok(Self {
            thread_only: plan.thread_only,
            id,
            session: plan.session,
            topic: plan.topic,
        })
    }

    pub(super) async fn send(
        self,
        path: &Path,
        memory: Option<&crate::memory::ShortTermStore>,
        bus: &EventBus,
    ) {
        let delivered = deliver(
            memory,
            bus,
            &self.session,
            self.id,
            format!("Rappel — {}", self.topic),
        )
        .await;
        if self.thread_only && !delivered {
            return;
        }
        if let Err(err) = self.acknowledge(path) {
            tracing::warn!(wakeup_id=%self.id, error=%err, "Reminder acknowledgement failed");
        }
    }

    fn acknowledge(&self, path: &Path) -> Result<()> {
        let mut db = akasha_store::memory_protection::open_connection(path)?;
        let tx = db.transaction()?;
        if self.thread_only {
            tx.execute(
                "DELETE FROM pending_chat_deliveries WHERE id=?",
                [self.id.to_string()],
            )?;
        }
        tx.execute("DELETE FROM chat_plans WHERE id=?", [self.id.to_string()])?;
        tx.commit()?;
        Ok(())
    }
}

// An hour, a city or a word in the request is not a document grant.
// Only a complete, explicitly named source can be read.
fn source(topic: &str) -> Option<(&str, &str)> {
    static SOURCE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\s+(?:dans|depuis|parmi)\s+(?:(?:le|la|les|mon|ma)\s+)?(?:(?:fichier|document)\s+(?:local\s+)?)?").unwrap()
    });
    static NEGATED: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(?:pas|ni|sauf|sans|exclus?|jamais|hormis|évite|non)\b").unwrap()
    });
    let mut markers = SOURCE.find_iter(topic);
    let at = markers.next()?;
    if markers.next().is_some() || NEGATED.is_match(topic) {
        return None;
    }
    let query = topic[..at.start()].trim();
    let name = topic[at.end()..].trim_matches([' ', '«', '»', '"']);
    (!name.is_empty() && !query.is_empty()).then_some((query, name))
}

fn words(text: &str) -> std::collections::BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| {
            w.chars().count() >= 3
                && !matches!(
                    w.to_lowercase().as_str(),
                    "les" | "des" | "une" | "aux" | "pour" | "sur" | "dans" | "avec"
                )
        })
        .map(str::to_lowercase)
        .collect()
}

// The local route never enters an agent/tool loop. Only read an imported
// document named by the user. Match its title separately from the query;
// abstain on ambiguous sources rather than summarising an unrelated file.
fn local_digest(root: &Path, plan: &Plan) -> Result<String> {
    let rag = crate::user_rag::UserRagStore::new(root);
    let Some((query, name)) = source(&plan.topic) else {
        return Ok(
            "Aucune source locale identifiée. Indiquez le titre complet du document importé."
                .into(),
        );
    };
    let docs = rag
        .list_documents()?
        .into_iter()
        .filter_map(|doc| {
            let stem = Path::new(&doc.name).file_stem()?.to_str()?;
            (stem.to_lowercase() == name.to_lowercase()
                || doc.name.to_lowercase() == name.to_lowercase())
            .then_some(doc)
        })
        .collect::<Vec<_>>();
    let Some(doc) = docs.first() else {
        return Ok("Recherche locale terminée. Aucune source nommée correspondante parmi les documents importés.".into());
    };
    if docs.len() > 1 {
        return Ok(
            "Plusieurs documents locaux correspondent à la source. Précisez le titre.".into(),
        );
    }
    let terms = words(query);
    let mut matches = Vec::new();
    for passage in rag.passages(&doc.id)? {
        for line in passage
            .content
            .split_terminator(['.', '!', '?', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let hits = words(line)
                .iter()
                .filter(|word| terms.contains(*word))
                .count();
            if hits > 0 {
                matches.push((hits, line.chars().take(240).collect::<String>()));
            }
        }
    }
    matches.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    let mut summary = vec![];
    for (_, line) in matches {
        if !summary.contains(&line) {
            summary.push(line);
        }
        if summary.len() == 3 {
            break;
        }
    }
    let name = crate::document_conversation::markdown_text(&doc.name);
    if summary.is_empty() {
        return Ok(format!(
            "Recherche locale dans {name}. Aucun extrait pertinent trouvé."
        ));
    }
    let body = summary
        .iter()
        .map(|s| format!("> {}", crate::document_conversation::markdown_text(s)))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(format!("Extraits de {name}\n{body}"))
}

fn record_local_run(
    path: &Path,
    run: Uuid,
    status: TaskStatus,
    started: Option<DateTime<Utc>>,
) -> Result<()> {
    let terminal = match status {
        TaskStatus::Completed => TaskRunStatus::Completed,
        TaskStatus::Failed => TaskRunStatus::Failed,
        TaskStatus::Cancelled => TaskRunStatus::Cancelled,
        // A paused or already running task still owns its state.
        _ => return Ok(()),
    };
    ScheduleStore::open(path)?.update_task_run_status(run, terminal, started, Some(Utc::now()))
}

pub(super) fn fail_local(path: &Path, run: Uuid, task: Uuid) -> Result<()> {
    let store = TaskStore::for_task(path, task)?;
    store.transition_if(
        task,
        &[TaskStatus::Pending, TaskStatus::Queued, TaskStatus::Running],
        TaskStatus::Failed,
    )?;
    let actual = store.get(task)?.context("missing local task")?.status;
    record_local_run(path, run, actual, None)
}

pub(super) async fn run_local(
    path: &Path,
    watch: Uuid,
    run: Uuid,
    task: Uuid,
    memory: Option<&crate::memory::ShortTermStore>,
    bus: &EventBus,
) -> Result<()> {
    let now = Utc::now();
    {
        let store = TaskStore::for_task(path, task)?;
        if !store.transition_if(
            task,
            &[TaskStatus::Pending, TaskStatus::Queued],
            TaskStatus::Running,
        )? {
            let actual = store.get(task)?.context("missing local task")?.status;
            return record_local_run(path, run, actual, None);
        }
    }
    let file = path.to_owned();
    let result = tokio::task::spawn_blocking(move || -> Result<(String, String)> {
        let plan = active_plan(&file, watch)?;
        ensure!(plan.local && plan.rule.is_some() && allowed(&file));
        let found = local_digest(file.parent().unwrap_or(&file), &plan)?;
        let schedule = ScheduleStore::open(&file)?;
        ensure!(schedule.get_schedule(watch)?.is_some_and(|s| s.enabled));
        ensure!(schedule
            .get_task_run(run)?
            .is_some_and(|r| r.schedule_id == Some(watch) && r.task_id == task));
        Ok((plan.session, found))
    })
    .await?;
    finish_local(path, run, task, now, result, memory, bus).await
}

async fn finish_local(
    path: &Path,
    run: Uuid,
    task: Uuid,
    started: DateTime<Utc>,
    result: Result<(String, String)>,
    memory: Option<&crate::memory::ShortTermStore>,
    bus: &EventBus,
) -> Result<()> {
    let (proposed, session, message) = match result {
        Ok((session, report)) => (TaskStatus::Completed, Some(session), report),
        Err(_) => (
            TaskStatus::Failed,
            None,
            "Recherche locale indisponible ou annulée.".to_owned(),
        ),
    };
    // A concurrent cancellation can win while the document is being read.
    // Publish only after committing the outcome, using the status that won.
    let (actual, _) = TaskStore::for_task(path, task)?.finalize_outcome(
        task,
        proposed,
        json!({"response":message,"model_turns":0}),
    )?;
    let deliverable = actual == TaskStatus::Completed;
    record_local_run(path, run, actual, Some(started))?;
    if let Some(session) = session.filter(|_| deliverable) {
        deliver(memory, bus, &session, run, message).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::ShortTermStore;
    use crate::user_rag::UserRagStore;
    use akasha_store::{Task, TaskRun};
    fn bind(db: &TaskStore, session: &str, text: &str, at: DateTime<Utc>) -> Uuid {
        let id = Uuid::new_v4();
        db.insert(&Task {
            id,
            parent_task_id: None,
            status: TaskStatus::Running,
            assigned_agent: "conversation".into(),
            created_at: at,
            updated_at: at,
            initial_message: Some(text.into()),
            studio_project_id: None,
        })
        .unwrap();
        db.insert_event(
            id,
            "session_bound",
            Some(&json!({"session_id":session})),
            &at.to_rfc3339(),
        )
        .unwrap();
        id
    }

    fn say(path: &Path, session: &str, text: &str, at: DateTime<Utc>) -> String {
        let db = TaskStore::open(path).unwrap();
        let id = bind(&db, session, text, at);
        let reply = handle(
            path,
            id,
            session,
            text,
            request::parse(text).expect(text),
            at,
        )
        .unwrap();
        db.update_status(id, TaskStatus::Completed).unwrap();
        reply
    }

    #[test]
    fn thread_delivery_requires_a_bound_session_even_for_preview() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        for text in [
            "Dans 10 minutes, préviens-moi de partir. Une seule alerte, ici uniquement.",
            "Dans 10 minutes, préviens-moi de partir dans cette conversation.",
            "Rappelle-moi dans 15 minutes de sortir dans cette discussion.",
        ] {
            assert!(matches!(request::parse(text), Some(Intent::Create(_))));

            assert!(
                Plan::new(Uuid::new_v4(), "thread", text, When::After(600), Utc::now()).is_ok()
            );
            for commit in [false, true] {
                let response = from_nl(&path, text, commit).unwrap();
                assert!(response.contains("400 Bad Request"), "{response}");
                assert!(!path.exists());
            }
        }
    }

    #[test]
    fn sources_require_an_explicit_title_and_scope() {
        assert_eq!(
            source("les vagues dans le document local Ponant"),
            Some(("les vagues", "Ponant"))
        );
        assert!(source("les vagues à 10 h heure de Lima").is_none());
        assert!(source("les vagues mais pas dans la gazette").is_none());
        assert!(source("les vagues dans le rapport ou dans le guide").is_none());
    }
    #[test]
    fn only_the_last_exchange_can_route_a_bare_assent() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let now = Utc::now();
        let db = TaskStore::open(&path)?;
        assert!(!route(&path, "a", "oui"));
        say(&path, "a", "Dans 1 heure, rappelle-moi de partir.", now);
        let other = bind(&db, "b", "Bonjour.", now);
        db.update_status(other, TaskStatus::Completed)?;
        assert!(!route(&path, "b", "oui"));
        assert!(!route(&path, "a", "Je confirme mon achat."));
        for text in ["oui", "ok", "je confirme"] {
            assert!(route(&path, "a", text));
        }
        let recent = bind(&db, "a", "Propose une autre idée.", now);
        assert!(!route(&path, "a", "oui"));
        db.update_status(recent, TaskStatus::Completed)?;
        for text in ["oui", "ok", "je confirme"] {
            assert!(!route(&path, "a", text));
        }
        // A task already routed before the intervening request cannot
        // install the proposal after losing ownership of the session.
        say(&path, "a", "Oui.", now);
        assert!(WakeupStore::open(&path)?.list_all()?.is_empty());
        Ok(())
    }

    #[test]
    fn status_reads_live_state_in_the_current_thread_without_confirming() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let now = Utc::now();
        let question = "As-tu enregistré ce rappel ?";
        let reminder = "Dans 1 heure, rappelle-moi de partir.";
        assert!(route(&path, "a", question));
        assert!(say(&path, "a", question, now).contains("Aucun rappel"));
        say(&path, "a", reminder, now);
        assert!(say(&path, "a", question, now).contains("pas enregistrée"));
        assert!(WakeupStore::open(&path)?.list_all()?.is_empty());
        say(&path, "a", reminder, now);
        say(&path, "a", "Je confirme.", now);
        assert!(say(&path, "a", question, now).starts_with("Oui"));
        assert!(say(&path, "b", question, now).contains("Aucun rappel"));
        assert!(say(&path, "a", "La veille est-elle programmée ?", now).contains("Aucune veille"));
        let mut wakeups = WakeupStore::open(&path)?;
        let rows = wakeups.list_all()?;
        assert_eq!(rows.len(), 1);
        assert!(wakeups.fire_notification(rows[0].id, now + Duration::hours(2))?);
        assert!(say(&path, "a", question, now).contains("Aucun rappel"));
        Ok(())
    }

    #[test]
    fn one_shot_keeps_the_request_time_across_confirmation_and_replay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let now = Utc::now();
        say(
            &path,
            "a",
            "Dans 45 minutes, rappelle-moi de couper le four.",
            now,
        );
        say(&path, "b", "Je confirme", now + Duration::seconds(1));
        assert!(WakeupStore::open(&path)
            .unwrap()
            .list_all()
            .unwrap()
            .is_empty());
        say(&path, "a", "Je confirme", now + Duration::minutes(2));
        say(&path, "a", "Je confirme", now + Duration::minutes(3));
        let items = WakeupStore::open(&path).unwrap().list_all().unwrap();
        assert_eq!(items.len(), 1);
        assert!(items[0].rrule.is_none());
        assert_eq!(items[0].fire_at, now + Duration::minutes(45));
        assert!(ScheduleStore::open(&path)
            .unwrap()
            .list_schedules()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn changed_topic_and_ambiguous_cancellation_do_not_mutate_live_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let now = Utc::now();
        for session in ["a", "b", "c"] {
            say(
                &path,
                session,
                "Rappelle-moi dans 10 minutes de fermer la porte.",
                now,
            );
            if session == "c" {
                say(
                    &path,
                    session,
                    "Rappelle-moi dans 3 minutes de laver la tasse.",
                    now,
                );
                say(&path, session, "Je confirme le rappel de la porte.", now);
            } else {
                say(&path, session, "Je confirme", now);
            }
        }
        let items = || WakeupStore::open(&path).unwrap().list_all().unwrap();
        assert_eq!(items().len(), 2);
        say(&path, "d", "Annule le rappel de la porte.", now);
        assert_eq!(items().len(), 2);
    }

    #[tokio::test]
    async fn stopped_local_search_cannot_publish_or_overwrite_the_task() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let now = Utc::now();
        let memory = ShortTermStore::new(40, 0.8);
        say(
            &path,
            "a",
            "Chaque jour à 7 h UTC dès demain, recherche les marées dans le document local Ponant.",
            now,
        );
        say(&path, "a", "Je confirme.", now);
        let schedules = ScheduleStore::open(&path)?;
        let watch = schedules.list_enabled_schedules()?[0].id;
        let tasks = TaskStore::open(&path)?;
        let (bus, mut events) = crate::agents::new_event_bus();
        for (initial, stop) in [
            (TaskStatus::Pending, TaskStatus::Cancelled),
            (TaskStatus::Running, TaskStatus::Cancelled),
            (TaskStatus::Running, TaskStatus::Failed),
        ] {
            let task = Uuid::new_v4();
            let run = Uuid::new_v4();
            tasks.insert(&Task {
                id: task,
                parent_task_id: None,
                status: initial.clone(),
                assigned_agent: "conversation".into(),
                created_at: now,
                updated_at: now,
                initial_message: None,
                studio_project_id: None,
            })?;
            schedules.insert_task_run(&TaskRun {
                id: run,
                schedule_id: Some(watch),
                task_id: task,
                status: TaskRunStatus::Queued,
                planned_for: now,
                started_at: None,
                ended_at: None,
                dedup_key: run.to_string(),
            })?;
            assert!(tasks.transition_if(task, &[initial.clone()], stop.clone())?);
            if initial == TaskStatus::Pending {
                run_local(&path, watch, run, task, Some(&memory), &bus).await?;
            } else {
                // Model a stop after reading the file but before publication.
                finish_local(
                    &path,
                    run,
                    task,
                    now,
                    Ok(("a".into(), "Extrait privé".into())),
                    Some(&memory),
                    &bus,
                )
                .await?;
            }
            assert!(events.try_recv().is_err());
            assert!(memory.get_turns("a").await.is_empty());
            assert!(tasks.get_outcome(task)?.unwrap().get("response").is_none());
            let expected = if stop == TaskStatus::Cancelled {
                TaskRunStatus::Cancelled
            } else {
                TaskRunStatus::Failed
            };
            assert_eq!(schedules.get_task_run(run)?.unwrap().status, expected);
            fail_local(&path, run, task)?;
            assert_eq!(tasks.get(task)?.unwrap().status, stop);
            assert_eq!(schedules.get_task_run(run)?.unwrap().status, expected);
        }
        Ok(())
    }

    #[tokio::test]
    async fn thread_only_reminders_wait_for_chat_and_never_publish_a_notification() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let past = Utc::now() - Duration::minutes(4);
        say(
            &path,
            "original",
            "Dans 2 minutes, rappelle-moi de couper le four. Seulement dans cette discussion.",
            past,
        );
        say(&path, "original", "Oui", past + Duration::seconds(15));
        let notifications = akasha_store::platform_extras::NotificationStore::open(&path)?;
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let (bus, _) = crate::agents::new_event_bus();
        // A scheduler without a session store cannot fulfill this destination.
        crate::scheduler::tick_with_sessions(&path, &tx, &bus, None).await?;
        let pending = WakeupStore::open(&path)?.list_pending_before(Utc::now())?;
        assert_eq!(pending.len(), 1);
        assert!(notifications.list(false, 10)?.is_empty());
        let memory = ShortTermStore::new(40, 0.8);
        for _ in 0..2 {
            crate::scheduler::tick_with_sessions(&path, &tx, &bus, Some(&memory)).await?;
        }
        let turns = memory.get_turns("original").await;
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].delivery_id, Some(pending[0].id));
        assert_eq!(turns[0].content, "Rappel — couper le four");
        assert!(memory.get_turns("other").await.is_empty());
        assert!(notifications.list(false, 10)?.is_empty());
        assert!(WakeupStore::open(&path)?
            .list_pending_before(Utc::now())?
            .is_empty());
        assert!(rx.try_recv().is_err());
        Ok(())
    }

    #[tokio::test]
    async fn interrupted_chat_delivery_replays_until_persisted_without_duplicates() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let history = dir.path().join("history");
        let open = || ShortTermStore::with_persistence(40, 0.8, Some(history.clone()));
        let past = Utc::now() - Duration::minutes(4);
        say(
            &path,
            "original",
            "Dans 2 minutes, rappelle-moi de partir dans cette discussion.",
            past,
        );
        say(&path, "original", "Oui", past + Duration::seconds(15));
        let (tx, _) = tokio::sync::mpsc::channel(1);
        let (bus, _) = crate::agents::new_event_bus();
        let id = WakeupStore::open(&path)?.list_pending_before(Utc::now())?[0].id;
        // Crash after the SQLite commit. No in-memory delivery survives.
        assert!(WakeupStore::open(&path)?.claim_chat_only(id, Utc::now())?);
        std::fs::write(&history, "not a directory")?;
        crate::scheduler::tick_with_sessions(&path, &tx, &bus, Some(&open())).await?;
        assert_eq!(
            WakeupStore::open(&path)?.pending_chat_deliveries()?,
            vec![id]
        );
        std::fs::remove_file(&history)?;
        // Crash after writing the turn but before acknowledging it in SQLite.
        assert!(
            open()
                .append_delivery("original", "Rappel — partir".into(), id)
                .await
        );
        let restarted = open();
        crate::scheduler::tick_with_sessions(&path, &tx, &bus, Some(&restarted)).await?;
        let turns = restarted.get_turns("original").await;
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].delivery_id, Some(id));
        assert!(WakeupStore::open(&path)?
            .pending_chat_deliveries()?
            .is_empty());
        assert!(
            akasha_store::platform_extras::NotificationStore::open(&path)?
                .list(false, 10)?
                .is_empty()
        );
        Ok(())
    }

    #[tokio::test]
    async fn reminder_waits_for_a_readable_plan_before_claiming_the_notification() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let past = Utc::now() - Duration::minutes(4);
        say(
            &path,
            "original",
            "Dans 2 minutes, rappelle-moi de fermer la fenêtre.",
            past,
        );
        say(&path, "original", "Oui", past + Duration::seconds(15));
        let db = database(&path)?;
        let notifications = akasha_store::platform_extras::NotificationStore::open(&path)?;
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let (bus, _) = crate::agents::new_event_bus();
        let memory = ShortTermStore::new(40, 0.8);
        db.execute_batch("ALTER TABLE chat_plans RENAME TO unavailable_plans")?;
        crate::scheduler::tick_with_sessions(&path, &tx, &bus, Some(&memory)).await?;
        assert_eq!(
            WakeupStore::open(&path)?
                .list_pending_before(Utc::now())?
                .len(),
            1
        );
        assert!(notifications.list(false, 10)?.is_empty());
        assert!(memory.get_turns("original").await.is_empty());
        db.execute_batch("ALTER TABLE unavailable_plans RENAME TO chat_plans")?;
        for _ in 0..2 {
            crate::scheduler::tick_with_sessions(&path, &tx, &bus, Some(&memory)).await?;
        }
        assert_eq!(notifications.list(false, 10)?.len(), 1);
        let turns = memory.get_turns("original").await;
        assert_eq!(turns.len(), 1);
        assert!(turns[0].content.contains("fenêtre"));
        assert!(rx.try_recv().is_err());
        Ok(())
    }

    #[tokio::test]
    async fn local_delivery_is_scoped_deduplicated_and_never_uses_an_agent() {
        use chrono::Timelike;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let now = Utc::now();
        let past = now - Duration::minutes(4);
        say(
            &path,
            "a",
            "Dans 2 minutes, rappelle-moi de fermer la fenêtre.",
            past,
        );
        say(&path, "a", "Oui", past + Duration::seconds(15));
        let due = now - Duration::minutes(1);
        // The due time can fall anywhere in the UTC day.
        let text = format!(
            "Chaque jour à {:02}:{:02} UTC, recherche les marées dans le document local Nautile.",
            due.hour(),
            due.minute()
        );
        say(&path, "b", &text, past);
        say(&path, "b", "Oui", past + Duration::seconds(13));
        let rag = UserRagStore::new(dir.path());
        let doc = rag
            .add_document("VGVzdA==", "Nautile.txt", "text/plain")
            .unwrap();
        rag.save_extracted_pages(
            &doc,
            &[crate::document_worker::Page {
                page: 1,
                text: "Marées exceptionnelles vendredi. Réparation du moteur.".into(),
                method: "text".into(),
                confidence: None,
                warning: None,
            }],
        )
        .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(10);
        let (bus, mut events) = crate::agents::new_event_bus();
        let memory = ShortTermStore::new(40, 0.8);
        for _ in 0..2 {
            crate::scheduler::tick_with_sessions(&path, &tx, &bus, Some(&memory))
                .await
                .unwrap();
        }
        assert!(rx.try_recv().is_err());
        let once = memory.get_turns("a").await;
        assert_eq!(once.len(), 1);
        assert!(once[0].content.contains("fenêtre"));
        let daily = memory.get_turns("b").await;
        assert_eq!(daily.len(), 1);
        let mut delivered = Vec::new();
        while let Ok(event) = events.try_recv() {
            if event.event_type.as_str() == "chat_delivery" {
                assert_eq!(
                    akasha_core::EventType::from_str("chat_delivery"),
                    Some(event.event_type)
                );
                delivered.push(event.payload.unwrap());
            }
        }
        let reminder = once[0].delivery_id.unwrap();
        let report = daily[0].delivery_id.unwrap();
        assert_ne!(reminder, report);
        assert_eq!(
            delivered,
            vec![
                json!({"session_id": "a", "delivery_id": reminder}),
                json!({"session_id": "b", "delivery_id": report}),
            ]
        );
        assert_eq!(json!(daily[0])["delivery_id"], json!(report));
        assert!(
            daily[0].content.contains("vendredi") && !daily[0].content.contains("moteur"),
            "{}",
            daily[0].content
        );
        let store = ScheduleStore::open(&path).unwrap();
        let watch = store.list_enabled_schedules().unwrap()[0].id;
        let result = crate::api_routes_tasks::put_schedule(
            &path,
            watch,
            Some(br#"{"channel_context":null}"#.to_vec()),
        )
        .await;
        assert!(result.contains("local_watch_channel_immutable"));
        assert_eq!(store.list_task_runs(None, 10).unwrap().len(), 1);
        say(
            &path,
            "c",
            "Annule la recherche quotidienne sur les marées.",
            now,
        );
        assert!(store.list_enabled_schedules().unwrap().is_empty());
    }
}
