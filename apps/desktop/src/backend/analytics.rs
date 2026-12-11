//! Configures Cursor feature gates so agent-host chooses the local loop.

use axum::{
    body::Body,
    extract::Extension,
    http::{Request, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use prost::Message;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::{Error, Result, backend::proxy, protocol};

pub const BOOTSTRAP_STATSIG_PATH: &str = "/aiserver.v1.AnalyticsService/BootstrapStatsig";
/// The gates Cursor and agent-host read to run turns on the local loop. Every
/// gate here is forced on; a gate that must stay off does not belong in the list.
const AGENT_GATES: [&str; 3] = [
    "nal_agent_retries",
    "agent_host_local_loop",
    "cursor_agent_host",
];

#[derive(Clone, PartialEq, Message)]
struct BootstrapStatsigResponse {
    #[prost(string, tag = "1")]
    config: String,
    #[prost(uint64, tag = "2")]
    generated_at_ms: u64,
}

/// Patches Cursor's Statsig bootstrap so the agent-host gates choose the local loop, falling back to a local bootstrap.
pub async fn bootstrap_statsig(
    Extension(upstream): Extension<proxy::CursorProxy>,
    request: Request<Body>,
) -> Result<Response<Body>> {
    let format = super::ConnectFormat::from_headers(request.headers());
    match proxy::forward_buffered(&upstream, request).await {
        Ok(response) if response.status.is_success() => {
            let patched = match format {
                super::ConnectFormat::Json => patch_upstream_json(response),
                super::ConnectFormat::Proto => patch_upstream(response),
            };
            match patched {
                Ok(response) => Ok(response),
                Err(error) => {
                    tracing::warn!(%error, "Cursor Statsig bootstrap was invalid; using local bootstrap");
                    local_response(format)
                }
            }
        }
        Ok(response) => {
            tracing::warn!(status = %response.status, "Cursor Statsig bootstrap was rejected; using local bootstrap");
            local_response(format)
        }
        Err(error) => {
            tracing::warn!(%error, "Cursor Statsig bootstrap was unavailable; using local bootstrap");
            local_response(format)
        }
    }
}

fn patch_upstream(response: proxy::BufferedResponse) -> Result<Response<Body>> {
    let body = protocol::rewrite_unary(&response.body, "Statsig", |payload| {
        let mut message = BootstrapStatsigResponse::decode(payload)?;
        let mut config = serde_json::from_str::<Value>(&message.config)?;
        configure_agent_gates(&mut config)?;
        message.config = serde_json::to_string(&config)?;
        Ok(message.encode_to_vec())
    })?;
    Ok(response.with_body(body))
}

fn patch_upstream_json(response: proxy::BufferedResponse) -> Result<Response<Body>> {
    let body = patch_statsig_json_bytes(&response.body)?;
    Ok(response.with_body(body.into()))
}

fn patch_statsig_json_bytes(body: &[u8]) -> Result<Vec<u8>> {
    let mut envelope: Value = serde_json::from_slice(body)?;
    let raw_config = envelope
        .get("config")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Protocol("Statsig JSON bootstrap is missing config string".into()))?;
    let mut config = serde_json::from_str::<Value>(raw_config)?;
    configure_agent_gates(&mut config)?;
    if let Some(root) = envelope.as_object_mut() {
        root.insert(
            "config".into(),
            Value::String(serde_json::to_string(&config)?),
        );
    }
    Ok(serde_json::to_vec(&envelope)?)
}

fn local_response(format: super::ConnectFormat) -> Result<Response<Body>> {
    let generated_at_ms = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or_default();
    let mut config = json!({
        "feature_gates": {},
        "dynamic_configs": {},
        "layer_configs": {},
        "user": {
            "userID": "local_ultra",
            "customIDs": { "localUserID": "local_ultra" }
        },
        "has_updates": true,
        "hash_used": "none",
        "sdkParams": {
            "stableID": "local_ultra",
            "disableDiagnosticsLogging": true
        },
        "time": generated_at_ms
    });
    configure_agent_gates(&mut config)?;
    let config_str = serde_json::to_string(&config)?;
    match format {
        super::ConnectFormat::Json => super::json_response(&json!({
            "config": config_str,
            "generatedAtMs": generated_at_ms.to_string(),
        })),
        super::ConnectFormat::Proto => {
            let message = BootstrapStatsigResponse {
                config: config_str,
                generated_at_ms,
            };
            Ok(super::proto_response(&message))
        }
    }
}

fn configure_agent_gates(config: &mut Value) -> Result<()> {
    let keys: Vec<String> = AGENT_GATES
        .iter()
        .map(|name| statsig_key(config, name))
        .collect();
    let root = config
        .as_object_mut()
        .ok_or_else(|| Error::Protocol("Statsig bootstrap config must be an object".into()))?;
    let gates = root
        .entry("feature_gates")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| Error::Protocol("Statsig feature_gates must be an object".into()))?;
    for key in keys {
        gates.insert(key.clone(), enabled_gate(&key));
    }
    Ok(())
}

fn statsig_key(config: &Value, name: &str) -> String {
    match config.get("hash_used").and_then(Value::as_str) {
        Some("djb2") => djb2(name),
        Some("sha256") => STANDARD.encode(Sha256::digest(name.as_bytes())),
        _ => name.to_owned(),
    }
}

fn djb2(value: &str) -> String {
    value
        .encode_utf16()
        .fold(0_u32, |hash, character| {
            hash.wrapping_mul(31).wrapping_add(u32::from(character))
        })
        .to_string()
}

fn enabled_gate(name: &str) -> Value {
    const RULE: &str = "local_enabled";
    json!({
        "name": name,
        "value": true,
        "rule_id": RULE,
        "ruleID": RULE,
        "group_name": RULE,
        "groupName": RULE,
        "secondary_exposures": [],
        "secondaryExposures": [],
        "undelegated_secondary_exposures": [],
        "undelegatedSecondaryExposures": [],
        "is_device_based": false,
        "isDeviceBased": false,
        "id_type": "userID",
        "idType": "userID"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_bootstrap_enables_the_local_loop_gate() {
        let mut config = json!({ "feature_gates": {}, "hash_used": "none" });
        configure_agent_gates(&mut config).unwrap();
        assert_eq!(
            config["feature_gates"]["agent_host_local_loop"]["value"],
            true
        );
        assert_eq!(config["feature_gates"]["cursor_agent_host"]["value"], true);
    }

    #[test]
    fn json_bootstrap_patches_config_and_keeps_envelope_fields() {
        let raw = serde_json::to_vec(&json!({
            "config": serde_json::to_string(&json!({
                "feature_gates": {},
                "hash_used": "none"
            })).unwrap(),
            "generatedAtMs": "123456"
        }))
        .unwrap();
        let patched = patch_statsig_json_bytes(&raw).unwrap();
        let envelope: Value = serde_json::from_slice(&patched).unwrap();
        assert_eq!(envelope["generatedAtMs"], "123456");
        let inner: Value = serde_json::from_str(envelope["config"].as_str().unwrap()).unwrap();
        assert_eq!(
            inner["feature_gates"]["agent_host_local_loop"]["value"],
            true
        );
    }
}
