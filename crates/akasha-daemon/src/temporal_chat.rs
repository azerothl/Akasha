//! First-party chat scheduling. Record a proposal, then confirm exactly that
//! proposal. Never ask a language model to guess a delay or to execute the
//! original user instruction again at delivery time.
use crate::temporal_request::{self as request, Intent, Kind, Target, When};
use akasha_store::{
    platform_extras::{Wakeup, WakeupStore},
    Schedule, ScheduleStore, TaskStore,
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
}

impl Plan {
    fn new(id: Uuid, session: &str, text: &str, when: When, now: DateTime<Utc>) -> Result<Self> {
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

fn proposed(c: &Connection, session: &str, now: DateTime<Utc>) -> Result<Option<Plan>> {
    let raw: Option<String> = c
        .query_row(
            "SELECT payload FROM chat_plans WHERE session=?1 AND active=0 AND expires>?2",
            params![session, now.timestamp()],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
}

pub(super) fn route(path: &Path, session: &str, text: &str) -> bool {
    match request::parse(text) {
        None => false,
        Some(Intent::Confirm) => {
            request::temporal_confirmation(text)
                || database(path)
                    .and_then(|c| proposed(&c, session, Utc::now()))
                    .ok()
                    .flatten()
                    .is_some()
        }
        Some(_) => true,
    }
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
    tx.execute(
        "DELETE FROM chat_plans WHERE active=0 AND expires<=?",
        [now.timestamp()],
    )?;
    let answer = match intent {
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
            let Some(plan) = proposed(&tx, session, now)? else {
                return Ok(
                    "Aucune proposition en attente dans cette conversation. Je n’ai rien ajouté."
                        .into(),
                );
            };
            // A bare "yes" may belong to another exchange. Require the
            // latest completed user task in this session to own the proposal.
            let previous:Option<String>=tx.query_row(
               "SELECT CASE WHEN t.status='completed' THEN t.id ELSE '' END FROM tasks t JOIN task_events e ON t.id=e.task_id
                WHERE e.event_type='session_bound' AND json_extract(e.payload_json,'$.session_id')=?1
                AND t.id<>?2 ORDER BY t.rowid DESC LIMIT 1",
                params![session,id.to_string()],|r|r.get(0)).optional()?;
            if previous != Some(plan.id.to_string())
                || !request::confirms(text, &plan.original)
                || !allowed(path)
            {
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

async fn deliver(memory: Option<&crate::memory::ShortTermStore>, session: &str, message: String) {
    if let Some(memory) = memory.filter(|_| !session.is_empty()) {
        memory.append(session, "assistant", message).await;
    }
}

pub(super) async fn reminder_fired(
    path: &Path,
    id: Uuid,
    memory: Option<&crate::memory::ShortTermStore>,
) {
    if let Ok(plan) = active_plan(path, id) {
        deliver(memory, &plan.session, format!("Rappel — {}", plan.topic)).await;
        if let Ok(db) = akasha_store::memory_protection::open_connection(path) {
            let _ = db.execute("DELETE FROM chat_plans WHERE id=?", [id.to_string()]);
        }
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

pub(super) async fn run_local(
    path: &Path,
    watch: Uuid,
    run: Uuid,
    task: Uuid,
    memory: Option<&crate::memory::ShortTermStore>,
) -> Result<()> {
    use akasha_store::{TaskRunStatus, TaskStatus};
    let now = Utc::now();
    TaskStore::open(path)?.update_status(task, TaskStatus::Running)?;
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
    let (state, run_state, message) = match result {
        Ok((session, report)) => {
            deliver(memory, &session, report.clone()).await;
            (TaskStatus::Completed, TaskRunStatus::Completed, report)
        }
        Err(_) => (
            TaskStatus::Failed,
            TaskRunStatus::Failed,
            "Recherche locale indisponible ou annulée.".to_owned(),
        ),
    };
    TaskStore::open(path)?.finalize_outcome(
        task,
        state,
        json!({"response":message,"model_turns":0}),
    )?;
    ScheduleStore::open(path)?.update_task_run_status(
        run,
        run_state,
        Some(now),
        Some(Utc::now()),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::ShortTermStore;
    use crate::user_rag::UserRagStore;
    use akasha_store::{Task, TaskStatus};
    fn say(path: &Path, session: &str, text: &str, at: DateTime<Utc>) -> String {
        let id = Uuid::new_v4();
        let db = TaskStore::open(path).unwrap();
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
        let text = format!(
            "Chaque matin à {:02}:{:02} UTC, recherche les marées dans le document local Nautile.",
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
        let (bus, _) = crate::agents::new_event_bus();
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
