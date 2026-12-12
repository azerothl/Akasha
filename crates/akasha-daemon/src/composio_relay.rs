//! Built-in, read-only MCP relay for a Composio GitHub session.

use reqwest::header::{HeaderValue, ACCEPT, CONTENT_TYPE};
use reqwest::{Client, Response};
use serde_json::{json, Value};
use std::time::Duration;
use url::Url;

pub(crate) const SERVER: &str = "composio";
const LIST: &str = "list_issues";
const GET: &str = "get_issue";
const REMOTE_LIST: &str = "GITHUB_LIST_REPOSITORY_ISSUES";
const REMOTE_GET: &str = "GITHUB_GET_AN_ISSUE";
const HOST: &str = "backend.composio.dev";
const SESSION_HEADER: &str = "mcp-session-id";
const PROTOCOL_HEADER: &str = "mcp-protocol-version";
const PROTOCOL: &str = "2025-06-18";
const MAX_REPLY_BYTES: usize = 2 * 1024 * 1024;
const INVALID_REPLY: &str = "Invalid response from the Composio MCP session";
const UPSTREAM_DENIAL: &str = "Composio refused access or the GitHub tool failed";

pub(crate) struct Relay {
    endpoint: Url,
    client: Client,
    key: HeaderValue,
    owner: String,
    repo: String,
    session_id: Option<HeaderValue>,
    protocol: Option<String>,
    initialized: bool,
    next_id: u64,
}

impl Relay {
    pub(crate) fn new(session_url: &str, api_key: &str, repository: &str) -> Result<Self, String> {
        let endpoint = validate_endpoint(session_url)?;
        let (owner, repo) = repository_parts(repository)?;
        let key = project_key_header(api_key)?;
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .https_only(true)
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| "Could not initialize the Composio MCP client")?;
        Ok(Self {
            endpoint,
            client,
            key,
            owner: owner.to_owned(),
            repo: repo.to_owned(),
            session_id: None,
            protocol: None,
            initialized: false,
            next_id: 1,
        })
    }

    pub(crate) fn tools() -> Vec<Value> {
        vec![
            json!({
                "name": LIST,
                "description": "List GitHub issues in the repository configured for Composio. Use get_issue for the issue body.",
                "inputSchema": {
                    "type": "object", "additionalProperties": false,
                    "properties": {
                        "state": {"type": "string", "enum": ["open", "closed", "all"], "default": "all"},
                        "page": {"type": "integer", "minimum": 1, "maximum": u32::MAX, "default": 1},
                        "per_page": {"type": "integer", "minimum": 1, "maximum": 100, "default": 30}
                    }
                },
                "annotations": {"readOnlyHint": true}
            }),
            json!({
                "name": GET,
                "description": "Read a GitHub issue by number in the repository configured for Composio.",
                "inputSchema": {
                    "type": "object", "additionalProperties": false,
                    "required": ["issue_number"],
                    "properties": {"issue_number": {"type": "integer", "minimum": 1, "maximum": u32::MAX}}
                },
                "annotations": {"readOnlyHint": true}
            }),
        ]
    }

    pub(crate) async fn call(&mut self, tool: &str, arguments: Value) -> Result<Value, String> {
        let (remote_name, remote_args) = remote_call(tool, &arguments, &self.owner, &self.repo)?;
        let request = async {
            if !self.initialized {
                self.initialize().await?;
            }
            self.exchange(
                "tools/call",
                json!({"name": remote_name, "arguments": remote_args}),
                false,
            )
            .await
        };
        let reply = match tokio::time::timeout(Duration::from_secs(45), request).await {
            Ok(Ok(reply)) => reply,
            failed => {
                self.initialized = false;
                self.session_id = None;
                self.protocol = None;
                return match failed {
                    Ok(Err(error)) => Err(error),
                    _ => Err("Composio MCP request timed out".into()),
                };
            }
        };
        issue_result(reply, tool, &remote_args, &self.owner, &self.repo)
    }

    async fn initialize(&mut self) -> Result<(), String> {
        let init = self.exchange("initialize", json!({
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": "akasha-composio-relay", "version": env!("CARGO_PKG_VERSION")}
        }), false).await?;
        let protocol = init["protocolVersion"].as_str().ok_or(INVALID_REPLY)?;
        if !matches!(
            protocol,
            "2024-11-05" | "2025-03-26" | PROTOCOL | "2025-11-25"
        ) {
            return Err("Unsupported Composio MCP protocol version".into());
        }
        self.protocol = Some(protocol.to_owned());
        self.exchange("notifications/initialized", json!({}), true)
            .await?;
        self.initialized = true;
        Ok(())
    }

    async fn exchange(
        &mut self,
        method: &str,
        params: Value,
        notification: bool,
    ) -> Result<Value, String> {
        let mut message = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        let id = self.next_id;
        if !notification {
            self.next_id += 1;
            message["id"] = json!(id);
        }
        let mut request = self
            .client
            .post(self.endpoint.clone())
            .header(ACCEPT, "application/json, text/event-stream")
            .header("x-api-key", self.key.clone());
        if let Some(session_id) = &self.session_id {
            request = request.header(SESSION_HEADER, session_id.clone());
        }
        if let Some(protocol) = &self.protocol {
            request = request.header(PROTOCOL_HEADER, protocol.as_str());
        }
        let response = request
            .json(&message)
            .send()
            .await
            .map_err(|_| "Could not reach the Composio MCP session")?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!(
                "Composio MCP session returned HTTP {}",
                status.as_u16()
            ));
        }
        if method == "initialize" {
            self.session_id = response
                .headers()
                .get(SESSION_HEADER)
                .cloned()
                .map(|mut header| {
                    header.set_sensitive(true);
                    header
                });
        }
        if notification {
            return Ok(Value::Null);
        }
        let reply = read_reply(response, id).await?;
        if reply.get("error").is_some() {
            return Err(UPSTREAM_DENIAL.into());
        }
        reply
            .get("result")
            .filter(|result| result.is_object())
            .cloned()
            .ok_or_else(|| INVALID_REPLY.into())
    }
}

pub(crate) fn validate_session_url(session_url: &str) -> Result<(), String> {
    validate_endpoint(session_url).map(|_| ())
}

pub(crate) fn validate_repository(repository: &str) -> Result<(), String> {
    repository_parts(repository).map(|_| ())
}

pub(crate) fn validate_project_key(value: &str) -> Result<(), String> {
    project_key_header(value).map(|_| ())
}

fn validate_endpoint(input: &str) -> Result<Url, String> {
    const ERROR: &str = "Expected a Composio session MCP URL on https://backend.composio.dev";
    let url = Url::parse(input).map_err(|_| ERROR)?;
    if url.scheme() != "https"
        || url.host_str() != Some(HOST)
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || input.contains('@')
    {
        return Err(ERROR.into());
    }
    // Pin both the origin and the MCP session path. Do not send the key to other Composio routes.
    let path: Vec<_> = url
        .path()
        .trim_end_matches('/')
        .split('/')
        .skip(1)
        .collect();
    let session = match path.as_slice() {
        ["tool_router", "v3" | "v3.1", id, "mcp"]
        | ["api", "v3" | "v3.1", "tool_router", id, "mcp"]
        | ["api", "v3" | "v3.1", "tool_router", "session", id, "mcp"] => *id,
        _ => return Err(ERROR.into()),
    };
    if !session.strip_prefix("trs_").is_some_and(|id| {
        !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    }) {
        return Err(ERROR.into());
    }
    Ok(url)
}

fn repository_parts(repository: &str) -> Result<(&str, &str), String> {
    const ERROR: &str = "Expected a GitHub repository as owner/repository";
    let (owner, repo) = repository.split_once('/').ok_or(ERROR)?;
    if owner.len() > 39
        || !owner
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !owner
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !owner
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        || repo.len() > 100
        || matches!(repo, "" | "." | "..")
        || !repo
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(ERROR.into());
    }
    Ok((owner, repo))
}

fn project_key_header(value: &str) -> Result<HeaderValue, String> {
    const ERROR: &str = "Expected a Composio project API key";
    if value.is_empty()
        || value.len() > 4096
        || value.starts_with("uak_")
        || value.starts_with("oak_")
        || !value.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(ERROR.into());
    }
    let mut key = HeaderValue::from_str(value).map_err(|_| ERROR)?;
    key.set_sensitive(true);
    Ok(key)
}

fn remote_call(
    tool: &str,
    arguments: &Value,
    owner: &str,
    repo: &str,
) -> Result<(&'static str, Value), String> {
    let args = arguments
        .as_object()
        .ok_or("Expected a Composio tool argument object")?;
    let bounded_number = |key, default: Option<u64>, max| match args.get(key) {
        None => default.ok_or("A required issue number is missing"),
        Some(value) => value
            .as_u64()
            .filter(|n| (1..=max).contains(n))
            .ok_or("An issue or pagination number is out of bounds"),
    };
    let mut forwarded = json!({ "owner": owner, "repo": repo });
    let name = match tool {
        LIST if args
            .keys()
            .all(|key| matches!(key.as_str(), "state" | "page" | "per_page")) =>
        {
            let state = match args.get("state") {
                None => "all",
                Some(value) => value
                    .as_str()
                    .filter(|state| matches!(*state, "open" | "closed" | "all"))
                    .ok_or("Invalid issue state")?,
            };
            forwarded["state"] = json!(state);
            forwarded["page"] = json!(bounded_number("page", Some(1), u32::MAX as u64)?);
            forwarded["per_page"] = json!(bounded_number("per_page", Some(30), 100)?);
            REMOTE_LIST
        }
        GET if args.keys().all(|key| key == "issue_number") => {
            forwarded["issue_number"] =
                json!(bounded_number("issue_number", None, u32::MAX as u64)?);
            REMOTE_GET
        }
        LIST | GET => return Err("Unexpected Composio issue arguments".into()),
        _ => return Err("Tool denied by the read-only Composio relay".into()),
    };
    Ok((name, forwarded))
}

async fn read_reply(mut response: Response, id: u64) -> Result<Value, String> {
    let mime = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|header| header.to_str().ok())
        .and_then(|header| header.split(';').next())
        .map(str::trim);
    let sse = match mime {
        Some("text/event-stream") => true,
        Some("application/json") => false,
        _ => return Err(INVALID_REPLY.into()),
    };
    let mut buffer = Vec::new();
    let mut event = SseEvent::default();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Composio MCP response interrupted")?
    {
        if buffer.len() + chunk.len() > MAX_REPLY_BYTES {
            return Err("Composio response exceeded 2 MiB".into());
        }
        buffer.extend_from_slice(&chunk);
        if sse {
            if let Some(reply) = event.accept(&buffer, id)? {
                return Ok(reply);
            }
        }
    }
    if sse {
        return Err(INVALID_REPLY.into());
    }
    let reply: Value = serde_json::from_slice(&buffer).map_err(|_| INVALID_REPLY)?;
    if matching_reply(&reply, id) {
        Ok(reply)
    } else {
        Err(INVALID_REPLY.into())
    }
}

fn matching_reply(reply: &Value, id: u64) -> bool {
    reply["jsonrpc"] == "2.0" && reply["id"].as_u64() == Some(id) && reply.get("method").is_none()
}

#[derive(Default)]
struct SseEvent {
    line_start: usize,
    scanned: usize,
    data: Vec<u8>,
}

impl SseEvent {
    fn accept(&mut self, stream: &[u8], id: u64) -> Result<Option<Value>, String> {
        for (index, _) in stream
            .iter()
            .enumerate()
            .skip(self.scanned)
            .filter(|(_, byte)| **byte == b'\n')
        {
            let line = &stream[self.line_start..index];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            self.line_start = index + 1;
            if line.is_empty() && !self.data.is_empty() {
                let reply: Value = serde_json::from_slice(&self.data).map_err(|_| INVALID_REPLY)?;
                self.data.clear();
                if matching_reply(&reply, id) {
                    return Ok(Some(reply));
                }
            }
            if let Some(data) = line.strip_prefix(b"data:") {
                self.data
                    .extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
                self.data.push(b'\n');
            }
        }
        self.scanned = stream.len();
        Ok(None)
    }
}

fn issue_result(
    reply: Value,
    tool: &str,
    forwarded: &Value,
    owner: &str,
    repo: &str,
) -> Result<Value, String> {
    if reply["isError"] == true {
        return Err(UPSTREAM_DENIAL.into());
    }
    let mut issues = Vec::new();
    let mut seen_list = false;
    if let Some(payload) = reply.get("structuredContent") {
        read_issues(payload, owner, repo, &mut issues, &mut seen_list, 0)?;
    }
    if issues.is_empty() && (tool == GET || !seen_list) {
        let contents = reply["content"].as_array().ok_or(INVALID_REPLY)?;
        for entry in contents {
            if entry["type"] != "text" {
                continue;
            }
            if let Some(payload) = entry["text"]
                .as_str()
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
            {
                read_issues(&payload, owner, repo, &mut issues, &mut seen_list, 0)?;
            }
        }
    }
    let limit = |text: &Value, maximum| {
        text.as_str()
            .map(|text| text.chars().take(maximum).collect::<String>())
    };
    let summary = |issue: &Value| {
        json!({
            "number": issue["number"],
            "title": limit(&issue["title"], 512),
            "state": issue["state"].as_str().filter(|state| matches!(*state, "open" | "closed")),
            "url": issue["html_url"],
        })
    };
    let output = if tool == GET {
        let issue = issues
            .iter()
            .find(|issue| issue["number"] == forwarded["issue_number"])
            .ok_or(INVALID_REPLY)?;
        let mut output = summary(issue);
        let body = issue["body"].as_str();
        output["body"] = json!(limit(&issue["body"], 24_000));
        output["body_truncated"] =
            json!(body.is_some_and(|text| text.chars().nth(24_000).is_some()));
        output
    } else {
        if !seen_list {
            return Err(INVALID_REPLY.into());
        }
        let count = forwarded["per_page"].as_u64().unwrap_or(30) as usize;
        json!({"issues": issues.iter().take(count).map(summary).collect::<Vec<_>>(), "page": forwarded["page"], "per_page": count})
    };
    Ok(
        json!({ "structuredContent": output, "content": [{"type": "text", "text": output.to_string()}] }),
    )
}

fn read_issues(
    value: &Value,
    owner: &str,
    repo: &str,
    issues: &mut Vec<Value>,
    seen_list: &mut bool,
    depth: usize,
) -> Result<(), String> {
    if depth > 12 {
        return Err(INVALID_REPLY.into());
    }
    if let Some(items) = value.as_array() {
        if items
            .iter()
            .all(|item| item["number"].is_u64() && item["html_url"].is_string())
        {
            *seen_list = true;
        }
        for item in items {
            read_issues(item, owner, repo, issues, seen_list, depth + 1)?;
        }
    } else if value.is_object() {
        if value["successful"] == false
            || value["success"] == false
            || value["isError"] == true
            || value.get("error").is_some_and(|error| !error.is_null())
        {
            return Err(UPSTREAM_DENIAL.into());
        }
        if let Some(number) = value["number"].as_u64() {
            let expected = format!("https://github.com/{owner}/{repo}/issues/{number}");
            if number > 0
                && value["pull_request"].is_null()
                && value["html_url"]
                    .as_str()
                    .is_some_and(|url| url.eq_ignore_ascii_case(&expected))
            {
                issues.push(value.clone());
            }
            return Ok(());
        }
        for key in [
            "data",
            "details",
            "issue",
            "issues",
            "items",
            "result",
            "results",
            "output",
            "response",
            "response_data",
            "responseData",
        ] {
            if let Some(child) = value.get(key) {
                read_issues(child, owner, repo, issues, seen_list, depth + 1)?;
            }
        }
    } else if let Some(text) = value
        .as_str()
        .filter(|text| text.trim_start().starts_with(['{', '[']))
    {
        if let Ok(nested) = serde_json::from_str::<Value>(text) {
            read_issues(&nested, owner, repo, issues, seen_list, depth + 1)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_composio_session_endpoints_and_valid_repo_names_are_accepted() {
        assert!(
            validate_session_url("https://backend.composio.dev/tool_router/v3/trs_test/mcp")
                .is_ok()
        );
        for endpoint in [
            "http://backend.composio.dev/tool_router/v3/trs_test/mcp",
            "https://backend.composio.dev.example/tool_router/v3/trs_test/mcp",
            "https://app.composio.dev/tool_router/v3/trs_test/mcp",
            "https://backend.composio.dev:444/tool_router/v3/trs_test/mcp",
            "https://test@backend.composio.dev/tool_router/v3/trs_test/mcp",
            "https://backend.composio.dev/tool_router/v3/trs_test/mcp?token=hidden",
            "https://backend.composio.dev/tool_router/v3/trs_test/mcp#fragment",
            "https://backend.composio.dev/api/v3.1/auth_configs",
            "https://backend.composio.dev/tool_router/v3/trs_%2F..%2Ftest/mcp",
        ] {
            let error = validate_session_url(endpoint).unwrap_err();
            assert!(!error.contains("hidden"));
        }
        assert!(validate_repository("Owner-123/repo.name_2").is_ok());
        for repository in [
            "owner/../repo",
            "owner/..",
            "owner//repo",
            "owner/repo?secret",
        ] {
            assert!(validate_repository(repository).is_err());
        }
        assert!(validate_project_key("uak_hidden").is_err());
        assert!(validate_project_key("oak_hidden").is_err());
        assert!(validate_project_key("key\nnew-header: injected").is_err());
    }

    #[test]
    fn tools_use_a_fixed_repository_and_reject_writes_and_overrides() {
        let (_, list) = remote_call(LIST, &json!({"page":2}), "demo", "repo").unwrap();
        assert_eq!(
            list,
            json!({"owner":"demo", "repo":"repo", "state":"all", "page":2, "per_page":30})
        );
        assert!(remote_call(LIST, &json!({"per_page":101}), "demo", "repo").is_err());
        assert!(remote_call(GET, &json!({"issue_number":0}), "demo", "repo").is_err());
        assert!(remote_call(
            GET,
            &json!({"issue_number":5,"repo":"other"}),
            "demo",
            "repo"
        )
        .is_err());
        assert!(remote_call("GITHUB_CREATE_AN_ISSUE", &json!({}), "demo", "repo").is_err());
        assert!(remote_call("COMPOSIO_EXECUTE_TOOL", &json!({}), "demo", "repo").is_err());
    }

    fn issue() -> Value {
        json!({"number":5, "title":"Demo", "state":"open", "body":"Lorem", "html_url":"https://github.com/demo/repo/issues/5", "internal":"omit"})
    }

    #[test]
    fn issues_only_from_the_pinned_repository_and_upstream_errors_are_filtered() {
        let mut other = issue();
        other["html_url"] = json!("https://github.com/other/repo/issues/5");
        let mut pull_request = issue();
        pull_request["pull_request"] = json!({});
        let list = issue_result(
            json!({"structuredContent":{"successful":true, "data":{"details":[issue(), other, pull_request]}}}),
            LIST, &json!({"page":1, "per_page":30}), "demo", "repo",
        ).unwrap();
        assert_eq!(
            list["structuredContent"]["issues"],
            json!([
                {"number":5,"title":"Demo","state":"open","url":"https://github.com/demo/repo/issues/5"}
            ])
        );
        let error = issue_result(
            json!({"structuredContent":{"successful":false, "error":"sensitive text", "data":[]}}),
            LIST,
            &json!({"page":1, "per_page":30}),
            "demo",
            "repo",
        )
        .unwrap_err();
        assert_eq!(error, UPSTREAM_DENIAL);
        assert!(issue_result(
            json!({"structuredContent":{"data":[]}}),
            LIST,
            &json!({}),
            "demo",
            "repo"
        )
        .is_ok());
    }

    #[tokio::test]
    async fn relay_negotiates_mcp_reads_and_surfaces_revocation_without_forwarding_writes() {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut relay = Relay::new(
            "https://backend.composio.dev/tool_router/v3/trs_test/mcp",
            "fake-project-key",
            "demo/repo",
        )
        .unwrap();
        // The loopback fixture is injected into the private transport after production validation.
        relay.endpoint =
            Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        relay.client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();

        let server = tokio::spawn(async move {
            for step in 0..5 {
                let (stream, _) = tokio::time::timeout(Duration::from_secs(3), listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
                let mut stream = BufReader::new(stream);
                let mut headers = String::new();
                loop {
                    let mut line = String::new();
                    assert!(stream.read_line(&mut line).await.unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    headers.push_str(&line.to_ascii_lowercase());
                }
                let size: usize = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .unwrap()
                    .trim()
                    .parse()
                    .unwrap();
                assert!(headers.contains("x-api-key: fake-project-key\r\n"));
                if step != 0 {
                    assert!(headers.contains("mcp-session-id: relay-test\r\n"));
                    assert!(headers.contains("mcp-protocol-version: 2025-06-18\r\n"));
                }
                let mut input = vec![0; size];
                stream.read_exact(&mut input).await.unwrap();
                let request: Value = serde_json::from_slice(&input).unwrap();
                let id = &request["id"];
                let (status, mime, body) = match step {
                    0 => {
                        assert_eq!(request["method"], "initialize");
                        (
                            "200 OK",
                            "application/json",
                            json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":PROTOCOL}})
                                .to_string(),
                        )
                    }
                    1 => {
                        assert_eq!(request["method"], "notifications/initialized");
                        assert!(request.get("id").is_none());
                        ("202 Accepted", "application/json", String::new())
                    }
                    2 => {
                        assert_eq!(request["method"], "tools/call");
                        assert_eq!(request["params"]["name"], REMOTE_LIST);
                        assert_eq!(request["params"]["arguments"]["repo"], "repo");
                        let reply = json!({"jsonrpc":"2.0","id":id,"result":{"structuredContent":{"data":[issue()]}}});
                        (
                            "200 OK",
                            "text/event-stream",
                            format!(": heartbeat\r\n\r\ndata: {reply}\r\n\r\n"),
                        )
                    }
                    3 => {
                        assert_eq!(request["params"]["name"], REMOTE_GET);
                        assert_eq!(request["params"]["arguments"]["issue_number"], 5);
                        let content = json!({"data":issue()}).to_string();
                        ("200 OK", "application/json", json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":content}]}}).to_string())
                    }
                    _ => {
                        assert_eq!(request["params"]["name"], REMOTE_GET);
                        (
                            "401 Unauthorized",
                            "application/json",
                            "sensitive error".into(),
                        )
                    }
                };
                let response = format!("HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nMcp-Session-Id: relay-test\r\nConnection: close\r\n\r\n{body}", body.len());
                stream
                    .get_mut()
                    .write_all(response.as_bytes())
                    .await
                    .unwrap();
            }
        });

        assert!(relay
            .call("write_canary", json!({}))
            .await
            .unwrap_err()
            .contains("read-only"));
        let listed = relay.call(LIST, json!({})).await.unwrap();
        assert_eq!(listed["structuredContent"]["issues"][0]["number"], 5);
        let read = relay.call(GET, json!({"issue_number":5})).await.unwrap();
        assert_eq!(read["structuredContent"]["body"], "Lorem");
        let revoked = relay
            .call(GET, json!({"issue_number":5}))
            .await
            .unwrap_err();
        assert_eq!(revoked, "Composio MCP session returned HTTP 401");
        server.await.unwrap();
    }
}
