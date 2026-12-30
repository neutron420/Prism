//! Core domain models, traits, and storage for Prism.
//!
//! This crate is the only layer shared between the GPUI front end and the infrastructure
//! providers. It deliberately depends on no database, cloud or UI crate: the UI talks to providers
//! exclusively through the traits defined in [`provider`].

pub mod agent;
pub mod ai;
pub mod conn_uri;
pub mod csv_import;
pub mod diagram;
pub mod document;
pub mod error;
pub mod export;
pub mod import;
pub mod log_level;
pub mod mcp_config;
pub mod mongo_uri;
pub mod object_info;
pub mod plan;
pub mod profile;
pub mod provider;
pub mod query_history;
pub mod redact;
pub mod resource;
pub mod role_ddl;
pub mod secrets;
pub mod shell;
pub mod sql_admin;
pub mod sql_edit;
pub mod sql_guard;
pub mod sql_util;
pub mod storage;

pub use agent::{
    AgentEvent, AgentFocus, AgentLimits, AgentOutcome, AgentPolicy, AgentRequest, AgentScope,
    ApprovalDecision, ApprovalKind, ApprovalPreview, ChatRole, ChatTurn, Evidence,
    SavedCopilotConversation, SavedCopilotTurn, ScopedConnection, SqlProposal, SqlVerification,
    ToolCallingSupport,
};
pub use ai::{
    AI_ANTHROPIC_API_KEY_SECRET, AI_API_KEY_SECRET, AI_GEMINI_API_KEY_SECRET, AiAssistant,
    AiConfig, AiProviderKind, DEFAULT_MAX_ROWS_TO_MODEL, LogAnalysisRequest, LogAnalysisResponse,
    MAX_ROWS_TO_MODEL_CAP, SqlAssistMode, SqlAssistRequest, SqlAssistResponse,
};
pub use conn_uri::{ParsedConnectionUri, UriParseError, parse_connection_uri};
pub use csv_import::{
    CsvImportPreview, InferredColumn, InferredSqlType, MAX_CSV_COLUMNS, MAX_CSV_PREVIEW_BYTES,
    MAX_CSV_SAMPLE_ROWS, build_create_table_ddl, detect_delimiter, preview_csv_file,
    preview_csv_from_reader,
};
pub use diagram::{
    DiagramColumn, DiagramRelation, DiagramSchema, DiagramScope, DiagramTable, MAX_DIAGRAM_TABLES,
    TableId, to_mermaid,
};
pub use document::{
    CollectionIndexInfo, CollectionRef, CollectionType, DocumentAggregateRequest,
    DocumentFindRequest, DocumentPage, DocumentProvider, DocumentRow, pipeline_is_write,
};
pub use error::{CoreError, CoreResult};
pub use export::{
    CsvOptions, cell_to_json, csv_field, hex_bytes, neutralize_formula, write_csv, write_json,
};
pub use import::{ImportReport, ImportedConnection, SkippedConnection};
pub use log_level::LogLevel;
pub use mcp_config::{
    MCP_SESSION_TOKEN_ENV, McpClientTarget, McpConfigError, McpConfigFormat, McpSnippet,
    render_mcp_config, render_mcp_config_with_env_refs, validate_env_var_name, validate_exe_path,
};
pub use mongo_uri::{
    append_query_param, database, has_userinfo, hosts, inject_userinfo, is_mongo_uri, is_srv_uri,
    query_param, split_userinfo,
};
pub use object_info::{ForeignKey, ObjectColumn, ObjectDetails, ObjectIndex, TriggerInfo};
pub use plan::{
    Bottleneck, DetailKind, ExecutionPlan, ExplainMode, ExplainRequest, MissingIndex, NodeId,
    NodeKind, PlanCost, PlanDetail, PlanFormat, PlanIo, PlanNode, PlanRows, PlanTime, PlanWarning,
    Severity, WarningKind, analyze_plan, parse_mssql_showplan, parse_mssql_showplans,
    parse_postgres_plan, pretty_raw, raw_only_plan,
};
pub use profile::{
    AuthKind, AuthMethod, ConnectionColor, ConnectionProfile, Environment, PROFILE_SCHEMA_VERSION,
    SecretKey, ServiceKind, SshAuthMethod, SshTunnelConfig, TlsMode,
};
pub use provider::{
    BuildCommit, BuildDetails, BuildParameter, BuildStatus, BuildSummary, CancellationToken,
    CellValue, CiCdProvider, ColumnMeta, ConnectionProvider, ExchangeInfo, JobSummary, KeyScanPage,
    KeyValueProvider, KvDatabase, KvTtl, KvValue, LogLine, LogRequest, LogStreamProvider,
    LogTarget, ObjectData, ObjectEntry, ObjectStorageProvider, PeekedMessage, ProfileField,
    ProviderFactory, ProviderRegistry, PublishOutcome, PublishRequest, QueryRequest,
    QueueBindingInfo, QueueConsumerInfo, QueueDetails, QueueInfo, QueueProvider, RoutineKind,
    RoutineRef, SequenceRef, SqlProvider, TableRef, TabularResult, TriggerOutcome, ensure_writable,
};
pub use query_history::{
    HISTORY_SCHEMA_VERSION, MAX_FOLDER_CHARS, MAX_HISTORY_ENTRIES, MAX_SAVED_QUERY_NAME_CHARS,
    MAX_SQL_BYTES, MAX_TAG_CHARS, MAX_TAGS_PER_QUERY, QueryHistoryEntry, QueryHistoryStore,
    QueryStatus, SavedQuery, SavedQueryFilter, canonicalize_folder_against_existing,
    collect_folders, collect_tags, filter_saved_queries, normalize_folder, normalize_tags,
    now_epoch_ms, parse_tags_input, sanitize_sql,
};
pub use redact::{is_sensitive_name, redact_secrets};
pub use resource::{
    ResourceDetail, ResourceKind, ResourceProvider, ResourceRef, ResourceSummary, StatusLevel,
};
pub use role_ddl::{
    PasswordSql, RoleFieldError, normalize_valid_until, role_change_sql, role_script,
    validate_role_change,
};
pub use secrets::{InMemorySecretStore, KeyringSecretStore, OverlaySecretStore, SecretStore};
pub use shell::ShellContext;
pub use sql_admin::{
    AdminObject, AdminObjectKind, AdminObjectList, ExistingPrivilege, GrantTarget,
    LinkedServerInfo, PrincipalDetails, PrincipalInfo, PrincipalPermission, Privilege,
    RoleAttributes, RoleChange, RoleDetails, RoleGrants, RoleInfo, RoleSpec, SecretText,
    SqlAdminProvider, TablespaceInfo,
};
pub use sql_edit::{
    CellEdit, EditBatch, EditColumn, EditOutcome, EditTarget, EditValue, Editability, ParsedTable,
    RowEdit, SingleTableQuery, UpdateStatement, ValueClass, build_update, compose_filter,
    key_predicate, mssql_convert_expression, mssql_convert_style, parse_single_table_query,
    single_table_select, validate_batch,
};
pub use sql_guard::{
    Dialect, enforce, enforce_dialect, ensure_explainable, ensure_read_only,
    ensure_read_only_dialect, is_read_only_dialect, split_batches,
};
pub use sql_util::{
    identifier_at, parse_object_name, quote_ident, quote_mysql_ident, quote_tsql_ident,
    select_preview, select_preview_dialect,
};
pub use storage::{InMemoryProfileStore, JsonProfileStore, ProfileService, ProfileStore};
