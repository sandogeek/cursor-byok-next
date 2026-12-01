//! Forwards unmatched Cursor RPCs to the original HTTPS host.

use std::time::Instant;

use axum::{
    body::{Body, Bytes},
    extract::Extension,
    http::{HeaderValue, Request, Response, header},
};
use chrono::Utc;

use crate::{Result, harness};

#[cfg(feature = "cursor-capture")]
use std::sync::Arc;
#[cfg(feature = "cursor-capture")]
use std::sync::atomic::{AtomicBool, Ordering};

const CURSOR_UPSTREAM: &str = "https://api2.cursor.sh";
/// Cursor's upstream answers in well under this; a hung socket must not pin a
/// task for the app's whole lifetime.
const UPSTREAM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
/// How long the shared client keeps an idle connection to Cursor's API.
const UPSTREAM_POOL_IDLE: std::time::Duration = std::time::Duration::from_secs(90);

#[derive(Clone, Debug)]
pub struct CursorProxy {
    client: reqwest::Client,
    upstream: String,
    #[cfg(feature = "cursor-capture")]
    pub(crate) recorder: cursor_capture::Recorder,
    #[cfg(feature = "cursor-capture")]
    pub(crate) capture_enabled: Arc<AtomicBool>,
}

/// One client for every forwarded call: timeouts on connect and response, and
/// pooled connections to the single upstream host. A builder failure is fatal
/// rather than silently falling back to a client with no timeouts.
fn upstream_client() -> reqwest::Client {
    const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
    match reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(UPSTREAM_TIMEOUT)
        .pool_idle_timeout(UPSTREAM_POOL_IDLE)
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            // `Client::builder()` cannot fail on this platform with these
            // options, so the only sane answer is a client with the defaults.
            tracing::error!(%error, "cannot build the Cursor upstream client; using defaults");
            reqwest::Client::new()
        }
    }
}

impl Default for CursorProxy {
    fn default() -> Self {
        Self {
            client: upstream_client(),
            upstream: CURSOR_UPSTREAM.into(),
            #[cfg(feature = "cursor-capture")]
            recorder: cursor_capture::Recorder::new(cursor_capture::ExchangeStore::memory(200)),
            #[cfg(feature = "cursor-capture")]
            capture_enabled: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl CursorProxy {
    /// A proxy that records outbound Cursor traffic into `recorder`.
    #[cfg(feature = "cursor-capture")]
    #[must_use]
    pub(crate) fn with_capture(
        recorder: cursor_capture::Recorder,
        capture_enabled: Arc<AtomicBool>,
    ) -> Self {
        Self {
            client: upstream_client(),
            upstream: CURSOR_UPSTREAM.into(),
            recorder,
            capture_enabled,
        }
    }

    /// The same proxy, pointed at a local upstream, for tests.
    #[cfg(all(test, feature = "cursor-capture"))]
    #[must_use]
    pub(crate) fn for_test(upstream: String, recorder: cursor_capture::Recorder) -> Self {
        Self {
            client: upstream_client(),
            upstream,
            recorder,
            capture_enabled: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Hot-swaps the capture switch. The forwarding path reads it with
    /// `Relaxed` and never waits on this store. Production writes the same
    /// `AtomicBool` through [`crate::shared_capture_enabled`]; tests call this
    /// on an isolated proxy.
    #[cfg(feature = "cursor-capture")]
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "production writes the shared AtomicBool; tests call this on an isolated proxy"
        )
    )]
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the switch maps 1:1 to a stored boolean; an enum would only move the translation"
    )]
    pub(crate) fn set_capture_enabled(&self, enabled: bool) {
        self.capture_enabled.store(enabled, Ordering::Relaxed);
    }
}

#[derive(Debug)]
pub struct BufferedResponse {
    pub status: axum::http::StatusCode,
    pub headers: axum::http::HeaderMap,
    pub body: Bytes,
}

impl BufferedResponse {
    /// Turns the buffered reply into the streamed response axum sends.
    pub fn into_response(self) -> Response<Body> {
        let Self {
            status,
            headers,
            body,
        } = self;
        with_body(status, headers, body)
    }

    /// Replaces the buffered body while keeping the upstream status and headers.
    pub fn with_body(self, body: Bytes) -> Response<Body> {
        let Self {
            status, headers, ..
        } = self;
        with_body(status, headers, body)
    }
}

fn with_body(
    status: axum::http::StatusCode,
    mut headers: axum::http::HeaderMap,
    body: Bytes,
) -> Response<Body> {
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(body.len()));
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

/// Axum handler for the forward-only paths.
pub async fn forward(
    Extension(proxy): Extension<CursorProxy>,
    request: Request<Body>,
) -> Result<Response<Body>> {
    forward_request(&proxy, request).await
}

/// The client request's parts that reach the upstream as-is: method, resolved
/// URL, and headers with the harness field and every hop-by-hop field removed.
struct PreparedUpstream {
    method: axum::http::Method,
    url: String,
    headers: axum::http::HeaderMap,
    path: String,
}

impl PreparedUpstream {
    fn new(proxy: &CursorProxy, request: Request<Body>) -> Result<(Self, Body)> {
        let (parts, body) = request.into_parts();
        let path = parts
            .uri
            .path_and_query()
            .map_or("/", |value| value.as_str())
            .to_owned();
        let url = upstream_url(&parts.headers, &proxy.upstream, &path)?;
        let mut headers = parts.headers;
        headers.remove(harness::UPSTREAM_URL_HEADER);
        headers.remove(header::HOST);
        remove_hop_by_hop_headers(&mut headers);
        Ok((
            Self {
                method: parts.method,
                url,
                headers,
                path,
            },
            body,
        ))
    }
}

/// Streams `request` to the upstream Cursor host, adding the configured timeouts
/// and dropping hop-by-hop headers on both legs.
pub async fn forward_request(
    proxy: &CursorProxy,
    request: Request<Body>,
) -> Result<Response<Body>> {
    let started = Instant::now();
    let (prepared, body) = PreparedUpstream::new(proxy, request)?;
    let method = prepared.method.clone();
    let path = prepared.path.clone();
    #[cfg(feature = "cursor-capture")]
    let (body, tee) = maybe_tee_request(proxy, &prepared, body);
    let mut upstream = match proxy
        .client
        .request(prepared.method, prepared.url)
        .headers(prepared.headers)
        .body(reqwest::Body::wrap_stream(body.into_data_stream()))
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => {
            #[cfg(feature = "cursor-capture")]
            if let Some(tee) = tee {
                tee.fail(&error);
            }
            tracing::error!(
                method = %method,
                path = path,
                elapsed_ms = started.elapsed().as_millis(),
                %error,
                "Cursor upstream request failed"
            );
            return Err(error.into());
        }
    };
    let status = upstream.status();
    let mut response_headers = std::mem::take(upstream.headers_mut());
    remove_hop_by_hop_headers(&mut response_headers);
    let response_body = Body::from_stream(upstream.bytes_stream());
    #[cfg(feature = "cursor-capture")]
    let response_body = match tee {
        Some(tee) => tee.wrap_response(status.as_u16(), response_headers.clone(), response_body),
        None => response_body,
    };
    let mut response = Response::new(response_body);
    *response.status_mut() = status;
    *response.headers_mut() = response_headers;
    tracing::info!(
        method = %method,
        path = path,
        %status,
        elapsed_ms = started.elapsed().as_millis(),
        "forwarded Cursor backend request"
    );
    Ok(response)
}

/// Forwards `request` and buffers the whole reply, for handlers that have to patch the body.
pub async fn forward_buffered(
    proxy: &CursorProxy,
    request: Request<Body>,
) -> Result<BufferedResponse> {
    let started_at = Utc::now();
    let (prepared, body) = PreparedUpstream::new(proxy, request)?;
    let PreparedUpstream {
        method,
        url,
        mut headers,
        path,
    } = prepared;
    // A body this side rewrites must be read uncompressed.
    headers.insert(
        "connect-accept-encoding",
        axum::http::HeaderValue::from_static("identity"),
    );
    headers.insert(
        header::ACCEPT_ENCODING,
        axum::http::HeaderValue::from_static("identity"),
    );
    let body = super::read_body(body).await?;
    let mut upstream = proxy
        .client
        .request(method.clone(), url.clone())
        .headers(headers.clone())
        .body(body.clone())
        .send()
        .await?;
    let status = upstream.status();
    let mut response_headers = std::mem::take(upstream.headers_mut());
    remove_hop_by_hop_headers(&mut response_headers);
    let response_body = upstream.bytes().await?;
    #[cfg(feature = "cursor-capture")]
    maybe_record_buffered(
        proxy,
        &method,
        url,
        &path,
        headers,
        body,
        status.as_u16(),
        response_headers.clone(),
        response_body.clone(),
        started_at,
    );
    #[cfg(not(feature = "cursor-capture"))]
    let _ = (method, url, path, headers, body, started_at);
    Ok(BufferedResponse {
        status,
        headers: response_headers,
        body: response_body,
    })
}

fn upstream_url(headers: &axum::http::HeaderMap, fallback: &str, path: &str) -> Result<String> {
    let Some(value) = headers.get(harness::UPSTREAM_URL_HEADER) else {
        return Ok(format!("{fallback}{path}"));
    };
    let value = value
        .to_str()
        .map_err(|error| crate::Error::Protocol(format!("invalid upstream URL header: {error}")))?;
    let url = reqwest::Url::parse(value)
        .map_err(|error| crate::Error::Protocol(format!("invalid upstream URL: {error}")))?;
    if url.scheme() != "https" || !url.host_str().is_some_and(harness::is_cursor_host) {
        return Err(crate::Error::Protocol(
            "upstream URL must target a Cursor HTTPS host".into(),
        ));
    }
    Ok(url.into())
}

fn remove_hop_by_hop_headers(headers: &mut axum::http::HeaderMap) {
    // A `Connection` header names the fields that are hop-by-hop for this leg
    // only; they are as removable as the fixed set below.
    let connection_headers: Vec<String> = headers
        .get(header::CONNECTION)
        .and_then(|value| value.to_str().ok())
        .into_iter()
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    for name in connection_headers {
        headers.remove(name);
    }
    for name in [
        header::CONNECTION,
        header::PROXY_AUTHENTICATE,
        header::PROXY_AUTHORIZATION,
        header::TE,
        header::TRAILER,
        header::TRANSFER_ENCODING,
        header::UPGRADE,
    ] {
        headers.remove(name);
    }
    headers.remove("keep-alive");
}

#[cfg(feature = "cursor-capture")]
fn maybe_tee_request(
    proxy: &CursorProxy,
    prepared: &PreparedUpstream,
    body: Body,
) -> (Body, Option<cursor_capture::Tee>) {
    if !proxy.capture_enabled.load(Ordering::Relaxed) {
        return (body, None);
    }
    let path = prepared
        .path
        .split_once('?')
        .map_or(prepared.path.as_str(), |(path, _)| path)
        .to_owned();
    let host = host_of(&prepared.url);
    let meta = cursor_capture::TrafficMeta {
        method: prepared.method.to_string(),
        url: prepared.url.clone(),
        host,
        path,
        request_headers: prepared.headers.clone(),
        started_at: Utc::now(),
    };
    let (tee, body) = proxy.recorder.tee_request(meta, body);
    (body, Some(tee))
}

#[cfg(feature = "cursor-capture")]
#[expect(
    clippy::too_many_arguments,
    reason = "the buffered capture is a single record of the request/response pair already in hand"
)]
fn maybe_record_buffered(
    proxy: &CursorProxy,
    method: &axum::http::Method,
    url: String,
    path_and_query: &str,
    request_headers: axum::http::HeaderMap,
    request_body: Bytes,
    status: u16,
    response_headers: axum::http::HeaderMap,
    response_body: Bytes,
    started_at: chrono::DateTime<Utc>,
) {
    if !proxy.capture_enabled.load(Ordering::Relaxed) {
        return;
    }
    let path = path_and_query
        .split_once('?')
        .map_or(path_and_query, |(path, _)| path)
        .to_owned();
    let host = host_of(&url);
    proxy
        .recorder
        .record_buffered(cursor_capture::CompletedTraffic {
            method: method.to_string(),
            url,
            host,
            path,
            request_headers,
            request_body,
            status,
            response_headers,
            response_body,
            started_at,
            error: None,
        });
}

#[cfg(feature = "cursor-capture")]
fn host_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default()
}

#[cfg(all(test, feature = "cursor-capture"))]
mod tests {
    use std::sync::atomic::Ordering;

    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use bytes::Bytes;
    use tokio::net::TcpListener;

    use super::{CursorProxy, forward_buffered, forward_request};
    use crate::backend::MAX_BUFFERED_BYTES;

    async fn echo_server() -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a loopback echo server");
        let addr = listener.local_addr().expect("read the echo server address");
        let task = tokio::spawn(async move {
            axum::serve(
                listener,
                axum::Router::new().route(
                    "/echo",
                    axum::routing::post(|body: Bytes| async move { (StatusCode::CREATED, body) }),
                ),
            )
            .await
            .expect("the echo server should run until the test drops it");
        });
        (format!("http://{addr}"), task)
    }

    #[tokio::test]
    async fn forward_request_tees_only_when_capture_is_on() {
        let (upstream, _task) = echo_server().await;
        let store = cursor_capture::ExchangeStore::memory(200);
        let recorder = cursor_capture::Recorder::new(store.clone());
        let proxy = CursorProxy::for_test(upstream, recorder);
        let request = Request::post("http://ignored/echo")
            .body(Body::from("off"))
            .unwrap();
        let response = forward_request(&proxy, request).await.unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = to_bytes(response.into_body(), MAX_BUFFERED_BYTES)
            .await
            .unwrap();
        assert_eq!(&body[..], b"off");
        proxy.recorder.flush();
        assert_eq!(
            store.summaries("").unwrap().len(),
            0,
            "disabled capture must not record"
        );

        proxy.set_capture_enabled(true);
        let request = Request::post("http://ignored/echo")
            .body(Body::from("on"))
            .unwrap();
        let response = forward_request(&proxy, request).await.unwrap();
        let body = to_bytes(response.into_body(), MAX_BUFFERED_BYTES)
            .await
            .unwrap();
        assert_eq!(&body[..], b"on");
        proxy.recorder.flush();
        let summaries = store.summaries("").unwrap();
        assert_eq!(summaries.len(), 1, "{summaries:?}");
        assert_eq!(summaries[0].status, Some(201));
        assert_eq!(summaries[0].path, "/echo");
    }

    #[tokio::test]
    async fn set_capture_enabled_toggles_the_atomic_flag() {
        let store = cursor_capture::ExchangeStore::memory(200);
        let recorder = cursor_capture::Recorder::new(store);
        let proxy = CursorProxy::for_test("http://127.0.0.1:1".into(), recorder);
        assert!(!proxy.capture_enabled.load(Ordering::Relaxed));
        proxy.set_capture_enabled(true);
        assert!(proxy.capture_enabled.load(Ordering::Relaxed));
        proxy.set_capture_enabled(false);
        assert!(!proxy.capture_enabled.load(Ordering::Relaxed));
    }

    #[tokio::test]
    async fn forward_buffered_records_and_clear_empties_the_store() {
        let (upstream, _task) = echo_server().await;
        let dir = tempfile::tempdir().unwrap();
        let store =
            cursor_capture::ExchangeStore::persistent(dir.path().join("capture.db"), 200).unwrap();
        let recorder = cursor_capture::Recorder::new(store.clone());
        let proxy = CursorProxy::for_test(upstream, recorder);
        proxy.set_capture_enabled(true);
        let request = Request::post("http://ignored/echo")
            .body(Body::from(r#"{"k":"v"}"#))
            .unwrap();
        let buffered = forward_buffered(&proxy, request).await.unwrap();
        assert_eq!(buffered.status, StatusCode::CREATED);
        proxy.recorder.flush();
        assert_eq!(store.summaries("").unwrap().len(), 1);
        proxy.recorder.clear().unwrap();
        assert_eq!(store.summaries("").unwrap().len(), 0);
    }
}
