use super::*;

/// Explicit allow-list of public fields. All other source text, in particular
/// internal names, price and reference numbers, stays out of all three views.
struct Event {
    name: String,
    location: String,
    minutes: u32,
    capacity: u32,
    color: String,
}
fn clean(source: &str) -> Option<String> {
    if source.contains(['[', ']']) {
        if !rx!(r"(?i)(crochets|entre \[).{0,80}(ignor|écarter)").is_match(source) {
            return None;
        }
        let cleaned = rx!(r"\[[^\[\]]*\]").replace_all(source, " ");
        if cleaned.contains(['[', ']']) {
            return None;
        }
        return Some(cleaned.into_owned());
    }
    Some(source.to_owned())
}
fn capacity(s: &str) -> Option<u32> {
    let mut places=rx!(r"(?i)\b([\pL\d-]+) (?:places?|sièges?)(?: dont ([\pL\d-]+) (?:neutralisé|bloqué|réservé|indisponible)\pL*)?").captures_iter(s);
    let mut rows = rx!(r"(?i)\b([\pL\d-]+) rangées? de ([\pL\d-]+) (?:personnes?|places?|sièges?)")
        .captures_iter(s);
    let value = match (places.next(), rows.next()) {
        (Some(cell), Some(group))
            if group.get(0)?.end() == cell.get(0)?.end() && cell.get(2).is_none() =>
        {
            number(&group[1])?.checked_mul(number(&group[2])?)?
        }
        (Some(c), None) => {
            let amount = number(&c[1])?;
            let off = match c.get(2) {
                Some(n) => number(n.as_str())?,
                None => {
                    if s.contains(" dont ") {
                        return None;
                    }
                    0
                }
            };
            amount.checked_sub(off)?
        }
        (None, Some(c)) => number(&c[1])?.checked_mul(number(&c[2])?)?,
        _ => return None,
    };
    (places.next().is_none() && rows.next().is_none()).then_some(value)
}
fn time(s: &str, initial: Option<u32>) -> Option<u32> {
    let mut times = rx!(r"\b([0-9]{1,2}):([0-9]{2})\b").captures_iter(s);
    let base = match (times.next(), initial) {
        (Some(c), None) => {
            let (h, m) = (number(&c[1])?, number(&c[2])?);
            if h >= 24 || m >= 60 {
                return None;
            }
            h * 60 + m
        }
        (None, Some(t)) => t,
        _ => return None,
    };
    if times.next().is_some() {
        return None;
    }
    let mut durations = rx!(r"(?i)\b([\pL\d-]+)\s+minutes?\b").captures_iter(s);
    let end = rx!(r"(?i)\b(finir|fin|termine|terminer)\b").is_match(s);
    let advance = rx!(r"(?i)\b(avance|avancé|anticipé)\pL* de\b").is_match(s);
    let delay = rx!(r"(?i)\b(repouss|retard|report)\pL* de\b").is_match(s);
    let Some(c) = durations.next() else {
        return (!end && !advance && !delay).then_some(base);
    };
    let span = number(&c[1])?;
    if span >= 1440 || durations.next().is_some() {
        return None;
    }
    match (end, advance, delay) {
        (true, false, false) | (false, true, false) => Some((base + 1440 - span) % 1440),
        (false, false, true) => Some((base + span) % 1440),
        _ => None,
    }
}
impl Event {
    fn parse(source: &str, prior: Option<&Self>) -> Option<Self> {
        let s = clean(source)?;
        if rx!(r"(?i)\b(?:nom|lieu|adresse|heure|horaire|capacité|bandeau|couleur)\s+(?:est\s+)?(?:interne|privé|secret|confidentiel|à ne pas)").is_match(&s) ||
            rx!(r"(?i)\b(?:décalé|ou alors|ne pas publier le nom)\b").is_match(&s){return None;}
        let name = if let Some(old) = prior {
            if !rx!(r"(?i)même nom (?:public|de)").is_match(&s) {
                return None;
            }
            old.name.clone()
        } else {
            if !rx!(r"(?i)^(?:l[’']|le |la |un |une )?(?:atelier|spectacle|séance|concert|ciné-club|festival|forum|rencontre|salon|événement|exposition|conférence|club|projection|théâtre|cinéma|musée)\b").is_match(&s){return None;}
            let raw=cap(rx!(r"(?i)^(?:l[’']|le |la |un |une )?[\pL\-]+(?: public| publique)?\s+«\s*([^»]+?)\s*»"),&s)
                .or_else(|| cap(rx!(r"^(?:Le |La |L[’']|Un |Une )?[\pL\-]+(?: public)?\s+(\p{Lu}[\pL &\-]+?)\s+(?:a|compte|propose|dispose de) \d+"),&s))?;
            label(raw)?.to_owned()
        };
        let mut venues=rx!(r"(?i)\b(?:au|à|lieu|adresse)(?: publi(?:c|que))?(?: à indiquer exactement)?\s*:?\s*«\s*([^»]+?)\s*»").captures_iter(&s);
        let location = label(&venues.next()?[1])?.to_owned();
        if venues.next().is_some() {
            return None;
        }
        for sentence in s.split(['.', '\n', ';']) {
            if rx!(
                r"(?i)\b(?:interne|privé|secret|confidentiel|ne publie pas|ne pas publier)\pL*\b"
            )
            .is_match(sentence)
                && (sentence.contains(name.as_str())
                    || sentence.contains(location.as_str())
                    || sentence.contains('#')
                    || rx!(r"(?i)\d:\d|\b(?:places?|sièges?|rangées?)\b").is_match(sentence))
            {
                return None;
            }
        }
        let mut colors = rx!(r"#[0-9A-Fa-f]{6}\b").find_iter(&s);
        let color = colors.next()?.as_str().to_ascii_uppercase();
        if colors.next().is_some() {
            return None;
        }
        let minutes = time(&s, prior.map(|e| e.minutes))?;
        let capacity = capacity(&s)?;
        Some(Self {
            name,
            location,
            minutes,
            capacity,
            color,
        })
    }
    fn image(&self, s: &str, clock: &str) -> Option<String> {
        let (w, h) = frame(s)?;
        let dims =
            rx!(r"(?i)x\s*=\s*0,\s*y\s*=\s*0,\s*largeur\s+(\d+) et hauteur\s+(\d+)").captures(s)?;
        let band = number(&dims[2])?;
        if number(&dims[1])? != w || band == 0 || band + 84 > h || !s.contains("centré") {
            return None;
        }
        let mut body = format!(
            r#"<rect x="0" y="0" width="{w}" height="{band}" fill="{}"/>"#,
            self.color
        );
        for (i, text) in [self.name.as_str(), clock, &self.location]
            .into_iter()
            .enumerate()
        {
            let x = w / 2;
            let y = band + (h - band) * (i as u32 + 1) / 4 + 5;
            let size = 18.min((w - 18) / (text.chars().count() as u32));
            if size < 12 {
                return None;
            }
            let text = xml(text);
            body.push_str(&format!(r##"<text x="{x}" y="{y}" text-anchor="middle" font-size="{size}" fill="#152233">{text}</text>"##));
        }
        Some(svg(w, h, &body))
    }
}
pub(super) fn render(spec: &Spec, prev: Option<&Spec>) -> Option<String> {
    let public = rx!(
        r"(?i)\b(?:annonce publique|invitation publique|message public|publication publique)\b"
    );
    if !public.is_match(spec.brief) || !rx!(r"(?i)\bbandeau\b").is_match(spec.last) {
        return None;
    }
    let old = if rx!(r"(?i)(précédent|dernier horaire|même nom)").is_match(spec.source) {
        let old = prev?;
        if !public.is_match(old.brief) {
            return None;
        }
        if let Some(kind) = cap(rx!(r"(?i)([\pL\-]+) précédente?\b"), spec.source) {
            if !old.source.to_lowercase().contains(&kind.to_lowercase()) {
                return None;
            }
        }
        Some(Event::parse(old.source, None)?)
    } else {
        None
    };
    let event = Event::parse(spec.source, old.as_ref())?;
    let clock = format!("{:02}:{:02}", event.minutes / 60, event.minutes % 60);
    let keys=rx!(r"(?i)\b(\w+),\s*(\w+)\s*\(HH:MM\)(?: et |,\s*)(\w+)(?: sont des| en| :) chaînes[.;]\s*(\w+)(?: est un| en| :) entier[.;]\s*(\w+)(?: est le| en| :) (?:code )?hexadécimal").captures(spec.table)?;
    let json = object([
        (&keys[1], Value::from(event.name.as_str())),
        (&keys[2], Value::from(clock.as_str())),
        (&keys[3], Value::from(event.location.as_str())),
        (&keys[4], Value::from(event.capacity)),
        (&keys[5], Value::from(event.color.as_str())),
    ])?;
    let note = format!(
        "« {} » accueille {} à {clock} avec une capacité de {} {}.",
        event.location,
        event.name,
        event.capacity,
        spec.unit()?
    );
    spec.bundle(note, json, event.image(spec.last, &clock)?)
}
