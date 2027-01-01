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

pub(super) fn revision_marker(s: &str) -> bool {
    static HEADING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:correction|rectification|rectificatif|mise à jour|erratum|update|je corrige)\b").unwrap()
    });
    HEADING.is_match(s)
}

pub(super) fn non_integral_text(s: &str) -> bool {
    static FRACTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[0-9](?:[.,]|\s*/\s*)[0-9]").unwrap());
    FRACTION.is_match(s)
}

static VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:désormais|finalement|dorénavant|now)\b").unwrap());

pub(super) fn version_word(s: &str) -> bool {
    VERSION.is_match(s)
}

fn whole(text: &str, start: usize, end: usize) -> bool {
    let attached = |ch: char| ch.is_alphanumeric() || matches!(ch, '-' | '_');
    !text[..start].ends_with(attached) && !text[end..].starts_with(attached)
}

fn mentions(text: &str, key: &str) -> bool {
    text.match_indices(key)
        .any(|(i, s)| whole(text, i, i + s.len()))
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
            0 => {
                // Equality of units alone cannot join a new unqualified
                // list to an old one. A replacement keeps its prior scope.
                let has_prior = data.selected().any(|(_, f)| f.turn != 0);
                let has_new = data.selected().any(|(_, f)| {
                    f.turn == 0
                        && !data.facts.iter().any(|prior| {
                            prior.turn != 0
                                && !prior.live
                                && prior.subject.is_some()
                                && prior.subject == f.subject
                        })
                });
                if has_prior && has_new {
                    return None;
                }
            }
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
        if subject.chars().count() <= 3 && !mentions(original, subject) {
            return false;
        }
        let key = subject.to_lowercase();
        if mentions(question, &key) {
            // Prefer a longer label only at the same occurrence. A short
            // label may be both requested separately and nested elsewhere.
            let enclosing = self
                .facts
                .iter()
                .filter(|f| f.live)
                .filter_map(|f| f.subject.as_ref())
                .map(|label| label.to_lowercase())
                .filter(|label| label.len() > key.len() && mentions(label, &key))
                .collect::<Vec<_>>();
            return question.match_indices(&key).any(|(i, s)| {
                whole(question, i, i + s.len())
                    && !enclosing.iter().any(|label| {
                        label.match_indices(&key).any(|(offset, _)| {
                            let Some(start) = i.checked_sub(offset) else {
                                return false;
                            };
                            let stop = start + label.len();
                            question.get(start..stop) == Some(label.as_str())
                                && whole(question, start, stop)
                        })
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
                        .is_some_and(|s| s != subject && mentions(&s.to_lowercase(), head))
            })
    }

    /// A declaration can start with introductory text before a name.
    /// Two independently selected peers must attest the same predicate
    /// and unit. Never let a recovered occurrence license another one.
    pub(super) fn include_parallel_names(&self, requested: u64, question: &str) -> Option<u64> {
        let mut complete = requested;
        for (i, fact) in self.facts.iter().enumerate() {
            if !fact.live || requested & (1u64 << i) != 0 {
                continue;
            }
            let Some(label) = fact.spelling.as_deref() else {
                continue;
            };
            let subject = fact.subject.as_ref()?;
            let Some((head, _)) = subject.split_once(' ') else {
                continue;
            };

            // Preserve a cue before lowercasing erases the difference
            // between a proper name and surrounding grammatical text.
            let capitals = || {
                label
                    .split_whitespace()
                    .filter(|w| w.starts_with(char::is_uppercase))
            };
            let Some(name) = capitals().find(|word| {
                let key = word.to_lowercase();
                word.chars().count() > 2 && mentions(subject, &key) && mentions(question, &key)
            }) else {
                continue;
            };
            let key = name.to_lowercase();
            // The direct matcher already handles full labels embedded in
            // longer ones. An explicitly selected label remains authoritative.
            if head == key {
                if self.facts.iter().enumerate().any(|(j, peer)| {
                    requested & (1u64 << j) != 0
                        && peer.subject.as_ref().is_some_and(|s| {
                            let s = s.to_lowercase();
                            mentions(&s, &key) && mentions(question, &s)
                        })
                }) {
                    continue;
                }
                // A shared head without a complete disambiguating label
                // cannot identify which record is missing.
                return None;
            }

            // No single-token guess for a compound or competing name.
            // Check across units, because an omitted quantity can change
            // whether a homogeneous reduction is legal in the first place.
            if capitals().count() != 1
                || fact.unit.is_empty()
                || self.facts.iter().enumerate().any(|(j, peer)| {
                    j != i
                        && peer.live
                        && peer
                            .subject
                            .as_ref()
                            .is_some_and(|s| mentions(&s.to_lowercase(), &key))
                })
            {
                return None;
            }
            let (_, predicate) = subject.split_once(&format!(" {key} "))?;
            let witnesses = self.facts.iter().enumerate().filter(|(j, peer)| {
                requested & (1u64 << *j) != 0
                    && peer.unit == fact.unit
                    && peer
                        .subject
                        .as_ref()
                        .and_then(|s| s.split_once(' '))
                        .is_some_and(|(anchor, rest)| {
                            rest == predicate && mentions(question, anchor)
                        })
            });
            if witnesses.take(2).count() < 2 {
                return None;
            }
            complete |= 1u64 << i;
        }
        Some(complete)
    }

    fn selected(&self) -> impl Iterator<Item = (usize, &Fact)> {
        self.facts
            .iter()
            .enumerate()
            .filter(|(i, f)| f.live && self.excluded & (1u64 << *i) == 0)
    }

    pub(in crate::inline_reply) fn names_operand(&self, name: &str, scope: &str) -> bool {
        if self.requested.count_ones() < 2 || self.reduce("count").is_none() {
            return false;
        }
        let name = name.to_lowercase();
        let scope = scope.to_lowercase();
        let mut found = false;
        for (_, fact) in self.selected() {
            let Some(label) = fact.subject.as_ref() else {
                return false;
            };
            let label = label.to_lowercase();
            if !mentions(&scope, &label) {
                return false;
            }
            found |= name == label;
        }
        found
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

#[cfg(test)]
mod tests {
    use super::Sources;

    #[test]
    fn nested_names_are_scoped_by_occurrence_including_short_symbols() {
        for stem in ["Sel", "Sable"] {
            let facts = format!("{stem} : 3 kg. {stem} fin : 7 kg. Poivre : 4 kg.");
            for (ask, total) in [
                (format!("Masse de {stem} fin et Poivre ?"), 11),
                (format!("Masse de {stem}, {stem} fin et Poivre ?"), 14),
                (format!("Masse de {stem} fin et {stem} ?"), 10),
                (format!("Masse de {stem} et Poivre ?"), 7),
            ] {
                let scoped = Sources::for_calculation(&facts, "", &ask).unwrap();
                assert_eq!(scoped.reduce("sum"), Some(total), "{ask}");
            }
            assert!(
                Sources::for_calculation(&facts, "", &format!("Masse de {stem} fin ?")).is_none()
            );
        }
    }

    #[test]
    fn no_implicit_union_of_current_and_historical_measurements() {
        let history = "H\n[1,\"Mélèze : 80 kg. Cyprès : 90 kg.\"]";
        let current = "Acacia : 20 kg. Tilleul : 10 kg.";
        assert!(Sources::for_calculation(current, history, "Total des deux mesures ?").is_none());
        let explicit =
            Sources::for_calculation(current, history, "Total de Cyprès et Tilleul ?").unwrap();
        assert_eq!(explicit.reduce("sum"), Some(100));
        let revised =
            Sources::for_calculation("Correction. Mélèze : 60 kg.", history, "Total ?").unwrap();
        assert_eq!(revised.reduce("sum"), Some(150));
    }

    #[test]
    fn invalid_numeric_updates_do_not_leave_an_older_record_eligible() {
        let history = "H\n[1,\"Grès : 25 kg. Marne : 10 kg.\"]";
        for bad in [
            "Correction : Grès : 2,5 kg.",
            "Correction : Grès : 2.5 kg.",
            "Mise à jour : Grès vaut 3 / 2 kg.",
            "Correction : Grès : 10 kg à titre indicatif.",
            "Grès : 1/2 kg.",
        ] {
            assert!(
                Sources::for_calculation(bad, history, "Total ?").is_none(),
                "{bad}"
            );
        }
        let incomplete = "Bleu : 7,5 kg. Blanc : 3 kg. Rouge : 8 kg.";
        assert!(Sources::for_calculation(incomplete, "", "Total ?").is_none());
        let valid = Sources::for_calculation("Grès : 3 kg, Marne : 5 kg.", "", "Total ?").unwrap();
        assert_eq!(valid.reduce("sum"), Some(8));
    }

    #[test]
    fn parallel_measurements_preserve_distinct_samples_and_exclude_unasked_peers() {
        let data =
            "Jaspe pèse 14 g. Ivoire pèse 7 g. Quartz pèse 26 g, alors que Cuivre pèse 14 g.";
        let total =
            Sources::for_calculation(data, "", "Masse de Jaspe, Ivoire et Cuivre ?").unwrap();
        assert_eq!(total.source_count(), 3);
        assert_eq!(total.scalar_operands(), "[14,7,14] g");
        assert_eq!(total.reduce("sum"), Some(35));
        assert_eq!(total.render("@{f1+f2+f4}").as_deref(), Some("35"));
        assert!(total.render("@{f1+f2}").is_none());
        assert!(total.render("@{f1+f2+f3}").is_none());
        let pair = Sources::for_calculation(data, "", "Masse de Jaspe et Ivoire ?").unwrap();
        assert_eq!(pair.reduce("sum"), Some(21));
    }

    #[test]
    fn a_partial_name_never_authorizes_a_partial_result() {
        let first = "Orion mesure 32 m. Vega mesure 11 m. ";
        let ask = "Longueur de Vega, Orion et Sirius ?";
        for extra in [
            "en revanche Sirius mesure 30 km.",
            "en revanche Sirius couvre 30 m.",
            "en revanche Sirius Vert mesure 30 m.",
            "en revanche Sirius mesure 30 m. Ici Sirius mesure 4 m.",
            "Sirius brun mesure 30 m. Sirius noir mesure 8 m.",
            "en revanche Sirius mesure 30 m. en aval Sirius mesure 12 km.",
        ] {
            assert!(
                Sources::for_calculation(&format!("{first}{extra}"), "", ask).is_none(),
                "{extra}"
            );
        }
        // One earlier recovered name cannot stand in for a second anchor.
        let uncertain =
            "Orion mesure 32 m. plus loin Vega mesure 11 m. en aval Sirius mesure 30 m.";
        assert!(Sources::for_calculation(uncertain, "", ask).is_none());
    }

    #[test]
    fn an_inferred_name_is_not_a_revision_key() {
        let history = concat!(
            "Sources\n",
            "[1,\"Alizé fournit 3 L. Zéphyr fournit 5 L.\"]\n",
            "[2,\"plus loin Borée fournit 11 L.\"]\n",
            "[31,\"Correction. plus loin Borée fournit 23 L.\"]\n"
        );
        let q = "Total pour Alizé, Zéphyr et Borée ?";
        let current = Sources::for_calculation("", history, q).unwrap();
        assert_eq!(current.reduce("sum"), Some(31));
        assert!(current.render("@{f1+f2+f3}").is_none());
        assert_eq!(current.render("@{f1+f2+f4}").as_deref(), Some("31"));
        assert!(Sources::for_calculation("Correction. Borée fournit 45 L.", history, q).is_none());
    }
}
