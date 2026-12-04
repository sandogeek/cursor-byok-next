//! Fetches upstream model catalogs from `/models` for custom providers.

use std::{collections::HashSet, time::Duration};

use serde::Deserialize;
use url::Url;

use crate::{Error, Result};

use super::{
    adapters::ProtocolKind,
    client::{auth_headers, resolve_models_url},
};

const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a detection waits for the model list it probes with: a list is
/// one request in front of the probes, and Magpie's own list fetch waits 8s.
const PROBE_LIST_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_MODELS_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ERROR_SNIPPET_BYTES: usize = 512;

/// One model entry discovered from a provider's `/models` endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedModel {
    pub id: String,
    pub display_name: String,
}

#[derive(Debug, Deserialize)]
struct ModelsEnvelope {
    #[serde(default)]
    data: Vec<RawModelEntry>,
}

#[derive(Debug, Deserialize)]
struct RawModelEntry {
    id: String,
    #[serde(default, alias = "name")]
    display_name: Option<String>,
}

pub(super) async fn fetch_models(
    client: &reqwest::Client,
    base_url: &str,
    protocol: ProtocolKind,
    secret: &str,
) -> Result<Vec<FetchedModel>> {
    fetch_models_within(client, base_url, protocol, secret, FETCH_TIMEOUT).await
}

/// The models a detection probes with, asked with a bound that keeps the
/// list from holding the probes up (`PROBE_LIST_TIMEOUT`).
pub(super) async fn probe_models(
    client: &reqwest::Client,
    base_url: &str,
    protocol: ProtocolKind,
    secret: &str,
) -> Result<Vec<FetchedModel>> {
    fetch_models_within(client, base_url, protocol, secret, PROBE_LIST_TIMEOUT).await
}

async fn fetch_models_within(
    client: &reqwest::Client,
    base_url: &str,
    protocol: ProtocolKind,
    secret: &str,
    timeout: Duration,
) -> Result<Vec<FetchedModel>> {
    let endpoint = resolve_models_url(base_url)?;
    let url = Url::parse(&endpoint)
        .map_err(|error| Error::Config(format!("invalid models endpoint URL: {error}")))?;
    let mut request = client
        .get(url)
        .timeout(timeout)
        .header("accept", "application/json");
    for (name, value) in auth_headers(protocol, secret) {
        request = request.header(name, value);
    }
    if protocol == ProtocolKind::Anthropic {
        request = request.header("anthropic-version", "2023-06-01");
    }
    let response = request
        .send()
        .await
        .map_err(|error| Error::context("failed to fetch models from provider".into(), error))?;
    let status = response.status().as_u16();
    let bytes = read_bounded(response).await?;
    if !(200..300).contains(&status) {
        let snippet = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_ERROR_SNIPPET_BYTES)]);
        return Err(Error::HttpStatus {
            status,
            body: snippet.trim().to_owned(),
        });
    }
    parse_models_payload(&bytes)
}

async fn read_bounded(mut response: reqwest::Response) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| Error::context("failed to read models response".into(), error))?
    {
        if body.len().saturating_add(chunk.len()) > MAX_MODELS_RESPONSE_BYTES {
            return Err(Error::Provider(
                "models response exceeds 4 MiB limit".into(),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn parse_models_payload(bytes: &[u8]) -> Result<Vec<FetchedModel>> {
    let entries = if let Ok(envelope) = serde_json::from_slice::<ModelsEnvelope>(bytes) {
        envelope.data
    } else if let Ok(list) = serde_json::from_slice::<Vec<RawModelEntry>>(bytes) {
        list
    } else {
        return Err(Error::Provider(
            "models endpoint did not return a recognized model list".into(),
        ));
    };
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for entry in entries {
        let id = entry.id.trim().to_owned();
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        let display_name = entry
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(&id)
            .to_owned();
        models.push(FetchedModel { id, display_name });
    }
    models.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn parses_openai_and_anthropic_model_lists_deduped_and_sorted() {
        let openai = br#"{"data":[{"id":"gpt-5"},{"id":"claude-3.7","display_name":"Claude 3.7"},{"id":"gpt-5"},{"id":""}]}"#;
        let parsed = parse_models_payload(openai).unwrap();
        assert_eq!(
            parsed,
            vec![
                FetchedModel {
                    id: "claude-3.7".into(),
                    display_name: "Claude 3.7".into(),
                },
                FetchedModel {
                    id: "gpt-5".into(),
                    display_name: "gpt-5".into(),
                },
            ]
        );
    }

    #[tokio::test]
    async fn fetches_models_from_http_server_and_reports_errors() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for idx in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0_u8; 4096];
                let _ = socket.read(&mut buf).await.unwrap();
                let (status, body) = if idx == 0 {
                    (
                        "200 OK",
                        r#"{"data":[{"id":"m2","display_name":"Model Two"},{"id":"m1"}]}"#,
                    )
                } else {
                    ("401 Unauthorized", "invalid api key")
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(resp.as_bytes()).await.unwrap();
            }
        });
        let client = reqwest::Client::new();
        let ok = fetch_models(
            &client,
            &format!("http://{addr}"),
            ProtocolKind::OpenAiChat,
            "sk-test",
        )
        .await
        .unwrap();
        assert_eq!(ok.len(), 2);
        assert_eq!(ok[0].id, "m1");
        assert_eq!(ok[1].display_name, "Model Two");

        let err = fetch_models(
            &client,
            &format!("http://{addr}"),
            ProtocolKind::Anthropic,
            "sk-test",
        )
        .await
        .unwrap_err();
        assert!(matches!(err, Error::HttpStatus { status: 401, .. }));
    }
}
