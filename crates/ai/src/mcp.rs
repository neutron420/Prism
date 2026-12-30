//! Strictly read-only MCP (Model Context Protocol) stdio server for Prism.
//!
//! Invoked via `prism --mcp-stdio [--session-file <path>] [--env dev|test|prod]`.
//! Every tool delegates to Prism's existing `tools::execute` engine, forces `read_only = true`
//! on every isolated provider session, validates SQL through `sql_guard`, respects
//! `never_send_row_values`, redacts every output with `prism_core::redact::redact_secrets`,
//! and fails closed on `Environment::Prod` approval gates (no interactive approval channel exists
//! inside a headless stdio server).

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use prism_core::{
    AgentLimits, AgentPolicy, AgentScope, ApprovalDecision, Environment, JsonProfileStore,
    ProfileStore, ProviderRegistry, ScopedConnection, SecretStore,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::redact;
use crate::session::SessionCache;
use crate::tools::{self, ApprovalWaitTracker, ToolRunState};

/// Environment variable carrying the single-use ephemeral token for `--session-file` mode.
pub const MCP_SESSION_TOKEN_ENV: &str = "PRISM_MCP_SESSION_TOKEN";

/// Scoped connection entry persisted in the temporary session manifest written by `cli_bridge`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpScopedConnectionRef {
    /// Opaque connection alias exposed to the model (`c1`, `c2`, ...).
    pub alias: String,
    /// Profile UUID resolved from Prism's local `profiles.json`.
    pub profile_id: Uuid,
    /// Active database override, when selected in the UI.
    pub database: Option<String>,
}

/// Ephemeral session manifest passed from `cli_bridge` to `prism --mcp-stdio`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpSessionManifest {
    /// Single environment scope pinned for the lifetime of this MCP process.
    pub environment: Environment,
    /// When true, row/log/value tools hard-fail before touching any connection.
    pub never_send_row_values: bool,
    /// Random ephemeral secret token matched in constant time against [`MCP_SESSION_TOKEN_ENV`].
    pub token: String,
    /// Exact subset of connections exposed to the model.
    pub connections: Vec<McpScopedConnectionRef>,
}

/// Configuration for running the MCP stdio server.
pub struct McpServerContext {
    /// Active single-environment scope.
    pub scope: AgentScope,
    /// Security policy (`never_send_row_values` defaults to `true`).
    pub policy: AgentPolicy,
    /// Runtime limits.
    pub limits: AgentLimits,
    /// Registered provider factories.
    pub providers: Arc<ProviderRegistry>,
    /// Secret store used by providers (never exposed via MCP responses).
    pub secrets: Arc<dyn SecretStore>,
}

/// Constant-time byte comparison for ephemeral session tokens.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Loads and validates an ephemeral session manifest against `PRISM_MCP_SESSION_TOKEN`.
pub fn load_context_from_manifest(
    manifest_path: &Path,
    provided_token: &str,
    store: &dyn ProfileStore,
    providers: Arc<ProviderRegistry>,
    secrets: Arc<dyn SecretStore>,
) -> Result<McpServerContext, String> {
    let raw = std::fs::read_to_string(manifest_path)
        .map_err(|err| format!("failed to read MCP session manifest: {err}"))?;
    let manifest: McpSessionManifest =
        serde_json::from_str(&raw).map_err(|err| format!("invalid MCP session manifest: {err}"))?;
    if manifest.token.is_empty()
        || !constant_time_eq(manifest.token.as_bytes(), provided_token.as_bytes())
    {
        return Err("invalid or missing MCP session token".to_string());
    }
    let all_profiles = store
        .load_all()
        .map_err(|err| format!("failed to load profiles: {err}"))?;
    let mut connections = Vec::new();
    for entry in manifest.connections {
        if let Some(mut profile) = all_profiles
            .iter()
            .find(|p| p.id == entry.profile_id && p.environment == manifest.environment)
            .cloned()
        {
            // Hard read-only guarantee regardless of profile defaults.
            profile.read_only = true;
            connections.push(ScopedConnection {
                alias: entry.alias,
                profile,
                database: entry.database,
            });
        }
    }
    Ok(McpServerContext {
        scope: AgentScope {
            environment: manifest.environment,
            active: connections.first().map(|c| c.profile.id),
            connections,
        },
        policy: AgentPolicy {
            never_send_row_values: manifest.never_send_row_values,
            approved_prod_probes: false,
            approved_prod_logs: false,
            approved_prod_data: false,
        },
        limits: AgentLimits::default(),
        providers,
        secrets,
    })
}

/// Builds a standalone metadata-only context for external clients (Claude Desktop / Codex CLI).
pub fn build_standalone_context(
    environment: Environment,
    store: &dyn ProfileStore,
    providers: Arc<ProviderRegistry>,
    secrets: Arc<dyn SecretStore>,
) -> Result<McpServerContext, String> {
    let all_profiles = store
        .load_all()
        .map_err(|err| format!("failed to load profiles: {err}"))?;
    let connections = all_profiles
        .into_iter()
        .filter(|profile| profile.environment == environment)
        .enumerate()
        .map(|(index, mut profile)| {
            profile.read_only = true;
            ScopedConnection {
                alias: format!("c{}", index + 1),
                database: profile.database.clone(),
                profile,
            }
        })
        .collect();
    Ok(McpServerContext {
        scope: AgentScope {
            environment,
            active: None,
            connections,
        },
        policy: AgentPolicy {
            never_send_row_values: true,
            approved_prod_probes: false,
            approved_prod_logs: false,
            approved_prod_data: false,
        },
        limits: AgentLimits::default(),
        providers,
        secrets,
    })
}

/// Runs the MCP JSON-RPC 2.0 loop over stdin/stdout until EOF.
pub async fn run_stdio(
    session_file: Option<&Path>,
    standalone_env: Environment,
    providers: Arc<ProviderRegistry>,
    secrets: Arc<dyn SecretStore>,
) -> Result<(), String> {
    let store = JsonProfileStore::open_default()
        .map_err(|err| format!("failed to open Prism profile store: {err}"))?;
    let ctx = if let Some(path) = session_file {
        let token = std::env::var(MCP_SESSION_TOKEN_ENV)
            .map_err(|_| format!("missing {MCP_SESSION_TOKEN_ENV} environment variable"))?;
        load_context_from_manifest(path, &token, &store, providers, secrets)?
    } else {
        build_standalone_context(standalone_env, &store, providers, secrets)?
    };
    serve_stdio_with_context(ctx).await
}

/// Serves MCP JSON-RPC requests using an explicit [`McpServerContext`].
pub async fn serve_stdio_with_context(ctx: McpServerContext) -> Result<(), String> {
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    // Fail closed: headless MCP never grants interactive Prod approvals.
    let approval_drain = tokio::spawn(async move {
        while let Some(event) = event_rx.recv().await {
            if let prism_core::AgentEvent::ApprovalRequired { reply, .. } = event {
                let _ = reply.send(ApprovalDecision::Deny);
            }
        }
    });

    let sessions = Arc::new(SessionCache::new(ctx.providers, ctx.secrets));
    let state = Arc::new(ToolRunState {
        scope: ctx.scope,
        policy: ctx.policy,
        limits: ctx.limits,
        sessions: sessions.clone(),
        events: event_tx,
        conversation_approvals: Mutex::new(HashSet::new()),
        conversation_prod_logs: AtomicBool::new(false),
        conversation_prod_data: AtomicBool::new(false),
        approval_serial: tokio::sync::Mutex::new(()),
        approval_wait: ApprovalWaitTracker::new(),
    });

    let stdin = BufReader::new(tokio::io::stdin());
    let mut stdout = tokio::io::stdout();
    let mut lines = stdin.lines();
    let cancel = CancellationToken::new();

    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(response) = handle_jsonrpc_line(trimmed, &state, &cancel).await else {
            continue;
        };
        let encoded = serde_json::to_string(&response)
            .map_err(|err| format!("failed to serialize MCP response: {err}"))?;
        stdout
            .write_all(encoded.as_bytes())
            .await
            .map_err(|err| format!("failed to write MCP response: {err}"))?;
        stdout
            .write_all(b"\n")
            .await
            .map_err(|err| format!("failed to write MCP newline: {err}"))?;
        stdout
            .flush()
            .await
            .map_err(|err| format!("failed to flush MCP stdout: {err}"))?;
    }

    sessions.disconnect_all().await;
    drop(state);
    let _ = approval_drain.await;
    Ok(())
}

/// Strictly read-only MCP tool catalog exposed to external clients.
pub fn mcp_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "prism_list_connections",
            "description": "List connection aliases available in the active single-environment scope (no hosts, ports, or credentials).",
            "inputSchema": { "type": "object", "properties": {}, "required": [] }
        }),
        json!({
            "name": "prism_list_databases",
            "description": "List databases or catalogs visible to a scoped SQL connection.",
            "inputSchema": {
                "type": "object",
                "properties": { "connection": { "type": "string" } },
                "required": ["connection"]
            }
        }),
        json!({
            "name": "prism_search_schema",
            "description": "Search tables, views, and columns by metadata terms (never reads row values).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection": { "type": "string" },
                    "terms": { "type": "array", "items": { "type": "string" } },
                    "database": { "type": "string" }
                },
                "required": ["connection", "terms"]
            }
        }),
        json!({
            "name": "prism_describe_table",
            "description": "Describe columns, types, PK/FK, indexes, and triggers for up to 20 tables (zero row data).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection": { "type": "string" },
                    "objects": { "type": "array", "items": { "type": "string" }, "maxItems": 20 },
                    "database": { "type": "string" }
                },
                "required": ["connection", "objects"]
            }
        }),
        json!({
            "name": "prism_explain_sql",
            "description": "Return estimated execution plan for a safe read-only SELECT/WITH query.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection": { "type": "string" },
                    "sql": { "type": "string" },
                    "database": { "type": "string" }
                },
                "required": ["connection", "sql"]
            }
        }),
        json!({
            "name": "prism_propose_sql",
            "description": "Validate and return a proposed SQL statement for user review (never executes writes).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection": { "type": "string" },
                    "sql": { "type": "string" },
                    "explanation": { "type": "string" },
                    "database": { "type": "string" }
                },
                "required": ["connection", "sql"]
            }
        }),
        json!({
            "name": "prism_query_readonly",
            "description": "Run a single read-only SELECT/WITH query. Blocked in metadata-only mode and denied on Prod without interactive UI approval.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection": { "type": "string" },
                    "sql": { "type": "string" },
                    "purpose": { "type": "string" },
                    "database": { "type": "string" }
                },
                "required": ["connection", "sql", "purpose"]
            }
        }),
        json!({
            "name": "prism_redis_scan_keys",
            "description": "Scan Redis key names only (never reads values).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection": { "type": "string" },
                    "pattern": { "type": "string" },
                    "database": { "type": "integer" }
                },
                "required": ["connection"]
            }
        }),
        json!({
            "name": "prism_k8s_logs_tail",
            "description": "Return redacted tail of Kubernetes pod logs. Blocked in metadata-only mode and denied on Prod without interactive UI approval.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection": { "type": "string" },
                    "namespace": { "type": "string" },
                    "pod": { "type": "string" },
                    "container": { "type": "string" }
                },
                "required": ["connection", "namespace", "pod"]
            }
        }),
    ]
}

/// Maps public read-only MCP tool names to Prism's internal read-only agent tool names.
pub(crate) fn map_mcp_tool_name(name: &str) -> Option<&'static str> {
    match name {
        "prism_list_connections" => Some("list_connections"),
        "prism_list_databases" => Some("sql_list_databases"),
        "prism_search_schema" => Some("sql_search_schema"),
        "prism_describe_table" => Some("sql_describe"),
        "prism_explain_sql" => Some("sql_explain"),
        "prism_propose_sql" => Some("sql_propose"),
        "prism_query_readonly" => Some("sql_probe"),
        "prism_redis_scan_keys" => Some("redis_scan"),
        "prism_k8s_logs_tail" => Some("k8s_logs"),
        _ => None,
    }
}

/// Handles one newline-delimited JSON-RPC 2.0 request. Returns `None` for notifications.
pub(crate) async fn handle_jsonrpc_line(
    line: &str,
    state: &Arc<ToolRunState>,
    cancel: &CancellationToken,
) -> Option<Value> {
    let request: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(err) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("Parse error: {err}") }
            }));
        }
    };
    let id = request.get("id").cloned();
    let method = request
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();

    // Notifications carry no `id` and expect no reply.
    let id = id?;
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "prism-mcp", "version": env!("CARGO_PKG_VERSION") }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": mcp_tool_definitions() })),
        "tools/call" => {
            let params = request.get("params").cloned().unwrap_or(Value::Null);
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            Ok(execute_mcp_tool(name, &args, state, cancel).await)
        }
        _ => Err((-32601, format!("Method not found: {method}"))),
    };

    Some(match result {
        Ok(value) => json!({ "jsonrpc": "2.0", "id": id, "result": value }),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        }),
    })
}

async fn execute_mcp_tool(
    mcp_name: &str,
    args: &Value,
    state: &Arc<ToolRunState>,
    cancel: &CancellationToken,
) -> Value {
    let Some(internal_name) = map_mcp_tool_name(mcp_name) else {
        return json!({
            "isError": true,
            "content": [{ "type": "text", "text": format!("Rejected unknown or non-read-only tool `{mcp_name}`") }]
        });
    };

    if matches!(mcp_name, "prism_query_readonly" | "prism_k8s_logs_tail")
        && let Err(msg) = crate::policy::ensure_row_values_allowed(&state.policy, mcp_name)
    {
        return json!({
            "isError": true,
            "content": [{ "type": "text", "text": redact::redact_secrets(&msg) }]
        });
    }

    let translated_args = if mcp_name == "prism_k8s_logs_tail" {
        let mut map = args.as_object().cloned().unwrap_or_default();
        if let Some(pod) = map.remove("pod") {
            map.entry("kind".to_string())
                .or_insert_with(|| Value::String("Pod".to_string()));
            map.entry("name".to_string()).or_insert(pod);
        }
        Value::Object(map)
    } else {
        args.clone()
    };

    let call_id = format!("mcp-{}", Uuid::new_v4().simple());
    match tools::execute(
        internal_name,
        &translated_args,
        &call_id,
        state,
        cancel.clone(),
    )
    .await
    {
        Ok(output) => {
            let redacted = redact::redact_secrets(&output.body);
            let title = redact::redact_secrets(&output.title);
            let text = if redacted.is_empty() {
                title
            } else {
                format!("{title}\n\n{redacted}")
            };
            json!({
                "isError": false,
                "content": [{ "type": "text", "text": text }]
            })
        }
        Err(tools::ToolError::InvalidInput(msg)) | Err(tools::ToolError::Failed(msg)) => {
            json!({
                "isError": true,
                "content": [{ "type": "text", "text": redact::redact_secrets(&msg) }]
            })
        }
        Err(tools::ToolError::Cancelled) => {
            json!({
                "isError": true,
                "content": [{ "type": "text", "text": "Operation cancelled." }]
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prism_core::{
        AuthMethod, ConnectionProfile, InMemoryProfileStore, InMemorySecretStore, SecretKey,
        ServiceKind,
    };

    fn test_state(environment: Environment, never_send_row_values: bool) -> Arc<ToolRunState> {
        let mut profile = ConnectionProfile::new(
            "orders-db",
            ServiceKind::Postgres,
            environment,
            "db.internal",
            AuthMethod::Credentials {
                username: "reader".to_string(),
                secret_key: SecretKey::for_profile(Uuid::new_v4()),
            },
        );
        profile.read_only = true;
        let scope = AgentScope {
            environment,
            active: Some(profile.id),
            connections: vec![ScopedConnection {
                alias: "c1".to_string(),
                profile,
                database: Some("orders".to_string()),
            }],
        };
        let (tx, _rx) = mpsc::unbounded_channel();
        Arc::new(ToolRunState {
            scope,
            policy: AgentPolicy {
                never_send_row_values,
                approved_prod_probes: false,
                approved_prod_logs: false,
                approved_prod_data: false,
            },
            limits: AgentLimits::default(),
            sessions: Arc::new(SessionCache::new(
                Arc::new(ProviderRegistry::new()),
                Arc::new(InMemorySecretStore::new()),
            )),
            events: tx,
            conversation_approvals: Mutex::new(HashSet::new()),
            conversation_prod_logs: AtomicBool::new(false),
            conversation_prod_data: AtomicBool::new(false),
            approval_serial: tokio::sync::Mutex::new(()),
            approval_wait: ApprovalWaitTracker::new(),
        })
    }

    #[test]
    fn constant_time_eq_checks_length_and_content() {
        assert!(constant_time_eq(b"secret-token", b"secret-token"));
        assert!(!constant_time_eq(b"secret-token", b"secret-tokeN"));
        assert!(!constant_time_eq(b"short", b"longer"));
    }

    #[test]
    fn manifest_rejects_wrong_token_and_forces_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let manifest_path = dir.path().join("mcp-session.json");
        let store = InMemoryProfileStore::new();
        let mut dev = ConnectionProfile::new(
            "dev-pg",
            ServiceKind::Postgres,
            Environment::Dev,
            "127.0.0.1",
            AuthMethod::Credentials {
                username: "app".to_string(),
                secret_key: SecretKey::for_profile(Uuid::new_v4()),
            },
        );
        dev.read_only = false;
        let dev_id = dev.id;
        store.upsert(dev).unwrap();

        let manifest = McpSessionManifest {
            environment: Environment::Dev,
            never_send_row_values: true,
            token: "tok-123".to_string(),
            connections: vec![McpScopedConnectionRef {
                alias: "c1".to_string(),
                profile_id: dev_id,
                database: None,
            }],
        };
        std::fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();

        assert!(
            load_context_from_manifest(
                &manifest_path,
                "wrong",
                &store,
                Arc::new(ProviderRegistry::new()),
                Arc::new(InMemorySecretStore::new()),
            )
            .is_err()
        );

        let ctx = load_context_from_manifest(
            &manifest_path,
            "tok-123",
            &store,
            Arc::new(ProviderRegistry::new()),
            Arc::new(InMemorySecretStore::new()),
        )
        .unwrap();
        assert_eq!(ctx.scope.connections.len(), 1);
        assert!(
            ctx.scope.connections[0].profile.read_only,
            "MCP context must force read_only = true"
        );
    }

    #[tokio::test]
    async fn mcp_lists_only_readonly_tools_and_blocks_writes_and_row_values() {
        let state = test_state(Environment::Dev, true);
        let cancel = CancellationToken::new();

        let list = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
            &state,
            &cancel,
        )
        .await
        .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 9);
        assert!(tools.iter().all(|t| {
            let name = t["name"].as_str().unwrap();
            !name.contains("delete") && !name.contains("write") && !name.contains("drop")
        }));

        let list_conn = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"prism_list_connections","arguments":{}}}"#,
            &state,
            &cancel,
        )
        .await
        .unwrap();
        let body = list_conn["result"]["content"][0]["text"].as_str().unwrap();
        assert!(body.contains("c1"));
        assert!(
            !body.contains("db.internal"),
            "connection host must never leak"
        );

        // DELETE rejected before touching DB.
        let delete_res = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"prism_query_readonly","arguments":{"connection":"c1","sql":"DELETE FROM orders","purpose":"test"}}}"#,
            &state,
            &cancel,
        )
        .await
        .unwrap();
        assert_eq!(delete_res["result"]["isError"], true);

        // SELECT blocked when never_send_row_values == true.
        let select_res = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"prism_query_readonly","arguments":{"connection":"c1","sql":"SELECT * FROM orders LIMIT 5","purpose":"test"}}}"#,
            &state,
            &cancel,
        )
        .await
        .unwrap();
        assert_eq!(select_res["result"]["isError"], true);
        assert!(
            select_res["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("never send row values")
        );

        // PRAGMA query_only=OFF rejected.
        let pragma_res = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"prism_query_readonly","arguments":{"connection":"c1","sql":"PRAGMA query_only = OFF","purpose":"test"}}}"#,
            &state,
            &cancel,
        )
        .await
        .unwrap();
        assert_eq!(pragma_res["result"]["isError"], true);

        // Unknown / write-like tool rejected.
        let unknown_res = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"prism_exec_shell","arguments":{}}}"#,
            &state,
            &cancel,
        )
        .await
        .unwrap();
        assert_eq!(unknown_res["result"]["isError"], true);

        // describe tool advertises maxItems: 20.
        let describe = tools
            .iter()
            .find(|t| t["name"] == "prism_describe_table")
            .unwrap();
        assert_eq!(
            describe["inputSchema"]["properties"]["objects"]["maxItems"],
            20
        );
    }

    #[tokio::test]
    async fn mcp_protocol_handles_init_ping_notifications_and_errors() {
        let state = test_state(Environment::Dev, true);
        let cancel = CancellationToken::new();

        let init = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
            &state,
            &cancel,
        )
        .await
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "prism-mcp");

        let ping = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            &state,
            &cancel,
        )
        .await
        .unwrap();
        assert!(ping["result"].is_object());

        assert!(
            handle_jsonrpc_line(
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                &state,
                &cancel
            )
            .await
            .is_none(),
            "notifications carry no id and must emit no response"
        );

        let parse_err = handle_jsonrpc_line("{bad json", &state, &cancel)
            .await
            .unwrap();
        assert_eq!(parse_err["error"]["code"], -32700);

        let unknown_method = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":3,"method":"resources/delete"}"#,
            &state,
            &cancel,
        )
        .await
        .unwrap();
        assert_eq!(unknown_method["error"]["code"], -32601);
    }

    #[tokio::test]
    async fn standalone_context_isolates_environment_and_prod_fails_closed() {
        let store = InMemoryProfileStore::new();
        let mut dev = ConnectionProfile::new(
            "dev-pg",
            ServiceKind::Postgres,
            Environment::Dev,
            "dev.internal",
            AuthMethod::Credentials {
                username: "app".to_string(),
                secret_key: SecretKey::for_profile(Uuid::new_v4()),
            },
        );
        dev.read_only = false;
        let mut prod = ConnectionProfile::new(
            "prod-pg",
            ServiceKind::Postgres,
            Environment::Prod,
            "prod.internal",
            AuthMethod::Credentials {
                username: "app".to_string(),
                secret_key: SecretKey::for_profile(Uuid::new_v4()),
            },
        );
        prod.read_only = false;
        store.upsert(dev).unwrap();
        store.upsert(prod).unwrap();

        let dev_ctx = build_standalone_context(
            Environment::Dev,
            &store,
            Arc::new(ProviderRegistry::new()),
            Arc::new(InMemorySecretStore::new()),
        )
        .unwrap();
        assert_eq!(dev_ctx.scope.connections.len(), 1);
        assert_eq!(
            dev_ctx.scope.connections[0].profile.environment,
            Environment::Dev
        );
        assert!(dev_ctx.scope.connections[0].profile.read_only);
        assert!(dev_ctx.policy.never_send_row_values);

        // Even with never_send_row_values=false, headless MCP has no approval channel on Prod.
        let prod_state = test_state(Environment::Prod, false);
        let cancel = CancellationToken::new();
        let res = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"prism_query_readonly","arguments":{"connection":"c1","sql":"SELECT 1","purpose":"probe"}}}"#,
            &prod_state,
            &cancel,
        )
        .await
        .unwrap();
        assert_eq!(res["result"]["isError"], true);
        let text = res["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("approval") || text.contains("no UI listener"),
            "Prod probe must fail closed without UI approval: {text}"
        );
    }

    #[tokio::test]
    async fn k8s_logs_tail_blocked_in_metadata_only_mode() {
        let mut k8s = ConnectionProfile::new(
            "dev-k8s",
            ServiceKind::Kubernetes,
            Environment::Dev,
            "k8s.internal",
            AuthMethod::ApiToken {
                username: None,
                secret_key: SecretKey::for_profile(Uuid::new_v4()),
            },
        );
        k8s.read_only = true;
        let (tx, _rx) = mpsc::unbounded_channel();
        let state = Arc::new(ToolRunState {
            scope: AgentScope {
                environment: Environment::Dev,
                active: Some(k8s.id),
                connections: vec![ScopedConnection {
                    alias: "k1".to_string(),
                    profile: k8s,
                    database: None,
                }],
            },
            policy: AgentPolicy::default(),
            limits: AgentLimits::default(),
            sessions: Arc::new(SessionCache::new(
                Arc::new(ProviderRegistry::new()),
                Arc::new(InMemorySecretStore::new()),
            )),
            events: tx,
            conversation_approvals: Mutex::new(HashSet::new()),
            conversation_prod_logs: AtomicBool::new(false),
            conversation_prod_data: AtomicBool::new(false),
            approval_serial: tokio::sync::Mutex::new(()),
            approval_wait: ApprovalWaitTracker::new(),
        });
        let res = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"prism_k8s_logs_tail","arguments":{"connection":"k1","namespace":"default","pod":"api-1"}}}"#,
            &state,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(res["result"]["isError"], true);
        assert!(
            res["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("never send row values")
        );
    }
}
