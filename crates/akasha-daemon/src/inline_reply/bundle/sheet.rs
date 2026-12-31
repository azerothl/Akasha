//! Compile a single, private table of exact integers for one response.
//! Only the model selects cells, expressions, ordering and semantics. A
//! reference is resolved against the primary block, never another view.
use super::super::{formula, vector};
use super::consistency;
use std::{borrow::Cow, collections::BTreeMap, fmt::Write};

#[derive(Default)]
pub(super) struct Sheet {
    cells: BTreeMap<String, i64>,
}

impl Sheet {
    // The usual spreadsheet coordinates include the header row. The same
    // unambiguous CSV dialect is used by the independent consistency check.
    pub(super) fn read(tag: &str, body: &str) -> Option<Self> {
        let mut sheet = Self::default();
        if tag.eq_ignore_ascii_case("json") {
            let value = crate::orchestration_acceptance::parse_strict_json(body.as_bytes()).ok()?;
            if let Some(fields) = value.as_object() {
                for (key, value) in fields {
                    if key.len() <= 48
                        && key.starts_with(char::is_alphabetic)
                        && key.chars().all(|c| c == '_' || c.is_alphanumeric())
                    {
                        if let Some(number) = value.as_i64() {
                            sheet.cells.insert(key.clone(), number);
                        }
                    }
                }
            }
        } else if let Some((_, rows)) = consistency::table(body) {
            for (index, row) in rows.iter().enumerate() {
                for (col, cell) in ('A'..='Z').zip(row.iter()) {
                    // In particular, do not interpret zero-padded codes.
                    if let Ok(number) = cell.trim().parse::<i64>() {
                        if number.to_string() == cell.trim() {
                            sheet.cells.insert(format!("{col}{}", index + 2), number);
                        }
                    }
                }
            }
        }
        Some(sheet)
    }

    // Only explicit markers emitted by the local writer are evaluated.
    // The caller disables this protocol if the input uses the same syntax.
    // No implicit coercion, arbitrary string interpolation or recursive
    // expansion. Any invalid reference discards the entire projection.
    pub(super) fn project<'a>(&self, tag: &str, body: &'a str) -> Option<Cow<'a, str>> {
        if !body.contains(vector::CALC) {
            return Some(Cow::Borrowed(body));
        }
        let csv = tag.eq_ignore_ascii_case("csv");
        let json = tag.eq_ignore_ascii_case("json");
        if !(csv
            || json
            || consistency::prose(tag)
            || (tag.eq_ignore_ascii_case("svg")
                && (vector::is_compact(body) || vector::primitive_rows(body))))
        {
            // No expressions in raw XML, code blocks or unknown formats.
            return None;
        }
        if csv {
            let (_, rows) = consistency::table(body)?;
            let slots = rows
                .iter()
                .flat_map(|row| row.iter())
                .filter(|s| {
                    let s = s.trim();
                    s.starts_with(vector::CALC) && s.ends_with('}')
                })
                .count();
            if slots != body.matches(vector::CALC).count() {
                return None;
            }
        }
        let fields = self.cells.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        let mut out = String::new();
        let mut rest = body;
        for _ in 0..64 {
            let Some((prefix, after)) = rest.split_once(vector::CALC) else {
                break;
            };
            let (expr, tail) = after.split_once('}')?;
            out.push_str(prefix);
            if csv || json {
                // A computed value must occupy one unquoted numeric slot.
                // Keep all original formatting and every other byte as is.
                let (left, right) = if json {
                    (
                        prefix.trim_end().ends_with(['[', ',', ':']),
                        tail.trim_start().starts_with([']', ',', '}']),
                    )
                } else {
                    let separator = |c| matches!(c, ',' | ';' | '\t' | '\n' | '\r');
                    (
                        prefix.trim_end_matches(' ').ends_with(separator),
                        tail.trim_start_matches(' ').starts_with(separator)
                            || tail.trim().is_empty(),
                    )
                };
                if !left || !right || quoted(prefix, json) || expr.contains(['\n', '\r', '\t']) {
                    return None;
                }
            } else if !expr.chars().any(char::is_alphabetic) {
                // Existing numeric shape syntax is processed separately.
                // Pure arithmetic in prose or SVG text remains literal.
                out.push_str(vector::CALC);
                out.push_str(expr);
                out.push('}');
                rest = tail;
                continue;
            }
            write!(out, "{}", formula::bound_integer(expr, &fields)?).ok()?;
            rest = tail;
        }
        if rest.contains(vector::CALC) {
            return None;
        }
        out.push_str(rest);
        Some(Cow::Owned(out))
    }
}

// At each substitution we know the previous slot ended outside quotes.
// Doubled quotes in CSV toggle twice. JSON backslash escapes consume one
// following character. The complete result is parsed again before use.
fn quoted(s: &str, json: bool) -> bool {
    let mut chars = s.chars();
    let mut inside = false;
    while let Some(c) = chars.next() {
        if inside && json && c == '\\' {
            chars.next();
        } else if c == '"' {
            inside = !inside;
        }
    }
    inside
}
