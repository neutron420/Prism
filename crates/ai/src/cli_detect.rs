//! Official local CLI discovery for Claude Code (`claude`) and Codex CLI (`codex`).
//!
//! Prism never reads or stores CLI credentials or OAuth tokens. This module only locates
//! installed official binaries on `PATH` / standard user directories and invokes `--version`
//! directly without a shell.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use prism_core::AiProviderKind;
use tokio::process::Command;

const VERSION_TIMEOUT: Duration = Duration::from_secs(2);

/// One detected local CLI executable ready to bridge with Prism's read-only MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedCli {
    /// CLI provider kind (`ClaudeCli` or `CodexCli`).
    pub kind: AiProviderKind,
    /// Resolved executable path (never a shell command string).
    pub binary_path: PathBuf,
    /// Optional npm JS entrypoint when Windows only provides a `.cmd` shim.
    pub node_script: Option<PathBuf>,
    /// Reported `--version` string (first non-empty line).
    pub version: String,
}

/// Returns candidate binary names for a CLI provider.
pub fn binary_stem(kind: AiProviderKind) -> Option<&'static str> {
    match kind {
        AiProviderKind::ClaudeCli => Some("claude"),
        AiProviderKind::CodexCli => Some("codex"),
        _ => None,
    }
}

/// Resolves the executable path (and optional Node script for Windows `.cmd` npm shims)
/// without invoking a shell.
pub fn locate_cli(
    kind: AiProviderKind,
    override_path: Option<&str>,
) -> Option<(PathBuf, Option<PathBuf>)> {
    if let Some(raw) = override_path.map(str::trim).filter(|p| !p.is_empty()) {
        let path = PathBuf::from(raw);
        if path.is_file() {
            return resolve_path_entry(&path);
        }
        return None;
    }

    let stem = binary_stem(kind)?;
    let mut candidates = Vec::new();
    if let Some(path_env) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_env) {
            push_platform_candidates(&mut candidates, &dir, stem);
        }
    }
    for dir in well_known_install_dirs() {
        push_platform_candidates(&mut candidates, &dir, stem);
    }

    for candidate in candidates {
        if candidate.is_file()
            && let Some(resolved) = resolve_path_entry(&candidate)
        {
            return Some(resolved);
        }
    }
    None
}

fn push_platform_candidates(out: &mut Vec<PathBuf>, dir: &Path, stem: &str) {
    #[cfg(windows)]
    {
        out.push(dir.join(format!("{stem}.exe")));
        out.push(dir.join(stem));
        out.push(dir.join(format!("{stem}.cmd")));
    }
    #[cfg(not(windows))]
    {
        out.push(dir.join(stem));
    }
}

fn well_known_install_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let home = PathBuf::from(profile);
            dirs.push(home.join(".local").join("bin"));
            dirs.push(home.join(".claude").join("local"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let local = PathBuf::from(local);
            dirs.push(local.join("Programs").join("claude"));
            dirs.push(local.join("Programs").join("codex"));
        }
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(appdata).join("npm"));
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            dirs.push(home.join(".local").join("bin"));
            dirs.push(home.join(".npm-global").join("bin"));
        }
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    dirs
}

/// On Windows, npm installs `.cmd` shims. To guarantee zero `cmd /c` shell invocation,
/// parse the referenced `.js` entrypoint inside the shim and invoke `node.exe` directly.
fn resolve_path_entry(path: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    #[cfg(windows)]
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
    {
        let script = parse_npm_cmd_shim(path)?;
        let node = locate_node_binary(path.parent())?;
        return Some((node, Some(script)));
    }
    Some((path.to_path_buf(), None))
}

#[cfg(any(windows, test))]
pub(crate) fn parse_npm_cmd_shim_text(shim_dir: &Path, text: &str) -> Option<PathBuf> {
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if !(lower.contains(".js") || lower.contains(".mjs") || lower.contains(".cjs")) {
            continue;
        }
        for token in line.split('"') {
            let trimmed = token.trim();
            if !(trimmed.ends_with(".js") || trimmed.ends_with(".mjs") || trimmed.ends_with(".cjs"))
            {
                continue;
            }
            let replaced = trimmed
                .replace("%dp0%", &format!("{}\\", shim_dir.display()))
                .replace("%~dp0", &format!("{}\\", shim_dir.display()))
                .replace("%_prog%", "");
            let cleaned = replaced.trim_start_matches('\\');
            let candidate =
                PathBuf::from(if replaced.starts_with("\\\\") || replaced.contains(':') {
                    replaced
                } else {
                    cleaned.to_string()
                });
            if candidate.is_absolute() {
                return Some(candidate);
            }
            return Some(shim_dir.join(candidate));
        }
    }
    None
}

#[cfg(windows)]
fn parse_npm_cmd_shim(path: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(path).ok()?;
    let script = parse_npm_cmd_shim_text(path.parent()?, &text)?;
    script.is_file().then_some(script)
}

#[cfg(windows)]
fn locate_node_binary(shim_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = shim_dir {
        let beside = dir.join("node.exe");
        if beside.is_file() {
            return Some(beside);
        }
    }
    if let Some(path_env) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_env) {
            let candidate = dir.join("node.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let fallback = PathBuf::from(r"C:\Program Files\nodejs\node.exe");
    fallback.is_file().then_some(fallback)
}

/// Probes `--version` with a strict 2-second timeout and zero shell interpolation.
pub async fn probe_cli(kind: AiProviderKind, override_path: Option<&str>) -> Option<DetectedCli> {
    let (binary_path, node_script) = locate_cli(kind, override_path)?;
    let mut cmd = Command::new(&binary_path);
    if let Some(script) = &node_script {
        cmd.arg(script);
    }
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(VERSION_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = if !output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stdout).into_owned()
    } else {
        String::from_utf8_lossy(&output.stderr).into_owned()
    };
    let version = parse_version_output(&raw)?;
    Some(DetectedCli {
        kind,
        binary_path,
        node_script,
        version,
    })
}

/// Extracts the first non-empty line from `--version` output (capped for UI safety).
pub fn parse_version_output(raw: &str) -> Option<String> {
    raw.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(80).collect())
}

/// Detects both official local CLI tools (`claude` and `codex`) in parallel.
pub async fn detect_all_clis() -> Vec<DetectedCli> {
    let (claude, codex) = tokio::join!(
        probe_cli(AiProviderKind::ClaudeCli, None),
        probe_cli(AiProviderKind::CodexCli, None),
    );
    let mut found = Vec::new();
    if let Some(cli) = claude {
        found.push(cli);
    }
    if let Some(cli) = codex {
        found.push(cli);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_stems_only_exist_for_cli_providers() {
        assert_eq!(binary_stem(AiProviderKind::ClaudeCli), Some("claude"));
        assert_eq!(binary_stem(AiProviderKind::CodexCli), Some("codex"));
        assert_eq!(binary_stem(AiProviderKind::OpenAiCompatible), None);
        assert_eq!(binary_stem(AiProviderKind::Anthropic), None);
    }

    #[test]
    fn parses_version_output_and_caps_length() {
        assert_eq!(
            parse_version_output("\n  1.0.42 (Claude Code) \nextra").as_deref(),
            Some("1.0.42 (Claude Code)")
        );
        assert_eq!(parse_version_output("  \n  "), None);
        let long = "v".repeat(200);
        assert_eq!(parse_version_output(&long).unwrap().len(), 80);
    }

    #[test]
    fn parses_windows_npm_cmd_shim_without_shell() {
        let dir = Path::new(r"C:\Users\dev\AppData\Roaming\npm");
        let shim = r#"@ECHO off
GOTO start
:find_dp0
SET dp0=%~dp0
EXIT /b
:start
endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & "%_prog%"  "%dp0%\node_modules\@anthropic-ai\claude-code\cli.js" %*
"#;
        let resolved = parse_npm_cmd_shim_text(dir, shim).expect("js entrypoint parsed");
        assert!(
            resolved
                .to_string_lossy()
                .ends_with(r"node_modules\@anthropic-ai\claude-code\cli.js"),
            "unexpected path: {}",
            resolved.display()
        );
    }
}
