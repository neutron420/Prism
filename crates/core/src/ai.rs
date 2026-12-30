//! AI assistant contract shared between the UI and the AI implementation crate.
//!
//! The UI only ever talks to [`AiAssistant`]; concrete HTTP/OpenAI-compatible clients live in
//! `prism-ai`. Secret material (the API key) is never part of [`AiConfig`]: it lives in the
//! [`SecretStore`](crate::SecretStore) under [`AI_API_KEY_SECRET`] / [`SecretKey::for_ai`].

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::agent::{
    AgentEvent, AgentOutcome, AgentRequest, SavedCopilotConversation, ToolCallingSupport,
};
use crate::error::{CoreError, CoreResult};
use crate::profile::{Environment, SecretKey};
use crate::provider::{CancellationToken, mpsc};
use crate::sql_guard::Dialect;

/// Keyring entry used for the default OpenAI-compatible AI provider's API key.
pub const AI_API_KEY_SECRET: &str = "ai:default";

/// Keyring entry used for the native Anthropic API key.
pub const AI_ANTHROPIC_API_KEY_SECRET: &str = "ai:anthropic";

/// Keyring entry used for the Google Gemini API key.
pub const AI_GEMINI_API_KEY_SECRET: &str = "ai:gemini";

/// Default upper bound on rows forwarded to an AI model when row values are explicitly allowed.
pub const DEFAULT_MAX_ROWS_TO_MODEL: usize = 50;

/// Hard safety cap on rows forwarded to an AI model.
pub const MAX_ROWS_TO_MODEL_CAP: usize = 200;

/// AI backend transport selected in AI settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProviderKind {
    /// OpenAI-compatible `/chat/completions` (OpenAI, Azure, Ollama, LM Studio, vLLM, LiteLLM).
    #[default]
    OpenAiCompatible,
    /// Native Anthropic Messages API (`/v1/messages`).
    Anthropic,
    /// Google Gemini API via its OpenAI-compatible endpoint.
    Gemini,
    /// Official local Claude Code CLI (`claude`). Stores zero credentials in Prism.
    ClaudeCli,
    /// Official local OpenAI Codex CLI (`codex`). Stores zero credentials in Prism.
    CodexCli,
}

impl AiProviderKind {
    /// Every supported AI provider kind in UI display order.
    pub const ALL: [Self; 5] = [
        Self::OpenAiCompatible,
        Self::Anthropic,
        Self::Gemini,
        Self::ClaudeCli,
        Self::CodexCli,
    ];

    /// Human-readable label shown in settings and Copilot headers.
    pub fn label(self) -> &'static str {
        match self {
            Self::OpenAiCompatible => "OpenAI-compatible",
            Self::Anthropic => "Anthropic",
            Self::Gemini => "Gemini",
            Self::ClaudeCli => "Claude Code CLI",
            Self::CodexCli => "Codex CLI",
        }
    }

    /// Whether this backend runs through a locally installed official CLI binary.
    pub fn is_cli(self) -> bool {
        matches!(self, Self::ClaudeCli | Self::CodexCli)
    }

    /// Whether this backend stores/uses an API key in Prism's keyring.
    pub fn uses_api_key(self) -> bool {
        !self.is_cli()
    }

    /// Default API base URL for HTTP providers, or empty string for local CLI bridges.
    pub fn default_endpoint(self) -> &'static str {
        match self {
            Self::OpenAiCompatible => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com/v1",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta/openai",
            Self::ClaudeCli | Self::CodexCli => "",
        }
    }

    /// Suggested default model identifier for this provider.
    pub fn default_model(self) -> &'static str {
        match self {
            Self::OpenAiCompatible => "gpt-4o-mini",
            Self::Anthropic => "claude-sonnet-4-5",
            Self::Gemini => "gemini-3.5-flash-lite",
            Self::ClaudeCli => "default",
            Self::CodexCli => "default",
        }
    }
}

/// Returns `true` as the backward-compatible default for opt-out settings.
fn default_true() -> bool {
    true
}

/// Returns the default max-row cap for model probes when row values are explicitly allowed.
fn default_max_rows_to_model() -> usize {
    DEFAULT_MAX_ROWS_TO_MODEL
}

/// Non-secret AI provider settings persisted in `ai_settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiConfig {
    /// Selected provider transport (defaults to OpenAI-compatible for legacy settings files).
    #[serde(default)]
    pub provider: AiProviderKind,
    /// OpenAI-compatible or native API base URL, for example `https://api.openai.com/v1`.
    pub endpoint_url: String,
    /// Chat model name sent to the endpoint (or `"default"` for local CLI bridges).
    pub model: String,
    /// Optional explicit binary path override for [`AiProviderKind::ClaudeCli`] /
    /// [`AiProviderKind::CodexCli`]. When `None`, Prism auto-detects from `PATH` and standard
    /// install directories.
    #[serde(default)]
    pub cli_path: Option<String>,
    /// Whether AI actions are allowed to issue requests.
    pub enabled: bool,
    /// Whether the configured endpoint/model supports tool calling.
    #[serde(default)]
    pub tool_calling: ToolCallingSupport,
    /// When true, row values must never be sent to the AI model (metadata-only mode).
    #[serde(default = "default_true")]
    pub never_send_row_values: bool,
    /// Maximum rows allowed in a single probe when `never_send_row_values` is `false`.
    #[serde(default = "default_max_rows_to_model")]
    pub max_rows_to_model: usize,
    /// Whether schema/metadata inspection is allowed on `Environment::Prod` connections.
    /// Row/log/data probes on `Prod` always require explicit per-call approval regardless.
    #[serde(default = "default_true")]
    pub allow_prod_metadata: bool,
    /// Whether redacted Copilot conversations are saved locally for later review.
    #[serde(default = "default_true")]
    pub save_history: bool,
}

impl AiConfig {
    /// Returns [`Self::max_rows_to_model`] clamped to `1..=MAX_ROWS_TO_MODEL_CAP`.
    pub fn clamped_max_rows(&self) -> usize {
        self.max_rows_to_model.clamp(1, MAX_ROWS_TO_MODEL_CAP)
    }
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            provider: AiProviderKind::OpenAiCompatible,
            endpoint_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-4o-mini".to_string(),
            cli_path: None,
            enabled: false,
            tool_calling: ToolCallingSupport::Unknown,
            never_send_row_values: true,
            max_rows_to_model: DEFAULT_MAX_ROWS_TO_MODEL,
            allow_prod_metadata: true,
            save_history: true,
        }
    }
}

/// What the user wants the SQL assistant to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SqlAssistMode {
    /// Generate a new statement from a natural-language prompt.
    Generate,
    /// Repair the SQL that produced a query error.
    FixError,
    /// Explain an existing statement.
    Explain,
}

/// Input for a SQL assistant request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SqlAssistRequest {
    /// SQL dialect of the connection.
    pub dialect: Dialect,
    /// Operation the assistant should perform.
    pub mode: SqlAssistMode,
    /// User prompt or question.
    pub prompt: String,
    /// SQL currently in the editor, when available.
    pub current_sql: Option<String>,
    /// Error message returned by the last failed query, for [`SqlAssistMode::FixError`].
    pub error_message: Option<String>,
    /// Loaded table names that give the model schema context.
    pub schema_context: Vec<String>,
}

/// Result of a SQL assistant request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SqlAssistResponse {
    /// SQL returned by the model, when the request produced a statement.
    pub sql: Option<String>,
    /// Human-readable explanation or answer.
    pub explanation: String,
}

/// Input for a log root cause analysis request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogAnalysisRequest {
    /// Title of the log source (pod, build, ...).
    pub source_title: String,
    /// Log lines to analyze, in chronological order.
    pub lines: Vec<String>,
}

/// Structured root cause analysis returned by the AI assistant.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogAnalysisResponse {
    /// Short summary of what the logs show.
    pub summary: String,
    /// Most likely root cause of the observed failure.
    pub root_cause: String,
    /// Concrete next steps to investigate or remediate.
    pub suggested_actions: Vec<String>,
}

/// AI capabilities consumed by the UI.
///
/// Implementations must never block the GPUI thread in a way that makes the UI unresponsive:
/// network calls are async and observe `cancel`. Implementations also own persistence of the
/// non-secret [`AiConfig`] and resolution of the API key through the secret store.
#[async_trait]
pub trait AiAssistant: Send + Sync {
    /// Whether the assistant is enabled and has enough configuration to issue requests.
    fn is_configured(&self) -> bool;

    /// Current non-secret configuration.
    fn config(&self) -> AiConfig;

    /// Persists `config` and, when `new_api_key` contains a non-empty value, stores it in the
    /// secret backend under [`AI_API_KEY_SECRET`]. A blank/`None` key keeps the existing secret.
    async fn update_config(&self, config: AiConfig, new_api_key: Option<String>) -> CoreResult<()>;

    /// Generates, repairs or explains SQL.
    async fn assist_sql(
        &self,
        request: SqlAssistRequest,
        cancel: CancellationToken,
    ) -> CoreResult<SqlAssistResponse>;

    /// Performs a structured root cause analysis of log lines.
    async fn analyze_logs(
        &self,
        request: LogAnalysisRequest,
        cancel: CancellationToken,
    ) -> CoreResult<LogAnalysisResponse>;

    /// Probes whether the configured endpoint/model accepts tool-calling requests.
    async fn test_tool_calling(&self, cancel: CancellationToken) -> CoreResult<ToolCallingSupport> {
        let _ = cancel;
        Err(CoreError::Unsupported("tool calling test is not supported"))
    }

    /// Runs the headless tool-using agent and streams progress through `events`.
    async fn run_agent(
        &self,
        request: AgentRequest,
        events: mpsc::UnboundedSender<AgentEvent>,
        cancel: CancellationToken,
    ) -> CoreResult<AgentOutcome> {
        let _ = (request, events, cancel);
        Err(CoreError::Unsupported("agent mode is not supported"))
    }

    /// Loads saved redacted Copilot conversations, newest first.
    fn load_history(&self) -> Vec<SavedCopilotConversation> {
        Vec::new()
    }

    /// Persists one redacted Copilot conversation.
    async fn save_conversation(&self, _conversation: SavedCopilotConversation) -> CoreResult<()> {
        Ok(())
    }

    /// Deletes one saved Copilot conversation by id.
    async fn delete_conversation(&self, _id: &str) -> CoreResult<()> {
        Ok(())
    }

    /// Deletes every saved Copilot conversation.
    async fn clear_history(&self) -> CoreResult<()> {
        Ok(())
    }

    /// Deletes every saved Copilot conversation scoped to `environment`.
    async fn clear_environment_history(&self, environment: Environment) -> CoreResult<()> {
        let ids = self
            .load_history()
            .into_iter()
            .filter(|conversation| conversation.environment == environment)
            .map(|conversation| conversation.id)
            .collect::<Vec<_>>();
        for id in ids {
            self.delete_conversation(&id).await?;
        }
        Ok(())
    }
}

/// Returns the keyring key used for the default AI API key.
pub fn ai_api_key() -> SecretKey {
    SecretKey::for_ai()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_config_default_matches_expected_values() {
        let config = AiConfig::default();
        assert_eq!(config.provider, AiProviderKind::OpenAiCompatible);
        assert_eq!(config.endpoint_url, "https://api.openai.com/v1");
        assert_eq!(config.model, "gpt-4o-mini");
        assert_eq!(config.cli_path, None);
        assert!(!config.enabled);
        assert_eq!(config.tool_calling, ToolCallingSupport::Unknown);
        assert!(config.never_send_row_values);
        assert_eq!(config.max_rows_to_model, DEFAULT_MAX_ROWS_TO_MODEL);
        assert!(config.allow_prod_metadata);
        assert!(config.save_history);
    }

    #[test]
    fn ai_config_serde_roundtrip() {
        let config = AiConfig {
            provider: AiProviderKind::Anthropic,
            endpoint_url: "http://localhost:11434/v1".to_string(),
            model: "llama3.2".to_string(),
            cli_path: None,
            enabled: true,
            tool_calling: ToolCallingSupport::Native,
            never_send_row_values: true,
            max_rows_to_model: 25,
            allow_prod_metadata: false,
            save_history: false,
        };
        let json = serde_json::to_string(&config).unwrap();
        let parsed: AiConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, config);
        assert!(!json.contains("api_key"));
        let value = serde_json::to_value(&config).unwrap();
        assert_eq!(value["provider"], "anthropic");
        assert_eq!(value["tool_calling"], "native");
        assert_eq!(value["never_send_row_values"], true);
        assert_eq!(value["max_rows_to_model"], 25);
        assert_eq!(value["allow_prod_metadata"], false);
        assert_eq!(value["save_history"], false);
    }

    #[test]
    fn ai_provider_kind_and_clamped_rows_behave_safely() {
        assert!(AiProviderKind::ClaudeCli.is_cli());
        assert!(AiProviderKind::CodexCli.is_cli());
        assert!(!AiProviderKind::ClaudeCli.uses_api_key());
        assert!(AiProviderKind::Anthropic.uses_api_key());
        assert_eq!(
            SecretKey::for_ai_provider(AiProviderKind::OpenAiCompatible)
                .unwrap()
                .as_str(),
            AI_API_KEY_SECRET
        );
        assert_eq!(
            SecretKey::for_ai_provider(AiProviderKind::Anthropic)
                .unwrap()
                .as_str(),
            AI_ANTHROPIC_API_KEY_SECRET
        );
        assert_eq!(
            SecretKey::for_ai_provider(AiProviderKind::Gemini)
                .unwrap()
                .as_str(),
            AI_GEMINI_API_KEY_SECRET
        );
        assert!(SecretKey::for_ai_provider(AiProviderKind::ClaudeCli).is_none());
        assert!(SecretKey::for_ai_provider(AiProviderKind::CodexCli).is_none());

        let zero = AiConfig {
            max_rows_to_model: 0,
            ..AiConfig::default()
        };
        assert_eq!(zero.clamped_max_rows(), 1);
        let huge = AiConfig {
            max_rows_to_model: 10_000,
            ..AiConfig::default()
        };
        assert_eq!(huge.clamped_max_rows(), MAX_ROWS_TO_MODEL_CAP);
    }

    #[test]
    fn ai_config_deserializes_with_defaults_for_missing_fields() {
        let parsed: AiConfig = serde_json::from_str(r#"{"enabled": true}"#).unwrap();
        assert!(parsed.enabled);
        assert_eq!(parsed.endpoint_url, "https://api.openai.com/v1");
        assert_eq!(parsed.model, "gpt-4o-mini");
        assert_eq!(parsed.tool_calling, ToolCallingSupport::Unknown);
        assert!(parsed.never_send_row_values);
        assert!(parsed.save_history);
    }

    #[test]
    fn ai_config_deserializes_legacy_settings_without_new_fields() {
        let legacy = r#"{
            "endpoint_url": "https://gateway.internal/v1",
            "model": "custom-model",
            "enabled": true
        }"#;
        let parsed: AiConfig = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.provider, AiProviderKind::OpenAiCompatible);
        assert_eq!(parsed.cli_path, None);
        assert_eq!(parsed.endpoint_url, "https://gateway.internal/v1");
        assert_eq!(parsed.model, "custom-model");
        assert!(parsed.enabled);
        assert_eq!(parsed.tool_calling, ToolCallingSupport::Unknown);
        assert!(parsed.never_send_row_values);
        assert_eq!(parsed.max_rows_to_model, DEFAULT_MAX_ROWS_TO_MODEL);
        assert!(parsed.allow_prod_metadata);
        assert!(parsed.save_history);
    }

    #[test]
    fn ai_config_deserializes_legacy_settings_file_without_save_history_as_true() {
        let legacy = r#"{
            "endpoint_url": "https://api.openai.com/v1",
            "model": "gpt-4o-mini",
            "enabled": true,
            "tool_calling": "native",
            "never_send_row_values": false
        }"#;
        let parsed: AiConfig = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.tool_calling, ToolCallingSupport::Native);
        assert!(
            !parsed.never_send_row_values,
            "explicit false must remain false for users who opted into row values"
        );
        assert!(
            parsed.save_history,
            "legacy ai_settings.json without save_history must default to true"
        );
    }

    #[test]
    fn secret_key_for_ai_uses_the_dedicated_keyring_entry() {
        let key = SecretKey::for_ai();
        assert_eq!(key.as_str(), "ai:default");
        assert_eq!(key.as_str(), AI_API_KEY_SECRET);
        assert_eq!(ai_api_key(), key);
        assert_ne!(key, SecretKey::for_profile(uuid::Uuid::nil()));
    }

    #[test]
    fn request_and_response_dtos_serde_roundtrip() {
        let request = SqlAssistRequest {
            dialect: Dialect::TSql,
            mode: SqlAssistMode::FixError,
            prompt: "Fix it".to_string(),
            current_sql: Some("SELECT 1".to_string()),
            error_message: Some("boom".to_string()),
            schema_context: vec!["dbo.users".to_string()],
        };
        let json = serde_json::to_string(&request).unwrap();
        let back: SqlAssistRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, request);

        let logs = LogAnalysisRequest {
            source_title: "payments/api".to_string(),
            lines: vec!["ERROR boom".to_string()],
        };
        let json = serde_json::to_string(&logs).unwrap();
        let back: LogAnalysisRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, logs);

        let analysis = LogAnalysisResponse {
            summary: "summary".to_string(),
            root_cause: "cause".to_string(),
            suggested_actions: vec!["act".to_string()],
        };
        let json = serde_json::to_string(&analysis).unwrap();
        let back: LogAnalysisResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(back, analysis);
    }

    struct NoopAssistant;

    #[async_trait]
    impl AiAssistant for NoopAssistant {
        fn is_configured(&self) -> bool {
            false
        }

        fn config(&self) -> AiConfig {
            AiConfig::default()
        }

        async fn update_config(
            &self,
            _config: AiConfig,
            _new_api_key: Option<String>,
        ) -> CoreResult<()> {
            Ok(())
        }

        async fn assist_sql(
            &self,
            _request: SqlAssistRequest,
            _cancel: CancellationToken,
        ) -> CoreResult<SqlAssistResponse> {
            Err(CoreError::Unsupported("test assistant"))
        }

        async fn analyze_logs(
            &self,
            _request: LogAnalysisRequest,
            _cancel: CancellationToken,
        ) -> CoreResult<LogAnalysisResponse> {
            Err(CoreError::Unsupported("test assistant"))
        }
    }

    #[tokio::test]
    async fn history_methods_have_safe_noop_defaults() {
        use crate::agent::SavedCopilotConversation;
        use crate::profile::Environment;

        let assistant = NoopAssistant;
        assert!(assistant.load_history().is_empty());
        let conversation = SavedCopilotConversation {
            id: "conv-1".to_string(),
            environment: Environment::Dev,
            title: "Title".to_string(),
            updated_at_epoch_ms: 1,
            turns: Vec::new(),
        };
        assert!(assistant.save_conversation(conversation).await.is_ok());
        assert!(assistant.delete_conversation("conv-1").await.is_ok());
        assert!(assistant.clear_history().await.is_ok());
        assert!(
            assistant
                .clear_environment_history(Environment::Dev)
                .await
                .is_ok()
        );
        assert!(assistant.load_history().is_empty());
    }
}
