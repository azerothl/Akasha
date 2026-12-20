//! Only the standard Studio bootstrap may run unattended review checks.
//! The plan and the brief are data, never command arguments or source snippets.
use super::super::{
    argv_looks_safe, functional, studio_ops_semaphore, studio_project_verify_timeout_sec,
    studio_verification_argv, StudioTicket,
};
use serde_json::Value;
use std::{fs, io::Write, path::Path};

const SUITE: &str = concat!(
    include_str!("review_math.ts"),
    "\n",
    include_str!("review_probe.tsx")
);
type Check = Result<Option<String>, String>;

fn settings(root: &Path) -> Result<(u64, bool), String> {
    settings_for(root, "src/test/studio-startup.test.tsx")
}
fn settings_for(root: &Path, marker: &str) -> Result<(u64, bool), String> {
    let base = root.canonicalize().map_err(|e| e.to_string())?;
    for path in [
        base.join("package.json"),
        base.join("src").join("App.tsx"),
        base.join(marker),
    ] {
        if !path.is_file() || path.canonicalize().map_err(|e| e.to_string())? != path {
            return Err("Fichiers du projet Studio absents ou liés".into());
        }
    }
    let package: Value =
        serde_json::from_slice(&fs::read(base.join("package.json")).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let scripts = package["scripts"]
        .as_object()
        .ok_or("Scripts npm absents")?;
    if !studio_verification_argv(root)?.is_some_and(|v| v == ["npm", "run", "build"])
        || scripts.get("test").and_then(Value::as_str) != Some("vitest run")
        || scripts.get("build").and_then(Value::as_str) != Some("tsc --noEmit && vite build")
        || ["pretest", "posttest", "prebuild", "postbuild"]
            .iter()
            .any(|k| scripts.contains_key(*k))
    {
        return Err("Revue automatique réservée aux commandes standard de Code Studio".into());
    }
    // Same host default as command_ok. Never retry a container failure on the host.
    let metadata: Value = serde_json::from_slice(
        &fs::read(base.join(".akasha-studio.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let container = match metadata.get("containerized") {
        None => false,
        Some(v) => v.as_bool().ok_or("Mode conteneur Studio invalide")?,
    };
    Ok((studio_project_verify_timeout_sec(root), container))
}

// Only recheck the stock, locked frontend foundation, before product tests
// exist. Never turn a ticket string into a command or accept alternate hooks.
pub(super) fn stock_foundation(root: &Path) -> bool {
    let Ok(base) = root.canonicalize() else {
        return false;
    };
    let files = [
        (
            "package.json",
            include_str!("../studio_templates/vite-react-ts/package.json"),
        ),
        (
            "package-lock.json",
            include_str!("../studio_templates/vite-react-ts/package-lock.json"),
        ),
        (
            "tsconfig.json",
            include_str!("../studio_templates/vite-react-ts/tsconfig.json"),
        ),
        (
            "index.html",
            include_str!("../studio_templates/vite-react-ts/index.html"),
        ),
        (
            "src/main.tsx",
            include_str!("../studio_templates/vite-react-ts/main.tsx"),
        ),
        (
            "src/App.tsx",
            include_str!("../studio_templates/vite-react-ts/App.tsx"),
        ),
        (
            "vitest.config.ts",
            include_str!("../studio_templates/vite-react-ts/vitest.config.ts"),
        ),
        (
            "src/test/setup.ts",
            include_str!("../studio_templates/vite-react-ts/setup.ts"),
        ),
    ];
    files.iter().all(|(name, original)| {
        let path = base.join(name);
        path.canonicalize().is_ok_and(|p| p == path)
            && path
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= 2 * original.len() as u64)
            && fs::read_to_string(path)
                .is_ok_and(|s| s.replace("\r\n", "\n") == original.replace("\r\n", "\n"))
    }) && fs::read_dir(&base).is_ok_and(|entries| {
        entries.into_iter().all(|e| {
            e.is_ok_and(|e| {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                !(n.starts_with("vite.config.")
                    || n.starts_with("postcss.config.")
                    || n == ".npmrc")
            })
        })
    })
}

pub(super) async fn foundation_build(root: &Path, id: &str) -> Result<(), String> {
    let _permit = studio_ops_semaphore()
        .acquire()
        .await
        .map_err(|e| e.to_string())?;
    let (timeout, container) = settings_for(root, "STUDIO_SCAFFOLD.md")?;
    let argv = ["npm", "run", "build"].map(str::to_string);
    if !stock_foundation(root) || !argv_looks_safe(&argv) {
        return Err("Le socle a changé avant vérification.".into());
    }
    let (status, _, _) =
        functional::run_for_ticket(root, &argv, timeout, container, Some(id)).await?;
    if status != Some(0) {
        return Err("Compilation du socle non vérifiée. Aucune approbation.".into());
    }
    Ok(())
}

async fn execute(
    root: &Path,
    args: &[&str],
    ticket: Option<&str>,
) -> Result<(i32, String, String), String> {
    // Check again after each command, even when the previous build passed.
    let (timeout, container) = settings(root)?;
    let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    if !argv_looks_safe(&argv) {
        return Err("Commande de revue refusée".into());
    }
    let (status, out, err) =
        functional::run_for_ticket(root, &argv, timeout, container, ticket).await?;
    match status {
        Some(code @ 0..=2) => Ok((code, out, err)),
        _ => Err(format!(
            "Exécution Studio interrompue ou indisponible ({status:?})"
        )),
    }
}

fn bounded(text: &str) -> String {
    text.trim()
        .chars()
        .take(900)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn diagnosis(command: &str, out: &str, err: &str) -> Result<String, String> {
    // Do not turn a missing executable, test harness or runner dependency into
    // an alleged application defect. Prefer the actual compiler/assertion line.
    let lines = || out.lines().chain(err.lines()).map(str::trim);
    let tests_failed = lines().any(|l| l.contains("Tests") && l.contains("failed"));
    let useful = lines()
        .find(|line| {
            line.contains("error TS")
                || line.contains("AssertionError:")
                || line.contains("TestingLibraryElementError:")
                || line.contains("Transform failed")
                || line.contains("Failed to resolve import")
        })
        .or_else(|| {
            lines().find(|line| {
                line.starts_with("error during build")
                    || tests_failed && (line.starts_with("FAIL ") || line.contains("Error:"))
            })
        });
    let Some(line) = useful else {
        return Err(format!(
            "Échec de {command} sans diagnostic applicatif vérifié"
        ));
    };
    Ok(format!("{command} a échoué. {}", bounded(line)))
}

pub(super) async fn verify(root: &Path, ticket: &StudioTicket) -> Check {
    if !functional::needs_review_check(ticket) {
        return Err("Ticket hors du périmètre de la revue locale".into());
    }
    let _permit = studio_ops_semaphore()
        .acquire()
        .await
        .map_err(|e| e.to_string())?;
    let mut failures = Vec::new();
    for args in [&["npm", "run", "build"][..], &["npm", "test"][..]] {
        let (exit, out, err) = execute(root, args, Some(&ticket.id)).await?;
        if exit != 0 {
            failures.push(diagnosis(&args.join(" "), &out, &err)?);
        }
    }
    Ok((!failures.is_empty()).then(|| failures.join("\n")))
}

fn source(plan: &Value, brief: &str, token: &str) -> Result<String, String> {
    // Escape underscores in JSON strings so later placeholder substitutions
    // cannot rewrite user-controlled values containing reserved tokens.
    let literal = |v: &Value| {
        serde_json::to_string(v)
            .map(|s| {
                s.replace('_', r"\u005f")
                    .replace('<', r"\u003c")
                    .replace('\u{2028}', r"\u2028")
                    .replace('\u{2029}', r"\u2029")
            })
            .map_err(|e| e.to_string())
    };
    Ok(SUITE
        .replace("__RECEIPT__", token)
        .replace("__PLAN__", &literal(plan)?)
        .replace("__BRIEF__", &literal(&Value::String(brief.into()))?))
}

fn receipt(exit: i32, out: &str, token: &str) -> Check {
    let mut lines = out
        .lines()
        .map(str::trim)
        .filter_map(|s| s.strip_prefix(token));
    let payload = lines
        .next()
        .ok_or("Sonde de revue non exécutée ou sortie tronquée")?;
    if lines.next().is_some() {
        return Err("Résultats de revue ambigus".into());
    }
    if exit == 0 && payload.is_empty() {
        return Ok(None);
    }
    if exit == 1 {
        if let Some(message) = payload
            .strip_prefix('!')
            .and_then(|s| serde_json::from_str::<String>(s).ok())
        {
            let message = bounded(&message);
            if !message.trim().is_empty() {
                return Ok(Some(message));
            }
        }
    }
    Err("Résultat de la sonde de revue incohérent".into())
}

pub(super) async fn probe(root: &Path, plan: &Value, brief: &str) -> Check {
    let _permit = studio_ops_semaphore()
        .acquire()
        .await
        .map_err(|e| e.to_string())?;
    settings(root)?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let mut file = tempfile::Builder::new()
        .prefix("studio-review-")
        .suffix(".test.tsx")
        .tempfile_in(root.join("src"))
        .map_err(|e| e.to_string())?;
    file.write_all(source(plan, brief, &token)?.as_bytes())
        .map_err(|e| e.to_string())?;
    // Close the handle before Vitest opens it on Windows. The TempPath also
    // cleans up on cancellation and all error paths.
    let file = file.into_temp_path();
    let name = file
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Chemin de sonde invalide")?;
    let result = execute(
        root,
        &[
            "npm",
            "test",
            "--",
            "--reporter=verbose",
            "--disableConsoleIntercept",
            name,
        ],
        None,
    )
    .await;
    file.close().map_err(|e| e.to_string())?;
    let (exit, out, _) = result?;
    receipt(exit, &out, &token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_a_single_receipt_consistent_with_exit_status() {
        assert_eq!(receipt(0, "noise\nabc\n", "abc"), Ok(None));
        assert_eq!(
            receipt(1, "abc!\"4 attendu\"\n", "abc"),
            Ok(Some("4 attendu".into()))
        );
        for (exit, out) in [
            (0, ""),
            (1, "abc"),
            (0, "abc!\"non\""),
            (0, "abc\nabc"),
            (1, "abc!{}"),
        ] {
            assert!(receipt(exit, out, "abc").is_err());
        }
    }

    #[test]
    fn user_tokens_do_not_change_templates() {
        let s = source(
            &serde_json::json!({"row":["__BRIEF__"]}),
            "__RECEIPT__\";\n<>",
            "review_test_nonce",
        )
        .unwrap();
        assert_eq!(
            s.matches("review_test_nonce").count(),
            SUITE.matches("__RECEIPT__").count()
        );
        assert!(s.contains(r"\u005f\u005fBRIEF\u005f\u005f"));
        assert!(!s.contains("__RECEIPT__"));
    }
}

#[cfg(test)]
mod regression {
    use super::*;

    #[test]
    fn foundation_build_cannot_use_an_altered_manifest_or_extra_vite_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("src/test")).unwrap();
        let template =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/studio_templates/vite-react-ts");
        for file in [
            "package.json",
            "package-lock.json",
            "index.html",
            "tsconfig.json",
            "vitest.config.ts",
            "src/main.tsx",
            "src/App.tsx",
            "src/test/setup.ts",
        ] {
            fs::copy(
                template.join(Path::new(file).file_name().unwrap()),
                root.join(file),
            )
            .unwrap();
        }
        assert!(stock_foundation(root));
        fs::write(root.join("vite.config.mts"), "export default {}").unwrap();
        assert!(!stock_foundation(root));
        fs::remove_file(root.join("vite.config.mts")).unwrap();
        fs::write(root.join("package.json"), "{}").unwrap();
        assert!(!stock_foundation(root));
    }
    use serde_json::json;
    #[test]
    fn settings_exclude_script_hooks_skip_and_unknown_container_mode() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("src/test")).unwrap();
        let app = root.join("src/App.tsx");
        fs::write(&app, "export default 1").unwrap();
        fs::write(root.join("src/test/studio-startup.test.tsx"), "").unwrap();
        let package = root.join("package.json");
        let meta = root.join(".akasha-studio.json");
        let scripts = json!({"scripts":{"test":"vitest run","build":"tsc --noEmit && vite build"}});
        let metadata = json!({"id":"p","created_at":"","name":"example","containerized":true,"verify_timeout_sec":90});
        fs::write(&package, scripts.to_string()).unwrap();
        fs::write(&meta, metadata.to_string()).unwrap();
        assert_eq!(settings(root), Ok((90, true)));
        for hook in [
            "prebuild",
            "postbuild",
            "pretest",
            "posttest",
            "test",
            "build",
        ] {
            let mut altered = scripts.clone();
            altered["scripts"][hook] = json!("npm run any");
            fs::write(&package, altered.to_string()).unwrap();
            assert!(settings(root).is_err(), "{hook}");
        }
        fs::write(&package, scripts.to_string()).unwrap();
        for (field, val) in [
            ("verify_skip", json!(true)),
            ("containerized", json!("unknown")),
            ("verify_argv", json!(["npm", "install"])),
        ] {
            let mut altered = metadata.clone();
            altered[field] = val;
            fs::write(&meta, altered.to_string()).unwrap();
            assert!(settings(root).is_err(), "{field}");
        }
        fs::write(&meta, metadata.to_string()).unwrap();
        fs::remove_file(app).unwrap();
        assert!(settings(root).is_err());
    }

    #[test]
    fn infrastructure_failure_is_not_an_app_defect() {
        assert!(diagnosis("npm test", "", "Command not found").is_err());
        assert!(diagnosis("npm test", "", "Timeout").is_err());
        assert!(diagnosis(
            "npm test",
            "Tests 1 failed",
            "AssertionError: expected 4 to be 5"
        )
        .unwrap()
        .contains("expected 4"));
        assert!(
            diagnosis("npm run build", "App.tsx:2 error TS2322: typing", "")
                .unwrap()
                .contains("TS2322")
        );
    }
}
