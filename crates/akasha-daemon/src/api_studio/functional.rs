//! Functional checks are part of the existing npm test invocation. A generated
//! application cannot get credit for a previous build or a different brief.
use super::{StudioTicket, StudioTicketEvent};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const SUITE: &str = include_str!("functional_probe.tsx");
const EVENT: &str = "studio_functional_check";

/// Restrict automatic local goals to the canonical phase of a seeded board.
/// Never infer the phase from free text or from a copied acceptance criterion.
pub(crate) fn local_phase(t: &StudioTicket) -> Option<&str> {
    let parent = t.parent_ticket_id.as_deref()?;
    let phase = t
        .creation_key
        .as_deref()?
        .strip_prefix(&format!("initial:{parent}:"))?;
    if t.requested_by != "system_initial_backlog"
        || t.review_agent != "studio_reviewer"
        || !matches!(phase, "features" | "integration" | "validation")
        || t.assigned_agent != "studio_fullstack"
        || t.description.trim().is_empty()
        || !t.acceptance_criteria.first().is_some_and(|c| {
            c.id.as_deref() == Some("local-product-brief") && c.text == t.description
        })
    {
        return None;
    }
    Some(phase)
}

pub(crate) fn local_product(t: &StudioTicket) -> bool {
    t.creation_key.as_deref() == Some("bootstrap:local-frontend") || local_phase(t).is_some()
}

pub(super) fn needs_review_check(t: &StudioTicket) -> bool {
    local_product(t)
        && t.review_agent
            .trim()
            .eq_ignore_ascii_case("studio_reviewer")
}

fn contract(t: &StudioTicket) -> Option<&str> {
    if !local_product(t) {
        return None;
    }
    let brief = t
        .acceptance_criteria
        .first()
        .map(|c| c.text.as_str())
        .unwrap_or(&t.description)
        .split("Vérifications du daemon")
        .next()?
        .trim();
    applicable(brief).then_some(brief)
}

// Only infer contracts with a named record and a pair of numerical measures.
// Do not require a fictitious form for an unrelated project.
fn applicable(brief: &str) -> bool {
    let s = brief.to_lowercase();
    let Some(form) = s
        .split_once("formulaire")
        .and_then(|(_, x)| x.split_once("bouton").map(|(fields, _)| fields))
    else {
        return false;
    };
    if form.matches(" et ").count() != 1
        || form.trim_end_matches([',', ' ']).matches(',').count() != 1
        || !form.contains("nom")
        || !s.contains("ajouter")
        || !s.contains("supprimer")
    {
        return false;
    }
    let signed = s.contains("valeur absolue") && (s.contains("moins ") || s.contains("signé"));
    let stable = s.contains("case ")
        && ["sans changer", "sans modifier", "sans affecter"]
            .iter()
            .any(|k| s.contains(k))
        && s.contains("totaux");
    let priced = s.matches(" par ").count() >= 2
        && (s.contains("euro") || s.contains('€'))
        && form
            .split(|c: char| !c.is_alphabetic())
            .map(|w| w.trim_end_matches('s'))
            .filter(|w| w.len() >= 3 && !matches!(*w, "nom" | "formulaire"))
            .any(|w| {
                ["sans ", "au moins un ", "au moins 1 ", "moins de 1 "]
                    .iter()
                    .any(|p| s.contains(&format!("{p}{w}")))
            });
    signed || stable || priced
}

pub(super) fn fingerprint(root: &Path, brief: &str) -> Result<String, String> {
    fn collect(dir: &Path, paths: &mut Vec<PathBuf>, depth: usize) -> Result<(), String> {
        if depth > 20 {
            return Err("Arborescence du projet trop profonde".into());
        }
        for e in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let path = e.map_err(|e| e.to_string())?.path();
            let kind = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            if kind.is_symlink() || path.canonicalize().map_err(|e| e.to_string())? != path {
                return Err("Lien dans les sources non vérifiable".into());
            }
            if kind.is_dir() {
                collect(&path, paths, depth + 1)?;
            } else if kind.is_file() {
                paths.push(path);
            }
            if paths.len() > 4096 {
                return Err("Trop de fichiers pour la vérification fonctionnelle".into());
            }
        }
        Ok(())
    }
    let base = root.canonicalize().map_err(|e| e.to_string())?;
    let src = base.join("src");
    if src.canonicalize().map_err(|e| e.to_string())? != src {
        return Err("Chemin src non vérifiable".into());
    }
    let mut paths = Vec::new();
    collect(&src, &mut paths, 0)?;
    // Include Vite public assets and alternate JS/TS config entry points. Do
    // not hash build output, task metadata or the ticket store itself.
    for entry in fs::read_dir(&base).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let name = name.to_string_lossy().to_ascii_lowercase();
        let path = entry.path();
        if name == "public" {
            if path.canonicalize().map_err(|e| e.to_string())? != path {
                return Err("Lien public non vérifiable".into());
            }
            collect(&path, &mut paths, 0)?;
        } else if matches!(
            name.as_str(),
            "package.json"
                | "package-lock.json"
                | "npm-shrinkwrap.json"
                | "index.html"
                | "pnpm-lock.yaml"
                | "yarn.lock"
        ) || (name.ends_with(".json")
            && (name.starts_with("tsconfig.") || name.starts_with("jsconfig.")))
            || matches!(
                name.rsplit_once('.'),
                Some((
                    "vite.config"
                        | "vitest.config"
                        | "vitest.workspace"
                        | "vitest.setup"
                        | "postcss.config"
                        | "tailwind.config",
                    "js" | "cjs" | "mjs" | "ts" | "cts" | "mts" | "jsx" | "tsx"
                ))
            )
        {
            if !path.is_file() {
                return Err("Configuration non vérifiable".into());
            }
            paths.push(path);
        }
        if paths.len() > 4096 {
            return Err("Trop de fichiers pour la vérification fonctionnelle".into());
        }
    }
    paths.sort();
    let mut h = Sha256::new();
    h.update(SUITE);
    h.update(Sha256::digest(brief.as_bytes()));
    let mut remaining = 32 * 1024 * 1024u64;
    for p in paths {
        if p.canonicalize().map_err(|e| e.to_string())? != p {
            return Err("Lien non vérifiable".into());
        }
        remaining = remaining
            .checked_sub(p.metadata().map_err(|e| e.to_string())?.len())
            .ok_or("Sources trop volumineuses pour la vérification")?;
        h.update(
            p.strip_prefix(&base)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .as_bytes(),
        );
        h.update([0]);
        h.update(Sha256::digest(fs::read(p).map_err(|e| e.to_string())?));
    }
    Ok(format!("{:x}", h.finalize()))
}

pub(super) fn guard(
    root: &Path,
    t: &StudioTicket,
    events: &[StudioTicketEvent],
) -> Result<(), String> {
    guard_probe(root, t, events)?;
    super::review_check::guard(root, t, events)
}

fn guard_probe(root: &Path, t: &StudioTicket, events: &[StudioTicketEvent]) -> Result<(), String> {
    let Some(brief) = contract(t) else {
        return Ok(());
    };
    let receipt = events
        .iter()
        .rev()
        .find(|e| e.ticket_id == t.id && e.event_type == EVENT && e.actor == "studio_acceptance")
        .and_then(|e| e.payload.as_ref());
    let current = fingerprint(root, brief)?;
    if receipt.is_some_and(|r| r["passed"] == true && r["revision"].as_str() == Some(&current)) {
        Ok(())
    } else {
        Err("Approbation refusée : contrôle fonctionnel absent, échoué ou périmé. Relancer npm test via la vérification Studio sur la version actuelle.".into())
    }
}

struct Probe {
    path: PathBuf,
    content: String,
}
impl Drop for Probe {
    fn drop(&mut self) {
        if fs::read(&self.path).is_ok_and(|v| v == self.content.as_bytes()) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

async fn execute(
    root: &Path,
    argv: &[String],
    timeout: u64,
    container: bool,
) -> Result<(Option<i32>, String, String), String> {
    if container {
        super::container_inner(root, argv, timeout).await
    } else {
        super::capture_inner(root, argv, timeout).await
    }
}

pub(crate) fn review_context(root: &Path, t: &StudioTicket) -> Option<String> {
    let brief = contract(t)?;
    let events = super::studio_list_ticket_events(root, &t.id);
    if let Err(message) = guard_probe(root, t, &events) {
        return Some(message);
    }
    let s = brief.to_lowercase();
    let scope = if s.contains("valeur absolue") {
        "cumuls positifs et négatifs en valeur absolue, recalcul après suppression"
    } else if s.contains("sans changer")
        || s.contains("sans modifier")
        || s.contains("sans affecter")
    {
        "filtrage de deux lignes, invariance des agrégats, suppression"
    } else {
        "minimum par champ identifié, ajout et retrait dans un formulaire à deux quantités"
    };
    Some(format!("Contrôle fonctionnel Vitest indépendant réussi sur cette version : {scope}. Ne pas redemander ces contrôles. Vérifie les autres cas et toute incohérence avec le code."))
}

pub(super) async fn run(
    root: &Path,
    argv: &[String],
    timeout: u64,
    container: bool,
) -> Result<(Option<i32>, String, String), String> {
    run_for_ticket(root, argv, timeout, container, None).await
}

pub(super) async fn run_for_ticket(
    root: &Path,
    argv: &[String],
    timeout: u64,
    container: bool,
    target: Option<&str>,
) -> Result<(Option<i32>, String, String), String> {
    if argv != ["npm", "test"] && argv != ["npm", "run", "test"] {
        return execute(root, argv, timeout, container).await;
    }
    let tickets = super::studio_list_tickets(root);
    let Some((ticket, brief)) = tickets
        .iter()
        .filter(|t| t.status != "done" && target.is_none_or(|id| t.id == id))
        .find_map(|t| contract(t).map(|s| (t, s)))
    else {
        return execute(root, argv, timeout, container).await;
    };
    let revision = fingerprint(root, brief)?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let record = |passed: bool, stage: &str| {
        super::studio_append_ticket_event(
            root,
            &ticket.id,
            EVENT,
            "studio_acceptance",
            Some(json!({"passed":passed,"stage":stage,"revision":revision,"run":token})),
        )
    };
    record(false, "started")?;
    let path = root.join("src").join(format!("studio-{token}.test.tsx"));
    let content = SUITE.replace("__RECEIPT__", &token).replace(
        "__BRIEF__",
        &serde_json::to_string(brief).map_err(|e| e.to_string())?,
    );
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    let probe = Probe { path, content };
    file.write_all(probe.content.as_bytes())
        .map_err(|e| e.to_string())?;
    drop(file);
    let mut args = argv.to_vec();
    args.extend(["--".to_string(), "--reporter=verbose".to_string()]);
    let result = execute(root, &args, timeout, container).await;
    drop(probe);
    let (exit, out, err) = result?;
    if exit != Some(0) {
        record(false, "failed")?;
        return Ok((exit, out, err));
    }
    if !out.lines().any(|line| line.trim() == token) || fingerprint(root, brief)? != revision {
        return Err(
            "Contrôle fonctionnel non exécuté ou sources modifiées pendant les tests".into(),
        );
    }
    record(true, "verified")?;
    Ok((exit, out, err))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_brief_shape_without_project_names() {
        let base = "Formulaire Nom, A et B en unités, bouton Ajouter. Liste et bouton Supprimer.";
        assert!(!applicable(base));
        assert!(applicable(&format!(
            "{base} Écart signé en valeur absolue."
        )));
        assert!(applicable(&format!(
            "{base} Une case de filtre sans modifier les totaux."
        )));
        assert!(!applicable(
            "Page de présentation de la valeur absolue et du bilan signé."
        ));
    }

    #[test]
    fn evidence_tracks_real_sources_and_brief() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("src")).unwrap();
        let path = root.join("src/App.tsx");
        fs::write(&path, "export default 1").unwrap();
        let original = fingerprint(root, "first").unwrap();
        assert_ne!(original, fingerprint(root, "second").unwrap());
        fs::write(root.join(".akasha-studio-tickets.json"), "{}").unwrap();
        fs::write(root.join("vite.config.ts.timestamp-1.mjs"), "// temp").unwrap();
        assert_eq!(original, fingerprint(root, "first").unwrap());
        fs::create_dir(root.join("public")).unwrap();
        for name in [
            "public/data.json",
            "vite.config.js",
            "vitest.config.mjs",
            "tsconfig.app.json",
            "yarn.lock",
        ] {
            let file = root.join(name);
            fs::write(&file, "first").unwrap();
            let before = fingerprint(root, "first").unwrap();
            assert_ne!(original, before, "{name}");
            fs::write(&file, "second").unwrap();
            assert_ne!(before, fingerprint(root, "first").unwrap(), "{name}");
            fs::remove_file(file).unwrap();
            assert_eq!(original, fingerprint(root, "first").unwrap(), "{name}");
        }
        fs::write(path, "export default 2").unwrap();
        assert_ne!(original, fingerprint(root, "first").unwrap());
    }

    #[test]
    fn only_a_bound_local_product_phase_uses_the_compact_reviewer() {
        let mut ticket: StudioTicket = serde_json::from_value(json!({
            "id": "test", "project_id": "p", "title": "test", "description": "Complete brief",
            "parent_ticket_id":"parent", "acceptance_criteria": [{"id":"local-product-brief","text":"Complete brief"}],
            "status": "review", "requested_by": "system_initial_backlog", "assigned_agent": "studio_fullstack",
            "review_agent": "studio_reviewer", "created_at": "", "updated_at": ""
        })).unwrap();
        for phase in ["features", "integration", "validation"] {
            ticket.creation_key = Some(format!("initial:parent:{phase}"));
            assert!(needs_review_check(&ticket));
        }
        ticket.creation_key = Some("initial:parent:foundation".into());
        assert!(!needs_review_check(&ticket));
        ticket.creation_key = Some("initial:other:features".into());
        assert!(!needs_review_check(&ticket));
        ticket.creation_key = Some("initial:parent:features".into());
        ticket.description.push('!');
        assert!(!needs_review_check(&ticket));
        ticket.description.pop();
        ticket.requested_by = "user".into();
        assert!(!needs_review_check(&ticket));
    }

    #[test]
    fn only_a_current_success_for_the_same_ticket_allows_approval() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("src")).unwrap();
        let brief =
            "Formulaire Nom, A et B, bouton Ajouter. Écart signé en valeur absolue. Supprimer.";
        let ticket: StudioTicket = serde_json::from_value(json!({
            "id": "test", "project_id": "p", "title": "test", "description": brief,
            "creation_key": "bootstrap:local-frontend", "acceptance_criteria": [],
            "status": "review", "requested_by": "user", "assigned_agent": "studio_fullstack",
            "review_agent": "studio_reviewer", "created_at": "", "updated_at": ""
        }))
        .unwrap();
        let revision = fingerprint(root, brief).unwrap();
        let event = |id: &str, passed: bool| -> StudioTicketEvent {
            serde_json::from_value(json!({
                "id": "e", "ticket_id": id, "actor": "studio_acceptance",
                "event_type": EVENT, "at": "", "payload": {"passed": passed, "revision": revision}
            }))
            .unwrap()
        };
        assert!(guard_probe(root, &ticket, &[]).is_err());
        assert!(guard_probe(root, &ticket, &[event("other", true)]).is_err());
        let mut events = vec![event("test", true), event("other", false)];
        assert!(guard_probe(root, &ticket, &events).is_ok());
        events.push(event("test", false));
        assert!(guard_probe(root, &ticket, &events).is_err());
        events.push(event("test", true));
        fs::write(root.join("src/App.tsx"), "changed").unwrap();
        assert!(guard_probe(root, &ticket, &events).is_err());
    }
}
