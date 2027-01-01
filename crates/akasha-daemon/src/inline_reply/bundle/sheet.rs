//! Compile a single, private table of exact integers for one response.
//! Only the model selects cells, expressions, ordering and semantics. A
//! reference is resolved against the primary block, never another view.
use super::super::{formula, vector};
use super::consistency;
use std::{borrow::Cow, collections::BTreeMap, fmt::Write};

#[derive(Default)]
pub(super) struct Sheet {
    cells: BTreeMap<String, i64>,
    reserved: Vec<String>,
    rows: Vec<csv::StringRecord>,
    captions: BTreeMap<String, String>,
}

// A whole column must be requested explicitly. Never infer a range
// from a partial list of cells, the header, or the surrounding prose.
pub(super) fn column_expression(expr: &str) -> Option<(&str, &str)> {
    let (function, column) = expr.trim().strip_suffix(')')?.split_once('(')?;
    let function = function.trim();
    let column = column.trim();
    (!function.is_empty()
        && function.bytes().all(|c| c.is_ascii_alphabetic())
        && column.len() == 1
        && column.as_bytes()[0].is_ascii_uppercase())
    .then_some((function, column))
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
                    // Only a single identifier is a valid binding. Reserve
                    // other keys even when their values are nonnumeric: an
                    // apparent expression may actually be such a key.
                    if key.len() <= 48
                        && key.starts_with(char::is_alphabetic)
                        && key.chars().all(|c| c == '_' || c.is_alphanumeric())
                    {
                        if let Some(number) = value.as_i64() {
                            sheet.cells.insert(key.clone(), number);
                        }
                    } else {
                        let name = key.replace(char::is_whitespace, "");
                        if !name.is_empty() && name.len() <= 96 {
                            sheet.reserved.push(name);
                        }
                    }
                }
            }
        } else if let Some((_, rows)) = consistency::table(body) {
            sheet.rows = rows;
            for (index, row) in sheet.rows.iter().enumerate() {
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

    // Expand a closed set of primitives, never XML, instructions, or new
    // columns. Every instance binds to the same immutable CSV snapshot.
    fn repeat_rows(&self, body: &str) -> Option<String> {
        if self.rows.is_empty() || self.rows.len() > 128 || body.len() > 16384 {
            return None;
        }
        let mut out = String::new();
        for line in body.split_inclusive('\n') {
            let Some(template) = line.trim_start().strip_prefix("each ") else {
                // A fixed element can still contain absolute cell references.
                out.push_str(&self.project_slots("svg", line)?);
                if out.len() > 16384 {
                    return None;
                }
                continue;
            };
            if !vector::primitive_rows(template) || !template.contains(vector::CALC) {
                return None;
            }
            for (index, row) in self.rows.iter().enumerate() {
                let mut local = Self::default();
                local.cells.insert("i".into(), index as i64);
                for (col, value) in ('A'..='Z').zip(row) {
                    if let Some(n) = self.cells.get(&format!("{col}{}", index + 2)) {
                        local.cells.insert(col.to_string(), *n);
                    } else if !value.is_empty()
                        && value.len() <= 96
                        && value.chars().any(char::is_alphabetic)
                        && value.chars().all(|c| {
                            c.is_alphanumeric()
                                || matches!(c, ' ' | '-' | '_' | '’' | '\'' | '.' | '&')
                        })
                    {
                        local.captions.insert(col.to_string(), value.to_owned());
                    }
                }
                let row = local.project_slots("svg", template)?;
                out.push_str(row.trim_end());
                out.push('\n');
                if out.len() > 16384 {
                    return None;
                }
            }
        }
        Some(out)
    }

    // A JSON key such as "a-b" may look like subtraction, including
    // inside a larger formula. Refuse that reading at token boundaries.
    fn ambiguous(&self, expr: &str) -> bool {
        if self.reserved.is_empty() {
            return false;
        }
        let compact = expr.replace(char::is_whitespace, "");
        let word = |c: char| c == '_' || c.is_alphanumeric();
        self.reserved.iter().any(|key| {
            compact.match_indices(key.as_str()).any(|(idx, part)| {
                !compact[..idx].ends_with(word) && !compact[idx + part.len()..].starts_with(word)
            })
        })
    }

    // Only explicit markers emitted by the local writer are evaluated.
    // The caller disables this protocol if the input uses the same syntax.
    // No implicit coercion, arbitrary string interpolation or recursive
    // expansion. Any invalid reference discards the entire projection.
    pub(super) fn project<'a>(&self, tag: &str, body: &'a str) -> Option<Cow<'a, str>> {
        if tag.eq_ignore_ascii_case("svg")
            && body
                .lines()
                .any(|line| line.trim_start().starts_with("each "))
        {
            return self.repeat_rows(body).map(Cow::Owned);
        }
        self.project_slots(tag, body)
    }

    fn project_slots<'a>(&self, tag: &str, body: &'a str) -> Option<Cow<'a, str>> {
        if !body.contains(vector::CALC) {
            return Some(Cow::Borrowed(body));
        }
        let csv = tag.eq_ignore_ascii_case("csv");
        let json = tag.eq_ignore_ascii_case("json");
        let svg = tag.eq_ignore_ascii_case("svg");
        if svg {
            vector::formula_slots(body)?;
        } else if !(csv || json || consistency::prose(tag)) {
            return None;
        }
        // Never interpret markup as a template, even in a prose fence.
        if (svg || consistency::prose(tag)) && body.contains('<') && body.contains('>') {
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
            } else {
                // In prose and captions a standalone number may touch
                // punctuation, never another number, a code or an identifier.
                let attached =
                    |c: char| c.is_alphanumeric() || matches!(c, '_' | '#' | '-' | '@' | '`');
                if prefix.ends_with(attached)
                    || tail.starts_with(attached)
                    || expr.contains(['\n', '\r', '\t'])
                {
                    return None;
                }
            }
            if self.ambiguous(expr) {
                return None;
            }
            if let Some(label) = self.captions.get(expr) {
                if !svg || !vector::caption_slot(&out) {
                    return None;
                }
                out.push_str(label);
            } else if let Some((function, column)) =
                column_expression(expr).filter(|_| consistency::prose(tag) && !self.rows.is_empty())
            {
                // Use every row of the validated CSV, including repeated
                // values. A blank, a code or an absent column fails closed.
                if self.rows.len() > 64 {
                    return None;
                }
                let values = (2..=self.rows.len() + 1)
                    .map(|row| self.cells.get(&format!("{column}{row}")).copied())
                    .collect::<Option<Vec<_>>>()?;
                write!(out, "{}", formula::reduction(function, values)?).ok()?;
            } else {
                write!(out, "{}", formula::bound_integer(expr, &fields)?).ok()?;
            }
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
