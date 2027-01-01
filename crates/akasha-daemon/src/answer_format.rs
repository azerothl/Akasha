//! Presentation-only repairs for bounded, tool-free chat replies.
//! A requested shape may remove decoration, never guess a missing field.
use regex::Regex;
use std::sync::LazyLock;

fn unquoted_instruction(request: &str) -> Option<String> {
    static QUOTES: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"«[^«»]*»|“[^“”]*”|"[^"]*"|\x60[^\x60]*\x60"#).unwrap());
    if request.len() > 4096 {
        return None;
    }
    let text = QUOTES.replace_all(request, " ");
    if text.contains(['«', '»', '“', '”', '"', '\x60']) {
        return None;
    }
    let q = text.to_lowercase();
    if [
        "explique",
        "justifie",
        "détaille",
        "avec le calcul",
        "avec les étapes",
        "avec explication",
        "avec une introduction",
        "avec un préambule",
        "en markdown",
        "mot pour mot",
        "à l’identique",
        "à l'identique",
    ]
    .iter()
    .any(|needle| q.contains(needle))
    {
        return None;
    }
    Some(q)
}

fn instruction(request: &str) -> Option<String> {
    static HINT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"(?i)\b(?:uniquement|seulement|exactement|sans (?:texte|commentaire|explication|markdown|libellé|espaces?|unité)|",
        r"au format|format (?:strict|exact|attendu)|sous la forme|une (?:seule )?ligne|",
        r"(?:mot|entier|nombre|prénom|code|json) seul|un seul (?:mot|entier|nombre)|",
        r"(?:objet|tableau) json|séparés? par|séparées? par|rien d.autre)\b"
    )).unwrap()
    });
    unquoted_instruction(request).filter(|s| HINT.is_match(s))
}

pub(crate) fn allow_concise(request: &str) -> bool {
    unquoted_instruction(request).is_some()
}

pub(crate) const EXACT: &str = "Respecte strictement l’ordre, la casse et les séparateurs demandés. Réponds directement sans préambule ni explication supplémentaire.";
pub(crate) const STRICT: &str = "\n\nFormat imposé. Seul le résultat est autorisé.";

pub(crate) fn guidance(request: &str) -> Option<String> {
    let q = instruction(request)?;
    let rule = if q.contains("json") {
        "Respecte les clés et types demandés. JSON brut valide, sans bloc Markdown ni commentaire."
    } else {
        EXACT
    };
    Some(rule.into())
}

#[test]
fn abstention_contractions_require_an_apostrophe() {
    for s in ["I can't", "I can’t", "I cannot"] {
        assert!(ABSTAIN.is_match(s));
    }
    assert!(!ABSTAIN.is_match("Le canot vert."));
}

// Never extract an isolated number from an error, a qualification or a denial.
pub(crate) static ABSTAIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
    r"(?i)\b(?:sauf|attention|blocage|accès|confirmer|confirmation|protection|bloqué\w*|réservé\w*|prudence|danger|limite|échec|refuse|warning|incorrect\w*|pas|aucun\w*|non|jamais|impossible|inconnu\w*|indétermin\w*|incomplet\w*|",
    r"insuffisant\w*|manqu\w*|incertain\w*|ambigu\w*|environ|approximatif\w*|peut-être|",
    r"attention|avertissement|risque\w*|danger\w*|erreur\w*|échou\w*|refus\w*|autorisation\w*|",
    r"interdit\w*|sécurité|confidentiel\w*|permission\w*|désolé\w*|ne|n['’]|",
    r"cannot|can['’]t|unable|warning|error|not|failed|denied)\b|[?≈~]"
)).unwrap()
});

fn unmark(s: &str) -> &str {
    for surrounding in ["**", "__", "\x60"] {
        if let Some(inner) = s
            .strip_prefix(surrounding)
            .and_then(|v| v.strip_suffix(surrounding))
        {
            if !inner.contains(surrounding) {
                return inner.trim();
            }
        }
    }
    s
}

fn bare_json(raw: &str) -> Option<String> {
    let value = if let Some(inner) = raw
        .strip_prefix("\x60\x60\x60")
        .and_then(|s| s.strip_suffix("\x60\x60\x60"))
    {
        let (lang, body) = inner.split_once('\n')?;
        if !matches!(lang.trim().to_ascii_lowercase().as_str(), "" | "json") {
            return None;
        }
        body.trim()
    } else {
        unmark(raw)
    };
    if value == raw || !value.starts_with(['[', '{']) {
        return None;
    }
    // Preserve key order, numeric spelling and escapes.
    serde_json::from_str::<serde_json::Value>(value).ok()?;
    Some(value.to_owned())
}

fn candidate(raw: &str) -> Option<&str> {
    static LABEL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(?:réponse(?: finale)?|résultat(?: final)?|format(?: demandé| attendu)?|solution(?: finale)?)\s*:\s*"
    ).unwrap()
    });
    let mut lines = raw.lines().map(str::trim).filter(|x| !x.is_empty()).rev();
    let last = lines.next()?;
    let last = unmark(last.strip_suffix('.').unwrap_or(last).trim());
    if let Some(label) = LABEL.find(last) {
        if lines.any(|line| LABEL.is_match(unmark(line))) {
            return None;
        }
        return Some(unmark(&last[label.end()..]));
    }
    // No extraction from a free-form explanation without a final heading.
    if let Some(prev) = lines.next() {
        let heading = unmark(prev);
        if !LABEL
            .find(heading)
            .is_some_and(|m| m.end() == heading.len())
            || lines.any(|line| LABEL.is_match(unmark(line)))
        {
            return None;
        }
    }
    Some(last)
}

fn number(q: &str, text: &str) -> Option<String> {
    static NUM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([+−-]?)\s*([0-9]+)(?:([.,])([0-9]+))?\s*(€|euros?|%|minutes?|heures?)?$")
            .unwrap()
    });
    let c = NUM.captures(text)?;
    let mut s = c[1].replace('−', "-") + &c[2];
    let frac = c.get(4).map(|m| m.as_str());
    let places = if q.contains("deux décimales") || q.contains("2 décimales") {
        Some(2)
    } else if q.contains("une décimale") || q.contains("1 décimale") {
        Some(1)
    } else {
        None
    };
    if places.is_some() || frac.is_some() {
        let fraction = frac.unwrap_or("");
        let n = places.unwrap_or(fraction.len());
        // No rounding, truncation or changes to ambiguous thousands groups.
        if fraction.len() > n || fraction.len() == 3 {
            return None;
        }
        s.push(if q.contains("virgule") {
            ','
        } else if q.contains("point décimal") {
            '.'
        } else if let Some(sep) = c.get(3) {
            sep.as_str().chars().next()?
        } else {
            ','
        });
        s.push_str(fraction);
        s.push_str(&"0".repeat(n - fraction.len()));
    }
    if c.get(5).is_some()
        && !(q.contains("sans unité")
            || q.contains("sans symbole")
            || q.contains("entier seul")
            || q.contains("un seul entier"))
    {
        return None;
    }
    Some(s)
}

fn clock(text: &str, sep: char) -> Option<String> {
    static TIME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([0-9]{1,2})\s*[hH:]\s*([0-5][0-9])$").unwrap());
    let c = TIME.captures(text)?;
    let h = c[1].parse::<u8>().ok()?;
    if h > 23 {
        return None;
    }
    Some(format!("{h:02}{sep}{}", &c[2]))
}

// Preserve the literal delimiter. Only remove whitespace when the
// request explicitly forbids it and all fields are already single atoms.
fn compact_fields(q: &str, text: &str) -> Option<String> {
    if !q.contains("sans espace") || q.contains("csv") || text.contains(['\n', '\r']) {
        return None;
    }
    let mut delimiters = q.split_whitespace().filter(|s| {
        s.chars().count() == 1
            && s.chars()
                .all(|ch| !ch.is_alphanumeric() && !".!?:".contains(ch))
            && text.contains(*s)
    });
    let sep = delimiters.next()?;
    if delimiters.any(|d| d != sep) {
        return None;
    }
    let fields = text.split(sep).map(str::trim).collect::<Vec<_>>();
    if fields.iter().any(|s| {
        s.is_empty()
            || !s
                .chars()
                .all(|ch| ch.is_alphanumeric() || "_-'’".contains(ch))
    }) {
        return None;
    }
    Some(fields.join(sep))
}

// A reply can require spaces *inside* a field but forbid padding around
// a specific delimiter. Only trim horizontal padding. Never infer a missing
// separator, split a value, or strip prose, qualifications or markup.
pub(crate) fn delimited_fields(request: &str, text: &str) -> Option<String> {
    if text.len() > 4096
        || text.contains(['\n', '\r'])
        || ABSTAIN.is_match(text)
        || text.contains("TOOL")
        || text.contains("workspace:")
        || text.contains("://")
    {
        return None;
    }
    let q = instruction(request)?;
    if !q.contains("sans espace") || q.contains("json") || q.contains("csv") {
        return None;
    }
    // Keep a quoted punctuation token as a literal. Do not search quoted
    // instructions for a formatting directive.
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"«\s*([|<>→•/])\s*»|“\s*([|<>→•/])\s*”|"\s*([|<>→•/])\s*"|\x60\s*([|<>→•/])\s*\x60"#,
        )
        .unwrap()
    });
    let plain = TOKEN.replace_all(request, "$1$2$3$4");
    let layout = unquoted_instruction(&plain)?;
    static DELIMITER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\bpar\s+(?:une?\s+)?(barre verticale|barre oblique|[|<>→•/])\s+sans espaces?\b( autour\b)?").unwrap()
    });
    let mut layouts = DELIMITER.captures_iter(&layout);
    let spec = layouts.next()?;
    if layouts.next().is_some() || layout.matches("sans espace").count() != 1 {
        return None;
    }
    let sep = match &spec[1] {
        "barre verticale" => "|",
        "barre oblique" => "/",
        literal => literal,
    };
    let fields = text
        .split(sep)
        .map(|s| s.trim_matches([' ', '\t']))
        .collect::<Vec<_>>();
    if fields.len() < 2
        || fields.iter().any(|field| {
            field.is_empty()
                || field.len() > 128
                || !field.chars().any(char::is_alphanumeric)
                || !field.chars().all(|c| {
                    c.is_alphanumeric()
                        || "_-'’+:".contains(c)
                        || (c == ' ' && spec.get(2).is_some())
                })
        })
    {
        return None;
    }
    Some(fields.join(sep))
}

fn columns(q: &str, text: &str) -> Option<String> {
    let (delimiter, sep) = if q.contains('|') && q.contains("sans espace") {
        ('|', "|")
    } else if q.contains(" | ") {
        ('|', " | ")
    } else if q.contains("point-virgule et une espace") {
        (';', "; ")
    } else if q.contains("virgule") && q.contains("sans espace") && !q.contains("décimale") {
        (',', ",")
    } else if q.contains("virgule et une espace") {
        (',', ", ")
    } else if (q.contains("barres obliques") || q.contains('/')) && q.contains("sans espace") {
        ('/', "/")
    } else {
        return None;
    };
    if !text.contains(delimiter) || q.contains("csv") {
        return None;
    }
    let mut fields = Vec::new();
    for field in text.split(delimiter) {
        let data = unmark(field.trim());
        // Never strip a label from a clock or arbitrary expression.
        let atom =
            match data.split_once(':') {
                Some((name, val))
                    if delimiter == '|'
                        && (q.contains("sans libellé")
                            || q.contains("entier")
                            || q.contains("nombre")
                            || q.contains("montant")
                            || q.contains("quantité"))
                        && name.chars().all(|c| c.is_alphabetic() || c == ' ')
                        && !name.trim().is_empty()
                        && val.trim().chars().next().is_some_and(|c| {
                            c.is_ascii_digit() || matches!(c, '-' | '−' | '+')
                        }) =>
                {
                    unmark(val.trim())
                }
                _ => data,
            };
        if atom.is_empty()
            || atom.len() > 80
            || !atom
                .chars()
                .all(|c| c.is_alphanumeric() || " ’'_-+−.,:%".contains(c))
        {
            return None;
        }
        fields.push(atom);
    }
    Some(fields.join(sep))
}

/// A quantitative presentation may benefit from checking associations
/// between historical values. It never authorizes scalar substitution:
/// a clock, units or several fields can all be part of the final answer.
/// Only use the last output clause; an operand earlier in the question
/// is not evidence that the user wants a number back.
pub(crate) fn quantitative_output(request: &str) -> bool {
    let Some(q) = unquoted_instruction(request) else {
        return false;
    };
    if q.contains(['\n', '\r']) || q.contains("json") || q.contains("csv") {
        return false;
    }
    let clause = q
        .trim_end_matches(['.', '!', ' '])
        .rsplit(['.', '?', '!'])
        .next()
        .unwrap_or("");
    clause.contains("hh:mm")
        || clause.contains("hhhmm")
        || clause.contains("sans unité")
        || clause.split(|c: char| !c.is_alphabetic()).any(|token| {
            matches!(
                token,
                "entier"
                    | "entiers"
                    | "chiffre"
                    | "chiffres"
                    | "nombre"
                    | "nombres"
                    | "montant"
                    | "montants"
                    | "décimale"
                    | "décimales"
            )
        })
}

/// Only offer a private expression for a single, unformatted integer.
pub(crate) fn single_integer(request: &str) -> bool {
    // Require a single scalar contract. A per-row integer or one field
    // of a compound answer is not permission to reduce the whole reply.
    static SHAPE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?x)\b(?:un\s+seul\s+(?:nombre\s+)?entier|",
            r"(?:nombre\s+)?entier\s+(?:seul|uniquement|seulement)|",
            r"(?:uniquement|seulement)\s+(?:(?:avec|par)\s+)?(?:un\s+|l['’])(?:nombre\s+)?entier)",
            r"(?:\s*[,]?\s*sans\s+(?:unité|texte|commentaire|explication|espace)s?)*",
            r"[.!\s]*$"
        ))
        .unwrap()
    });
    unquoted_instruction(request).is_some_and(|q| {
        !q.contains(['|', '\n', '\r'])
            && ![
                "json",
                "csv",
                "séparé",
                "par ligne",
                "par colonne",
                "pour chaque",
                "par valeur",
            ]
            .iter()
            .any(|token| q.contains(token))
            && SHAPE.is_match(&q)
    })
}

/// Only explicit, mechanically checkable contradictions justify another
/// generation. A lack of a repair, or a negative answer, is not a defect.
pub(crate) fn conflicts(request: &str, answer: &str, contextual: bool) -> bool {
    defect(request, answer, contextual).is_some()
}

pub(crate) fn defect(request: &str, answer: &str, contextual: bool) -> Option<&'static str> {
    let q = instruction(request)?;
    let value = answer.trim();
    let json = q.contains("json");
    if !(json && value.starts_with(['[', '{'])) && ABSTAIN.is_match(value) {
        return None;
    }
    if json {
        return serde_json::from_str::<serde_json::Value>(value)
            .is_err()
            .then_some("json");
    }
    if q.contains("sans espace")
        && value.contains(char::is_whitespace)
        && (!contextual || delimited_fields(request, value).as_deref() != Some(value))
    {
        return Some("spaces");
    }
    if (q.contains("un seul mot") || q.contains("mot seul")) && value.split_whitespace().count() > 1
    {
        return Some("word");
    }
    // A conflicting layout should still be reviewed. It must not enable
    // the private calculator, which requires an unambiguous single field.
    if q.contains("un seul entier") || q.contains("entier seul") || single_integer(request) {
        let digits = value.strip_prefix(['+', '-', '−']).unwrap_or(value);
        return (digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()))
            .then_some("integer");
    }
    if (q.contains("une seule ligne") || q.contains("une ligne")) && value.lines().count() > 1 {
        return Some("lines");
    }
    None
}

pub(crate) fn render(request: &str, reply: &str) -> Option<String> {
    if reply.len() > 8192 {
        return None;
    }
    let q = instruction(request)?;
    let raw = reply.trim();
    if q.contains("json") {
        return bare_json(raw);
    }
    if raw.is_empty()
        || ABSTAIN.is_match(raw)
        || raw.contains("://")
        || raw.contains("workspace:")
        || raw.contains("TOOL")
    {
        return None;
    }
    let text = candidate(raw)?;
    let result = if let Some(fields) = compact_fields(&q, text) {
        Some(fields)
    } else if q.contains("hh:mm") {
        clock(text, ':').or_else(|| columns(&q, text))
    } else if q.contains("hhhmm") {
        clock(text, 'h')
    } else if let Some(s) = columns(&q, text) {
        Some(s)
    } else if q.contains("entier")
        || q.contains("chiffres")
        || q.contains("nombre")
        || q.contains("montant")
        || q.contains("décimale")
        || q.contains("sans unité")
    {
        number(&q, text)
    } else {
        let plain = unmark(raw);
        // Keep punctuation in quoted/verbatim content. Remove a heading
        // only if candidate found a unique, explicit final answer.
        if !raw.ends_with('.') && text != plain && !text.is_empty() && !text.contains('\n') {
            Some(text.to_owned())
        } else {
            (!plain.is_empty() && !plain.contains('\n')).then(|| plain.to_owned())
        }
    }?;
    (result != raw && !result.is_empty()).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quantitative_presentation_does_not_authorize_simple_reduction() {
        for q in [
            "Deux durées. Combien ? Donne deux entiers séparés par des virgules.",
            "Début prévu ? Au format HH:MM.",
            "Combien reste-t-il ? Réponds par un entier suivi de son unité.",
        ] {
            assert!(quantitative_output(q), "{q}");
            assert!(!single_integer(q), "{q}");
        }
        for q in [
            "Un nombre a changé. Qui est premier ? Seulement son prénom.",
            "Quel chantier ? Le nom uniquement.",
            "Réponds uniquement par « entier ».",
            "Explique puis donne le montant.",
            "Donne le JSON avec un entier.",
        ] {
            assert!(!quantitative_output(q), "{q}");
        }
    }

    #[test]
    fn only_a_single_whole_answer_accepts_an_integer_selector() {
        for q in [
            "Combien ? Un seul nombre entier, sans unité.",
            "Donne seulement un entier.",
            "Entier uniquement.",
        ] {
            assert!(single_integer(q), "{q}");
        }
        for q in [
            "Écris un seul entier par ligne.",
            "Un seul entier puis une phrase.",
            "Un objet JSON avec un seul entier.",
            "Répète « un seul entier ».",
            "Pour chaque colonne, un seul entier.",
            "Explique en donnant un seul entier.",
        ] {
            assert!(!single_integer(q), "{q}");
        }
    }

    #[test]
    fn review_checks_declared_shape_and_respects_abstention() {
        let conflicts = |request: &str, answer: &str| super::conflicts(request, answer, false);
        let q = "Réponds uniquement par un seul entier.";
        assert!(!conflicts(q, "−13"));
        assert!(conflicts(q, "13 ou 14"));
        assert!(!conflicts(q, "Données insuffisantes."));
        assert!(!conflicts("Explique avec un seul entier.", "Il y en a 13."));
        assert!(conflicts("Donne un seul mot.", "Deux mots"));
        assert!(!conflicts("Donne un seul mot.", "Non"));
    }

    #[test]
    fn unquotes_valid_json_without_rewriting_string_or_number() {
        let q = "Restitue un tableau JSON sans autre texte.";
        let json = r#"[{"x":3.9900,"note":"**texte**"}]"#;
        let reply = format!("\x60\x60\x60json\n{json}\n\x60\x60\x60");
        assert_eq!(render(q, &reply).as_deref(), Some(json));
        assert_eq!(render(q, json), None);
        assert!(guidance(q).unwrap().contains("JSON"));
        assert_eq!(render(q, "\x60\x60\x60json\n[1,]\n\x60\x60\x60"), None);
        assert_eq!(render(q, &format!("Avertissement\n{reply}")), None);
    }
    #[test]
    fn signed_amounts_are_not_rounded() {
        let q = "Réponds uniquement avec le montant sans symbole, virgule et deux décimales.";
        assert_eq!(
            render(q, "Résultat : **−7.8 €**.").as_deref(),
            Some("-7,80")
        );
        assert_eq!(render(q, "+23").as_deref(), Some("+23,00"));
        assert_eq!(render(q, "−7.855 €"), None);
        assert_eq!(render(q, "-7,80"), None);
        assert_eq!(render(q, "11 € ou 14 €"), None);
    }
    #[test]
    fn final_answer_in_a_calculation() {
        let q = "Affiche deux entiers au format gauche | droite.";
        assert_eq!(
            render(q, "7 × 6 = 42\n8 × 3 = 24\nRéponse finale : **42|24**").as_deref(),
            Some("42 | 24")
        );
        assert_eq!(
            render(q, "Départ : -6 | Arrivée : 12").as_deref(),
            Some("-6 | 12")
        );
        assert_eq!(render(q, "42 || 24"), None);
        assert_eq!(render(q, "7 × 6 = 42\n8 × 3 = 24\n42|24"), None);
        assert_eq!(render(q, "Réponse : 3 | 4\nRésultat : 5 | 6"), None);
    }
    #[test]
    fn clocks_and_requested_spacing() {
        assert_eq!(
            render("Deux mots séparés par | sans espaces.", "ici | là").as_deref(),
            Some("ici|là")
        );
        assert_eq!(
            render("Deux mots reliés par • sans espaces.", "un • deux").as_deref(),
            Some("un•deux")
        );
        assert_eq!(
            render("Deux mots reliés par • sans espaces.", "un mot • deux"),
            None
        );
        assert_eq!(
            render("Un seul mot.", "Réponse : **cèdre**").as_deref(),
            Some("cèdre")
        );
        assert_eq!(
            render("Un seul mot.", "Inconnu.\nRéponse finale : cèdre"),
            None
        );
        let q = "Donne le début au format HH:MM.";
        assert_eq!(render(q, "7 h 04").as_deref(), Some("07:04"));
        assert_eq!(render(q, "26 h 04"), None);
        assert_eq!(render(q, "11:82"), None);
        assert_eq!(
            render(
                "Deux mots séparés par des virgules sans espaces.",
                "café, thé"
            )
            .as_deref(),
            Some("café,thé")
        );
        assert_eq!(
            render("Deux nombres séparés par / sans espaces.", "-5 / -6").as_deref(),
            Some("-5/-6")
        );
    }
    #[test]
    fn no_repair_without_a_clear_request_or_on_refusal() {
        assert_eq!(guidance("Traduis « donne un seul entier »."), None);
        assert_eq!(guidance("Explique en une seule ligne."), None);
        assert_eq!(render("Commente le calcul.", "**17**"), None);
        for reply in [
            "Action interdite.\nRéponse : 12",
            "Je ne peux pas confirmer.\nRésultat : 12",
            "Aucune donnée valide.\nRéponse : 12",
            "Droits insuffisants.\nRésultat : 12",
            "Erreur d’accès.\nRésultat : 12",
            "Attention, 23 est incorrect.\nRéponse : 12",
            "Données manquantes.\nRéponse : 12",
        ] {
            assert_eq!(render("Un seul entier.", reply), None, "{reply}");
        }
    }
}
