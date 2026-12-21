//! Evidence required by the ticket store, independently of review transport.
use super::{StudioTicket, StudioTicketEvent};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

const EVENT: &str = "studio_release_check";
pub(super) fn applies(t: &StudioTicket) -> bool {
    t.creation_key.as_deref() == Some("bootstrap:node-sqlite")
}
fn revision(root: &Path, t: &StudioTicket) -> Result<String, String> {
    let mut hash = Sha256::new();
    let mut fields = json!([
        t.project_id,
        t.id,
        t.title,
        t.description,
        t.creation_key,
        t.review_agent,
        t.acceptance_criteria
    ]);
    // Keep the audit script and daemon aligned even with serde_json/preserve_order.
    fields.sort_all_objects();
    hash.update(fields.to_string());
    for name in ["server.mjs", "smoke.test.mjs", "package.json"] {
        let path = root.join(name);
        if !path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024)
        {
            return Err(format!("Fichier non vérifiable : {name}"));
        }
        hash.update(Sha256::digest(fs::read(path).map_err(|e| e.to_string())?));
    }
    Ok(format!("{:x}", hash.finalize()))
}
pub(crate) fn snapshot(root: &Path, id: &str, task: &str, brief: &str) -> Result<String, String> {
    let t = super::studio_get_ticket(root, id).ok_or("Ticket introuvable")?;
    if !applies(&t)
        || t.status != "review"
        || t.related_task_id.as_deref() != Some(task)
        || t.description != brief
    {
        return Err("Le ticket ou la tâche de revue a changé.".into());
    }
    revision(root, &t)
}
fn complete(v: &Value) -> bool {
    let Some(checks) = v["checks"].as_array() else {
        return false;
    };
    v["errors"].as_array().is_some_and(Vec::is_empty)
        && v["views"].as_array().is_some_and(|a| {
            a.len() == 3
                && a.iter()
                    .all(|s| s.as_str().is_some_and(|s| !s.trim().is_empty()))
        })
        && v["unverifiedInput"] != true
        && v["lineEvidence"] != false
        && v.get("unsupported").is_none()
        && (if v["workflow"] == true {
            &["start","login","isolation","bounds","transitions","history","logout","restart","persistence","sqliteIntegrity"][..]
        } else { &[
            "start",
            "add",
            "second",
            "restart",
            "persistence",
            "sqliteIntegrity",
            "controls",
            "delete",
            "deletePersistence",
        ][..] })
        .iter()
        .all(|s| checks.iter().any(|c| c == *s))
        && v["required"]
            .as_array()
            .is_some_and(|r| r.iter().all(|s| checks.contains(s)))
}
pub(crate) fn record(
    root: &Path,
    id: &str,
    task: &str,
    brief: &str,
    expected: &str,
    observed: &Value,
    call: &str,
) -> Result<(), String> {
    let envelope: Value =
        serde_json::from_str(call.trim_start_matches("TOOL_JSON: ")).map_err(|e| e.to_string())?;
    let decision = &envelope["arguments"]["outcome"];
    let passed = decision == "approved" && complete(observed);
    if snapshot(root, id, task, brief)? != expected {
        return Err("Version modifiée pendant la revue. Refaire les contrôles.".into());
    }
    super::studio_append_ticket_event(
        root,
        id,
        EVENT,
        "daemon",
        Some(
            json!({"task":task,"revision":expected,"passed":passed,"decision":decision,"checks":observed["checks"],"required":observed["required"],"errors":observed["errors"]}),
        ),
    )?;
    if decision == "approved" && !passed {
        return Err("Preuves fonctionnelles incomplètes. Aucune approbation.".into());
    }
    Ok(())
}
pub(super) fn guard(
    root: &Path,
    old: &StudioTicket,
    next: &StudioTicket,
    events: &[StudioTicketEvent],
) -> Result<(), String> {
    if !applies(old) && !applies(next) {
        return Ok(());
    }
    let proof = events
        .iter()
        .rev()
        .find(|e| e.ticket_id == old.id && e.event_type == EVENT && e.actor == "daemon")
        .and_then(|e| e.payload.as_ref());
    if old.status == "review"
        && next.status == "done"
        && next.review_outcome.as_deref() == Some("approved")
        && old.related_task_id.is_some()
        && old.related_task_id == next.related_task_id
        && proof.is_some_and(|p| {
            p["passed"] == true
                && p["decision"] == "approved"
                && p["task"].as_str() == old.related_task_id.as_deref()
                && revision(root, next).is_ok_and(|r| p["revision"] == r)
        })
    {
        Ok(())
    } else {
        Err("Approbation refusée : contrôle fonctionnel absent, incomplet ou périmé pour cette version.".into())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn observation() -> Value {
        json!({"checks":["start","add","second","restart","persistence","sqliteIntegrity","controls","delete","deletePersistence","unique"],"required":["unique"],"views":["A","A B","B"],"errors":[]})
    }
    #[test]
    fn fail_closed_for_partial_and_contradictory_evidence() {
        let baseline = observation();
        assert!(complete(&baseline));
        for (field, val) in [
            ("required", json!(["missing"])),
            ("errors", json!(["broken"])),
            ("lineEvidence", json!(false)),
            ("views", json!(["one"])),
            ("unverifiedInput", json!(true)),
            ("checks", json!(["unique"])),
        ] {
            let mut v = baseline.clone();
            v[field] = val;
            assert!(!complete(&v), "{field}");
        }
    }
    #[test]
    fn only_a_current_review_can_close_the_ticket() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for path in ["server.mjs", "smoke.test.mjs", "package.json"] {
            fs::write(root.join(path), "original").unwrap()
        }
        let t:StudioTicket=serde_json::from_value(json!({"id":"t","title":"q","description":"brief","project_id":"p","requested_by":"user","assigned_agent":"studio_fullstack","review_agent":"studio_reviewer","status":"review","creation_key":"bootstrap:node-sqlite","created_at":"now","updated_at":"now","related_task_id":"r"})).unwrap();
        let mut next = t.clone();
        next.status = "done".into();
        next.review_outcome = Some("approved".into());
        let mut event = StudioTicketEvent {
            id: "e".into(),
            ticket_id: "t".into(),
            event_type: EVENT.into(),
            actor: "daemon".into(),
            at: "now".into(),
            payload: Some(
                json!({"task":"r","revision":revision(root,&t).unwrap(),"passed":true,"decision":"approved"}),
            ),
        };
        assert!(guard(root, &t, &next, &[]).is_err());
        let valid = vec![event.clone()];
        assert!(guard(root, &t, &next, &valid).is_ok());
        for file in ["server.mjs", "smoke.test.mjs", "package.json"] {
            fs::write(root.join(file), "changed").unwrap();
            assert!(guard(root, &t, &next, &valid).is_err());
            fs::write(root.join(file), "original").unwrap();
        }
        let mut changed = next.clone();
        changed.description.push('!');
        assert!(guard(root, &t, &changed, &valid).is_err());
        changed = next.clone();
        changed.related_task_id = Some("other".into());
        assert!(guard(root, &t, &changed, &valid).is_err());
        event.payload.as_mut().unwrap()["passed"] = json!(false);
        assert!(guard(root, &t, &next, &[valid[0].clone(), event]).is_err());
    }
    #[test]
    fn store_refuses_unverified_direct_closure_and_rechecks_after_recording() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for path in ["server.mjs", "smoke.test.mjs", "package.json"] {
            fs::write(root.join(path), "original").unwrap()
        }
        let t:StudioTicket=serde_json::from_value(json!({"id":"t","title":"q","description":"brief","project_id":"p","requested_by":"user","assigned_agent":"studio_fullstack","review_agent":"studio_reviewer","status":"review","creation_key":"bootstrap:node-sqlite","created_at":"now","updated_at":"now","related_task_id":"r"})).unwrap();
        super::super::studio_upsert_ticket(root, t.clone()).unwrap();
        let mut next = t.clone();
        next.status = "done".into();
        next.review_outcome = Some("approved".into());
        assert!(super::super::studio_upsert_ticket(root, next.clone()).is_err());
        let rev = snapshot(root, "t", "r", "brief").unwrap();
        let call = r#"TOOL_JSON: {"arguments":{"outcome":"approved"}}"#;
        assert!(record(root, "t", "r", "brief", &rev, &json!({}), call).is_err());
        assert!(super::super::studio_upsert_ticket(root, next.clone()).is_err());
        record(root, "t", "r", "brief", &rev, &observation(), call).unwrap();
        fs::write(root.join("server.mjs"), "drift").unwrap();
        assert!(super::super::studio_upsert_ticket(root, next.clone()).is_err());
        fs::write(root.join("server.mjs"), "original").unwrap();
        super::super::studio_upsert_ticket(root, next).unwrap();
        assert_eq!(
            super::super::studio_get_ticket(root, "t").unwrap().status,
            "done"
        );
    }
}
