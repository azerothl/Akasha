//! Exact reductions of named, rectangular integer series. This is a
//! projection of the current masked source, never a guess at which
//! observations belong together or which operation the task requires.
use super::{consistency, inputs::Inputs, Privacy};
use crate::inline_reply::{
    formula,
    review::{positive_scope, OPERATIONS},
    sentences, FORMAT, LINK, QUOTED,
};
use regex::Regex;
use std::{collections::BTreeSet, sync::LazyLock};

#[derive(Clone)]
pub(super) struct Rows {
    fields: [String; 2],
    delimiter: Option<u8>,
    measure: usize,
    operation: &'static str,
    entries: Vec<(String, i64)>,
}

fn operation(word: &str) -> Option<&'static str> {
    // Match the existing operator names, allowing an unaccented header.
    let word = word.to_lowercase().replace('é', "e");
    OPERATIONS.iter().find_map(|&(op, title)| {
        (word.eq_ignore_ascii_case(op) || word == title.replace('é', "e")).then_some(op)
    })
}

fn fields(spec: &str) -> Option<([String; 2], Option<u8>)> {
    // An explicit two-field header or two quoted keys. Do not infer the
    // absence of additional fields from the model's proposed output.
    let mut keys: Vec<&str> = Vec::new();
    let mut delimiter = None;
    for m in QUOTED.find_iter(spec) {
        let quoted = m.as_str().trim_matches(['«', '»', '“', '”', '"', '\x60']);
        if let Some(d) = quoted.bytes().find(|d| matches!(*d, b';' | b',' | b'\t')) {
            delimiter = Some(d);
        }
        keys.extend(quoted.split([';', ',', '\t']).map(str::trim));
    }
    let [a, b] = keys.as_slice() else { return None };
    if a.eq_ignore_ascii_case(b)
        || keys.iter().any(|key| {
            key.len() > 48 || key.is_empty() || !key.chars().all(|c| c.is_alphabetic() || c == '_')
        })
    {
        return None;
    }
    Some(([a.to_string(), b.to_string()], delimiter))
}

// An operator and a column name alone do not describe the operands.
// Parse a complete per-record projection. Unknown modifiers and optional
// filters are left to the ordinary writer, not guessed from a few words.
fn full_rows(instructions: &[&str], key: &str, op: &str, width: usize) -> bool {
    static SCOPE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?ix)^(?:(?:pour\s+chaque|for\s+each)\s+([\pL_]+)\s*,\s*)?",
            r"(?:(?:calcule|donne|rends|indique|affiche|fournis|retiens|détermine|",
            r"compute|calculate|give|return|show)\s+)?(?:(?:la|le|the)\s+|l['’])?",
            r"(\pL+)",
            r"(?:\s+(?:des|of)\s+(?:the\s+)?([0-9]+|\pL+)\s+(?:raw\s+)?(\pL+)(?:\s+brut(?:e)?s)?)?",
            r"(?:\s+(?:par|(?:de|pour)\s+chaque|per|(?:of|for)\s+each)\s+([\pL_]+))?$"
        ))
        .unwrap()
    });
    // A named count must cover the entire observed row, not a prefix.
    let complete = |word: &str| {
        let n = word.to_lowercase();
        let counts = [
            ("deux", "two"),
            ("trois", "three"),
            ("quatre", "four"),
            ("cinq", "five"),
            ("six", "six"),
            ("sept", "seven"),
            ("huit", "eight"),
            ("neuf", "nine"),
            ("dix", "ten"),
            ("onze", "eleven"),
            ("douze", "twelve"),
        ];
        n == width.to_string()
            || counts
                .get(width.saturating_sub(2))
                .is_some_and(|&(fr, en)| n == fr || n == en)
    };
    let mut matched = false;
    let mut description = None;
    let mut dimensions = None;
    for &sentence in instructions {
        let Some(parts) = SCOPE.captures(sentence) else {
            // At most one separate description of the matrix. Its shape
            // and axis must independently match the requested projection.
            if description.replace(sentence).is_some() {
                return false;
            }
            continue;
        };
        let axis = match (parts.get(1), parts.get(5)) {
            (Some(m), None) | (None, Some(m)) => m.as_str().to_lowercase(),
            _ => return false,
        };
        if matched
            || operation(&parts[2]) != Some(op)
            || !(matches!(axis.as_str(), "ligne" | "row") || axis == key.to_lowercase())
        {
            return false;
        }
        if let Some(count) = parts.get(3) {
            if !complete(count.as_str()) {
                return false;
            }
            dimensions = Some((parts[4].to_lowercase(), axis));
        }
        matched = true;
    }
    if let Some(text) = description {
        static SHAPE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"(?i)^(?:[\pL'’ -]+\s+(?:contient|comporte|comprend|contains|has)\s+)?",
                r"(\pL+|[0-9]+)\s+(\pL+)\s+(?:par|per)\s+([\pL_]+)",
                r"(?:,?\s+(?:en|in)\s+\pL+)?$"
            ))
            .unwrap()
        });
        let Some(shape) = SHAPE.captures(text) else {
            return false;
        };
        if !complete(&shape[1])
            || dimensions != Some((shape[2].to_lowercase(), shape[3].to_lowercase()))
        {
            return false;
        }
    }
    matched
}

impl Rows {
    pub(super) fn read(
        source: &str,
        history: &str,
        spec: &str,
        inputs: &Inputs,
        privacy: &Privacy,
    ) -> Option<Self> {
        // Canonical integer lists only. The space after each comma is
        // significant: a decimal comma never creates an extra observation.
        static ROW: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"^(\p{L}[\p{L}\p{M}'’-]{0,47})(?:\s*[:=]\s*|\s+)(-?[0-9]+(?:,\s+-?[0-9]+)+)$",
            )
            .unwrap()
        });
        // Abstain on signs of a different scale, corrected scope, or
        // negation. A separate masked omission cannot contribute numbers.
        static QUALIFIED: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"(?i)\b(?:pour\s*cent\w*|percent\w*|corrig\w*|rectifi\w*|mise à jour|erratum|update\w*|ignore\w*|omit\w*|retire\w*|pas|jamais|not|never)\b"
        ).unwrap()
        });
        if !inputs.measured()
            || !source.contains(',')
            || source.contains(['%', '‰'])
            || spec.contains(['%', '‰', '='])
            || LINK.is_match(source)
            || LINK.is_match(spec)
            || QUALIFIED.is_match(spec)
            || !positive_scope(source)
            || !positive_scope(&FORMAT.replace_all(spec, " "))
        {
            return None;
        }
        let (fields, delimiter) = fields(spec)?;
        let (measure, op) = match [operation(&fields[0]), operation(&fields[1])] {
            [Some(op), None] => (0, op),
            [None, Some(op)] => (1, op),
            _ => return None,
        };
        // Require independent support outside the header. No operation
        // is chosen based on an output resemblance or a bare list.
        let mut ops = source
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter_map(operation);
        if ops.next()? != op || ops.any(|other| other != op) || QUOTED.is_match(source) {
            return None;
        }
        if spec
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter_map(operation)
            .any(|other| other != op)
        {
            return None;
        }
        let mut entries = Vec::new();
        let mut instructions = Vec::new();
        let mut names = BTreeSet::new();
        let mut width = None;
        let prior = history.to_lowercase();
        for (sentence, _) in sentences(source) {
            let sentence = sentence.trim_end_matches('.');
            if sentence.contains("[masqué]") {
                if sentence.chars().any(char::is_numeric)
                    || sentence.contains([':', '='])
                    || sentence.split_whitespace().count() <= 2
                    || sentence
                        .split(|c: char| !c.is_alphanumeric())
                        .any(|t| operation(t).is_some())
                {
                    return None;
                }
                continue;
            }
            if QUALIFIED.is_match(sentence) {
                return None;
            }
            let Some(captures) = ROW.captures(sentence) else {
                instructions.push(sentence);
                continue;
            };
            let label = captures[1].to_owned();
            let key = label.to_lowercase();
            if operation(&label).is_some()
                || !names.insert(key.clone())
                || prior
                    .split(|c: char| !c.is_alphabetic() && c != '-' && c != '’' && c != '\'')
                    .any(|w| w == key)
            {
                return None;
            }
            let values = captures[2].split(',').map(str::trim).collect::<Vec<_>>();
            if width
                .replace(values.len())
                .is_some_and(|w| w != values.len())
                || names.len() * values.len() > 64
            {
                return None;
            }
            for token in &values {
                let value = token.parse::<i64>().ok()?;
                if value.to_string() != *token || !inputs.sources.contains(value) {
                    return None;
                }
            }
            // Reuse the evaluator's bounds, overflow and exactness checks.
            let expression = format!("{op}({})", values.join("|"));
            entries.push((label, formula::integer(&expression)?));
        }
        if entries.len() < 2 || !full_rows(&instructions, &fields[1 - measure], op, width?) {
            return None;
        }
        let rows = Self {
            fields,
            delimiter,
            measure,
            operation: op,
            entries,
        };
        let mut guide = String::new();
        rows.guide(&mut guide);
        (!privacy.contains(&guide)).then_some(rows)
    }

    pub(super) fn guide(&self, prompt: &mut String) {
        use std::fmt::Write;
        write!(prompt, "\nDonnées calculées par ligne pour la colonne {} ({}), sous forme de paires [libellé, entier] : {}. Recopie chaque paire une fois dans la table, sans formule, en respectant l’ordre demandé. Utilise ces résultats pour les autres blocs.",
            self.fields[self.measure], self.operation, serde_json::json!(&self.entries)).unwrap();
    }

    // Require a bijection on exact names. A value from a different row,
    // a partial table or even a syntactically valid alternative expression
    // cannot substitute for the requested projection.
    pub(super) fn matches(&self, csv: bool, body: &str) -> bool {
        let mut expected = self
            .entries
            .iter()
            .map(|(k, v)| (k.as_str(), *v))
            .collect::<std::collections::BTreeMap<_, _>>();
        if csv {
            let Some((delimiter, headers, rows)) = consistency::dialect(body) else {
                return false;
            };
            if self.delimiter.is_some_and(|d| d != delimiter)
                || !headers.iter().eq(self.fields.iter().map(String::as_str))
            {
                return false;
            }
            for row in rows {
                let Some(value) = expected.remove(&row[1 - self.measure]) else {
                    return false;
                };
                if row.get(self.measure) != Some(value.to_string().as_str()) {
                    return false;
                }
            }
        } else {
            let Ok(serde_json::Value::Array(rows)) =
                crate::orchestration_acceptance::parse_strict_json(body.as_bytes())
            else {
                return false;
            };
            for row in rows {
                let Some(record) = row.as_object().filter(|r| r.len() == 2) else {
                    return false;
                };
                let Some(key) = record
                    .get(&self.fields[1 - self.measure])
                    .and_then(|v| v.as_str())
                else {
                    return false;
                };
                let Some(value) = expected.remove(key) else {
                    return false;
                };
                if record
                    .get(&self.fields[self.measure])
                    .and_then(|v| v.as_i64())
                    != Some(value)
                {
                    return false;
                }
            }
        }
        expected.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const RAW: &str = "Brume : 44, 8, 8. Ambre : 8, 13, 5. Donne la somme de chaque ligne.";
    const SPEC: &str = "Colonnes « station;somme ». Sans unité dans les cellules.";
    fn read(raw: &str, spec: &str) -> Option<Rows> {
        Rows::read(raw, "", spec, &Inputs::read(raw, ""), &Privacy::default())
    }

    #[test]
    fn exact_reductions_match_the_key_even_when_the_rows_move() {
        let d = read(RAW, SPEC).unwrap();
        assert!(d.matches(true, "station;somme\nAmbre;26\nBrume;60"));
        for bad in [
            "station;somme\nBrume;26\nAmbre;60",
            "station;somme\nBrume;60\nAmbre;8",
            "station;somme\nBrume;60",
            "station;somme\nBrume;60\nBrume;60",
            "station;somme\nBrume;60\nAmbre;26\nInconnu;8",
            "station;somme\nAmbre;@{f1+f2+f3}\nBrume;60",
            "station;max\nAmbre;26\nBrume;60",
        ] {
            assert!(!d.matches(true, bad), "{bad}");
        }
        let d = read(RAW, "Deux clés « somme » et « repère ».").unwrap();
        assert!(d.matches(
            false,
            r#"[{"repère":"Ambre","somme":26},{"somme":60,"repère":"Brume"}]"#
        ));
        for bad in [
            r#"[{"repère":"Ambre","somme":60},{"somme":26,"repère":"Brume"}]"#,
            r#"[{"repère":"Brume","somme":60}]"#,
            r#"[{"repère":"Ambre","somme":"26"},{"somme":60,"repère":"Brume"}]"#,
            r#"[{"repère":"Ambre","somme":26,"z":1},{"somme":60,"repère":"Brume"}]"#,
        ] {
            assert!(!d.matches(false, bad), "{bad}");
        }
    }

    #[test]
    fn only_a_declared_csv_separator_is_binding() {
        for d in [';', ',', '\t'] {
            let spec = format!("Colonnes « station{d}somme ».");
            let data = read(RAW, &spec).unwrap();
            for actual in [';', ',', '\t'] {
                let body = format!("station{actual}somme\nBrume{actual}60\nAmbre{actual}26");
                assert_eq!(data.matches(true, &body), actual == d);
            }
        }
        let d = read(RAW, "Clés « station » et « somme ».").unwrap();
        assert!(d.matches(true, "station,somme\nBrume,60\nAmbre,26"));
    }

    #[test]
    fn a_matching_operator_and_header_are_not_proof_of_whole_rows() {
        let series = "Quartz 2, 9. Givre 8, 3.";
        for scope in [
            "Calcule la somme des valeurs paires de chaque série.",
            "Somme par colonne.",
            "Pour chaque ligne, calcule la somme des valeurs positives.",
            "Calcule la somme des deux plus grands nombres de chaque ligne.",
            "Pour chaque ligne, donne la somme des trois relevés.",
            "Calcule la somme par ligne puis double-la.",
            "Garde les impairs. Donne la somme de chaque ligne.",
            "Compute the sum of odd values per row.",
        ] {
            assert!(
                read(&format!("{series} {scope}"), SPEC).is_none(),
                "{scope}"
            );
        }
        for scope in [
            "Donne la somme de chaque ligne.",
            "Pour chaque ligne, calcule la somme des 2 relevés.",
            "Compute the sum per row.",
        ] {
            assert!(
                read(&format!("{series} {scope}"), SPEC).is_some(),
                "{scope}"
            );
        }
        let raw=format!("Deux séries par station. {series} Pour chaque station, donne la somme des deux séries.");
        assert!(read(&raw, SPEC).is_some());
        assert!(read(&raw.replace("par station", "par groupe"), SPEC).is_none());
        assert!(read(&raw.replace("deux séries", "trois séries"), SPEC).is_none());
    }

    #[test]
    fn operators_share_exact_arithmetic_including_non_integral_rejection() {
        for (op, header, a, b) in [
            ("minimum", "MIN", 4, 1),
            ("maximum", "max", 14, 18),
            ("somme", "sum", 30, 33),
            ("MEDIAN", "médiane", 12, 14),
            ("médiane", "mediane", 12, 14),
            ("RANGE", "range", 10, 17),
            ("effectif", "count", 3, 3),
            ("moyenne", "avg", 10, 11),
        ] {
            let raw = format!("Nord 4, 14, 12. Est 14, 1, 18. {op} par ligne.");
            let data = read(&raw, &format!("« nom;{header} »")).unwrap();
            assert!(data.matches(true, &format!("nom;{header}\nNord;{a}\nEst;{b}")));
        }
        assert!(read("Plein 7, 6. Vide 2, 4. Moyenne par ligne.", "« nom;avg »").is_none());
        assert!(read(
            "Nord 9223372036854775807, 1. Est 7, 8. Somme par ligne.",
            SPEC
        )
        .is_none());
    }

    #[test]
    fn unrelated_masked_omissions_are_neither_evidence_nor_part_of_the_guide() {
        let raw = format!("{RAW} Le code [masqué] est privé.");
        let data = read(&raw, SPEC).unwrap();
        let mut guide = String::new();
        data.guide(&mut guide);
        assert!(guide.contains("Brume") && guide.contains("60"));
        assert!(!guide.contains("masqué"));
        let private = Privacy::from_sources(["Code privé Brume à omettre partout."]);
        assert!(Rows::read(RAW, "", SPEC, &Inputs::read(RAW, ""), &private).is_none());
    }

    #[test]
    fn a_partial_or_ambiguous_matrix_never_creates_a_binding() {
        for raw in [
            "Azur 5, 8. Somme.",
            "Azur 5, 8. Azur 5, 8. Somme.",
            "Azur 5, 8. Kiwi 5, 8, 7. Somme.",
            "Azur 5,8. Kiwi 9,8. Somme.",
            "Azur 5, 8 %. Kiwi 9, 8 %. Somme.",
            "Azur 5, 8. Kiwi 9, 8. Calcule la somme en pourcentage.",
            "Azur 5-8, 7. Kiwi 9, 8. Somme.",
            "Azur 1/5, 8. Kiwi 3/7, 8. Somme.",
            "Azur 5, [masqué]. Kiwi 9, 8. Somme.",
            "Azur 5, 8. Kiwi 9, 8. Somme pour tous sauf Kiwi.",
            "Azur 5, 8. Kiwi 9, 8. Ne fais pas la somme.",
            "Azur 5, 8. Kiwi 9, 8. Correction des données. Somme.",
            "Azur 5, 8. Kiwi 9, 8. Somme et maximum.",
            "Azur 5, 8. Kiwi 9, 8. « somme ».",
            "Azur 5, 8. Kiwi 9, 8.",
        ] {
            assert!(read(raw, SPEC).is_none(), "{raw}");
        }
        for spec in [
            "« station;min »",
            "« station;somme;autre »",
            "« station;somme ». Sauf Ambre.",
            "Valeurs.",
            "« min;max »",
            "« station;somme ». Donne la moyenne.",
        ] {
            assert!(read(RAW, spec).is_none(), "{spec}");
        }
        assert!(Rows::read(
            RAW,
            "Correction de Brume",
            SPEC,
            &Inputs::read(RAW, ""),
            &Privacy::default()
        )
        .is_none());
    }
}
