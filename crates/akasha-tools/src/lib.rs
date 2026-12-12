//! Agent machine tools: file read/write/search, run command, diff; policy-based safety.

mod policy;
mod tools;
mod tool_contract;
mod tabular;
#[cfg(feature = "web")]
mod agent_catalog;
#[cfg(feature = "web")]
mod web_search;

#[cfg(feature = "container")]
mod container;

pub use policy::{ToolEffectiveRow, ToolsPolicy};
pub use tool_contract::{
    built_in_tool_capabilities, schedule_tool_calls, ToolCall, ToolCapabilities, ToolExecutionLane,
    ToolInterruptBehavior,
};
pub use tools::{
    apply_patch, compare_dirs, edit_file, file_diff, file_diff_unified, git_diff, git_log, git_rev_parse_head,
    git_status, grep_content, move_tree, read_file, rename_path, run_command, search_files, search_replace,
    write_file, write_file_with_mode, ToolResult,
};
pub use tabular::analyze_table;
#[cfg(feature = "web")]
pub use agent_catalog::{arxiv_search, github_repo_info, http_probe, search_skills_catalog};
#[cfg(feature = "web")]
pub use tools::{web_crawl_start, web_crawl_status, web_fetch, web_search};
#[cfg(feature = "web")]
pub use web_search::{any_provider_available, privacy_search_services, web_search_hits, WebSearchHit};

#[cfg(feature = "container")]
pub use container::{run_container, run_code_in_container, ContainerRunOptions, ContainerRunResult};

use std::path::Path;

/// Executor that runs tools under a loaded policy. Use from orchestrator/agents.
#[derive(Clone)]
pub struct ToolExecutor {
    pub policy: ToolsPolicy,
}

impl ToolExecutor {
    pub fn new(policy: ToolsPolicy) -> Self {
        Self { policy }
    }

    pub fn load_from_path(path: &Path) -> anyhow::Result<Self> {
        let policy = ToolsPolicy::load_from_path(path)?;
        Ok(Self::new(policy))
    }

    pub async fn read_file(&self, path: &Path) -> anyhow::Result<(String, ToolResult)> {
        read_file(path, &self.policy).await
    }

    pub async fn write_file(&self, path: &Path, content: &str) -> anyhow::Result<ToolResult> {
        write_file(path, content, &self.policy).await
    }

    pub async fn rename_path(&self, from: &Path, to: &Path) -> anyhow::Result<ToolResult> {
        rename_path(from, to, &self.policy).await
    }

    pub async fn move_tree(&self, from: &Path, to: &Path) -> anyhow::Result<ToolResult> {
        move_tree(from, to, &self.policy).await
    }

    pub async fn search_replace(
        &self,
        path: &Path,
        search: &str,
        replace: &str,
    ) -> anyhow::Result<ToolResult> {
        search_replace(path, search, replace, &self.policy).await
    }

    pub async fn edit_file(
        &self,
        path: &Path,
        start_line: u32,
        end_line: u32,
        new_content: &str,
    ) -> anyhow::Result<ToolResult> {
        edit_file(path, start_line, end_line, new_content, &self.policy).await
    }

    pub async fn apply_patch(&self, path: &Path, patch_content: &str) -> anyhow::Result<ToolResult> {
        apply_patch(path, patch_content, &self.policy).await
    }

    pub async fn grep_content(
        &self,
        dir: &Path,
        pattern: &str,
        file_glob: Option<&str>,
        max_results: usize,
        use_regex: bool,
        respect_gitignore: bool,
    ) -> anyhow::Result<(Vec<(std::path::PathBuf, u32, String)>, ToolResult)> {
        grep_content(
            dir,
            pattern,
            file_glob,
            max_results,
            use_regex,
            respect_gitignore,
            &self.policy,
        )
        .await
    }

    pub async fn search_files(
        &self,
        dir: &Path,
        pattern: &str,
        respect_gitignore: bool,
    ) -> anyhow::Result<(Vec<std::path::PathBuf>, ToolResult)> {
        search_files(dir, pattern, respect_gitignore, &self.policy).await
    }

    pub async fn run_command(
        &self,
        command: &str,
        args: &[String],
        cwd: Option<&Path>,
        extra_env: Option<&[(String, String)]>,
    ) -> anyhow::Result<(std::process::Output, ToolResult)> {
        run_command(command, args, cwd, extra_env, &self.policy).await
    }

    pub async fn file_diff(
        &self,
        path_a: &Path,
        path_b: &Path,
    ) -> anyhow::Result<(String, ToolResult)> {
        file_diff(path_a, path_b, &self.policy).await
    }

    pub async fn file_diff_unified(
        &self,
        path_a: &Path,
        path_b: &Path,
        context_lines: usize,
    ) -> anyhow::Result<(String, ToolResult)> {
        file_diff_unified(path_a, path_b, context_lines, &self.policy).await
    }

    pub async fn git_status(&self, repo: &Path) -> anyhow::Result<(String, ToolResult)> {
        git_status(repo, &self.policy).await
    }

    pub async fn git_diff(
        &self,
        repo: &Path,
        staged: bool,
        pathspecs: &[String],
    ) -> anyhow::Result<(String, ToolResult)> {
        git_diff(repo, staged, pathspecs, &self.policy).await
    }

    pub async fn git_log(&self, repo: &Path, n: u32) -> anyhow::Result<(String, ToolResult)> {
        git_log(repo, n, &self.policy).await
    }

    pub async fn git_rev_parse_head(&self, repo: &Path) -> anyhow::Result<(String, ToolResult)> {
        git_rev_parse_head(repo, &self.policy).await
    }

    pub async fn compare_dirs(
        &self,
        dir_a: &Path,
        dir_b: &Path,
        max_depth: u32,
        max_files: usize,
    ) -> anyhow::Result<(String, ToolResult)> {
        compare_dirs(dir_a, dir_b, max_depth, max_files, &self.policy).await
    }

    #[cfg(feature = "web")]
    pub async fn web_fetch(&self, url: &str) -> anyhow::Result<(String, ToolResult)> {
        web_fetch(url, &self.policy).await
    }

    #[cfg(feature = "web")]
    pub async fn web_search(&self, query: &str, max_results: u32) -> anyhow::Result<(String, ToolResult)> {
        web_search(query, max_results, &self.policy).await
    }

    #[cfg(feature = "web")]
    pub async fn web_crawl(&self, url: &str, limit: u32) -> anyhow::Result<(String, ToolResult)> {
        web_crawl_start(url, limit, &self.policy).await
    }

    #[cfg(feature = "web")]
    pub async fn web_crawl_job_status(&self, job_id: &str) -> anyhow::Result<(String, ToolResult)> {
        web_crawl_status(job_id, &self.policy).await
    }

    pub async fn analyze_table(&self, action: &str, path: &Path) -> anyhow::Result<(String, ToolResult)> {
        analyze_table(action, path, &self.policy).await
    }

    #[cfg(feature = "web")]
    pub async fn search_skills_catalog(&self, query: &str, max: usize) -> anyhow::Result<(String, ToolResult)> {
        search_skills_catalog(query, max).await
    }

    #[cfg(feature = "web")]
    pub async fn github_repo_info(&self, owner: &str, repo: &str) -> anyhow::Result<(String, ToolResult)> {
        github_repo_info(owner, repo).await
    }

    #[cfg(feature = "web")]
    pub async fn arxiv_search(&self, query: &str, max: u32) -> anyhow::Result<(String, ToolResult)> {
        arxiv_search(query, max).await
    }

    #[cfg(feature = "web")]
    pub async fn http_probe(&self, method: &str, url: &str, body: Option<&str>) -> anyhow::Result<(String, ToolResult)> {
        http_probe(method, url, body, &self.policy).await
    }

    /// Run a command in a container (work_dir must be allowed for read). Feature "container".
    #[cfg(feature = "container")]
    pub async fn run_in_container(
        &self,
        work_dir: &Path,
        image: &str,
        command: &str,
        args: &[String],
        timeout_secs: u64,
        memory_mb: u64,
    ) -> anyhow::Result<(Vec<u8>, Vec<u8>, i32, container::ContainerRunResult)> {
        if !self.policy.can_read(work_dir) {
            anyhow::bail!("work_dir not allowed by policy: {}", work_dir.display());
        }
        let work_dir = work_dir.canonicalize()?;
        let opts = container::ContainerRunOptions {
            image: image.to_string(),
            command: command.to_string(),
            args: args.to_vec(),
            work_dir,
            timeout_secs: if timeout_secs == 0 { 300 } else { timeout_secs },
            memory_mb: if memory_mb == 0 { 512 } else { memory_mb },
            prefer_podman: false,
        };
        let (stdout, stderr, exit_code, result) = container::run_container(&opts).await?;
        Ok((stdout, stderr, exit_code, result))
    }
}
