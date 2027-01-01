//! Selection for an explicitly requested scalar. None of these aliases
//! changes the provenance rules for document cells, which have a schema.
use super::{Fact, Sources, NUMBER};
use regex::Regex;
use std::sync::LazyLock;

pub(super) fn parts(text: &str, for_scalar: bool) -> Vec<&str> {
    // Split a conjunction between two measured clauses, never a compound
    // name, a trailing qualification, a decimal comma or a group of digits.
    static JOIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\s+(?:et|and)\s+").unwrap());
    if !for_scalar {
        return vec![text];
    }
    let mut start = 0;
    let mut parts = Vec::new();
    for split in JOIN.find_iter(text) {
        let left = &text[start..split.start()];
        if NUMBER.is_match(left) && NUMBER.is_match(&text[split.end()..]) {
            parts.push(left);
            start = split.end();
        }
    }
    parts.push(&text[start..]);
    parts
}

pub(super) fn revision_heading(s: &str) -> bool {
    static HEADING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:correction|rectification|rectificatif|mise à jour|erratum|update|je corrige)\b").unwrap()
    });
    HEADING.is_match(s) && !NUMBER.is_match(s) && !s.contains("[masqué]")
}

static VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:désormais|finalement|dorénavant|now)\b").unwrap());

pub(super) fn version_word(s: &str) -> bool {
    VERSION.is_match(s)
}

fn mentions(text: &str, key: &str) -> bool {
    let attached = |ch: char| ch.is_alphanumeric() || matches!(ch, '-' | '_');
    text.match_indices(key)
        .any(|(i, s)| !text[..i].ends_with(attached) && !text[i + s.len()..].starts_with(attached))
}

impl Sources {
    pub(in crate::inline_reply) fn for_calculation(
        source: &str,
        history: &str,
        question: &str,
    ) -> Option<Self> {
        let mut data = Self::collect(source, history, question, true)?;
        // A single named subject can be a lookup. Do not recruit unrelated
        // peers or units to turn it into an arithmetic question.
        match data.requested.count_ones() {
            0 => (),
            1 => return None,
            _ => data.excluded |= !data.requested,
        }
        (!data.incomplete && data.source_count() >= 2).then_some(data)
    }

    // Reject ambiguous revisions. An elliptical subject can be expanded
    // only by a predicate already witnessed for a peer in the same unit.
    // Two subjects with the same initial noun do not become aliases.
    pub(super) fn scalar_label(&self, label: &str, unit: &str, revised: bool) -> Option<String> {
        static DETERMINER: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^(?:(?:et|and) )?(?:(?:le|la|les|un|une|the|des) |l['’])?").unwrap()
        });
        static LINK: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r" (?:pendant|durant|de|à|pour|for|during)$").unwrap());
        // Preserve the casing of very short symbolic labels. Lowercasing
        // them would collide with articles, prepositions and auxiliaries.
        let lower = label.trim().to_lowercase();
        let plain = VERSION.replace_all(&lower, "");
        let text = plain.split_whitespace().collect::<Vec<_>>().join(" ");
        let text = DETERMINER.replace(&text, "");
        let key = if label.trim().chars().count() <= 3 {
            label.trim().to_owned()
        } else {
            LINK.replace(&text, "").into_owned()
        };
        if key.is_empty() || !revised || self.facts.is_empty() {
            return (!key.is_empty()).then_some(key);
        }
        let mut candidate = None;
        for fact in self.facts.iter().filter(|f| f.live) {
            let Some(name) = fact.subject.as_deref() else {
                continue;
            };
            if name == key {
                return (unit == fact.unit).then_some(key);
            }
            if unit != fact.unit {
                continue;
            }
            let suffix = key.strip_prefix(name).or_else(|| name.strip_prefix(&key));
            if let Some(predicate) = suffix.filter(|tail| tail.starts_with(' ')) {
                if self.facts.iter().any(|f| {
                    f.live
                        && f.unit == unit
                        && f.subject
                            .as_deref()
                            .is_some_and(|s| s != name && s.ends_with(predicate))
                }) {
                    if candidate.is_some() {
                        return None;
                    }
                    candidate = Some(name.to_string());
                }
            }
        }
        // A visible revision without a distinguishable prior value may
        // refer to an omitted source. Do not mix it into an unrelated set.
        candidate
    }

    pub(super) fn prose_match(&self, fact: &Fact, original: &str, question: &str) -> bool {
        let Some(subject) = &fact.subject else {
            return false;
        };
        if subject.chars().count() <= 3 {
            return mentions(original, subject);
        }
        if mentions(question, subject) {
            // A whole longer label can contain another complete label.
            // Avoid binding the latter on this occurrence alone.
            return !self.facts.iter().any(|other| {
                other.live
                    && other.subject.as_deref().is_some_and(|s| {
                        s != subject && mentions(s, subject) && mentions(question, s)
                    })
            });
        }
        let Some((head, _)) = subject.split_once(' ') else {
            return false;
        };
        head.chars().count() > 2
            && mentions(question, head)
            && !self.facts.iter().any(|other| {
                other.live
                    && other.unit == fact.unit
                    && other
                        .subject
                        .as_deref()
                        .is_some_and(|s| s != subject && mentions(s, head))
            })
    }

    fn selected(&self) -> impl Iterator<Item = (usize, &Fact)> {
        self.facts
            .iter()
            .enumerate()
            .filter(|(i, f)| f.live && self.excluded & (1u64 << *i) == 0)
    }

    pub(in crate::inline_reply) fn source_count(&self) -> usize {
        self.selected().count()
    }

    // Selectors are optional. Never infer the operation from the presence
    // of operands. Check that *all* selected occurrences have one unit and
    // an explicit subject, and that reduction uses the entire selected set.
    pub(in crate::inline_reply) fn reduce(&self, op: &str) -> Option<i64> {
        let mut values = Vec::new();
        let first = self.selected().next()?.1;
        for (_, fact) in self.selected() {
            if fact.subject.is_none() || fact.unit != first.unit {
                return None;
            }
            values.push(fact.value);
        }
        if self.incomplete || values.len() < 2 {
            return None;
        }
        super::super::reduction(op, values)
    }

    pub(in crate::inline_reply) fn scalar_operands(&self) -> String {
        if self.reduce("count").is_some() {
            let values = self
                .selected()
                .map(|(_, f)| f.value.to_string())
                .collect::<Vec<_>>()
                .join(",");
            let unit = self.selected().next().map_or("", |(_, f)| f.unit.as_str());
            return format!("[{values}] {unit}").trim_end().to_owned();
        }
        self.selected()
            .map(|(i, f)| format!("f{}={}{}", i + 1, f.value, f.unit))
            .collect::<Vec<_>>()
            .join(", ")
    }
}
