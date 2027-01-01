//! Only the evaluator can select a target. The writer returns one expression
//! for each target, in order, and cannot choose a path, label or delimiter.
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
        if !inputs.measured() || !(csv || linked) {
            return None;
        }
        let mut table = Table::read(csv, original)?;
        let mut issue = fault.clone();
        let mut slots = Vec::new();
        loop {
            if slots.len() >= 32
                || issue.position.is_empty()
                || !matches!(
                    issue.reason,
                    "missing_expression" | "invalid_expression" | "unknown_operand"
                )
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

    pub(super) fn request(&self, csv: bool, prompt: &mut String) {
        for (i, fault) in self.0.iter().enumerate() {
            write!(prompt, "\n{}. {}", i + 1, fault.describe(csv)).unwrap();
        }
        write!(prompt, "\nRetourne seulement un tableau JSON de {} chaînes dans cet ordre. Chaque chaîne est l’opération à effectuer sur les références fN, sans résultat ni égalité. Syntaxe possible : \"f1+f2\" ou \"max(f1|f2)\". N’écris ni la table ni les autres blocs.", self.0.len()).unwrap();
    }

    /// The small wire form contains no paths and no table. A client returning
    /// a complete table must keep every non-target cell and the entire schema.
    pub(super) fn apply(
        &self,
        csv: bool,
        original: &str,
        text: &str,
        replacement: Option<&str>,
    ) -> Option<String> {
        let mut table = Table::read(csv, original)?;
        if let Some(body) = replacement {
            let mut other = Table::read(csv, body)?;
            if other.delimiter != table.delimiter {
                return None;
            }
            for issue in &self.0 {
                let cell = other.cell(&issue.position)?;
                if !cell.as_str()?.trim().starts_with("@{") {
                    return None;
                }
                *table.cell(&issue.position)? = cell.clone();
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
            for (expr, issue) in repairs.iter().zip(&self.0) {
                let raw = expr.as_str()?.trim();
                let expr = raw
                    .strip_prefix("@{")
                    .and_then(|v| v.strip_suffix('}'))
                    .unwrap_or(raw);
                if expr.is_empty() || expr.len() > 96 || expr.contains(['{', '}', '\n', '\r', '\t'])
                {
                    return None;
                }
                *table.cell(&issue.position)? = Value::String(format!("@{{{expr}}}"));
            }
        }
        table.render()
    }
}
