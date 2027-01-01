//! Plugin hook bus: dispatch daemon lifecycle events to opted-in WASM plugins.

use crate::plugins::ReputationStore;
use akasha_plugin_api::{PluginError, PluginManifest};
use akasha_plugin_host::WasmPlugin;
use std::path::Path;

fn hook_payload(event_name: &str, payload_json: &str) -> String {
    let payload_value = serde_json::from_str::<serde_json::Value>(payload_json)
        .unwrap_or_else(|_| serde_json::json!({ "raw": payload_json }));
    serde_json::json!({
        "event_name": event_name,
        "payload": payload_value,
    })
    .to_string()
}

/// Dispatch one hook event to all enabled plugins that subscribe via `manifest.hook_events`.
pub fn dispatch_hook_event(data_dir: &Path, event_name: &str, payload_json: &str) {
    if cfg!(feature="consumer-beta") {return;}
    let plugins_dir = data_dir.join("plugins");
    if !plugins_dir.is_dir() {
        return;
    }
    let state = match crate::plugins::state::PluginStateStore::open(data_dir) {
        Ok(v) => v,
        Err(_) => return,
    };
    let rep = match ReputationStore::open(data_dir) {
        Ok(v) => v,
        Err(_) => return,
    };
    let input = hook_payload(event_name, payload_json);
    let read_dir = match std::fs::read_dir(&plugins_dir) {
        Ok(rd) => rd,
        Err(_) => return,
    };
    for entry in read_dir.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let mut manifest: Option<PluginManifest> = None;
        for name in ["manifest.toml", "manifest.json"] {
            let p = dir.join(name);
            if !p.is_file() {
                continue;
            }
            manifest = PluginManifest::load_from_path(&p).ok();
            if manifest.is_some() {
                break;
            }
        }
        let Some(manifest) = manifest else {
            continue;
        };
        if state.is_disabled(&manifest.id) || rep.is_disabled(&manifest.id) {
            continue;
        }
        if !manifest
            .hook_events
            .iter()
            .any(|e| e.eq_ignore_ascii_case(event_name))
        {
            continue;
        }
        let wasm_path = manifest
            .wasm_path
            .as_ref()
            .map(|p| dir.join(p))
            .unwrap_or_else(|| dir.join("plugin.wasm"));
        let Ok(wasm) = WasmPlugin::load(&wasm_path) else {
            continue;
        };
        let wasm = wasm.with_manifest(manifest.clone());
        run_hook(&rep, &manifest.id, || wasm.run(&input));
    }
}

fn run_hook(
    reputation: &ReputationStore,
    plugin_id: &str,
    run: impl FnOnce() -> Result<String, PluginError>,
) {
    // Guest output, errors and synchronous host diagnostics can all echo
    // hook input. Keep the outcome for reputation, never the guest's text.
    match tracing::dispatcher::with_default(&tracing::Dispatch::none(), run) {
        Ok(_) => {
            reputation.record_success(plugin_id);
            tracing::debug!("plugin hook dispatched");
        }
        Err(error) => {
            let crashed = matches!(error, PluginError::Crashed);
            if crashed {
                reputation.record_crash(plugin_id);
            } else {
                reputation.record_failure(plugin_id);
            }
            tracing::warn!(crashed, "plugin hook dispatch failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_outcomes_keep_reputation_without_logging_guest_or_error_text() {
        let dir = tempfile::tempdir().unwrap();
        let reputation = ReputationStore::open(dir.path()).unwrap();
        let path = dir.path().join("trace.log");
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(std::fs::File::create(&path).unwrap())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            run_hook(&reputation, "plugin", || {
                tracing::warn!("HOST_619");
                Ok("OUTPUT_842".into())
            });
            run_hook(&reputation, "plugin", || {
                Err(PluginError::Message("ERROR_608".into()))
            });
            run_hook(&reputation, "plugin", || Err(PluginError::Crashed));
        });
        let log = std::fs::read_to_string(path).unwrap();
        assert_eq!(log.matches("plugin hook dispatch failed").count(), 2);
        for token in ["HOST_619", "OUTPUT_842", "ERROR_608"] {
            assert!(!log.contains(token));
        }
        assert_eq!(reputation.score("plugin"), 75);
    }
}
