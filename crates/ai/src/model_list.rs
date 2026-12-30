//! Live model discovery for OpenAI-compatible, Gemini, Anthropic, Ollama, and LM Studio.
//!
//! Uses only `prism-provider-http`'s re-exported `reqwest` (`rustls` + `ring`), enforces a strict
//! 5-second timeout and `CancellationToken`, disables HTTP redirects so auth headers cannot leak
//! cross-origin, reuses [`crate::local_detect`] JSON parsers, and redacts credentials from every
//! error message.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use prism_core::redact::redact_secrets;
use prism_core::{AiProviderKind, CoreError, CoreResult, SecretKey, SecretStore};
use prism_provider_http::reqwest::{
    self, StatusCode,
    header::{AUTHORIZATION, HeaderValue},
    redirect,
};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::client::endpoint_allows_anonymous;
use crate::local_detect::{parse_ollama_tags, parse_openai_models};

/// Strict timeout applied to live `/models` and `/api/tags` discovery requests.
pub const MODEL_LIST_TIMEOUT: Duration = Duration::from_secs(5);

const ANTHROPIC_VERSION: &str = "2023-06-01";

/// One selectable model returned by a provider endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOption {
    /// Model identifier sent back in inference requests.
    pub id: String,
    /// Optional human-readable label (for example Anthropic's `display_name`).
    pub display_name: Option<String>,
}

/// Result of querying a provider's live model discovery endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelListOutcome {
    /// Live models filtered for chat and sorted with recommended models first.
    Models(Vec<ModelOption>),
    /// Provider returned `404` because it does not expose a `/models` discovery route.
    UnsupportedEndpoint,
    /// Backend is a local CLI (`claude` / `codex`) whose active model is managed by the CLI.
    CliManaged,
}

/// Builds the dedicated short-timeout, no-redirect HTTP client used for model discovery.
fn build_model_list_client() -> CoreResult<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(MODEL_LIST_TIMEOUT)
        .timeout(MODEL_LIST_TIMEOUT)
        .redirect(redirect::Policy::none())
        .user_agent(prism_provider_http::USER_AGENT)
        .build()
        .map_err(|err| {
            CoreError::Provider(format!(
                "Could not build HTTP client: {}",
                sanitize_error(&err.to_string(), None)
            ))
        })
}

/// Discovers live models for the selected provider without modifying `AiAssistant` or logging
/// credentials.
///
/// When `inline_api_key` is `Some` and non-empty it is used only for this single request (never
/// persisted or cached). Otherwise the saved keyring entry for `provider` is loaded lazily off
/// the UI thread.
pub async fn fetch_models(
    provider: AiProviderKind,
    endpoint_url: &str,
    inline_api_key: Option<&str>,
    secrets: Arc<dyn SecretStore>,
    cancel: CancellationToken,
) -> CoreResult<ModelListOutcome> {
    if provider.is_cli() {
        return Ok(ModelListOutcome::CliManaged);
    }

    let trimmed = endpoint_url.trim().trim_end_matches('/');
    validate_endpoint_url(trimmed)?;

    let inline = inline_api_key
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let api_key = match inline {
        Some(key) => Some(key),
        None => resolve_stored_key(provider, &secrets).await?,
    };

    if api_key.is_none() && !endpoint_allows_anonymous(trimmed) {
        return Err(CoreError::Auth(
            "API key is required to list models from this endpoint.".to_string(),
        ));
    }

    let client = build_model_list_client()?;
    fetch_models_with_client(provider, trimmed, api_key.as_deref(), &client, cancel).await
}

async fn resolve_stored_key(
    provider: AiProviderKind,
    secrets: &Arc<dyn SecretStore>,
) -> CoreResult<Option<String>> {
    let Some(key) = SecretKey::for_ai_provider(provider) else {
        return Ok(None);
    };
    let secrets = secrets.clone();
    let stored = tokio::task::spawn_blocking(move || secrets.get(&key))
        .await
        .map_err(|err| {
            CoreError::Secret(format!("Could not read API key from keyring: {err}"))
        })??;
    Ok(stored
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty()))
}

fn validate_endpoint_url(url: &str) -> CoreResult<()> {
    if url.is_empty() {
        return Err(CoreError::InvalidConfig(
            "Endpoint URL is required.".to_string(),
        ));
    }
    if url.chars().any(char::is_control) {
        return Err(CoreError::InvalidConfig(
            "Endpoint URL must not contain control characters.".to_string(),
        ));
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err(CoreError::InvalidConfig(
            "Endpoint URL must start with http:// or https://.".to_string(),
        ));
    };
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
        return Err(CoreError::InvalidConfig(
            "Endpoint URL must start with http:// or https://.".to_string(),
        ));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return Err(CoreError::InvalidConfig(
            "Endpoint URL is missing a host.".to_string(),
        ));
    }
    if authority.contains('@') {
        return Err(CoreError::InvalidConfig(
            "Endpoint URL must not contain embedded credentials.".to_string(),
        ));
    }
    Ok(())
}

fn is_ollama_endpoint(endpoint_url: &str) -> bool {
    let lower = endpoint_url.to_ascii_lowercase();
    lower.contains("://127.0.0.1:11434")
        || lower.contains("://localhost:11434")
        || lower.contains("://[::1]:11434")
}

fn is_gemini_openai_compat(endpoint_url: &str) -> bool {
    let lower = endpoint_url.to_ascii_lowercase();
    let without_scheme = lower
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(&lower);
    let path = without_scheme
        .split_once('/')
        .map(|(_, rest)| rest)
        .unwrap_or("");
    let path = path.split(['?', '#']).next().unwrap_or("");
    path.split('/').any(|segment| segment == "openai")
}

fn models_url(provider: AiProviderKind, endpoint_url: &str) -> String {
    let base = endpoint_url.trim().trim_end_matches('/');
    if base.ends_with("/models") {
        return base.to_string();
    }
    let without_scheme = base.split_once("://").map(|(_, rest)| rest).unwrap_or(base);
    if provider == AiProviderKind::Anthropic && !without_scheme.contains('/') {
        return format!("{base}/v1/models");
    }
    if provider == AiProviderKind::Gemini && !without_scheme.contains('/') {
        return format!("{base}/v1beta/models");
    }
    format!("{base}/models")
}

fn ollama_tags_url(endpoint_url: &str) -> String {
    let base = endpoint_url.trim().trim_end_matches('/');
    let root = base.strip_suffix("/v1").unwrap_or(base);
    format!("{root}/api/tags")
}

/// Executes model discovery against `endpoint_url` using a caller-supplied HTTP client (used by
/// unit tests with loopback mock servers).
pub(crate) async fn fetch_models_with_client(
    provider: AiProviderKind,
    endpoint_url: &str,
    api_key: Option<&str>,
    client: &reqwest::Client,
    cancel: CancellationToken,
) -> CoreResult<ModelListOutcome> {
    if provider.is_cli() {
        return Ok(ModelListOutcome::CliManaged);
    }
    let clean_url = endpoint_url.trim().trim_end_matches('/');
    validate_endpoint_url(clean_url)?;

    if provider == AiProviderKind::OpenAiCompatible && is_ollama_endpoint(clean_url) {
        match fetch_ollama_tags(client, clean_url, &cancel).await {
            Ok(Some(models)) => return Ok(ModelListOutcome::Models(models)),
            Ok(None) => {}
            Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
            Err(err) => return Err(err),
        }
    }

    let url = models_url(provider, clean_url);
    let mut request = client.get(&url);
    match provider {
        AiProviderKind::Anthropic => {
            if let Some(key) = api_key {
                let value = HeaderValue::from_str(key).map_err(|_| {
                    CoreError::InvalidConfig(
                        "Anthropic API key contains invalid header characters.".to_string(),
                    )
                })?;
                request = request.header("x-api-key", value);
            }
            request = request.header("anthropic-version", ANTHROPIC_VERSION);
        }
        AiProviderKind::Gemini if !is_gemini_openai_compat(clean_url) => {
            if let Some(key) = api_key {
                let value = HeaderValue::from_str(key).map_err(|_| {
                    CoreError::InvalidConfig(
                        "Gemini API key contains invalid header characters.".to_string(),
                    )
                })?;
                request = request.header("x-goog-api-key", value);
            }
        }
        AiProviderKind::OpenAiCompatible | AiProviderKind::Gemini => {
            if let Some(key) = api_key {
                let value = HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| {
                    CoreError::InvalidConfig(
                        "API key contains invalid header characters.".to_string(),
                    )
                })?;
                request = request.header(AUTHORIZATION, value);
            }
        }
        AiProviderKind::ClaudeCli | AiProviderKind::CodexCli => {
            return Ok(ModelListOutcome::CliManaged);
        }
    }

    let response = send_with_timeout_and_cancel(request, api_key, &cancel).await?;
    let status = response.status();
    if status == StatusCode::UNAUTHORIZED {
        return Err(CoreError::Auth(
            "Authentication failed (HTTP 401). Check your API key.".to_string(),
        ));
    }
    if status == StatusCode::FORBIDDEN {
        return Err(CoreError::Auth(
            "Endpoint denied /models (HTTP 403) — check API key permissions or enter the model \
             name manually."
                .to_string(),
        ));
    }
    if status == StatusCode::NOT_FOUND {
        return Ok(ModelListOutcome::UnsupportedEndpoint);
    }
    if status.is_redirection() {
        return Err(CoreError::Provider(format!(
            "Endpoint returned an unexpected redirect (HTTP {}).",
            status.as_u16()
        )));
    }
    if !status.is_success() {
        return Err(CoreError::Provider(format!(
            "Model discovery failed (HTTP {}).",
            status.as_u16()
        )));
    }

    let body = read_body_with_timeout_and_cancel(response, api_key, &cancel).await?;
    let models = parse_models_for_provider(provider, &body)?;
    Ok(ModelListOutcome::Models(models))
}

async fn fetch_ollama_tags(
    client: &reqwest::Client,
    endpoint_url: &str,
    cancel: &CancellationToken,
) -> CoreResult<Option<Vec<ModelOption>>> {
    let url = ollama_tags_url(endpoint_url);
    let response = send_with_timeout_and_cancel(client.get(url), None, cancel).await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(CoreError::Provider(format!(
            "Ollama model discovery failed (HTTP {}).",
            response.status().as_u16()
        )));
    }
    let body = read_body_with_timeout_and_cancel(response, None, cancel).await?;
    if serde_json::from_str::<Value>(&body).is_err() {
        return Err(CoreError::Provider(
            "Ollama returned an invalid model list response.".to_string(),
        ));
    }
    let names = parse_ollama_tags(&body);
    let models = dedupe_options(
        names
            .into_iter()
            .map(|id| ModelOption {
                id,
                display_name: None,
            })
            .collect(),
    );
    Ok(Some(models))
}

async fn send_with_timeout_and_cancel(
    request: reqwest::RequestBuilder,
    api_key: Option<&str>,
    cancel: &CancellationToken,
) -> CoreResult<reqwest::Response> {
    tokio::select! {
        _ = cancel.cancelled() => Err(CoreError::Cancelled),
        outcome = tokio::time::timeout(MODEL_LIST_TIMEOUT, request.send()) => {
            match outcome {
                Err(_) => Err(CoreError::Provider(
                    "Model discovery timed out after 5 seconds. Enter the model name manually."
                        .to_string(),
                )),
                Ok(Err(err)) => {
                    let message = if err.is_timeout() {
                        "Model discovery timed out after 5 seconds. Enter the model name manually."
                            .to_string()
                    } else {
                        format!(
                            "Could not fetch models: {}",
                            sanitize_error(&err.without_url().to_string(), api_key)
                        )
                    };
                    Err(CoreError::Provider(message))
                }
                Ok(Ok(response)) => Ok(response),
            }
        }
    }
}

async fn read_body_with_timeout_and_cancel(
    response: reqwest::Response,
    api_key: Option<&str>,
    cancel: &CancellationToken,
) -> CoreResult<String> {
    tokio::select! {
        _ = cancel.cancelled() => Err(CoreError::Cancelled),
        outcome = tokio::time::timeout(MODEL_LIST_TIMEOUT, response.text()) => {
            match outcome {
                Err(_) => Err(CoreError::Provider(
                    "Timed out reading model list response after 5 seconds.".to_string(),
                )),
                Ok(Err(err)) => Err(CoreError::Provider(format!(
                    "Could not read model list response: {}",
                    sanitize_error(&err.without_url().to_string(), api_key)
                ))),
                Ok(Ok(text)) => Ok(text),
            }
        }
    }
}

/// Parses, filters, deduplicates, and sorts a provider's model listing JSON response.
pub fn parse_models_for_provider(
    provider: AiProviderKind,
    body: &str,
) -> CoreResult<Vec<ModelOption>> {
    let parsed: Value = serde_json::from_str(body).map_err(|_| {
        CoreError::Provider("Provider returned an invalid model list response.".to_string())
    })?;

    let mut options = match provider {
        AiProviderKind::Anthropic => parse_anthropic_models(&parsed),
        AiProviderKind::Gemini => parse_gemini_models(&parsed, body),
        AiProviderKind::OpenAiCompatible => parse_openai_models(body)
            .into_iter()
            .filter(|id| is_chat_model(provider, id))
            .map(|id| ModelOption {
                id,
                display_name: None,
            })
            .collect(),
        AiProviderKind::ClaudeCli | AiProviderKind::CodexCli => Vec::new(),
    };

    options = dedupe_options(options);
    sort_models(provider, &mut options);
    Ok(options)
}

fn parse_anthropic_models(parsed: &Value) -> Vec<ModelOption> {
    parsed
        .get("data")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_str()?.trim();
                    if id.is_empty() {
                        return None;
                    }
                    let display_name = item
                        .get("display_name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_string);
                    Some(ModelOption {
                        id: id.to_string(),
                        display_name,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_gemini_models(parsed: &Value, raw_body: &str) -> Vec<ModelOption> {
    let mut raw_ids = parse_openai_models(raw_body);
    if raw_ids.is_empty()
        && let Some(items) = parsed.get("models").and_then(Value::as_array)
    {
        raw_ids = items
            .iter()
            .filter_map(|item| item.get("name").and_then(Value::as_str))
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .collect();
    }

    raw_ids
        .into_iter()
        .map(|id| id.strip_prefix("models/").unwrap_or(&id).trim().to_string())
        .filter(|id| !id.is_empty() && is_chat_model(AiProviderKind::Gemini, id))
        .map(|id| ModelOption {
            id,
            display_name: None,
        })
        .collect()
}

fn is_chat_model(provider: AiProviderKind, id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    match provider {
        AiProviderKind::Gemini => ![
            "embedding",
            "imagen",
            "veo",
            "aqa",
            "tts",
            "whisper",
            "audio",
            "live-",
            "robotics",
        ]
        .iter()
        .any(|needle| lower.contains(needle)),
        AiProviderKind::OpenAiCompatible => ![
            "embedding",
            "embed-",
            "whisper",
            "tts",
            "dall-e",
            "moderation",
            "realtime",
            "audio",
            "transcribe",
            "omni-moderation",
            "babbage",
            "davinci",
            "sora",
        ]
        .iter()
        .any(|needle| lower.contains(needle)),
        _ => true,
    }
}

fn dedupe_options(options: Vec<ModelOption>) -> Vec<ModelOption> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(options.len());
    for opt in options {
        if seen.insert(opt.id.clone()) {
            out.push(opt);
        }
    }
    out
}

fn sort_models(provider: AiProviderKind, models: &mut [ModelOption]) {
    match provider {
        AiProviderKind::Anthropic => {
            // Preserve Anthropic's newest-first API ordering.
        }
        AiProviderKind::Gemini => {
            models.sort_by(|a, b| {
                gemini_priority(&a.id)
                    .cmp(&gemini_priority(&b.id))
                    .then_with(|| b.id.cmp(&a.id))
            });
        }
        AiProviderKind::OpenAiCompatible => {
            models.sort_by(|a, b| {
                openai_priority(&a.id)
                    .cmp(&openai_priority(&b.id))
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        AiProviderKind::ClaudeCli | AiProviderKind::CodexCli => {}
    }
}

fn gemini_priority(id: &str) -> u8 {
    let lower = id.to_ascii_lowercase();
    if lower.contains("flash-lite") {
        0
    } else if lower.contains("flash") {
        1
    } else if lower.contains("pro") {
        2
    } else {
        3
    }
}

fn openai_priority(id: &str) -> u8 {
    let lower = id.to_ascii_lowercase();
    if lower.starts_with("gpt-5") {
        0
    } else if lower.starts_with("gpt-4.1") {
        1
    } else if lower.starts_with("gpt-4o") {
        2
    } else if lower.starts_with("o4") || lower.starts_with("o3") || lower.starts_with("o1") {
        3
    } else {
        4
    }
}

/// Redacts general secrets and strips any literal API key value from error messages.
pub(crate) fn sanitize_error(message: &str, api_key: Option<&str>) -> String {
    let mut cleaned = redact_secrets(message);
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        cleaned = cleaned.replace(key, "<redacted>");
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use prism_core::InMemorySecretStore;

    use super::*;

    fn spawn_mock_server(
        status: &'static str,
        body: &'static str,
        delay: Duration,
    ) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return String::new();
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let read = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..read]).into_owned();
            if !delay.is_zero() {
                std::thread::sleep(delay);
            }
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            req
        });
        (format!("http://{addr}"), handle)
    }

    fn test_client() -> reqwest::Client {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_millis(500))
            .timeout(Duration::from_millis(800))
            .redirect(redirect::Policy::none())
            .build()
            .unwrap()
    }

    #[test]
    fn filters_and_sorts_openai_gemini_and_anthropic_models() {
        let openai_body = r#"{"data":[
            {"id":"text-embedding-3-large"},
            {"id":"whisper-1"},
            {"id":"tts-1"},
            {"id":"dall-e-3"},
            {"id":"gpt-4o-mini"},
            {"id":"gpt-4.1-mini"},
            {"id":"gpt-4o-mini"},
            {"id":"o3-mini"}
        ]}"#;
        let ids: Vec<_> = parse_models_for_provider(AiProviderKind::OpenAiCompatible, openai_body)
            .unwrap()
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, vec!["gpt-4.1-mini", "gpt-4o-mini", "o3-mini"]);

        let gemini_body = r#"{"data":[
            {"id":"models/text-embedding-004"},
            {"id":"models/imagen-3.0-generate-002"},
            {"id":"models/gemini-2.5-pro"},
            {"id":"models/gemini-3.5-flash"},
            {"id":"models/gemini-3.5-flash-lite"}
        ]}"#;
        let ids: Vec<_> = parse_models_for_provider(AiProviderKind::Gemini, gemini_body)
            .unwrap()
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(
            ids,
            vec![
                "gemini-3.5-flash-lite",
                "gemini-3.5-flash",
                "gemini-2.5-pro"
            ]
        );

        let anthropic_body = r#"{"data":[
            {"id":"claude-sonnet-4-5","display_name":"Claude Sonnet 4.5"},
            {"id":"claude-3-5-haiku-20241022","display_name":"Claude Haiku 3.5"}
        ]}"#;
        let models = parse_models_for_provider(AiProviderKind::Anthropic, anthropic_body).unwrap();
        assert_eq!(models[0].id, "claude-sonnet-4-5");
        assert_eq!(models[0].display_name.as_deref(), Some("Claude Sonnet 4.5"));
        assert_eq!(models[1].id, "claude-3-5-haiku-20241022");
    }

    #[tokio::test]
    async fn fetches_openai_gemini_anthropic_ollama_and_lm_studio_against_mock_servers() {
        let client = test_client();
        let cancel = CancellationToken::new();

        // OpenAI-compatible + Bearer header
        let (base, srv) = spawn_mock_server(
            "200 OK",
            r#"{"data":[{"id":"gpt-4o-mini"},{"id":"whisper-1"}]}"#,
            Duration::ZERO,
        );
        let outcome = fetch_models_with_client(
            AiProviderKind::OpenAiCompatible,
            &format!("{base}/v1"),
            Some("sk-test-123"),
            &client,
            cancel.clone(),
        )
        .await
        .unwrap();
        let req = srv.join().unwrap();
        assert!(req.contains("GET /v1/models"), "{req}");
        assert!(
            req.to_ascii_lowercase()
                .contains("authorization: bearer sk-test-123")
        );
        assert_eq!(
            outcome,
            ModelListOutcome::Models(vec![ModelOption {
                id: "gpt-4o-mini".to_string(),
                display_name: None,
            }])
        );

        // Anthropic + x-api-key + anthropic-version
        let (base, srv) = spawn_mock_server(
            "200 OK",
            r#"{"data":[{"id":"claude-sonnet-4-5","display_name":"Claude Sonnet 4.5"}]}"#,
            Duration::ZERO,
        );
        let outcome = fetch_models_with_client(
            AiProviderKind::Anthropic,
            &base,
            Some("sk-ant-test"),
            &client,
            cancel.clone(),
        )
        .await
        .unwrap();
        let req = srv.join().unwrap();
        assert!(req.contains("GET /v1/models"), "{req}");
        assert!(req.to_ascii_lowercase().contains("x-api-key: sk-ant-test"));
        assert!(
            req.to_ascii_lowercase()
                .contains("anthropic-version: 2023-06-01")
        );
        assert!(matches!(outcome, ModelListOutcome::Models(m) if m.len() == 1));

        // Gemini native REST API (`v1beta/models`) uses `x-goog-api-key`, NOT Bearer auth.
        let (base, srv) = spawn_mock_server(
            "200 OK",
            r#"{"models":[{"name":"models/gemini-3.5-flash-lite"},{"name":"models/text-embedding-004"}]}"#,
            Duration::ZERO,
        );
        let outcome = fetch_models_with_client(
            AiProviderKind::Gemini,
            &base,
            Some("gem-native-key"),
            &client,
            cancel.clone(),
        )
        .await
        .unwrap();
        let req = srv.join().unwrap();
        let req_lower = req.to_ascii_lowercase();
        assert!(req.contains("GET /v1beta/models"), "{req}");
        assert!(
            req_lower.contains("x-goog-api-key: gem-native-key"),
            "{req}"
        );
        assert!(!req_lower.contains("authorization: bearer"), "{req}");
        assert_eq!(
            outcome,
            ModelListOutcome::Models(vec![ModelOption {
                id: "gemini-3.5-flash-lite".to_string(),
                display_name: None,
            }])
        );

        // Gemini OpenAI-compatibility route (`v1beta/openai/models`) uses Bearer auth per Google docs.
        let (base, srv) = spawn_mock_server(
            "200 OK",
            r#"{"data":[{"id":"models/gemini-3.5-flash"},{"id":"models/imagen-3.0"}]}"#,
            Duration::ZERO,
        );
        let outcome = fetch_models_with_client(
            AiProviderKind::Gemini,
            &format!("{base}/v1beta/openai"),
            Some("gem-openai-key"),
            &client,
            cancel.clone(),
        )
        .await
        .unwrap();
        let req = srv.join().unwrap();
        let req_lower = req.to_ascii_lowercase();
        assert!(req.contains("GET /v1beta/openai/models"), "{req}");
        assert!(
            req_lower.contains("authorization: bearer gem-openai-key"),
            "{req}"
        );
        assert!(!req_lower.contains("x-goog-api-key"), "{req}");
        assert_eq!(
            outcome,
            ModelListOutcome::Models(vec![ModelOption {
                id: "gemini-3.5-flash".to_string(),
                display_name: None,
            }])
        );

        // Ollama /api/tags helper reused
        let (base, srv) = spawn_mock_server(
            "200 OK",
            r#"{"models":[{"name":"qwen2.5-coder:7b"},{"name":"llama3.2"}]}"#,
            Duration::ZERO,
        );
        let ollama = fetch_ollama_tags(&client, &format!("{base}/v1"), &cancel)
            .await
            .unwrap()
            .unwrap();
        let req = srv.join().unwrap();
        assert!(req.contains("GET /api/tags"), "{req}");
        assert_eq!(ollama.len(), 2);

        // Empty model list
        let (base, srv) = spawn_mock_server("200 OK", r#"{"data":[]}"#, Duration::ZERO);
        let outcome = fetch_models_with_client(
            AiProviderKind::OpenAiCompatible,
            &format!("{base}/v1"),
            None,
            &client,
            cancel.clone(),
        )
        .await
        .unwrap();
        let _ = srv.join();
        assert_eq!(outcome, ModelListOutcome::Models(Vec::new()));

        // CLI-managed providers skip HTTP entirely
        let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
        assert_eq!(
            fetch_models(AiProviderKind::ClaudeCli, "", None, secrets, cancel)
                .await
                .unwrap(),
            ModelListOutcome::CliManaged
        );
    }

    #[tokio::test]
    async fn handles_auth_errors_unsupported_malformed_timeout_cancel_and_redaction() {
        let client = test_client();
        let cancel = CancellationToken::new();

        // 401 never leaks key
        let secret = "sk-very-secret-token-xyz";
        let (base, srv) = spawn_mock_server("401 Unauthorized", secret, Duration::ZERO);
        let err = fetch_models_with_client(
            AiProviderKind::OpenAiCompatible,
            &format!("{base}/v1"),
            Some(secret),
            &client,
            cancel.clone(),
        )
        .await
        .unwrap_err();
        let _ = srv.join();
        assert!(err.to_string().contains("401"));
        assert!(!err.to_string().contains(secret));

        // 403 denied
        let (base, srv) = spawn_mock_server("403 Forbidden", "denied", Duration::ZERO);
        let err = fetch_models_with_client(
            AiProviderKind::OpenAiCompatible,
            &format!("{base}/v1"),
            Some(secret),
            &client,
            cancel.clone(),
        )
        .await
        .unwrap_err();
        let _ = srv.join();
        assert!(err.to_string().contains("403"));
        assert!(!err.to_string().contains(secret));

        // 404 -> UnsupportedEndpoint
        let (base, srv) = spawn_mock_server("404 Not Found", "nope", Duration::ZERO);
        let outcome = fetch_models_with_client(
            AiProviderKind::OpenAiCompatible,
            &format!("{base}/v1"),
            None,
            &client,
            cancel.clone(),
        )
        .await
        .unwrap();
        let _ = srv.join();
        assert_eq!(outcome, ModelListOutcome::UnsupportedEndpoint);

        // Malformed JSON never echoes raw body
        let (base, srv) = spawn_mock_server("200 OK", "<html>sk-leak-body</html>", Duration::ZERO);
        let err = fetch_models_with_client(
            AiProviderKind::Gemini,
            &format!("{base}/v1beta/openai"),
            Some(secret),
            &client,
            cancel.clone(),
        )
        .await
        .unwrap_err();
        let _ = srv.join();
        assert!(!err.to_string().contains("sk-leak-body"));
        assert!(!err.to_string().contains(secret));

        // Timeout
        let (base, srv) =
            spawn_mock_server("200 OK", r#"{"data":[]}"#, Duration::from_millis(1200));
        let err = fetch_models_with_client(
            AiProviderKind::OpenAiCompatible,
            &format!("{base}/v1"),
            None,
            &client,
            cancel.clone(),
        )
        .await
        .unwrap_err();
        assert!(
            err.to_string().to_ascii_lowercase().contains("timed out"),
            "{err}"
        );
        let _ = srv.join();

        // Cancellation
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let (base, _) = spawn_mock_server("200 OK", r#"{"data":[]}"#, Duration::ZERO);
        let err = fetch_models_with_client(
            AiProviderKind::OpenAiCompatible,
            &format!("{base}/v1"),
            None,
            &client,
            cancelled,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, CoreError::Cancelled));

        // Endpoint with embedded credentials rejected without echoing
        let err = validate_endpoint_url("https://user:topsecret@api.example/v1").unwrap_err();
        assert!(!err.to_string().contains("topsecret"));

        // Literal key redaction helper
        let sanitized = sanitize_error(&format!("boom {secret}"), Some(secret));
        assert!(!sanitized.contains(secret));
        assert!(sanitized.contains("<redacted>"));
    }
}
