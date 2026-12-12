//! Expert-only configuration and local runtime slot for the Composio MCP relay.

use crate::composio_relay::{self, Relay, SERVER};
use crate::mcp_runtime::{mcp_namespaced_tool, DiscoveredTool};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use tokio::sync::Mutex;
use zeroize::Zeroizing;

#[derive(Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    enabled: bool,
    repository: Option<String>,
    session_url: Option<String>,
    api_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Update {
    enabled: Option<bool>,
    repository: Option<String>,
    session_url: Option<String>,
    api_key: Option<String>,
    #[serde(default)]
    clear_credentials: bool,
}

impl Settings {
    fn ready(&self) -> bool {
        self.repository.is_some() && self.session_url.is_some() && self.api_key.is_some()
    }

    fn view(&self) -> Value {
        json!({
            "enabled": self.enabled,
            "ready": self.ready(),
            "repository": self.repository,
            "session_configured": self.session_url.is_some(),
            "key_configured": self.api_key.is_some(),
        })
    }

    fn apply(&self, update: Update) -> Result<Self, String> {
        let mut next = self.clone();
        if update.clear_credentials {
            if update.session_url.is_some()
                || update.api_key.is_some()
                || update.enabled == Some(true)
            {
                return Err("Cannot replace or enable credentials while clearing them".into());
            }
            next.enabled = false;
            next.session_url = None;
            next.api_key = None;
        }
        if let Some(repository) = update.repository {
            let repository = repository.trim();
            composio_relay::validate_repository(repository)?;
            next.repository = Some(repository.into());
        }
        if let Some(url) = update.session_url {
            let url = url.trim();
            composio_relay::validate_session_url(url)?;
            next.session_url = Some(url.into());
        }
        if let Some(key) = update.api_key {
            let key = key.trim();
            composio_relay::validate_project_key(key)?;
            next.api_key = Some(key.into());
        }
        if let Some(enabled) = update.enabled {
            next.enabled = enabled;
        }
        if next.enabled && !next.ready() {
            return Err(
                "A GitHub repository, a Composio MCP session URL and a project key are required"
                    .into(),
            );
        }
        Ok(next)
    }

    fn relay(&self, data_dir: &Path) -> Result<Option<Arc<AttachedRelay>>, String> {
        if !self.enabled {
            return Ok(None);
        }
        if !loopback_only() {
            return Err("Composio requires Akasha to listen on loopback only".into());
        }
        if crate::mcp::load_mcp_config(data_dir)?["mcpServers"]
            .get(SERVER)
            .is_some()
        {
            return Err("An existing MCP server already uses the name composio".into());
        }
        let repository = self
            .repository
            .as_deref()
            .ok_or("Missing GitHub repository")?;
        let session = self
            .session_url
            .as_deref()
            .ok_or("Missing Composio session URL")?;
        let key = self
            .api_key
            .as_deref()
            .ok_or("Missing Composio project key")?;
        Ok(Some(Arc::new(AttachedRelay {
            data_dir: data_dir.to_path_buf(),
            client: Mutex::new(Relay::new(session, key, repository)?),
        })))
    }
}

struct AttachedRelay {
    data_dir: PathBuf,
    client: Mutex<Relay>,
}

#[derive(Default)]
struct Runtime {
    settings: Settings,
    relay: Option<Arc<AttachedRelay>>,
}

impl Runtime {
    fn view(&self) -> Value {
        let mut view = self.settings.view();
        if self.settings.enabled && self.relay.is_none() {
            view["ready"] = json!(false);
        }
        view
    }
}

fn runtime() -> &'static RwLock<Runtime> {
    static RUNTIME: OnceLock<RwLock<Runtime>> = OnceLock::new();
    RUNTIME.get_or_init(RwLock::default)
}

fn storage_id(data_dir: &Path) -> String {
    let canonical = data_dir
        .canonicalize()
        .unwrap_or_else(|_| data_dir.to_path_buf());
    let digest = Sha256::digest(canonical.as_os_str().as_encoded_bytes());
    format!("composio-mcp-{}", hex::encode(digest))
}

pub(crate) fn loopback_only() -> bool {
    let bind = std::env::var("AKASHA_BIND").unwrap_or_else(|_| "127.0.0.1".into());
    bind == "localhost"
        || bind
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

pub(crate) fn restore(data_dir: &Path) {
    let Ok(value) = akasha_vault::device_secret_get(&storage_id(data_dir)) else {
        return;
    };
    let value = Zeroizing::new(value);
    let Ok(settings) = serde_json::from_str::<Settings>(&value) else {
        tracing::warn!("Composio settings could not be loaded");
        return;
    };
    let relay = settings.relay(data_dir).unwrap_or_else(|_| {
        tracing::warn!("Composio relay could not be enabled with the stored settings");
        None
    });
    if let Ok(mut state) = runtime().write() {
        *state = Runtime { settings, relay };
    }
}

pub(crate) fn view() -> Result<Value, String> {
    Ok(runtime()
        .read()
        .map_err(|_| "Composio settings unavailable")?
        .view())
}

pub(crate) fn update(
    data_dir: &Path,
    update: Update,
    stdio_conflict: bool,
) -> Result<Value, String> {
    let mut state = runtime()
        .write()
        .map_err(|_| "Composio settings unavailable")?;
    let next = state.settings.apply(update)?;
    if next.enabled && stdio_conflict {
        return Err("An attached stdio MCP server already uses the name composio".into());
    }
    if next != state.settings || (next.enabled && state.relay.is_none()) {
        let relay = next.relay(data_dir)?;
        let encoded = Zeroizing::new(
            serde_json::to_string(&next).map_err(|_| "Unable to encode Composio settings")?,
        );
        akasha_vault::device_secret_set(&storage_id(data_dir), &encoded)
            .map_err(|_| "Unable to save Composio settings in the OS credential store")?;
        *state = Runtime {
            settings: next,
            relay,
        };
    }
    Ok(state.view())
}

pub(crate) fn attached() -> bool {
    runtime().read().is_ok_and(|state| state.relay.is_some())
}

pub(crate) fn discovered_tools() -> Vec<DiscoveredTool> {
    if !attached() || std::env::var("AKASHA_MCP_TOOLS_ENABLED").as_deref() == Ok("0") {
        return Vec::new();
    }
    Relay::tools()
        .into_iter()
        .map(|item| {
            let tool = item["name"].as_str().expect("built-in MCP tool name");
            DiscoveredTool {
                name: mcp_namespaced_tool(SERVER, tool),
                server: SERVER.into(),
                tool: tool.into(),
                description: item["description"].as_str().unwrap_or_default().into(),
                input_schema: item["inputSchema"].clone(),
            }
        })
        .collect()
}

pub(crate) async fn call(tool: &str, arguments: Value) -> Result<Value, String> {
    if !loopback_only() || std::env::var("AKASHA_MCP_TOOLS_ENABLED").as_deref() == Ok("0") {
        return Err("Composio MCP relay unavailable".into());
    }
    let relay = runtime()
        .read()
        .map_err(|_| "Composio settings unavailable")?
        .relay
        .clone()
        .ok_or("Composio MCP relay is disabled")?;
    let mut client = relay.client.lock().await;
    if !runtime()
        .read()
        .map_err(|_| "Composio settings unavailable")?
        .relay
        .as_ref()
        .is_some_and(|active| Arc::ptr_eq(active, &relay))
    {
        return Err(
            "Composio MCP configuration changed; retry with the current configuration".into(),
        );
    }
    crate::mcp_runtime::check_current_policy(&relay.data_dir, SERVER, tool)?;
    let result = client.call(tool, arguments).await?;
    Ok(json!({"jsonrpc": "2.0", "result": result}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch(settings: &Settings, payload: Value) -> Result<Settings, String> {
        settings.apply(serde_json::from_value(payload).unwrap())
    }

    #[test]
    fn default_and_incomplete_settings_cannot_enable_relay() {
        let settings = Settings::default();
        assert_eq!(settings.view()["enabled"], false);
        assert_eq!(settings.view()["ready"], false);
        assert!(settings.relay(Path::new(".")).unwrap().is_none());
        assert!(patch(&settings, json!({"enabled": true})).is_err());
    }

    #[test]
    fn settings_mask_secrets_and_clearing_also_disables_relay() {
        let settings = Settings {
            enabled: true,
            repository: Some("owner/repo".into()),
            session_url: Some("secret session".into()),
            api_key: Some("secret key".into()),
        };
        let view = settings.view();
        assert!(!view.to_string().contains("secret"));
        assert_eq!(view["key_configured"], true);
        assert!(patch(
            &settings,
            json!({"clear_credentials": true, "enabled": true})
        )
        .is_err());
        let cleared = patch(&settings, json!({"clear_credentials": true})).unwrap();
        assert!(!cleared.enabled && cleared.session_url.is_none() && cleared.api_key.is_none());
    }
}
