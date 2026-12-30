//! Native Anthropic Messages API (`/v1/messages`) transport.
//!
//! Uses only `prism-provider-http`'s re-exported `reqwest` so the crate stays on `rustls` + `ring`.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use prism_core::{
    AiProviderKind, CoreError, CoreResult, SecretKey, SecretStore, ToolCallingSupport,
};
use prism_provider_http::reqwest::{
    self, StatusCode,
    header::{CONTENT_TYPE, HeaderValue},
};
use prism_provider_http::{map_reqwest_error, map_status_error};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::client::{ChatResponse, ChatTransport, DeltaCallback, ToolCallRequest, body_snippet};

const ANTHROPIC_VERSION: &str = "2023-06-01";
const DEFAULT_MAX_TOKENS: u32 = 4096;

/// Joins the Anthropic API base URL with `/messages` (or `/v1/messages` when origin-only).
pub(crate) fn anthropic_messages_url(endpoint_url: &str) -> String {
    let base = endpoint_url.trim().trim_end_matches('/');
    if base.ends_with("/v1/messages") || base.ends_with("/messages") {
        return base.to_string();
    }
    let without_scheme = base.split_once("://").map(|(_, rest)| rest).unwrap_or(base);
    if !without_scheme.contains('/') {
        format!("{base}/v1/messages")
    } else {
        format!("{base}/messages")
    }
}

/// Converts OpenAI-shaped messages into `(system_prompt, anthropic_messages)`.
pub(crate) fn translate_messages(messages: &[Value]) -> (Option<String>, Vec<Value>) {
    let mut system_parts: Vec<String> = Vec::new();
    let mut out: Vec<Value> = Vec::new();

    for message in messages {
        let Some(object) = message.as_object() else {
            continue;
        };
        let role = object
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or_default();

        match role {
            "system" => {
                if let Some(text) = extract_plain_text(object.get("content"))
                    && !text.is_empty()
                {
                    system_parts.push(text);
                }
            }
            "user" => {
                let content = extract_plain_text(object.get("content")).unwrap_or_default();
                let blocks = vec![json!({ "type": "text", "text": content })];
                push_or_merge_turn(&mut out, "user", blocks);
            }
            "assistant" => {
                let mut blocks = Vec::new();
                if let Some(text) = extract_plain_text(object.get("content"))
                    && !text.is_empty()
                {
                    blocks.push(json!({ "type": "text", "text": text }));
                }
                if let Some(Value::Array(tool_calls)) = object.get("tool_calls") {
                    for call in tool_calls {
                        let Some(call_obj) = call.as_object() else {
                            continue;
                        };
                        let id = call_obj
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("call_0");
                        let Some(function) = call_obj.get("function").and_then(Value::as_object)
                        else {
                            continue;
                        };
                        let name = function
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let input = match function.get("arguments") {
                            Some(Value::String(raw)) => {
                                serde_json::from_str::<Value>(raw).unwrap_or_else(|_| json!({}))
                            }
                            Some(Value::Object(map)) => Value::Object(map.clone()),
                            _ => json!({}),
                        };
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": id,
                            "name": name,
                            "input": input,
                        }));
                    }
                }
                if !blocks.is_empty() {
                    push_or_merge_turn(&mut out, "assistant", blocks);
                }
            }
            "tool" => {
                let tool_use_id = object
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .unwrap_or("call_0");
                let content = extract_plain_text(object.get("content")).unwrap_or_default();
                let blocks = vec![json!({
                    "type": "tool_result",
                    "tool_use_id": tool_use_id,
                    "content": content,
                })];
                push_or_merge_turn(&mut out, "user", blocks);
            }
            _ => {}
        }
    }

    let system = (!system_parts.is_empty()).then(|| system_parts.join("\n\n"));
    (system, out)
}

fn push_or_merge_turn(out: &mut Vec<Value>, role: &str, mut blocks: Vec<Value>) {
    if let Some(last) = out.last_mut().and_then(Value::as_object_mut)
        && last.get("role").and_then(Value::as_str) == Some(role)
        && let Some(Value::Array(existing)) = last.get_mut("content")
    {
        existing.append(&mut blocks);
        return;
    }
    out.push(json!({
        "role": role,
        "content": blocks,
    }));
}

fn extract_plain_text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Array(parts)) => {
            let joined = parts
                .iter()
                .filter_map(|part| match part {
                    Value::String(text) => Some(text.as_str()),
                    Value::Object(map) => map.get("text").and_then(Value::as_str),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("");
            Some(joined)
        }
        _ => None,
    }
}

/// Converts OpenAI-style function tool schemas to Anthropic `input_schema` tools.
pub(crate) fn translate_tools(tools: &[Value]) -> Vec<Value> {
    tools
        .iter()
        .filter_map(|tool| {
            let function = tool.get("function").and_then(Value::as_object)?;
            let name = function.get("name")?.as_str()?;
            let description = function
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let input_schema = function
                .get("parameters")
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            Some(json!({
                "name": name,
                "description": description,
                "input_schema": input_schema,
            }))
        })
        .collect()
}

/// Converts OpenAI-style `tool_choice` into Anthropic `tool_choice`.
pub(crate) fn translate_tool_choice(choice: Option<Value>) -> Option<Value> {
    match choice? {
        Value::String(value) if value == "auto" => Some(json!({ "type": "auto" })),
        Value::String(value) if value == "required" => Some(json!({ "type": "any" })),
        Value::Object(map) => {
            let name = map
                .get("function")
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)?;
            Some(json!({ "type": "tool", "name": name }))
        }
        _ => None,
    }
}

/// Builds an Anthropic Messages API request payload.
pub(crate) fn build_messages_payload(
    model: &str,
    messages: &[Value],
    tools: &[Value],
    tool_choice: Option<Value>,
    stream: bool,
) -> Value {
    let (system, translated_messages) = translate_messages(messages);
    let mut payload = json!({
        "model": model,
        "max_tokens": DEFAULT_MAX_TOKENS,
        "messages": translated_messages,
    });
    let obj = payload.as_object_mut().expect("payload is a JSON object");
    if let Some(system) = system {
        obj.insert("system".to_string(), Value::String(system));
    }
    let translated_tools = translate_tools(tools);
    if !translated_tools.is_empty() {
        obj.insert("tools".to_string(), Value::Array(translated_tools));
        if let Some(choice) = translate_tool_choice(tool_choice) {
            obj.insert("tool_choice".to_string(), choice);
        }
    }
    if stream {
        obj.insert("stream".to_string(), Value::Bool(true));
    }
    payload
}

/// Converts parsed assistant text + tool calls into the OpenAI-shaped [`ChatResponse`] expected
/// by `agent.rs`.
fn build_chat_response(content: String, tool_calls: Vec<ToolCallRequest>) -> ChatResponse {
    let tool_calls_json: Vec<Value> = tool_calls
        .iter()
        .map(|call| {
            json!({
                "id": call.id,
                "type": "function",
                "function": {
                    "name": call.name,
                    "arguments": call.arguments,
                }
            })
        })
        .collect();
    let content_value = if content.is_empty() && !tool_calls_json.is_empty() {
        Value::Null
    } else {
        Value::String(content.clone())
    };
    let mut message = serde_json::Map::new();
    message.insert("role".to_string(), Value::String("assistant".to_string()));
    message.insert("content".to_string(), content_value);
    if !tool_calls_json.is_empty() {
        message.insert("tool_calls".to_string(), Value::Array(tool_calls_json));
    }
    ChatResponse {
        message: Value::Object(message),
        content,
        tool_calls,
    }
}

/// Parses a non-streaming Anthropic Messages API response JSON body.
pub(crate) fn parse_messages_response(body: &str) -> CoreResult<ChatResponse> {
    let parsed: Value = serde_json::from_str(body).map_err(|err| {
        CoreError::Provider(format!(
            "invalid Anthropic response: {err} ({})",
            body_snippet(body)
        ))
    })?;
    if let Some(err) = parsed.get("error").filter(|v| !v.is_null()) {
        let message = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Anthropic API returned an error");
        return Err(CoreError::Provider(message.to_string()));
    }
    let blocks = parsed
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            CoreError::Provider(format!(
                "Anthropic response had no content blocks ({})",
                body_snippet(body)
            ))
        })?;
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for block in blocks {
        let Some(obj) = block.as_object() else {
            continue;
        };
        match obj.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(piece) = obj.get("text").and_then(Value::as_str) {
                    text.push_str(piece);
                }
            }
            Some("tool_use") => {
                let id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("call_0")
                    .to_string();
                let name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let arguments = obj
                    .get("input")
                    .map(Value::to_string)
                    .unwrap_or_else(|| "{}".to_string());
                tool_calls.push(ToolCallRequest {
                    id,
                    name,
                    arguments,
                });
            }
            _ => {}
        }
    }
    Ok(build_chat_response(text, tool_calls))
}

#[derive(Default)]
struct PartialAnthropicTool {
    id: String,
    name: String,
    input_json: String,
    initial_input: Option<Value>,
}

/// Incremental SSE parser for Anthropic `/v1/messages` streams.
#[derive(Default)]
pub(crate) struct AnthropicSseParser {
    line_buf: Vec<u8>,
    saw_event: bool,
    done: bool,
    content: String,
    tools: BTreeMap<usize, PartialAnthropicTool>,
}

impl AnthropicSseParser {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn is_done(&self) -> bool {
        self.done
    }

    pub(crate) fn push_chunk(
        &mut self,
        chunk: &[u8],
        on_delta: Option<&DeltaCallback>,
    ) -> CoreResult<()> {
        if self.done {
            return Ok(());
        }
        self.line_buf.extend_from_slice(chunk);
        while let Some(pos) = self.line_buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.line_buf.drain(..=pos).collect();
            self.process_line_bytes(&line[..line.len() - 1], on_delta)?;
            if self.done {
                self.line_buf.clear();
                break;
            }
        }
        Ok(())
    }

    pub(crate) fn finish(mut self, on_delta: Option<&DeltaCallback>) -> CoreResult<ChatResponse> {
        if !self.done && !self.line_buf.is_empty() {
            let remaining = std::mem::take(&mut self.line_buf);
            self.process_line_bytes(&remaining, on_delta)?;
        }
        if !self.saw_event {
            return Err(CoreError::Provider(
                "Anthropic stream contained no events".to_string(),
            ));
        }
        let calls = self
            .tools
            .into_values()
            .map(|tool| {
                let arguments = if !tool.input_json.trim().is_empty() {
                    tool.input_json
                } else {
                    tool.initial_input
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "{}".to_string())
                };
                ToolCallRequest {
                    id: tool.id,
                    name: tool.name,
                    arguments,
                }
            })
            .collect();
        Ok(build_chat_response(self.content, calls))
    }

    fn process_line_bytes(
        &mut self,
        bytes: &[u8],
        on_delta: Option<&DeltaCallback>,
    ) -> CoreResult<()> {
        let line = std::str::from_utf8(bytes).map_err(|err| {
            CoreError::Provider(format!("Anthropic stream was not valid UTF-8: {err}"))
        })?;
        let line = line.trim_end_matches('\r');
        let Some(rest) = line.strip_prefix("data:") else {
            return Ok(());
        };
        let data = rest.strip_prefix(' ').unwrap_or(rest).trim();
        if data.is_empty() {
            return Ok(());
        }
        self.saw_event = true;
        let event: Value = serde_json::from_str(data).map_err(|err| {
            CoreError::Provider(format!(
                "invalid Anthropic stream chunk: {err} ({})",
                body_snippet(data)
            ))
        })?;
        let event_type = event
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match event_type {
            "error" => {
                let msg = event
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Anthropic stream returned an error");
                return Err(CoreError::Provider(msg.to_string()));
            }
            "message_stop" => {
                self.done = true;
            }
            "content_block_start" => {
                let index = event.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                if let Some(block) = event.get("content_block").and_then(Value::as_object)
                    && block.get("type").and_then(Value::as_str) == Some("tool_use")
                {
                    let id = block
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("call_0")
                        .to_string();
                    let name = block
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let initial_input = block
                        .get("input")
                        .filter(|v| !v.as_object().is_some_and(|m| m.is_empty()))
                        .cloned();
                    self.tools.insert(
                        index,
                        PartialAnthropicTool {
                            id,
                            name,
                            input_json: String::new(),
                            initial_input,
                        },
                    );
                }
            }
            "content_block_delta" => {
                let index = event.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let Some(delta) = event.get("delta").and_then(Value::as_object) else {
                    return Ok(());
                };
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        if let Some(text) = delta.get("text").and_then(Value::as_str)
                            && !text.is_empty()
                        {
                            self.content.push_str(text);
                            if let Some(cb) = on_delta {
                                cb(text);
                            }
                        }
                    }
                    Some("input_json_delta") => {
                        if let Some(piece) = delta.get("partial_json").and_then(Value::as_str) {
                            let entry = self.tools.entry(index).or_default();
                            entry.input_json.push_str(piece);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// HTTP transport for Anthropic's native Messages API.
#[derive(Clone)]
pub(crate) struct AnthropicChatClient {
    client: reqwest::Client,
    endpoint_url: String,
    model: String,
    secrets: Arc<dyn SecretStore>,
}

impl AnthropicChatClient {
    pub(crate) fn new(
        client: reqwest::Client,
        endpoint_url: impl Into<String>,
        model: impl Into<String>,
        secrets: Arc<dyn SecretStore>,
    ) -> Self {
        Self {
            client,
            endpoint_url: endpoint_url.into(),
            model: model.into(),
            secrets,
        }
    }

    async fn resolve_api_key(&self) -> CoreResult<String> {
        let key_slot = SecretKey::for_ai_provider(AiProviderKind::Anthropic)
            .ok_or_else(|| CoreError::Internal("Anthropic keyring entry missing".to_string()))?;
        let secrets = self.secrets.clone();
        let value = tokio::task::spawn_blocking(move || secrets.get(&key_slot))
            .await
            .map_err(|err| CoreError::Internal(format!("AI secret lookup task failed: {err}")))??;
        let trimmed = value
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                CoreError::Auth(
                    "Anthropic API key is not set. Add it in AI Settings (stored in OS keyring)."
                        .to_string(),
                )
            })?;
        Ok(trimmed)
    }

    async fn send_request(
        &self,
        payload: &Value,
        cancel: CancellationToken,
    ) -> CoreResult<reqwest::Response> {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let api_key = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(CoreError::Cancelled),
            result = self.resolve_api_key() => result?,
        };
        let url = anthropic_messages_url(&self.endpoint_url);
        let request = self
            .client
            .post(&url)
            .header("x-api-key", api_key)
            .header(
                "anthropic-version",
                HeaderValue::from_static(ANTHROPIC_VERSION),
            )
            .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
            .json(payload);
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(CoreError::Cancelled),
            result = request.send() => result.map_err(map_reqwest_error),
        }
    }

    pub(crate) async fn probe_tool_calling(
        &self,
        cancel: CancellationToken,
    ) -> CoreResult<ToolCallingSupport> {
        let ping_tool = json!({
            "type": "function",
            "function": {
                "name": "ping",
                "description": "Test tool. Echo the given value back.",
                "parameters": {
                    "type": "object",
                    "properties": { "value": { "type": "string" } },
                    "required": ["value"]
                }
            }
        });
        let payload = build_messages_payload(
            &self.model,
            &[json!({
                "role": "user",
                "content": "Call the ping tool with value \"pong\"."
            })],
            &[ping_tool],
            None,
            false,
        );
        let response = self.send_request(&payload, cancel.clone()).await?;
        let status = response.status();
        let body = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(CoreError::Cancelled),
            result = response.text() => result.map_err(map_reqwest_error)?,
        };
        if status.is_success() {
            Ok(ToolCallingSupport::Native)
        } else if matches!(
            status,
            StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY
        ) {
            Ok(ToolCallingSupport::Unsupported)
        } else {
            Err(map_status_error(status, &body))
        }
    }
}

#[async_trait]
impl ChatTransport for AnthropicChatClient {
    async fn complete_text(
        &self,
        messages: Vec<Value>,
        cancel: CancellationToken,
    ) -> CoreResult<String> {
        let payload = build_messages_payload(&self.model, &messages, &[], None, false);
        let response = self.send_request(&payload, cancel.clone()).await?;
        let status = response.status();
        let body = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(CoreError::Cancelled),
            result = response.text() => result.map_err(map_reqwest_error)?,
        };
        if !status.is_success() {
            return Err(map_status_error(status, &body));
        }
        let parsed = parse_messages_response(&body)?;
        if parsed.content.trim().is_empty() {
            return Err(CoreError::Provider(
                "Anthropic response contained no text".to_string(),
            ));
        }
        Ok(parsed.content.trim().to_string())
    }

    async fn complete_chat(
        &self,
        messages: Vec<Value>,
        tools: Vec<Value>,
        tool_choice: Option<Value>,
        on_delta: Option<DeltaCallback>,
        cancel: CancellationToken,
    ) -> CoreResult<ChatResponse> {
        let streaming = on_delta.is_some();
        let payload =
            build_messages_payload(&self.model, &messages, &tools, tool_choice, streaming);
        let mut response = self.send_request(&payload, cancel.clone()).await?;
        let status = response.status();
        if !status.is_success() {
            let body = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(CoreError::Cancelled),
                result = response.text() => result.map_err(map_reqwest_error)?,
            };
            return Err(map_status_error(status, &body));
        }
        if !streaming {
            let body = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(CoreError::Cancelled),
                result = response.text() => result.map_err(map_reqwest_error)?,
            };
            return parse_messages_response(&body);
        }

        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !content_type.contains("text/event-stream") {
            let body = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(CoreError::Cancelled),
                result = response.text() => result.map_err(map_reqwest_error)?,
            };
            let parsed = parse_messages_response(&body)?;
            if let Some(cb) = on_delta
                && !parsed.content.is_empty()
            {
                cb(&parsed.content);
            }
            return Ok(parsed);
        }

        let mut parser = AnthropicSseParser::new();
        loop {
            let chunk = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(CoreError::Cancelled),
                result = response.chunk() => result.map_err(map_reqwest_error)?,
            };
            let Some(chunk) = chunk else {
                break;
            };
            parser.push_chunk(&chunk, on_delta.as_ref())?;
            if parser.is_done() {
                break;
            }
        }
        parser.finish(on_delta.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn url_join_handles_v1_and_origin_only() {
        assert_eq!(
            anthropic_messages_url("https://api.anthropic.com/v1"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            anthropic_messages_url("https://api.anthropic.com/v1/"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            anthropic_messages_url("https://api.anthropic.com"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            anthropic_messages_url("https://proxy.internal/anthropic/v1/messages"),
            "https://proxy.internal/anthropic/v1/messages"
        );
    }

    #[test]
    fn translates_system_tool_calls_and_merges_consecutive_tool_results() {
        let messages = vec![
            json!({ "role": "system", "content": "Be safe." }),
            json!({ "role": "user", "content": "List tables" }),
            json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "tu_1",
                    "type": "function",
                    "function": { "name": "sql_list_tables", "arguments": "{\"connection\":\"c1\"}" }
                }]
            }),
            json!({ "role": "tool", "tool_call_id": "tu_1", "content": "users" }),
            json!({ "role": "tool", "tool_call_id": "tu_2", "content": "orders" }),
        ];
        let (system, translated) = translate_messages(&messages);
        assert_eq!(system.as_deref(), Some("Be safe."));
        assert_eq!(translated.len(), 3);
        assert_eq!(translated[1]["content"][0]["type"], "tool_use");
        assert_eq!(translated[1]["content"][0]["input"]["connection"], "c1");
        assert_eq!(translated[2]["role"], "user");
        assert_eq!(translated[2]["content"].as_array().unwrap().len(), 2);
        assert_eq!(translated[2]["content"][0]["type"], "tool_result");
        assert_eq!(translated[2]["content"][1]["tool_use_id"], "tu_2");
    }

    #[test]
    fn parses_non_streaming_text_and_tool_use_response() {
        let body = r#"{
            "content": [
                { "type": "text", "text": "Checking schema." },
                { "type": "tool_use", "id": "tu_9", "name": "sql_describe", "input": { "objects": ["public.users"] } }
            ]
        }"#;
        let parsed = parse_messages_response(body).unwrap();
        assert_eq!(parsed.content, "Checking schema.");
        assert_eq!(parsed.tool_calls.len(), 1);
        assert_eq!(parsed.tool_calls[0].id, "tu_9");
        assert_eq!(parsed.tool_calls[0].name, "sql_describe");
        assert_eq!(parsed.message["tool_calls"][0]["id"], "tu_9");
    }

    #[test]
    fn parses_streaming_text_and_tool_input_json_deltas() {
        let streamed = Arc::new(Mutex::new(String::new()));
        let sink = streamed.clone();
        let on_delta: DeltaCallback = Arc::new(move |chunk| {
            sink.lock().unwrap().push_str(chunk);
        });
        let sse = concat!(
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello \"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Prism\"}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tu_1\",\"name\":\"list_connections\",\"input\":{}}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"env\\\":\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"dev\\\"}\"}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
        let mut parser = AnthropicSseParser::new();
        parser.push_chunk(sse.as_bytes(), Some(&on_delta)).unwrap();
        let response = parser.finish(Some(&on_delta)).unwrap();
        assert_eq!(response.content, "Hello Prism");
        assert_eq!(*streamed.lock().unwrap(), "Hello Prism");
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].arguments, "{\"env\":\"dev\"}");
    }

    fn spawn_mock_http(
        content_type: &'static str,
        status: &'static str,
        body: &'static str,
    ) -> (
        String,
        std::sync::mpsc::Receiver<String>,
        std::thread::JoinHandle<()>,
    ) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept client");
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        });
        (format!("http://{addr}/v1"), rx, handle)
    }

    #[tokio::test]
    async fn anthropic_client_sends_headers_and_parses_text_and_sse() {
        let secrets = Arc::new(prism_core::InMemorySecretStore::new());
        secrets
            .set(
                &SecretKey::for_ai_provider(AiProviderKind::Anthropic).unwrap(),
                "sk-ant-mock-123",
            )
            .unwrap();
        let client = reqwest::Client::new();

        // Non-streaming text completion
        let (url, rx, server) = spawn_mock_http(
            "application/json",
            "200 OK",
            r#"{"content":[{"type":"text","text":"All indexes look healthy."}]}"#,
        );
        let transport =
            AnthropicChatClient::new(client.clone(), url, "claude-sonnet-4-5", secrets.clone());
        let text = transport
            .complete_text(
                vec![json!({ "role": "user", "content": "Check indexes" })],
                CancellationToken::new(),
            )
            .await
            .expect("complete_text succeeds");
        assert_eq!(text, "All indexes look healthy.");
        let raw_req = rx.recv().unwrap().to_ascii_lowercase();
        assert!(raw_req.contains("post /v1/messages "), "{raw_req}");
        assert!(raw_req.contains("x-api-key: sk-ant-mock-123"), "{raw_req}");
        assert!(
            raw_req.contains("anthropic-version: 2023-06-01"),
            "{raw_req}"
        );
        server.join().unwrap();

        // Streaming SSE response
        let sse_body = concat!(
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Indexed \"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"OK\"}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
        let (url, _rx, server) = spawn_mock_http("text/event-stream", "200 OK", sse_body);
        let transport =
            AnthropicChatClient::new(client.clone(), url, "claude-sonnet-4-5", secrets.clone());
        let streamed = Arc::new(Mutex::new(String::new()));
        let sink = streamed.clone();
        let on_delta: DeltaCallback = Arc::new(move |chunk| sink.lock().unwrap().push_str(chunk));
        let response = transport
            .complete_chat(
                vec![json!({ "role": "user", "content": "hi" })],
                Vec::new(),
                None,
                Some(on_delta),
                CancellationToken::new(),
            )
            .await
            .expect("streaming chat succeeds");
        assert_eq!(response.content, "Indexed OK");
        assert_eq!(*streamed.lock().unwrap(), "Indexed OK");
        server.join().unwrap();

        // Missing API key returns Auth error before hitting network
        let empty_transport = AnthropicChatClient::new(
            client,
            "http://127.0.0.1:9/v1",
            "claude-sonnet-4-5",
            Arc::new(prism_core::InMemorySecretStore::new()),
        );
        let err = empty_transport
            .complete_text(
                vec![json!({ "role": "user", "content": "hi" })],
                CancellationToken::new(),
            )
            .await
            .expect_err("missing key must fail");
        assert!(matches!(err, CoreError::Auth(_)), "{err:?}");
    }
}
