//! Cheap, local review signals for projections of shared data. These checks
//! never choose a source of truth. Different scales, dates or intentionally
//! different series can only be resolved with the original user request.
use regex::Regex;
use serde_json::Value;
use std::{collections::BTreeMap, sync::LazyLock};

pub(super) fn prose(tag: &str) -> bool {
    matches!(
        tag.to_ascii_lowercase().as_str(),
        "md" | "markdown" | "text" | "txt" | "plaintext"
    )
}

pub(super) fn table(s: &str) -> Option<(csv::StringRecord, Vec<csv::StringRecord>)> {
    dialect(s).map(|(_, headers, rows)| (headers, rows))
}

pub(super) fn dialect(s: &str) -> Option<(u8, csv::StringRecord, Vec<csv::StringRecord>)> {
    // Read only unambiguous tables with a header. A semicolon file
    // can contain comma decimals and quoted separators.
    let mut candidates = [b';', b',', b'\t'].into_iter().filter_map(|d| {
        let mut reader = csv::ReaderBuilder::new()
            .delimiter(d)
            .from_reader(s.as_bytes());
        let keys = reader.headers().ok()?.clone();
        if keys.len() < 2 {
            return None;
        }
        let rows = reader.records().collect::<Result<Vec<_>, _>>().ok()?;
        Some((d, keys, rows))
    });
    let candidate = candidates.next()?;
    candidates.next().is_none().then_some(candidate)
}

fn single(spec: &str) -> bool {
    static SINGLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:une (?:seule )?phrase|1 phrase|one sentence|a single sentence)\b")
            .unwrap()
    });
    static DISTRIBUTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:(?:phrase|sentence)\s+(?:par|pour|per|for|ou|or)|répète|répéter|repeat|chaque|each)\b").unwrap()
    });
    let spec = super::super::QUOTED.replace_all(spec, " ");
    SINGLE.is_match(&spec) && !DISTRIBUTED.is_match(&spec)
}

pub(super) fn one_sentence(tag: &str, spec: &str) -> bool {
    prose(tag) && single(spec)
}

// Only an entire, exactly repeated sentence is redundant. Never drop a
// distinct explanation, an updated number, a negation or quoted material.
pub(super) fn echo<'a>(tag: &str, spec: &str, body: &'a str) -> Option<&'a str> {
    if body.len() > 4096 || !one_sentence(tag, spec) {
        return None;
    }
    let body = body.trim();
    let (end, _) = body.char_indices().find(|&(i, c)| {
        matches!(c, '.' | '?' | '!') && body[i + 1..].starts_with(char::is_whitespace)
    })?;
    let (first, rest) = body.split_at(end + 1);
    let mut rest = rest.trim_start();
    if first.split_whitespace().count() < 2 || rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        rest = rest.strip_prefix(first)?;
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return None;
        }
        rest = rest.trim_start();
    }
    Some(first)
}

pub(super) fn word_cap(tag: &str, spec: &str) -> Option<usize> {
    if !prose(tag) {
        return None;
    }
    static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:(?:maximum(?: de)?|au plus|limite de|sans dépasser|pas plus de|at most|up to|max\.?)\s*([0-9]{1,5})\s+(?:mots?|words?)",
            r"|([0-9]{1,5})\s+(?:mots?|words?)\s+(?:au maximum|maximum|max|au plus|or less|or fewer))\b"
        ))
        .unwrap()
    });
    let spec = super::super::QUOTED.replace_all(spec, " ");
    static SEPARATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:mots?|words?)(?:\s+(?:au maximum|maximum|max|au plus|or less|or fewer))?\s+(?:par|per|chacun[e]?|each)\b").unwrap()
    });
    if SEPARATE.is_match(&spec) {
        return None;
    }
    let mut limits = LIMIT.captures_iter(&spec);
    let c = limits.next()?;
    if limits.next().is_some() {
        return None;
    }
    c.get(1).or_else(|| c.get(2))?.as_str().parse().ok()
}

fn over_limit(tag: &str, spec: &str, body: &str) -> bool {
    if word_cap(tag, spec).is_some_and(|max| body.split_whitespace().count() > max) {
        return true;
    }
    // Only well-separated complete sentences. Avoid decimals and initials.
    single(spec)
        && body.trim_end().ends_with(['.', '!', '?'])
        && super::super::sentences(body)
            .iter()
            .filter(|(s, _)| s.split_whitespace().count() >= 2)
            .take(2)
            .count()
            > 1
}

// Normalize the written decimals directly and keep the unit case-sensitive.
// Ignore zero-padded codes and never attempt unit or currency conversions.
struct Quantity {
    magnitude: String,
    unit: String,
}

fn quantity(s: &str) -> Option<Quantity> {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^([+−-]?(?:0|[1-9][0-9]*)(?:[.,][0-9]+)?)(?:\s+([\p{L}²³/]+)|\s*([%‰\p{Sc}]))?$",
        )
        .unwrap()
    });
    let s = s.trim();
    if s.len() > 64 {
        return None;
    }
    let parts = NUMBER.captures(s)?;
    let unit = parts
        .get(2)
        .or_else(|| parts.get(3))
        .map_or("", |v| v.as_str());
    let s = parts[1]
        .trim_start_matches('+')
        .replace('−', "-")
        .replace(',', ".");
    let n = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        &s
    };
    Some(Quantity {
        magnitude: if n == "-0" { "0" } else { n }.to_owned(),
        unit: unit.to_owned(),
    })
}

// A key repeated with different values in one view is ambiguous. Do not
// pick a row, assume column order, or pair bare numbers by their positions.
#[derive(Default)]
struct Claims(BTreeMap<(String, String), Option<String>>);
impl Claims {
    fn add(&mut self, label: &str, quantity: &Quantity) {
        let value = quantity.magnitude.as_str();
        let label = label.trim();
        if label.len() > 96 || !label.chars().any(char::is_alphabetic) {
            return;
        }
        self.0
            .entry((label.to_lowercase(), quantity.unit.clone()))
            .and_modify(|previous| {
                if previous.as_deref() != Some(value) {
                    *previous = None;
                }
            })
            .or_insert_with(|| Some(value.to_owned()));
    }

    fn row(&mut self, label: &str, numbers: &[(&str, Quantity)]) {
        // With several measures the field name is essential.
        for (field, n) in numbers {
            if numbers.len() == 1 {
                self.add(label, n);
            }
            if label.len() + field.len() <= 96 {
                self.add(&format!("{label} {field}"), n);
            }
        }
    }

    fn json(&mut self, v: &Value) {
        match v {
            Value::Array(items) => {
                for item in items {
                    self.json(item);
                }
            }
            Value::Object(map) => {
                let mut labels = Vec::new();
                let mut numbers = Vec::new();
                for (field, item) in map {
                    match item {
                        Value::Number(n) => {
                            if let Some(n) = quantity(&n.to_string()) {
                                self.add(field, &n);
                                numbers.push((field.as_str(), n));
                            }
                        }
                        Value::String(s) => {
                            if let Some(n) = quantity(s) {
                                self.add(field, &n);
                                numbers.push((field.as_str(), n));
                            } else {
                                labels.push(s);
                            }
                        }
                        _ => self.json(item),
                    }
                }
                if let [label] = labels.as_slice() {
                    self.row(label, &numbers);
                }
            }
            _ => {}
        }
    }

    fn csv(&mut self, s: &str) {
        let Some((keys, rows)) = table(s) else {
            return;
        };
        for row in rows {
            let mut labels = Vec::new();
            let mut numbers = Vec::new();
            for (field, cell) in keys.iter().zip(row.iter()) {
                if let Some(n) = quantity(cell) {
                    self.add(field, &n);
                    numbers.push((field, n));
                } else if !cell.trim().is_empty() {
                    labels.push(cell);
                }
            }
            if let [label] = labels.as_slice() {
                self.row(label, &numbers);
            }
        }
    }

    // A named measure can also precede its subject. Require both the
    // literal field and the complete row label, never a partial name.
    // Unknown matches are harmless: comparisons use identical keys.
    fn quantities(&mut self, text: &str) {
        static MEASURE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"(?i)(?:^|[\s(])([+−-]?[0-9]+(?:[.,][0-9]+)?)\s+([\p{L}_]+)\s+(?:pour|for)\s+([\p{L}][\p{L}\p{N} _'’\-]{0,95})\s*(?:$|[.,;:)])"
        ).unwrap()
        });
        for capture in MEASURE.captures_iter(text) {
            if let Some(q) = quantity(&capture[1]) {
                self.add(&format!("{} {}", capture[3].trim(), &capture[2]), &q);
            }
        }
    }

    fn caption(&mut self, s: &str) {
        self.quantities(s);
        static CLAIM: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^([\p{L}][\p{L}\p{N} _'’.-]*?)(?:\s*[:=]\s*|\s+)([+−-]?[0-9].*?)\.?$")
                .unwrap()
        });
        for part in s.split(['\n', ';', '|']) {
            let Some(c) = CLAIM.captures(part.trim()) else {
                continue;
            };
            if let Some(n) = quantity(&c[2]) {
                self.add(&c[1], &n);
            }
        }
    }

    fn svg(&mut self, s: &str) {
        // Read simple literal captions only, without parsing or executing XML.
        // Coordinates, dimensions and paint codes are not data.
        static TEXT: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"<text [^>]*>([^<]*)</text>").unwrap());
        let expanded = super::super::vector::expand(s.trim());
        let Some(xml) = expanded.as_deref().or_else(|| {
            let raw = s.trim();
            (raw.starts_with("<svg ")
                && raw.ends_with("</svg>")
                && !raw.contains("<!")
                && !raw.contains("<?"))
            .then_some(raw)
        }) else {
            return;
        };
        for c in TEXT.captures_iter(xml) {
            self.caption(&c[1]);
        }
    }
}

pub(super) fn too_long(tag: &str, spec: &str, body: &str) -> bool {
    prose(tag) && over_limit(tag, spec, echo(tag, spec, body).unwrap_or(body))
}

pub(super) fn needs_review(parts: &[(&str, &str)], specs: &[&str]) -> bool {
    parts
        .iter()
        .zip(specs)
        .any(|(&(tag, body), &spec)| too_long(tag, spec, body))
        || conflicts(parts)
}

// Incompatible numeric claims remain invalid after the last generation.
pub(super) fn conflicts(parts: &[(&str, &str)]) -> bool {
    let mut seen = BTreeMap::new();
    for &(tag, body) in parts {
        let mut claims = Claims::default();
        if tag.eq_ignore_ascii_case("json") {
            if let Ok(data) = crate::orchestration_acceptance::parse_strict_json(body.as_bytes()) {
                claims.json(&data);
            }
        } else if tag.eq_ignore_ascii_case("csv") {
            claims.csv(body);
        } else if tag.eq_ignore_ascii_case("svg") {
            claims.svg(body);
        } else if prose(tag) {
            claims.caption(body);
        }
        for (key, value) in claims.0 {
            let Some(value) = value else { continue };
            if let Some(previous) = seen.get(&key) {
                if previous != &value {
                    return true;
                }
            } else {
                seen.insert(key, value);
            }
        }
    }
    false
}
