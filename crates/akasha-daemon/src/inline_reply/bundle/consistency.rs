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

// A row can have multiple independent text dimensions. Never concatenate
// them or choose only the first one. Units belong to the measurement key.
type Identity = BTreeMap<String, String>;
type Measures = BTreeMap<(String, String), String>;

#[derive(Default)]
struct Records {
    rows: BTreeMap<Identity, Measures>,
    ambiguous: bool,
}

impl Records {
    fn insert(&mut self, labels: &[(&str, &str)], numbers: &[(&str, Quantity)]) {
        let mut fields = std::collections::BTreeSet::new();
        if labels
            .iter()
            .map(|(k, _)| k)
            .chain(numbers.iter().map(|(k, _)| k))
            .any(|k| k.trim().is_empty() || !fields.insert(k.trim().to_lowercase()))
            || labels.iter().any(|(_, v)| v.trim().is_empty())
        {
            self.ambiguous = true;
            return;
        }
        let id = labels
            .iter()
            .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
            .collect();
        let data = numbers
            .iter()
            .map(|(k, q)| ((k.trim().to_owned(), q.unit.clone()), q.magnitude.clone()))
            .collect();
        if self.rows.insert(id, data).is_some() {
            self.ambiguous = true;
        }
    }

    fn disagrees(&self, other: &Self) -> bool {
        // Only compare two complete bijections. A different schema, period,
        // set of rows or scale could denote a legitimate independent table.
        if self.ambiguous || other.ambiguous || self.rows.len() != other.rows.len() {
            return false;
        }
        let mut changed = false;
        for (id, values) in &self.rows {
            let Some(other_values) = other.rows.get(id) else {
                return false;
            };
            if !values.keys().eq(other_values.keys()) {
                return false;
            }
            changed |= values != other_values;
        }
        changed
    }
}

// A reference to a format alone does not establish that the outputs
// describe the same series. Only an explicit identity constraint does.
fn mirrors(spec: &str, source: &str) -> bool {
    // Match the entire part. A qualification before or after a reference
    // can change the interpretation (e.g. projections for the same rows).
    static SAME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?ix)^\s*(?:(?:\d+[.)]\s+)?(?:bloc|block)\s+(?:csv|json)\s*[-–—:]?\s*)?",
            r"(?:(?:(?:reprends|reprendre|recopie|recopier|utilise|utiliser)\s+)?",
            r"(?:exactement\s+)?(?:les\s+)?mêmes\s+(?:lignes|données|valeurs|enregistrements)\s+",
            r"(?:du|que\s+(?:dans\s+)?le)\s+(?:bloc\s+)?",
            r"|(?:(?:use|copy|repeat)\s+)?(?:exactly\s+)?(?:the\s+)?same\s+",
            r"(?:rows|records|data|values)\s+(?:as|from)\s+(?:the\s+)?)",
            r"(csv|json)\s*[.!]?\s*$"
        ))
        .unwrap()
    });
    SAME.captures(spec)
        .is_some_and(|c| c[1].eq_ignore_ascii_case(source))
}

// A key repeated with different values in one view is ambiguous. Do not
// pick a row, assume column order, or pair bare numbers by their positions.
#[derive(Default)]
struct Claims {
    scalar: BTreeMap<(String, String), Option<String>>,
    records: Option<Records>,
}
impl Claims {
    fn add(&mut self, label: &str, quantity: &Quantity) {
        let value = quantity.magnitude.as_str();
        let label = label.trim();
        if label.len() > 96 || !label.chars().any(char::is_alphabetic) {
            return;
        }
        self.scalar
            .entry((label.to_lowercase(), quantity.unit.clone()))
            .and_modify(|previous| {
                if previous.as_deref() != Some(value) {
                    *previous = None;
                }
            })
            .or_insert_with(|| Some(value.to_owned()));
    }

    fn row(&mut self, labels: &[(&str, &str)], numbers: &[(&str, Quantity)], size: usize) {
        if labels.len() < 2 || numbers.is_empty() || labels.len() + numbers.len() != size {
            self.records = None;
        } else if let Some(records) = self.records.as_mut() {
            records.insert(labels, numbers);
        }
        let [(_, label)] = labels else { return };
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
                                labels.push((field.as_str(), s.as_str()));
                            }
                        }
                        _ => self.json(item),
                    }
                }
                self.row(&labels, &numbers, map.len());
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
                    labels.push((field, cell));
                }
            }
            self.row(&labels, &numbers, keys.len());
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

// Check the rendered text, not the identifiers inside a numeric formula.
// Enforce a prose contract only where the request provides evidence for it.
pub(super) fn requires_words(tag: &str, spec: &str) -> bool {
    one_sentence(tag, spec)
        || (word_cap(tag, spec).is_some_and(|max| max > 1)
            && !crate::answer_format::quantitative_output(spec.trim()))
}

pub(super) fn needs_review(parts: &[(&str, &str)], specs: &[&str]) -> bool {
    parts.iter().zip(specs).any(|(&(tag, body), &spec)| {
        too_long(tag, spec, body)
            || (!body.chars().any(char::is_alphabetic) && requires_words(tag, spec))
    }) || conflicting_views(parts, specs)
}

#[cfg(test)]
pub(super) fn conflicts(parts: &[(&str, &str)]) -> bool {
    conflicting_views(parts, &[])
}

// Compare each pair independently so a contextual field such as a column
// total cannot accidentally be treated as a claim for a different record.
// A bundle has at most twelve views.
fn conflicting_views(parts: &[(&str, &str)], specs: &[&str]) -> bool {
    let unique = |tag: &str| {
        parts
            .iter()
            .filter(|(t, _)| t.eq_ignore_ascii_case(tag))
            .count()
            == 1
    };
    let pair = unique("csv") && unique("json");
    let mut seen: Vec<(&str, &str, Claims)> = Vec::new();
    for (index, &(tag, body)) in parts.iter().enumerate() {
        let spec = specs.get(index).copied().unwrap_or_default();
        let mut claims = Claims::default();
        if tag.eq_ignore_ascii_case("json") {
            if let Ok(data) = crate::orchestration_acceptance::parse_strict_json(body.as_bytes()) {
                if pair
                    && data
                        .as_array()
                        .is_some_and(|rows| !rows.is_empty() && rows.iter().all(Value::is_object))
                {
                    claims.records = Some(Records::default());
                }
                claims.json(&data);
            }
        } else if tag.eq_ignore_ascii_case("csv") {
            if pair {
                claims.records = Some(Records::default());
            }
            claims.csv(body);
        } else if tag.eq_ignore_ascii_case("svg") {
            claims.svg(body);
        } else if prose(tag) {
            claims.caption(body);
        }
        for (other_tag, other_spec, previous) in &seen {
            if let (Some(a), Some(b)) = (&claims.records, &previous.records) {
                if (mirrors(spec, other_tag) || mirrors(other_spec, tag)) && a.disagrees(b) {
                    return true;
                }
                // Bare column names do not identify a multi-label record.
                continue;
            }
            for (key, value) in &claims.scalar {
                if let (Some(value), Some(Some(other))) = (value, previous.scalar.get(key)) {
                    if value != other {
                        return true;
                    }
                }
            }
        }
        seen.push((tag, spec, claims));
    }
    false
}
