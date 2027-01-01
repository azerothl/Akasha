//! Single-clock, sequential duration arithmetic. A start and every elapsed
//! interval must be explicit in this message. No calendar or timezone lookup.
use chrono::{NaiveDate, TimeDelta};
use regex::Regex;
use std::sync::LazyLock;

const DAY: u32 = 24 * 60;
const WEEK: [&str; 7] = [
    "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche",
];

fn minutes(s: &str) -> Option<u32> {
    static DURATION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(?:([0-9]{1,5}) min(?:ute)?s?|",
            r"([0-9]{1,4})(?:,([0-9]{1,4}))? *h(?:eures?)?",
            r"(?: *(?:et )?([0-9]{1,2})(?: *min(?:ute)?s?)?)?)$"
        ))
        .unwrap()
    });
    let c = DURATION.captures(s)?;
    if let Some(m) = c.get(1) {
        return m.as_str().parse().ok();
    }
    let hours = c[2].parse::<u32>().ok()?;
    let extra = if let Some(part) = c.get(3) {
        if c.get(4).is_some() {
            return None;
        }
        let scale = 10u32.pow(part.as_str().len() as u32);
        let value = part.as_str().parse::<u32>().ok()? * 60;
        if value % scale != 0 {
            return None;
        }
        value / scale
    } else {
        c.get(4).map_or("0", |m| m.as_str()).parse().ok()?
    };
    (extra < 60).then_some(hours * 60 + extra)
}

fn convert(text: &str) -> Option<String> {
    static CONVERT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:convertis|convertir|transforme|exprime) (.+?) en (minutes?|heures et minutes|h *et min)",
        r"(?: (?:sous la forme|au format|en) (hh?)(h|:)mm)?",
        r"(?:[.?] (?:donne|indique|ne donne que)(?: seulement| uniquement)? (?:cette durée|le résultat|la durée|le nombre))?[.?]?$"
    )).unwrap()
    });
    let cap = CONVERT.captures(text)?;
    let value = minutes(&cap[1])?;
    if cap[2].starts_with("minute") {
        return cap.get(3).is_none().then(|| value.to_string());
    }
    let width = cap.get(3).map_or(1, |v| v.as_str().len());
    let sep = cap.get(4).map_or("h", |v| v.as_str());
    Some(format!("{:0width$}{sep}{:02}", value / 60, value % 60))
}

// Both a phase and a break consume time. Parallelism and dependencies are
// intentionally absent from this grammar.
fn elapsed(line: &str) -> Option<u32> {
    static PHASE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:puis |ensuite )?(?:(?:la |le |une |un |l')?(?:(?:première|deuxième|seconde|troisième|dernière)(?: (?:phase|partie|étape))?|",
        r"pause|repas|trajet|retour|aller|étape|phase|activité|réunion|séance|cours|atelier|travail|formation|spectacle|film|pause déjeuner|",
        r"il|elle|ça|on|je|nous) )?(?:(?:dure|dureront|durera|prend|prendra|roule|marche|attend|passe|",
        r"coûte|ajoute|prévoir|il faut|de|pendant)(?: pendant)? )?(.+)$"
    )).unwrap()
    });
    minutes(&PHASE.captures(line)?[1])
}

fn finish(text: &str) -> Option<String> {
    static START: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:(?:le |la |l'|une |un |mon |ma |notre )?[\p{L}-]+ ",
        r"(?:commence|commencera|débute|part|démarre|démarrera)|départ|début|heure de départ|je pars|nous partons|on part)",
        r"(?: (?:le |un )?(\p{L}+|[0-9]{2}/[0-9]{2}/[0-9]{4}))?",
        r"(?: à| *:) ([0-9]{1,2}) *[:h] *([0-9]{2})$"
    )).unwrap()
    });
    static SPLIT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[.;] +|, +| (?:et|puis) ").unwrap());
    static ASK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:(?:quand|à quelle heure) (?:se termine|finit|arrive|arrivera)(?:-(?:t-)?(?:il|elle|on)| (?:la |le |l')[\p{L}-]+)|",
        r"(?:quelle est|donne|indique|calcule)(?: seulement| uniquement)? (?:la date et )?l'heure (?:de fin|d'arrivée|de retour)|",
        r"heure (?:de fin|d'arrivée|de retour))",
        r"(?: en hh:mm| au format hh:mm)?$"
    )).unwrap()
    });
    static STYLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:(?:donne|indique|réponds)(?: seulement| uniquement)? )?",
        r"(?:(?:le jour|la date)(?: en lettres(?: minuscules)?)? (?:puis|et) l'heure,? )?",
        r"(?:(?:au )?format |en |seulement |uniquement )?(?:(jour|jj/mm/aaaa|aaaa-mm-jj)( \| | )?)?hh:mm(?: uniquement)?$"
    )).unwrap()
    });
    let (facts, ask) = text
        .trim_end_matches(['.', '?'])
        .rsplit_once(['.', ';', '?'])?;
    let (facts, style) = if ASK.is_match(ask.trim()) {
        (facts, None)
    } else {
        let style = STYLE.captures(ask.trim())?;
        let (facts, ask) = facts.rsplit_once(['.', ';', '?'])?;
        if !ASK.is_match(ask.trim()) {
            return None;
        }
        (facts, Some(style))
    };
    let mut clauses = SPLIT.split(facts.trim());
    let start = START.captures(clauses.next()?)?;
    let hour = start[2].parse::<u32>().ok()?;
    let minute = start[3].parse::<u32>().ok()?;
    if hour >= 24 || minute >= 60 {
        return None;
    }
    let mut total = hour * 60 + minute;
    let mut seen = false;
    for line in clauses {
        let line = line.strip_prefix("après ").unwrap_or(line);
        total = total.checked_add(elapsed(line)?)?;
        seen = true;
    }
    if !seen {
        return None;
    }
    let time = format!("{:02}:{:02}", total % DAY / 60, total % 60);
    let kind = style.as_ref().and_then(|s| s.get(1)).map(|k| k.as_str());
    let separator = style
        .as_ref()
        .and_then(|s| s.get(2))
        .map_or(" ", |m| m.as_str());
    let day = total / DAY;
    let day_string = if let Some(source) = start.get(1) {
        if let Some(index) = WEEK.iter().position(|&w| w == source.as_str()) {
            if kind.is_some_and(|k| k != "jour") {
                return None;
            }
            WEEK[(index + day as usize) % 7].to_string()
        } else {
            let date = NaiveDate::parse_from_str(source.as_str(), "%d/%m/%Y")
                .ok()?
                .checked_add_signed(TimeDelta::days(day.into()))?;
            let fmt = match kind {
                Some("jour") => return None,
                Some("aaaa-mm-jj") => "%Y-%m-%d",
                _ => "%d/%m/%Y",
            };
            date.format(fmt).to_string()
        }
    } else {
        if kind.is_some() {
            return None;
        }
        return Some(time);
    };
    if style.is_some() && kind.is_none() {
        return Some(time);
    }
    Some(format!("{day_string}{separator}{time}"))
}

pub(super) fn solve(request: &str) -> Option<String> {
    if request.len() > 2048 || !request.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    let s = request
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('’', "'")
        .to_lowercase();
    if s.contains("convert") || s.starts_with("transforme") || s.starts_with("exprime") {
        // A short introductory aside may name the purpose, not another operand.
        let expr = s
            .rsplit_once(", convertis ")
            .filter(|(lead, _)| {
                lead.starts_with("à part,") && !lead.contains(|c: char| c.is_ascii_digit())
            })
            .map(|(_, rest)| format!("convertis {rest}"));
        return convert(expr.as_deref().unwrap_or(&s));
    }
    if !s.contains(':')
        && !s
            .as_bytes()
            .windows(2)
            .any(|p| p[0].is_ascii_digit() && p[1] == b'h')
        && !s.contains(" h")
    {
        return None;
    }
    finish(&s)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decimal_conversion_requires_exact_minutes() {
        assert_eq!(
            solve("Convertis 3,25 heures en heures et minutes au format HH:MM.").as_deref(),
            Some("03:15")
        );
        assert_eq!(solve("Exprime 1h16 en minutes.").as_deref(), Some("76"));
        assert_eq!(solve("Convertir 3,13 heures en minutes."), None);
    }
    #[test]
    fn rolls_over_weekends_and_leap_days() {
        let q="Le cours commence un dimanche à 23:35. La première partie dure 25 minutes. Après une pause de 10 minutes, la seconde prend 1h05. Quand finit-il ? Format jour | HH:MM.";
        assert_eq!(solve(q).as_deref(), Some("lundi | 01:15"));
        let q="Départ le 28/02/2024 à 23:55. Trajet de 12 minutes. Quelle est l’heure d’arrivée ? Format AAAA-MM-JJ HH:MM.";
        assert_eq!(solve(q).as_deref(), Some("2024-02-29 00:07"));
        assert_eq!(solve(&q.replace("28/02/2024", "29/02/2025")), None);
    }
    #[test]
    fn rejects_missing_or_conflicting_constraints() {
        let q = "La séance débute à 09:20 et dure 45 minutes. À quelle heure se termine-t-elle ?";
        assert_eq!(solve(q).as_deref(), Some("10:05"));
        for bad in [
            q.replace("09:20", "09:70"),
            q.replace("09:20", "09:20 UTC+3"),
            q.replace("45 minutes", "45 minutes en parallèle"),
            q.replace("45 minutes", "environ 45 minutes"),
            format!("{q} Réserve ce créneau."),
        ] {
            assert_eq!(solve(&bad), None, "{bad}")
        }
    }
}
