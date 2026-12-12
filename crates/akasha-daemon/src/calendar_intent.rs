use std::{path::Path, sync::LazyLock};

use akasha_store::{default_ics_account_id, ExternalCalendarStore};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Local, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Period {
    Today,
    Tomorrow,
    Next,
}

#[derive(PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct CalendarIntent {
    period: Period,
    french: bool,
    account: Option<String>,
}

impl CalendarIntent {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        static ACCOUNT: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(
                r#"(?i)^(.*?) (?:sur le calendrier|in calendar|on calendar) "([^"\r\n]+)"$"#,
            )
            .unwrap()
        });
        let text = text.trim().trim_end_matches(['?', '.', '!']).trim_end();
        let named = ACCOUNT.captures(text);
        let command = named
            .as_ref()
            .map_or(text, |c| c.get(1).unwrap().as_str())
            .replace(['’', '‘'], "'")
            .to_lowercase();
        let (period, french) = match command.as_str() {
            "quels sont mes rendez-vous aujourd'hui"
            | "qu'ai-je aujourd'hui"
            | "mes rendez-vous aujourd'hui"
            | "affiche mes rendez-vous aujourd'hui" => (Period::Today, true),
            "quels sont mes rendez-vous demain"
            | "qu'ai-je demain"
            | "mes rendez-vous demain"
            | "affiche mes rendez-vous demain" => (Period::Tomorrow, true),
            "quel est mon prochain rendez-vous" | "mon prochain rendez-vous" => {
                (Period::Next, true)
            }
            "what appointments do i have today"
            | "what's on my calendar today"
            | "show my appointments today"
            | "what are my appointments today" => (Period::Today, false),
            "what appointments do i have tomorrow"
            | "what's on my calendar tomorrow"
            | "show my appointments tomorrow"
            | "what are my appointments tomorrow" => (Period::Tomorrow, false),
            "when is my next appointment"
            | "what is my next appointment"
            | "what's my next appointment"
            | "show my next appointment" => (Period::Next, false),
            _ => return None,
        };
        let account = named.map(|c| c[2].trim().to_owned());
        if account
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.len() > 200 || s.chars().any(char::is_control))
        {
            return None;
        }
        Some(Self {
            period,
            french,
            account,
        })
    }

    pub(crate) fn preview(&self) -> serde_json::Value {
        serde_json::json!({"intent": "local_calendar_query", "period": self.period, "account": self.account})
    }

    pub(crate) fn reply(&self, path: &Path) -> Result<String> {
        let now = Utc::now();
        if let Some(zone) = std::env::var("TZ")
            .ok()
            .and_then(|value| value.parse::<chrono_tz::Tz>().ok())
        {
            self.reply_in_zone(path, now, zone)
        } else {
            self.reply_in_zone(path, now, Local)
        }
    }

    fn reply_in_zone<T: TimeZone>(&self, path: &Path, now: DateTime<Utc>, zone: T) -> Result<String>
    where
        T::Offset: std::fmt::Display,
    {
        let (from, to) = bounds(self.period, now, &zone)?;
        let store = ExternalCalendarStore::open(path)?;
        let account_id = if let Some(account) = &self.account {
            if let Ok(id) = account.parse::<uuid::Uuid>() {
                ensure!(
                    id == default_ics_account_id() || store.get_account(id)?.is_some(),
                    "Calendrier introuvable / Calendar not found"
                );
                Some(id)
            } else {
                let accounts = store.list_accounts()?;
                let mut matching = accounts
                    .iter()
                    .filter(|item| item.label.to_lowercase() == account.to_lowercase());
                let first = matching
                    .next()
                    .context("Calendrier introuvable / Calendar not found")?;
                ensure!(
                    matching.next().is_none(),
                    "Nom de calendrier ambigu / Ambiguous calendar name"
                );
                Some(first.id)
            }
        } else {
            None
        };
        let next = matches!(self.period, Period::Next);
        let may_have_recurring_occurrences = store.has_recurring_series_before(to, account_id)?;
        let mut events = store
            .list_events_between(
                from - chrono::Duration::days(1),
                if next {
                    to
                } else {
                    to + chrono::Duration::days(1)
                },
                account_id,
            )?
            .into_iter()
            .filter_map(|event| {
                let (start, end) = if event.all_day {
                    let date = event.dtstart.date_naive();
                    let end_date = event
                        .dtend
                        .map(|date| date.date_naive())
                        .or_else(|| date.succ_opt())?;
                    (
                        midnight(date, &zone).ok()?,
                        Some(midnight(end_date, &zone).ok()?),
                    )
                } else {
                    (event.dtstart, event.dtend)
                };
                (start < to
                    && if next {
                        start >= from
                    } else {
                        end.map_or(start >= from, |end| end > from)
                    })
                .then_some((start, end, event))
            })
            .collect::<Vec<_>>();
        events.sort_by_key(|(start, _, event)| (*start, event.id));
        let mut events = events.into_iter().peekable();
        if events.peek().is_none() && !may_have_recurring_occurrences {
            return Ok(if self.french {
                "Aucun rendez-vous pour cette période."
            } else {
                "No appointments in this period."
            }
            .into());
        }
        let mut lines = Vec::new();
        if may_have_recurring_occurrences {
            lines.push(if self.french {
                "Les occurrences récurrentes ne sont pas calculées ici. Vérifiez le calendrier source pour l’agenda complet."
            } else {
                "Recurring occurrences are not calculated here. Check the source calendar for the complete agenda."
            }.into());
        }
        for (start, end, event) in events.by_ref().take(if next { 1 } else { 30 }) {
            let summary = crate::document_conversation::markdown_text(
                &event.summary.replace(['\r', '\n'], " "),
            );
            let start = start.with_timezone(&zone);
            if event.all_day {
                let label = if self.french {
                    "journée entière"
                } else {
                    "all day"
                };
                let last = end
                    .map(|end| end.with_timezone(&zone).date_naive())
                    .and_then(|date| date.pred_opt());
                let days = last
                    .filter(|last| *last > start.date_naive())
                    .map(|last| format!(" → {last}"))
                    .unwrap_or_default();
                lines.push(format!(
                    "- {summary} · {}{days} ({label})",
                    start.date_naive()
                ));
            } else {
                let end = end
                    .map(|date| {
                        format!(
                            " → {}",
                            date.with_timezone(&zone).format("%Y-%m-%d %H:%M %:z")
                        )
                    })
                    .unwrap_or_default();
                lines.push(format!(
                    "- {summary} · {}{end}",
                    start.format("%Y-%m-%d %H:%M %:z")
                ));
            }
        }
        if !next && events.peek().is_some() {
            lines.push(
                if self.french {
                    "Les 30 premiers rendez-vous sont affichés."
                } else {
                    "Showing the first 30 appointments."
                }
                .into(),
            );
        }
        Ok(lines.join("\n"))
    }
}

fn bounds<T: TimeZone>(
    period: Period,
    now: DateTime<Utc>,
    zone: &T,
) -> Result<(DateTime<Utc>, DateTime<Utc>)> {
    if matches!(period, Period::Next) {
        let end = NaiveDate::from_ymd_opt(9999, 12, 31)
            .unwrap()
            .and_hms_opt(23, 59, 59)
            .unwrap()
            .and_utc();
        return Ok((now, end));
    }
    let today = now.with_timezone(zone).date_naive();
    let start = if matches!(period, Period::Tomorrow) {
        today.succ_opt().context("Invalid calendar date")?
    } else {
        today
    };
    Ok((
        midnight(start, zone)?,
        midnight(start.succ_opt().context("Invalid calendar date")?, zone)?,
    ))
}

fn midnight<T: TimeZone>(date: NaiveDate, zone: &T) -> Result<DateTime<Utc>> {
    // Some zones change offset at midnight.
    let naive = date.and_hms_opt(0, 0, 0).unwrap();
    (0..24 * 60)
        .find_map(|minutes| {
            zone.from_local_datetime(&(naive + chrono::Duration::minutes(minutes)))
                .earliest()
                .map(|value| value.with_timezone(&Utc))
        })
        .context("Invalid local calendar date")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn day_includes_spanning_and_all_day_events_and_excludes_end_boundary() {
        use akasha_store::ExternalCalendarEvent;
        use uuid::Uuid;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("calendar.db");
        let store = ExternalCalendarStore::open(&path).unwrap();
        let default = default_ics_account_id();
        let work = Uuid::new_v4();
        let now = "2026-03-29T08:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let zone = chrono_tz::Europe::Paris;
        let (start, end) = bounds(Period::Today, now, &zone).unwrap();
        for (summary, dtstart, dtend) in [
            ("Whole day", "2026-03-29T00:00:00Z".parse().unwrap(), None),
            (
                "Spanning",
                start - chrono::Duration::days(1),
                Some(end + chrono::Duration::days(1)),
            ),
            ("Before", start - chrono::Duration::days(1), Some(start)),
            ("Next day", end, None),
        ] {
            store
                .upsert_event(&ExternalCalendarEvent {
                    id: Uuid::new_v4(),
                    account_id: default,
                    uid: summary.into(),
                    summary: summary.into(),
                    dtstart,
                    dtend,
                    description: None,
                    location: None,
                    href: None,
                    etag: None,
                    timezone: None,
                    rrule: None,
                    exdates_json: "[]".into(),
                    source: "local".into(),
                    synced_at: None,
                    deleted: false,
                    all_day: summary == "Whole day",
                })
                .unwrap();
        }
        let today = CalendarIntent::parse("What appointments do I have today?").unwrap();
        let reply = today.reply_in_zone(&path, now, zone).unwrap();
        assert!(reply.contains("Whole day · 2026-03-29 (all day)") && reply.contains("Spanning"));
        assert!(!reply.contains("Before") && !reply.contains("Next day"));
        let tomorrow = CalendarIntent::parse("Show my appointments tomorrow").unwrap();
        assert!(!tomorrow
            .reply_in_zone(&path, now, zone)
            .unwrap()
            .contains("Whole day"));
        let next = CalendarIntent::parse("When is my next appointment?").unwrap();
        assert!(next
            .reply_in_zone(&path, now, zone)
            .unwrap()
            .contains("Next day"));
        let named = CalendarIntent::parse(&format!(
            r#"Show my appointments today in calendar "{work}""#
        ))
        .unwrap();
        assert!(named.reply_in_zone(&path, now, zone).is_err());
    }

    #[test]
    fn a_recurring_series_prevents_an_unqualified_empty_agenda() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("calendar.db");
        let store = ExternalCalendarStore::open(&path).unwrap();
        let default = default_ics_account_id();
        let start = "2026-11-30T09:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let now = "2026-12-01T10:00:00Z".parse::<DateTime<Utc>>().unwrap();
        store.upsert_event(&akasha_store::ExternalCalendarEvent {
            id: uuid::Uuid::new_v4(),
            account_id: default,
            uid: "daily".into(),
            summary: "Daily review".into(),
            dtstart: start,
            dtend: Some(start + chrono::Duration::hours(1)),
            description: None,
            location: None,
            href: None,
            etag: None,
            timezone: None,
            rrule: Some("FREQ=DAILY".into()),
            exdates_json: "[]".into(),
            source: "ics_import".into(),
            synced_at: None,
            deleted: false,
            all_day: false,
        }).unwrap();
        let tomorrow = CalendarIntent::parse("Show my appointments tomorrow").unwrap();
        let reply = tomorrow.reply_in_zone(&path, now, Utc).unwrap();
        assert!(reply.contains("Recurring occurrences are not calculated here"));
        assert!(!reply.contains("No appointments"));
        let today = CalendarIntent::parse("Show my appointments today").unwrap();
        let initial_day = today.reply_in_zone(&path, start, Utc).unwrap();
        assert!(initial_day.contains("Daily review") && initial_day.contains("Recurring occurrences"));
        assert!(!store.has_recurring_series_before(now, Some(uuid::Uuid::new_v4())).unwrap());
    }

    #[test]
    fn local_scope_handles_dst_and_stays_explicit() {
        let now = "2026-03-29T08:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let (from, to) = bounds(Period::Today, now, &chrono_tz::Europe::Paris).unwrap();
        assert_eq!((to - from).num_hours(), 23);
        assert!(CalendarIntent::parse("Qu’ai-je demain ?").is_some());
        let account =
            CalendarIntent::parse(r#"What's on my calendar tomorrow in calendar "My Work"?"#)
                .unwrap();
        assert_eq!(account.account.as_deref(), Some("My Work"));
        assert!(CalendarIntent::parse("What about tomorrow?").is_none());
    }
}
