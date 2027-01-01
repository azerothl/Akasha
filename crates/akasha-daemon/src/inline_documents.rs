//! Inline document bundles. Parse a narrow explicit output contract, build one
//! set of typed facts, then serialize each view. No tools, files or model output
//! enter the calculation. An unsupported request stays on the normal chat path.
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeSet;

macro_rules! rx {
    ($s:literal) => {{
        static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
        PATTERN.get_or_init(|| Regex::new($s).expect("constant grammar"))
    }};
}
mod charts;
mod events;
mod reports;

struct Spec<'a> {
    source: &'a str,
    brief: &'a str,
    table: &'a str,
    last: &'a str,
    kinds: [&'static str; 2],
    tags: [&'a str; 3],
}

impl<'a> Spec<'a> {
    fn parse(s: &'a str) -> Option<Self> {
        if s.len() > 16384 || s.contains("```") || !s.contains('\n') {
            return None;
        }
        // Accept numbered, bulleted or plain labels. Keep the requested fence
        // spelling independently of the canonical type used for dispatch.
        let mut blocks=rx!(r"(?im)^[ \t]*(?:(?:([1-9][0-9]*)[.):\-]|[-*•])[ \t]*)?(?:(?:un|une|le|la)\s+)?(?:(?:bloc|brief|note|tableau|table|données|objet|synthèse|avis|annonce|image(?: vectorielle)?|graphique|visuel|résumé|texte|document)\s+(?:(?:en|au format)\s+)?)?(md|markdown|csv|json|svg)\b").captures_iter(s);
        let mut start = [0; 3];
        let mut tags = [""; 3];
        let mut kinds = [""; 3];
        let mut numbered = None;
        for i in 0..3 {
            let item = blocks.next()?;
            let number = item.get(1);
            if numbered
                .replace(number.is_some())
                .is_some_and(|v| v != number.is_some())
            {
                return None;
            }
            if let Some(position) = number {
                if position.as_str().parse::<usize>().ok()? != i + 1 {
                    return None;
                }
            }
            start[i] = item.get(0)?.start();
            tags[i] = item.get(2)?.as_str();
            kinds[i] = match tags[i].to_ascii_lowercase().as_str() {
                "md" | "markdown" => "md",
                "csv" => "csv",
                "svg" => "svg",
                "json" => "json",
                _ => return None,
            };
        }
        if blocks.next().is_some() || kinds[0] != "md" {
            return None;
        }
        let intro = s[..start[0]].trim();
        if !rx!(r"(?i)\b(chat|conversation|ici|dans la réponse|en ligne|blocs?|sans fichier|sans écrire|sans enregistrer)\b").is_match(s)
            || rx!(r"(?i)\b(fichier joint|enregistre|téléverse|expédie|envoie|écris sur disque|sauvegarde)\b").is_match(s)
        {return None;}
        // An optional instruction can precede the facts or separate them from
        // the three sections. Do not treat arbitrary first/last lines as facts.
        let mut source = intro;
        let instructions = rx!(
            r"(?i)^(dans (?:le chat|la conversation|la réponse)|ici\b|(?:réponds|livre|présente|retourne|génère|produis|fournis|affiche|renvoie|rends|donne)\b.*(?:blocs?|sorties|documents|supports|livrables|ici|conversation|chat)|trois blocs|délimite |aucun texte|sans texte|ne crée rien|format de sortie|sorties demandées)"
        );
        while let Some((head, rest)) = source.split_once('\n') {
            if !instructions.is_match(head.trim()) {
                break;
            }
            source = rest.trim();
        }
        while let Some((rest, tail)) = source.rsplit_once('\n') {
            if !instructions.is_match(tail.trim()) {
                break;
            }
            source = rest.trim();
        }
        if source.is_empty() {
            return None;
        }
        Some(Self {
            source,
            brief: &s[start[0]..start[1]],
            table: &s[start[1]..start[2]],
            last: &s[start[2]..],
            kinds: [kinds[1], kinds[2]],
            tags,
        })
    }

    fn header(&self, n: usize) -> Option<&'a str> {
        let header = cap(rx!(r#"(?i)(?:en[- ]?tête|colonnes|première ligne)(?: exact(?:e)?| demandée?)?\s*:?\s*[«"“]?\s*([\pL\pN_ ]+(?:;[\pL\pN_ ]+)+)"#),self.table)?.trim();
        let names = header.split(';').collect::<BTreeSet<_>>();
        (names.len() == n
            && header.split(';').count() == n
            && names.iter().all(|v| rx!(r"^\pL[\pL\pN_ ]*$").is_match(v)))
        .then_some(header)
    }
    fn unit(&self) -> Option<&'a str> {
        cap(
            rx!(
                r#"(?i)(?:suivi(?:e|s|es)? de|avec l[’']unité|unité\s*:?)\s*[«"“]\s*([\pL ]+?)\s*[»"”]"#
            ),
            self.brief,
        )
    }
    fn bundle(&self, note: String, middle: String, last: String) -> Option<String> {
        if let Some(max) = cap(rx!(r"(?i)maximum\s+(\d+)\s+mots"), self.brief) {
            if note.split_whitespace().count() > max.parse().ok()? {
                return None;
            }
        }
        let [a, b, c] = self.tags;
        Some(format!(
            "```{a}\n{note}\n```\n```{b}\n{middle}\n```\n```{c}\n{last}\n```"
        ))
    }
}

fn cap<'a>(regex: &Regex, s: &'a str) -> Option<&'a str> {
    Some(regex.captures(s)?.get(1)?.as_str())
}
fn number(s: &str) -> Option<u32> {
    if let Ok(v) = s.parse::<u32>() {
        return (v <= 1_000_000).then_some(v);
    }
    let lower = s.to_lowercase();
    let words = [
        "zéro", "un", "deux", "trois", "quatre", "cinq", "six", "sept", "huit", "neuf", "dix",
        "onze", "douze", "treize", "quatorze", "quinze", "seize", "dix-sept", "dix-huit",
        "dix-neuf", "vingt",
    ];
    if lower == "une" {
        return Some(1);
    }
    words.iter().position(|v| *v == lower).map(|p| p as u32)
}
fn label(s: &str) -> Option<&str> {
    // Restrict untrusted display text to literal labels in Markdown, SVG and
    // delimited rows. Excludes spreadsheet formula prefixes and controls.
    rx!(r#"^[\pL\pN][\pL\pN& '’"\-]{0,55}$"#)
        .is_match(s)
        .then_some(s)
}
fn csv_field(s: &str) -> String {
    if s.contains([';', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}
fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
fn object<const N: usize>(pairs: [(&str, Value); N]) -> Option<String> {
    let obj = serde_json::Map::from_iter(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)));
    (obj.len() == N).then(|| Value::Object(obj).to_string())
}
fn frame(s: &str) -> Option<(u32, u32)> {
    let size = rx!(r"(\d+)\s*[×xX]\s*(\d+)").captures(s)?;
    let (w, h) = (number(&size[1])?, number(&size[2])?);
    ((160..=4096).contains(&w) && (100..=4096).contains(&h)).then_some((w, h))
}
fn svg(w: u32, h: u32, body: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">{body}</svg>"#
    )
}

pub(crate) fn render(history: &[&str], request: &str) -> Option<String> {
    let spec = Spec::parse(request)?;
    let previous = history
        .last()
        .and_then(|s| Spec::parse(s))
        .filter(|p| p.kinds == spec.kinds);
    match spec.kinds {
        ["csv", "svg"] => charts::render(&spec, previous.as_ref()),
        ["json", "svg"] => events::render(&spec, previous.as_ref()),
        ["csv", "json"] => reports::render(&spec, previous.as_ref()),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
