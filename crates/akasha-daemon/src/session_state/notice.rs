//! Changes to a single dated public event. Don't mix overlapping notices,
//! cited announcements or a conditional proposal into the confirmed data.
use regex::Regex;
use std::sync::LazyLock;
macro_rules! rx {
    ($s:literal) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new($s).unwrap());
        &*RE
    }};
}
fn count(s: &str) -> Option<i32> {
    let words = [
        "zéro", "un", "deux", "trois", "quatre", "cinq", "six", "sept", "huit", "neuf", "dix",
        "onze", "douze", "treize", "quatorze", "quinze", "seize",
    ];
    match s {
        "une" => Some(1),
        "vingt" => Some(20),
        "trente" => Some(30),
        _ => words
            .iter()
            .position(|w| *w == s)
            .map(|v| v as i32)
            .or_else(|| s.parse().ok().filter(|v| (0..=99999).contains(v))),
    }
}
fn clock(t: i32, sep: char) -> Option<String> {
    (0..1440)
        .contains(&t)
        .then(|| format!("{:02}{sep}{:02}", t / 60, t % 60))
}

fn clock_offset(q: &str) -> Option<String> {
    let c = rx!(r"\b(?:montre|horloge|pendule) (avance|retarde) de (\d{1,3}) minutes? et indique (\d{1,2})[:h](\d{2})\b").captures(q)?;
    let (h, m) = (count(&c[3])?, count(&c[4])?);
    if h >= 24 || m >= 60 || !q.contains("heure réelle") {
        return None;
    }
    let time = h * 60 + m + count(&c[2])? * if &c[1] == "avance" { -1 } else { 1 };
    let hhmm = clock(
        time.rem_euclid(1440),
        if q.contains("hhhmm") { 'h' } else { ':' },
    )?;
    if !q.contains("jour") {
        return Some(hhmm);
    }
    let w = rx!(r"\b(veille du jour affiché|jour affiché) (?:était|est) (?:un )?(\p{Ll}+)\b")
        .captures(q)?;
    let days = [
        "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche",
    ];
    let base =
        days.iter().position(|d| *d == &w[2])? as i32 + i32::from(w[1].starts_with("veille"));
    let day = (base + time.div_euclid(1440)).rem_euclid(7);
    Some(format!("{} {hhmm}", days[day as usize]))
}

pub(super) fn evidence(turns: &[&str], question: &str) -> Option<String> {
    let q = question.replace('’', "'").to_lowercase();
    if q.contains("heure réelle") && !q.contains(['«', '"', '“']) {
        return clock_offset(&q);
    }
    if ![
        "lieu", "horaire", "prix", "début", "titre", "entrée", "la fin", "fin de",
    ]
    .iter()
    .any(|k| q.contains(k))
    {
        return None;
    }
    let initial = rx!(
        r"(?i)\b(?:atelier|concert|séance|conférence|exposition|rencontre|spectacle) «\s*([^«»\r\n]{1,90}?)\s*» (?:aura lieu|se tiendra|est prévu[e]?) le ((?:lundi|mardi|mercredi|jeudi|vendredi|samedi|dimanche) \d{1,2} \p{L}+) à (\d{1,2})[h:](\d\d) (?:dans |à )(?:(?:le|la) |l')?([\p{L}\d -]{2,48})[.,]"
    );
    let mut time = None;
    let (mut venue, mut title, mut day, mut host, mut price) =
        (String::new(), String::new(), String::new(), None, None);
    for line in turns.iter().copied().chain([question]) {
        let s = line.replace('’', "'");
        let text = rx!(r#"«[^»]*»|“[^”]*”|"[^"]*"|\x60[^\x60]*\x60"#).replace_all(&s, " ");
        let low = text.to_lowercase();
        if low.contains(['«', '»', '“', '”', '"'])
            || [
                "sans effet",
                "hypothèse",
                "brouillon",
                "non validé",
                "supposons",
                "si jamais",
                "pourrait",
                "à confirmer",
            ]
            .iter()
            .any(|k| low.contains(k))
        {
            if line == question {
                return None;
            }
            continue;
        }
        if let Some(c) = initial.captures(&s) {
            if time.is_some() || count(&c[3])? > 23 || count(&c[4])? > 59 {
                return None;
            }
            title = c[1].to_owned();
            day = c[2].to_owned();
            time = Some(count(&c[3])? * 60 + count(&c[4])?);
            venue = c[5].trim().to_owned();
        }
        if time.is_none() {
            continue;
        }
        if let Some(c)=rx!(r"\b(\p{Lu}[\p{L}-]+) (?:anime|présente|dirige) (?:la séance|l'atelier|la rencontre|le spectacle)").captures(&text){
            host=Some(c[1].to_owned());
        }
        if let Some(c)=rx!(r"(?i)\b(?:déplace|transfère) (?:l'atelier|la rencontre|la séance|le concert|le spectacle) (?:à |dans )(?:(?:le|la) |l')?([\p{L}\d -]{2,48}?)(?: et |[.,])").captures(&text){
            venue=c[1].to_owned();
        }
        if let Some(c) =
            rx!(r"(?i)\b(?:titre devient|nouveau titre est) «\s*([^«»\r\n]{1,90}?)\s*»")
                .captures(&s)
        {
            title = c[1].to_owned();
        }
        for c in rx!(r"\b(?:entrée|tarif|prix du billet) (coûte|passe à|baisse de|augmente de) (\d{1,5}) (?:€|euros?)").captures_iter(&low) {
            let n=count(&c[2])?;
            price=Some(match &c[1] {
                "baisse de"=>price?-n,
                "augmente de"=>price?+n,
                _=>n
            });
        }
        if low.contains("début") || low.contains("horaire") {
            if let Some(c)=rx!(r"\b(avancé[e]?|repoussé[e]?|retardé[e]?|décale) (?:son |le )?(?:début )?de ([\p{L}0-9]+) minutes?( plus tôt| plus tard)?").captures(&low) {
                if &c[1]=="décale" && c.get(3).is_none() {return None;}
                let sign=if c[1].starts_with("avanc") || c.get(3).is_some_and(|s|s.as_str()==" plus tôt") {-1}else{1};
                time=Some(time?+sign*count(&c[2])?);
            } else if let Some(c)=rx!(r"\b(?:début|horaire) (?:passe à|fixé à|à) (\d{1,2})[:h](\d{2})").captures(&low) {
                if count(&c[2])?>59 {return None;}
                time=Some(count(&c[1])?*60+count(&c[2])?);
            } else if low.contains("avancé") || low.contains("repoussé") || low.contains("décalé") {return None;}
        }
    }
    let t = time?;
    let sep = if q.contains("hh:mm") { ':' } else { 'h' };
    let start = clock(t, sep)?;
    if q.contains("titre") && q.contains("dans l'ordre") && q.contains('|') {
        let fields = q
            .split_once("dans l'ordre")?
            .1
            .split_once('.')
            .map(|x| x.0)?;
        let mut values = Vec::new();
        // A date can itself contain a conjunction, e.g. day and month.
        // Treat the month as a component of the preceding date field.
        let fields = fields.replace(" et le mois", " avec le mois");
        for field in fields.split(" et ").flat_map(|f| f.split(',')) {
            values.push(if field.contains("titre") {
                title.clone()
            } else if field.contains("jour") {
                day.clone()
            } else if field.contains("lieu") {
                venue.clone()
            } else if field.contains("début") {
                start.clone()
            } else if field.contains("prénom") {
                host.clone()?
            } else if field.contains("prix unitaire") {
                price?.to_string()
            } else {
                return None;
            });
        }
        return Some(values.join(if q.contains(" | ") { " | " } else { "|" }));
    }
    if q.contains("lieu") && q.contains("puis l'heure") && q.contains("tiret") {
        return Some(format!("{venue} - {start}"));
    }
    if q.contains("début") && q.contains("puis la fin") && q.contains('/') {
        let c = rx!(r"\bdure (\d+) *h *(\d\d)\b").captures(&q)?;
        if count(&c[2])? > 59 {
            return None;
        }
        return Some(format!(
            "{start}/{}",
            clock(t + count(&c[1])? * 60 + count(&c[2])?, sep)?
        ));
    }
    if let Some(c) = rx!(r"\bprix pour ([\p{L}0-9]+) entrées?\b").captures(&q) {
        if q.contains("remise") || q.contains("gratuit") {
            return None;
        }
        return Some(
            price
                .filter(|v| *v >= 0)?
                .checked_mul(count(&c[1])?)?
                .to_string(),
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn change_time_and_cost_with_a_false_quote() {
        let data=["Le concert « Été » se tiendra le lundi 4 mai à 14h10 dans la salle Verte. L’entrée coûte 11 €.",
            "La direction déplace le concert à la salle Bleue et décale son début de 35 minutes plus tard.",
            "L’entrée baisse de 3 €. Un message dit « L’entrée coûte 80 €. »"];
        assert_eq!(
            evidence(&data, "Prix pour trois entrées ?").as_deref(),
            Some("24")
        );
        let q="Le début est avancé de cinq minutes. Le concert dure 1 h 40. Donne le début puis la fin HH:MM/HH:MM.";
        assert_eq!(evidence(&data, q).as_deref(), Some("14:40/16:20"));
        assert!(evidence(&data, "Prix pour trois entrées avec remise ?").is_none());
    }
    #[test]
    fn include_an_expanded_date_once_after_updates() {
        let data = ["Le concert « Rythme » aura lieu le mardi 12 mai à 17h00 dans la salle Verte. L’entrée coûte 9 €. Zoé anime la séance.",
            "La direction décale son début de 35 minutes plus tard.",
            "Le début est avancé de cinq minutes. La séance dure 1 h 15."];
        let q = "Dans l’ordre le titre, le jour avec le numéro et le mois, le lieu, le début, le prénom et le prix unitaire. Sépare par « | ».";
        assert_eq!(
            evidence(&data, q).as_deref(),
            Some("Rythme | mardi 12 mai | salle Verte | 17h30 | Zoé | 9")
        );
    }

    #[test]
    fn offset_crosses_a_week_boundary() {
        assert_eq!(evidence(&[],"La pendule retarde de 30 minutes et indique 23:45. Le jour affiché est dimanche. Jour et heure réelle ?").as_deref(),Some("lundi 00:15"));
    }
}
