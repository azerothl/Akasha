//! Single-series transforms. Parse every row, including discarded rows,
//! and reject incomplete tables or ambiguous policies.
use super::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

pub(super) fn solve(text: &str) -> Option<String> {
    if text.contains("json") {
        if text.contains("médiane") && text.contains("alerte") {
            return readings(text);
        }
        if text.contains('%') && text.contains("conforme") {
            return defects(text);
        }
        if text.contains("vote") && text.contains("dernier") {
            return latest_votes(text);
        }
    } else if text.contains("stock") && text.contains("identifiant") {
        return ledger(text);
    } else if text.contains("série") && (text.contains("vides") || text.contains("libres")) {
        return capacity(text);
    } else if text.contains("prêt") && text.contains("réparation") {
        return available(text);
    }
    None
}

fn fields(text: &str, values: &[(&[&str], Value)]) -> Option<String> {
    if text.matches("json").count() != 1 {
        return None;
    }
    let (_, style) = text.split_once("json")?;
    let names = re!(r#"[«"] *([a-z_]+) *[»"]"#)
        .captures_iter(style)
        .map(|m| m.get(1).map(|name| name.as_str()))
        .collect::<Option<Vec<_>>>()?;
    let mut result = BTreeMap::new();
    if names.len() != values.len() || style.contains("autres champs") {
        return None;
    }
    for key in names {
        let (_, v) = values.iter().find(|(aliases, _)| aliases.contains(&key))?;
        if result.insert(key, v).is_some() {
            return None;
        }
    }
    if !values
        .iter()
        .all(|(aliases, _)| aliases.iter().any(|key| result.contains_key(key)))
    {
        return None;
    }
    serde_json::to_string(&result).ok()
}

// Aggregate signed inventory entries for unique transaction IDs. The policy
// for duplicates must be explicit, including a repeated but cancelled ID.
fn ledger(text: &str) -> Option<String> {
    if text.contains("moins les")
        || text.contains("pourcentage")
        || text.contains("convertis")
        || text.contains(" si ")
        || text.contains("excepté")
    {
        return None;
    }
    if !text.contains("ignor") && !text.contains("écart") {
        return None;
    }
    let first = text.contains("première ligne") || text.contains("première occurrence");
    let last = text.contains("dernière ligne") || text.contains("dernière occurrence");
    if first == last || text.contains("ne compte pas") || text.contains("ne garde pas") {
        return None;
    }
    let (facts, question) = text.split_once('?')?;
    let m = re!(r"(?:départ|stock initial|solde initial|stock de départ) *(?:de |: ?)?(\d+)[.;] (?:[^.\d]*[.:] )?([^.?]+)\. ").captures(facts)?;
    let span = m.get(0)?;
    if facts[..span.start()].bytes().any(|x| x.is_ascii_digit())
        || facts[span.end()..].bytes().any(|x| x.is_ascii_digit())
    {
        return None;
    }
    let mut stock = natural(&m[1])?;
    let row = re!(r"^([a-z0-9_-]+) +([+-]) *(\d+) +(validé|confirmé|annulé|rejeté)e?$");
    let mut records = BTreeMap::new();
    let mut total = 0usize;
    for input in m[2].split(['/', ';']) {
        let entry = row.captures(input.trim())?;
        let amount = natural(&entry[3])? * if &entry[2] == "-" { -1 } else { 1 };
        let value = matches!(&entry[4], "validé" | "confirmé").then_some(amount);
        if last {
            records.insert(entry[1].to_owned(), value);
        } else {
            records.entry(entry[1].to_owned()).or_insert(value);
        }
        total += 1;
    }
    let accepted = records.values().flatten();
    let ignored = total - accepted.clone().count();
    stock += accepted.sum::<i128>();
    let intent = &facts[span.end()..];
    if intent.rfind("stock")? > intent.rfind("ligne")? || !intent.contains("combien") {
        return None;
    }
    Some(format!("{stock}{}{ignored}", separator(question)?))
}

// A pass threshold is a bound on the integer count, not the percentage
// rounded for display. Repaired units remain in the denominator.
fn defects(text: &str) -> Option<String> {
    if text.matches('%').count()!=1 || !text.contains("minimum") || !text.contains("avant") || text.contains("après réparation") ||
        re!(r"\b(?:retir\w*|détruit\w*|rebut\w*|ajouté\w*|supprim\w*|doubl\w*|sauf|partiellement|trié\w*|non répar\w*)\b").is_match(text) {
        return None;
    }
    let (facts, _) = text.split_once("json")?;
    let threshold = re!(r"\b(au plus|maximum de|pas plus de|moins de|strictement moins de) (\d+(?:[,.]\d{1,2})?) *% (?:de |d')?(?:défaut|défectue|non.conform)").captures(facts)?;
    let population = re!(r"\bsur (?:les )?(\d+) [\p{L}-]+ *,? (\d+) (?:(?:sont|étaient|ont été|sont jugés) )?(?:défectue|non.conforme|en défaut)").captures(facts)?;
    let repaired = re!(r"\b(\d+|[a-z]+)(?: (?:de ces|sur ces|sur les) (\d+|[a-z]+))? (?:ont été |sont |a été |est )?(?:réparé|corrigé|remis en état)").captures(facts)?;
    let total = natural(&population[1])?;
    let bad = natural(&population[2])?;
    let fixed = count(&repaired[1])?;
    if let Some(repeated) = repaired.get(2) {
        if count(repeated.as_str())? != bad {
            return None;
        }
    }
    let rate = hundredths(&threshold[2])?;
    let strict = threshold[1].contains("moins de");
    if total == 0 || rate > 10_000 || fixed > bad || bad > total || rate == 0 && strict {
        return None;
    }
    let mut residue = facts.to_owned();
    for cap in [&threshold, &population, &repaired] {
        residue = residue.replacen(&cap[0], "", 1);
    }
    if residue.contains('%') || residue.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    let pending = bad - fixed;
    let limit = (total * rate - i128::from(strict)) / 10_000;
    fields(
        text,
        &[
            (
                &["restant", "restants", "defauts", "defectueux"],
                json!(pending),
            ),
            (
                &["minimum", "a_reparer", "corrections"],
                json!((pending - limit).max(0)),
            ),
            (&["conforme", "valide"], json!(pending <= limit)),
        ],
    )
}

fn readings(text: &str) -> Option<String> {
    if !re!(r"(?:ignore|exclus|écarte|retire) (?:les )?\p{L}+ (?:marqué|noté|signalé)e?s? x\b")
        .is_match(text)
    {
        return None;
    }
    let split =
        re!(r"\b(?:relevés|valeurs|série|mesures)(?: chronologiques)? *:? +(-?\d[\d,x ;.-]*)\. ")
            .captures(text)?;
    let series = &split[1];
    // Commas touching digits on both sides may be French decimal marks.
    // Do not turn a decimal into two observations.
    if re!(r"\d,\d").is_match(series) || (series.contains(',') && series.contains(';')) {
        return None;
    }
    let predicate = re!(concat!(
        r"\b(au moins|plus de|exactement) ([a-z]+|\d+) (?:mesures?|valeurs?|",
        r"relevés?)(?: valides?)? (dépassent?|atteignent?|",
        r"sont supérieures? à)(?: strictement)? (-?\d+)\b"
    ))
    .captures(text)?;
    let n = usize::try_from(count(&predicate[2])?).ok()?;
    let threshold = predicate[4].parse::<i64>().ok()?;
    let inclusive = predicate[3].starts_with("attei");
    let rest = text
        .replacen(&split[0], "", 1)
        .replacen(&predicate[0], "", 1);
    if rest.bytes().any(|b| b.is_ascii_digit())
        || rest.contains("sauf")
        || rest.contains("uniquement si")
    {
        return None;
    }
    let mut values = Vec::new();
    let mut above = 0usize;
    for item in series.split([',', ';']) {
        let token = item.trim();
        let raw = token.strip_suffix('x').unwrap_or(token);
        let value = raw.parse::<i64>().ok()?;
        if value.unsigned_abs() > 1_000_000_000 {
            return None;
        }
        if raw == token {
            values.push(value);
            above += usize::from(value > threshold || inclusive && value == threshold);
        }
    }
    values.sort_unstable();
    let hi = values.len() / 2;
    let lo = values.len().checked_sub(1)? / 2;
    let doubled = values[hi] + values[lo];
    // All half-integers in the bounded range above have exact binary encoding.
    let median = if doubled % 2 == 0 {
        json!(doubled / 2)
    } else {
        json!((doubled as f64) / 2.0)
    };
    let alert = match &predicate[1] {
        "au moins" => above >= n,
        "plus de" => above > n,
        _ => above == n,
    };
    fields(
        text,
        &[
            (&["mediane", "median"], median),
            (&["alerte", "alert"], json!(alert)),
        ],
    )
}

fn latest_votes(text: &str) -> Option<String> {
    if !(text.contains("dernier enregistrement") || text.contains("dernier vote"))
        || !text.contains("- annule")
        || text.contains("récent au plus ancien")
        || !text.contains("choix unique")
    {
        return None;
    }
    let rows = re!(r"(?:^| )((?:\d+:[a-z-] +)*\d+:[a-z-])\. ").captures(text)?;
    if text
        .replacen(&rows[0], "", 1)
        .bytes()
        .any(|b| b.is_ascii_digit())
    {
        return None;
    }
    let keys = re!(r"clés? ([a-z](?:(?:, | et )[a-z])+)\b").captures(text)?;
    let mut votes = BTreeMap::new();
    for key in keys[1].replace(" et ", ", ").split(", ") {
        if votes.insert(key.to_ascii_uppercase(), 0usize).is_some() {
            return None;
        }
    }
    let mut seen = HashSet::new();
    for input in rows[1].split_whitespace().rev() {
        let (id, name) = input.split_once(':')?;
        let fresh = seen.insert(id);
        if name != "-" {
            let count = votes.get_mut(&name.to_ascii_uppercase())?;
            *count += usize::from(fresh);
        }
    }
    serde_json::to_string(&votes).ok()
}
// Equal-capacity bins, indivisible batches and no rebalancing. A partial batch
// cannot occupy free space carried across a bin boundary.
fn capacity(text: &str) -> Option<String> {
    if !re!(r"(?:même (?:rayon|étagère|bac|rang|zone|casier)|sans (?:scinder|séparer|fractionner)|indivisibles?)").is_match(text)
        || !re!(r"(?:aucun|sans (?:déplacer|réorganiser)|immobiles?)").is_match(text) {
        return None;
    }
    let (facts, style) = text.split_once('?')?;
    let shelf = re!(concat!(
        r"\b([a-z]+|\d+) (rayons|étagères|bacs|rangs|zones|",
        r"casiers)(?: indépendant\w*)?\. chaque (\p{L}+) (?:accueille|contient|peut contenir|",
        r"accepte) (\d+) (\p{L}+)\."
    ))
    .captures(facts)?;
    let bins = count(&shelf[1])?;
    if shelf[2].trim_end_matches('s') != &shelf[3] {
        return None;
    }
    let slots = natural(&shelf[4])?;
    let current =
        re!(r"(?:respectivement|déjà|occupation) *:? ((?:\d+(?:, | et ))+\d+) (\p{L}+)\.")
            .captures(facts)?;
    let group = re!(r"(?:séries?|lots?|groupes?) de (\d+|[a-z]+) (\p{L}+)").captures(facts)?;
    let batch = count(&group[1])?;
    if batch == 0 || shelf[5] != current[2] || group[2] != shelf[5] {
        return None;
    }
    let mut residual = facts.to_owned();
    for cap in [&shelf, &current, &group] {
        residual = residual.replacen(&cap[0], "", 1);
    }
    if residual.bytes().any(|b| b.is_ascii_digit())
        || !residual.contains("combien")
        || residual.rfind("série")? > residual.rfind("case").or_else(|| residual.rfind("place"))?
    {
        return None;
    }
    let mut groups = 0;
    let mut empty = 0;
    let mut seen = 0;
    for raw in current[1].replace(" et ", ", ").split(", ") {
        let used = natural(raw)?;
        if used > slots {
            return None;
        }
        groups += (slots - used) / batch;
        empty += (slots - used) % batch;
        seen += 1;
    }
    (seen == bins).then_some(())?;
    Some(format!("{groups}{}{empty}", separator(style)?))
}

// Keep states disjoint through each transfer. References to an earlier
// subgroup ("de ces ...") must agree with the size of that subgroup.
fn available(text: &str) -> Option<String> {
    let (facts, style) = text.split_once('?')?;
    if !style.contains("entier") && !style.contains("chiffres") {
        return None;
    }
    let (opening, rest) = facts.split_once(". ")?;
    let start = re!(concat!(
        r"^(?:le registre indique|le parc compte|nous avons|stock de|inventaire de|",
        r"on compte) (\d+) [\p{L}-]+(?: physiques?)?,? dont (\d+) (?:en prêt|",
        r"prêtée?s?) et (\d+) en réparation(?:,? (?:groupes disjoints|sans chevauchement|",
        r"sans recouvrement))?$"
    ))
    .captures(opening)?;
    let total = natural(&start[1])?;
    let mut lent = natural(&start[2])?;
    let mut repair = natural(&start[3])?;
    let initial = repair;
    let mut free = total - lent - repair;
    if free < 0 {
        return None;
    }
    let (moves, question) = rest.rsplit_once(". ")?;
    if !re!(r"^combien (?:peut-on (?:encore )?prêter|restent disponibles|sont disponibles|en reste-t-il) *$").is_match(question) {
        return None;
    }
    let mut returned = None;
    let mut repaired_from_initial = 0;
    let movement = re!(concat!(
        r"^(?:il faut |on |nous devons )?(bloquer|réserver|mettre de côté|réserve|bloque) (\d+|",
        r"[a-z]+) [\p{L}-]+(?: utilisables?|disponibles?)?(?: pour (?:la |le |une? )?[\p{L}-]+)?$"
    ));
    let change = re!(concat!(
        r"^(\d+|[a-z]+)(?: (?:de ces|des|sur les) (\d+|",
        r"[a-z]+)(?: déjà en réparation)?)? (reviennent de prêt|sont rendus|sont rendues|",
        r"partent (?:immédiatement )?en réparation|redeviennent utilisables|sont réparés|",
        r"sont réparées|sont prêtés|sont prêtées)$"
    ));
    for entry in re!(r"[,.;] (?:et |puis )?| (?:et|puis) ").split(moves) {
        if let Some(reserve) = movement.captures(entry) {
            free -= count(&reserve[2])?;
        } else {
            let item = change.captures(entry)?;
            let n = count(&item[1])?;
            let group = if let Some(v) = item.get(2) {
                Some(count(v.as_str())?)
            } else {
                None
            };
            if group.is_some_and(|v| n > v) {
                return None;
            }
            match &item[3] {
                "reviennent de prêt" | "sont rendus" | "sont rendues" if group.is_none() => {
                    lent -= n;
                    free += n;
                    returned = Some(n);
                }
                op if op.starts_with("partent") => {
                    if group.is_some() && group != returned {
                        return None;
                    }
                    free -= n;
                    repair += n;
                    returned = None;
                }
                "redeviennent utilisables" | "sont réparés" | "sont réparées" => {
                    if group.is_some() {
                        repaired_from_initial += n;
                        if group != Some(initial) || repaired_from_initial > initial {
                            return None;
                        }
                    }
                    free += n;
                    repair -= n;
                }
                "sont prêtés" | "sont prêtées" if group.is_none() => {
                    lent += n;
                    free -= n;
                }
                _ => return None,
            }
        }
        if free < 0 || lent < 0 || repair < 0 {
            return None;
        }
    }
    Some(free.to_string())
}
