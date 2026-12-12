use std::time::Duration;

use serde_json::{json, Value};

use personalos_common::{Error, Result};

use crate::credentials::SecretString;
use crate::provider::{ProviderConfig, ProviderKind};

#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub system: String,
    pub user: String,
    pub max_tokens: u32,
    pub temperature: f32,
}

impl ChatRequest {
    pub fn new(system: impl Into<String>, user: impl Into<String>) -> ChatRequest {
        ChatRequest {
            system: system.into(),
            user: user.into(),
            max_tokens: 2048,
            temperature: 0.2,
        }
    }
}

/// Send one chat completion and return the assistant's text.
///
/// The API key is only ever placed in the request header; it is never logged,
/// never serialised into the body, and is redacted from any error text the
/// provider returns.
pub fn complete(cfg: &ProviderConfig, key: &SecretString, request: &ChatRequest) -> Result<String> {
    let problems = cfg.validate();
    if !problems.is_empty() {
        return Err(Error::Invalid(problems.join("; ")));
    }
    if key.is_empty() {
        return Err(Error::Invalid("API key is empty".into()));
    }

    let (path, body) = build_request(cfg, request);
    let url = join_endpoint(&cfg.endpoint, path);

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout(Duration::from_secs(120))
        .build();

    let sent = match cfg.kind {
        ProviderKind::OpenAiCompatible => agent
            .post(&url)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json")
            .set("Authorization", &format!("Bearer {}", key.expose()))
            .send_json(body),
        ProviderKind::Anthropic => agent
            .post(&url)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json")
            .set("x-api-key", key.expose())
            .set("anthropic-version", "2023-06-01")
            .send_json(body),
    };

    let response = match sent {
        Ok(response) => response,
        Err(ureq::Error::Status(code, response)) => {
            let text = response.into_string().unwrap_or_default();
            let safe = key.redact(&text);
            return Err(Error::Invalid(format!(
                "provider returned HTTP {code}: {}",
                truncate(&safe, 400)
            )));
        }
        Err(e) => {
            return Err(Error::Invalid(format!(
                "network error: {}",
                key.redact(&e.to_string())
            )))
        }
    };

    let value: Value = response
        .into_json()
        .map_err(|e| Error::Invalid(format!("provider returned invalid JSON: {e}")))?;

    extract_text(cfg.kind, &value)
}

/// Verify that the endpoint, key and model work, using a minimal request.
pub fn test_connection(cfg: &ProviderConfig, key: &SecretString) -> Result<String> {
    let request = ChatRequest {
        system: "You are a connection test.".into(),
        user: "Reply with the single word: ok".into(),
        max_tokens: 8,
        temperature: 0.0,
    };
    let text = complete(cfg, key, &request)?;
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        return Err(Error::Invalid("provider returned an empty response".into()));
    }
    Ok(trimmed)
}

fn build_request(cfg: &ProviderConfig, request: &ChatRequest) -> (&'static str, Value) {
    match cfg.kind {
        ProviderKind::OpenAiCompatible => (
            "chat/completions",
            json!({
                "model": cfg.model,
                "messages": [
                    {"role": "system", "content": request.system},
                    {"role": "user", "content": request.user},
                ],
                "max_tokens": request.max_tokens,
                "temperature": request.temperature,
            }),
        ),
        ProviderKind::Anthropic => (
            "messages",
            json!({
                "model": cfg.model,
                "max_tokens": request.max_tokens,
                "temperature": request.temperature,
                "system": request.system,
                "messages": [
                    {"role": "user", "content": request.user},
                ],
            }),
        ),
    }
}

fn extract_text(kind: ProviderKind, value: &Value) -> Result<String> {
    let text = match kind {
        ProviderKind::OpenAiCompatible => value
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(|c| c.as_str())
            .map(|s| s.to_string()),
        ProviderKind::Anthropic => {
            // Content is an array of blocks; concatenate the text blocks.
            value
                .get("content")
                .and_then(|c| c.as_array())
                .map(|blocks| {
                    blocks
                        .iter()
                        .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                        .collect::<Vec<_>>()
                        .join("")
                })
        }
    };

    match text {
        Some(t) if !t.trim().is_empty() => Ok(t),
        Some(_) => Err(Error::Invalid("provider returned empty content".into())),
        None => Err(Error::Invalid(format!(
            "provider response has no assistant text ({} format)",
            kind.as_str()
        ))),
    }
}

fn join_endpoint(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), path)
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let truncated: String = text.chars().take(max).collect();
        format!("{truncated}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_are_joined_without_double_slashes() {
        assert_eq!(
            join_endpoint("https://api.example.com/v1/", "chat/completions"),
            "https://api.example.com/v1/chat/completions"
        );
    }

    #[test]
    fn openai_body_shape() {
        let cfg = ProviderConfig {
            id: "x".into(),
            name: "X".into(),
            kind: ProviderKind::OpenAiCompatible,
            endpoint: "https://api.example.com/v1".into(),
            model: "m".into(),
        };
        let (path, body) = build_request(&cfg, &ChatRequest::new("sys", "user"));
        assert_eq!(path, "chat/completions");
        assert_eq!(body["model"], "m");
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][1]["content"], "user");
    }

    #[test]
    fn anthropic_body_shape_puts_system_at_top_level() {
        let cfg = ProviderConfig {
            id: "x".into(),
            name: "X".into(),
            kind: ProviderKind::Anthropic,
            endpoint: "https://api.example.com/v1".into(),
            model: "m".into(),
        };
        let (path, body) = build_request(&cfg, &ChatRequest::new("sys", "user"));
        assert_eq!(path, "messages");
        assert_eq!(body["system"], "sys");
        assert_eq!(body["messages"][0]["role"], "user");
    }
}
