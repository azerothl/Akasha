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
                "exec",
                "--ephemeral",
                "--ignore-user-config",
                "--ignore-rules",
                "--skip-git-repo-check",
                "--sandbox",
                "read-only",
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
        if model != "default" {
            cmd.args(["--model", model]);
        }
        if matches!(self, Self::Codex) {
            cmd.arg("-");
        }
        let input = serde_json::json!({"instructions":req.system_prompt,"history":req.conversation,"request":req.prompt,"akasha_tools":req.tools});
        let prompt=format!("Answer the request using the instructions and history below. Never execute operations yourself. If an Akasha tool is needed, output only its TOOL: line for Akasha to process.\n{input}");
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
        if !out.status.success() || text.is_empty() {
            return Err(ProviderError::Api(format!(
                "{} : vérifiez la version du CLI, la connexion, le modèle et le quota.",
                self.binary()
            )));
        }
        Ok(CompletionResponse {
            text,
            usage: None,
            model_used: model.into(),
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
