//! Evaluate durations, setup/cleanup buffers and a start grid on a common day.
use super::{LazyLock, Regex, DAY};

pub(super) fn first_free(
    common: &[bool; DAY],
    duration: usize,
    before: usize,
    after: usize,
    grid: usize,
    latest: bool,
) -> Option<String> {
    let occupied = before + duration + after;
    if !(1..=DAY).contains(&duration) || occupied > DAY || grid == 0 {
        return None;
    }
    let mut run = 0;
    let mut candidate = None;
    for (minute, &free) in common.iter().enumerate() {
        run = if free { run + 1 } else { 0 };
        if run >= occupied {
            let start = minute + 1 - duration - after;
            if start % grid == 0 {
                candidate = Some(start);
                if !latest {
                    break;
                }
            }
        }
    }
    candidate.map(|start| format!("{:02}:{:02}", start / 60, start % 60))
}

fn interval(s: &str) -> Option<usize> {
    let v = match s {
        "cinq" => 5,
        "dix" => 10,
        "quinze" => 15,
        "vingt" => 20,
        "trente" => 30,
        _ => s.parse().ok()?,
    };
    (1..=DAY).contains(&v).then_some(v)
}

pub(super) fn search(
    mut common: [bool; DAY],
    people: usize,
    terms: &[&str],
    parse_windows: impl Fn(&str) -> Option<[bool; DAY]>,
) -> Option<String> {
    if terms.is_empty() || terms.len() > 8 {
        return None;
    }
    static ROOM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:la salle|le bureau|l'atelier) (?:est )?(?:ouvert|accessible|libre|disponible)e? (.+?)(?:,? (?:avec (?:des )?(?:occupations|réservations)|sauf) (.+))?$").unwrap()
    });
    static BUSY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(?:occupations|réservations|indisponibilités|créneaux occupés|pauses) *: (.+)$",
        )
        .unwrap()
    });
    static LENGTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:(?:la réunion|la séance|le rendez-vous|une permanence|l'entretien|l'atelier) (?:doit )?(?:dure|durer|prend)|",
        r"pour (?:une|notre|la|un|le) (?:réunion|séance|rendez-vous|entretien|atelier) de|durée *:) ",
        r"([0-9]{1,4}) min(?:ute)?s?(?: et (?:doit )?(?:commencer|démarrer) à un multiple de (\p{L}+|[0-9]{1,4}) minutes?)?",
        r"(?:, (.+))?$")).unwrap()
    });
    static MARGINS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:(?:il faut|prévoir|prévois)(?: la salle)? |marges *: )?([0-9]{1,4}) min(?:ute)?s? avant et ([0-9]{1,4}) min(?:ute)?s? après",
        r"(?:,? sans (?:aucun )?chevauchement)?$")).unwrap()
    });
    static ASK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:donne|indique|quel est)(?: seulement| uniquement)? le (?:(premier|dernier) (?:début|créneau)|début le plus (tôt|tardif))",
        r"(?: commun| de réunion)?(?: possible)?(?: en hh:mm| au format hh:mm)?( ou aucun si impossible)?$")).unwrap()
    });
    let mut duration = None;
    let mut margins = None;
    let mut grid = None;
    let mut query = None;
    let mut room = false;
    for raw in terms {
        let term = raw.to_lowercase();
        let mut line = term.as_str();
        if let Some(cap) = ROOM.captures(line) {
            if room {
                return None;
            }
            room = true;
            let open = parse_windows(&cap[1])?;
            let busy = if let Some(spec) = cap.get(2) {
                parse_windows(spec.as_str())?
            } else {
                [false; DAY]
            };
            for i in 0..DAY {
                common[i] &= open[i] && !busy[i]
            }
            continue;
        }
        if let Some(cap) = BUSY.captures(line) {
            let busy = parse_windows(&cap[1])?;
            for i in 0..DAY {
                common[i] &= !busy[i]
            }
            continue;
        }
        if let Some(cap) = LENGTH.captures(line) {
            if duration.is_some() {
                return None;
            }
            duration = Some(interval(&cap[1])?);
            if let Some(step) = cap.get(2) {
                grid = Some(interval(step.as_str())?)
            }
            let Some(extra) = cap.get(3) else { continue };
            line = extra.as_str();
        }
        if let Some(cap) = MARGINS.captures(line) {
            if margins.is_some() {
                return None;
            }
            margins = Some((cap[1].parse().ok()?, cap[2].parse().ok()?));
        } else if let Some(cap) = ASK.captures(line) {
            if query.is_some() {
                return None;
            }
            query = Some((
                cap.get(1).is_some_and(|v| v.as_str() == "dernier")
                    || cap.get(2).is_some_and(|v| v.as_str() == "tardif"),
                cap.get(3).is_some(),
            ));
        } else if !matches!(
            line,
            "seulement hh:mm" | "hh:mm uniquement" | "format hh:mm" | "au format hh:mm"
        ) {
            return None;
        }
    }
    if !room && people < 2 {
        return None;
    }
    let (latest, allow_empty) = query?;
    let (before, after) = margins.unwrap_or((0, 0));
    first_free(&common, duration?, before, after, grid.unwrap_or(1), latest)
        .or_else(|| allow_empty.then(|| "AUCUN".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::super::solve;
    #[test]
    fn aligns_meeting_start_not_preparation() {
        let q="Anna est libre de 9h02 à 10h10. Yves est disponible de 9h à 10h. La réunion dure 30 minutes et doit commencer à un multiple de quinze minutes. Prévoir 5 minutes avant et 8 minutes après. Quel est le premier créneau commun ? Format HH:MM.";
        assert_eq!(solve(q).as_deref(), Some("09:15"));
        assert_eq!(solve(&q.replace("quinze", "0")), None);
        assert_eq!(solve(&format!("{q} Réserve ce créneau.")), None);
        assert_eq!(solve(&q.replace("Yves", "Anna")), None);
    }
    #[test]
    fn occupied_windows_include_both_buffers() {
        let q="Le bureau est libre de 10h à 12h. Réservations : 10h à 10h30 et 11h30 à 12h. La séance dure 35 minutes. Marges : 10 minutes avant et 15 minutes après. Indique le dernier début en HH:MM ou AUCUN si impossible.";
        assert_eq!(solve(q).as_deref(), Some("10:40"));
        assert_eq!(solve(&q.replace("35", "36")).as_deref(), Some("AUCUN"));
        assert_eq!(solve(&q.replace("11h30", "11h78")), None);
    }
}
