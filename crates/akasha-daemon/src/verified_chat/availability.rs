//! Single-day arithmetic over explicit availability statements only.
use regex::Regex;
use std::{collections::HashSet, sync::LazyLock};

const DAY: usize = 24 * 60;

fn requested_minutes(question: &str) -> Option<usize> {
    static LENGTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:([0-9]{1,4}) *min(?:ute)?s?|([0-9]{1,2}) *h(?:eures?)?(?: *([0-9]{1,2})(?: *min(?:ute)?s?)?)?)\b").unwrap()
    });
    // Replace exactly one duration, leaving any additional conditions unmatched.
    static QUESTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?ix)^(?:pour\s+(?:une\s+réunion\s+de\s+)?@(?:\s+(?:ensemble|en\s+commun))?,?\s+)?",
            r"(?:(?:donne|indique|affiche)(?:-moi)?(?:\s+(?:uniquement|seulement))?|quel(?:le)?\s+est)\s+",
            r"(?:la\s+première\s+heure(?:\s+de\s+début)?|le\s+premier\s+(?:créneau|horaire))",
            r"(?:\s+commun(?:e)?)?(?:\s+possible)?(?:\s+(?:de|pour)\s+@(?:\s+ensemble)?)?",
            r"(?:\s+(?:au\s+format|en)\s+hh:mm)?$"
        )).unwrap()
    });
    let length = LENGTH.captures(question)?;
    if question.contains('@') || !QUESTION.is_match(&LENGTH.replace(question, "@")) {
        return None;
    }
    let minutes = if let Some(m) = length.get(1) {
        m.as_str().parse().ok()?
    } else {
        let hours: usize = length[2].parse().ok()?;
        let extra: usize = length.get(3).map_or("0", |m| m.as_str()).parse().ok()?;
        if extra >= 60 {
            return None;
        }
        hours * 60 + extra
    };
    (1..=DAY).contains(&minutes).then_some(minutes)
}

fn time(value: &str) -> Option<usize> {
    let (hour, minute) = value.split_once(['h', 'H', ':'])?;
    let hour: usize = hour.trim().parse().ok()?;
    let minute: usize = if minute.is_empty() {
        0
    } else {
        minute.trim().parse().ok()?
    };
    let total = hour * 60 + minute;
    (minute < 60 && total <= DAY).then_some(total)
}

mod constraints;
pub(super) fn solve(text: &str) -> Option<String> {
    static PERSON: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^(?:mes disponibilités(?: vont| sont)?|je suis (?:libre|disponible)|",
            r"((?-i:\p{Lu})\p{L}*(?:[-’']\p{L}+)?) est (?:libre|disponible))",
            r"(?: *: *| +)(.+)$"
        ))
        .unwrap()
    });
    static SEPARATOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i) *, *(?:(?:puis|et) )?| (?:puis|et) ").unwrap());
    static RANGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^(?:de )?([0-9]{1,2}(?: *h(?: *[0-9]{2})?|:[0-9]{2}))",
            r" *(?:à|[-–]) *([0-9]{1,2}(?: *h(?: *[0-9]{2})?|:[0-9]{2}))$"
        ))
        .unwrap()
    });

    let normalized = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('’', "'");
    let parse_windows = |windows: &str| {
        let mut free = [false; DAY];
        for window in SEPARATOR.split(windows) {
            let range = RANGE.captures(window)?;
            let (start, end) = (time(&range[1])?, time(&range[2])?);
            if start >= end {
                return None;
            }
            free[start..end].fill(true);
        }
        Some(free)
    };
    let mut clauses = normalized
        .trim_end_matches(['.', '?'])
        .split(['.', ';', '?'])
        .map(str::trim)
        .peekable();
    let mut people = HashSet::new();
    let mut common = [true; DAY];
    while let Some(person) = clauses.peek().and_then(|line| PERSON.captures(line)) {
        clauses.next();
        let name = person.get(1).map_or("", |m| m.as_str()).to_lowercase();
        // A second statement for the same person might be a correction.
        if matches!(
            name.as_str(),
            "il" | "elle"
                | "on"
                | "moi"
                | "personne"
                | "chacun"
                | "chacune"
                | "lundi"
                | "mardi"
                | "mercredi"
                | "jeudi"
                | "vendredi"
                | "samedi"
                | "dimanche"
        ) || !people.insert(name)
        {
            return None;
        }
        let free = parse_windows(&person[2])?;
        for (available, member) in common.iter_mut().zip(free) {
            *available &= member;
        }
    }

    let mut terms: Vec<_> = clauses.collect();
    if terms.last().is_some_and(|s| {
        matches!(
            s.to_lowercase().as_str(),
            "ne réserve rien" | "sans réservation"
        )
    }) {
        terms.pop();
    }
    if people.len() >= 2 && terms.len() == 1 {
        if let Some(duration) = requested_minutes(terms[0]) {
            return constraints::first_free(&common, duration, 0, 0, 1, false);
        }
    }
    constraints::search(common, people.len(), &terms, parse_windows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intersects_every_participant_without_bridging_breaks() {
        let request = "Je suis disponible de 7 h à 11 h. Lin est libre de 07:10 à 07:40 puis de 8h05 à 10h. Éva est disponible de 7h15 à 9h30. Quel est le premier créneau commun de 1 h 15 en HH:MM ?";
        assert_eq!(solve(request).as_deref(), Some("08:05"));
        let request = "Mes disponibilités sont de 16h10 à 17h30. Ana-Maria est libre de 16h40 à 17h et de 17h à 18h. Pour 50 minutes ensemble, indique seulement la première heure de début possible au format HH:MM. Ne réserve rien.";
        assert_eq!(solve(request).as_deref(), Some("16:40"));
    }

    #[test]
    fn defaults_to_hours_and_minutes_only_when_format_is_unspecified() {
        let slots =
            "Mes disponibilités : 08:15–10:00. Léa est libre : 08:20–08:40 puis 09:25–11:00.";
        let question = "Quel est le premier créneau commun de 30 minutes";
        assert_eq!(
            solve(&format!("{slots} {question} ?")).as_deref(),
            Some("09:25")
        );
        assert_eq!(
            solve(&format!("{slots} {question} en toutes lettres ?")),
            None
        );
        assert_eq!(solve(&format!("{slots} {question} après 9h45 ?")), None);
    }

    #[test]
    fn declines_actions_ambiguity_and_unavailable_slots() {
        let query = "Donne la première heure commune pour 25 min au format HH:MM.";
        let slots = "Je suis libre de 15h à 16h. Hugo est libre de 15h30 à 17h.";
        assert_eq!(solve(&format!("{slots} {query}")).as_deref(), Some("15:30"));
        for invalid in [
            format!("{slots} {query} Réserve ce créneau."),
            format!("Consulte mon calendrier. {slots} {query}"),
            format!("{slots} Hugo est disponible de 15h à 16h. {query}"),
            format!("Je suis libre de 8h à 9h. {query}"),
            format!("{slots} {query}").replace("15h30", "15h61"),
            format!("{slots} {query}").replace("15h30", "19h"),
            format!("{slots} {query}").replace("15h30", "15h36"),
            format!("{slots} {query}").replace("Hugo", "Elle"),
            format!("{slots} {query}").replace("25 min", "0 min"),
            format!("{slots} {query}").replace("première", "dernière"),
            format!("{slots} {query}").replace("HH:MM", "JSON"),
        ] {
            assert_eq!(solve(&invalid), None, "{invalid}");
        }
    }
}
