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
    values: BTreeSet<i64>,
}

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
        let mut values: BTreeSet<_> = integers(source).collect();
        for row in history.lines().skip(1) {
            if let Ok((_, fact)) = serde_json::from_str::<(usize, String)>(row) {
                values.extend(integers(&fact));
            }
        }
        Self { values }
    }

    // One isolated quantity is not evidence that the author was given a
    // dataset. Retain free composition for synthetic illustrations.
    pub(super) fn measured(&self) -> bool {
        self.values.len() > 1
    }

    fn evaluate(&self, s: &str) -> Option<i64> {
        let expr = s.strip_prefix(vector::CALC)?.strip_suffix('}')?;
        formula::grounded(expr, &self.values)
    }

    // Fenced, unlinked tables also support explicit expressions. Only
    // validate declared computations here, leaving other columns and
    // intentional identifiers to their own schema.
    pub(super) fn check_expressions(&self, body: &str) -> Option<()> {
        for slot in body.split(vector::CALC).skip(1) {
            let (expr, _) = slot.split_once('}')?;
            formula::grounded(expr, &self.values)?;
        }
        Some(())
    }

    // Check every expression before the existing slot validator handles
    // placement, quoting and rendering. With a sourced CSV, a newly
    // introduced integer must have an expression, not just a plausible value.
    pub(super) fn check_csv(&self, body: &str) -> Option<()> {
        let (_, rows) = consistency::table(body)?;
        for field in rows.iter().flat_map(|row| row.iter()).map(str::trim) {
            if field.starts_with(vector::CALC) {
                self.evaluate(field)?;
            } else if let Ok(n) = field.parse::<i64>() {
                if n.to_string() == field && !self.values.contains(&n.checked_abs()?) {
                    return None;
                }
            }
        }
        Some(())
    }

    // Native JSON can carry an expression in a string slot. Substitute
    // complete values only, never keys, substrings or injected JSON syntax.
    pub(super) fn json<'a>(&self, body: &'a str) -> Option<Cow<'a, str>> {
        let mut data = crate::orchestration_acceptance::parse_strict_json(body.as_bytes()).ok()?;
        let mut remaining = 64usize;
        self.visit(&mut data, &mut remaining)?;
        if remaining == 64 {
            Some(Cow::Borrowed(body))
        } else {
            Some(Cow::Owned(format!("{data}\n")))
        }
    }

    fn visit(&self, v: &mut Value, remaining: &mut usize) -> Option<()> {
        match v {
            Value::String(s) if s.starts_with(vector::CALC) => {
                *remaining = remaining.checked_sub(1)?;
                *v = Value::from(self.evaluate(s)?);
            }
            Value::String(s) if s.contains(vector::CALC) => return None,
            Value::Array(rows) => {
                for row in rows {
                    self.visit(row, remaining)?;
                }
            }
            Value::Object(map) => {
                if map.keys().any(|key| key.contains(vector::CALC)) {
                    return None;
                }
                for field in map.values_mut() {
                    self.visit(field, remaining)?;
                }
            }
            Value::Number(n) if n.is_i64() => {
                if !self.values.contains(&n.as_i64()?.checked_abs()?) {
                    return None;
                }
            }
            _ => {}
        }
        Some(())
    }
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
        assert_eq!(inputs.values, BTreeSet::from([15, 19, 27]));
        assert!(inputs
            .check_csv("nom;prix\nIsla;@{19*15-27}\nPort;19")
            .is_some());
        assert!(inputs.check_csv("nom;prix\nIsla;@{19*32}").is_none());
        assert!(inputs.check_csv("nom;prix\nIsla;34").is_none());
        assert!(inputs.check_csv("nom;prix\nIsla;@{20+27}").is_none());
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
            assert!(inputs.json(bad).is_none());
        }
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
