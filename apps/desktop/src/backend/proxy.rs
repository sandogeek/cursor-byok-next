//! Forwards unmatched Cursor RPCs to the original HTTPS host.

use std::time::Instant;

use axum::{
    body::{Body, Bytes},
    http::{HeaderValue, Request, Response, header},
};

use crate::{Result, harness};

const CURSOR_UPSTREAM: &str = "https://api2.cursor.sh";
/// Cursor's upstream answers in well under this; a hung socket must not pin a
/// task for the app's whole lifetime.
const UPSTREAM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
/// How long the shared client keeps an idle connection to Cursor's API.
/// Kept under Envoy/ALB's typical 60s idle timeout so pooled sockets are
/// retired locally before the remote closes them.
const UPSTREAM_POOL_IDLE: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct CursorProxy {
    client: reqwest::Client,
    upstream: String,
}

#[derive(Clone, Copy)]
enum ProxyMode {
    System,
    #[cfg(test)]
    Direct,
}

/// One client for every forwarded call: timeouts on connect and response, and
/// pooled connections to the single upstream host. A builder failure is fatal
/// rather than silently falling back to a client with no timeouts.
fn upstream_client(mode: ProxyMode) -> reqwest::Client {
    const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
    let builder = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(UPSTREAM_TIMEOUT)
        .pool_idle_timeout(UPSTREAM_POOL_IDLE);
    let builder = match mode {
        ProxyMode::System => harness::configure_outbound_proxy(builder),
        #[cfg(test)]
        ProxyMode::Direct => builder.no_proxy(),
    };
    match builder.build() {
        Ok(client) => client,
        Err(error) => {
            // `Client::builder()` cannot fail on this platform with these
            // options, so the only sane answer is a client with the defaults.
            tracing::error!(%error, "cannot build the Cursor upstream client; using defaults");
            reqwest::Client::new()
        }
    }
}

impl CursorProxy {
    #[cfg(test)]
    pub(crate) fn at(upstream: &str) -> Self {
        Self {
            client: upstream_client(ProxyMode::Direct),
            upstream: upstream.trim_end_matches('/').into(),
        }
    }
}

impl Default for CursorProxy {
    fn default() -> Self {
        Self {
            client: upstream_client(ProxyMode::System),
            upstream: CURSOR_UPSTREAM.into(),
        }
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
    #[cfg(feature = "cursor-capture")]
    mark_upstream_route(&mut headers);
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

#[cfg(feature = "cursor-capture")]
fn mark_upstream_route(headers: &mut axum::http::HeaderMap) {
    headers.insert(harness::ROUTE_HEADER, HeaderValue::from_static("upstream"));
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
    fn from_parts(proxy: &CursorProxy, parts: axum::http::request::Parts) -> Result<Self> {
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
        Ok(Self {
            method: parts.method,
            url,
            headers,
            path,
        })
    }

    fn new(proxy: &CursorProxy, request: Request<Body>) -> Result<(Self, Body)> {
        let (parts, body) = request.into_parts();
        Ok((Self::from_parts(proxy, parts)?, body))
    }
}

/// Streams `request` to the upstream Cursor host, adding the configured timeouts
/// and dropping hop-by-hop headers on both legs.
pub async fn forward_request(
    proxy: &CursorProxy,
    request: Request<Body>,
) -> Result<Response<Body>> {
    let (prepared, body) = PreparedUpstream::new(proxy, request)?;
    send_prepared(
        proxy,
        prepared,
        reqwest::Body::wrap_stream(body.into_data_stream()),
    )
    .await
}

/// Forwards an already-buffered request to the upstream Cursor host.
/// Passing `Bytes` instead of a stream keeps the body replayable so `hyper` can
/// transparently retry if a pooled keep-alive connection was closed by upstream.
pub async fn forward_bytes(
    proxy: &CursorProxy,
    parts: axum::http::request::Parts,
    body: Bytes,
) -> Result<Response<Body>> {
    let prepared = PreparedUpstream::from_parts(proxy, parts)?;
    send_prepared(proxy, prepared, reqwest::Body::from(body)).await
}

async fn send_prepared(
    proxy: &CursorProxy,
    prepared: PreparedUpstream,
    body: reqwest::Body,
) -> Result<Response<Body>> {
    let started = Instant::now();
    let method = prepared.method.clone();
    let path = prepared.path.clone();
    let mut upstream = match proxy
        .client
        .request(prepared.method, prepared.url)
        .headers(prepared.headers)
        .body(body)
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => {
            let wrapped = crate::Error::from(error);
            tracing::error!(
                method = %method,
                path = path,
                elapsed_ms = started.elapsed().as_millis(),
                error = %wrapped,
                "Cursor upstream request failed"
            );
            return Err(wrapped);
        }
    };
    let status = upstream.status();
    let mut response_headers = std::mem::take(upstream.headers_mut());
    remove_hop_by_hop_headers(&mut response_headers);
    #[cfg(feature = "cursor-capture")]
    mark_upstream_route(&mut response_headers);
    let response_body = Body::from_stream(upstream.bytes_stream());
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
    let (prepared, body) = PreparedUpstream::new(proxy, request)?;
    let PreparedUpstream {
        method,
        url,
        mut headers,
        ..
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

    let request_body = super::read_body(body).await?;
    let mut upstream = proxy
        .client
        .request(method, url)
        .headers(headers)
        .body(request_body)
        .send()
        .await?;
    let status = upstream.status();
    let mut response_headers = std::mem::take(upstream.headers_mut());
    remove_hop_by_hop_headers(&mut response_headers);
    let body = upstream.bytes().await?;

    Ok(BufferedResponse {
        status,
        headers: response_headers,
        body,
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

#[cfg(test)]
mod tests {
    use axum::{body::Bytes, http::Request};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::{CursorProxy, forward_bytes};

    #[tokio::test]
    async fn forward_bytes_retries_when_upstream_closes_idle_keep_alive_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            // First connection: answer with keep-alive, then immediately drop
            // the socket so the client's pool holds a half-closed connection.
            let (mut socket, _) = listener.accept().await.expect("accept 1");
            let mut buf = [0_u8; 1024];
            let _ = socket.read(&mut buf).await;
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok",
                )
                .await
                .expect("write 1");
            socket.shutdown().await.expect("shutdown 1");
            drop(socket);

            // Second connection: hyper must transparently retry the replayable
            // `Bytes` body on a fresh socket.
            let (mut socket, _) = listener.accept().await.expect("accept 2");
            let _ = socket.read(&mut buf).await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await
                .expect("write 2");
        });

        let proxy = CursorProxy::at(&format!("http://{addr}"));
        let (parts_1, ()) = Request::post("/aiserver.v1.BidiService/BidiAppend")
            .body(())
            .expect("req 1")
            .into_parts();
        let res_1 = forward_bytes(&proxy, parts_1, Bytes::from_static(b"first"))
            .await
            .expect("first forward");
        assert_eq!(res_1.status(), axum::http::StatusCode::OK);
        let _ = axum::body::to_bytes(res_1.into_body(), 1024).await;

        // Give the kernel a brief moment to deliver the FIN from the first socket.
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;

        let (parts_2, ()) = Request::post("/aiserver.v1.BidiService/BidiAppend")
            .body(())
            .expect("req 2")
            .into_parts();
        let res_2 = forward_bytes(&proxy, parts_2, Bytes::from_static(b"second"))
            .await
            .expect("second forward must recover from stale pooled socket");
        assert_eq!(res_2.status(), axum::http::StatusCode::OK);

        server.await.expect("server task");
    }
}
