use crate::create_image_core::{self as core, Engine, ImageParams};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, State};
use tokio::sync::oneshot;

#[derive(Clone, Default, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
enum Job {
    #[default]
    Idle,
    Running,
    Cancelling,
    Finished {
        id: String,
    },
    Cancelled,
    Failed {
        code: String,
    },
}

#[derive(Default)]
pub struct CreateImage {
    inner: Mutex<(Job, Option<oneshot::Sender<()>>)>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Request {
    Snapshot,
    Generate { params: ImageParams },
    Cancel,
    Preview { id: String },
    SavePreset { name: String, params: ImageParams },
}

#[tauri::command]
pub async fn create_image(
    app: AppHandle,
    state: State<'_, Arc<CreateImage>>,
    request: Request,
) -> Result<Value, String> {
    let root = app
        .path()
        .app_local_data_dir()
        .map_err(|_| "storage_failed")?
        .join("create-image");
    let state = Arc::clone(state.inner());
    match request {
        Request::Snapshot => {
            let job = state.inner.lock().map_err(|_| "storage_failed")?.0.clone();
            Ok(json!({
                "available": Engine::configured().is_some(), "job": job,
                "history": core::history(&root), "presets": core::presets(&root),
            }))
        }
        Request::Generate { params } => {
            let params = params.validated(false)?;
            let engine = Engine::configured().ok_or("engine_not_configured")?;
            let (send, receive) = oneshot::channel();
            {
                let mut active = state.inner.lock().map_err(|_| "storage_failed")?;
                if matches!(active.0, Job::Running | Job::Cancelling) {
                    return Err("engine_busy".into());
                }
                *active = (Job::Running, Some(send));
            }
            tauri::async_runtime::spawn(async move {
                let next = match engine.generate(&root, params, receive).await {
                    Ok(record) => Job::Finished { id: record.id },
                    Err(code) if code == "cancelled" => Job::Cancelled,
                    Err(code) => Job::Failed { code },
                };
                if let Ok(mut active) = state.inner.lock() {
                    *active = (next, None);
                }
            });
            Ok(json!(null))
        }
        Request::Cancel => {
            let mut active = state.inner.lock().map_err(|_| "storage_failed")?;
            if let Some(send) = active.1.take() {
                if send.send(()).is_ok() {
                    active.0 = Job::Cancelling;
                }
            }
            Ok(json!(null))
        }
        Request::Preview { id } => {
            let bytes = core::preview(&root, &id)?;
            Ok(json!(
                base64::engine::general_purpose::STANDARD.encode(bytes)
            ))
        }
        Request::SavePreset { name, params } => {
            let _guard = state.inner.lock().map_err(|_| "storage_failed")?;
            core::save_preset(&root, name, params)?;
            Ok(json!(null))
        }
    }
}
