use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};

use akasha_core::{EventEnvelope, EventType};
use akasha_store::{PipelineStore, TaskStatus, TaskStore};
use akasha_tools::ToolsPolicy;
use anyhow::{anyhow, bail, ensure, Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::agents::EventBus;
use crate::logistics_rules::Inputs;

pub(crate) const REQUEST_EVENT: &str = "logistics_workflow_request";
const COMMAND: &str = "/workflow cloture-logistique";
const WORKFLOW: &str = "cloture-logistique";
const VERSION: u32 = 1;
const STAGE_EVENT: &str = "logistics_stage_validated";
const STAGES: [&str; 3] = ["rapprochement", "actions", "synthese"];
const MAX_REQUEST_BYTES: usize = 32768;
const MAX_INPUT_FILES: usize = 24;
const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_INPUT_BYTES: usize = 8 * MAX_FILE_BYTES;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    commandes: Vec<PathBuf>,
    receptions: Vec<PathBuf>,
    derogations: PathBuf,
    sorties: Destinations,
    #[serde(default)]
    pas_a_pas: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Destinations {
    rapprochement: PathBuf,
    actions: PathBuf,
    synthese: PathBuf,
}

struct Job {
    commandes: Vec<PathBuf>,
    receptions: Vec<PathBuf>,
    derogations: PathBuf,
    outputs: [PathBuf; 3],
    pas_a_pas: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Receipt {
    stage: usize,
    path: PathBuf,
    sha256: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    workflow: String,
    version: u32,
    request_sha256: String,
    inputs: BTreeMap<PathBuf, String>,
    steps: Vec<Receipt>,
    pending: Option<Receipt>,
}

pub(crate) fn request_payload(message: &str) -> Option<&str> {
    let (first, body) = message.split_once('\n').unwrap_or((message, ""));
    (first.trim_end_matches('\r') == COMMAND).then_some(body.trim())
}

pub(crate) async fn run(
    bus: &EventBus,
    store: &Path,
    id: Uuid,
    payload: &str,
    policy: &ToolsPolicy,
) -> Result<Option<Value>> {
    ensure!(
        payload.len() <= MAX_REQUEST_BYTES,
        "La demande logistique est trop longue."
    );
    let request: Request =
        serde_json::from_str(payload).context("Paramètres logistiques invalides")?;
    let request_sha256 = hash(payload.as_bytes());
    let bus = bus.clone();
    let store = store.to_path_buf();
    let policy = policy.clone();
    tokio::task::spawn_blocking(move || execute(&bus, &store, id, request, request_sha256, &policy))
        .await
        .context("Le traitement logistique a été interrompu")?
}

fn execute(
    bus: &EventBus,
    store_path: &Path,
    id: Uuid,
    request: Request,
    request_sha256: String,
    policy: &ToolsPolicy,
) -> Result<Option<Value>> {
    let store = TaskStore::open(store_path)?;
    if !running(&store, id)? {
        return Ok(None);
    }
    let job = prepare(request, policy)?;
    let (inputs, snapshots) = load_inputs(&job, policy)?;
    let pipeline = PipelineStore::open(store_path)?;
    pipeline.init_if_missing(id)?;
    let mut checkpoint = match pipeline.get(id)?.and_then(|state| state.checkpoint_json) {
        Some(saved) => {
            ensure!(
                saved.len() <= 65536,
                "Point de reprise logistique trop long."
            );
            let state: Checkpoint =
                serde_json::from_str(&saved).context("Point de reprise logistique invalide")?;
            ensure!(
                state.workflow == WORKFLOW
                    && state.version == VERSION
                    && state.request_sha256 == request_sha256,
                "Le point de reprise ne correspond plus à la demande logistique."
            );
            ensure!(
                state.inputs == snapshots,
                "Les fichiers sources ont changé. Conservez les résultats précédents et ouvrez une nouvelle tâche avec des chemins de sortie inutilisés."
            );
            validate_checkpoint(&state, &job.outputs)?;
            state
        }
        None => {
            let state = Checkpoint {
                workflow: WORKFLOW.into(),
                version: VERSION,
                request_sha256,
                inputs: snapshots,
                steps: Vec::new(),
                pending: None,
            };
            for output in &job.outputs {
                ensure!(
                    !file_exists(output)?,
                    "Fichier de sortie déjà présent : {}. Choisissez des chemins de sortie inutilisés pour la nouvelle tâche.",
                    output.display()
                );
            }
            save(&pipeline, id, &state)?;
            state
        }
    };
    let mut prior = Vec::with_capacity(STAGES.len());
    for receipt in &checkpoint.steps {
        let persisted = read_receipt(receipt, policy)?;
        inputs.validate(receipt.stage, &persisted, &prior)?;
        prior.push(persisted);
        record_stage(&store, id, receipt, true, true)?;
    }

    for stage in checkpoint.steps.len()..STAGES.len() {
        if !running(&store, id)? {
            return Ok(None);
        }
        // Verify the exact artifacts at the point where they become inputs to the next stage.
        for receipt in &checkpoint.steps {
            read_receipt(receipt, policy)?;
        }
        let candidate = inputs.produce(stage, &prior)?;
        inputs.validate(stage, &candidate, &prior)?;
        let mut bytes = serde_json::to_vec_pretty(&candidate)?;
        bytes.push(b'\n');
        ensure!(
            bytes.len() <= MAX_FILE_BYTES,
            "Le résultat logistique dépasse la taille maximale."
        );
        let receipt = Receipt {
            stage,
            path: job.outputs[stage].clone(),
            sha256: hash(&bytes),
        };
        let recovering_publication = checkpoint.pending.is_some();
        if let Some(pending) = &checkpoint.pending {
            ensure!(
                *pending == receipt,
                "La publication interrompue ne correspond plus au résultat calculé."
            );
        } else {
            ensure!(
                !file_exists(&receipt.path)?,
                "La sortie existe déjà : {}",
                receipt.path.display()
            );
            checkpoint.pending = Some(receipt.clone());
            save(&pipeline, id, &checkpoint)?;
        }
        if !running(&store, id)? {
            return Ok(None);
        }
        let reused = publish(&receipt, &bytes, recovering_publication, policy)?;
        let persisted = read_receipt(&receipt, policy)?;
        inputs.validate(stage, &persisted, &prior)?;
        prior.push(persisted);

        checkpoint.pending = None;
        checkpoint.steps.push(receipt.clone());
        save(&pipeline, id, &checkpoint)?;
        record_stage(&store, id, &receipt, reused, false)?;
        let _ = bus.send(
            EventEnvelope::new(
                EventType::ProgressUpdate,
                Some(json!({
                    "task_id": id, "progress_pct": ((stage + 1) * 100 / STAGES.len()).min(95),
                    "message": format!("Étape validée : {}.", STAGES[stage]),
                })),
            )
            .with_correlation(id),
        );
        if job.pas_a_pas && stage + 1 < STAGES.len() {
            if store.transition_if(id, &[TaskStatus::Running], TaskStatus::Paused)? {
                let _ = bus.send(
                    EventEnvelope::new(EventType::TaskPaused, Some(json!({
                        "task_id": id, "status": "paused", "reason": "logistics_stage_validated",
                        "stage": stage, "next_stage": STAGES[stage + 1],
                    }))).with_correlation(id)
                );
            }
            return Ok(None);
        }
    }

    if !running(&store, id)? {
        return Ok(None);
    }
    for receipt in &checkpoint.steps {
        read_receipt(receipt, policy)?;
    }
    let summary = prior
        .last()
        .ok_or_else(|| anyhow!("Synthèse logistique introuvable."))?;
    Ok(Some(json!({
        "response": "Clôture logistique terminée. Les trois résultats ont été validés et relus.",
        "workflow": WORKFLOW, "workflow_version": VERSION, "synthese": summary,
        "acceptance_verified": true, "termination_reason": "success", "result": "succeeded",
        "verification": checkpoint.steps.iter().map(|receipt| json!({
            "stage": receipt.stage, "name": STAGES[receipt.stage], "path": receipt.path,
            "sha256": receipt.sha256, "status": "passed",
        })).collect::<Vec<_>>(),
    })))
}

fn record_stage(
    store: &TaskStore,
    id: Uuid,
    receipt: &Receipt,
    reused: bool,
    recover_missing: bool,
) -> Result<()> {
    let mut milestone = json!({
        "stage": receipt.stage, "name": STAGES[receipt.stage], "path": receipt.path,
        "sha256": receipt.sha256, "reused": reused, "status": "passed",
    });
    if recover_missing {
        for event in store.get_events(id)? {
            if event.event_type != STAGE_EVENT {
                continue;
            }
            if let Some(payload) = event.payload.filter(|p| p["stage"] == milestone["stage"]) {
                ensure!(
                    payload["path"] == milestone["path"]
                        && payload["sha256"] == milestone["sha256"],
                    "Le jalon enregistré diffère du point de reprise."
                );
                return Ok(());
            }
        }
        milestone["recovered"] = json!(true);
    }
    store.insert_event(id, STAGE_EVENT, Some(&milestone), &Utc::now().to_rfc3339())
}

fn validate_checkpoint(checkpoint: &Checkpoint, paths: &[PathBuf; 3]) -> Result<()> {
    for (stage, receipt) in checkpoint.steps.iter().enumerate() {
        ensure!(
            stage == receipt.stage
                && paths.get(stage) == Some(&receipt.path)
                && valid_hash(&receipt.sha256),
            "Étape validée incohérente dans le point de reprise."
        );
    }
    if let Some(receipt) = &checkpoint.pending {
        ensure!(
            receipt.stage == checkpoint.steps.len()
                && paths.get(receipt.stage) == Some(&receipt.path)
                && valid_hash(&receipt.sha256),
            "Publication en cours incohérente dans le point de reprise."
        );
    }
    Ok(())
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn save(pipeline: &PipelineStore, id: Uuid, checkpoint: &Checkpoint) -> Result<()> {
    pipeline.set_checkpoint(id, &serde_json::to_string(checkpoint)?)
}

fn running(store: &TaskStore, id: Uuid) -> Result<bool> {
    Ok(store
        .get(id)?
        .is_some_and(|task| task.status == TaskStatus::Running))
}

fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn prepare(request: Request, policy: &ToolsPolicy) -> Result<Job> {
    ensure!(
        !request.commandes.is_empty()
            && !request.receptions.is_empty()
            && request
                .commandes
                .len()
                .saturating_add(request.receptions.len())
                < MAX_INPUT_FILES,
        "Précisez jusqu'à {MAX_INPUT_FILES} fichiers de commandes, réceptions et dérogations."
    );
    for tool in ["read_file", "write_file"] {
        ensure!(
            policy.can_use_tool(tool),
            "Outil interdit par la politique : {tool}"
        );
        ensure!(
            !policy.requires_approval(tool),
            "Une approbation est requise pour {tool}."
        );
    }
    let commandes = request
        .commandes
        .iter()
        .map(|path| checked_path(path, false, policy))
        .collect::<Result<Vec<_>>>()?;
    let receptions = request
        .receptions
        .iter()
        .map(|path| checked_path(path, false, policy))
        .collect::<Result<Vec<_>>>()?;
    let derogations = checked_path(&request.derogations, false, policy)?;
    let outputs = [
        checked_path(&request.sorties.rapprochement, true, policy)?,
        checked_path(&request.sorties.actions, true, policy)?,
        checked_path(&request.sorties.synthese, true, policy)?,
    ];
    let mut distinct = HashSet::new();
    for path in commandes
        .iter()
        .chain(&receptions)
        .chain([&derogations])
        .chain(&outputs)
    {
        ensure!(
            distinct.insert(path_key(path)),
            "Un fichier est désigné plusieurs fois : {}",
            path.display()
        );
    }
    Ok(Job {
        commandes,
        receptions,
        derogations,
        outputs,
        pas_a_pas: request.pas_a_pas,
    })
}

fn load_inputs(job: &Job, policy: &ToolsPolicy) -> Result<(Inputs, BTreeMap<PathBuf, String>)> {
    let mut stamps = BTreeMap::new();
    let mut total_bytes = 0usize;
    let mut read = |path: &PathBuf| -> Result<String> {
        let path = checked_path(path, false, policy)?;
        let bytes = read_bounded(&path)?;
        total_bytes += bytes.len();
        ensure!(
            total_bytes <= MAX_INPUT_BYTES,
            "Les sources logistiques dépassent la taille maximale."
        );
        stamps.insert(path.clone(), hash(&bytes));
        String::from_utf8(bytes)
            .with_context(|| format!("Le fichier {} doit être en UTF-8.", path.display()))
    };
    let commandes = job
        .commandes
        .iter()
        .map(&mut read)
        .collect::<Result<Vec<_>>>()?;
    let receptions = job
        .receptions
        .iter()
        .map(&mut read)
        .collect::<Result<Vec<_>>>()?;
    let derogations = read(&job.derogations)?;
    Ok((
        Inputs::parse(&commandes, &receptions, &derogations)?,
        stamps,
    ))
}

fn checked_path(path: &Path, output: bool, policy: &ToolsPolicy) -> Result<PathBuf> {
    validate_local(path)?;
    let ext = if output { "json" } else { "csv" };
    ensure!(
        path.extension()
            .is_some_and(|value| value.eq_ignore_ascii_case(ext)),
        "Extension .{ext} attendue : {}",
        path.display()
    );
    ensure!(
        policy.can_read(path) && (!output || policy.can_write(path)),
        "La politique interdit l'accès à {}.",
        path.display()
    );
    let parent = path.parent().context("Le chemin doit nommer un fichier.")?;
    reject_links(parent, true)?;
    let canonical = crate::api_path_utils::strip_verbatim_prefix(parent.canonicalize()?)
        .join(path.file_name().context("Nom de fichier absent.")?);
    ensure!(
        path_key(path) == path_key(&canonical),
        "Alias de chemin interdit : {}",
        path.display()
    );
    ensure!(
        policy.can_read(&canonical) && (!output || policy.can_write(&canonical)),
        "La politique interdit l'accès à {}.",
        canonical.display()
    );
    if output {
        ensure!(
            canonical.parent().is_some_and(|dir| policy.can_write(dir)),
            "La politique doit permettre l'écriture temporaire dans le dossier de sortie."
        );
    }
    match fs::symlink_metadata(&canonical) {
        Ok(meta) => ensure!(
            meta.is_file() && !linked(&meta),
            "Un fichier ordinaire est requis : {}",
            canonical.display()
        ),
        Err(error) if output && error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("Vérifier {}", canonical.display()))
        }
    }
    Ok(canonical)
}

fn validate_local(path: &Path) -> Result<()> {
    let raw = path.to_str().context("Le chemin doit être en UTF-8.")?;
    ensure!(
        path.is_absolute()
            && !raw.starts_with("//")
            && !raw.starts_with("\\\\")
            && !raw.chars().any(char::is_control)
            && !raw
                .split(['/', '\\'])
                .any(|segment| matches!(segment, "." | "..")),
        "Chemin absolu local requis : {}",
        path.display()
    );
    for component in path.components() {
        match component {
            #[cfg(windows)]
            Component::Prefix(prefix) => ensure!(
                matches!(prefix.kind(), std::path::Prefix::Disk(_)),
                "Préfixe de chemin interdit."
            ),
            Component::Normal(name) => {
                let name = name.to_str().context("Composant de chemin invalide.")?;
                ensure!(!name.contains(':'), "Composant de chemin interdit : {name}");
                #[cfg(windows)]
                ensure!(
                    !name.ends_with(['.', ' ']) && !windows_device(name),
                    "Nom de fichier interdit : {name}"
                );
            }
            Component::RootDir => {}
            _ => bail!("Composant de chemin interdit : {}", path.display()),
        }
    }
    Ok(())
}

#[cfg(windows)]
fn windows_device(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

fn reject_links(path: &Path, directory: bool) -> Result<()> {
    for ancestor in path.ancestors().filter(|part| !part.as_os_str().is_empty()) {
        // On Windows an ancestor iteration can end at a bare drive prefix ("C:").
        if !ancestor.is_absolute() {
            break;
        }
        let meta = fs::symlink_metadata(ancestor)
            .with_context(|| format!("Accès au chemin {}", ancestor.display()))?;
        ensure!(
            !linked(&meta),
            "Lien symbolique ou point de jonction interdit : {}",
            ancestor.display()
        );
        if directory {
            ensure!(
                meta.is_dir(),
                "Dossier ordinaire requis : {}",
                ancestor.display()
            );
        }
    }
    Ok(())
}

fn linked(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reject NTFS junctions and other reparse points as well as symlinks.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn path_key(path: &Path) -> String {
    let key = path.to_string_lossy();
    if cfg!(windows) {
        key.replace('\\', "/").to_lowercase()
    } else {
        key.into_owned()
    }
}

fn file_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("Vérifier {}", path.display())),
    }
}

fn read_bounded(path: &Path) -> Result<Vec<u8>> {
    let file = File::open(path).with_context(|| format!("Lire {}", path.display()))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_FILE_BYTES as u64,
        "Fichier trop volumineux ou non ordinaire : {}",
        path.display()
    );
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_FILE_BYTES,
        "Fichier trop volumineux : {}",
        path.display()
    );
    Ok(bytes)
}

fn read_receipt(receipt: &Receipt, policy: &ToolsPolicy) -> Result<Value> {
    let path = checked_path(&receipt.path, true, policy)?;
    let actual = read_bounded(&path)?;
    ensure!(
        hash(&actual) == receipt.sha256,
        "Le fichier {} diffère du résultat validé.",
        path.display()
    );
    serde_json::from_slice(&actual)
        .with_context(|| format!("JSON invalide dans {}", path.display()))
}

fn publish(
    receipt: &Receipt,
    bytes: &[u8],
    recovering: bool,
    policy: &ToolsPolicy,
) -> Result<bool> {
    let path = checked_path(&receipt.path, true, policy)?;
    if file_exists(&path)? {
        ensure!(
            recovering,
            "La sortie est apparue pendant l'écriture : {}",
            path.display()
        );
        read_receipt(receipt, policy)?;
        return Ok(true);
    }
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().context("Dossier de sortie absent.")?)?;
    ensure!(
        policy.can_write(file.path()),
        "Fichier temporaire interdit par la politique."
    );
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    // Re-check the parent after creating the temporary before publishing the name.
    checked_path(&path, true, policy)?;
    file.persist_noclobber(&path)
        .with_context(|| format!("Publier {}", path.display()))?;
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_reserved_publication_can_adopt_an_existing_exact_result() {
        let directory = tempfile::tempdir().unwrap();
        let root =
            crate::api_path_utils::strip_verbatim_prefix(directory.path().canonicalize().unwrap());
        let prefix = root.to_str().unwrap().to_string();
        let policy = ToolsPolicy {
            allowed_read_paths: vec![prefix.clone()],
            allowed_write_paths: vec![prefix],
            ..Default::default()
        };
        let content = b"{\"lignes\":[]}\n";
        let receipt = Receipt {
            stage: 0,
            path: root.join("rapprochement.json"),
            sha256: hash(content),
        };
        assert!(!publish(&receipt, content, false, &policy).unwrap());
        assert!(publish(&receipt, content, false, &policy).is_err());
        assert!(publish(&receipt, content, true, &policy).unwrap());
        fs::write(&receipt.path, b"{\"lignes\":[1]}").unwrap();
        assert!(publish(&receipt, content, true, &policy).is_err());
        assert_eq!(fs::read(&receipt.path).unwrap(), b"{\"lignes\":[1]}");
    }

    #[test]
    fn stage_event_can_be_rebuilt_after_checkpoint_without_duplication() {
        let directory = tempfile::tempdir().unwrap();
        let store = TaskStore::open(directory.path().join("tasks.db")).unwrap();
        let id = Uuid::new_v4();
        let now = Utc::now();
        store
            .insert(&akasha_store::Task {
                id,
                parent_task_id: None,
                status: TaskStatus::Running,
                assigned_agent: "conversation".into(),
                created_at: now,
                updated_at: now,
                initial_message: None,
                studio_project_id: None,
            })
            .unwrap();
        let receipt = Receipt {
            stage: 0,
            path: "rapprochement.json".into(),
            sha256: hash(b"result"),
        };
        record_stage(&store, id, &receipt, true, true).unwrap();
        record_stage(&store, id, &receipt, true, true).unwrap();
        let events = store.get_events(id).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_type, STAGE_EVENT);
        assert_eq!(events[0].payload.as_ref().unwrap()["recovered"], true);
        let conflict = Receipt {
            sha256: hash(b"other"),
            ..receipt
        };
        assert!(record_stage(&store, id, &conflict, true, true).is_err());
    }

    #[test]
    fn checkpoint_accepts_only_an_ordered_prefix_and_the_next_pending_stage() {
        let paths = ["a.json", "b.json", "c.json"].map(PathBuf::from);
        let receipt = |stage: usize| Receipt {
            stage,
            path: paths[stage].clone(),
            sha256: hash(b"result"),
        };
        let mut checkpoint = Checkpoint {
            workflow: WORKFLOW.into(),
            version: VERSION,
            request_sha256: hash(b"request"),
            inputs: BTreeMap::new(),
            steps: vec![receipt(0)],
            pending: Some(receipt(1)),
        };
        assert!(validate_checkpoint(&checkpoint, &paths).is_ok());
        checkpoint.pending = Some(receipt(2));
        assert!(validate_checkpoint(&checkpoint, &paths).is_err());
        checkpoint.pending = None;
        checkpoint.steps = vec![receipt(0), receipt(2)];
        assert!(validate_checkpoint(&checkpoint, &paths).is_err());
    }
}
