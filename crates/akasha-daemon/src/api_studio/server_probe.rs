//! Independent, disposable browser checks for the one-file HTTP bootstrap.
use serde_json::{json, Value};
use std::{fs, path::Path};
const SCRIPT: &str = include_str!("server_probe.cjs");

pub(crate) async fn run(root: &Path, source: &str, brief: &str) -> Result<Value, String> {
    let _permit = super::studio_ops_semaphore()
        .acquire()
        .await
        .map_err(|e| e.to_string())?;
    let metadata: Value = serde_json::from_slice(
        &fs::read(root.join(".akasha-studio.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let container = match metadata.get("containerized") {
        None => false,
        Some(v) => v.as_bool().ok_or("Mode conteneur invalide")?,
    };
    let pkg: Value =
        serde_json::from_slice(&fs::read(root.join("package.json")).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    if source.len() > 24000
        || pkg["scripts"]["build"] != "node --check server.mjs"
        || pkg["scripts"]["test"] != "node --check server.mjs && node smoke.test.mjs"
    {
        return Err("Contrat serveur non reconnu".into());
    }
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let dir = temp.path();
    let s = brief.to_lowercase();
    let range =
        regex::Regex::new(r"(?:de|entre)\s+([0-9]{1,6})\s+(?:à|et)\s+([0-9]{1,6})").unwrap();
    let bounds = range.captures(&s);
    let capacity =
        regex::Regex::new(r"capacité totale de (\d{1,8}) ([\p{L}]{3,30})\s*[.!;]").unwrap();
    let limit = capacity.captures(&s);
    let metric =
        regex::Regex::new(r"afficher (?:aussi )?les ([\p{L}]{3,30}) par [\p{L}]+").unwrap();
    // Only infer a missing derived measure when the original input has a
    // different explicit unit, and the task also requires a price per row.
    let input_unit = regex::Regex::new(r"\d+ ([\p{L}]+) (?:entiers|entières) \(qty\)").unwrap();
    let extra = metric.captures(&s).and_then(|m| {
        let unit = input_unit.captures(&s)?;
        (m[1] != unit[1]
            && ![
                "prix",
                "montants",
                "coûts",
                "tarifs",
                "quantités",
                "noms",
                "données",
                "résultats",
                "commandes",
            ]
            .contains(&&m[1]))
        .then(|| m[1].to_owned())
    });
    let options = json!({
        "strictRange":bounds.as_ref().is_some_and(|b|s[b.get(0).unwrap().end()..].split(['.', '\n']).next().is_some_and(|suffix|suffix.contains("(qty)"))),
        "extra":extra,
        "pricingBrief":s,
        "limit":limit.as_ref().and_then(|v|v[1].parse::<u32>().ok()),
        "explicitRemainingUnit": s.contains("dans son unité") || s.contains("avec son unité"),
        "unit":limit.as_ref().map(|v|v[2].to_owned()),
        "min":bounds.as_ref().and_then(|v|v[1].parse::<u32>().ok()),
        "max":bounds.as_ref().and_then(|v|v[2].parse::<u32>().ok()),
        "lineAmount":regex::Regex::new(r"(?:montant|prix|coût|tarif)(?: final| net| total)? (?:par |de chaque |pour chaque )").unwrap().is_match(&s) && (s.contains("euro")||s.contains('€')),
        "rowDiscount":regex::Regex::new(r"afficher (?:aussi )?la (?:remise|réduction) par [\p{L}]+").unwrap().is_match(&s),
        "discount":s.contains("remise") || s.contains("réduction"),
        "rowPrices":(["montant par ligne","montant de chaque ligne","prix par ligne","prix de chaque ligne"].iter().any(|term|s.contains(*term))) && s.contains("total en euros") && !["taxe","livraison","global","ttc","hors taxe","sur le total","sur l’ensemble","sur l'ensemble","total net","supplément collectif"].iter().any(|term|s.contains(*term)),
        "integer":s.contains("entier")||s.contains("entière")||s.contains("fraction")&& (s.contains("refus")||s.contains("rejet")),
        "blank":s.contains("noms vides")||s.contains("nom vide")||s.contains("nom non vide"),
        "unique":s.contains("noms uniques")||s.contains("nom unique")||s.contains("refuse les doublons"),
        "capacity":(s.contains("refus") || s.contains("interdit")) && (s.contains("dépass") || s.contains("capacité")) && !s.contains("dépassement autorisé"),
        "remaining":(["restant","encore disponibles","encore libres","remaining"].iter().any(|term|s.contains(*term))),
        "fold":s.contains("sans distinction de casse")||s.contains("insensible à la casse")
    });
    fs::create_dir(dir.join("app"))
        .and_then(|_| fs::write(dir.join("app/server.mjs"), source))
        .and_then(|_| fs::write(dir.join("probe.json"), options.to_string()))
        .and_then(|_| fs::write(dir.join("server_probe.cjs"), SCRIPT))
        .and_then(|_| {
            fs::write(
                dir.join("package.json"),
                r#"{"private":true,"scripts":{"test":"node server_probe.cjs"}}"#,
            )
        })
        .map_err(|e| e.to_string())?;
    let args = ["npm".to_owned(), "test".to_owned()];
    let (status, out, err) = super::functional::run_for_ticket(
        dir,
        &args,
        super::studio_project_verify_timeout_sec(root).min(55),
        container,
        None,
    )
    .await?;
    if status != Some(0) {
        return Err(format!(
            "Sonde navigateur indisponible : {}",
            err.chars().take(240).collect::<String>()
        ));
    }
    let line = out
        .lines()
        .find_map(|l| l.strip_prefix("STUDIO_RESULT "))
        .ok_or("Pas de résultat du navigateur")?;
    let v: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
    if v.get("unsupported").is_some() {
        return Err(v["unsupported"].to_string());
    }
    Ok(v)
}

pub(crate) fn regression(before: &Value, after: &Value) -> Option<String> {
    let checks = after["checks"].as_array()?;
    let lost: Vec<_> = before["checks"]
        .as_array()?
        .iter()
        .filter(|v| !checks.contains(v))
        .collect();
    let old = before["errors"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let new = after["errors"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    // A replacement must reduce reproduced failures without inventing another.
    if lost.is_empty()
        && (new.is_empty() || (new.len() < old.len() && new.iter().all(|e| old.contains(e))))
    {
        return None;
    }
    if lost.is_empty() {
        return Some(format!("Correction sans progrès vérifié. Échecs avant {} et après {}. Corriger la cause dans le fichier original. Les scripts HTML ne partagent aucune variable avec Node.",before["errors"],after["errors"]));
    }
    Some(format!(
        "Régression détectée avant écriture. Contrôles perdus : {}. Erreurs : {}",
        json!(lost),
        after["errors"]
    ))
}
#[test]
fn rejects_partial_regression() {
    let broken = json!({"checks":["add"],"errors":["undefined"]});
    let changed = json!({"checks":["add"],"errors":["other"]});
    let partial = json!({"checks":["add"],"errors":["undefined","duplicate"]});
    assert!(regression(&broken, &broken).is_some());
    assert!(regression(&broken, &changed).is_some());
    assert!(regression(&partial, &broken).is_none());
    let a = json!({"checks":["add","delete"]});
    let b = json!({"checks":["add","integer"]});
    assert!(regression(&a, &b).unwrap().contains("delete"));
    assert!(regression(&a, &a).is_none());
    assert!(regression(
        &json!({"checks":[],"errors":[]}),
        &json!({"checks":[],"errors":["client exception"]})
    )
    .is_some());
}

pub(crate) async fn compare(
    root: &Path,
    version: &str,
    call: &str,
    brief: &str,
) -> Result<Option<String>, String> {
    use sha2::{Digest, Sha256};
    let path = root.join("server.mjs");
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 24000)
    {
        return Err("Source non vérifiable".into());
    }
    let old = fs::read_to_string(path).map_err(|e| e.to_string())?;
    if format!("{:x}", Sha256::digest(old.as_bytes())) != version {
        return Err("Source modifiée pendant la reprise".into());
    }
    if !old.contains(".listen(") {
        return Ok(None);
    }
    let envelope: Value =
        serde_json::from_str(call.trim_start_matches("TOOL_JSON: ")).map_err(|e| e.to_string())?;
    let next = envelope["arguments"]["content"]
        .as_str()
        .ok_or("Source absente")?;
    let before = run(root, &old, brief).await?;
    let after = run(root, next, brief).await?;
    Ok(regression(&before, &after))
}
