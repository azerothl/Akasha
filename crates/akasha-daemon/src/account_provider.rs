//! Text-only providers. Authentication stays with the user's official CLI.
use akasha_llm::{provider::ProviderError, CompletionRequest, CompletionResponse, LLMProvider};
use std::{process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command};

#[derive(Clone, Copy)]
pub enum Account {
    Codex,
    Claude,
}
impl Account {
    fn binary(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
        }
    }
    fn command(self) -> Result<Command, ProviderError> {
        let path = which::which(self.binary())
            .map_err(|_| ProviderError::Api(format!("{} introuvable dans PATH", self.binary())))?;
        #[cfg(windows)]
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(ProviderError::Api(
                "Installez la version native .exe".into(),
            ));
        }
        let mut cmd = Command::new(path);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        cmd.kill_on_drop(true)
            .stderr(Stdio::null())
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        // Never bill a key inherited from the daemon or redirect to a custom endpoint.
        for key in [
            "OPENAI_API_KEY",
            "OPENAI_BASE_URL",
            "CODEX_API_KEY",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_USE_FOUNDRY",
        ] {
            cmd.env_remove(key);
        }
        Ok(cmd)
    }
    pub async fn status(self) -> &'static str {
        let Ok(mut cmd) = self.command() else {
            return "missing";
        };
        let Ok(dir) = tempfile::tempdir() else {
            return "unknown";
        };
        cmd.current_dir(dir.path());
        match self {
            Self::Codex => cmd.args(["login", "status"]),
            Self::Claude => cmd.args(["auth", "status", "--json"]),
        };
        match tokio::time::timeout(Duration::from_secs(8), cmd.output()).await {
            Ok(Ok(out)) if out.status.success() => "connected",
            Ok(Ok(_)) => "login",
            _ => "unknown",
        }
    }
}
#[async_trait::async_trait]
impl LLMProvider for Account {
    fn name(&self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude-code",
        }
    }
    fn endpoint(&self) -> Option<&str> {
        Some(match self {
            Self::Codex => "https://chatgpt.com",
            Self::Claude => "https://api.anthropic.com",
        })
    }
    fn is_available(&self) -> bool {
        self.command().is_ok()
    }
    fn supports_streaming(&self) -> bool {
        false
    }
    async fn complete(
        &self,
        req: &CompletionRequest,
        timeout: Duration,
        model: Option<&str>,
    ) -> Result<CompletionResponse, ProviderError> {
        if req.image_data_urls.as_ref().is_some_and(|v| !v.is_empty()) {
            return Err(ProviderError::Api("CLI texte uniquement".into()));
        }
        let model = model.unwrap_or("default");
        if !valid_model(model) {
            return Err(ProviderError::Api("Modèle invalide".into()));
        }
        let dir = tempfile::tempdir().map_err(|_| ProviderError::Unavailable)?;
        let mut cmd = self.command()?;
        cmd.current_dir(dir.path()).stdin(Stdio::piped());
        match self {
            Self::Codex => cmd.args([
                "app-server",
                "--listen",
                "stdio://",
                "-c",
                "approval_policy=\"never\"",
                "-c",
                "shell_environment_policy.inherit=\"none\"",
                "--disable",
                "shell_tool",
                "--disable",
                "unified_exec",
                "--disable",
                "shell_snapshot",
                "--disable",
                "code_mode",
                "--disable",
                "code_mode_host",
                "--disable",
                "hooks",
                "--disable",
                "apps",
                "--disable",
                "plugins",
                "--disable",
                "browser_use",
                "--disable",
                "computer_use",
                "--disable",
                "view_image",
                "--disable",
                "image_generation",
                "--disable",
                "multi_agent",
                "-c",
                "web_search=\"disabled\"",
                "-c",
                "model_provider=\"openai\"",
            ]),
            Self::Claude => cmd.args([
                "-p",
                "--output-format",
                "text",
                "--tools",
                "",
                "--disallowedTools",
                "*",
                "Read",
                "Bash",
                "PowerShell",
                "Glob",
                "Grep",
                "Agent",
                "WebFetch",
                "WebSearch",
                "Edit",
                "Write",
                "--no-chrome",
                "--permission-mode",
                "dontAsk",
                "--no-session-persistence",
                "--strict-mcp-config",
                "--mcp-config",
                r#"{"mcpServers":{}}"#,
                "--setting-sources",
                "",
                "--disable-slash-commands",
            ]),
        };
        let input = serde_json::json!({"instructions":req.system_prompt,"history":req.conversation,"request":req.prompt,"akasha_tools":req.tools});
        let prompt=format!("Answer the request using the instructions and history below. Never execute operations yourself. If an Akasha tool is needed, output only its TOOL: line for Akasha to process.\n{input}");
        let (text, model_used) = if matches!(self, Self::Codex) {
            tokio::time::timeout(timeout, codex_text(cmd, dir.path(), model, &prompt))
                .await
                .map_err(|_| ProviderError::Timeout)?
                .map_err(|_| {
                    ProviderError::Api(
                        "Codex: check CLI version, environment isolation, account and model".into(),
                    )
                })?
        } else {
            let help = tokio::time::timeout(
                timeout.min(Duration::from_secs(8)),
                self.command()?
                    .current_dir(dir.path())
                    .arg("--help")
                    .output(),
            )
            .await
            .map_err(|_| ProviderError::Timeout)?
            .map_err(|_| ProviderError::Unavailable)?;
            let flags = String::from_utf8_lossy(&help.stdout);
            if !help.status.success()
                || ![
                    "--tools ",
                    "--disallowedTools",
                    "--strict-mcp-config",
                    "--no-chrome",
                ]
                .iter()
                .all(|flag| flags.contains(flag))
            {
                return Err(ProviderError::Api(
                    "Mettez à jour Claude Code pour isoler les outils.".into(),
                ));
            }
            if model != "default" {
                cmd.args(["--model", model]);
            }
            let mut child = cmd.spawn().map_err(|_| ProviderError::Unavailable)?;
            let out = tokio::time::timeout(timeout, async {
                let mut stdin = child.stdin.take().ok_or(ProviderError::Unavailable)?;
                stdin
                    .write_all(prompt.as_bytes())
                    .await
                    .map_err(|_| ProviderError::Unavailable)?;
                drop(stdin);
                child
                    .wait_with_output()
                    .await
                    .map_err(|_| ProviderError::Unavailable)
            })
            .await
            .map_err(|_| ProviderError::Timeout)??;
            let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            (
                if out.status.success() {
                    text
                } else {
                    String::new()
                },
                model.to_owned(),
            )
        };
        if text.trim().is_empty() {
            return Err(ProviderError::Api(format!(
                "{} : vérifiez la version du CLI, la connexion, le modèle et le quota.",
                self.binary()
            )));
        }
        Ok(CompletionResponse {
            text,
            usage: None,
            model_used,
            provider_used: Some(self.name().into()),
            cost_usd: None,
            thinking: None,
            done_reason: None,
            eval_count: None,
            total_duration_ns: None,
            ttft_ns: None,
            load_duration_ns: None,
            generation_duration_ns: None,
            prompt_eval_duration_ns: None,
            cached_prompt_tokens: None,
        })
    }
}
pub fn valid_model(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && !model.starts_with('-')
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:/".contains(&b))
}

// Codex exec's read-only sandbox still exposes the user's files. Require a CLI
// that supports explicitly empty environments, including on the individual turn.
async fn codex_text(
    mut cmd: Command,
    root: &std::path::Path,
    model: &str,
    prompt: &str,
) -> anyhow::Result<(String, String)> {
    use anyhow::{ensure, Context};
    use serde_json::{json, Value};
    use tokio::io::{AsyncBufReadExt, BufReader};
    let schema = root.join("schema");
    let status = Account::Codex
        .command()?
        .current_dir(root)
        .args([
            "app-server",
            "generate-json-schema",
            "--experimental",
            "--out",
        ])
        .arg(&schema)
        .stdout(Stdio::null())
        .status()
        .await?;
    ensure!(status.success(), "Unsupported Codex");
    for name in ["ThreadStartParams", "TurnStartParams"] {
        let doc: Value = serde_json::from_slice(
            &tokio::fs::read(schema.join(format!("v2/{name}.json"))).await?,
        )?;
        ensure!(
            doc.pointer("/properties/environments").is_some(),
            "Codex lacks environment isolation"
        );
        if name == "ThreadStartParams" {
            ensure!(
                doc.pointer("/properties/isolatedDynamicTools").is_some()
                    && doc.pointer("/properties/dynamicTools").is_some(),
                "Codex lacks native tool isolation"
            );
        }
    }
    let mut child = cmd.spawn()?;
    let mut input = child.stdin.take().context("missing input")?;
    let mut lines = BufReader::new(child.stdout.take().context("missing output")?).lines();
    let mut selected = model.to_string();
    let mut answer = None;
    let mut thread = None;
    let mut next = json!({"id":1,"method":"initialize","params":{
        "clientInfo":{"name":"akasha","version":env!("CARGO_PKG_VERSION")},
        "capabilities":{"experimentalApi":true}
    }});
    loop {
        if !next.is_null() {
            input.write_all(format!("{next}\n").as_bytes()).await?;
            next = Value::Null;
        }
        let line = lines.next_line().await?.context("Codex disconnected")?;
        let event: Value = serde_json::from_str(&line)?;
        let result = &event["result"];
        let params = &event["params"];
        let method = event["method"].as_str().unwrap_or_default();
        ensure!(event["error"].is_null() && method != "error", "Codex error");
        // Server requests (including approvals) are never accepted.
        ensure!(
            method.is_empty() || event["id"].is_null(),
            "unexpected server request"
        );
        match event["id"].as_u64() {
            Some(1) => {
                input
                    .write_all(b"{\"method\":\"initialized\",\"params\":{}}\n")
                    .await?;
                next = json!({"id":2,"method":"model/list","params":{}});
            }
            Some(2) => {
                if selected == "default" {
                    selected = result["data"]
                        .as_array()
                        .context("models")?
                        .iter()
                        .find(|m| m["isDefault"] == true)
                        .and_then(|m| m["model"].as_str())
                        .context("default model")?
                        .to_owned();
                }
                next = json!({"id":3,"method":"config/read","params":{}});
            }
            Some(3) => {
                let mut config = json!({});
                let settings = result["config"].as_object().context("config")?;
                if let Some(servers) = settings.get("mcp_servers").filter(|v| !v.is_null()) {
                    for key in servers.as_object().context("servers")?.keys() {
                        ensure!(
                            key.chars()
                                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')),
                            "unsupported MCP key"
                        );
                        config[format!("mcp_servers.{key}.enabled")] = json!(false);
                    }
                }
                next = json!({"id":4,"method":"thread/start","params":{
                    "ephemeral":true,"model":selected,"modelProvider":"openai",
                    "approvalPolicy":"never","sandbox":"read-only","environments":[],
                    "isolatedDynamicTools":true,"dynamicTools":[],
                    "baseInstructions":"Answer as a text model.",
                    "developerInstructions":"Never execute operations. Only Akasha may run tools.",
                    "selectedCapabilityRoots":[],"config":config
                }});
            }
            Some(4) => {
                ensure!(
                    result["isolatedDynamicTools"] == true,
                    "Codex did not isolate tools"
                );
                let id = result
                    .pointer("/thread/id")
                    .and_then(Value::as_str)
                    .context("thread")?;
                thread = Some(id.to_owned());
                next = json!({"id":5,"method":"turn/start","params":{
                    "threadId":id,"environments":[],"input":[{"type":"text","text":prompt}]
                }});
            }
            _ if method == "item/started" || method == "item/completed" => {
                let item = &params["item"];
                match item["type"].as_str() {
                    Some("userMessage" | "reasoning" | "contextCompaction") => {}
                    Some("agentMessage") => {
                        if method == "item/completed"
                            && params["threadId"].as_str() == thread.as_deref()
                        {
                            answer = item["text"].as_str().map(str::to_owned);
                        }
                    }
                    _ => anyhow::bail!("unexpected non-text item"),
                }
            }
            _ if method == "turn/completed" => {
                ensure!(
                    thread.is_some()
                        && params["threadId"].as_str() == thread.as_deref()
                        && params["turn"]["status"] == "completed",
                    "incomplete turn"
                );
                drop(input);
                let _ = child.kill().await;
                return Ok((answer.context("empty Codex reply")?, selected));
            }
            _ => {}
        }
    }
}
