//! Fast loopback-only auto-detection for free local LLM servers (Ollama and LM Studio).

use std::time::Duration;

use prism_provider_http::reqwest;
use serde_json::Value;

const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

/// One detected local OpenAI-compatible inference server on `127.0.0.1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEndpointStatus {
    /// Human-readable server name (for example `"Ollama"` or `"LM Studio"`).
    pub kind: &'static str,
    /// OpenAI-compatible `/v1` base URL ready for [`prism_core::AiConfig::endpoint_url`].
    pub endpoint_url: String,
    /// Discovered model identifiers (best effort; may be empty if no model is loaded yet).
    pub models: Vec<String>,
}

/// Parses Ollama's `GET /api/tags` JSON body into model names.
pub fn parse_ollama_tags(body: &str) -> Vec<String> {
    let Ok(parsed) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    parsed
        .get("models")
        .and_then(Value::as_array)
        .map(|models| {
            models
                .iter()
                .filter_map(|item| item.get("name").and_then(Value::as_str))
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Parses LM Studio's OpenAI-compatible `GET /v1/models` JSON body into model ids.
pub fn parse_openai_models(body: &str) -> Vec<String> {
    let Ok(parsed) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    parsed
        .get("data")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("id").and_then(Value::as_str))
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Probes `127.0.0.1:11434` (Ollama) and `127.0.0.1:1234` (LM Studio) with a strict 500 ms
/// timeout. Never contacts any non-loopback address.
pub async fn detect_local_endpoints() -> Vec<LocalEndpointStatus> {
    let Ok(client) = reqwest::Client::builder()
        .connect_timeout(PROBE_TIMEOUT)
        .timeout(PROBE_TIMEOUT)
        .build()
    else {
        return Vec::new();
    };

    let (ollama, lm_studio) = tokio::join!(
        probe_ollama(&client, "http://127.0.0.1:11434"),
        probe_lm_studio(&client, "http://127.0.0.1:1234"),
    );

    let mut found = Vec::new();
    if let Some(status) = ollama {
        found.push(status);
    }
    if let Some(status) = lm_studio {
        found.push(status);
    }
    found
}

async fn probe_ollama(client: &reqwest::Client, base_url: &str) -> Option<LocalEndpointStatus> {
    let response = client
        .get(format!("{base_url}/api/tags"))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.text().await.ok()?;
    Some(LocalEndpointStatus {
        kind: "Ollama",
        endpoint_url: format!("{base_url}/v1"),
        models: parse_ollama_tags(&body),
    })
}

async fn probe_lm_studio(client: &reqwest::Client, base_url: &str) -> Option<LocalEndpointStatus> {
    let response = client
        .get(format!("{base_url}/v1/models"))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.text().await.ok()?;
    Some(LocalEndpointStatus {
        kind: "LM Studio",
        endpoint_url: format!("{base_url}/v1"),
        models: parse_openai_models(&body),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ollama_tags_and_lm_studio_models() {
        let ollama = r#"{"models":[{"name":"llama3.2:latest"},{"name":"qwen2.5-coder:7b"}]}"#;
        assert_eq!(
            parse_ollama_tags(ollama),
            vec!["llama3.2:latest", "qwen2.5-coder:7b"]
        );

        let lm = r#"{"data":[{"id":"lmstudio-community/llama-3.2-3b"},{"id":"  "}]}"#;
        assert_eq!(
            parse_openai_models(lm),
            vec!["lmstudio-community/llama-3.2-3b"]
        );

        assert!(parse_ollama_tags("not-json").is_empty());
        assert!(parse_openai_models("{}").is_empty());
    }

    fn spawn_single_response(
        status: &'static str,
        body: &'static str,
    ) -> (String, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn probe_ollama_and_lm_studio_handle_ok_and_error_responses() {
        let client = reqwest::Client::builder()
            .connect_timeout(PROBE_TIMEOUT)
            .timeout(PROBE_TIMEOUT)
            .build()
            .unwrap();

        let (base, server) = spawn_single_response("200 OK", r#"{"models":[{"name":"llama3.2"}]}"#);
        let status = probe_ollama(&client, &base).await.expect("ollama detected");
        assert_eq!(status.kind, "Ollama");
        assert_eq!(status.endpoint_url, format!("{base}/v1"));
        assert_eq!(status.models, vec!["llama3.2"]);
        server.join().unwrap();

        let (base, server) = spawn_single_response("200 OK", r#"{"data":[{"id":"qwen2.5"}]}"#);
        let status = probe_lm_studio(&client, &base)
            .await
            .expect("lm studio detected");
        assert_eq!(status.kind, "LM Studio");
        assert_eq!(status.endpoint_url, format!("{base}/v1"));
        assert_eq!(status.models, vec!["qwen2.5"]);
        server.join().unwrap();

        let (base, server) = spawn_single_response("500 Internal Server Error", "boom");
        assert!(probe_ollama(&client, &base).await.is_none());
        server.join().unwrap();
    }
}
