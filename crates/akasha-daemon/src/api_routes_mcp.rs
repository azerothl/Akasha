//! MCP operator + runtime HTTP routes and lifecycle hooks summary.

use crate::api_http::json_response;
use std::path::Path;

/// Returns `Some(response)` when this module handled the route.
pub async fn handle_mcp_lifecycle_routes(
    method: &str,
    path_only: &str,
    body: Option<&[u8]>,
    data_dir: &Path,
) -> Option<String> {
    #[cfg(not(feature = "consumer-beta"))]
    if path_only == "/api/mcp/composio" || path_only.starts_with("/api/mcp/composio/") {
        return Some(handle_composio(method, path_only, body, data_dir).await);
    }
    if method == "GET" && path_only == "/api/mcp/status" {
        if let Some(cached) = crate::http_get_cache::cache_get_mcp_status() {
            return Some(json_response("200 OK", &cached));
        }
        let j = crate::mcp::mcp_operator_status(data_dir);
        let body = j.to_string();
        crate::http_get_cache::cache_put_mcp_status(&body);
        return Some(json_response("200 OK", &body));
    }

    if method == "GET" && path_only == "/api/mcp/runtime" {
        let j = crate::mcp_runtime::summary().await;
        return Some(json_response("200 OK", &j.to_string()));
    }
    if method == "GET" && path_only == "/api/mcp/runtime/sse" {
        let summary = crate::mcp_runtime::summary().await.to_string();
        return Some(format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\nAccess-Control-Allow-Origin: *\r\n\r\nevent: runtime\n\
data: {}\n\n",
            summary.replace('\n', "").replace('\r', "")
        ));
    }
    if method == "POST" && path_only == "/api/mcp/runtime/stdio/start" {
        let Some(b) = body.as_deref() else {
            return Some(json_response("400 Bad Request", r#"{"error":"body_required"}"#));
        };
        let v: serde_json::Value = match serde_json::from_slice(b) {
            Ok(v) => v,
            Err(_) => return Some(json_response("400 Bad Request", r#"{"error":"invalid_json"}"#)),
        };
        let server = v
            .get("server")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .unwrap_or("");
        if server.is_empty() {
            return Some(json_response(
                "400 Bad Request",
                r#"{"error":"missing_server","hint":"{\"server\":\"myMcpKey\"}"}"#,
            ));
        }
        match crate::mcp_runtime::start_stdio_server(data_dir, server).await {
            Ok(j) => return Some(json_response("200 OK", &j.to_string())),
            Err(e) => {
                return Some(json_response(
                    "500 Internal Server Error",
                    &serde_json::json!({"error":"mcp_stdio_start_failed","detail": e}).to_string(),
                ));
            }
        }
    }
    if method == "POST" && path_only == "/api/mcp/runtime/stdio/stop" {
        let j = crate::mcp_runtime::stop_stdio_server().await;
        return Some(json_response("200 OK", &j.to_string()));
    }
    if method == "POST" && path_only == "/api/mcp/runtime/tools/list" {
        match crate::mcp_runtime::tools_list().await {
            Ok(j) => return Some(json_response("200 OK", &j.to_string())),
            Err(e) => {
                return Some(json_response(
                    "500 Internal Server Error",
                    &serde_json::json!({"error":"mcp_tools_list_failed","detail":e}).to_string(),
                ));
            }
        }
    }
    if method == "POST" && path_only == "/api/mcp/runtime/brain/status" {
        use serde_json::json;
        let id = body
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
            .and_then(|value| uuid::Uuid::parse_str(value["proposal_id"].as_str()?).ok());
        let Some(id) = id else {
            return Some(json_response("400 Bad Request", r#"{"error":"invalid_proposal_id"}"#));
        };
        let response = crate::mcp_runtime::tools_call_on(
            Some(crate::mcp_runtime::BRAIN_PILOT_SERVER),
            "project_status",
            json!({"proposal_id": id}),
        ).await;
        return Some(match response {
            Ok(envelope) => json_response("200 OK", &envelope.to_string()),
            Err(detail) => json_response(
                "503 Service Unavailable",
                &json!({"error":"brain_unavailable","detail":detail}).to_string(),
            ),
        });
    }
    if method == "POST" && path_only == "/api/mcp/runtime/tools/call" {
        let Some(b) = body.as_deref() else {
            return Some(json_response("400 Bad Request", r#"{"error":"body_required"}"#));
        };
        let v: serde_json::Value = match serde_json::from_slice(b) {
            Ok(v) => v,
            Err(_) => return Some(json_response("400 Bad Request", r#"{"error":"invalid_json"}"#)),
        };
        let tool = v.get("name").and_then(|x| x.as_str()).unwrap_or("").trim();
        if tool.is_empty() {
            return Some(json_response("400 Bad Request", r#"{"error":"missing_name"}"#));
        }
        let args = v.get("arguments").cloned().unwrap_or(serde_json::json!({}));
        match crate::mcp_runtime::tools_call(tool, args).await {
            Ok(j) => return Some(json_response("200 OK", &j.to_string())),
            Err(e) => {
                return Some(json_response(
                    "500 Internal Server Error",
                    &serde_json::json!({"error":"mcp_tools_call_failed","detail":e}).to_string(),
                ));
            }
        }
    }
    if method == "GET" && path_only == "/api/mcp/runtime/oauth" {
        let j = crate::mcp_runtime::oauth_get(data_dir).await;
        return Some(json_response("200 OK", &j.to_string()));
    }
    if method == "POST" && path_only == "/api/mcp/runtime/oauth" {
        let Some(b) = body.as_deref() else {
            return Some(json_response("400 Bad Request", r#"{"error":"body_required"}"#));
        };
        let v: serde_json::Value = match serde_json::from_slice(b) {
            Ok(v) => v,
            Err(_) => return Some(json_response("400 Bad Request", r#"{"error":"invalid_json"}"#)),
        };
        match crate::mcp_runtime::oauth_put(data_dir, &v).await {
            Ok(j) => return Some(json_response("200 OK", &j.to_string())),
            Err(e) => {
                return Some(json_response(
                    "500 Internal Server Error",
                    &serde_json::json!({"error":"mcp_oauth_state_write_failed","detail":e}).to_string(),
                ));
            }
        }
    }

    if method == "GET" && path_only == "/api/lifecycle/hooks" {
        if let Some(cached) = crate::http_get_cache::cache_get_lifecycle_hooks() {
            return Some(json_response("200 OK", &cached));
        }
        let j = crate::lifecycle_hooks::lifecycle_hooks_summary(data_dir);
        let body = j.to_string();
        crate::http_get_cache::cache_put_lifecycle_hooks(&body);
        return Some(json_response("200 OK", &body));
    }

    None
}

#[cfg(not(feature = "consumer-beta"))]
async fn handle_composio(method: &str, path: &str, body: Option<&[u8]>, data_dir: &Path) -> String {
    use crate::{composio_config, composio_relay, mcp_runtime};
    use serde_json::{json, Value};

    let response = |status, value: Value| json_response(status, &value.to_string());
    if !composio_config::loopback_only() {
        return response(
            "403 Forbidden",
            json!({"error":"composio_requires_loopback"}),
        );
    }
    let result = match (method, path) {
        ("GET", "/api/mcp/composio") => composio_config::view(),
        ("POST", "/api/mcp/composio") => {
            let Ok(update) = serde_json::from_slice(body.unwrap_or_default()) else {
                return response(
                    "400 Bad Request",
                    json!({"error":"invalid_composio_settings"}),
                );
            };
            mcp_runtime::configure_composio(data_dir, update).await
        }
        ("GET", "/api/mcp/composio/tools/list") => {
            let tools: Vec<_> = composio_config::discovered_tools().into_iter()
                .filter(|tool| mcp_runtime::check_current_policy(data_dir, composio_relay::SERVER, &tool.tool).is_ok())
                .map(|tool| json!({"name":tool.tool, "description":tool.description, "inputSchema":tool.input_schema}))
                .collect();
            Ok(json!({"jsonrpc":"2.0", "result":{"tools":tools}}))
        }
        ("POST", "/api/mcp/composio/tools/call") => {
            let Ok(value) = serde_json::from_slice::<Value>(body.unwrap_or_default()) else {
                return response("400 Bad Request", json!({"error":"invalid_json"}));
            };
            let Some(name) = value.get("name").and_then(Value::as_str) else {
                return response("400 Bad Request", json!({"error":"missing_name"}));
            };
            let descriptor = composio_config::discovered_tools()
                .into_iter()
                .find(|tool| tool.tool == name);
            let Some(descriptor) = descriptor else {
                return response(
                    "403 Forbidden",
                    json!({"error":"composio_tool_unavailable"}),
                );
            };
            if let Err(detail) =
                mcp_runtime::check_current_policy(data_dir, composio_relay::SERVER, name)
            {
                return response(
                    "403 Forbidden",
                    json!({"error":"composio_tool_denied", "detail":detail}),
                );
            }
            let arguments = value.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match mcp_runtime::validate_arguments(&descriptor, &arguments) {
                Ok(()) => composio_config::call(name, arguments).await,
                Err(error) => Err(error),
            }
        }
        _ => return response("404 Not Found", json!({"error":"not_found"})),
    };
    match result {
        Ok(value) => response("200 OK", value),
        Err(detail) => response(
            "400 Bad Request",
            json!({"error":"composio_request_failed", "detail":detail}),
        ),
    }
}

#[cfg(all(test, not(feature = "consumer-beta")))]
mod composio_routes_tests {
    use super::*;

    #[tokio::test]
    async fn composio_defaults_to_disabled_and_refuses_unavailable_tools() {
        let dir = tempfile::tempdir().unwrap();
        let request =
            |method, path, body| handle_mcp_lifecycle_routes(method, path, body, dir.path());
        let settings = request("GET", "/api/mcp/composio", None).await.unwrap();
        assert!(settings.starts_with("HTTP/1.1 200 OK"));
        assert!(settings.contains(r#""enabled":false"#));
        let catalogue = request("GET", "/api/mcp/composio/tools/list", None)
            .await
            .unwrap();
        assert!(catalogue.contains(r#""tools":[]"#));
        let missing_credentials =
            request("POST", "/api/mcp/composio", Some(br#"{"enabled":true}"#))
                .await
                .unwrap();
        assert!(missing_credentials.starts_with("HTTP/1.1 400 Bad Request"));
        let denied = request(
            "POST",
            "/api/mcp/composio/tools/call",
            Some(br#"{"name":"create_issue"}"#),
        )
        .await
        .unwrap();
        assert!(denied.starts_with("HTTP/1.1 403 Forbidden"));
    }
}
