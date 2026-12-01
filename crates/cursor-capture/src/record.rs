//! Record a completed request/response without blocking the forwarding path.
//!
//! The standalone [`crate::Server`] captures mid-stream. Desktop tees already
//! have, or will soon have, both bodies: this type builds one [`Exchange`],
//! decodes it, and writes it on the capture thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::body::Body;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::HeaderMap;
use parking_lot::Mutex;

use crate::capture::{BodyCompleteness, CaptureBody, CapturedBody};
use crate::config::DEFAULT_MAX_CAPTURE_BYTES;
use crate::decode::{
    capture_limit, decode_captured_content, hydrate_stored_exchange, raw_hex,
    streaming_request_message_type, streaming_response_message_type,
};
use crate::sink::CaptureSink;
use crate::store::{ExchangeStore, sorted_headers};
use crate::types::{Exchange, ExchangeState, ExchangeSummary, Payload};

/// A capture store plus the background thread that writes to it.
#[derive(Clone, Debug)]
pub struct Recorder {
    store: ExchangeStore,
    sink: CaptureSink,
    limit: usize,
}

impl Recorder {
    /// Starts a recorder over `store`. The write thread stops when every clone
    /// of this recorder has been dropped.
    #[must_use]
    pub fn new(store: ExchangeStore) -> Self {
        Self {
            store,
            sink: CaptureSink::start(),
            limit: capture_limit(DEFAULT_MAX_CAPTURE_BYTES),
        }
    }

    /// The store this recorder writes to.
    #[must_use]
    pub fn store(&self) -> &ExchangeStore {
        &self.store
    }

    /// Drops every captured exchange.
    ///
    /// # Errors
    ///
    /// Returns a database error when SQLite cannot delete the rows.
    pub fn clear(&self) -> crate::types::Result<()> {
        self.store.clear()
    }

    /// Enqueues a fully buffered request/response. Never blocks the caller.
    pub fn record_buffered(&self, traffic: CompletedTraffic) {
        let store = self.store.clone();
        let limit = self.limit;
        let job_store = store.clone();
        if !self.sink.submit(Box::new(move || {
            let _id = job_store.create(build_exchange(traffic, limit));
        })) {
            store.note_error("抓包队列已满，正文未写入数据库");
        }
    }

    /// Starts a streaming tee: the request body is forwarded and copied, and
    /// [`Tee::wrap_response`] (or [`Tee::fail`]) finishes the exchange.
    pub fn tee_request(&self, meta: TrafficMeta, body: Body) -> (Tee, Body) {
        let tee = Tee {
            recorder: self.clone(),
            inner: Arc::new(TeeInner {
                meta,
                request: Mutex::new(None),
                response: Mutex::new(None),
                failed: Mutex::new(None),
                enqueued: AtomicBool::new(false),
            }),
        };
        let on_done = tee.clone();
        let captured = CaptureBody::new(
            body,
            self.limit,
            |_| {},
            move |body| {
                on_done.finish_request(body);
            },
        );
        (tee, Body::new(captured))
    }

    /// Waits until every queued record has been written. Tests and the
    /// desktop crate use this to observe work the forwarding path only enqueues.
    pub fn flush(&self) {
        self.sink.flush();
    }
}

/// A finished HTTP exchange, ready to be decoded and stored.
#[derive(Debug, Clone)]
pub struct CompletedTraffic {
    pub method: String,
    pub url: String,
    pub host: String,
    pub path: String,
    pub request_headers: HeaderMap,
    pub request_body: Bytes,
    pub status: u16,
    pub response_headers: HeaderMap,
    pub response_body: Bytes,
    pub started_at: DateTime<Utc>,
    pub error: Option<String>,
}

/// Identity of a request whose bodies are still being teed.
#[derive(Debug, Clone)]
pub struct TrafficMeta {
    pub method: String,
    pub url: String,
    pub host: String,
    pub path: String,
    pub request_headers: HeaderMap,
    pub started_at: DateTime<Utc>,
}

/// A streaming capture that records once both bodies (or a failure) arrive.
#[derive(Clone, Debug)]
pub struct Tee {
    recorder: Recorder,
    inner: Arc<TeeInner>,
}

#[derive(Debug)]
struct TeeInner {
    meta: TrafficMeta,
    request: Mutex<Option<CapturedBody>>,
    response: Mutex<Option<CapturedResponse>>,
    failed: Mutex<Option<String>>,
    enqueued: AtomicBool,
}

#[derive(Debug)]
struct CapturedResponse {
    status: u16,
    headers: HeaderMap,
    body: CapturedBody,
}

impl Tee {
    /// Forwards and copies the upstream response body. The exchange is written
    /// when this body finishes (and the request body already has).
    pub fn wrap_response(&self, status: u16, headers: HeaderMap, body: Body) -> Body {
        let on_done = self.clone();
        let captured = CaptureBody::new(
            body,
            self.recorder.limit,
            |_| {},
            move |body| {
                on_done.finish_response(status, headers, body);
            },
        );
        Body::new(captured)
    }

    /// Records the request (if it finished) with an upstream error and no
    /// response. The first finish wins.
    pub fn fail(&self, error: impl std::fmt::Display) {
        *self.inner.failed.lock() = Some(error.to_string());
        self.maybe_enqueue();
    }

    fn finish_request(&self, body: CapturedBody) {
        *self.inner.request.lock() = Some(body);
        self.maybe_enqueue();
    }

    fn finish_response(&self, status: u16, headers: HeaderMap, body: CapturedBody) {
        *self.inner.response.lock() = Some(CapturedResponse {
            status,
            headers,
            body,
        });
        self.maybe_enqueue();
    }

    fn maybe_enqueue(&self) {
        let failed = self.inner.failed.lock().clone();
        let request_ready = self.inner.request.lock().is_some();
        let response_ready = self.inner.response.lock().is_some();
        let ready = request_ready && (response_ready || failed.is_some());
        if !ready || self.inner.enqueued.swap(true, Ordering::AcqRel) {
            return;
        }
        let request = self.inner.request.lock().take();
        let response = self.inner.response.lock().take();
        let Some(request) = request else {
            self.inner.enqueued.store(false, Ordering::Release);
            return;
        };
        let meta = self.inner.meta.clone();
        let (status, response_headers, response_body, error) = match (response, failed) {
            (Some(response), failed) => (
                response.status,
                response.headers,
                bytes_from_captured(&response.body),
                failed.or(error_from_captured(&response.body)),
            ),
            (None, failed) => (0, HeaderMap::new(), Bytes::new(), failed),
        };
        let request_error = error_from_captured(&request);
        let traffic = CompletedTraffic {
            method: meta.method,
            url: meta.url,
            host: meta.host,
            path: meta.path,
            request_headers: meta.request_headers,
            request_body: bytes_from_captured(&request),
            status,
            response_headers,
            response_body,
            started_at: meta.started_at,
            error: request_error.or(error),
        };
        self.recorder.record_buffered(traffic);
    }
}

fn bytes_from_captured(body: &CapturedBody) -> Bytes {
    Bytes::copy_from_slice(&body.bytes)
}

fn error_from_captured(body: &CapturedBody) -> Option<String> {
    // `end` is moved by `error()`; inspect by reference instead.
    match &body.end {
        crate::capture::BodyEnd::Complete => None,
        crate::capture::BodyEnd::ReadError(message) => Some(message.clone()),
        crate::capture::BodyEnd::Cancelled => Some("正文传输在读完前取消".into()),
    }
}

fn clip(bytes: &[u8], limit: usize) -> (Bytes, BodyCompleteness, i64) {
    let size = i64::try_from(bytes.len()).unwrap_or(i64::MAX);
    if bytes.len() <= limit {
        (
            Bytes::copy_from_slice(bytes),
            BodyCompleteness::Complete,
            size,
        )
    } else {
        (
            Bytes::copy_from_slice(&bytes[..limit]),
            BodyCompleteness::Truncated,
            size,
        )
    }
}

fn header_value<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .unwrap_or_default()
}

fn request_content_codec(path: &str, headers: &HeaderMap) -> String {
    let name = if streaming_request_message_type(path).is_some() {
        "connect-content-encoding"
    } else {
        "content-encoding"
    };
    header_value(headers, name).to_owned()
}

fn response_content_codec(path: &str, headers: &HeaderMap) -> String {
    if streaming_response_message_type(path).is_some() {
        return header_value(headers, "connect-content-encoding").to_owned();
    }
    let codec = header_value(headers, "connect-content-encoding");
    if !codec.is_empty() {
        return codec.to_owned();
    }
    header_value(headers, "content-encoding").to_owned()
}

fn payload_from_body(
    headers: &HeaderMap,
    body: &[u8],
    content_type: String,
    codec: String,
    limit: usize,
) -> Payload {
    let (clipped, completeness, size) = clip(body, limit);
    let decoded = if completeness == BodyCompleteness::Complete {
        decode_captured_content(&clipped, &content_type, &codec)
    } else {
        crate::decode::DecodedContent {
            text: String::new(),
            language: String::new(),
            error: Some("正文超过抓取上限，无法完整解码".into()),
        }
    };
    let is_json = !decoded.text.is_empty();
    let language = if decoded.language.is_empty() && is_json {
        "json"
    } else {
        decoded.language.as_str()
    };
    Payload {
        headers: sorted_headers(headers),
        content_type,
        content_codec: codec,
        size,
        raw_hex: raw_hex(&clipped),
        raw_truncated: completeness == BodyCompleteness::Truncated,
        decoded_json: if is_json { decoded.text } else { String::new() },
        decoded_lang: if is_json {
            language.to_owned()
        } else {
            String::new()
        },
        decode_error: decoded.error,
        frames: Vec::new(),
    }
}

fn build_exchange(traffic: CompletedTraffic, limit: usize) -> Exchange {
    let request_content_type = header_value(&traffic.request_headers, "content-type").to_owned();
    let request_codec = request_content_codec(&traffic.path, &traffic.request_headers);
    let response_content_type = header_value(&traffic.response_headers, "content-type").to_owned();
    let response_codec = response_content_codec(&traffic.path, &traffic.response_headers);
    let request = payload_from_body(
        &traffic.request_headers,
        &traffic.request_body,
        request_content_type,
        request_codec,
        limit,
    );
    let response = payload_from_body(
        &traffic.response_headers,
        &traffic.response_body,
        response_content_type,
        response_codec,
        limit,
    );
    let errored = traffic.error.is_some();
    let mut exchange = Exchange {
        summary: ExchangeSummary {
            id: String::new(),
            started_at: traffic.started_at,
            method: traffic.method,
            url: traffic.url,
            host: traffic.host,
            path: traffic.path,
            status: (traffic.status != 0).then_some(traffic.status),
            state: if errored {
                ExchangeState::Error
            } else {
                ExchangeState::Completed
            },
            duration_ms: (Utc::now() - traffic.started_at).num_milliseconds().max(0),
            request_bytes: request.size,
            response_bytes: response.size,
            request_id: String::new(),
            conversation_id: String::new(),
            request_kind: String::new(),
            response_kind: String::new(),
            frame_count: 0,
            error: traffic.error,
        },
        request,
        response,
    };
    // Hydration only runs on replayable states; temporarily mark completed so
    // frames and unary protobuf views are filled, then restore Error.
    if errored {
        exchange.summary.state = ExchangeState::Completed;
        let _ = hydrate_stored_exchange(&mut exchange);
        exchange.summary.state = ExchangeState::Error;
    } else {
        let _ = hydrate_stored_exchange(&mut exchange);
    }
    exchange
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::{HeaderValue, Method, Request};
    use http_body_util::BodyExt;
    use tempfile::TempDir;
    use tower::ServiceExt;

    #[test]
    fn record_buffered_round_trips_a_json_exchange() {
        let store = ExchangeStore::memory(200);
        let recorder = Recorder::new(store.clone());
        let mut request_headers = HeaderMap::new();
        request_headers.insert("content-type", HeaderValue::from_static("application/json"));
        request_headers.insert("authorization", HeaderValue::from_static("secret"));
        let mut response_headers = HeaderMap::new();
        response_headers.insert("content-type", HeaderValue::from_static("application/json"));
        recorder.record_buffered(CompletedTraffic {
            method: "POST".into(),
            url: "https://api2.cursor.sh/echo".into(),
            host: "api2.cursor.sh".into(),
            path: "/echo".into(),
            request_headers,
            request_body: Bytes::from_static(br#"{"ping":true}"#),
            status: 200,
            response_headers,
            response_body: Bytes::from_static(br#"{"pong":true}"#),
            started_at: Utc::now(),
            error: None,
        });
        recorder.flush();
        let exchanges = store.summaries("").unwrap();
        assert_eq!(exchanges.len(), 1, "{exchanges:?}");
        assert_eq!(exchanges[0].status, Some(200));
        assert_eq!(exchanges[0].path, "/echo");
        let detail = store.get(&exchanges[0].id).unwrap().unwrap();
        assert!(
            detail
                .request
                .headers
                .iter()
                .any(|header| header.name == "authorization" && header.value == "[已隐藏]"),
            "{:?}",
            detail.request.headers
        );
        assert!(
            detail.request.decoded_json.contains("ping"),
            "{}",
            detail.request.decoded_json
        );
        assert!(
            detail.response.decoded_json.contains("pong"),
            "{}",
            detail.response.decoded_json
        );
    }

    #[test]
    fn persistent_store_is_shared_after_clear() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("capture.db");
        let store = ExchangeStore::persistent(&path, 200).unwrap();
        let recorder = Recorder::new(store.clone());
        recorder.record_buffered(CompletedTraffic {
            method: "GET".into(),
            url: "https://api2.cursor.sh/ping".into(),
            host: "api2.cursor.sh".into(),
            path: "/ping".into(),
            request_headers: HeaderMap::new(),
            request_body: Bytes::new(),
            status: 204,
            response_headers: HeaderMap::new(),
            response_body: Bytes::new(),
            started_at: Utc::now(),
            error: None,
        });
        recorder.flush();
        assert_eq!(store.summaries("").unwrap().len(), 1);
        recorder.clear().unwrap();
        assert_eq!(store.summaries("").unwrap().len(), 0);
        let reopened = ExchangeStore::persistent(&path, 200).unwrap();
        assert_eq!(reopened.summaries("").unwrap().len(), 0);
    }

    #[tokio::test]
    async fn debug_router_can_be_merged_and_serves_the_ui() {
        let store = ExchangeStore::memory(200);
        let app = axum::Router::new()
            .route("/ok", axum::routing::get(|| async { "ok" }))
            .merge(crate::debug_router(store.clone()));
        let ui = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/__debuger__/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ui.status(), http::StatusCode::OK);
        let html =
            String::from_utf8(ui.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
        assert!(html.contains("Cursor 协议调试器"), "{html}");
        let status = app
            .oneshot(
                Request::builder()
                    .uri("/__debuger__/api/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let payload: serde_json::Value =
            serde_json::from_slice(&status.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(payload["running"], true);
        assert_eq!(payload["debugPath"], "/__debuger__/");
    }

    #[tokio::test]
    async fn tee_records_after_both_bodies_complete() {
        let store = ExchangeStore::memory(200);
        let recorder = Recorder::new(store.clone());
        let meta = TrafficMeta {
            method: Method::POST.to_string(),
            url: "https://api2.cursor.sh/echo".into(),
            host: "api2.cursor.sh".into(),
            path: "/echo".into(),
            request_headers: HeaderMap::new(),
            started_at: Utc::now(),
        };
        let (tee, request_body) = recorder.tee_request(meta, Body::from("ping"));
        let request_bytes = request_body.collect().await.unwrap().to_bytes();
        assert_eq!(&request_bytes[..], b"ping");
        let response = tee.wrap_response(201, HeaderMap::new(), Body::from("pong"));
        let response_bytes = response.collect().await.unwrap().to_bytes();
        assert_eq!(&response_bytes[..], b"pong");
        recorder.flush();
        let exchanges = store.summaries("").unwrap();
        assert_eq!(exchanges.len(), 1, "{exchanges:?}");
        assert_eq!(exchanges[0].status, Some(201));
        let detail = store.get(&exchanges[0].id).unwrap().unwrap();
        assert_eq!(detail.request.size, 4);
        assert_eq!(detail.response.size, 4);
    }
}
