//! Read-only MCP client configuration generator for external AI tools.
//!
//! Generates ready-to-copy snippets for Claude Desktop, Claude Code CLI, Cursor, Codex CLI, and
//! VS Code pointing at Prism's single-binary `prism --mcp-stdio --env <env>` server. Never embeds
//! API keys, passwords, tokens, or raw session secrets: optional credentials are referenced solely
//! by validated environment variable names.

use serde_json::{Map, Value, json};

use crate::profile::Environment;

/// Environment variable name read by `prism --mcp-stdio` when using a session manifest.
pub const MCP_SESSION_TOKEN_ENV: &str = "PRISM_MCP_SESSION_TOKEN";

/// External MCP client format supported by Prism's configuration exporter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum McpClientTarget {
    /// Claude Desktop (`claude_desktop_config.json`).
    ClaudeDesktop,
    /// Claude Code CLI (`claude mcp add ...`).
    ClaudeCode,
    /// Cursor IDE (`.cursor/mcp.json`).
    Cursor,
    /// OpenAI Codex CLI (`~/.codex/config.toml`).
    CodexCli,
    /// Visual Studio Code (`.vscode/mcp.json`).
    VsCode,
}

impl McpClientTarget {
    /// All supported client targets in UI display order.
    pub const ALL: [Self; 5] = [
        Self::ClaudeDesktop,
        Self::ClaudeCode,
        Self::Cursor,
        Self::CodexCli,
        Self::VsCode,
    ];

    /// Display label for tabs and menus.
    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeDesktop => "Claude Desktop",
            Self::ClaudeCode => "Claude Code",
            Self::Cursor => "Cursor",
            Self::CodexCli => "Codex CLI",
            Self::VsCode => "VS Code",
        }
    }

    /// Output syntax format emitted for this target.
    pub fn format(self) -> McpConfigFormat {
        match self {
            Self::ClaudeDesktop | Self::Cursor | Self::VsCode => McpConfigFormat::Json,
            Self::CodexCli => McpConfigFormat::Toml,
            Self::ClaudeCode => McpConfigFormat::Shell,
        }
    }

    /// Typical configuration file location hint shown in the UI.
    pub fn config_path_hint(self) -> &'static str {
        match self {
            Self::ClaudeDesktop => {
                "%APPDATA%\\Claude\\claude_desktop_config.json (macOS: ~/Library/Application Support/Claude/claude_desktop_config.json)"
            }
            Self::ClaudeCode => "Run in your terminal (adds to Claude Code MCP config)",
            Self::Cursor => ".cursor/mcp.json (or ~/.cursor/mcp.json)",
            Self::CodexCli => "~/.codex/config.toml",
            Self::VsCode => ".vscode/mcp.json",
        }
    }

    /// Whether this client expands optional environment-variable references safely in config.
    ///
    /// Claude Desktop does not expand `${VAR}` placeholders in `claude_desktop_config.json`, so
    /// placeholders would be forwarded literally to the child process.
    pub fn supports_env_var_refs(self) -> bool {
        !matches!(self, Self::ClaudeDesktop)
    }
}

/// Output syntax format for a rendered MCP configuration snippet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpConfigFormat {
    /// Pretty-printed JSON object.
    Json,
    /// TOML table snippet.
    Toml,
    /// Shell command invocation.
    Shell,
}

impl McpConfigFormat {
    /// Short badge text for the format.
    pub fn label(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::Toml => "TOML",
            Self::Shell => "Shell",
        }
    }
}

/// Rendered MCP configuration snippet ready to preview and copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpSnippet {
    /// Target client format.
    pub target: McpClientTarget,
    /// Environment scope passed explicitly via `--env`.
    pub environment: Environment,
    /// Syntax format of [`Self::content`].
    pub format: McpConfigFormat,
    /// Validated configuration snippet (never contains secret values).
    pub content: String,
    /// Typical config file path or usage instruction.
    pub file_hint: &'static str,
    /// Optional note explaining client-specific env-var handling or limitations.
    pub env_var_note: Option<String>,
}

/// Validation failure returned when generating an MCP configuration snippet.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum McpConfigError {
    /// Executable path was empty or whitespace-only.
    #[error("Prism executable path must not be empty.")]
    EmptyExePath,
    /// Executable path contained ASCII control characters (`\0`, `\r`, `\n`, etc.).
    #[error("Prism executable path must not contain control characters.")]
    ControlCharacters,
    /// Environment variable name was invalid or looked like a literal secret value.
    #[error(
        "Invalid environment variable name; use ASCII letters, digits, and underscores only \
         (starting with a letter or underscore, for example `PRISM_MCP_SESSION_TOKEN`)."
    )]
    InvalidEnvVarName,
}

/// Validates the Prism executable path before embedding it in JSON, TOML, or shell output.
pub fn validate_exe_path(path: &str) -> Result<String, McpConfigError> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(McpConfigError::EmptyExePath);
    }
    if trimmed.chars().any(char::is_control) {
        return Err(McpConfigError::ControlCharacters);
    }
    Ok(trimmed.to_string())
}

/// Validates an environment variable name so secret values cannot be pasted as env refs.
pub fn validate_env_var_name(name: &str) -> Result<String, McpConfigError> {
    let trimmed = name.trim();
    let mut chars = trimmed.chars();
    let valid_first = chars
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_');
    let valid_rest = chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
    if !valid_first || !valid_rest {
        return Err(McpConfigError::InvalidEnvVarName);
    }
    Ok(trimmed.to_string())
}

fn env_slug(environment: Environment) -> &'static str {
    match environment {
        Environment::Dev => "dev",
        Environment::Test => "test",
        Environment::Prod => "prod",
    }
}

/// Escapes a string as a TOML basic string (`"..."`).
fn toml_basic_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            '\u{08}' => out.push_str(r"\b"),
            '\t' => out.push_str(r"\t"),
            '\n' => out.push_str(r"\n"),
            '\u{0C}' => out.push_str(r"\f"),
            '\r' => out.push_str(r"\r"),
            c if c.is_control() => {
                out.push_str(&format!(r"\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Quotes a command argument safely for copy-paste into a shell command line.
fn shell_quote_arg(value: &str) -> String {
    // Windows drive paths (`C:\...`) or UNC paths keep literal backslashes inside double quotes
    // while escaping any embedded `"` or `$` / `` ` ``.
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str(r#"\""#),
            '$' => out.push_str(r"\$"),
            '`' => out.push_str(r"\`"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Generates a read-only, single-environment MCP config snippet with no embedded secrets.
pub fn render_mcp_config(
    target: McpClientTarget,
    exe_path: &str,
    environment: Environment,
) -> Result<McpSnippet, McpConfigError> {
    render_mcp_config_with_env_refs(target, exe_path, environment, &[])
}

/// Generates a read-only, single-environment MCP config snippet referencing optional environment
/// variable names (never literal secret values).
pub fn render_mcp_config_with_env_refs(
    target: McpClientTarget,
    exe_path: &str,
    environment: Environment,
    env_var_refs: &[&str],
) -> Result<McpSnippet, McpConfigError> {
    let exe = validate_exe_path(exe_path)?;
    let mut validated_vars = Vec::with_capacity(env_var_refs.len());
    for raw in env_var_refs {
        let name = validate_env_var_name(raw)?;
        if !validated_vars.contains(&name) {
            validated_vars.push(name);
        }
    }

    let slug = env_slug(environment);
    let server_name = format!("prism-{slug}");
    let args = vec!["--mcp-stdio", "--env", slug];

    let mut env_var_note = None;
    let content = match target {
        McpClientTarget::ClaudeDesktop => {
            if !validated_vars.is_empty() {
                env_var_note = Some(
                    "Claude Desktop does not expand `${VAR}` placeholders in \
                     claude_desktop_config.json, so env references were omitted to avoid passing \
                     literal placeholders to Prism. Standalone mode uses your OS keyring without \
                     a session token."
                        .to_string(),
                );
            }
            let mut server = Map::new();
            server.insert("command".to_string(), Value::String(exe));
            server.insert("args".to_string(), json!(args));
            let mut servers = Map::new();
            servers.insert(server_name, Value::Object(server));
            let root = json!({ "mcpServers": servers });
            serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".to_string())
        }
        McpClientTarget::Cursor => {
            let mut server = Map::new();
            server.insert("command".to_string(), Value::String(exe));
            server.insert("args".to_string(), json!(args));
            if !validated_vars.is_empty() {
                let mut env_map = Map::new();
                for var in &validated_vars {
                    env_map.insert(var.clone(), Value::String(format!("${{env:{var}}}")));
                }
                server.insert("env".to_string(), Value::Object(env_map));
            }
            let mut servers = Map::new();
            servers.insert(server_name, Value::Object(server));
            let root = json!({ "mcpServers": servers });
            serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".to_string())
        }
        McpClientTarget::VsCode => {
            let mut server = Map::new();
            server.insert("type".to_string(), Value::String("stdio".to_string()));
            server.insert("command".to_string(), Value::String(exe));
            server.insert("args".to_string(), json!(args));
            if !validated_vars.is_empty() {
                let mut env_map = Map::new();
                for var in &validated_vars {
                    env_map.insert(var.clone(), Value::String(format!("${{env:{var}}}")));
                }
                server.insert("env".to_string(), Value::Object(env_map));
            }
            let mut servers = Map::new();
            servers.insert(server_name, Value::Object(server));
            let root = json!({ "servers": servers });
            serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".to_string())
        }
        McpClientTarget::CodexCli => {
            let toml_section = format!("prism_{slug}");
            let mut lines = vec![
                format!("[mcp_servers.{toml_section}]"),
                format!("command = {}", toml_basic_string(&exe)),
                format!(
                    "args = [{}]",
                    args.iter()
                        .map(|arg| toml_basic_string(arg))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ];
            if !validated_vars.is_empty() {
                let vars = validated_vars
                    .iter()
                    .map(|var| toml_basic_string(var))
                    .collect::<Vec<_>>()
                    .join(", ");
                lines.push(format!("env_vars = [{vars}]"));
            }
            lines.join("\n")
        }
        McpClientTarget::ClaudeCode => {
            let mut parts = vec!["claude".to_string(), "mcp".to_string(), "add".to_string()];
            if !validated_vars.is_empty() {
                for var in &validated_vars {
                    parts.push("--env".to_string());
                    // Single-quote so PowerShell/Bash/Zsh keep `${VAR}` literal for Claude Code
                    // runtime expansion (verified on Claude Code 2.1.219).
                    parts.push(format!("'{var}=${{{var}}}'"));
                }
                // Separate variadic `--env` from the positional server name.
                parts.push("--transport".to_string());
                parts.push("stdio".to_string());
                env_var_note = Some(
                    "Use this single-quoted `--env` command in PowerShell, Bash, or Zsh (Claude \
                     Code expands `${VAR}` at server startup). On Windows cmd.exe, single quotes \
                     are not stripped — use double quotes around `VAR=${VAR}` or edit .mcp.json \
                     directly."
                        .to_string(),
                );
            }
            parts.push(server_name);
            parts.push("--".to_string());
            parts.push(shell_quote_arg(&exe));
            for arg in args {
                parts.push(arg.to_string());
            }
            parts.join(" ")
        }
    };

    Ok(McpSnippet {
        target,
        environment,
        format: target.format(),
        content,
        file_hint: target.config_path_hint(),
        env_var_note,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN_PATH: &str = r"C:\Users\R.K Singh\AppData\Local\Programs\Prism\prism.exe";
    const MAC_PATH: &str = "/Applications/Prism.app/Contents/MacOS/prism";
    const LINUX_PATH: &str = "/usr/bin/prism";

    #[test]
    fn generates_valid_json_for_claude_desktop_cursor_and_vscode() {
        for target in [
            McpClientTarget::ClaudeDesktop,
            McpClientTarget::Cursor,
            McpClientTarget::VsCode,
        ] {
            let snippet = render_mcp_config_with_env_refs(
                target,
                WIN_PATH,
                Environment::Dev,
                &[MCP_SESSION_TOKEN_ENV],
            )
            .expect("valid JSON snippet");
            assert_eq!(snippet.format, McpConfigFormat::Json);
            let parsed: Value = serde_json::from_str(&snippet.content).expect("valid JSON");
            let root_key = if target == McpClientTarget::VsCode {
                "servers"
            } else {
                "mcpServers"
            };
            let entry = &parsed[root_key]["prism-dev"];
            assert_eq!(entry["command"].as_str(), Some(WIN_PATH));
            assert_eq!(entry["args"], json!(["--mcp-stdio", "--env", "dev"]));
            if target == McpClientTarget::ClaudeDesktop {
                // Claude Desktop does not expand `${VAR}` placeholders; omit `env` and explain why.
                assert!(entry.get("env").is_none());
                assert!(!snippet.content.contains("${PRISM_MCP_SESSION_TOKEN}"));
                assert!(
                    snippet
                        .env_var_note
                        .as_deref()
                        .is_some_and(|n| n.contains("Claude Desktop does not expand"))
                );
            } else {
                assert_eq!(
                    entry["env"][MCP_SESSION_TOKEN_ENV].as_str(),
                    Some("${env:PRISM_MCP_SESSION_TOKEN}")
                );
                assert!(snippet.env_var_note.is_none());
            }
            if target == McpClientTarget::VsCode {
                assert_eq!(entry["type"].as_str(), Some("stdio"));
            }
        }
    }

    #[test]
    fn generates_valid_toml_for_codex_with_windows_escaping() {
        let snippet = render_mcp_config_with_env_refs(
            McpClientTarget::CodexCli,
            WIN_PATH,
            Environment::Prod,
            &[MCP_SESSION_TOKEN_ENV],
        )
        .expect("valid TOML snippet");
        assert_eq!(snippet.format, McpConfigFormat::Toml);
        assert!(snippet.content.contains("[mcp_servers.prism_prod]"));
        assert!(snippet.content.contains(
            r#"command = "C:\\Users\\R.K Singh\\AppData\\Local\\Programs\\Prism\\prism.exe""#
        ));
        assert!(
            snippet
                .content
                .contains(r#"args = ["--mcp-stdio", "--env", "prod"]"#)
        );
        assert!(
            snippet
                .content
                .contains(r#"env_vars = ["PRISM_MCP_SESSION_TOKEN"]"#)
        );
    }

    #[test]
    fn generates_claude_code_shell_command_across_platforms() {
        let win = render_mcp_config(McpClientTarget::ClaudeCode, WIN_PATH, Environment::Test)
            .expect("win shell");
        assert_eq!(win.format, McpConfigFormat::Shell);
        assert_eq!(
            win.content,
            format!(r#"claude mcp add prism-test -- "{WIN_PATH}" --mcp-stdio --env test"#)
        );

        let with_env = render_mcp_config_with_env_refs(
            McpClientTarget::ClaudeCode,
            MAC_PATH,
            Environment::Dev,
            &[MCP_SESSION_TOKEN_ENV],
        )
        .expect("mac shell with env ref");
        assert_eq!(
            with_env.content,
            format!(
                r#"claude mcp add --env 'PRISM_MCP_SESSION_TOKEN=${{PRISM_MCP_SESSION_TOKEN}}' --transport stdio prism-dev -- "{MAC_PATH}" --mcp-stdio --env dev"#
            )
        );
        assert!(
            with_env
                .env_var_note
                .as_deref()
                .is_some_and(|n| n.contains("PowerShell") && n.contains("cmd.exe"))
        );
        assert!(win.env_var_note.is_none());

        let linux = render_mcp_config(McpClientTarget::ClaudeDesktop, LINUX_PATH, Environment::Dev)
            .expect("linux json");
        let parsed: Value = serde_json::from_str(&linux.content).unwrap();
        assert_eq!(parsed["mcpServers"]["prism-dev"]["command"], LINUX_PATH);
    }

    #[test]
    fn rejects_empty_paths_control_chars_and_secret_like_env_names() {
        for bad in [
            "",
            "   ",
            "prism\n.exe",
            "prism\r.exe",
            "prism\0.exe",
            "prism\t.exe",
        ] {
            assert!(render_mcp_config(McpClientTarget::Cursor, bad, Environment::Dev).is_err());
        }

        for bad_var in [
            "",
            "sk-secret-key",
            "TOKEN=value",
            "1BAD",
            "HAS SPACE",
            "A\nB",
        ] {
            let err = render_mcp_config_with_env_refs(
                McpClientTarget::Cursor,
                LINUX_PATH,
                Environment::Dev,
                &[bad_var],
            )
            .unwrap_err();
            assert_eq!(err, McpConfigError::InvalidEnvVarName);
            assert!(!err.to_string().contains("=value"));
            assert!(!err.to_string().contains("sk-secret-key"));
        }
    }

    #[test]
    fn omits_env_block_when_no_env_refs_requested_and_deduplicates_vars() {
        let plain = render_mcp_config(McpClientTarget::ClaudeDesktop, LINUX_PATH, Environment::Dev)
            .unwrap();
        let parsed: Value = serde_json::from_str(&plain.content).unwrap();
        assert!(parsed["mcpServers"]["prism-dev"].get("env").is_none());

        let deduped = render_mcp_config_with_env_refs(
            McpClientTarget::CodexCli,
            LINUX_PATH,
            Environment::Dev,
            &[MCP_SESSION_TOKEN_ENV, MCP_SESSION_TOKEN_ENV],
        )
        .unwrap();
        assert_eq!(deduped.content.matches(MCP_SESSION_TOKEN_ENV).count(), 1);
    }

    #[test]
    fn escapes_quotes_and_special_shell_chars_safely() {
        let tricky = r#"C:\Apps\Prism "Test"\prism.exe"#;
        let json_snip =
            render_mcp_config(McpClientTarget::VsCode, tricky, Environment::Dev).unwrap();
        let parsed: Value = serde_json::from_str(&json_snip.content).unwrap();
        assert_eq!(parsed["servers"]["prism-dev"]["command"], tricky);

        let toml_snip =
            render_mcp_config(McpClientTarget::CodexCli, tricky, Environment::Dev).unwrap();
        assert!(
            toml_snip
                .content
                .contains(r#"command = "C:\\Apps\\Prism \"Test\"\\prism.exe""#)
        );

        let shell_snip = render_mcp_config(
            McpClientTarget::ClaudeCode,
            "/tmp/$HOME/`id`/prism",
            Environment::Dev,
        )
        .unwrap();
        assert!(shell_snip.content.contains(r#""/tmp/\$HOME/\`id\`/prism""#));
    }
}
