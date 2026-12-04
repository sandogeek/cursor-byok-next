//! Probe which protocols a custom provider's Base URL answers.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use url::Url;

use crate::{Error, Result};

use super::{
    adapters::ProtocolKind,
    client::{auth_headers, resolve_endpoint},
};

const DETECT_TIMEOUT: Duration = Duration::from_secs(12);
const DETECT_MAX_MODELS: usize = 8;
const DETECT_WIDE: usize = 4;
const MAX_PROBE_BODY_BYTES: usize = 8 * 1024;

/// What one protocol answered at the URL it was asked at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detection {
    pub protocol: ProtocolKind,
    pub ok: bool,
    pub status: Option<u32>,
    pub error: String,
    pub ms: u32,
    pub base: String,
    pub model: String,
}

/// Per-model detections used by "each picked model".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelDetection {
    pub model: String,
    pub results: Vec<Detection>,
}

const PROTOCOLS: [ProtocolKind; 3] = [
    ProtocolKind::OpenAiChat,
    ProtocolKind::OpenAiResponses,
    ProtocolKind::Anthropic,
];

/// The Base URL as `protocol` stores it: Anthropic's root, `/v1` for chat and Responses.
pub(super) fn detect_base(base: &str, protocol: ProtocolKind) -> Result<String> {
    let mut url = base.trim().trim_end_matches('/').to_owned();
    for suffix in [
        "/chat/completions",
        "/responses",
        "/v1/messages",
        "/messages",
    ] {
        if let Some(stripped) = url.strip_suffix(suffix) {
            let trimmed = stripped.trim_end_matches('/').to_owned();
            url = trimmed;
        }
    }
    match protocol {
        ProtocolKind::Anthropic => {
            let stripped = url.strip_suffix("/v1").map(str::to_owned);
            Ok(stripped.unwrap_or(url))
        }
        ProtocolKind::OpenAiChat | ProtocolKind::OpenAiResponses => {
            let parsed = Url::parse(&url)
                .map_err(|error| Error::Config(format!("invalid provider base URL: {error}")))?;
            if parsed.path().trim_end_matches('/').is_empty() {
                Ok(format!("{url}/v1"))
            } else {
                Ok(url)
            }
        }
    }
}

fn tiny_body(protocol: ProtocolKind, model: &str) -> Value {
    match protocol {
        ProtocolKind::OpenAiChat => json!({
            "model": model,
            "messages": [{"role": "user", "content": "hi"}],
            "max_tokens": 1
        }),
        ProtocolKind::OpenAiResponses => json!({
            "model": model,
            "input": "hi",
            "max_output_tokens": 1
        }),
        ProtocolKind::Anthropic => json!({
            "model": model,
            "max_tokens": 1,
            "messages": [{"role": "user", "content": "hi"}]
        }),
    }
}

fn snippet(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&bytes[..bytes.len().min(512)])
        .trim()
        .chars()
        .take(180)
        .collect()
}

fn failed(protocol: ProtocolKind, model: &str, base: String, error: String) -> Detection {
    Detection {
        protocol,
        ok: false,
        status: None,
        error,
        ms: 0,
        base,
        model: model.to_owned(),
    }
}

async fn probe_one(
    client: &reqwest::Client,
    base_url: &str,
    protocol: ProtocolKind,
    secret: &str,
    model: &str,
) -> Detection {
    let stored = match detect_base(base_url, protocol) {
        Ok(value) => value,
        Err(error) => return failed(protocol, model, String::new(), error.to_string()),
    };
    let endpoint = match resolve_endpoint(&stored, protocol) {
        Ok(value) => value,
        Err(error) => return failed(protocol, model, stored, error.to_string()),
    };
    let parsed = match Url::parse(&endpoint) {
        Ok(value) => value,
        Err(error) => {
            return failed(
                protocol,
                model,
                stored,
                format!("invalid detect URL: {error}"),
            );
        }
    };
    if model.trim().is_empty() {
        return failed(
            protocol,
            "",
            stored,
            "no model to try: type one the vendor serves".into(),
        );
    }
    let body = tiny_body(protocol, model).to_string();
    let mut request = client
        .post(parsed)
        .timeout(DETECT_TIMEOUT)
        .header("accept", "application/json")
        .header("content-type", "application/json")
        .body(body);
    for (name, value) in auth_headers(protocol, secret) {
        request = request.header(name, value);
    }
    if protocol == ProtocolKind::Anthropic {
        request = request.header("anthropic-version", "2023-06-01");
    }
    let started = Instant::now();
    let result = request.send().await;
    let ms =
        u32::try_from(started.elapsed().as_millis().min(u128::from(u32::MAX))).unwrap_or(u32::MAX);
    match result {
        Ok(response) => {
            let status = u32::from(response.status().as_u16());
            let mut body = Vec::new();
            let mut reader = response;
            while let Ok(Some(chunk)) = reader.chunk().await {
                if body.len().saturating_add(chunk.len()) > MAX_PROBE_BODY_BYTES {
                    break;
                }
                body.extend_from_slice(&chunk);
            }
            let ok = (200..300).contains(&status);
            Detection {
                protocol,
                ok,
                status: Some(status),
                error: if ok { String::new() } else { snippet(&body) },
                ms,
                base: stored,
                model: model.to_owned(),
            }
        }
        Err(error) => Detection {
            protocol,
            ok: false,
            status: None,
            error: error.to_string(),
            ms,
            base: stored,
            model: model.to_owned(),
        },
    }
}

/// Asks Chat, Responses and Anthropic at `base_url` with the smallest request.
pub(super) async fn detect_protocols(
    client: &reqwest::Client,
    base_url: &str,
    secret: &str,
    model: &str,
) -> Vec<Detection> {
    let (chat, responses, anthropic) = tokio::join!(
        probe_one(client, base_url, ProtocolKind::OpenAiChat, secret, model),
        probe_one(
            client,
            base_url,
            ProtocolKind::OpenAiResponses,
            secret,
            model
        ),
        probe_one(client, base_url, ProtocolKind::Anthropic, secret, model),
    );
    vec![chat, responses, anthropic]
}

/// Asks each of `models` (capped) on every protocol, a few at a time.
pub(super) async fn detect_models(
    client: &reqwest::Client,
    base_url: &str,
    secret: &str,
    models: &[String],
) -> (Vec<ModelDetection>, Vec<Detection>) {
    let mut ids = Vec::new();
    for model in models {
        let id = model.trim();
        if !id.is_empty() && !ids.iter().any(|existing: &String| existing == id) {
            ids.push(id.to_owned());
        }
    }
    ids.truncate(DETECT_MAX_MODELS);
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(DETECT_WIDE));
    let mut tasks = Vec::new();
    for (index, model) in ids.iter().enumerate() {
        for protocol in PROTOCOLS {
            let client = client.clone();
            let base_url = base_url.to_owned();
            let secret = secret.to_owned();
            let model = model.clone();
            let semaphore = std::sync::Arc::clone(&semaphore);
            tasks.push(async move {
                let Ok(_permit) = semaphore.acquire().await else {
                    return (
                        index,
                        Detection {
                            protocol,
                            ok: false,
                            status: None,
                            error: "detect cancelled".into(),
                            ms: 0,
                            base: String::new(),
                            model,
                        },
                    );
                };
                let detection = probe_one(&client, &base_url, protocol, &secret, &model).await;
                (index, detection)
            });
        }
    }
    let mut per_model: Vec<ModelDetection> = ids
        .iter()
        .map(|model| ModelDetection {
            model: model.clone(),
            results: Vec::new(),
        })
        .collect();
    for (index, detection) in futures_util::future::join_all(tasks).await {
        per_model[index].results.push(detection);
    }
    let summary = PROTOCOLS
        .into_iter()
        .map(|protocol| {
            per_model
                .iter()
                .flat_map(|item| item.results.iter())
                .find(|item| item.protocol == protocol && item.ok)
                .cloned()
                .or_else(|| {
                    per_model
                        .first()
                        .and_then(|item| {
                            item.results
                                .iter()
                                .find(|result| result.protocol == protocol)
                        })
                        .cloned()
                })
                .unwrap_or(Detection {
                    protocol,
                    ok: false,
                    status: None,
                    error: "no model to try: type one the vendor serves".into(),
                    ms: 0,
                    base: String::new(),
                    model: String::new(),
                })
        })
        .collect();
    (per_model, summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_base_respells_openai_and_anthropic() {
        assert_eq!(
            detect_base("https://relay.example/v1", ProtocolKind::OpenAiChat).unwrap(),
            "https://relay.example/v1"
        );
        assert_eq!(
            detect_base("https://relay.example", ProtocolKind::OpenAiResponses).unwrap(),
            "https://relay.example/v1"
        );
        assert_eq!(
            detect_base(
                "https://relay.example/v1/chat/completions",
                ProtocolKind::OpenAiChat
            )
            .unwrap(),
            "https://relay.example/v1"
        );
        assert_eq!(
            detect_base("https://relay.example/v1", ProtocolKind::Anthropic).unwrap(),
            "https://relay.example"
        );
        assert_eq!(
            detect_base("https://relay.example/v1/messages", ProtocolKind::Anthropic).unwrap(),
            "https://relay.example"
        );
    }
}
