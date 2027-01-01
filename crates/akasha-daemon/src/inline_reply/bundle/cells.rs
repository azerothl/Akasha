//! Only the evaluator can select a target. The writer returns one typed
//! correction per target, in order, without choosing paths or labels.
use super::{
    consistency,
    inputs::{Fault, Inputs},
};
use crate::orchestration_acceptance::parse_strict_json;
use serde_json::Value;
use std::fmt::Write;

struct Table {
    delimiter: Option<u8>,
    values: Value,
}

impl Table {
    fn read(csv: bool, body: &str) -> Option<Self> {
        if csv {
            let (d, keys, rows) = consistency::dialect(body)?;
            let records = std::iter::once(keys)
                .chain(rows)
                .map(|r| Value::Array(r.iter().map(Value::from).collect()))
                .collect();
            Some(Self {
                delimiter: Some(d),
                values: Value::Array(records),
            })
        } else {
            Some(Self {
                delimiter: None,
                values: parse_strict_json(body.as_bytes()).ok()?,
            })
        }
    }

    fn cell(&mut self, path: &[usize]) -> Option<&mut Value> {
        let mut v = &mut self.values;
        for i in path {
            let index = i.checked_sub(1)?;
            v = match v {
                Value::Array(items) => items.get_mut(index)?,
                Value::Object(map) => map.values_mut().nth(index)?,
                _ => return None,
            };
        }
        Some(v)
    }

    // Do not turn another measurement into an identifier. A replacement
    // number must be explicitly assigned to this field in the current
    // masked source and have one possible destination in the table.
    fn declared_id(&self, path: &[usize], source: &str) -> Option<i64> {
        let (fields, col): (Vec<&str>, usize) = match (&self.values, path) {
            (Value::Array(rows), [2, col]) if self.delimiter.is_some() && rows.len() == 2 => (
                rows.first()?
                    .as_array()?
                    .iter()
                    .map(Value::as_str)
                    .collect::<Option<_>>()?,
                *col,
            ),
            (Value::Array(rows), [1, col]) if self.delimiter.is_none() && rows.len() == 1 => (
                rows.first()?
                    .as_object()?
                    .keys()
                    .map(String::as_str)
                    .collect(),
                *col,
            ),
            (Value::Object(map), [col]) => (map.keys().map(String::as_str).collect(), *col),
            _ => return None,
        };
        let field = fields.get(col.checked_sub(1)?)?.trim();
        if fields
            .iter()
            .filter(|s| s.trim().eq_ignore_ascii_case(field))
            .count()
            != 1
        {
            return None;
        }
        let plain = super::super::QUOTED.replace_all(source, " ");
        if plain
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|s| s.eq_ignore_ascii_case(field))
            .count()
            != 1
        {
            return None;
        }
        let mut assignments = plain.split(['\n', ';']).filter_map(|s| {
            let (name, value) = s.split_once([':', '='])?;
            name.trim()
                .eq_ignore_ascii_case(field)
                .then_some(value.trim())
        });
        let value = assignments.next()?;
        if assignments.next().is_some() {
            return None;
        }
        canonical_integer(value.strip_suffix('.').unwrap_or(value))
    }

    fn render(&self) -> Option<String> {
        if let Some(d) = self.delimiter {
            let mut writer = csv::WriterBuilder::new()
                .delimiter(d)
                .from_writer(Vec::new());
            for record in self.values.as_array()? {
                let cells = record
                    .as_array()?
                    .iter()
                    .map(Value::as_str)
                    .collect::<Option<Vec<_>>>()?;
                writer.write_record(cells).ok()?;
            }
            String::from_utf8(writer.into_inner().ok()?).ok()
        } else {
            Some(format!("{}\n", self.values))
        }
    }
}

fn canonical_integer(text: &str) -> Option<i64> {
    let n: i64 = text.parse().ok()?;
    (n.to_string() == text).then_some(n)
}

// The type comes only from a field-specific result of the original
// validator. Never infer it from a suggested value or a model-supplied path.
fn literal(fault: &Fault) -> bool {
    matches!(
        fault.reason,
        "invalid_rank" | "invalid_constant" | "invalid_identifier"
    )
}

#[derive(Clone)]
pub(super) struct Cells(Vec<Fault>);

impl Cells {
    /// Enumerate errors using the real validator on a disposable projection.
    /// Null/empty cells authorize no operands and never enter the response.
    /// Unlocated faults and structural errors still require a whole-table retry.
    pub(super) fn locate(
        inputs: &Inputs,
        original: &str,
        csv: bool,
        linked: bool,
        fault: &Fault,
    ) -> Option<Self> {
        if !(csv || linked) || (!inputs.measured() && !literal(fault)) {
            return None;
        }
        let mut table = Table::read(csv, original)?;
        let mut issue = fault.clone();
        let mut slots = Vec::new();
        loop {
            if slots.len() >= 32
                || issue.position.is_empty()
                || !(literal(&issue)
                    || (inputs.measured()
                        && matches!(
                            issue.reason,
                            "missing_expression" | "invalid_expression" | "unknown_operand"
                        )))
                || (csv && issue.position.len() != 2)
            {
                return None;
            }
            let cell = table.cell(&issue.position)?;
            if !(cell.is_number() || cell.as_str().is_some_and(|s| !s.is_empty())) {
                return None;
            }
            *cell = if csv { Value::from("") } else { Value::Null };
            slots.push(issue);
            let probe = table.render()?;
            let result = if csv {
                inputs.check_csv(&probe, linked)
            } else {
                inputs.json(&probe).map(|_| ())
            };
            issue = match result {
                Ok(()) => break,
                // Source coverage is checked again after binding all expressions.
                Err(e) if e.reason == "source_coverage" => break,
                Err(e) => e,
            };
        }
        Some(Self(slots))
    }

    pub(super) fn has_literals(&self) -> bool {
        self.0.iter().any(literal)
    }

    pub(super) fn has_expressions(&self) -> bool {
        self.0.iter().any(|issue| !literal(issue))
    }

    pub(super) fn request(&self, csv: bool, prompt: &mut String) {
        if self.has_literals() {
            for (i, fault) in self.0.iter().enumerate() {
                let kind = if literal(fault) {
                    "entier JSON sans guillemets"
                } else {
                    "opération en chaîne JSON sur les références fN"
                };
                write!(
                    prompt,
                    "\n{}. {} Format attendu, {kind}.",
                    i + 1,
                    fault.describe(csv)
                )
                .unwrap();
            }
            write!(prompt, "\nRetourne seulement un tableau JSON de {} éléments dans cet ordre. Aucune adresse de cellule ni autre contenu.",self.0.len()).unwrap();
            return;
        }
        for (i, fault) in self.0.iter().enumerate() {
            write!(prompt, "\n{}. {}", i + 1, fault.describe(csv)).unwrap();
        }
        write!(prompt, "\nRetourne seulement un tableau JSON de {} chaînes dans cet ordre. Chaque chaîne est l’opération à effectuer sur les références fN, sans résultat ni égalité. Syntaxe possible : \"f1+f2\" ou \"max(f1|f2)\". N’écris ni la table ni les autres blocs.", self.0.len()).unwrap();
    }

    fn replacement(
        table: &Table,
        source: &str,
        issue: &Fault,
        value: &Value,
        full: bool,
    ) -> Option<Value> {
        if literal(issue) {
            // CSV fields in an echoed table are strings by construction.
            // Every other literal, including a compact patch, must be a
            // real JSON integer. No identifiers with implicit zero padding,
            // decimal truncation, expression slots or null placeholders.
            let number = if full && table.delimiter.is_some() {
                canonical_integer(value.as_str()?)?
            } else {
                value.as_i64()?
            };
            if issue.reason == "invalid_identifier"
                && table.declared_id(&issue.position, source)? != number
            {
                return None;
            }
            return Some(if table.delimiter.is_some() {
                Value::String(number.to_string())
            } else {
                Value::from(number)
            });
        }
        let raw = value.as_str()?.trim();
        if full {
            return raw.starts_with("@{").then(|| value.clone());
        }
        let expr = raw
            .strip_prefix("@{")
            .and_then(|v| v.strip_suffix('}'))
            .unwrap_or(raw);
        if expr.is_empty() || expr.len() > 96 || expr.contains(['{', '}', '\n', '\r', '\t']) {
            return None;
        }
        Some(Value::String(format!("@{{{expr}}}")))
    }

    /// The small wire form contains no paths and no table. A client returning
    /// a complete table must keep every non-target cell and the entire schema.
    pub(super) fn apply(
        &self,
        csv: bool,
        original: &str,
        text: &str,
        replacement: Option<&str>,
        source: &str,
    ) -> Option<String> {
        let mut table = Table::read(csv, original)?;
        if let Some(body) = replacement {
            let mut other = Table::read(csv, body)?;
            if other.delimiter != table.delimiter {
                return None;
            }
            for issue in &self.0 {
                let cell = other.cell(&issue.position)?;
                let repaired = Self::replacement(&table, source, issue, cell, true)?;
                *table.cell(&issue.position)? = repaired;
            }
            if table.values != other.values {
                return None;
            }
        } else {
            let Value::Array(repairs) = parse_strict_json(text.trim().as_bytes()).ok()? else {
                return None;
            };
            if repairs.len() != self.0.len() {
                return None;
            }
            for (value, issue) in repairs.iter().zip(&self.0) {
                let repaired = Self::replacement(&table, source, issue, value, false)?;
                *table.cell(&issue.position)? = repaired;
            }
        }
        table.render()
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_masked_and_padded_identifiers_are_never_inferred() {
        let table = Table::read(true, "nom;id\nTilleul;55\n").unwrap();
        let id = |source| table.declared_id(&[2, 2], source);
        assert_eq!(id("id = 41; hauteur = 12."), Some(41));
        for source in [
            "id = 041.",
            "id = 41; id = 42.",
            "id = [masqué]; hauteur = 41.",
            "« id = 41 »",
            "id = 41; correction id = [masqué].",
            "id = 41.5",
            "code = 41.",
        ] {
            assert_eq!(id(source), None, "{source}");
        }
        let multiple = Table::read(true, "nom;id\nPoire;71\nPêche;82\n").unwrap();
        assert_eq!(multiple.declared_id(&[3, 2], "id = 41."), None);
        let object = Table::read(false, r#"[{"id":7,"ID":42}]"#).unwrap();
        assert_eq!(object.declared_id(&[1, 2], "id = 41."), None);
    }
}
