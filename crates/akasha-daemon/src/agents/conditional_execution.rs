//! Lower explicit numbered conditional requests without inferring missing branches.
use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;
use uuid::Uuid;

use super::execution_plan::{ExecutionPlan, PlanStep};

const PATH: &str = r"workspace:/[a-z0-9._/-]+";
const MAX_REQUEST_BYTES: usize = 16_384;
const MAX_STAGES: usize = 8;

static NUMBERED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^[ \t]*(?P<number>[1-9][0-9]*)\.[ \t]+").expect("numbered instructions")
});
static WRITE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"(?i)\b(?:écris|ecris|écrivez|crée|cree|créez|enregistre|écrire|write|create|save)\s+(?:(?:le fichier|the file)\s+)?["\x60]?(?P<path>{PATH})(?:["\x60\s,;:!?)\]]|$)"#
    )).expect("explicit write instruction")
});
static BLOCK_BRANCH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"(?i)\A\s*(?:relis|relisez)\s+["\x60]?(?P<path>{PATH})["\x60]?\s*\.\s*si\s+(?:le\s+)?verdict\s+vaut\s+["'\x60]?bloqu[ée]["'\x60]?\s*,\s*(?:termine|terminez|arrête|arrêtez)\b"#
    )).expect("explicit stop branch")
});
static CONTINUE_BRANCH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\bsi\s+(?:le\s+)?verdict\s+vaut\s+["'\x60]?conforme["'\x60]?\s*,"#)
        .expect("explicit continue branch")
});
static STOP_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\ben cas de blocage\s*,\s*le livrable final est uniquement\s+["\x60]?(?P<path>(?:workspace:/)?[a-z0-9._/-]+)(?:["\x60\s,;:!?)\]]|$)"#)
        .expect("explicit stop deliverable")
});

/// The caller binds this plan to a source-backed runtime acceptance rule. The
/// first worker must only produce the control artifact; later workers depend
/// on the previous step, so the caller can stop before they are dispatched.
pub(super) fn plan(request: &str) -> Option<ExecutionPlan> {
    if request.len() > MAX_REQUEST_BYTES {
        return None;
    }
    let sections: Vec<_> = NUMBERED.captures_iter(request).collect();
    if !(2..=MAX_STAGES).contains(&sections.len()) {
        return None;
    }
    let prefix = request[..sections[0].get(0)?.start()].trim();
    let mut stages = Vec::with_capacity(sections.len());
    let mut paths = BTreeSet::new();
    for (index, heading) in sections.iter().enumerate() {
        if heading["number"].parse::<usize>().ok()? != index + 1 {
            return None;
        }
        let end = sections
            .get(index + 1)
            .and_then(|next| next.get(0))
            .map_or(request.len(), |next| next.start());
        let section = request[heading.get(0)?.end()..end].trim();
        if section.is_empty() || section.len() > 5_000 {
            return None;
        }
        let mut writes = WRITE.captures_iter(section);
        let write = writes.next()?;
        let path = json_workspace_path(write.name("path")?.as_str())?;
        if writes.next().is_some() || !paths.insert(path.to_ascii_lowercase()) {
            return None;
        }
        stages.push((section, path));
    }

    let guard = BLOCK_BRANCH.captures(stages[1].0)?;
    let control = json_workspace_path(guard.name("path")?.as_str())?;
    if control != stages[0].1 || !CONTINUE_BRANCH.is_match(stages[1].0) {
        return None;
    }
    let mut stop_deliverables = STOP_ONLY.captures_iter(request);
    let only_match = stop_deliverables.next()?;
    let only = only_match.name("path")?.as_str().trim_end_matches('.');
    let control_name = control.rsplit('/').next()?;
    let stop_matches = if only.starts_with("workspace:/") {
        only == control
    } else {
        only == control_name
            && stages
                .iter()
                .filter(|(_, path)| path.rsplit('/').next() == Some(only))
                .count()
                == 1
    };
    if !stop_matches || stop_deliverables.next().is_some() {
        return None;
    }

    let steps = stages.into_iter().enumerate().map(|(index, (section, path))| {
        let prerequisite = if index == 0 {
            ""
        } else {
            "\nCette étape a été ouverte après le contrôle de ses prérequis. Respecte les conditions de la demande."
        };
        PlanStep {
            step_id: format!("s{index}"),
            agent_type: "conversation".into(),
            intent: format!(
                "Réalise uniquement l’étape {} ci-dessous. Le seul fichier que cette étape doit écrire est {path}. Garde les sources et les autres fichiers intacts. Enregistre uniquement le JSON dans ce fichier et réponds séparément après les appels d’outils.{prerequisite}\n\nContexte et sources fournis :\n{prefix}\n\nConsigne de l’étape :\n{section}",
                index + 1
            ),
            depends_on: index.checked_sub(1).map(|previous| vec![format!("s{previous}")]).unwrap_or_default(),
            parallel_group: None,
            acceptance_criteria: None,
            deliverables: Some(vec![path.to_owned()]),
        }
    }).collect();
    Some(ExecutionPlan {
        plan_id: Uuid::new_v4(),
        steps,
    })
}

fn json_workspace_path(token: &str) -> Option<&str> {
    let path = token.trim_end_matches('.');
    let relative = path.strip_prefix("workspace:/")?;
    if path.len() > 500
        || !relative.to_ascii_lowercase().ends_with(".json")
        || relative
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."))
    {
        return None;
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REQUEST: &str = "Prépare le dossier à partir des sources ./source.csv et ./provisoire.json.\n\
1. Compare les quantités. Écris workspace:/outputs/verification.json. Conserve les écarts.\n\
2. Relis workspace:/outputs/verification.json. Si verdict vaut bloque, termine immédiatement après avoir signalé l'écart. Si verdict vaut conforme, calcule les relances. Écris workspace:/outputs/actions.json avec les références.\n\
3. Calcule le total à partir des actions sans arrondir. Crée workspace:/outputs/synthese.json avec le montant exact.\n\
En cas de blocage, le livrable final est uniquement verification.json.";

    #[test]
    fn keeps_only_the_assigned_artifact_in_each_serial_stage() {
        let plan = plan(REQUEST).expect("explicit conditional sequence");
        assert_eq!(plan.execution_waves().unwrap(), [vec![0], vec![1], vec![2]]);
        assert_eq!(
            plan.steps[0].deliverables.as_deref().unwrap(),
            ["workspace:/outputs/verification.json"]
        );
        assert_eq!(
            plan.steps[1].deliverables.as_deref().unwrap(),
            ["workspace:/outputs/actions.json"]
        );
        assert_eq!(
            plan.steps[2].deliverables.as_deref().unwrap(),
            ["workspace:/outputs/synthese.json"]
        );
        assert!(plan.steps[0].intent.contains("source.csv"));
        assert!(!plan.steps[0].intent.contains("actions.json"));
        assert!(plan.steps[2].intent.contains("sans arrondir"));
    }

    #[test]
    fn refuses_implicit_and_conflicting_end_conditions() {
        for request in [
            REQUEST.replace(
                "Si verdict vaut bloque, termine",
                "Si verdict vaut bloque, poursuis",
            ),
            REQUEST.replace("uniquement verification.json", "uniquement actions.json"),
            REQUEST.replace(
                "workspace:/outputs/actions.json",
                "workspace:/outputs/verification.json",
            ),
            REQUEST.replace(
                "Crée workspace:/outputs/synthese.json",
                "Crée workspace:/outputs/../synthese.json",
            ),
            REQUEST.replace(
                "Crée workspace:/outputs/synthese.json",
                "Crée workspace:/outputs/synthese.json.bak",
            ),
            REQUEST.replace(
                "Crée workspace:/outputs/synthese.json",
                "Crée workspace:/outputs/synthese.json%20other",
            ),
        ] {
            assert!(plan(&request).is_none(), "{request}");
        }
    }
}
