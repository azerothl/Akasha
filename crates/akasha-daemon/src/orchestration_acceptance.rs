//! Deterministic acceptance checks for bounded arithmetic and reconciliation
//! explicitly requested in an orchestration's original user message.

use anyhow::{anyhow, bail, ensure, Context, Result};
use regex::Regex;
use serde::de::{Error, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use akasha_tools::ToolsPolicy;

const MAX_REQUEST_BYTES: usize = 64 * 1024;
const MAX_INPUT_BYTES: usize = 512 * 1024;
const MAX_ROWS: usize = 16_384;

pub(crate) const WRITE_SCOPE_MARKER: &str = "[Scoped orchestration step]";

static WORKSPACE_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)workspace:/[A-Za-z0-9_./-]+\.(?:csv|json)\b").expect("workspace file")
});
static DEPENDENT_STEPS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:étapes? (?:inter)?dépendantes?|étape précédente|dependent steps|previous step|prerequisites?)\b")
        .expect("dependent workflow")
});
static SUM_INTENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:additionne(?:z|r)?|(?:fais|calculez?) la somme|sum(?: up)?|add up)\b")
        .expect("sum intent")
});
static INTEGER_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:json contenant|json (?:with|containing))\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?:,|\()\s*(?:un |an )?(?:entier|integer)\b",
    )
    .expect("explicit integer field")
});
static COMPARE_INTENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bcompare\b.*\br[ée]f[ée]rence par r[ée]f[ée]rence\b")
        .expect("row comparison intent")
});
static VERDICT_TERMS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:json contient|json (?:with|containing))\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(\s*([A-Za-z_][A-Za-z0-9_]*)\s+si[^,\r\n)]*,\s*([A-Za-z_][A-Za-z0-9_]*)\s+(?:si|d[èe]s)\b[^)\r\n]*\)\s+et\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(\s*liste des [ée]carts\b",
    )
    .expect("named verdict values and differences")
});
static DIFFERENCE_FIELDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\bchacun avec\s+([A-Za-z_][A-Za-z0-9_]*),\s*([A-Za-z_][A-Za-z0-9_]*_attendu)\s+et\s+([A-Za-z_][A-Za-z0-9_]*_(?:provisoire|observ[ée]))\b",
    )
    .expect("expected and observed field names")
});
static WRITE_JSON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b(?:écris|ecris|écrivez|crée|cree|enregistre|write|create|save)\b[^.!?\r\n]{0,80}?(workspace:/[A-Za-z0-9_./-]+\.json)\b"#,
    )
    .expect("written workspace JSON")
});
static URGENT_ACTIONS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\brelances urgentes\b[^.\r\n]{0,180}\bquantit[ée] command[ée]e d[ée]passe la quantit[ée] (?:effectivement )?re[çc]ue\b")
        .expect("urgent shortage selection")
});
static SORTED_REFERENCES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bavec la seule cl[ée] ([A-Za-z_][A-Za-z0-9_]*)\s*\(\s*liste tri[ée]e de r[ée]f[ée]rences\s*\)")
        .expect("sorted action references")
});
static SUMMARY_FIELDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\bavec ([A-Za-z_][A-Za-z0-9_]*) et ([A-Za-z_][A-Za-z0-9_]*)\s*\(\s*entiers\s*\)",
    )
    .expect("named integer summary fields")
});
static WEIGHTED_SHORTAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\ble total porte sur les r[ée]f[ée]rences à relancer, avec le manque multipli[ée] par le prix unitaire\b")
        .expect("weighted sum over selected references")
});
static COLUMN_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b(?:colonne|column|champ|field)\s+(?:(?:de|of|named|nommé[e]?|intitulé[e]?)\s+)?(?:["'«“\x60]\s*)?([\p{L}_][\p{L}\d_]*)\b"#,
    )
    .expect("explicit CSV column")
});
static FILTERED_SUM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:uniquement pour|seulement pour|sauf|hors|exclu(?:s|e|es|re|ant|ez|sions?)|filtr(?:es?|ez|er|ant|ages?|[ée]es?|és?)|positi(?:fs?|ves?)|n[ée]gati(?:fs?|ves?)|sup[ée]rieur(?:e|s|es)?|inf[ée]rieur(?:e|s|es)?|where|except|excluding|greater than|less than)\b|[<>]",
    )
    .expect("restricted sum")
});

#[derive(Debug, Default)]
pub(crate) struct Acceptance {
    pub(crate) checks: Vec<Check>,
    pub(crate) branch: Option<Branch>,
}

#[derive(Debug)]
pub(crate) struct Check {
    pub(crate) output: String,
    pub(crate) kind: &'static str,
}

#[derive(Debug)]
pub(crate) struct Branch {
    pub(crate) output: String,
    pub(crate) stops_dependents: bool,
}

struct SumRule<'a> {
    source: PathBuf,
    output: PathBuf,
    field: &'a str,
    clause: &'a str,
}

struct CompareRule<'a> {
    source: PathBuf,
    draft: PathBuf,
    output: PathBuf,
    verdict: &'a str,
    conforming: &'a str,
    blocked: &'a str,
    differences: &'a str,
    key: &'a str,
    expected: &'a str,
    observed: &'a str,
    data_key: &'a str,
    stops_dependents: bool,
    source_declaration_end: usize,
}

struct FollowUpRule<'a> {
    comparison: CompareRule<'a>,
    orders: Vec<PathBuf>,
    actions: PathBuf,
    summary: PathBuf,
    references_field: &'a str,
    count_field: &'a str,
    total_field: &'a str,
}

fn path_under_root(root: &Path, candidate: &str) -> Option<PathBuf> {
    let candidate = candidate.trim().trim_matches('"');
    let relative = match candidate.strip_prefix("workspace:/") {
        Some(relative) => Path::new(relative),
        None => {
            let path = Path::new(candidate);
            if path.is_absolute() {
                path.strip_prefix(root).ok()?
            } else {
                path
            }
        }
    };
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        || relative.to_string_lossy().contains(':')
    {
        return None;
    }
    Some(relative.to_path_buf())
}

fn display_path(relative: &Path) -> String {
    format!(
        "workspace:/{}",
        relative.to_string_lossy().replace('\\', "/")
    )
}

fn explicit_paths(root: &Path, text: &str) -> BTreeSet<PathBuf> {
    let listed = text.lines().filter_map(|line| {
        let quoted = line.trim().strip_prefix('"')?.strip_suffix('"')?;
        // Quoted whole lines are source paths, unlike filenames quoted in prose.
        (Path::new(quoted).is_absolute() || quoted.starts_with("workspace:/")).then_some(quoted)
    });
    WORKSPACE_FILE
        .find_iter(text)
        .map(|path| path.as_str())
        .chain(listed)
        .filter_map(|path| path_under_root(root, path))
        .collect()
}

fn extension_matches(path: &Path, suffix: &str) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(suffix))
}

fn only<T>(mut iter: impl Iterator<Item = T>) -> Option<T> {
    let first = iter.next()?;
    iter.next().is_none().then_some(first)
}

// Bind to the write immediately preceding the stated output contract.
fn written_output(root: &Path, clause: &str) -> Option<PathBuf> {
    WRITE_JSON
        .captures_iter(clause)
        .last()
        .and_then(|matched| path_under_root(root, matched.get(1)?.as_str()))
}

fn find_sum<'a>(root: &Path, request: &'a str) -> Option<SumRule<'a>> {
    for clause in request.split("\n\n") {
        if !SUM_INTENT.is_match(clause) {
            continue;
        }
        let Some(field) = INTEGER_FIELD
            .captures(clause)
            .and_then(|matched| matched.get(1))
        else {
            continue;
        };
        let Some(output) = written_output(root, &clause[..field.start()]) else {
            continue;
        };
        let local = explicit_paths(root, clause);
        let all;
        let candidates = if local.iter().any(|path| extension_matches(path, "csv")) {
            &local
        } else {
            all = explicit_paths(root, request);
            &all
        };
        let source = only(
            candidates
                .iter()
                .filter(|path| extension_matches(path, "csv")),
        )?;
        return Some(SumRule {
            source: source.clone(),
            output,
            field: field.as_str(),
            clause,
        });
    }
    None
}

fn find_comparison<'a>(root: &Path, request: &'a str) -> Option<CompareRule<'a>> {
    // Limit this compiler to a directly expressed comparison and a named JSON
    // contract. The planner and its acceptance-criteria prose cannot add rules.
    let contract = VERDICT_TERMS.captures(request)?;
    let fields = DIFFERENCE_FIELDS.captures(request)?;
    let verdict = contract.get(1)?.as_str();
    let conforming = contract.get(2)?.as_str();
    let blocked = contract.get(3)?.as_str();
    let differences = contract.get(4)?.as_str();
    let key = fields.get(1)?.as_str();
    let expected = fields.get(2)?.as_str();
    let observed = fields.get(3)?.as_str();
    let data_key = expected.strip_suffix("_attendu")?;
    if verdict == differences || conforming == blocked || key == expected || key == observed {
        return None;
    }
    if observed
        .strip_suffix("_provisoire")
        .or_else(|| observed.strip_suffix("_observé"))
        != Some(data_key)
    {
        return None;
    }
    let before_contract = &request[..contract.get(0)?.start()];
    let compare = COMPARE_INTENT.find_iter(before_contract).last()?;
    let output = written_output(root, &before_contract[compare.end()..])?;
    let preceding_paths = explicit_paths(root, &request[..compare.start()]);
    let draft = only(
        preceding_paths
            .iter()
            .filter(|path| extension_matches(path, "json")),
    )?;
    let source = only(preceding_paths.iter().filter(|path| {
        extension_matches(path, "csv")
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| before_contract[compare.start()..]
                    .split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.'))
                    .any(|token| token.trim_end_matches('.') == name))
    }))?;
    let stop = Regex::new(&format!(
        r#"(?i)\bsi\s+(?:le\s+)?{}\s+vaut\s+["'\x60]?{}["'\x60]?\s*,\s*(?:terminez?|arr[êe]tez?|interromps|interrompez|stop)\b"#,
        regex::escape(verdict),
        regex::escape(blocked),
    ))
    .ok()?;
    let stops_dependents = stop.is_match(&request[contract.get(0)?.end()..]);
    Some(CompareRule {
        source: source.clone(),
        draft: draft.clone(),
        output,
        verdict,
        conforming,
        blocked,
        differences,
        key,
        expected,
        observed,
        data_key,
        stops_dependents,
        source_declaration_end: compare.start(),
    })
}

fn find_follow_up<'a>(root: &Path, request: &'a str) -> Option<FollowUpRule<'a>> {
    let comparison = find_comparison(root, request)?;
    if !comparison.stops_dependents {
        return None;
    }
    let continue_branch = Regex::new(&format!(
        r#"(?i)\bsi\s+(?:le\s+)?{}\s+vaut\s+["'\x60]?{}["'\x60]?\s*,"#,
        regex::escape(comparison.verdict),
        regex::escape(comparison.conforming),
    ))
    .ok()?;
    let control = display_path(&comparison.output);
    let actions_line = only(request.lines().filter(|line| {
        line.contains(&control) && continue_branch.is_match(line) && URGENT_ACTIONS.is_match(line)
    }))?;
    let actions = written_output(root, actions_line)?;
    let fields = SORTED_REFERENCES.captures(actions_line)?;
    let references_field = fields.get(1)?.as_str();
    let action_path = display_path(&actions);
    let summary_line = only(
        request
            .lines()
            .filter(|line| line.contains(&action_path) && WEIGHTED_SHORTAGE.is_match(line)),
    )?;
    let summary = written_output(root, summary_line)?;
    let names = SUMMARY_FIELDS.captures(summary_line)?;
    let count_field = names.get(1)?.as_str();
    let total_field = names.get(2)?.as_str();
    if actions == comparison.output
        || summary == comparison.output
        || actions == summary
        || count_field == total_field
    {
        return None;
    }
    let orders = explicit_paths(root, &request[..comparison.source_declaration_end])
        .into_iter()
        .filter(|path| extension_matches(path, "csv") && path != &comparison.source)
        .collect::<Vec<_>>();
    if orders.is_empty() || orders.len() > 8 {
        return None;
    }
    Some(FollowUpRule {
        comparison,
        orders,
        actions,
        summary,
        references_field,
        count_field,
        total_field,
    })
}

/// A declared output cannot redirect this step into another file through a link.
pub(crate) fn unlinked_output(root: &Path, path: &Path) -> bool {
    // A Windows temp directory may be spelled with a short name (RUNNER~1)
    // while bounded_path returns the long, canonical workspace path.
    let given_root = crate::api_path_utils::strip_verbatim_prefix(root.to_path_buf());
    let Ok(root) = root.canonicalize() else { return false };
    let root = crate::api_path_utils::strip_verbatim_prefix(root);
    let path = crate::api_path_utils::strip_verbatim_prefix(path.to_path_buf());
    let Ok(relative) = path.strip_prefix(&given_root).or_else(|_| path.strip_prefix(&root)) else {
        return false;
    };
    if relative.as_os_str().is_empty() { return false; }
    let mut current = root;
    for part in relative.components() {
        let Component::Normal(name) = part else { return false };
        current.push(name);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) => {
                if meta.is_symlink() { return false; }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if meta.file_attributes() & 0x400 != 0 { return false; }
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if meta.is_file() && meta.nlink() > 1 { return false; }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return false,
        }
    }
    true
}

fn read_scoped(root: &Path, path: &Path, policy: &ToolsPolicy) -> Result<Vec<u8>> {
    ensure!(
        policy.can_use_tool("read_file") && !policy.requires_approval("read_file"),
        "Vérification indépendante indisponible pour les lectures qui exigent une autorisation."
    );
    let display = display_path(path);
    let absolute = root.join(path);
    let canonical_root = root.canonicalize()?;
    let canonical = absolute
        .canonicalize()
        .with_context(|| format!("Fichier attendu pour la vérification : {display}."))?;
    let policy_path = crate::api_path_utils::strip_verbatim_prefix(canonical.clone());
    ensure!(
        canonical.starts_with(&canonical_root)
            && policy.can_read(&absolute)
            && policy.can_read(&policy_path),
        "Fichier hors du périmètre de vérification : {display}."
    );
    let file = File::open(canonical)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= MAX_INPUT_BYTES as u64,
        "Le fichier est trop volumineux ou incompatible avec la vérification : {display}."
    );
    let mut buffer = Vec::new();
    file.take((MAX_INPUT_BYTES + 1) as u64)
        .read_to_end(&mut buffer)?;
    ensure!(
        buffer.len() <= MAX_INPUT_BYTES,
        "Le fichier a dépassé la limite de vérification : {display}."
    );
    Ok(buffer)
}

fn csv_rows(bytes: &[u8]) -> Result<(csv::StringRecord, Vec<csv::StringRecord>)> {
    let mut reader = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes));
    let headers = reader.headers()?.clone();
    ensure!(
        !headers.is_empty(),
        "La source CSV ne contient pas d'en-têtes."
    );
    let names = headers.iter().collect::<BTreeSet<_>>();
    ensure!(
        names.len() == headers.len(),
        "Les en-têtes CSV doivent être uniques."
    );
    let rows = reader
        .records()
        .take(MAX_ROWS + 1)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ensure!(
        !rows.is_empty() && rows.len() <= MAX_ROWS,
        "La source CSV est vide ou dépasse la limite de vérification."
    );
    Ok((headers, rows))
}

fn integer_sum(bytes: &[u8], clause: &str) -> Result<i64> {
    let (headers, rows) = csv_rows(bytes)?;
    // File names, path components and the output key are not column declarations.
    let instruction = WORKSPACE_FILE.replace_all(clause, "");
    ensure!(
        !FILTERED_SUM.is_match(&instruction),
        "Une somme filtrée ne peut pas être validée par une somme de colonne entière."
    );
    let columns = COLUMN_NAME.captures_iter(&instruction)
        .filter_map(|capture| capture.get(1).map(|name| name.as_str()))
        .collect::<BTreeSet<_>>();
    let column = match columns.len() {
        0 => only((0..headers.len()).filter(|index| {
            rows.iter().all(|row| row[*index].parse::<i64>().is_ok())
        })).ok_or_else(|| anyhow!("La somme doit désigner une colonne d'entiers non ambiguë."))?,
        1 => headers.iter().position(|name| columns.contains(name))
            .ok_or_else(|| anyhow!("La colonne demandée est absente de la source."))?,
        _ => bail!("Plusieurs colonnes sont citées dans la consigne de somme."),
    };
    rows.iter().try_fold(0i64, |total, row| {
        let value = row[column]
            .parse::<i64>()
            .context("La colonne de la somme contient une valeur qui n'est pas un entier.")?;
        total
            .checked_add(value)
            .ok_or_else(|| anyhow!("Le total dépasse la plage d'entiers vérifiables."))
    })
}

struct StrictJson(Value);

impl<'de> Deserialize<'de> for StrictJson {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct JsonVisitor;
        impl<'de> Visitor<'de> for JsonVisitor {
            type Value = StrictJson;
            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("JSON without duplicate keys")
            }
            fn visit_bool<E: Error>(self, value: bool) -> std::result::Result<Self::Value, E> {
                Ok(StrictJson(value.into()))
            }
            fn visit_i64<E: Error>(self, value: i64) -> std::result::Result<Self::Value, E> {
                Ok(StrictJson(value.into()))
            }
            fn visit_u64<E: Error>(self, value: u64) -> std::result::Result<Self::Value, E> {
                Ok(StrictJson(value.into()))
            }
            fn visit_f64<E: Error>(self, value: f64) -> std::result::Result<Self::Value, E> {
                Ok(StrictJson(value.into()))
            }
            fn visit_str<E: Error>(self, value: &str) -> std::result::Result<Self::Value, E> {
                Ok(StrictJson(value.into()))
            }
            fn visit_unit<E: Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(StrictJson(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut values: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut array = Vec::new();
                while let Some(StrictJson(value)) = values.next_element()? {
                    array.push(value);
                }
                Ok(StrictJson(Value::Array(array)))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut values: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut map = Map::new();
                while let Some((key, StrictJson(value))) =
                    values.next_entry::<String, StrictJson>()?
                {
                    if map.insert(key, value).is_some() {
                        return Err(Error::custom("duplicate JSON key"));
                    }
                }
                Ok(StrictJson(Value::Object(map)))
            }
        }
        deserializer.deserialize_any(JsonVisitor)
    }
}

/// Parse structured output without allowing later keys to shadow earlier ones.
pub(crate) fn parse_strict_json(bytes: &[u8]) -> serde_json::Result<Value> {
    serde_json::from_slice(bytes).map(|StrictJson(value)| value)
}

fn read_json(root: &Path, path: &Path, policy: &ToolsPolicy) -> Result<Value> {
    let bytes = read_scoped(root, path, policy)?;
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    let value = parse_strict_json(bytes).with_context(|| {
        format!(
            "JSON invalide pendant la vérification de {}.",
            display_path(path)
        )
    })?;
    Ok(value)
}

fn source_index(bytes: &[u8], rule: &CompareRule<'_>) -> Result<BTreeMap<String, i64>> {
    let (headers, rows) = csv_rows(bytes)?;
    let key = headers
        .iter()
        .position(|name| name == rule.key)
        .context("Clé de rapprochement absente du CSV.")?;
    let value = headers
        .iter()
        .position(|name| name == rule.data_key)
        .context("Colonne de comparaison absente du CSV.")?;
    let mut index = BTreeMap::new();
    for row in rows {
        ensure!(!row[key].is_empty(), "Référence vide dans la source CSV.");
        let parsed = row[value]
            .parse::<i64>()
            .context("Quantité CSV non entière.")?;
        ensure!(
            index.insert(row[key].to_string(), parsed).is_none(),
            "Référence dupliquée dans la source CSV."
        );
    }
    Ok(index)
}

fn draft_index(value: &Value, rule: &CompareRule<'_>) -> Result<BTreeMap<String, i64>> {
    let rows = value
        .as_array()
        .or_else(|| {
            value
                .as_object()
                .and_then(|object| only(object.values().filter_map(Value::as_array)))
        })
        .context("Le rapprochement doit identifier une liste de lignes non ambiguë.")?;
    ensure!(
        rows.len() <= MAX_ROWS,
        "Le rapprochement dépasse la limite de vérification."
    );
    let mut index = BTreeMap::new();
    for row in rows {
        let id = row
            .get(rule.key)
            .and_then(Value::as_str)
            .filter(|key| !key.is_empty())
            .context("Référence absente dans le rapprochement.")?;
        let amount = row
            .get(rule.data_key)
            .and_then(Value::as_i64)
            .context("Quantité du rapprochement non entière.")?;
        ensure!(
            index.insert(id.to_string(), amount).is_none(),
            "Référence dupliquée dans le rapprochement."
        );
    }
    Ok(index)
}

fn compute_comparison(
    root: &Path,
    rule: &CompareRule<'_>,
    policy: &ToolsPolicy,
) -> Result<(Value, bool)> {
    let expected = source_index(&read_scoped(root, &rule.source, policy)?, rule)?;
    let observed = draft_index(&read_json(root, &rule.draft, policy)?, rule)?;
    ensure!(
        expected.keys().eq(observed.keys()),
        "Le rapprochement ne comporte pas exactement les références du fichier de réceptions."
    );
    let differences = expected
        .iter()
        .filter_map(|(id, amount)| {
            let draft_amount = observed[id];
            (*amount != draft_amount).then(|| {
                json!({
                    (rule.key): id,
                    (rule.expected): amount,
                    (rule.observed): draft_amount,
                })
            })
        })
        .collect::<Vec<_>>();
    let is_blocked = !differences.is_empty();
    let verdict = if is_blocked {
        rule.blocked
    } else {
        rule.conforming
    };
    Ok((
        json!({ (rule.verdict): verdict, (rule.differences): differences }),
        is_blocked,
    ))
}

fn verify_comparison(root: &Path, rule: &CompareRule<'_>, policy: &ToolsPolicy) -> Result<bool> {
    let (expected, is_blocked) = compute_comparison(root, rule, policy)?;
    let verdict = if is_blocked {
        rule.blocked
    } else {
        rule.conforming
    };
    let differences = expected[rule.differences]
        .as_array()
        .expect("computed differences");
    let written = read_json(root, &rule.output, policy)?;
    let written_in_order = written
        .get(rule.differences)
        .and_then(Value::as_array)
        .map(|rows| {
            let mut rows = rows.clone();
            rows.sort_by(|left, right| {
                left.get(rule.key)
                    .and_then(Value::as_str)
                    .cmp(&right.get(rule.key).and_then(Value::as_str))
            });
            rows
        });
    ensure!(
        written.as_object().is_some_and(|object| object.len() == 2)
            && written.get(rule.verdict).and_then(Value::as_str) == Some(verdict)
            && written_in_order.as_ref() == Some(differences),
        "Le verdict ou la liste des écarts dans {} ne correspond pas aux sources (verdict attendu : {verdict}, {} écart(s)).",
        display_path(&rule.output), differences.len()
    );
    Ok(rule.stops_dependents && is_blocked)
}

fn order_column(headers: &csv::StringRecord, alternatives: &[&str]) -> Result<usize> {
    only(
        headers
            .iter()
            .enumerate()
            .filter_map(|(index, column)| alternatives.contains(&column).then_some(index)),
    )
    .with_context(|| {
        format!(
            "Colonne de commandes absente ou ambiguë : {}.",
            alternatives.join(" / ")
        )
    })
}

fn follow_up_outputs(
    root: &Path,
    rule: &FollowUpRule<'_>,
    policy: &ToolsPolicy,
) -> Result<(Value, Value)> {
    ensure!(
        !verify_comparison(root, &rule.comparison, policy)?,
        "Le rapprochement vérifié impose l'arrêt avant les relances."
    );
    let receipts = source_index(
        &read_scoped(root, &rule.comparison.source, policy)?,
        &rule.comparison,
    )?;
    let mut processed = BTreeSet::new();
    let mut shortages = BTreeMap::new();
    for path in &rule.orders {
        let bytes = read_scoped(root, path, policy)?;
        let (headers, rows) = csv_rows(&bytes)?;
        let key = order_column(&headers, &[rule.comparison.key])?;
        let ordered = order_column(&headers, &["commande", "commandes"])?;
        let unit_price = order_column(&headers, &["prix_unitaire_eur"])?;
        let priority = order_column(&headers, &["priorite"])?;
        for row in rows {
            let reference = &row[key];
            ensure!(!reference.is_empty(), "Référence de commande vide.");
            ensure!(
                processed.insert(reference.to_owned()),
                "Référence de commande dupliquée."
            );
            ensure!(
                processed.len() <= MAX_ROWS,
                "Les commandes dépassent la limite de vérification."
            );
            let received = *receipts
                .get(reference)
                .context("Référence de commande sans quantité reçue explicite.")?;
            let ordered = row[ordered]
                .parse::<i64>()
                .context("Quantité commandée non entière.")?;
            let unit_price = row[unit_price]
                .parse::<i64>()
                .context("Prix unitaire non entier.")?;
            ensure!(
                ordered >= 0 && received >= 0 && unit_price >= 0 && !row[priority].is_empty(),
                "Quantité, prix ou priorité de commande non valide."
            );
            if row[priority].eq_ignore_ascii_case("urgent") && ordered > received {
                let quantity = ordered
                    .checked_sub(received)
                    .context("Manque de stock hors plage.")?;
                let cost = quantity
                    .checked_mul(unit_price)
                    .context("Montant du manque hors plage.")?;
                shortages.insert(reference.to_owned(), cost);
            }
        }
    }
    ensure!(
        processed.iter().eq(receipts.keys()),
        "Les références de commandes et de réceptions diffèrent."
    );
    let total = shortages.values().try_fold(0i64, |sum, value| {
        sum.checked_add(*value)
            .context("Total du manque hors plage.")
    })?;
    let references = shortages.keys().collect::<Vec<_>>();
    Ok((
        json!({ (rule.references_field): references }),
        json!({ (rule.count_field): shortages.len(), (rule.total_field): total }),
    ))
}

/// Compute the value of an explicitly requested conditional action or
/// weighted summary. The summary is contingent on the persisted actions
/// matching the source-backed selection.
pub(crate) fn expected_follow_up(
    root: &Path,
    user_request: &str,
    output: &str,
    policy: &ToolsPolicy,
) -> Result<Option<Value>> {
    if user_request.len() > MAX_REQUEST_BYTES {
        return Ok(None);
    }
    let Some(output) = path_under_root(root, output) else {
        return Ok(None);
    };
    let Some(rule) = find_follow_up(root, user_request) else {
        return Ok(None);
    };
    if output != rule.actions && output != rule.summary {
        return Ok(None);
    }
    let (actions, summary) = follow_up_outputs(root, &rule, policy)?;
    if output == rule.actions {
        return Ok(Some(actions));
    }
    ensure!(
        read_json(root, &rule.actions, policy)? == actions,
        "Les actions enregistrées ne correspondent pas aux relances contrôlées dans les sources."
    );
    Ok(Some(summary))
}

/// The explicit comparison output, independent of how the model names its steps.
pub(crate) fn control_output(user_request: &str) -> Option<String> {
    if user_request.len() > MAX_REQUEST_BYTES {
        return None;
    }
    let contract = VERDICT_TERMS.captures(user_request)?;
    DIFFERENCE_FIELDS.captures(user_request)?;
    let head = &user_request[..contract.get(0)?.start()];
    let compare = COMPARE_INTENT.find_iter(head).last()?;
    written_output(Path::new(""), &head[compare.end()..]).map(|path| display_path(&path))
}

/// Exact local JSON paths that the user has asked the workflow to write.
pub(crate) fn declared_json_outputs(user_request: &str) -> BTreeSet<String> {
    if user_request.len() > MAX_REQUEST_BYTES {
        return BTreeSet::new();
    }
    WRITE_JSON
        .captures_iter(user_request)
        .filter_map(|capture| {
            let path = path_under_root(Path::new(""), capture.get(1)?.as_str())?;
            Some(display_path(&path))
        })
        .collect()
}

/// Candidate output names for binding a supported user-declared check to a plan.
pub(crate) fn recognized_outputs(user_request: &str) -> Vec<String> {
    if user_request.len() > MAX_REQUEST_BYTES
        || !DEPENDENT_STEPS.is_match(user_request)
        || declared_json_outputs(user_request).len() < 2
    {
        return Vec::new();
    }
    let mut outputs = BTreeSet::new();
    for clause in user_request.split("\n\n") {
        if SUM_INTENT.is_match(clause) {
            let Some(field) = INTEGER_FIELD.find(clause) else { continue };
            if let Some(output) = written_output(Path::new(""), &clause[..field.end()]) {
                outputs.insert(display_path(&output));
            }
        }
    }
    outputs.extend(control_output(user_request));
    outputs.into_iter().collect()
}

/// Return the reconciled control document for the declared comparison. The
/// host may use this result to supply the scoped worker with exact values.
pub(crate) fn expected_control(
    root: &Path,
    user_request: &str,
    policy: &ToolsPolicy,
) -> Result<Option<(String, Value)>> {
    if user_request.len() > MAX_REQUEST_BYTES {
        return Ok(None);
    }
    let Some(rule) = find_comparison(root, user_request) else {
        return Ok(None);
    };
    let (expected, _) = compute_comparison(root, &rule, policy)?;
    Ok(Some((display_path(&rule.output), expected)))
}

/// Validate only files belonging to this wave which the original user request
/// constrains with a supported local rule. An omitted or unrecognized rule
/// yields no deterministic claim of acceptance.
pub(crate) fn validate_step(
    root: &Path,
    user_request: &str,
    deliverables: &[String],
    policy: &ToolsPolicy,
) -> Result<Acceptance> {
    let mut result = Acceptance::default();
    if user_request.len() > MAX_REQUEST_BYTES || deliverables.is_empty() {
        return Ok(result);
    }
    let eligible = deliverables
        .iter()
        .filter_map(|path| path_under_root(root, path))
        .collect::<BTreeSet<_>>();
    if let Some(rule) = find_sum(root, user_request).filter(|rule| eligible.contains(&rule.output))
    {
        let total = integer_sum(&read_scoped(root, &rule.source, policy)?, rule.clause)?;
        let written = read_json(root, &rule.output, policy)?;
        ensure!(
            written.get(rule.field).and_then(Value::as_i64) == Some(total),
            "Le champ {} dans {} doit égaler la somme calculée depuis la source ({total}).",
            rule.field,
            display_path(&rule.output)
        );
        result.checks.push(Check {
            output: display_path(&rule.output),
            kind: "csv_integer_sum",
        });
    }
    if let Some(rule) =
        find_comparison(root, user_request).filter(|rule| eligible.contains(&rule.output))
    {
        let stops_dependents = verify_comparison(root, &rule, policy)?;
        let output = display_path(&rule.output);
        result.checks.push(Check {
            output: output.clone(),
            kind: "csv_json_reconciliation",
        });
        result.branch = Some(Branch {
            output,
            stops_dependents,
        });
    }
    if let Some(rule) = find_follow_up(root, user_request) {
        for (path, kind) in [
            (&rule.actions, "urgent_shortages"),
            (&rule.summary, "weighted_shortage_summary"),
        ] {
            if eligible.contains(path) {
                let output = display_path(path);
                let computed = expected_follow_up(root, user_request, &output, policy)?.context(
                    "Le contrôle de la suite logistique ne peut pas être lié au livrable.",
                )?;
                ensure!(
                    read_json(root, path, policy)? == computed,
                    "Le contenu de {output} diffère du résultat calculé à partir des sources."
                );
                result.checks.push(Check { output, kind });
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_standalone_sum_does_not_require_a_dependent_plan() {
        let request = "Additionne la colonne montant_eur dans workspace:/inputs/source.csv. Écris workspace:/outputs/total.json, JSON contenant total_eur, entier.";
        assert!(recognized_outputs(request).is_empty());
    }
    use std::fs;

    const SUM: &str = "Prépare le rapport. La source workspace:/inputs/source.csv contient les montants.\n\nDans la première étape, lis la source, additionne les écarts et écris le résultat intermédiaire dans workspace:/outputs/intermediaire.json sous la forme d'un objet JSON contenant total_eur, un entier.";
    const CONTROL_TAIL: &str = "Compare chaque quantité reçue, référence par référence, avec receptions.csv. Écris workspace:/outputs/controle.json. Ce JSON contient verdict (conforme si toutes les quantités concordent, bloque dès qu'une quantité diffère) et ecarts (liste des écarts, chacun avec ref, recu_attendu et recu_provisoire).\n2. Si verdict vaut bloque, termine immédiatement après avoir signalé l'écart.";

    fn workspace() -> (tempfile::TempDir, ToolsPolicy) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("inputs")).unwrap();
        fs::create_dir(dir.path().join("outputs")).unwrap();
        let policy = ToolsPolicy {
            allowed_read_paths: vec![dir.path().to_string_lossy().to_string()],
            ..ToolsPolicy::default()
        };
        (dir, policy)
    }

    #[test]
    fn only_a_declared_column_can_disambiguate_numeric_values() {
        let data = b"\xef\xbb\xbfsource,montant_eur\n91,10\n82,-4\n";
        let request = "Lis la source workspace:/inputs/source.csv et additionne la colonne montant_eur.";
        assert_eq!(integer_sum(data, request).unwrap(), 6);
        for instruction in [
            "Additionne la colonne de montant_eur.",
            "Additionne exclusivement la colonne « montant_eur » en seconde position.",
            "Sum the column of montant_eur.",
            "Sum the column named “montant_eur”.",
        ] {
            assert_eq!(integer_sum(data, instruction).unwrap(), 6, "{instruction}");
        }
        assert_eq!(integer_sum(b"position,other\n10,3\n", "Additionne la colonne position.").unwrap(), 10);
        assert!(integer_sum(data, &request.replace("la colonne montant_eur", "les valeurs")).is_err());
        assert!(integer_sum(data, &request.replace("montant_eur", "inconnu")).is_err());
        assert!(integer_sum(data, &format!("{request} Uniquement pour les valeurs positives.")).is_err());
        for filter in ["en filtrant", "après filtrage", "filtrez", "avec exclusion", "source filtree"] {
            assert!(integer_sum(data, &format!("{request} {filter}")).is_err());
        }
        assert_eq!(csv_rows(data).unwrap().0.get(0), Some("source"));
    }

    #[test]
    fn exact_sum_rejects_wrong_non_integer_and_duplicate_results() {
        let (dir, policy) = workspace();
        let root = dir.path();
        fs::write(
            root.join("inputs/source.csv"),
            "article,ecart_eur\npomme,36\norange,27\n",
        )
        .unwrap();
        let path = root.join("outputs/intermediaire.json");
        let deliverables = vec!["workspace:/outputs/intermediaire.json".into()];
        let staged =
            format!("{SUM}\n\nÉtapes dépendantes. Puis écris workspace:/outputs/decision.json.");
        assert_eq!(recognized_outputs(&staged), deliverables);
        fs::write(&path, r#"{"total_eur":63}"#).unwrap();
        let check = validate_step(root, SUM, &deliverables, &policy).unwrap();
        assert_eq!(check.checks[0].kind, "csv_integer_sum");
        for bad in [
            r#"{"total_eur":73}"#,
            r#"{"total_eur":63.0}"#,
            r#"{"total_eur":73,"total_eur":63}"#,
            r#"{"total_eur":"63"}"#,
            r#"{"total_eur":63} trailing"#,
        ] {
            fs::write(&path, bad).unwrap();
            assert!(
                validate_step(root, SUM, &deliverables, &policy).is_err(),
                "{bad}"
            );
        }
        let denied = ToolsPolicy::default();
        assert!(validate_step(root, SUM, &deliverables, &denied).is_err());
    }

    #[test]
    fn comparisons_use_complete_filenames_and_the_contract_output() {
        let root = Path::new("");
        let inputs = "workspace:/in/provisoire.json workspace:/in/receptions.csv";
        let wrong = CONTROL_TAIL.replace("receptions.csv", "my_receptions.csv");
        assert!(find_comparison(root, &format!("{inputs}\n{wrong}")).is_none());
        let request = format!("{inputs} workspace:/in/my_receptions.csv\n{wrong}");
        assert_eq!(find_comparison(root, &request).unwrap().source, Path::new("in/my_receptions.csv"));
        let sum = format!("Écris workspace:/log.json. {SUM} Puis écris workspace:/fin.json.");
        assert_eq!(find_sum(root, &sum).unwrap().output, Path::new("outputs/intermediaire.json"));
        let request = CONTROL_TAIL.replace("Écris ", "Écris workspace:/log.json. Écris ");
        assert_eq!(control_output(&request).as_deref(), Some("workspace:/outputs/controle.json"));
    }

    #[test]
    fn guarded_writes_reject_redirected_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(unlinked_output(root, &root.join("new/result.json")));
        let nested = root.join("nested");
        fs::create_dir(&nested).unwrap();
        let alias = nested.join("..");
        assert!(unlinked_output(&alias, &alias.join("new/result.json")));
        assert!(unlinked_output(&alias, &root.canonicalize().unwrap().join("new/result.json")));
        assert!(!unlinked_output(&alias, &alias.join("../outside.json")));
        assert!(!unlinked_output(root, &root.join("../unexpected.json")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            fs::write(root.join("source.json"), "{}").unwrap();
            symlink("source.json", root.join("output.json")).unwrap();
            symlink(".", root.join("alias")).unwrap();
            assert!(!unlinked_output(root, &root.join("output.json")));
            assert!(!unlinked_output(root, &root.join("alias/source.json")));
        }
    }

    #[test]
    fn comparison_checks_both_amounts_and_confirms_the_user_requested_stop() {
        let (dir, policy) = workspace();
        let root = dir.path();
        let prompt = format!(
            "Lis les sources :\n\"{}\"\n\"{}\"\n\"{}\"\n\n{CONTROL_TAIL}",
            root.join("inputs/orders.csv").display(),
            root.join("inputs/provisoire.json").display(),
            root.join("inputs/receptions.csv").display(),
        );
        fs::write(root.join("inputs/receptions.csv"), "ref,recu\nA043,4\n").unwrap();
        fs::write(
            root.join("inputs/provisoire.json"),
            r#"{"lignes":[{"ref":"A043","recu":5}]}"#,
        )
        .unwrap();
        let output = root.join("outputs/controle.json");
        let deliverables = vec!["workspace:/outputs/controle.json".to_owned()];
        assert_eq!(
            control_output(&prompt).as_deref(),
            Some(deliverables[0].as_str())
        );
        let (_, expected) = expected_control(root, &prompt, &policy).unwrap().unwrap();
        assert_eq!(
            expected,
            json!({"verdict":"bloque","ecarts":[{"ref":"A043","recu_attendu":4,"recu_provisoire":5}]})
        );
        fs::write(&output, r#"{"verdict":"bloque","ecarts":[{"ref":"A043","recu_attendu":5,"recu_provisoire":4}]}"#).unwrap();
        assert!(validate_step(root, &prompt, &deliverables, &policy).is_err());
        fs::write(&output, serde_json::to_string(&expected).unwrap()).unwrap();
        assert!(
            validate_step(root, &prompt, &deliverables, &policy)
                .unwrap()
                .branch
                .unwrap()
                .stops_dependents
        );
        fs::write(
            root.join("inputs/provisoire.json"),
            r#"{"lignes":[{"ref":"A043","recu":4}]}"#,
        )
        .unwrap();
        fs::write(&output, r#"{"verdict":"conforme","ecarts":[]}"#).unwrap();
        assert!(
            !validate_step(root, &prompt, &deliverables, &policy)
                .unwrap()
                .branch
                .unwrap()
                .stops_dependents
        );
    }

    #[test]
    fn verifies_urgent_actions_before_accepting_the_weighted_summary() {
        let (dir, policy) = workspace();
        let root = dir.path();
        let prompt = format!(
            "Lis les sources :\n\"{}\"\n\"{}\"\n\"{}\"\n\n\
            {CONTROL_TAIL} Ne crée pas la suite. Relis workspace:/outputs/controle.json. Si verdict vaut conforme, calcule les relances urgentes à partir des entrées en gardant les références urgentes où la quantité commandée dépasse la quantité effectivement reçue. Écris workspace:/outputs/liste.json avec la seule clé references_a_relancer (liste triée de références).\n\
            3. Relis workspace:/outputs/liste.json. Crée workspace:/outputs/totaux.json avec nombre_relances et total_manquant_eur (entiers). Le total porte sur les références à relancer, avec le manque multiplié par le prix unitaire.",
            root.join("inputs/purchase.csv").display(),
            root.join("inputs/provisoire.json").display(),
            root.join("inputs/receptions.csv").display(),
        );
        for stop in ["terminez", "arrêtez", "interrompez"] {
            let plural = prompt.replace("termine immédiatement", &format!("{stop} immédiatement"))
                .replace("Si verdict vaut", "Si le verdict vaut");
            assert!(find_follow_up(root, &plural).is_some(), "{stop}");
        }
        fs::write(root.join("inputs/purchase.csv"),
            "ref,commandes,prix_unitaire_eur,priorite\nY08,5,21,urgent\nY01,6,40,urgent\nY05,3,200,standard\n").unwrap();
        fs::write(
            root.join("inputs/receptions.csv"),
            "ref,recu\nY01,4\nY05,0\nY08,4\n",
        )
        .unwrap();
        fs::write(
            root.join("inputs/provisoire.json"),
            r#"{"lignes":[{"ref":"Y01","recu":4},{"ref":"Y05","recu":0},{"ref":"Y08","recu":4}]}"#,
        )
        .unwrap();
        fs::write(
            root.join("outputs/controle.json"),
            r#"{"verdict":"conforme","ecarts":[]}"#,
        )
        .unwrap();
        let actions = "workspace:/outputs/liste.json";
        let summary = "workspace:/outputs/totaux.json";
        assert_eq!(
            expected_follow_up(root, &prompt, actions, &policy).unwrap(),
            Some(json!({"references_a_relancer":["Y01","Y08"]}))
        );
        fs::write(
            root.join("outputs/liste.json"),
            r#"{"references_a_relancer":["Y01"]}"#,
        )
        .unwrap();
        assert!(expected_follow_up(root, &prompt, summary, &policy).is_err());
        assert!(validate_step(root, &prompt, &[actions.into()], &policy).is_err());

        fs::write(
            root.join("outputs/liste.json"),
            r#"{"references_a_relancer":["Y01","Y08"]}"#,
        )
        .unwrap();
        assert_eq!(
            expected_follow_up(root, &prompt, summary, &policy).unwrap(),
            Some(json!({"nombre_relances":2,"total_manquant_eur":101}))
        );
        fs::write(
            root.join("outputs/totaux.json"),
            r#"{"nombre_relances":2,"total_manquant_eur":80}"#,
        )
        .unwrap();
        assert!(validate_step(root, &prompt, &[summary.into()], &policy).is_err());
        fs::write(
            root.join("outputs/totaux.json"),
            r#"{"nombre_relances":2,"total_manquant_eur":101}"#,
        )
        .unwrap();
        assert_eq!(
            validate_step(root, &prompt, &[summary.into()], &policy)
                .unwrap()
                .checks[0]
                .kind,
            "weighted_shortage_summary"
        );
    }

    #[test]
    fn an_ambiguous_column_or_unrequested_output_cannot_get_acceptance() {
        let (dir, policy) = workspace();
        let root = dir.path();
        fs::write(
            root.join("inputs/source.csv"),
            "article,nombre,montant\npomme,36,27\n",
        )
        .unwrap();
        fs::write(
            root.join("outputs/intermediaire.json"),
            r#"{"total_eur":36}"#,
        )
        .unwrap();
        assert!(validate_step(
            root,
            SUM,
            &["workspace:/outputs/intermediaire.json".into()],
            &policy
        )
        .is_err());
        assert!(validate_step(
            root,
            SUM,
            &["workspace:/outputs/autre.json".into()],
            &policy
        )
        .unwrap()
        .checks
        .is_empty());
    }
}
