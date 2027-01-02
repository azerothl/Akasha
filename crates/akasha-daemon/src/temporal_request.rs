//! French temporal requests. Parsing never authorizes or performs a side effect.
//! The caller owns session binding, persistence and uniqueness of cancellation matches.
use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::Tz;
use regex::Regex;

macro_rules! rx {
    ($s:literal) => {{
        static RE: std::sync::LazyLock<Regex> =
            std::sync::LazyLock::new(|| Regex::new($s).expect("constant temporal grammar"));
        &*RE
    }};
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    Create(When),
    Confirm,
    Status(Kind),
    Cancel(Vec<Target>),
    Clarify(String),
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum When {
    /// Elapsed seconds from the request, independent of civil time.
    After(u64),
    Daily {
        hour: u32,
        minute: u32,
        timezone: Option<String>,
        tomorrow: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Reminder,
    Daily,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Target {
    pub kind: Option<Kind>,
    pub terms: Vec<String>,
}

/// Resolve civil time in its own zone. Skip missing wall times, and use only
/// the first occurrence of a repeated hour, even on a restart between folds.
pub fn first_daily(
    now: DateTime<Utc>,
    timezone: Tz,
    hour: u32,
    minute: u32,
    tomorrow: bool,
) -> Option<DateTime<Utc>> {
    let today = now.with_timezone(&timezone).date_naive();
    let mut day = if tomorrow { today.succ_opt()? } else { today };
    loop {
        let local = day.and_hms_opt(hour, minute, 0)?;
        if let Some(at) = timezone.from_local_datetime(&local).earliest() {
            if at.with_timezone(&Utc) > now {
                return Some(at.with_timezone(&Utc));
            }
        }
        day = day.succ_opt()?;
    }
}

fn first(text: &str) -> &str {
    let text = text.trim();
    rx!(r"[.!?](?:\s|$)")
        .split(text)
        .next()
        .unwrap_or("")
        .trim()
}

fn daily() -> &'static Regex {
    rx!(
        r"(?i)\b(?:chaque (?:jour|matin|soir|journée)|tous les (?:jours|matins|soirs)|quotidien(?:ne|nement)?)\b"
    )
}

// The scheduler stores an unbounded daily rule. It cannot represent a
// subset of days, an end point or a maximum number of occurrences.
fn recurrence_limit() -> &'static Regex {
    rx!(r"(?ix)\b(?:
        (?:lundi|mardi|mercredi|jeudi|vendredi|samedi|dimanche)s?
        |jours?\s+(?:ouvr[ée]s?|ouvrables?|f[ée]ri[ée]s?)
        |week[-\s]?ends?|en\s+semaine
        |(?:pendant|durant|jusqu['’]|sauf|except[ée]|hors\s+jours?)
        |(?:pour|sur|les)\s+[\pL\d-]+\s+(?:prochaine?s?\s+)?(?:jours?|semaines?|mois|ans?|ann[ée]es?|fois|occurrences?)
        |\d+\s+(?:prochaine?s?\s+(?:jours?|semaines?)|mois|ans?|ann[ée]es?|fois|occurrences?)
    )\b")
}

// Look for bare durations only after masking the source title. Finding
// them earlier consumes the unit in overlapping phrases like "2 jours ouvrés".
fn limited_recurrence(timing: &str) -> bool {
    recurrence_limit().is_match(timing)
        || rx!(r"(?i)\b\d+\s+(?:jours?|semaines?)\b").is_match(timing)
}

fn tomorrow() -> &'static Regex {
    rx!(r"(?i)\b(?:(?:[àa] partir de|d[eè]s) )?demain\b")
}

fn clock() -> &'static Regex {
    rx!(
        r"(?i)\b(?:[àa]\s+)?(?:(\d{1,2})\s*(?:[:]\s*(\d{2})|(?:h|heures?)(?:\s*(\d{1,2}))?)|(?:midi|minuit))\b(?:\s+du (?:soir|matin))?"
    )
}

// Read day periods only from the recurrence and clock expressions, in either
// order. Words in the subject of the search do not qualify the hour.
fn qualified_hour(hour: u32, text: &str, clock: Option<&str>) -> Option<u32> {
    let mut morning = false;
    let mut evening = false;
    for phrase in daily().find_iter(text).map(|m| m.as_str()).chain(clock) {
        morning |= rx!(r"(?i)\bmatins?\b").is_match(phrase);
        evening |= rx!(r"(?i)\bsoirs?\b").is_match(phrase);
    }
    if morning && (evening || hour >= 12) {
        return None;
    }
    if evening && (1..=11).contains(&hour) {
        return Some(hour + 12);
    }
    Some(hour)
}

fn time_of_day(c: &regex::Captures<'_>, context: &str) -> Option<(u32, u32)> {
    let hour: u32 = match c.get(1) {
        Some(h) => h.as_str().parse().ok()?,
        None if c[0].to_lowercase().contains("minuit") => 0,
        None => 12,
    };
    let minute = c
        .get(2)
        .or_else(|| c.get(3))
        .map_or(Some(0), |m| m.as_str().parse::<u32>().ok())?;
    let hour = qualified_hour(hour, context, Some(&c[0]))?;
    chrono::NaiveTime::from_hms_opt(hour, minute, 0)?;
    Some((hour, minute))
}

fn delay() -> &'static Regex {
    rx!(
        r"(?i)\b(?:(?:dans|d['’]ici|apr[eè]s|au bout de)\s+)?(?:(?:une?\s+)?(demi[- ]heure|quart d['’]heure)|(\d+|une?|deux|trois|quatre|cinq|six|sept|huit|neuf|dix|onze|douze|quinze|vingt|trente|quarante|cinquante|soixante)\s*(secondes?|sec|s|minutes?|min|heures?|h|jours?|semaines?)(?:\s*(?:et\s+)?(?:(\d{1,2})\s*(?:min(?:utes?)?)?|demie|(?:un\s+)?quart|trois\s+quarts))?)\b"
    )
}

fn seconds(c: &regex::Captures<'_>) -> Option<u64> {
    if let Some(part) = c.get(1) {
        return Some(if part.as_str().to_lowercase().starts_with("demi") {
            1800
        } else {
            900
        });
    }
    let count = match c.get(2)?.as_str().to_lowercase().as_str() {
        "un" | "une" => 1,
        "deux" => 2,
        "trois" => 3,
        "quatre" => 4,
        "cinq" => 5,
        "six" => 6,
        "sept" => 7,
        "huit" => 8,
        "neuf" => 9,
        "dix" => 10,
        "onze" => 11,
        "douze" => 12,
        "quinze" => 15,
        "vingt" => 20,
        "trente" => 30,
        "quarante" => 40,
        "cinquante" => 50,
        "soixante" => 60,
        s => s.parse::<u32>().ok()?,
    };
    let scale: u64 = match c.get(3)?.as_str().to_lowercase().as_str() {
        "h" | "heure" | "heures" => 3600,
        "jour" | "jours" => 86400,
        "semaine" | "semaines" => 604800,
        "min" | "minute" | "minutes" => 60,
        _ => 1,
    };
    let minutes = if let Some(m) = c.get(4) {
        m.as_str().parse::<u64>().ok()?
    } else {
        match c[0].split_whitespace().next_back()?.to_lowercase().as_str() {
            "quart" => 15,
            "demie" => 30,
            "quarts" => 45,
            _ => 0,
        }
    };
    if (scale != 3600 && minutes > 0) || minutes >= 60 {
        return None;
    }
    let value = u64::from(count) * scale + minutes * 60;
    // Ensure downstream duration arithmetic is representable.
    chrono::Duration::try_seconds(value.try_into().ok()?)?;
    (value > 0).then_some(value)
}

fn zone_pattern() -> &'static Regex {
    rx!(
        r"(?i)\b(?:(?:heure (?:locale )?(?:de |d['’])|fuseau (?:horaire )?(?:de |d['’])?)?([a-z][a-z_+-]*(?:/[a-z0-9_+-]+){1,2}|utc|gmt)|(?:heure (?:locale )?(?:de |d['’])|fuseau (?:horaire )?(?:de |d['’])?)([\pL_-]+(?: (?-i:\p{Lu})[\pL_-]+)?))\b"
    )
}

fn zone_name(c: &regex::Captures<'_>) -> Option<String> {
    let name = c.get(1).or_else(|| c.get(2))?.as_str().replace(' ', "_");
    if let Ok(zone) = name.parse::<Tz>() {
        return Some(zone.to_string());
    }
    let mut zones = chrono_tz::TZ_VARIANTS.iter().filter(|z| {
        let iana = z.name();
        iana.eq_ignore_ascii_case(&name)
            || (c.get(2).is_some()
                && iana
                    .rsplit('/')
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&name)))
    });
    let zone = zones.next()?;
    zones.next().is_none().then(|| zone.to_string())
}

fn clean(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || ",.:;!?()–—".contains(c))
}

fn opener() -> &'static Regex {
    rx!(
        r"(?i)^(?:s['’]il (?:te|vous) pla[iî]t,?\s+)?(?:(?:peux-tu|pourrais-tu|pouvez-vous|tu peux|je (?:veux|souhaite|voudrais)(?: que tu)?|merci de)\s+)?(?:me\s+)?"
    )
}

fn action() -> &'static Regex {
    rx!(
        r"(?i)^(?:(?:rappel(?:le|ez)[- ]moi|rappeler|pr[ée]viens[- ]moi|avertis[- ]moi|notifie[- ]moi)|(?:(?:programme[rz]?|cr[ée]e[rz]?|planifie[rz]?|ajoute[rz]?|mets en place|lance[rz]?|fais|effectue[rz]?|faire)\s+)?(?:(?:une?|le|la)\s+)?(?:rappel|alerte|veille|recherche|t[âa]che)|(?:cherche[rz]?|recherche[rz]?|surveille[rz]?|v[ée]rifie[rz]?|r[ée]sume[rz]?))\b"
    )
}

// Source titles are task data, even when they contain clocks or IANA names.
// Quoted titles have explicit boundaries. An unquoted title can be followed
// by a comma, a recurrence or a time introduced by a preposition.
fn source_title(text: &str) -> Option<std::ops::Range<usize>> {
    let start = rx!(r"(?i)\s+(?:dans|depuis|parmi)\s+(?:(?:le|la|les|mon|ma)\s+)?(?:fichier|document)\s+(?:local\s+)?").find(text)?.end();
    let tail = &text[start..];
    if let Some(quoted) = rx!(r#"^(?:«[^»]+»|"[^"]+")"#).find(tail) {
        return Some(start..start + quoted.end());
    }
    let end = [
        tail.find([',', ';']),
        daily().find(tail).map(|m| m.start()),
        clock()
            .find_iter(tail)
            .find(|m| rx!(r"(?i)^[àa]\s").is_match(m.as_str()))
            .map(|m| m.start()),
        delay()
            .captures_iter(tail)
            .find(relative)
            .and_then(|c| c.get(0))
            .map(|m| m.start()),
        tomorrow().find(tail).map(|m| m.start()),
        // Bare durations can be part of a title. Only break an unquoted
        // source when a qualifier introduces a separate restriction.
        recurrence_limit()
            .find_iter(tail)
            .find(|m| m.start() > 0)
            .map(|m| m.start()),
    ]
    .into_iter()
    .flatten()
    .min()
    .unwrap_or(tail.len());
    (end > 0).then_some(start..start + end)
}

fn timing_text(text: &str) -> std::borrow::Cow<'_, str> {
    let mut view = std::borrow::Cow::Borrowed(text);
    if let Some(title) = source_title(text) {
        view.to_mut().replace_range(title, " ");
    }
    view
}

fn strip_when(text: &str) -> String {
    if let Some(title) = source_title(text) {
        let before = strip_schedule(&text[..title.start]);
        let after = strip_schedule(&text[title.end..]);
        return format!("{before} {} {after}", text[title].trim())
            .trim()
            .to_owned();
    }
    strip_schedule(text)
}

// A duration without a relative marker can be part of the task itself.
// Remove only the selected schedule, including when it follows the subject.
fn strip_schedule(text: &str) -> String {
    let mut s = text.to_owned();
    let timing = delay()
        .captures_iter(text)
        .find(relative)
        .and_then(|c| c.get(0))
        .or_else(|| clock().find(text));
    if let Some(span) = timing {
        s.replace_range(span.range(), " ");
    }
    let s = zone_pattern().replace_all(&s, " ");
    let s = daily().replace_all(&s, " ");
    let s = tomorrow().replace_all(&s, " ");
    let s = rx!(r"(?i)\b(?:heure locale|r[ée]currente?|unique)\b").replace_all(&s, " ");
    let s = rx!(r"\s+").replace_all(&s, " ");
    clean(&s).to_string()
}

/// Retain the user's wording and any source restriction within the task itself.
pub fn topic(text: &str) -> String {
    let s = strip_when(first(text));
    let s = opener().replace(&s, "");
    let s = action().replace(&s, "");
    let s = rx!(r"(?i)^(?:(?:de|pour|sur|concernant|au sujet de)\s+|d['’])").replace(clean(&s), "");
    let s=rx!(r"(?i)(?:,?\s+(?:dans cette (?:conversation|discussion)|ici|et (?:r[ée]sume|affiche|donne)[- ](?:les|le|moi)\b.*))+$").replace(&s,"");
    clean(&s).to_string()
}

pub fn local_only(text: &str) -> bool {
    rx!(r"(?i)\b(?:locaux|local(?:e|es|ement)?|hors[- ]ligne|sans (?:acc[eè]s [àa] )?(?:le |au )?(?:web|internet|r[ée]seau)|(?:aucun|pas d[e’']|ni|interdit)\s*(?:acc[eè]s (?:[àa] |au )?)?(?:web|internet|r[ée]seau)|(?:n['’]|ne ).{0,60}\b(?:internet|web|en ligne|r[ée]seau)|(?:aucun|sans) (?:appel|envoi|service|acc[eè]s) externe)\b").is_match(text)
}

fn tokens(s: &str) -> Vec<String> {
    let s = s
        .to_lowercase()
        .replace(['é', 'è', 'ê', 'ë'], "e")
        .replace(['â', 'à'], "a")
        .replace('î', "i")
        .replace('ô', "o");
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| {
            !matches!(
                *w,
                "" | "un"
                    | "une"
                    | "le"
                    | "la"
                    | "l"
                    | "les"
                    | "de"
                    | "des"
                    | "du"
                    | "d"
                    | "sur"
                    | "pour"
                    | "a"
                    | "au"
                    | "aux"
                    | "en"
                    | "dans"
                    | "par"
                    | "et"
                    | "que"
                    | "qui"
                    | "me"
                    | "moi"
                    | "mon"
                    | "ma"
                    | "mes"
                    | "ce"
                    | "ces"
                    | "cette"
                    | "seul"
                    | "seule"
                    | "son"
                    | "sa"
                    | "ici"
                    | "concernant"
                    | "sujet"
                    | "rappel"
                    | "rappels"
                    | "alerte"
                    | "recherche"
                    | "veille"
                    | "tache"
                    | "programmation"
                    | "creation"
                    | "recurrente"
                    | "quotidien"
                    | "quotidienne"
                    | "unique"
                    | "programme"
                    | "programmee"
            )
        })
        .map(str::to_string)
        .collect()
}

fn kind(s: &str) -> Option<Kind> {
    if daily().is_match(s) || rx!(r"(?i)\b(?:veille|r[ée]currente?|r[ée]currence)\b").is_match(s)
    {
        Some(Kind::Daily)
    } else if rx!(r"(?i)\b(?:rappels?|alerte)\b").is_match(s) {
        Some(Kind::Reminder)
    } else {
        None
    }
}

/// Only these follow-ups are neutral with respect to the requested mutation.
/// Check the entire message. Never treat an arbitrary suffix as commentary.
#[derive(Clone, Copy)]
enum Change {
    Create(Kind),
    Cancel,
    Confirm,
}

fn thread_destination() -> &'static Regex {
    rx!(r"(?ix)(?:^|[\s,])(?:(?:uniquement|seulement)\s+)?
        (?:ici|dans\s+(?:ce\s+(?:fil|chat)|cette\s+(?:conversation|discussion|session)))
        (?:\s+(?:uniquement|seulement))?$")
}

fn current_thread(clause: &str) -> bool {
    thread_destination()
        .find(clause)
        .is_some_and(|m| m.start() == 0)
}

// In the task itself, commas can be part of the subject and a bare
// location is not a delivery instruction. Follow-up clauses, in contrast,
// have already been checked in full by neutral_suffix.
pub(super) fn requires_thread(text: &str) -> bool {
    let head = first(text);
    let explicit = thread_destination().find(head).is_some_and(|m| {
        let phrase = m.as_str().trim_start_matches([',', ' ']).trim();
        !phrase.eq_ignore_ascii_case("ici")
            || head[..m.start()].trim_end().ends_with(',')
            || m.as_str().starts_with(',')
    });
    explicit
        || text.trim()[head.len()..]
            .split(['.', '!', '?', ','])
            .any(|part| current_thread(part.trim()))
}

// A restriction is neutral only if the plan already guarantees it. Parse
// whole fragments, independently of their order and the task's subject.
fn proposal_constraint(clause: &str, plan: Kind) -> bool {
    if current_thread(clause) {
        return true;
    }
    if rx!(
        r"(?ix)^(?:une?\s+(?:seule?|unique)\s+(?:fois|occurrence|rappel|alerte|notification)
        |une?\s+(?:occurrence|rappel|alerte|notification)\s+unique)$"
    )
    .is_match(clause)
    {
        return plan == Kind::Reminder;
    }
    // Deferring execution is inherent in a schedule. A prohibition on
    // scheduling, or on execution at any other time, must never pass here.
    if let Some(parts) = rx!(r"(?ix)^
        (?:(?:ne\s+(?:lancez?|d[ée]marrez?|faites|fais)|n['’](?:effectuez?|ex[ée]cutez?))\s+
           (?:aucune?|pas\s+(?:de|la|le))\s+
           (recherche|veille|t[âa]che|rappel|alerte)\s+
           (?:maintenant|imm[ée]diatement|tout\s+de\s+suite)
          |(?:aucune?\s+|pas\s+d[e’']\s*)(ex[ée]cution|recherche|veille|t[âa]che|rappel|alerte)\s+imm[ée]diate?)
        $").captures(clause) {
        let (_, [target]) = parts.extract();
        return match target.to_lowercase().as_str() {
            "recherche" | "veille" => plan == Kind::Daily,
            "rappel" | "alerte" => plan == Kind::Reminder,
            _ => true,
        };
    }
    if rx!(
        r"(?i)^(?:attends? (?:ma confirmation|mon accord)|demande[- ]moi (?:confirmation|mon accord)|ne (?:programme|cr[ée]e|planifie|enregistre) rien (?:sans|avant) (?:ma confirmation|mon accord))$"
    ).is_match(clause) {
        return true;
    }
    // Consume every member of a coordinated exclusion. An unknown source,
    // condition or extra instruction makes the entire proposal ambiguous.
    if let Some(prefix) = rx!(r"(?i)^n['’]utilisez?\s+ni\s+").find(clause) {
        let mut sources = rx!(r"(?i)\s+ni\s+")
            .split(&clause[prefix.end()..])
            .peekable();
        let external = rx!(
            r"(?i)^(?:(?:le|la)\s+|l['’])?(?:internet|web|r[ée]seau|messagerie|courriel|mail|sms)$"
        );
        return sources.next().is_some_and(|s| external.is_match(s))
            && sources.peek().is_some()
            && sources.all(|s| external.is_match(s));
    }
    if !local_only(clause) {
        return false;
    }
    rx!(r"(?ix)^(?:
            (?:restez?\s+|travaillez?\s+)?(?:hors[-\s]ligne|en\s+local|localement)
            |(?:uniquement\s+|seulement\s+)?(?:(?:les|mes)\s+)?documents\s+locaux(?:\s+uniquement)?
            |(?:sans|aucun)\s+(?:envoi|appel|service|acc[eè]s)\s+externe
            |(?:sans\s+|aucun\s+|pas\s+d[e’']\s*|n['’]utilisez?\s+pas\s+)
             (?:acc[eè]s\s+)?(?:(?:[àa]|au|le)\s+)?(?:internet|web|r[ée]seau)
        )$")
    .is_match(clause)
}

fn neutral_suffix(text: &str, head: &str, change: Change) -> bool {
    let tail = text.trim()[head.len()..].trim_start();
    if head.contains(['?', '？', '!', '…', '\n', '\r']) {
        return false;
    }
    if tail.is_empty() {
        return true;
    }
    // A polite question can request a proposal, never authorize a mutation.
    let rest = match change {
        Change::Create(_) => tail.strip_prefix(['.', '!', '?']),
        Change::Cancel | Change::Confirm => tail.strip_prefix(['.', '!']),
    };
    let Some(rest) = rest else {
        return false;
    };
    rest.trim().split_inclusive(['.', '!', '?']).all(|sentence| {
        let clause = sentence.trim().trim_end_matches(['.', '!', '?']).trim();
        if clause.is_empty() {
            return false;
        }
        let question = sentence.ends_with('?');
        if !question && clause.eq_ignore_ascii_case("merci") {
            return true;
        }
        match change {
            // Plan creation already asks for confirmation, and local_only reads
            // the entire message. Do not ignore a new action or a named source.
            Change::Create(plan) => {
                !question && clause.split(',').all(|part| proposal_constraint(part.trim(), plan))
            }
            Change::Cancel => !question && rx!(
                r"(?i)^(?:ne change rien d['’]autre|ne (?:cr[ée]e|programme|ajoute) (?:pas de|aucune?) (?:nouveau |nouvelle )?(?:t[âa]che|rappel|veille|recherche|alerte)|sans rien cr[ée]er)$"
            ).is_match(clause),
            Change::Confirm => {
                let status = rx!(
                    r"(?i)^(?:(?:(?:dis[- ]moi|indique(?:[- ]moi)?|pr[ée]cise(?:[- ]moi)?|confirme[- ]moi) si |est-ce que )?(?:tu l['’]as|c['’]est|(?:il|elle|le rappel|la veille|la t[âa]che|la recherche) est)|est-(?:il|elle|ce)|l['’]as-tu|as-tu)\s+(?:(?:bien|vraiment|effectivement|d[ée]j[àa])\s+)?(?:programm[ée]|enregistr[ée]|planifi[ée]|fait)e?(?: (?:le rappel|la veille|la t[âa]che|la recherche))?$"
                );
                status.is_match(clause) || (!question && rx!(
                    r"(?i)^(?:aucun (?:envoi|appel|acc[eè]s) externe|sans (?:envoi externe|internet)|hors ligne)$"
                ).is_match(clause))
            }
        }
    })
}

fn unclear() -> Intent {
    Intent::Clarify("La demande est ambiguë. Précise l’action souhaitée en une seule instruction. Aucun changement effectué.".into())
}

fn cancellation(text: &str) -> Option<Intent> {
    let c = rx!(r"(?i)^(?:annule[rz]?|supprime[rz]?|arr[êe]te[rz]?|d[ée]sactive[rz]?)\s+(.+)$")
        .captures(text)?;
    // Punctuation and qualifiers only indicate ambiguity once the direct
    // object is a reminder or a scheduled search. Leave other commands alone.
    if !rx!(
        r"(?i)^(?:(?:tous|toutes)\s+)?(?:(?:les?|la|mes?|ma|mon|ce|cette|ces|une?)\s+|l['’])?(?:rappels?|alertes?|veilles?|(?:recherches?|t[âa]ches?)\s+(?:programm[ée]es?|planifi[ée]es?|quotidiennes?|r[ée]currentes?))\b"
    )
    .is_match(&c[1])
    {
        return None;
    }
    let mut targets = Vec::new();
    let rest = rx!(r"(?i)\s+s['’](?:ils?|elles?) (?:existe(?:nt)?|(?:est|sont) (?:d[ée]j[àa] )?(?:enregistr[ée]|programm[ée]|planifi[ée])e?s?)$").replace(&c[1], "");
    if rx!(r"(?i)\b(?:si|sinon|non|attends?|attendez|garde|plut[oô]t|finalement|conserve|pas|jamais|ne|aucun|aucune|avant|apr[eè]s)\b|\b[sn]['’]|[,;:]").is_match(&rest) {
        return Some(unclear());
    }
    let boundary = rx!(
        r"(?i)\s+(?:et|puis)\s+((?:(?:les?|la|mes?|ma|mon|ce|cette|l['’])\s*)?(?:rappels?|alerte|veille|recherche|t[âa]che)\b)"
    );
    let parts = boundary.replace_all(&rest, ";$1");
    for part in parts.split(';') {
        let target_kind = kind(part);
        if target_kind.is_none()
            && !rx!(r"(?i)\b(?:t[âa]che|recherche) programm[ée]e\b").is_match(part)
        {
            return None;
        }
        let terms = tokens(part);
        if terms.is_empty()
            || rx!(r"(?i)\b(?:tous|toutes|tout|sauf|except[ée]|mais|ou)\b").is_match(part)
        {
            return Some(Intent::Clarify(
                "Quel élément précis faut-il annuler ? Indique son objet.".into(),
            ));
        }
        let target = Target {
            kind: target_kind,
            terms,
        };
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    Some(Intent::Cancel(targets))
}

/// All topic terms must match as whole words. The caller must still check
/// there is exactly one candidate per target before cancelling anything.
pub fn matches_target(target: &Target, kind: Kind, text: &str) -> bool {
    if target.terms.is_empty() || target.kind.is_some_and(|k| k != kind) {
        return false;
    }
    let words = tokens(&topic(text));
    target.terms.iter().all(|term| words.contains(term))
}

fn assent() -> &'static Regex {
    rx!(
        r"(?i)^(?:(?:oui|d['’]accord|ok)[, ]+)?(?:je (?:confirme|valide|donne mon accord|t['’]autorise)|tu peux (?:programmer|enregistrer)|confirme[rz]?[- ]moi)\b|^(?:oui|d['’]accord|ok|je confirme|confirm[ée]|valid[ée])$"
    )
}

pub fn temporal_confirmation(text: &str) -> bool {
    let s = first(text);
    assent().is_match(s)
        && (kind(s).is_some() || rx!(r"(?i)\b(?:recherche|t[âa]che) programm[ée]e\b").is_match(s))
}

// Only an unqualified status query can be answered from the active jobs
// of this thread. Named or compound questions stay on the ordinary path.
fn status_query(text: &str) -> Option<Kind> {
    let clause = text.trim().trim_end_matches(['?', '.']).trim_end();
    let captures = rx!(
        r"(?i)^(?:(?:as-tu|avez-vous|(?:est-ce que )?(?:tu as|vous avez)|confirme[- ]moi si tu as)\s+(?:bien |d[ée]j[àa] )?(?:programm[ée]|enregistr[ée]|planifi[ée]|confirm[ée])\s+(?:le|ce|mon|la|cette|ma)\s+(rappel|alerte|veille|recherche)|(?:le|ce|mon|la|cette|ma)\s+(rappel|alerte|veille|recherche)\s+est(?:-il|-elle)?\s+(?:bien |d[ée]j[àa] )?(?:programm[ée]|enregistr[ée]|planifi[ée]|confirm[ée])e?)$"
    ).captures(clause)?;
    if !text.contains('?')
        && !rx!(r"(?i)^(?:as-tu|avez-vous|est-ce que|confirme[- ]moi)|\best-(?:il|elle)\b")
            .is_match(clause)
    {
        return None;
    }
    let object = captures.get(1).or_else(|| captures.get(2))?.as_str();
    Some(kind(object).unwrap_or(Kind::Daily))
}

fn relative(c: &regex::Captures<'_>) -> bool {
    rx!(r"(?i)^(?:dans|d['’]ici|apr[eè]s|au bout de)\s").is_match(&c[0])
}

pub fn parse(text: &str) -> Option<Intent> {
    let s = first(text);
    if s.is_empty() {
        return None;
    }
    let command = opener().replace(s, "");
    if let Some(intent) = cancellation(&command) {
        return Some(if neutral_suffix(text, s, Change::Cancel) {
            intent
        } else {
            unclear()
        });
    }
    if let Some(target) = status_query(text) {
        return Some(Intent::Status(target));
    }
    if assent().is_match(s) {
        return Some(Intent::Confirm);
    }
    let timing = timing_text(s);
    let is_daily = daily().is_match(&timing);
    let is_delay = delay().captures_iter(&timing).any(|c| relative(&c));
    if !is_daily && !is_delay {
        return None;
    }
    let body = strip_when(s);
    let verb = opener().replace(&body, "");
    if !action().is_match(&verb) {
        return None;
    }
    let plan = if is_daily {
        Kind::Daily
    } else {
        Kind::Reminder
    };
    if s.contains(';') || !neutral_suffix(text, s, Change::Create(plan)) {
        return Some(unclear());
    }
    if is_daily
        && !rx!(r"(?i)\b(?:veille|recherch(?:e|er|ez)|cherch(?:e|er|ez)|surveill(?:e|er|ez))\b")
            .is_match(&verb)
    {
        return Some(Intent::Clarify("Je peux prévoir une recherche quotidienne ou un rappel ponctuel. Lequel souhaites-tu ?".into()));
    }
    if !is_daily
        && !rx!(r"(?i)\b(?:rappels?|rappel(?:le|ez)|rappeler|alerte|pr[ée]viens|avertis|notifie)\b")
            .is_match(&verb)
    {
        return Some(Intent::Clarify("Pour une recherche quotidienne, indique une heure locale. Pour un rappel ponctuel, précise son objet et le délai.".into()));
    }
    if topic(text).is_empty() {
        return Some(Intent::Clarify("Quelle tâche faut-il prévoir ?".into()));
    }
    let s = timing.as_ref();
    if is_delay {
        if rx!(r"(?i)\d[.,]\d|\b[àa] partir").is_match(s)
            || clock()
                .find_iter(s)
                .any(|m| rx!(r"(?i)^[àa]\s").is_match(m.as_str()))
            || delay()
                .find_iter(s)
                .any(|m| rx!(r"(?i)\b[àa]\s+$").is_match(&s[..m.start()]))
        {
            return Some(Intent::Clarify(
                "Précise un seul délai en unités entières.".into(),
            ));
        }
        let mut delays = delay().captures_iter(s).filter(relative);
        if let Some(c) = delays.next() {
            let span = c.get(0).expect("matched delay");
            let rest = &s[span.end()..];
            // A conjunction may introduce a comparison, followed by a
            // duration or a fraction. Keep ordinary subject words intact.
            let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || ",;:-".contains(c));
            let joined = rx!(r"(?i)^(?:et|ou|[àa])\b\s*").replace(rest, "");
            let tail = rx!(r"(?i)^(?:plus|moins)\b\s*(?:de\s+|d['’])?").replace(&joined, "");
            // A trailing comparison followed by the reminder infinitive
            // leaves the time open. A noun phrase is still part of the task.
            let open_range = rx!(r"(?i)^(?:et|ou)\s+(?:plus|moins)(?:$|[,;]|\s+(?:de\s+|d['’])[\pL-]+(?:er|ir|re|oir)\b)")
                .is_match(rest);
            let additional = open_range
                || (tail.is_empty() && !joined.is_empty())
                || delay().find(&tail).is_some_and(|m| m.start() == 0)
                || rx!(r"(?i)^(?:(?:le\s+)?quarts?|demie?|(?:un|deux|trois|\d+)\s+(?:quarts?|tiers)|(?:\d+\s*)?[/⁄]\s*\d+)\b").is_match(&tail)
                || (c.get(4).is_some()
                    && rx!(r"(?i)^\s*(?:jours?|semaines?|heures?|h|secondes?|s|sec)\b")
                        .is_match(rest));
            if let Some(secs) = seconds(&c) {
                if !is_daily && delays.next().is_none() && !tomorrow().is_match(s) && !additional {
                    return Some(Intent::Create(When::After(secs)));
                }
            }
        }
        return Some(Intent::Clarify(
            "Précise un seul délai positif pour cette tâche.".into(),
        ));
    }
    let mut times = clock().captures_iter(s);
    let Some((hour, minute)) = times.next().and_then(|c| time_of_day(&c, s)) else {
        return Some(Intent::Clarify(
            "À quelle heure locale faut-il prévoir cette tâche chaque jour ?".into(),
        ));
    };
    if limited_recurrence(s) {
        return Some(Intent::Clarify("Seule une recherche tous les jours sans date de fin est prise en charge. Si cela te convient, reformule ta demande en ce sens.".into()));
    }
    if times.next().is_some()
        || rx!(r"(?i)\b(?:apr[eè]s[- ]demain|et demie|et quart|moins le quart|semaines?)\b")
            .is_match(s)
        || rx!(r"(?i)\b(?:[àa] partir de|d[eè]s)\b").is_match(&tomorrow().replace_all(s, ""))
    {
        return Some(Intent::Clarify(
            "Précise un horaire quotidien unique, dès aujourd’hui ou dès demain.".into(),
        ));
    }
    if rx!(r"(?i)\b(?:utc|gmt)\s*[+-]\d").is_match(s) && !rx!(r"(?i)etc/gmt").is_match(s) {
        return Some(Intent::Clarify(
            "Précise un fuseau horaire IANA pour tenir compte des changements d’heure.".into(),
        ));
    }
    let mut zones = zone_pattern().captures_iter(s);
    let timezone = match zones.next() {
        Some(c) => match zone_name(&c) {
            Some(zone) if zones.next().is_none() => Some(zone),
            _ => {
                return Some(Intent::Clarify(
                    "Quel fuseau horaire IANA faut-il utiliser ?".into(),
                ))
            }
        },
        None => None,
    };
    Some(Intent::Create(When::Daily {
        hour,
        minute,
        timezone,
        tomorrow: tomorrow().is_match(s),
    }))
}

/// A bare assent only applies to an existing, unambiguous in-session proposal.
/// A status question, change of terms or a different subject is not consent.
pub fn confirms(text: &str, original: &str) -> bool {
    let s = first(text);
    let Some(approval) = assent().find(s) else {
        return false;
    };
    let veto = rx!(
        r"(?i)\b(?:mais|non|sauf|plut[oô]t|annule|modifie|change|finalement|refuse|jamais|pas|uniquement|si|attends?|attendez|avant|ne|sans|sinon|stop)\b|\bn['’]|^confirme[rz]?[- ]moi"
    );
    if !neutral_suffix(text, s, Change::Confirm) || veto.is_match(s) {
        return false;
    }
    let Some(Intent::Create(when)) = parse(original) else {
        return false;
    };
    let mut body = clean(&s[approval.end()..]).to_owned();
    let timing = timing_text(s);
    let s = timing.as_ref();
    match when {
        When::After(secs) => {
            if kind(s) == Some(Kind::Daily)
                || tomorrow().is_match(s)
                || rx!(r"(?i)\brecherche\b").is_match(s)
            {
                return false;
            }
            // A clock reading can also match the duration grammar. Check
            // its role before removing any time expressions from the reply.
            for c in delay().captures_iter(s) {
                let span = c.get(0).expect("matched delay");
                if seconds(&c) != Some(secs)
                    || rx!(r"(?i)\b[àa]\s+$").is_match(&s[..span.start()])
                    || (!relative(&c)
                        && clock().is_match(span.as_str())
                        && !rx!(r"(?i)^\s+apr[eè]s (?:ma|la|cette) demande\b")
                            .is_match(&s[span.end()..]))
                {
                    return false;
                }
            }
            body = delay().replace_all(&body, " ").into_owned();
            if clock().is_match(&body) || zone_pattern().is_match(&body) {
                return false;
            }
            body = rx!(r"(?i)\bapr[eè]s (?:ma|la|cette) demande\b")
                .replace_all(&body, " ")
                .into_owned();
        }
        When::Daily {
            hour,
            minute,
            timezone,
            tomorrow: starts_tomorrow,
        } => {
            if kind(s) == Some(Kind::Reminder) && !rx!(r"(?i)\brappel\b").is_match(original) {
                return false;
            }
            if limited_recurrence(s) || (tomorrow().is_match(s) && !starts_tomorrow) {
                return false;
            }
            // A reply may change the period without repeating the clock.
            if qualified_hour(hour, s, None) != Some(hour) {
                return false;
            }
            // Reject a new elapsed delay, even when its hour matches
            // the proposed clock. Exclude valid clock spans such as 7 h 15.
            if delay().captures_iter(s).any(|c| relative(&c))
                || delay().is_match(&clock().replace_all(s, " "))
            {
                return false;
            }
            for c in clock().captures_iter(s) {
                if time_of_day(&c, s) != Some((hour, minute)) {
                    return false;
                }
            }
            for c in zone_pattern().captures_iter(s) {
                if timezone.is_none() || zone_name(&c) != timezone {
                    return false;
                }
            }
        }
    }
    let terms = tokens(&strip_when(&body));
    let words = tokens(&topic(original));
    terms.iter().all(|t| words.contains(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_time_and_topic() {
        for (text, secs) in [
            (
                "Dans quarante minutes, rappelle-moi de couper le four.",
                2400,
            ),
            ("Rappelle-moi dans 2 h de couper le four.", 7200),
            (
                "Rappelle-moi dans une heure et quart de couper le four.",
                4500,
            ),
            ("Rappelle-moi dans 1 h et un quart de couper le four.", 4500),
            (
                "Rappelle-moi dans une heure et trois quarts de couper le four.",
                6300,
            ),
            ("Rappelle-moi de couper le four dans une demi-heure.", 1800),
            (
                "Rappelle-moi dans deux heures et demie de couper le four.",
                9000,
            ),
            ("Crée un rappel dans 45 secondes pour couper le four.", 45),
            ("Peux-tu me rappeler dans 1h25 de couper le four ?", 5100),
        ] {
            assert_eq!(
                parse(text),
                Some(Intent::Create(When::After(secs))),
                "{text}"
            );
            assert_eq!(topic(text), "couper le four", "{text}");
        }
    }

    #[test]
    fn only_a_second_duration_extends_the_delay() {
        for subject in [
            "plus de précisions sur le devis",
            "plus précisément la date de départ",
            "moins de sucre dans le café",
            "et plus de précisions sur le devis",
            "ou moins de détails sur le voyage",
        ] {
            let text = format!("Rappelle-moi dans une heure {subject}.");
            assert_eq!(parse(&text), Some(Intent::Create(When::After(3600))));
            assert_eq!(topic(&text), subject);
        }
        for extra in [
            "plus dix minutes",
            "moins le quart",
            "et 1/3",
            "et plus dix minutes",
            "plus de dix minutes",
            "ou moins de cinq minutes",
            "ou plus",
        ] {
            let at_end = format!("Rappelle-moi de vérifier le devis dans une heure {extra}.");
            assert!(
                matches!(parse(&at_end), Some(Intent::Clarify(_))),
                "{at_end}"
            );
            let text = format!("Rappelle-moi dans une heure {extra} de vérifier le devis.");
            assert!(matches!(parse(&text), Some(Intent::Clarify(_))), "{text}");
        }
    }

    #[test]
    fn durations_in_the_subject_survive_schedule_extraction() {
        let search =
            "Chaque matin à 8 h, recherche les tarifs dans le document local Formation 2 jours.";
        assert!(matches!(
            parse(search),
            Some(Intent::Create(When::Daily { hour: 8, .. }))
        ));
        assert_eq!(
            topic(search),
            "les tarifs dans le document local Formation 2 jours"
        );
        assert!(confirms("Je confirme la recherche à 8 h.", search));
        assert!(!confirms("Je confirme la recherche dans 2 jours.", search));

        for reminder in [
            "Dans 10 minutes, rappelle-moi de lire Formation 2 jours.",
            "Rappelle-moi de lire Formation 2 jours dans 10 minutes.",
        ] {
            assert_eq!(
                parse(reminder),
                Some(Intent::Create(When::After(600))),
                "{reminder}"
            );
            assert_eq!(topic(reminder), "lire Formation 2 jours");
            assert!(confirms("Je confirme ce rappel dans 10 minutes.", reminder));
            assert!(!confirms("Je confirme ce rappel dans 2 jours.", reminder));
        }
        let reminder = "Dans une heure, rappelle-moi de réserver un atelier de 2 heures.";
        assert_eq!(parse(reminder), Some(Intent::Create(When::After(3600))));
        assert_eq!(topic(reminder), "réserver un atelier de 2 heures");
        for text in [
            "Rappelle-moi de sortir dans 1 heure ou 2 heures.",
            "Rappelle-moi de sortir dans 1 heure et 2 jours.",
            "Rappelle-moi dans 10 minutes à 2 h de sortir.",
            "Rappelle-moi de sortir dans 10 minutes à deux heures.",
            "Dans 1 heure, rappelle-moi de sortir dans 2 heures.",
        ] {
            assert!(matches!(parse(text), Some(Intent::Clarify(_))), "{text}");
        }
    }

    #[test]
    fn compatible_constraints_preserve_the_plan_and_require_consent() {
        for (request, suffix) in [
            (
                "Rappelle-moi dans 25 minutes de sortir le pain.",
                "Une seule alerte, dans cette discussion.",
            ),
            (
                "Dans 45 minutes, préviens-moi de partir.",
                "Ici uniquement. Une seule fois.",
            ),
            (
                "Chaque jour à 16 h, cherche les horaires du musée.",
                "Ne démarre pas la recherche tout de suite. Sans Internet.",
            ),
            (
                "Chaque soir à 6 h, recherche les tarifs.",
                "N’utilisez ni la messagerie ni le Web. Aucune exécution immédiate.",
            ),
        ] {
            let extended = format!("{request} {suffix}");
            let plan = parse(request);
            assert!(matches!(plan, Some(Intent::Create(_))), "{request}");
            assert_eq!(parse(&extended), plan, "{extended}");
            assert_eq!(topic(&extended), topic(request));
            assert!(confirms("Oui.", &extended));
            assert!(!confirms("Oui. Une seule fois.", &extended));
            if matches!(plan, Some(Intent::Create(When::Daily { .. }))) {
                assert!(local_only(&extended));
            }
        }
    }

    #[test]
    fn only_a_delivery_instruction_limits_the_reminder_to_chat() {
        for subject in [
            "de partir d’ici",
            "de noter le trajet jusqu'ici",
            "de revenir ici",
            "de relire « avant, ici, après »",
            "de retrouver le livre « Retour dans cette discussion »",
        ] {
            let text = format!("Dans 15 minutes, rappelle-moi {subject}.");
            assert!(!requires_thread(&text), "{text}");
        }
        for suffix in [
            " dans cette conversation.",
            " ici uniquement.",
            ", ici.",
            ". Ici.",
            ". Une seule fois, seulement ici.",
        ] {
            let text = format!("Dans 15 minutes, rappelle-moi de partir{suffix}");
            assert!(requires_thread(&text), "{text}");
        }
    }

    #[test]
    fn excluded_channels_do_not_change_the_source_scope() {
        for request in [
            "Rappelle-moi dans 25 minutes de sortir le pain.",
            "Chaque jour à 16 h, cherche les horaires dans le document local Musée.",
            "Chaque matin à 9 h, cherche les tarifs.",
        ] {
            let extended = format!("{request} N’utilise ni la messagerie ni le courriel.");
            assert!(matches!(parse(request), Some(Intent::Create(_))));
            assert_eq!(parse(&extended), parse(request));
            assert_eq!(local_only(&extended), local_only(request));
        }
    }

    #[test]
    fn constraints_must_be_exhaustive_and_compatible_with_the_proposal() {
        let daily = "Chaque jour à 16 h, cherche les tarifs.";
        let once = "Dans 30 minutes, rappelle-moi de partir.";
        for (request, suffix) in [
            (daily, "Une seule fois."),
            (daily, "Aucune recherche."),
            (daily, "Ne lance pas le rappel maintenant."),
            (once, "Aucune veille immédiate."),
            (once, "Une seule fois, , ici."),
            (daily, "Ne programme rien maintenant."),
            (
                daily,
                "Ne lance pas de recherche maintenant. Demain à 11 h.",
            ),
            (
                daily,
                "N’utilise ni Internet ni la messagerie et informe Paul.",
            ),
            (daily, "N’utilise ni Internet ni le dossier privé."),
            (
                daily,
                "Ne lance aucune recherche maintenant sauf si Paul appelle.",
            ),
            (once, "Un rappel unique ?"),
            (once, "Une seule fois, dans une autre discussion."),
            (once, "Ici. Annule tout."),
            (once, "Un seul rappel, mais demain."),
            (once, "Une seule alerte. Oui, je confirme."),
        ] {
            let text = format!("{request} {suffix}");
            assert!(matches!(parse(&text), Some(Intent::Clarify(_))), "{text}");
            assert!(!confirms("Oui.", &text));
        }
    }

    #[test]
    fn proposals_do_not_discard_additional_instructions() {
        for text in [
            "Rappelle-moi dans 5 minutes de sortir le gâteau. Crée aussi une note Courses.",
            "Rappelle-moi dans 5 minutes de sortir le gâteau. Merci ! Annule le rappel.",
            "Peux-tu me rappeler de partir dans une heure ? Envoie aussi un message.",
            "Dans 10 minutes, rappelle-moi de partir.\nJe confirme.",
            "Rappelle-moi dans 5 minutes de partir\nProgramme une recherche.",
            "Rappelle-moi dans 5 minutes de partir ; crée une note.",
            "Chaque jour à 8 h, recherche les tarifs. Sans Internet. Envoie un résumé.",
            "Chaque jour à 8 h, recherche les tarifs. Reste hors ligne et crée une note.",
            "Chaque jour à 8 h, recherche les tarifs. Utilise uniquement le document local Ponant.",
        ] {
            assert!(matches!(parse(text), Some(Intent::Clarify(_))), "{text}");
            assert!(!confirms("Oui.", text), "{text}");
        }
    }

    #[test]
    fn proposals_keep_polite_requests_confirmation_and_offline_constraints() {
        for text in [
            "Peux-tu me rappeler de partir dans une heure ? Merci !",
            "Rappelle-moi de partir dans une heure. Attends ma confirmation.",
            "Rappelle-moi de partir dans une heure. Ne programme rien sans mon accord.",
        ] {
            assert_eq!(
                parse(text),
                Some(Intent::Create(When::After(3600))),
                "{text}"
            );
            assert_eq!(topic(text), "partir");
            assert!(confirms("Oui.", text), "{text}");
        }
        for suffix in [
            "Sans accès à Internet.",
            "Reste hors ligne. Merci.",
            "N’utilise pas le web.",
            "Aucun appel externe.",
            "Aucun service externe.",
            "Pas d’accès au réseau.",
            "Documents locaux uniquement.",
        ] {
            let text = format!(
                "Chaque matin à 8 h, recherche les tarifs dans le document local Ponant. {suffix}"
            );
            assert!(
                matches!(
                    parse(&text),
                    Some(Intent::Create(When::Daily { hour: 8, .. }))
                ),
                "{text}"
            );
            assert_eq!(topic(&text), "les tarifs dans le document local Ponant");
            assert!(
                local_only(&format!("Recherche les tarifs. {suffix}")),
                "{suffix}"
            );
            assert!(confirms("Je confirme.", &text), "{text}");
        }
    }

    #[test]
    fn ordinary_questions_and_incomplete_instructions_are_not_creations() {
        for text in [
            "Qu’y a-t-il dans deux heures ?",
            "Le train part tous les jours à 17 h.",
            "Ne me rappelle pas de faire la vaisselle dans une heure.",
            "Chaque jour, recherche la météo.",
            "Chaque matin à 27h, cherche les livres.",
            "Chaque matin à 5h72, cherche les livres.",
            "Chaque jour à 09:00, heure de Zzz, cherche les livres.",
            "Chaque matin à 6 h rappelle-moi de courir.",
            "Dans deux jours cherche des annonces.",
            "Rappelle-moi dans 0 minute de sortir.",
            "Rappelle-moi dans une heure moins le quart de sortir.",
            "Rappelle-moi dans une heure et un tiers de sortir.",
            "Chaque jour à 09:00 et 14:30, surveille les offres.",
            "Dans 1 heure, rappelle-moi de sortir dans 2 heures.",
        ] {
            assert!(!matches!(parse(text), Some(Intent::Create(_))), "{text}");
        }
    }

    #[test]
    fn daily_rules_do_not_expand_a_limited_recurrence() {
        let base = "Recherche les tarifs chaque matin à 8 h";
        let source = "dans le document local Catalogue";
        for limit in [
            "du lundi au vendredi",
            "pendant 3 jours",
            "en semaine",
            "les jours ouvrés",
            "2 jours ouvrés",
            "3 jours ouvrables",
            "2 prochains jours",
            "pour deux semaines",
            "jusqu’au 15 mai",
        ] {
            for text in [
                format!("{base} {limit} {source}."),
                format!("{base} {source} {limit}."),
            ] {
                assert!(matches!(parse(&text), Some(Intent::Clarify(_))), "{text}");
            }
            assert!(!confirms(
                &format!("Je confirme {limit}."),
                &format!("{base} {source}.")
            ));
        }
        let quoted = format!("{base} dans le document local «Du lundi au vendredi».");
        assert!(matches!(
            parse(&quoted),
            Some(Intent::Create(When::Daily { .. }))
        ));
    }

    #[test]
    fn named_sources_are_independent_of_the_schedule() {
        for (text, title, zone) in [
            ("Chaque matin à 8 h, recherche les tarifs dans le document local UTC.", "UTC", None),
            ("Chaque jour à 8 h UTC, recherche les tarifs dans le document local Europe/Paris.", "Europe/Paris", Some("UTC")),
            ("Recherche les tarifs dans le document local GMT chaque matin à 8 h.", "GMT", None),
            ("Recherche les tarifs dans le document local «Demain à 9 h GMT» à 8 h UTC chaque jour.", "«Demain à 9 h GMT»", Some("UTC")),
        ] {
            assert_eq!(parse(text), Some(Intent::Create(When::Daily {
                hour: 8, minute: 0, timezone: zone.map(str::to_owned), tomorrow: false,
            })), "{text}");
            assert_eq!(topic(text), format!("les tarifs dans le document local {title}"));
            assert!(confirms(&format!("Je confirme la recherche dans le document local {title}."), text));
            assert!(!confirms(&format!("Je confirme la recherche dans le document local {title} à 9 h."), text));
        }
    }

    #[test]
    fn start_date_after_an_unquoted_title_is_not_part_of_the_source() {
        for start in ["demain", "dès demain", "à partir de demain"] {
            let text = format!(
                "Chaque matin à 8 h, recherche les tarifs dans le document local Ponant {start}."
            );
            assert!(
                matches!(
                    parse(&text),
                    Some(Intent::Create(When::Daily { tomorrow: true, .. }))
                ),
                "{text}"
            );
            assert_eq!(topic(&text), "les tarifs dans le document local Ponant");
        }
    }

    #[test]
    fn daily_wall_time_in_a_named_zone() {
        for (text,zone) in [
            ("Chaque matin à 6 h 45, heure de Madrid, dès demain, fais une recherche sur les horaires du musée.", "Europe/Madrid"),
            ("À partir de demain, tous les jours à 06:45 (Asia/Tokyo), cherche les horaires du musée.", "Asia/Tokyo"),
            ("Chaque jour à 6h45 UTC dès demain, recherche les horaires du musée.", "UTC"),
        ]{
            assert_eq!(parse(text),Some(Intent::Create(When::Daily{hour:6,minute:45,timezone:Some(zone.into()),tomorrow:true})),"{text}");
            assert_eq!(topic(text),"les horaires du musée","{text}");
        }
        let s = "Surveille les nouvelles offres chaque soir à 7 h. Sans accès à Internet.";
        assert_eq!(
            parse(s),
            Some(Intent::Create(When::Daily {
                hour: 19,
                minute: 0,
                timezone: None,
                tomorrow: false
            }))
        );
        assert!(local_only(s));
        assert!(!local_only(
            "Recherche les prix en ligne tous les matins à 10 h."
        ));
    }

    #[test]
    fn only_timing_expressions_qualify_the_daily_hour() {
        let morning =
            "Chaque matin à 8 h, recherche les cours du soir dans le document local Catalogue.";
        for (text, hour) in [
            (morning, 8),
            ("Recherche les cours du soir à 8 h tous les matins.", 8),
            ("Chaque jour à 8 h, recherche les cours du soir.", 8),
            (
                "À 8 h du matin, recherche les cours du soir chaque jour.",
                8,
            ),
            ("Chaque soir à 8 h, recherche les cours du matin.", 20),
            ("Recherche les cours du matin à 8 h tous les soirs.", 20),
            (
                "Chaque jour à 8 h du soir, recherche les cours du matin.",
                20,
            ),
        ] {
            assert_eq!(
                parse(text),
                Some(Intent::Create(When::Daily {
                    hour,
                    minute: 0,
                    timezone: None,
                    tomorrow: false,
                })),
                "{text}"
            );
        }
        assert_eq!(
            topic(morning),
            "les cours du soir dans le document local Catalogue"
        );
        assert!(matches!(
            parse("Chaque matin à 8 h du soir, recherche les cours."),
            Some(Intent::Clarify(_))
        ));
        assert!(matches!(
            parse("Chaque matin à 17:00 UTC, recherche les cours."),
            Some(Intent::Clarify(_))
        ));
        assert!(confirms(
            "Je confirme la recherche des cours du soir à 8 h.",
            morning
        ));
        assert!(confirms("Je confirme à 8 h du matin.", morning));
        assert!(!confirms("Je confirme à 8 h du soir.", morning));
        assert!(!confirms("Je confirme chaque soir.", morning));
        let evening = "Chaque soir à 8 h, recherche les cours du matin.";
        assert!(confirms("Je confirme à 8 h tous les soirs.", evening));
        assert!(!confirms("Je confirme chaque matin.", evening));
        assert!(!confirms("Je confirme à 8 h du matin.", evening));
    }

    #[test]
    fn civil_days_cross_dst_and_the_date_line() {
        let next = |now: &str, tz: &str, h, m, tomorrow| {
            first_daily(now.parse().unwrap(), tz.parse().unwrap(), h, m, tomorrow).unwrap()
        };
        assert_eq!(
            next("2025-03-29T05:10:00Z", "Europe/Berlin", 7, 20, true),
            "2025-03-30T05:20:00Z".parse::<DateTime<Utc>>().unwrap()
        );
        assert_eq!(
            next("2025-03-30T00:00:00Z", "Europe/Berlin", 2, 30, false),
            "2025-03-31T00:30:00Z".parse::<DateTime<Utc>>().unwrap()
        );
        assert_eq!(
            next("2025-10-26T00:31:00Z", "Europe/Berlin", 2, 30, false),
            "2025-10-27T01:30:00Z".parse::<DateTime<Utc>>().unwrap()
        );
        assert_eq!(
            next("2025-05-10T23:15:00Z", "Asia/Tokyo", 8, 15, true),
            "2025-05-11T23:15:00Z".parse::<DateTime<Utc>>().unwrap()
        );
    }

    #[test]
    fn consent_applies_to_the_proposal_only() {
        let original = "Dans deux heures, rappelle-moi de fermer les volets.";
        assert!(confirms("Oui, je confirme ce rappel unique deux heures après ma demande. Dis-moi si c’est enregistré.",original));
        assert!(confirms("Je confirme.", original));
        assert!(!temporal_confirmation("Oui, je confirme."));
        assert!(!temporal_confirmation("As-tu enregistré ce rappel ?"));
        assert!(temporal_confirmation("Je confirme ce rappel."));
        for reply in [
            "Je confirme mon achat.",
            "Je confirme la recherche.",
            "Je confirme. À 14 h.",
            "Je confirme ce rappel à 11:35.",
            "Je confirme le paiement des frais.",
            "Non, je ne confirme pas.",
            "Je confirme dans trois heures.",
            "Je confirme ce rappel ?",
            "Je confirme la veille quotidienne.",
            "Je confirme ce rappel, mais plutôt demain.",
            "Peux-tu confirmer ce rappel ?",
            "Ce rappel est-il enregistré ?",
            "Oui ?",
        ] {
            assert!(!confirms(reply, original), "{reply}");
        }
        assert!(!confirms("Oui", "Quel temps fait-il ?"));
        let recurring="Tous les matins à 7 h, heure de Rome, à partir de demain, fais une recherche sur les expositions dans le catalogue local et résume-les ici. Reste hors ligne.";
        assert!(confirms("Je confirme la recherche récurrente dans le catalogue local à 7 h, heure de Rome. Est-elle programmée ?",recurring));
        assert!(!confirms(
            "Je confirme la veille à 7 h, heure de Londres.",
            recurring
        ));
        assert!(!confirms("Je confirme la veille à 9 h.", recurring));
    }

    #[test]
    fn confirmation_preserves_elapsed_and_civil_time() {
        let reminder = "Dans deux heures, rappelle-moi de fermer les volets.";
        for text in [
            "Je confirme ce rappel à 2 h.",
            "Je confirme ce rappel à deux heures.",
            "Je confirme ce rappel à 02:00.",
        ] {
            assert!(!confirms(text, reminder), "{text}");
        }
        assert!(confirms("Je confirme ce rappel dans 2 h.", reminder));
        assert!(confirms(
            "Je confirme ce rappel 2 h après ma demande.",
            reminder
        ));

        let daily = "Chaque jour à 7 h 15 UTC, recherche les marées dans le document local Ponant.";
        for text in [
            "Je confirme la recherche dans 5 minutes.",
            "Je confirme la recherche dans 7 h 15.",
            "Je confirme la recherche à 7 h 15 dans 2 jours.",
        ] {
            assert!(!confirms(text, daily), "{text}");
        }
        assert!(confirms("Je confirme la recherche à 7 h 15 UTC.", daily));
        assert!(confirms("Je confirme la recherche à 07:15.", daily));
    }

    #[test]
    fn standalone_status_is_a_read_and_compound_confirmations_still_work() {
        for text in [
            "As-tu enregistré ce rappel ?",
            "Mon rappel est-il bien programmé ?",
            "Est-ce que tu as déjà planifié cette alerte ?",
        ] {
            assert_eq!(parse(text), Some(Intent::Status(Kind::Reminder)), "{text}");
        }
        assert_eq!(
            parse("La veille est-elle enregistrée ?"),
            Some(Intent::Status(Kind::Daily))
        );
        assert_eq!(parse("As-tu enregistré ce rappel pour Pierre ?"), None);
        assert_eq!(parse("La veille est enregistrée."), None);
        assert_eq!(
            parse("Je confirme. Est-il programmé ?"),
            Some(Intent::Confirm)
        );
    }

    #[test]
    fn unrelated_actions_do_not_trigger_temporal_ambiguity_checks() {
        for text in [
            "Supprime le fichier notes.txt, puis réponds OK.",
            "Arrête le serveur, si possible.",
            "Supprime la ligne, mais conserve le rappel.",
            "Annule la tâche en cours, sans rien créer.",
            "Désactive la fonction, puis regarde la veille.",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
        assert!(matches!(
            parse("Supprime le rappel du four, puis réponds OK."),
            Some(Intent::Clarify(_))
        ));
    }

    #[test]
    fn cancellation_cannot_hide_a_question_condition_or_veto() {
        for text in [
            "Annule le rappel du four ?",
            "Annule le rappel du four. Non, attends !",
            "Annule le rappel du four ! Ne le supprime pas.",
            "Annule le rappel du four. Vérifie le contrat.",
            "Annule le rappel du four s’il pleut.",
            "Annule le rappel du four s’il est déjà passé.",
            "Annule le rappel du four s’il existe mais attends mon accord.",
            "Annule le rappel du four. Ne crée aucune alerte. En fait, garde-le.",
            "Annule le rappel du four ? Merci.",
        ] {
            assert!(matches!(parse(text), Some(Intent::Clarify(_))), "{text}");
        }
        assert!(matches!(
            parse("Annule le rappel du four s’il existe. Ne programme aucune nouvelle alerte."),
            Some(Intent::Cancel(_))
        ));
    }

    #[test]
    fn only_a_status_follow_up_is_neutral_to_consent() {
        let proposal = "Dans deux heures, rappelle-moi de fermer les volets.";
        for text in [
            "Oui. Attends mon autorisation.",
            "Je confirme ce rappel. Quel sera le prix ?",
            "Oui. Est-il programmé ? Attends !",
            "Oui. Dis-moi si c’est enregistré avant de le créer.",
            "Je confirme ! Ne fais rien.",
            "Oui !?",
            "Oui. Sans internet. Finalement non.",
        ] {
            assert!(!confirms(text, proposal), "{text}");
        }
        for text in [
            "Oui. Est-il bien enregistré ?",
            "Je confirme ce rappel. Indique si tu l’as effectivement programmé.",
            "Je confirme. Aucun envoi externe. Est-ce fait ?",
        ] {
            assert!(confirms(text, proposal), "{text}");
        }
    }

    #[test]
    fn each_cancellation_requires_its_own_topic() {
        let s="Annule la veille quotidienne sur les expositions et le rappel des volets s’ils sont enregistrés. Ne change rien d’autre.";
        let Some(Intent::Cancel(targets)) = parse(s) else {
            panic!("missing cancellation")
        };
        assert_eq!(targets.len(), 2);
        let watch = "Chaque jour à 11 h, recherche les expositions du mois.";
        let reminder = "Dans 10 minutes rappelle-moi de fermer les volets.";
        assert!(matches_target(&targets[0], Kind::Daily, watch));
        assert!(!matches_target(&targets[0], Kind::Reminder, watch));
        assert!(!matches_target(
            &targets[1],
            Kind::Reminder,
            "fermer le volet"
        ));
        assert!(matches_target(&targets[1], Kind::Reminder, reminder));
        assert!(matches!(
            parse("Supprime tous les rappels."),
            Some(Intent::Clarify(_))
        ));
        assert_eq!(parse("Annule ma commande."), None);
    }
}
