//! Sandboxed bridge to official local Claude Code (`claude`) and Codex CLI (`codex`) binaries.
//!
//! Security guarantees:
//! - Direct `tokio::process::Command::new(bin)` — never invokes `cmd /c` or `sh -c`.
//! - Minimal environment allowlist (no secret tokens injected by Prism).
//! - Isolated empty temp session directory (`0700` on Unix) containing the ephemeral single-use
//!   MCP session manifest (`0600` on Unix) deleted automatically on finish or `Drop`.
//! - Explicit deny list disables Claude Code's built-in `Bash`, `Edit`, `Write`, `WebFetch`,
//!   `Read`, `Glob`, `Grep`, `MultiEdit`, `NotebookEdit`, `WebSearch`, and `Task` tools;
//!   Codex runs with `--sandbox read-only`.
//! - Child processes are killed cleanly on `CancellationToken`, timeout, or `Drop`.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use prism_core::{AgentEvent, AgentOutcome, AgentRequest, AiProviderKind, CoreError, CoreResult};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::cli_detect::{self, DetectedCli};
use crate::mcp::{MCP_SESSION_TOKEN_ENV, McpScopedConnectionRef, McpSessionManifest};
use crate::redact;

/// Built-in Claude Code tools explicitly denied so the CLI can only use read-only Prism MCP tools.
pub const CLAUDE_DISALLOWED_TOOLS: &str =
    "Bash,Edit,Write,MultiEdit,NotebookEdit,WebFetch,WebSearch,Read,Glob,Grep,Task";

/// Allowed environment variables forwarded to the CLI subprocess.
pub const ALLOWED_ENV_VARS: &[&str] = &[
    "PATH",
    "HOME",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "TEMP",
    "TMP",
    "SystemRoot",
    "WINDIR",
    "LANG",
    "LC_ALL",
    "TERM",
];

/// Generates a 366-bit OS-CSPRNG ephemeral session token (three UUID v4 values, zero extra deps).
pub fn generate_session_token() -> String {
    format!(
        "{}{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    )
}

/// Builds the exact prompt handed to the CLI, bundling scope metadata and prior chat history.
pub(crate) fn build_cli_prompt(request: &AgentRequest) -> String {
    let mut prompt = String::new();
    prompt.push_str(
        "You are Prism Copilot. Use ONLY the provided Prism read-only MCP tools to inspect the \
         scoped connections. Never claim to have run write SQL or modified files. \
         Respond concisely in plain Markdown.\n",
    );
    prompt.push_str(&format!(
        "Active environment: {} (metadata-only mode: {})\n",
        request.scope.environment.label(),
        request.policy.never_send_row_values
    ));
    if !request.scope.connections.is_empty() {
        prompt.push_str("Scoped connections:\n");
        for conn in &request.scope.connections {
            prompt.push_str(&format!(
                "- {} ({}, read-only)\n",
                conn.alias,
                conn.profile.kind.label()
            ));
        }
    }
    if !request.history.is_empty() {
        prompt.push_str("\nConversation history:\n");
        for turn in request.history.iter().rev().take(8).rev() {
            prompt.push_str(&format!("{:?}: {}\n", turn.role, turn.text));
        }
    }
    prompt.push_str("\nUser question:\n");
    prompt.push_str(request.prompt.trim());
    prompt
}

/// Builds the argv list for either Claude Code or Codex CLI (without any shell).
pub(crate) fn build_cli_args(
    kind: AiProviderKind,
    mcp_config_path: &Path,
    prism_exe: &Path,
    manifest_path: &Path,
    token: &str,
    prompt: &str,
) -> Vec<String> {
    match kind {
        AiProviderKind::ClaudeCli => vec![
            "-p".to_string(),
            prompt.to_string(),
            "--output-format".to_string(),
            "stream-json".to_string(),
            "--verbose".to_string(),
            "--mcp-config".to_string(),
            mcp_config_path.display().to_string(),
            "--strict-mcp-config".to_string(),
            "--disallowedTools".to_string(),
            CLAUDE_DISALLOWED_TOOLS.to_string(),
        ],
        AiProviderKind::CodexCli => {
            let exe_toml = toml_string(&prism_exe.display().to_string());
            let manifest_toml = toml_string(&manifest_path.display().to_string());
            let token_toml = toml_string(token);
            vec![
                "exec".to_string(),
                "--json".to_string(),
                "--sandbox".to_string(),
                "read-only".to_string(),
                "--skip-git-repo-check".to_string(),
                "-c".to_string(),
                format!("mcp_servers.prism.command={exe_toml}"),
                "-c".to_string(),
                format!(
                    "mcp_servers.prism.args=[\"--mcp-stdio\",\"--session-file\",{manifest_toml}]"
                ),
                "-c".to_string(),
                format!("mcp_servers.prism.env={{{MCP_SESSION_TOKEN_ENV}={token_toml}}}"),
                prompt.to_string(),
            ]
        }
        _ => Vec::new(),
    }
}

fn toml_string(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// Writes the private temp session directory, manifest, and Claude MCP config file.
fn prepare_session_dir(
    request: &AgentRequest,
    prism_exe: &Path,
    token: &str,
) -> CoreResult<(tempfile::TempDir, PathBuf, PathBuf)> {
    let dir = tempfile::Builder::new()
        .prefix("prism-cli-")
        .tempdir()
        .map_err(|err| CoreError::Internal(format!("failed to create CLI session dir: {err}")))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
    }

    let manifest_path = dir.path().join("mcp-session.json");
    let manifest = McpSessionManifest {
        environment: request.scope.environment,
        never_send_row_values: request.policy.never_send_row_values,
        token: token.to_string(),
        connections: request
            .scope
            .connections
            .iter()
            .map(|c| McpScopedConnectionRef {
                alias: c.alias.clone(),
                profile_id: c.profile.id,
                database: c.database.clone(),
            })
            .collect(),
    };
    write_private_file(&manifest_path, &serde_json::to_vec(&manifest)?)?;

    let mcp_config_path = dir.path().join("mcp.json");
    let mcp_config = json!({
        "mcpServers": {
            "prism": {
                "command": prism_exe.display().to_string(),
                "args": ["--mcp-stdio", "--session-file", manifest_path.display().to_string()],
                "env": {
                    MCP_SESSION_TOKEN_ENV: token
                }
            }
        }
    });
    write_private_file(&mcp_config_path, &serde_json::to_vec(&mcp_config)?)?;

    Ok((dir, manifest_path, mcp_config_path))
}

fn write_private_file(path: &Path, bytes: &[u8]) -> CoreResult<()> {
    std::fs::write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// Parses one JSON line emitted by `claude -p --output-format stream-json` or `codex exec --json`.
pub(crate) fn parse_cli_stream_line(kind: AiProviderKind, line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let Ok(event) = serde_json::from_str::<Value>(trimmed) else {
        return None;
    };
    match kind {
        AiProviderKind::ClaudeCli => {
            if event.get("type").and_then(Value::as_str) == Some("stream_event")
                && let Some(delta) = event.get("event").and_then(|e| e.get("delta"))
                && delta.get("type").and_then(Value::as_str) == Some("text_delta")
            {
                return delta
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
            if event.get("type").and_then(Value::as_str) == Some("assistant")
                && let Some(content) = event
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array)
            {
                let text = content
                    .iter()
                    .filter(|item| item.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|item| item.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("");
                if !text.is_empty() {
                    return Some(text);
                }
            }
            if event.get("type").and_then(Value::as_str) == Some("result") {
                return event
                    .get("result")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
            None
        }
        AiProviderKind::CodexCli => {
            if event.get("type").and_then(Value::as_str) == Some("item.completed")
                && let Some(item) = event.get("item")
                && item.get("type").and_then(Value::as_str) == Some("agent_message")
            {
                return item.get("text").and_then(Value::as_str).map(str::to_string);
            }
            if let Some(text) = event.get("text").and_then(Value::as_str) {
                return Some(text.to_string());
            }
            None
        }
        _ => None,
    }
}

/// Classifies stderr output so signed-out users get a clear terminal sign-in hint.
pub(crate) fn format_cli_error(
    kind: AiProviderKind,
    stderr: &str,
    exit_code: Option<i32>,
) -> String {
    let lower = stderr.to_ascii_lowercase();
    let binary = cli_detect::binary_stem(kind).unwrap_or("cli");
    if lower.contains("not logged in")
        || lower.contains("please login")
        || lower.contains("sign in")
        || lower.contains("unauthenticated")
        || lower.contains("invalid api key")
        || lower.contains("authentication")
    {
        return format!(
            "{} is not signed in. Open a terminal, run `{binary}` to sign in, and try again. \
             Prism never stores or reads your CLI credentials.",
            kind.label()
        );
    }
    let snippet: String = redact::redact_secrets(stderr.trim())
        .chars()
        .take(300)
        .collect();
    if snippet.is_empty() {
        format!(
            "{} exited with status {}",
            kind.label(),
            exit_code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "unknown".to_string())
        )
    } else {
        format!("{} failed: {snippet}", kind.label())
    }
}

/// Executes one Copilot agent turn through an official local CLI binary bridged to `prism --mcp-stdio`.
pub(crate) async fn run_cli_agent(
    kind: AiProviderKind,
    override_path: Option<&str>,
    request: AgentRequest,
    events: mpsc::UnboundedSender<AgentEvent>,
    cancel: CancellationToken,
) -> CoreResult<AgentOutcome> {
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }
    let detected: DetectedCli = cli_detect::probe_cli(kind, override_path)
        .await
        .ok_or_else(|| {
            let binary = cli_detect::binary_stem(kind).unwrap_or("cli");
            CoreError::Provider(format!(
                "{} (`{binary}`) was not found. Install it and sign in via terminal, or set an \
                 explicit binary path in AI Settings.",
                kind.label()
            ))
        })?;

    let prism_exe = std::env::current_exe().map_err(|err| {
        CoreError::Internal(format!("could not resolve Prism executable path: {err}"))
    })?;
    let token = generate_session_token();
    let (_session_dir, manifest_path, mcp_config_path) =
        prepare_session_dir(&request, &prism_exe, &token)?;
    let prompt = build_cli_prompt(&request);
    let args = build_cli_args(
        kind,
        &mcp_config_path,
        &prism_exe,
        &manifest_path,
        &token,
        &prompt,
    );

    let mut command = Command::new(&detected.binary_path);
    command.env_clear();
    for key in ALLOWED_ENV_VARS {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command.current_dir(_session_dir.path());
    if let Some(script) = &detected.node_script {
        command.arg(script);
    }
    command
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let _ = events.send(AgentEvent::Status(format!(
        "Running via {} (read-only MCP)…",
        kind.label()
    )));

    let mut child = command
        .spawn()
        .map_err(|err| CoreError::Provider(format!("failed to start {}: {err}", kind.label())))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| CoreError::Internal("missing CLI stdout pipe".to_string()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| CoreError::Internal("missing CLI stderr pipe".to_string()))?;

    let stderr_task = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        let mut collected = String::new();
        while let Ok(Some(line)) = reader.next_line().await {
            if collected.len() < 4096 {
                collected.push_str(&line);
                collected.push('\n');
            }
        }
        collected
    });

    let mut stdout_lines = BufReader::new(stdout).lines();
    let mut final_text = String::new();
    let timeout = request.limits.run_timeout.max(Duration::from_secs(30));

    let run_result = tokio::time::timeout(timeout, async {
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    let _ = child.kill().await;
                    return Err(CoreError::Cancelled);
                }
                line = stdout_lines.next_line() => match line {
                    Ok(Some(line)) => {
                        if let Some(chunk) = parse_cli_stream_line(kind, &line) {
                            let safe = redact::redact_secrets(&chunk);
                            if safe != final_text {
                                // `result`/`assistant` events may repeat full text; emit only fresh deltas cleanly.
                                if let Some(delta) = safe.strip_prefix(&final_text) {
                                    if !delta.is_empty() {
                                        let _ = events.send(AgentEvent::TextDelta(delta.to_string()));
                                        final_text = safe;
                                    }
                                } else {
                                    final_text.push_str(&safe);
                                    let _ = events.send(AgentEvent::TextDelta(safe));
                                }
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(err) => {
                        let _ = child.kill().await;
                        return Err(CoreError::Provider(format!("CLI stream read failed: {err}")));
                    }
                }
            }
        }
        child
            .wait()
            .await
            .map_err(|err| CoreError::Provider(format!("CLI wait failed: {err}")))
    })
    .await;

    let status = match run_result {
        Ok(Ok(status)) => status,
        Ok(Err(err)) => {
            let _ = child.kill().await;
            stderr_task.abort();
            return Err(err);
        }
        Err(_) => {
            let _ = child.kill().await;
            stderr_task.abort();
            return Err(CoreError::Timeout);
        }
    };

    let stderr_text = stderr_task.await.unwrap_or_default();
    if !status.success() {
        return Err(CoreError::Provider(format_cli_error(
            kind,
            &stderr_text,
            status.code(),
        )));
    }

    Ok(AgentOutcome {
        final_text: redact::redact_secrets(&final_text),
        evidence: Vec::new(),
        proposals: Vec::new(),
        iterations: 1,
        tool_calls: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_args_disable_builtin_tools_and_use_strict_mcp_config() {
        let args = build_cli_args(
            AiProviderKind::ClaudeCli,
            Path::new("/tmp/mcp.json"),
            Path::new("/bin/prism"),
            Path::new("/tmp/mcp-session.json"),
            "tok",
            "hello",
        );
        assert!(args.contains(&"--strict-mcp-config".to_string()));
        assert!(args.contains(&"--disallowedTools".to_string()));
        let idx = args.iter().position(|a| a == "--disallowedTools").unwrap();
        let denied = &args[idx + 1];
        for tool in ["Bash", "Edit", "Write", "WebFetch"] {
            assert!(denied.contains(tool), "{tool} must be denied: {denied}");
        }
    }

    #[test]
    fn codex_args_enforce_read_only_sandbox() {
        let args = build_cli_args(
            AiProviderKind::CodexCli,
            Path::new("/tmp/mcp.json"),
            Path::new(r"C:\Prism\prism.exe"),
            Path::new(r"C:\tmp\mcp-session.json"),
            "tok-abc",
            "list tables",
        );
        assert!(args.contains(&"--sandbox".to_string()));
        assert!(args.contains(&"read-only".to_string()));
        assert!(
            args.iter()
                .any(|a| a.contains("mcp_servers.prism.command="))
        );
    }

    #[test]
    fn parses_claude_and_codex_json_lines() {
        let claude_delta =
            r#"{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"Hi "}}}"#;
        assert_eq!(
            parse_cli_stream_line(AiProviderKind::ClaudeCli, claude_delta).as_deref(),
            Some("Hi ")
        );
        let claude_result = r#"{"type":"result","result":"Hi Prism"}"#;
        assert_eq!(
            parse_cli_stream_line(AiProviderKind::ClaudeCli, claude_result).as_deref(),
            Some("Hi Prism")
        );
        let codex_msg =
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"Done."}}"#;
        assert_eq!(
            parse_cli_stream_line(AiProviderKind::CodexCli, codex_msg).as_deref(),
            Some("Done.")
        );
        assert_eq!(
            parse_cli_stream_line(AiProviderKind::ClaudeCli, "not-json"),
            None
        );
    }

    #[test]
    fn auth_errors_guide_user_to_terminal_signin_and_redact_secrets() {
        let msg = format_cli_error(AiProviderKind::ClaudeCli, "Error: not logged in", Some(1));
        assert!(msg.contains("`claude`"));
        assert!(msg.contains("never stores or reads"));

        let leaked = format_cli_error(
            AiProviderKind::CodexCli,
            "failed Authorization: Bearer sk-1234567890abcdef1234567890",
            Some(1),
        );
        assert!(!leaked.contains("sk-1234567890abcdef1234567890"));
    }

    #[test]
    fn session_token_is_high_entropy_hex() {
        let a = generate_session_token();
        let b = generate_session_token();
        assert_ne!(a, b);
        assert_eq!(a.len(), 96);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    fn sample_request(env: prism_core::Environment) -> AgentRequest {
        let mut profile = prism_core::ConnectionProfile::new(
            "orders",
            prism_core::ServiceKind::Postgres,
            env,
            "secret-db.internal",
            prism_core::AuthMethod::Credentials {
                username: "app".to_string(),
                secret_key: prism_core::SecretKey::for_profile(Uuid::new_v4()),
            },
        );
        profile.read_only = true;
        AgentRequest {
            history: vec![prism_core::ChatTurn {
                role: prism_core::ChatRole::User,
                text: "Previous question".to_string(),
            }],
            prompt: "List indexes".to_string(),
            focus: None,
            scope: prism_core::AgentScope {
                environment: env,
                active: Some(profile.id),
                connections: vec![prism_core::ScopedConnection {
                    alias: "c1".to_string(),
                    profile,
                    database: Some("neondb".to_string()),
                }],
            },
            policy: prism_core::AgentPolicy::default(),
            limits: prism_core::AgentLimits::default(),
            providers: std::sync::Arc::new(prism_core::ProviderRegistry::new()),
            secrets: std::sync::Arc::new(prism_core::InMemorySecretStore::new()),
        }
    }

    #[test]
    fn env_allowlist_excludes_secret_and_database_variables() {
        for forbidden in [
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "GEMINI_API_KEY",
            "AWS_SECRET_ACCESS_KEY",
            "DATABASE_URL",
            "PGPASSWORD",
            "COMSPEC",
        ] {
            assert!(
                !ALLOWED_ENV_VARS.contains(&forbidden),
                "{forbidden} must not be forwarded to CLI subprocess"
            );
        }
    }

    #[test]
    fn prompt_includes_scope_without_leaking_host_and_session_dir_cleans_up() {
        let request = sample_request(prism_core::Environment::Prod);
        let prompt = build_cli_prompt(&request);
        assert!(prompt.contains("Prod"));
        assert!(prompt.contains("metadata-only mode: true"));
        assert!(prompt.contains("c1"));
        assert!(prompt.contains("Previous question"));
        assert!(!prompt.contains("secret-db.internal"));

        let (dir, manifest_path, mcp_config_path) =
            prepare_session_dir(&request, Path::new("/bin/prism"), "tok-xyz").unwrap();
        let saved_dir = dir.path().to_path_buf();
        assert!(manifest_path.is_file());
        assert!(mcp_config_path.is_file());
        let mcp_json: Value =
            serde_json::from_slice(&std::fs::read(&mcp_config_path).unwrap()).unwrap();
        assert_eq!(
            mcp_json["mcpServers"]["prism"]["env"][MCP_SESSION_TOKEN_ENV],
            "tok-xyz"
        );
        drop(dir);
        assert!(
            !saved_dir.exists(),
            "temp session dir must be cleaned up on drop"
        );
    }

    #[tokio::test]
    async fn run_cli_agent_respects_cancel_and_reports_missing_binary() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let err = run_cli_agent(
            AiProviderKind::ClaudeCli,
            None,
            sample_request(prism_core::Environment::Dev),
            tx.clone(),
            cancelled,
        )
        .await
        .expect_err("pre-cancelled run must return Cancelled");
        assert!(matches!(err, CoreError::Cancelled));

        let err = run_cli_agent(
            AiProviderKind::ClaudeCli,
            Some("/nonexistent/prism-missing-cli-binary"),
            sample_request(prism_core::Environment::Dev),
            tx,
            CancellationToken::new(),
        )
        .await
        .expect_err("missing binary must return clear provider error");
        assert!(matches!(err, CoreError::Provider(msg) if msg.contains("was not found")));
    }
}
