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

    // A single record gives each explicit assignment a unique destination.
    // Keep ordinals in the same order used by cell() and the evaluator.
    fn single_record(&self) -> Option<(Vec<usize>, Vec<(&str, &Value)>)> {
        let (prefix, map) = match &self.values {
            Value::Array(rows) if self.delimiter.is_some() && rows.len() == 2 => {
                let headers = rows[0].as_array()?;
                let row = rows[1].as_array()?;
                let fields = headers
                    .iter()
                    .zip(row)
                    .map(|(k, v)| Some((k.as_str()?, v)))
                    .collect::<Option<_>>()?;
                return Some((vec![2], fields));
            }
            Value::Array(rows) if self.delimiter.is_none() && rows.len() == 1 => {
                (vec![1], rows[0].as_object()?)
            }
            Value::Object(map) => (vec![], map),
            _ => return None,
        };
        Some((prefix, map.iter().map(|(k, v)| (k.as_str(), v)).collect()))
    }

    fn declared_id(&self, path: &[usize], source: &str) -> Option<i64> {
        let (prefix, fields) = self.single_record()?;
        let (col, row) = path.split_last()?;
        if row != prefix.as_slice() {
            return None;
        }
        let name = fields.get(col.checked_sub(1)?)?.0.trim();
        if fields
            .iter()
            .filter(|(k, _)| k.trim().eq_ignore_ascii_case(name))
            .count()
            != 1
        {
            return None;
        }
        identifiers(source).get(&name.to_ascii_lowercase()).copied()
    }

    fn check_ids(
        &self,
        ids: &std::collections::BTreeMap<String, i64>,
        omitted: &[Fault],
    ) -> Result<(), Fault> {
        let Some((prefix, fields)) = self.single_record() else {
            return Ok(());
        };
        for (index, (key, cell)) in fields.iter().enumerate() {
            let Some(number) = ids.get(&key.trim().to_ascii_lowercase()) else {
                continue;
            };
            let mut position = prefix.clone();
            position.push(index + 1);
            // Omit only the disposable projection's already located slots.
            // Null or empty identifiers in a real response are never exempt.
            if omitted.iter().any(|e| e.position == position) {
                continue;
            }
            let actual = cell.as_i64().or_else(|| canonical_integer(cell.as_str()?));
            if actual != Some(*number) {
                return Err(Fault {
                    reason: "invalid_identifier",
                    position,
                });
            }
        }
        Ok(())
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

// A measurement elsewhere in the source is not proof of an identifier.
// Accept only unquoted, unique assignments from the current masked request.
fn identifiers(source: &str) -> std::collections::BTreeMap<String, i64> {
    let plain = super::super::QUOTED.replace_all(source, " ");
    let mut ids = std::collections::BTreeMap::new();
    for clause in plain.split(['\n', ';']) {
        let Some((name, value)) = clause.split_once([':', '=']) else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        if !super::inputs::identifier(&name) {
            continue;
        }
        let value = value.trim();
        if let Some(n) = canonical_integer(value.strip_suffix('.').unwrap_or(value)) {
            ids.insert(name, n);
        }
    }
    if !ids.is_empty() {
        let mut seen = std::collections::BTreeSet::new();
        for word in plain.split(|c: char| !c.is_alphanumeric() && c != '_') {
            let key = word.to_ascii_lowercase();
            if ids.contains_key(&key) && !seen.insert(key.clone()) {
                ids.remove(&key);
            }
        }
        ids.retain(|key, _| seen.contains(key));
    }
    ids
}

// Validate before formula substitution on first drafts and full replacements,
// even when no operation or plot is required. Never evaluate an ID expression.
pub(super) fn check_identifiers(source: &str, csv: bool, body: &str) -> Result<(), Fault> {
    let ids = identifiers(source);
    if !ids.is_empty() {
        if let Some(table) = Table::read(csv, body) {
            table.check_ids(&ids, &[])?;
        }
    }
    Ok(())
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
        source: &str,
        original: &str,
        csv: bool,
        linked: bool,
        fault: &Fault,
    ) -> Option<Self> {
        if !(csv || linked) || (!inputs.measured() && !literal(fault)) {
            return None;
        }
        let mut table = Table::read(csv, original)?;
        let ids = identifiers(source);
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
            let result = if let Err(e) = table.check_ids(&ids, &slots) {
                Err(e)
            } else if csv {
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

    pub(super) fn count(&self) -> usize {
        self.0.len()
    }

    // A compact correction without a fresh summary is safe only when every
    // target was a literal integer and the final values are exactly the same.
    // Compare parsed fields so quoting changes cannot move the comparison.
    pub(super) fn confirms_csv(&self, original: &str, corrected: &str) -> bool {
        let (Some(mut before), Some(mut after)) =
            (Table::read(true, original), Table::read(true, corrected))
        else {
            return false;
        };
        let value = |table: &mut Table, issue: &Fault| {
            canonical_integer(table.cell(&issue.position)?.as_str()?.trim())
        };
        self.0.iter().all(|issue| {
            value(&mut before, issue).is_some_and(|n| value(&mut after, issue) == Some(n))
        })
    }

    pub(super) fn request(&self, csv: bool, prompt: &mut String, summaries: &[(&str, &str)]) {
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
        } else {
            for (i, fault) in self.0.iter().enumerate() {
                write!(prompt, "\n{}. {}", i + 1, fault.describe(csv)).unwrap();
            }
        }
        if !summaries.is_empty() {
            write!(prompt, "\nNombre de corrections de cellules en tête de liste = {}. Pour une opération, fournis une chaîne sur les références fN, sans résultat ni égalité.", self.count()).unwrap();
            for (offset, (tag, spec)) in summaries.iter().enumerate() {
                write!(prompt, "\n{}. Nouvelle synthèse du bloc {tag}, en une chaîne. Consigne de fond : {}. Rédige une phrase autonome avec les libellés demandés sauf si un nombre seul est requis. Insère au moins une formule sur le CSV corrigé. Pour toute une colonne numérique, écris @{{fonction(lettre)}} en remplaçant fonction par sum, min, max, range, avg, median ou count et lettre par la majuscule de la colonne. Pour une sélection, écris @{{expression}} sur les cellules visées (lettre puis numéro, ligne 1 = en-tête). Citation brute indépendante : @{{fN}}. Aucun nombre en clair.", self.count() + offset + 1, serde_json::json!(spec)).unwrap();
            }
            // Show the exact number and order of primitive slots. Never
            // supply a plausible answer, table coordinate or source value.
            let mut shape: Vec<_> = self
                .0
                .iter()
                .map(|issue| {
                    if literal(issue) {
                        "<entier>".to_owned()
                    } else {
                        r#""<opération sur fN>""#.to_owned()
                    }
                })
                .collect();
            shape.extend(
                summaries
                    .iter()
                    .map(|_| r#""<texte avec formule sur cellules>""#.to_owned()),
            );
            write!(prompt, "\nRetourne seulement un tableau JSON de {} éléments dans cet ordre. Remplace les champs entre chevrons. Pas de clé, de bloc, ni de tableau imbriqué. Respecte ce gabarit :\n[{}]", shape.len(), shape.join(", ")).unwrap();
            return;
        }
        if self.has_literals() {
            write!(prompt, "\nRetourne seulement un tableau JSON de {} éléments dans cet ordre. Aucune adresse de cellule ni autre contenu.",self.0.len()).unwrap();
            return;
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
    fn only_a_literal_matches_an_unambiguous_single_record_identifier() {
        let source = "ID = 57; hauteur = 8.";
        for body in [
            r#"{"id":8,"hauteur":8}"#,
            r#"[{"id":"8","hauteur":8}]"#,
            r#"{"id":null,"hauteur":8}"#,
            r#"{"id":"@{57}","hauteur":8}"#,
            r#"{"id":"057","hauteur":8}"#,
        ] {
            assert_eq!(
                check_identifiers(source, false, body).unwrap_err().reason,
                "invalid_identifier"
            );
        }
        for field in ["8", "@{57}", "057", ""] {
            assert_eq!(
                check_identifiers(source, true, &format!("id;hauteur\n{field};8"))
                    .unwrap_err()
                    .position,
                vec![2, 1]
            );
        }
        assert!(check_identifiers(source, true, "id;hauteur\n57;8").is_ok());
        assert!(check_identifiers(source, false, r#"{"id":"57"}"#).is_ok());
        assert!(check_identifiers(source, false, r#"[{"id":57}]"#).is_ok());
        assert!(check_identifiers(source, false, r#"[{"id":57},{"id":63}]"#).is_ok());
        assert!(check_identifiers("id = 57; id = 81.", false, r#"{"id":81}"#).is_ok());
    }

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
