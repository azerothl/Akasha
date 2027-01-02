//! Platform tables: wakeups, contacts, notifications, conversation archive (KinBot-inspired roadmap).

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;

fn open_conn<P: AsRef<Path>>(path: P) -> anyhow::Result<Connection> {
    let conn = crate::memory_protection::open_connection(path)?;
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS wakeups (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            fire_at TEXT NOT NULL,
            message TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending',
            created_by_task_id TEXT,
            rrule TEXT,
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_wakeups_fire ON wakeups(status, fire_at);

        CREATE TABLE IF NOT EXISTS pending_chat_deliveries (
            id TEXT PRIMARY KEY
        );

        CREATE TABLE IF NOT EXISTS contacts (
            id TEXT PRIMARY KEY,
            display_name TEXT NOT NULL,
            identifiers_json TEXT NOT NULL DEFAULT '{}',
            notes TEXT NOT NULL DEFAULT '',
            tags_json TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_contacts_name ON contacts(display_name);

        CREATE TABLE IF NOT EXISTS notifications (
            id TEXT PRIMARY KEY,
            type TEXT NOT NULL,
            title TEXT NOT NULL,
            body TEXT NOT NULL,
            read INTEGER NOT NULL DEFAULT 0,
            task_id TEXT,
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_notifications_created ON notifications(created_at DESC);

        CREATE TABLE IF NOT EXISTS conversation_archive (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            turn_index INTEGER NOT NULL,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            archived_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_conv_archive_session ON conversation_archive(session_id);
        "#,
    )?;
    Ok(conn)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Wakeup {
    pub id: Uuid,
    pub session_id: String,
    pub fire_at: DateTime<Utc>,
    pub message: String,
    pub status: String,
    pub created_by_task_id: Option<Uuid>,
    pub rrule: Option<String>,
    pub created_at: DateTime<Utc>,
}

pub struct WakeupStore {
    conn: Connection,
}

enum WakeupDestination {
    Notification,
    Agent(Uuid),
    ChatOnly,
}

impl WakeupStore {
    pub fn open<P: AsRef<Path>>(path: P) -> anyhow::Result<Self> {
        Ok(Self {
            conn: open_conn(path)?,
        })
    }

    pub fn insert(&self, w: &Wakeup) -> anyhow::Result<()> {
        Self::insert_on(&self.conn,w)
    }
    /// Allows a confirmed action and its reminder to share one transaction.
    pub fn insert_on(conn:&Connection,w:&Wakeup)->anyhow::Result<()> {
        conn.execute(
            "INSERT INTO wakeups (id, session_id, fire_at, message, status, created_by_task_id, rrule, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                w.id.to_string(),
                w.session_id,
                w.fire_at.to_rfc3339(),
                w.message,
                w.status,
                w.created_by_task_id.map(|u| u.to_string()),
                w.rrule,
                w.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    /// Persist the notification and claim the reminder in one transaction.
    pub fn fire_notification(&mut self, id: Uuid, now: DateTime<Utc>) -> anyhow::Result<bool> {
        self.fire_due(id, now, WakeupDestination::Notification)
    }

    /// Atomically consume a due reminder without publishing its contents
    /// outside the conversation. The caller must have a chat destination.
    pub fn claim_chat_only(&mut self, id: Uuid, now: DateTime<Utc>) -> anyhow::Result<bool> {
        self.fire_due(id, now, WakeupDestination::ChatOnly)
    }

    /// Delivery content stays in the bound plan. Only the id is queued here.
    pub fn pending_chat_deliveries(&self) -> anyhow::Result<Vec<Uuid>> {
        let mut stmt = self.conn.prepare("SELECT id FROM pending_chat_deliveries ORDER BY rowid")?;
        let ids = stmt.query_map([], |row| row.get::<_, String>(0))?;
        ids.map(|id| Ok(Uuid::parse_str(&id?)?)).collect()
    }

    /// The caller reserves queue capacity before attempting to claim an agent wakeup.
    pub fn fire_agent_notification(
        &mut self,
        id: Uuid,
        now: DateTime<Utc>,
        task: Uuid,
    ) -> anyhow::Result<bool> {
        self.fire_due(id, now, WakeupDestination::Agent(task))
    }

    fn fire_due(
        &mut self,
        id: Uuid,
        now: DateTime<Utc>,
        destination: WakeupDestination,
    ) -> anyhow::Result<bool> {
        use rusqlite::OptionalExtension;
        // Reserve the writer before reading. A deferred WAL read transaction
        // cannot upgrade if another writer commits a schedule in the meantime.
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let key = id.to_string();
        let due: Option<(String, String)> = tx
            .query_row(
                "SELECT message,fire_at FROM wakeups WHERE id=?1 AND status='pending'",
                [&key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((message, planned)) = due else {
            return Ok(false);
        };
        let date: DateTime<Utc> = planned.parse()?;
        if date > now {
            return Ok(false);
        }
        let task = match destination {
            WakeupDestination::Agent(id) => Some(id),
            _ => None,
        };
        let (kind, title, status) = if task.is_some() {
            ("agent_wakeup", "Rappel agent", "fired")
        } else if now - date > chrono::Duration::minutes(1) {
            ("consumer_reminder_late", "Rappel manqué", "fired_late")
        } else {
            ("consumer_reminder", "Rappel", "fired")
        };
        if matches!(destination, WakeupDestination::ChatOnly) {
            tx.execute("INSERT INTO pending_chat_deliveries(id) VALUES(?1)", [&key])?;
        } else {
            let inserted = tx.execute(
                "INSERT INTO notifications(id,type,title,body,read,task_id,created_at)
             VALUES(?1,?2,?3,?4,0,?5,?6)",
                params![
                    key,
                    kind,
                    title,
                    message,
                    task.map(|t| t.to_string()),
                    now.to_rfc3339()
                ],
            )?;
            anyhow::ensure!(inserted == 1, "wakeup notification not inserted");
        }
        let updated = tx.execute(
            "UPDATE wakeups SET status=?2 WHERE id=?1 AND status='pending'",
            params![key, status],
        )?;
        anyhow::ensure!(updated == 1, "wakeup no longer pending");
        tx.commit()?;
        Ok(true)
    }

    fn decode(row: &rusqlite::Row<'_>) -> rusqlite::Result<Wakeup> {
        Ok(Wakeup {
            id: Uuid::parse_str(&row.get::<_, String>(0)?).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
            session_id: row.get(1)?,
            fire_at: row.get::<_, String>(2)?.parse().map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    2,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
            message: row.get(3)?,
            status: row.get(4)?,
            created_by_task_id: row
                .get::<_, Option<String>>(5)?
                .and_then(|s| Uuid::parse_str(&s).ok()),
            rrule: row.get(6)?,
            created_at: row.get::<_, String>(7)?.parse().map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    7,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
        })
    }

    pub fn list_pending_before(&self, before: DateTime<Utc>) -> anyhow::Result<Vec<Wakeup>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, fire_at, message, status, created_by_task_id, rrule, created_at
             FROM wakeups WHERE status = 'pending' AND fire_at <= ?1 ORDER BY fire_at",
        )?;
        let mut rows = stmt.query(params![before.to_rfc3339()])?;
        let mut due = Vec::new();
        // Keep SQLite read errors visible, but don't let a malformed record
        // prevent the remaining reminders from firing.
        while let Some(row) = rows.next()? {
            match Self::decode(row) {
                Ok(w) if w.fire_at <= before => due.push(w),
                Ok(_) => {}
                Err(_) => tracing::warn!("Skipping invalid wakeup record"),
            }
        }
        Ok(due)
    }

    pub fn list_all(&self) -> anyhow::Result<Vec<Wakeup>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, fire_at, message, status, created_by_task_id, rrule, created_at
             FROM wakeups ORDER BY fire_at",
        )?;
        let rows = stmt.query_map([], Self::decode)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn mark_fired(&self, id: &Uuid) -> anyhow::Result<()> {
        self.conn.execute(
            "UPDATE wakeups SET status = 'fired' WHERE id = ?1 AND status = 'pending'",
            params![id.to_string()],
        )?;
        Ok(())
    }

    pub fn delete(&self, id: &Uuid) -> anyhow::Result<bool> {
        let n = self.conn.execute(
            "DELETE FROM wakeups WHERE id = ?1",
            params![id.to_string()],
        )?;
        Ok(n > 0)
    }
}

#[cfg(test)]
mod wakeup_tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[test]
    fn concurrent_wakeup_claims_and_cancellation_survive_restart() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("wakeups.db");
        let mut store = WakeupStore::open(&path)?;
        store.conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        let now = Utc::now();
        let id = Uuid::new_v4();
        let reminder = Wakeup {
            id,
            session_id: "one".into(),
            fire_at: now,
            message: "message".into(),
            status: "pending".into(),
            created_by_task_id: None,
            rrule: None,
            created_at: now,
        };
        store.insert(&reminder)?;
        assert!(!store.fire_notification(id, now - chrono::Duration::nanoseconds(1))?);
        let workers = (0..4)
            .map(|_| WakeupStore::open(&path))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let ready = Arc::new(Barrier::new(workers.len()));
        let handles = workers
            .into_iter()
            .map(|mut worker| {
                let ready = ready.clone();
                std::thread::spawn(move || {
                    ready.wait();
                    worker.fire_notification(id, now)
                })
            })
            .collect::<Vec<_>>();
        let mut claimed = 0;
        for handle in handles {
            if handle.join().unwrap()? {
                claimed += 1;
            }
        }
        assert_eq!(claimed, 1);
        drop(store);
        let mut reopened = WakeupStore::open(&path)?;
        assert!(!reopened.fire_notification(id, now)?);
        assert_eq!(reopened.list_all()?[0].status, "fired");
        let cancelled = Uuid::new_v4();
        reopened.insert(&Wakeup {
            id: cancelled,
            ..reminder
        })?;
        assert_eq!(reopened.list_pending_before(now)?[0].id, cancelled);
        assert!(WakeupStore::open(&path)?.delete(&cancelled)?);
        assert!(!reopened.fire_notification(cancelled, now)?);
        let records = NotificationStore::open(&path)?.list(false, 10)?;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, id);
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Contact {
    pub id: Uuid,
    pub display_name: String,
    pub identifiers: serde_json::Value,
    pub notes: String,
    pub tags: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pub struct ContactStore {
    conn: Connection,
}

impl ContactStore {
    pub fn open<P: AsRef<Path>>(path: P) -> anyhow::Result<Self> {
        Ok(Self {
            conn: open_conn(path)?,
        })
    }

    pub fn insert(&self, c: &Contact) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO contacts (id, display_name, identifiers_json, notes, tags_json, created_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                c.id.to_string(),
                c.display_name,
                c.identifiers.to_string(),
                c.notes,
                serde_json::to_string(&c.tags)?,
                c.created_at.to_rfc3339(),
                c.updated_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn update(&self, c: &Contact) -> anyhow::Result<bool> {
        let n = self.conn.execute(
            "UPDATE contacts SET display_name=?2, identifiers_json=?3, notes=?4, tags_json=?5, updated_at=?6 WHERE id=?1",
            params![
                c.id.to_string(),
                c.display_name,
                c.identifiers.to_string(),
                c.notes,
                serde_json::to_string(&c.tags)?,
                c.updated_at.to_rfc3339(),
            ],
        )?;
        Ok(n > 0)
    }

    pub fn delete(&self, id: &Uuid) -> anyhow::Result<bool> {
        let n = self.conn.execute(
            "DELETE FROM contacts WHERE id = ?1",
            params![id.to_string()],
        )?;
        Ok(n > 0)
    }

    pub fn get(&self, id: &Uuid) -> anyhow::Result<Option<Contact>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, display_name, identifiers_json, notes, tags_json, created_at, updated_at FROM contacts WHERE id = ?1",
        )?;
        let mut rows = stmt.query(params![id.to_string()])?;
        if let Some(row) = rows.next()? {
            return Ok(Some(row_to_contact(row)?));
        }
        Ok(None)
    }

    pub fn search(&self, query: &str, limit: usize) -> anyhow::Result<Vec<Contact>> {
        let q = format!("%{}%", query.to_lowercase());
        let mut stmt = self.conn.prepare(
            "SELECT id, display_name, identifiers_json, notes, tags_json, created_at, updated_at
             FROM contacts WHERE lower(display_name) LIKE ?1 OR lower(notes) LIKE ?1 OR lower(identifiers_json) LIKE ?1
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![q, limit as i64], row_to_contact)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn list(&self, limit: usize) -> anyhow::Result<Vec<Contact>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, display_name, identifiers_json, notes, tags_json, created_at, updated_at
             FROM contacts ORDER BY display_name LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], row_to_contact)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

fn row_to_contact(row: &rusqlite::Row<'_>) -> rusqlite::Result<Contact> {
    let tags: Vec<String> = row
        .get::<_, String>(4)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let identifiers: serde_json::Value = row
        .get::<_, String>(2)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(serde_json::json!({}));
    Ok(Contact {
        id: Uuid::parse_str(&row.get::<_, String>(0)?)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))?,
        display_name: row.get(1)?,
        identifiers,
        notes: row.get(3)?,
        tags,
        created_at: row
            .get::<_, String>(5)?
            .parse()
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(e)))?,
        updated_at: row
            .get::<_, String>(6)?
            .parse()
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, Box::new(e)))?,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationRow {
    pub id: Uuid,
    pub type_: String,
    pub title: String,
    pub body: String,
    pub read: bool,
    pub task_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

pub struct NotificationStore {
    conn: Connection,
}

impl NotificationStore {
    pub fn open<P: AsRef<Path>>(path: P) -> anyhow::Result<Self> {
        Ok(Self {
            conn: open_conn(path)?,
        })
    }

    pub fn insert(&self, n: &NotificationRow) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO notifications (id, type, title, body, read, task_id, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                n.id.to_string(),
                n.type_,
                n.title,
                n.body,
                if n.read { 1 } else { 0 },
                n.task_id.map(|u| u.to_string()),
                n.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn unread_count(&self) -> anyhow::Result<u64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM notifications WHERE read = 0", [], |row| {
                row.get(0)
            })?;
        Ok(n as u64)
    }

    pub fn list(&self, unread_only: bool, limit: usize) -> anyhow::Result<Vec<NotificationRow>> {
        let sql = if unread_only {
            "SELECT id, type, title, body, read, task_id, created_at FROM notifications WHERE read = 0 ORDER BY created_at DESC LIMIT ?1"
        } else {
            "SELECT id, type, title, body, read, task_id, created_at FROM notifications ORDER BY created_at DESC LIMIT ?1"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            Ok(NotificationRow {
                id: Uuid::parse_str(&row.get::<_, String>(0)?)
                    .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))?,
                type_: row.get(1)?,
                title: row.get(2)?,
                body: row.get(3)?,
                read: row.get::<_, i64>(4)? != 0,
                task_id: row
                    .get::<_, Option<String>>(5)?
                    .and_then(|s| Uuid::parse_str(&s).ok()),
                created_at: row
                    .get::<_, String>(6)?
                    .parse()
                    .map_err(|e| rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, Box::new(e)))?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn mark_read(&self, id: &Uuid) -> anyhow::Result<bool> {
        let n = self.conn.execute(
            "UPDATE notifications SET read = 1 WHERE id = ?1",
            params![id.to_string()],
        )?;
        Ok(n > 0)
    }

    pub fn mark_all_read(&self) -> anyhow::Result<()> {
        self.conn.execute("UPDATE notifications SET read = 1", [])?;
        Ok(())
    }

    pub fn purge_older_than_days(&self, days: i64) -> anyhow::Result<u64> {
        let cutoff = Utc::now() - chrono::Duration::days(days);
        let n = self.conn.execute(
            "DELETE FROM notifications WHERE created_at < ?1",
            params![cutoff.to_rfc3339()],
        )?;
        Ok(n as u64)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchivedTurn {
    pub session_id: String,
    pub turn_index: i64,
    pub role: String,
    pub content: String,
    pub archived_at: DateTime<Utc>,
}

pub struct ConversationArchiveStore {
    conn: Connection,
}

impl ConversationArchiveStore {
    pub fn open<P: AsRef<Path>>(path: P) -> anyhow::Result<Self> {
        Ok(Self {
            conn: open_conn(path)?,
        })
    }

    pub fn archive_turns(&self, session_id: &str, turns: &[(usize, String, String)]) -> anyhow::Result<()> {
        let now = Utc::now().to_rfc3339();
        let tx = self.conn.unchecked_transaction()?;
        for (idx, role, content) in turns {
            tx.execute(
                "INSERT INTO conversation_archive (session_id, turn_index, role, content, archived_at)
                 VALUES (?1,?2,?3,?4,?5)",
                params![session_id, *idx as i64, role, content, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn search(&self, session_id: Option<&str>, query: &str, limit: usize) -> anyhow::Result<Vec<ArchivedTurn>> {
        let q = format!("%{}%", query.to_lowercase());
        let (sql, sid) = match session_id {
            Some(s) => (
                "SELECT session_id, turn_index, role, content, archived_at FROM conversation_archive
                 WHERE session_id = ?1 AND lower(content) LIKE ?2 ORDER BY archived_at DESC LIMIT ?3",
                Some(s.to_string()),
            ),
            None => (
                "SELECT session_id, turn_index, role, content, archived_at FROM conversation_archive
                 WHERE lower(content) LIKE ?1 ORDER BY archived_at DESC LIMIT ?2",
                None,
            ),
        };
        let mut stmt = self.conn.prepare(sql)?;
        let map_row = |row: &rusqlite::Row<'_>| {
            Ok(ArchivedTurn {
                session_id: row.get(0)?,
                turn_index: row.get(1)?,
                role: row.get(2)?,
                content: row.get(3)?,
                archived_at: row
                    .get::<_, String>(4)?
                    .parse()
                    .map_err(|e| rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(e)))?,
            })
        };
        let rows: Vec<ArchivedTurn> = if let Some(s) = sid {
            stmt.query_map(params![s, q, limit as i64], map_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            stmt.query_map(params![q, limit as i64], map_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok(rows)
    }
}
