//! Persistent allowance shared by all scheduled attempts of a ticket.
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::path::Path;

pub(crate) fn estimate(bytes: usize) -> u64 {
    (bytes as u64).div_ceil(3)
}

pub(crate) struct Budget {
    key: String,
}
pub(crate) struct Reservation {
    pub output: u32,
    pub total: u64,
    pub input: u64,
}
impl Budget {
    pub fn new(project: &str, ticket: &str, review: bool) -> Self {
        Self {
            key: format!("{}:{project}:{ticket}:{review}", project.len()),
        }
    }
    fn open(db: &Path) -> rusqlite::Result<Connection> {
        let c = Connection::open(db)?;
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS studio_ticket_usage (
            scope TEXT PRIMARY KEY, spent INTEGER NOT NULL, last_input INTEGER NOT NULL,
            exhausted INTEGER NOT NULL DEFAULT 0)",
        )?;
        Ok(c)
    }
    pub fn ready(&self, db: &Path, limit: u64) -> rusqlite::Result<bool> {
        Ok(Self::open(db)?
            .query_row(
                "SELECT exhausted=0 AND spent < ?2 FROM studio_ticket_usage WHERE scope=?1",
                params![self.key, limit],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(true))
    }
    // Debit before network I/O. A crash or missing receipt leaves the estimate charged.
    pub fn reserve(
        &self,
        db: &Path,
        limit: u64,
        estimate: u64,
        output: u32,
    ) -> rusqlite::Result<Option<Reservation>> {
        let mut c = Self::open(db)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO studio_ticket_usage VALUES (?1,0,0,0)",
            [&self.key],
        )?;
        let (spent, last, closed): (u64, u64, bool) = tx.query_row(
            "SELECT spent,last_input,exhausted FROM studio_ticket_usage WHERE scope=?1",
            [&self.key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        // A compact retry may follow a turn with the full tool catalogue.
        // Keep the historical safety margin for comparable calls, but never
        // reserve more than twice the new estimate solely due to old context.
        let padded = estimate.max(last.min(estimate.saturating_mul(2)));
        // A previous larger prompt is not a minimum charge. Keep room for
        // a short verdict when only the historic margin would block it.
        let remaining = limit.saturating_sub(spent);
        let minimum = u64::from(output.min(512));
        let input = if remaining < padded.saturating_add(minimum)
            && remaining >= estimate.saturating_add(minimum) {
            estimate
        } else {
            padded
        };
        let output = limit
            .saturating_sub(spent)
            .saturating_sub(input)
            .min(output as u64) as u32;
        if closed || output == 0 {
            tx.execute(
                "UPDATE studio_ticket_usage SET exhausted=1 WHERE scope=?1",
                [&self.key],
            )?;
            tx.commit()?;
            return Ok(None);
        }
        let total = input + u64::from(output);
        tx.execute(
            "UPDATE studio_ticket_usage SET spent=spent+?2,last_input=?3 WHERE scope=?1",
            params![self.key, total, input],
        )?;
        tx.commit()?;
        Ok(Some(Reservation {
            output,
            total,
            input,
        }))
    }
    pub fn settle(
        &self,
        db: &Path,
        reserved: Reservation,
        input: u64,
        actual: u64,
        limit: u64,
    ) -> rusqlite::Result<bool> {
        let c = Self::open(db)?;
        c.query_row("UPDATE studio_ticket_usage SET spent=spent-?2+?3,last_input=?4 WHERE scope=?1 RETURNING spent<=?5",
            params![self.key,reserved.total,actual,input,limit],|r|r.get(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn estimates_round_up_partial_tokens() {
        assert_eq!(estimate(0),0);
        assert_eq!(estimate(30001),10001);
    }
    #[test]
    fn compact_retry_does_not_inherit_the_full_previous_context() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("budget.sqlite");
        let b = Budget::new("p", "t", false);
        let r = b.reserve(&db, 50000, 16000, 25000).unwrap().unwrap();
        assert!(b.settle(&db, r, 16000, 41000, 50000).unwrap());
        assert!(b.ready(&db, 50000).unwrap());
        let r = b.reserve(&db, 50000, 2000, 6000).unwrap().unwrap();
        assert_eq!((r.input, r.output), (4000, 5000));
        assert!(!b.ready(&db, 50000).unwrap());
    }
    #[test]
    fn compact_verdict_uses_remaining_allowance_without_reset() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("budget.sqlite");
        let b = Budget::new("p", "t", true);
        let r = b.reserve(&db, 50000, 12000, 5000).unwrap().unwrap();
        assert!(b.settle(&db,r,12000,47000,50000).unwrap());
        let r = b.reserve(&db,50000,2200,4000).unwrap().unwrap();
        assert_eq!((r.input,r.output),(2200,800));
        assert!(!b.ready(&db,50000).unwrap());
    }
    #[test]
    fn concurrent_attempts_share_the_same_limit() {
        let path = std::env::temp_dir().join(format!(
            "studio-race-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let b = Budget::new("p", "ticket", false);
        assert!(b.ready(&path, 50000).unwrap());
        let total = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        b.reserve(&path, 50000, 5000, 5000)
                            .unwrap()
                            .map_or(0, |r| r.total)
                    })
                })
                .collect();
            jobs.into_iter().map(|j| j.join().unwrap()).sum::<u64>()
        });
        assert_eq!(total, 50000);
        assert!(!b.ready(&path, 50000).unwrap());
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn ticket_budget_survives_reopen_and_unsettled_calls() {
        let db = std::env::temp_dir().join(format!(
            "studio-budget-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let b = Budget::new("p", "t", false);
        let r = b.reserve(&db, 50000, 12000, 5000).unwrap().unwrap();
        assert!(b.settle(&db, r, 15000, 17000, 50000).unwrap());
        let next = Budget::new("p", "t", false);
        let lost = next.reserve(&db, 50000, 9000, 20000).unwrap().unwrap();
        assert_eq!((lost.input, lost.output), (15000, 18000));
        assert!(!b.ready(&db, 50000).unwrap());
        assert!(b.reserve(&db, 50000, 1, 1).unwrap().is_none());
        for independent in [
            Budget::new("p", "t", true),
            Budget::new("p", "u", false),
            Budget::new("q", "t", false),
        ] {
            let r = independent
                .reserve(&db, 50000, 49000, 9999)
                .unwrap()
                .unwrap();
            assert_eq!(r.output, 1000);
            assert!(!independent.settle(&db, r, 50000, 51000, 50000).unwrap());
            assert!(!independent.ready(&db, 50000).unwrap());
        }
        std::fs::remove_file(db).unwrap();
    }
}
