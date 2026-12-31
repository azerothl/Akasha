//! Exact quantities for self-contained questions. Rules extract typed operands
//! from clauses, not the positions of numbers in a prompt. Unsupported units,
//! extra operands and ambiguous operations must fall back to the chat model.
use regex::Regex;
use std::sync::LazyLock;

macro_rules! re {
    ($pattern:expr) => {{
        static PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
        &*PATTERN
    }};
}

mod budgets;
mod records;
#[cfg(test)]
mod tests;

// A bound on each factor keeps products of up to two monetary amounts and
// two percentages inside i128, including intermediate scaling and sums.
fn natural(s: &str) -> Option<i128> {
    let n = s.parse::<i128>().ok()?;
    (0..=999_999_999_999).contains(&n).then_some(n)
}

fn hundredths(s: &str) -> Option<i128> {
    let (a, b) = s.split_once([',', '.']).unwrap_or((s, ""));
    let fraction = match b.len() {
        0 => 0,
        1 => natural(b)? * 10,
        2 => natural(b)?,
        _ => return None,
    };
    Some(natural(a)? * 100 + fraction)
}

fn count(s: &str) -> Option<i128> {
    match s {
        "un" | "une" => Some(1),
        "deux" => Some(2),
        "trois" => Some(3),
        "quatre" => Some(4),
        "cinq" => Some(5),
        "six" => Some(6),
        "sept" => Some(7),
        "huit" => Some(8),
        "neuf" => Some(9),
        "dix" => Some(10),
        "onze" => Some(11),
        "douze" => Some(12),
        _ => natural(s),
    }
}

fn separator(text: &str) -> Option<&'static str> {
    match () {
        _ if text.contains("barre oblique") || text.contains("par /") => Some("/"),
        _ if text.contains("barre verticale") || text.contains("par |") => Some("|"),
        _ if text.contains("virgule") || text.contains("par ,") => Some(","),
        _ if text.contains("tiret") || text.contains("par -") => Some("-"),
        _ if text.contains("une espace") || text.contains("un espace") => Some(" "),
        _ => None,
    }
}

pub(crate) fn solve(request: &str) -> Option<String> {
    if request.len() > 4096 || !request.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    let text = request
        .to_lowercase()
        .replace('’', "'")
        .replace('−', "-")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.matches('?').count() > 1
        || [
            "si on",
            "à condition",
            "sous réserve",
            "tant que",
            "en supposant",
            "ou bien",
            "comme avant",
            "même règle",
            "dans notre échange",
            "inconnu",
            "annule la question",
            "sous condition",
            "déjà mentionné",
        ]
        .iter()
        .any(|needle| text.contains(needle))
    {
        return None;
    }
    if re!(concat!(
        r"\b(?:ignore (?:le|la|tous)|précédent\w*|hypothèse|hypothétique|sauf|environ|",
        r"approximatif|éventuel|peut-être|hormis|si jamais|finalement|plutôt|supplément non|",
        r"autrefois|anciennement|exemple|tradu\w*|corrige|réécris|reformule|explique|justifie|",
        r"détaille|programme|illustration|svg|csv|markdown)\b"
    ))
    .is_match(&text)
    {
        return None;
    }
    if text.contains('€') || re!(r"\beur(?:os?)?\b").is_match(&text) {
        budgets::solve(&text)
    } else {
        records::solve(&text)
    }
}
