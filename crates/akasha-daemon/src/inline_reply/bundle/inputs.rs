//! Evidence for the first table lives only for the current masked request.
//! Read numeric operands from the facts, never from presentation attributes,
//! generated text, tool output, turn indices or the private guide.
use super::{
    super::{formula, vector},
    consistency,
};
use regex::Regex;
use serde_json::Value;
use std::{borrow::Cow, collections::BTreeSet, sync::LazyLock};

#[derive(Clone, Default)]
pub(super) struct Inputs {
    pub(super) sources: formula::Sources,
    constants: std::collections::BTreeMap<String, i64>,
}

// Keep diagnostics independent of the content, including user-defined keys.
// CSV coordinates include the header. JSON paths are one-based ordinals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Fault {
    pub(super) reason: &'static str,
    pub(super) position: Vec<usize>,
}

impl Fault {
    pub(super) fn new(reason: &'static str) -> Self {
        Self {
            reason,
            position: Vec::new(),
        }
    }

    fn at(mut self, index: usize) -> Self {
        self.position.insert(0, index + 1);
        self
    }

    pub(super) fn describe(&self, csv: bool) -> String {
        let detail = match self.reason {
            "unknown_operand" => "un opérande ne figure pas dans les données brutes",
            "missing_expression" => "mesure calculée sans formule, fournis son expression exacte",
            "invalid_expression" => "expression incorrecte, non entière ou référence invalide",
            "invalid_identifier" => "recopie l’identifiant d’origine, sans calcul",
            "invalid_rank" => "rang incorrect ou répété, vérifie la numérotation",
            "invalid_constant" => "recopie la constante imposée dans cette colonne",
            "source_coverage" => "vérifie la couverture des faits et les dépendances des calculs",
            _ => "vérifie la structure de la table et la position des formules",
        };
        let position = match self.position.as_slice() {
            [] => String::new(),
            [row, col] if csv => format!("ligne {row} (en-tête inclus), colonne {col}, "),
            path => format!("chemin ordinal {path:?} (indices à partir de 1), "),
        };
        format!("{position}{detail}.")
    }
}

type Checked<T> = Result<T, Fault>;

fn integers(text: &str) -> impl Iterator<Item = i64> + '_ {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[0-9]+\b").unwrap());
    NUMBER.find_iter(text).filter_map(|m| {
        let s = m.as_str();
        let n = s.parse::<i64>().ok()?;
        // Never split decimal fractions or times into apparent operands.
        let adjacent = |a: Option<char>, b: Option<char>| {
            matches!(a, Some('.' | ',' | ':')) && b.is_some_and(|c| c.is_ascii_digit())
        };
        let mut left = text[..m.start()].chars().rev();
        let mut right = text[m.end()..].chars();
        (n.to_string() == s
            && !adjacent(left.next(), left.next())
            && !adjacent(right.next(), right.next()))
        .then_some(n)
    })
}

impl Inputs {
    pub(super) fn read(source: &str, history: &str) -> Self {
        Self {
            sources: formula::Sources::read(source, history),
            ..Self::default()
        }
    }

    // Only an explicit assignment in the source block's own contract can
    // authorize a constant. It never becomes an operand for another field.
    pub(super) fn constants(&mut self, spec: &str) {
        static ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?m)\b([\pL_][\w]*)[ \t]*=[ \t]*(-?\d+)[ \t]*(?:[,;][ \t]+|\.[ \t]+|\.?$)")
                .unwrap()
        });
        let mut seen = BTreeSet::new();
        for pair in ASSIGN.captures_iter(spec) {
            let name = pair[1].to_lowercase();
            if !seen.insert(name.clone()) {
                self.constants.remove(&name);
            } else if let Ok(n) = pair[2].parse() {
                self.constants.insert(name, n);
            }
        }
    }

    pub(super) fn measured(&self) -> bool {
        self.sources.measured()
    }

    fn evaluate(&self, s: &str) -> Checked<i64> {
        let expr = s
            .strip_prefix(vector::CALC)
            .and_then(|s| s.strip_suffix('}'))
            .ok_or_else(|| Fault::new("invalid_expression"))?;
        self.sources.resolve(expr).ok_or_else(|| {
            Fault::new(if formula::integer(expr).is_some() {
                "unknown_operand"
            } else {
                "invalid_expression"
            })
        })
    }

    fn number(
        &self,
        name: &str,
        number: i64,
        size: usize,
        ranks: &mut BTreeSet<i64>,
    ) -> Checked<()> {
        let name = name.trim().to_lowercase();
        let reason = if let Some(constant) = self.constants.get(&name) {
            (number != *constant).then_some("invalid_constant")
        } else if matches!(name.as_str(), "rang" | "rank") {
            (number < 1 || number > size as i64 || !ranks.insert(number)).then_some("invalid_rank")
        } else if self.sources.contains(number) {
            None
        } else if identifier(&name) {
            Some("invalid_identifier")
        } else {
            Some("missing_expression")
        };
        reason.map_or(Ok(()), |r| Err(Fault::new(r)))
    }

    fn derived(&self, name: &str, value: &str) -> Checked<i64> {
        let name = name.trim().to_lowercase();
        if self.constants.contains_key(&name) {
            return Err(Fault::new("invalid_constant"));
        }
        if identifier(&name) {
            return Err(Fault::new("invalid_identifier"));
        }
        if matches!(name.as_str(), "rang" | "rank") {
            return Err(Fault::new("invalid_rank"));
        }
        self.evaluate(value)
    }

    pub(super) fn check_csv(&self, body: &str, linked: bool) -> Checked<()> {
        let (headers, rows) =
            consistency::table(body).ok_or_else(|| Fault::new("invalid_table"))?;
        for (col, key) in headers.iter().enumerate() {
            let mut ranks = BTreeSet::new();
            for (row, record) in rows.iter().enumerate() {
                let field = record[col].trim();
                let result = if field.starts_with(vector::CALC) {
                    self.derived(key, field).map(|_| ())
                } else if let Some(n) = field
                    .parse::<i64>()
                    .ok()
                    .filter(|n| linked && n.to_string() == field)
                {
                    self.number(key, n, rows.len(), &mut ranks)
                } else {
                    Ok(())
                };
                result.map_err(|e| e.at(col).at(row + 1))?;
            }
        }
        Ok(())
    }

    // Native JSON can carry an expression in a string slot. Substitute
    // complete values only, never keys, substrings or injected JSON syntax.
    pub(super) fn json<'a>(&self, body: &'a str) -> Checked<Cow<'a, str>> {
        let mut data = crate::orchestration_acceptance::parse_strict_json(body.as_bytes())
            .map_err(|_| Fault::new("invalid_table"))?;
        // Check the decoded slots, even if a JSON escape hid the marker.
        let canonical = data.to_string();
        let mut remaining = 64usize;
        self.visit(&mut data, "", 1, &mut BTreeSet::new(), &mut remaining)?;
        self.sources
            .check_coverage(&canonical)
            .ok_or_else(|| Fault::new("source_coverage"))?;
        if remaining == 64 {
            Ok(Cow::Borrowed(body))
        } else {
            Ok(Cow::Owned(format!("{data}\n")))
        }
    }

    fn visit(
        &self,
        v: &mut Value,
        key: &str,
        size: usize,
        ranks: &mut BTreeSet<i64>,
        remaining: &mut usize,
    ) -> Checked<()> {
        match v {
            Value::String(s) if s.starts_with(vector::CALC) => {
                *remaining = remaining
                    .checked_sub(1)
                    .ok_or_else(|| Fault::new("invalid_table"))?;
                *v = Value::from(self.derived(key, s)?);
            }
            Value::String(s) if s.contains(vector::CALC) => {
                return Err(Fault::new("invalid_expression"))
            }
            Value::Array(rows) => {
                let mut ranks = BTreeSet::new();
                let count = rows.len();
                for (i, row) in rows.iter_mut().enumerate() {
                    self.visit(row, key, count, &mut ranks, remaining)
                        .map_err(|e| e.at(i))?;
                }
            }
            Value::Object(map) => {
                for (i, (name, field)) in map.iter_mut().enumerate() {
                    if name.contains(vector::CALC) {
                        return Err(Fault::new("invalid_table").at(i));
                    }
                    self.visit(field, name, size, ranks, remaining)
                        .map_err(|e| e.at(i))?;
                }
            }
            Value::Number(n) if n.is_i64() || n.is_u64() => {
                self.number(
                    key,
                    n.as_i64().ok_or_else(|| Fault::new("invalid_table"))?,
                    size,
                    ranks,
                )?;
            }
            _ => {}
        }
        Ok(())
    }
}

pub(super) fn identifier(name: &str) -> bool {
    matches!(name, "id" | "identifier" | "identifiant" | "code") || name.ends_with("_id")
}

// A quote supplied by the writer is a pointer into this block's original
// contract. It must identify one complete numeric literal, with no free
// choice of a second operand or a substring of a longer number.
pub(super) fn parameter(spec: &str, value: &Value) -> Option<u64> {
    if let Some(n) = value.as_u64() {
        return Some(n);
    }
    let quote = value.as_str()?.trim();
    if quote.is_empty() || quote.len() > 160 {
        return None;
    }
    let mut matches = spec.match_indices(quote);
    let (start, _) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let end = start + quote.len();
    let joined = |a: Option<char>, b: Option<char>| {
        a.is_some_and(char::is_alphanumeric) && b.is_some_and(char::is_alphanumeric)
    };
    if joined(spec[..start].chars().next_back(), quote.chars().next())
        || joined(quote.chars().next_back(), spec[end..].chars().next())
    {
        return None;
    }
    static LITERAL: LazyLock<Regex> = LazyLock::new(|| Regex::new("[0-9]+").unwrap());
    let mut numbers = LITERAL.find_iter(quote);
    let literal = numbers.next()?;
    if numbers.next().is_some() {
        return None;
    }
    let left = &spec[..start + literal.start()];
    let right = &spec[start + literal.end()..];
    let fragment = |side: &str| {
        side.strip_prefix(['.', ',', ':'])
            .is_some_and(|tail| tail.starts_with(|c: char| c.is_ascii_digit()))
    };
    if left.ends_with(['-', '−'])
        || fragment(right)
        || fragment(&left.chars().rev().take(2).collect::<String>())
    {
        return None;
    }
    integers(quote).next().map(|n| n as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_source_operands_and_complete_numeric_slots_are_accepted() {
        let inputs = Inputs::read(
            "Prix 15 et 19, code J51. Une décimale 6.5.",
            "Guide 32\n[20,\"Tarif 27.\"]\n",
        );
        assert!(inputs.sources.contains(27));
        assert!(inputs
            .check_csv("nom;prix\nIsla;@{19*15-27}\nPort;19", true)
            .is_ok());
        assert!(inputs.check_csv("nom;prix\nIsla;@{19*32}", true).is_err());
        assert!(inputs.check_csv("nom;prix\nIsla;34", true).is_err());
        assert!(inputs.check_csv("nom;prix\nIsla;@{20+27}", true).is_err());
        let json = inputs
            .json(r#"[{"lieu":"îlot","prix":"@{avg(15|19)}"}]"#)
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(&json).unwrap()[0]["prix"], 17);
        for bad in [
            r#"{"p":34}"#,
            r#"{"p":"@{19*32}"}"#,
            r#"{"p":"@{15/19}"}"#,
            r#"{"p":"@{19} texte"}"#,
            r#"{"p":"partie @{19}"}"#,
            r#"{"@{19}":15}"#,
        ] {
            assert!(inputs.json(bad).is_err());
        }
    }
    #[test]
    fn source_roles_are_local_and_do_not_lend_numbers_to_other_fields() {
        let mut inputs = Inputs::read("Deux mesures 17 et 29.", "");
        inputs.constants("table, révision = 42.");
        let valid = "id;rang;révision;valeur\n007;2;42;17\n009;1;42;@{29-17}";
        assert!(inputs.check_csv(valid, true).is_ok());
        for (invalid, reason) in [
            (valid.replace("007", "@{17}"), "invalid_identifier"),
            (valid.replace(";2;", ";1;"), "invalid_rank"),
            (valid.replace(";42;", ";17;"), "invalid_constant"),
            (valid.replace(";17\n", ";42\n"), "missing_expression"),
            (valid.replace(";17\n", ";1\n"), "missing_expression"),
            (valid.replace("29-17", "42-17"), "unknown_operand"),
        ] {
            assert_eq!(inputs.check_csv(&invalid, true).unwrap_err().reason, reason);
        }
        let table = r#"[{"rang":1,"id":"007","x":17},{"rang":2,"id":"009","x":"@{29-17}"}]"#;
        assert!(inputs.json(table).is_ok());
        let wrong = inputs
            .json(&table.replace("@{29-17}", "@{29/17}"))
            .unwrap_err();
        assert_eq!(wrong.reason, "invalid_expression");
        assert_eq!(wrong.position[0], 2);
        assert!(!wrong.describe(false).contains("009"));
    }

    #[test]
    fn quoted_layout_values_must_be_contiguous_and_unambiguous() {
        let spec = "Dimensions 960 × 700. Largeur égale à la mesure fois 12.";
        assert_eq!(parameter(spec, &Value::from("mesure fois 12")), Some(12));
        assert!(parameter("taux 3.75", &Value::from("taux 3")).is_none());
        assert!(parameter("coefficient -9", &Value::from("coefficient -9")).is_none());
        for quote in ["fois 1", "fois 120", "960 × 700", "0", "12.5"] {
            assert!(parameter(spec, &Value::from(quote)).is_none());
        }
    }
}
