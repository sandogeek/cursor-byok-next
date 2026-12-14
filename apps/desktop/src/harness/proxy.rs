//! The HTTP proxy Cursor is pointed at.
//!
//! It decrypts only `*.cursor.sh` (every other host stays an opaque tunnel),
//! and routes a request to the local backend only when one is configured and
//! the path is on the allowlist. Everything else is forwarded to Cursor
//! untouched, so an app with no backend yet still leaves Cursor fully working.

use std::{collections::HashSet, net::SocketAddr, sync::Arc};
#[cfg(feature = "cursor-capture")]
use std::{
    pin::Pin,
    sync::atomic::{AtomicBool, Ordering},
    task::{Context, Poll},
};

#[cfg(feature = "cursor-capture")]
use chrono::Utc;
#[cfg(feature = "cursor-capture")]
use hudsucker::hyper::body::Body as HttpBody;
use hudsucker::{
    Body, HttpContext, HttpHandler, Proxy, RequestOrResponse,
    certificate_authority::RcgenAuthority,
    hyper::{
        Method, Request, Response, StatusCode, Uri,
        header::{CONTENT_TYPE, UPGRADE},
    },
    rustls::crypto::aws_lc_rs,
};
use parking_lot::RwLock;
use tokio::{io::AsyncWriteExt as _, net::TcpListener, sync::oneshot, task::JoinHandle};

use super::{
    Error, Result,
    ca::LoadedCa,
    upstream_proxy::{self, TrafficKind, UpstreamProxyConfig, UpstreamRoute},
};

/// The header the local backend reads to know where the request was going.
pub const UPSTREAM_URL_HEADER: &str = "x-server-upstream-url";
/// Internal response header set by `backend::proxy` when a locally routed
/// request was forwarded upstream, stripped by `CursorRelay` before returning.
#[cfg(feature = "cursor-capture")]
pub const ROUTE_HEADER: &str = "x-cursor-byok-route";

/// Capture sink and live toggle injected into the MITM proxy when the
/// `cursor-capture` feature is enabled.
#[cfg(feature = "cursor-capture")]
#[derive(Clone, Debug)]
pub struct ProxyCapture {
    pub recorder: cursor_capture::Recorder,
    pub enabled: Arc<AtomicBool>,
}

#[cfg(feature = "cursor-capture")]
#[derive(Clone)]
struct InFlightCapture {
    tee: cursor_capture::Tee,
    routed_to_backend: bool,
}

/// Leaf certificates hudsucker may keep cached per host. Cursor opens many
/// connections to a handful of `*.cursor.sh` hosts.
const RCGEN_CACHE_SIZE: u64 = 1_000;
/// How long a proxy task may take to finish after being asked to stop before
/// it is aborted.
const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// Where a freshly started proxy listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartedProxy {
    /// The `http://host:port` value Cursor's `http.proxy` setting needs.
    pub url: String,
    /// The port actually bound, which may differ from the requested one.
    pub port: u16,
}

/// The proxy's lifecycle. The address and the task live in one value, so a
/// stopped proxy cannot report a stale address, and a crashed task cannot look
/// alive.
#[derive(Default)]
pub struct ProxyRuntime {
    listener: Option<LiveProxy>,
}

struct LiveProxy {
    started: StartedProxy,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl ProxyRuntime {
    /// Whether the proxy task is still running.
    #[must_use]
    pub fn running(&self) -> bool {
        self.listener
            .as_ref()
            .is_some_and(|live| !live.task.is_finished())
    }

    /// The proxy's URL, present only while it is running.
    #[must_use]
    pub fn url(&self) -> Option<String> {
        self.live().map(|live| live.started.url.clone())
    }

    /// The port actually bound, present only while the proxy is running.
    #[must_use]
    pub fn port(&self) -> Option<u16> {
        self.live().map(|live| live.started.port)
    }

    fn live(&self) -> Option<&LiveProxy> {
        self.listener
            .as_ref()
            .filter(|live| !live.task.is_finished())
    }

    /// Starts the proxy on `requested_port`, falling back to a free port when
    /// it is taken. Starting an already running proxy returns its current
    /// address untouched.
    ///
    /// # Errors
    ///
    /// Fails when no loopback port can be bound or the proxy cannot be built
    /// with the given CA.
    pub async fn start(
        &mut self,
        routing: Routing,
        ca: LoadedCa,
        requested_port: u16,
        #[cfg(feature = "cursor-capture")] capture: Option<ProxyCapture>,
    ) -> Result<StartedProxy> {
        if let Some(live) = self.live() {
            return Ok(live.started.clone());
        }
        let listener = bind_listener(requested_port).await?;
        let address = listener.local_addr()?;
        let (stop, done) = oneshot::channel();
        let authority = RcgenAuthority::new(
            ca.into_issuer(),
            RCGEN_CACHE_SIZE,
            aws_lc_rs::default_provider(),
        );
        let proxy = Proxy::builder()
            .with_listener(listener)
            .with_ca(authority)
            .with_rustls_connector(aws_lc_rs::default_provider())
            .with_http_handler(CursorRelay {
                routing,
                #[cfg(feature = "cursor-capture")]
                capture,
                #[cfg(feature = "cursor-capture")]
                in_flight: None,
            })
            .with_graceful_shutdown(async move {
                let _ = done.await;
            })
            .build()
            .map_err(|error| Error::Proxy(format!("build the Cursor proxy: {error}")))?;
        let started = StartedProxy {
            url: format!("http://{address}"),
            port: address.port(),
        };
        let task = tokio::spawn(async move {
            if let Err(error) = proxy.start().await {
                tracing::error!(%error, "the Cursor proxy stopped unexpectedly");
            }
        });
        self.listener = Some(LiveProxy {
            started: started.clone(),
            stop,
            task,
        });
        Ok(started)
    }

    /// Stops the proxy and reclaims its task, even if open connections prevent
    /// a graceful shutdown. Dropping a live task would leak its listening port.
    pub async fn stop(&mut self) {
        let Some(LiveProxy {
            stop,
            mut task,
            started: _,
        }) = self.listener.take()
        else {
            return;
        };
        let _ = stop.send(());
        if tokio::time::timeout(SHUTDOWN_GRACE, &mut task)
            .await
            .is_err()
        {
            task.abort();
            let _ = task.await;
        }
    }
}

impl Drop for ProxyRuntime {
    fn drop(&mut self) {
        if let Some(live) = self.listener.take() {
            live.task.abort();
        }
    }
}

async fn bind_listener(requested_port: u16) -> Result<TcpListener> {
    let requested = SocketAddr::from(([127, 0, 0, 1], requested_port));
    match TcpListener::bind(requested).await {
        Ok(listener) => Ok(listener),
        Err(error) if requested_port != 0 => {
            tracing::warn!(%requested, %error, "the configured proxy port is unavailable; using a free one");
            Ok(TcpListener::bind("127.0.0.1:0").await?)
        }
        Err(error) => Err(error.into()),
    }
}

/// Request metadata used to decide whether a decrypted Cursor request belongs
/// to the local backend or upstream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestHead<'a> {
    pub host: &'a str,
    pub method: &'a Method,
    pub path: &'a str,
    pub content_type: Option<&'a str>,
}

/// Where the MITM proxy should send a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteDecision {
    /// Rewrite the request to the loopback local backend.
    Local(SocketAddr),
    /// Forward the decrypted Cursor request to Cursor's upstream host.
    Upstream,
    /// Leave non-Cursor hosts untouched (opaque tunnel / pass-through).
    Tunnel,
}

/// Which requests go to the local backend. The relay reads this shared value
/// for every request, so a backend can arrive after the proxy has started.
#[derive(Clone, Default)]
pub struct Routing {
    backend: Arc<RwLock<Option<BackendTarget>>>,
    upstream_proxy: Arc<RwLock<UpstreamProxyConfig>>,
}

#[derive(Clone, Copy)]
struct BackendTarget {
    addr: SocketAddr,
    provides: fn(&RequestHead<'_>) -> bool,
}

impl std::fmt::Debug for Routing {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Routing")
            .field("backend", &self.backend.read().map(|target| target.addr))
            .field("upstream_proxy", &*self.upstream_proxy.read())
            .finish()
    }
}

impl Routing {
    /// Points the relay at a freshly started local backend. Every request
    /// reads this value, so the backend may arrive after the proxy started.
    pub fn set_backend_addr(&self, addr: SocketAddr, provides: fn(&RequestHead<'_>) -> bool) {
        *self.backend.write() = Some(BackendTarget { addr, provides });
    }

    /// The backend the relay should use, or `None` when none is connected.
    pub(super) fn backend(&self) -> Option<SocketAddr> {
        self.backend
            .read()
            .as_ref()
            .filter(|target| target.addr.ip().is_loopback())
            .map(|target| target.addr)
    }

    /// Whether a local backend is connected.
    #[must_use]
    pub fn has_backend(&self) -> bool {
        self.backend().is_some()
    }

    /// Decides whether a request should be routed locally, forwarded to Cursor
    /// upstream, or left as a pass-through tunnel.
    #[must_use]
    pub fn decide(&self, head: &RequestHead<'_>) -> RouteDecision {
        if !is_cursor_host(head.host) {
            return RouteDecision::Tunnel;
        }
        if head.method == Method::CONNECT {
            return RouteDecision::Upstream;
        }
        self.backend
            .read()
            .as_ref()
            .filter(|target| target.addr.ip().is_loopback() && (target.provides)(head))
            .map_or(RouteDecision::Upstream, |target| {
                RouteDecision::Local(target.addr)
            })
    }

    /// Refreshes the upstream pass-through proxy configuration from process env
    /// and OS system proxy settings, excluding `self_port` on loopback so
    /// forwarding can never loop.
    pub(super) fn refresh_upstream_proxy(&self, self_port: Option<u16>) {
        let config = UpstreamProxyConfig::detect(self_port);
        *self.upstream_proxy.write() = config;
    }

    #[cfg(test)]
    fn set_upstream_proxy(&self, config: UpstreamProxyConfig) {
        *self.upstream_proxy.write() = config;
    }

    /// Resolves whether a non-Cursor request should go direct or chain through
    /// the user's configured upstream proxy.
    #[must_use]
    pub(super) fn upstream_route_for(
        &self,
        host: &str,
        port: u16,
        kind: TrafficKind,
    ) -> UpstreamRoute {
        self.upstream_proxy.read().route_for(host, port, kind)
    }
}

#[derive(Clone)]
struct CursorRelay {
    routing: Routing,
    #[cfg(feature = "cursor-capture")]
    capture: Option<ProxyCapture>,
    #[cfg(feature = "cursor-capture")]
    in_flight: Option<InFlightCapture>,
}

impl CursorRelay {
    fn relay_request(&mut self, mut request: Request<Body>) -> RequestOrResponse {
        let original = request.uri().clone();
        let host = original.host().unwrap_or_default().to_owned();
        let path = original.path().to_owned();
        let method = request.method().clone();
        let content_type = request
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let head = RequestHead {
            host: &host,
            method: &method,
            path: &path,
            content_type: content_type.as_deref(),
        };
        let backend = match self.routing.decide(&head) {
            RouteDecision::Local(addr) => Some(addr),
            RouteDecision::Upstream | RouteDecision::Tunnel => None,
        };

        #[cfg(feature = "cursor-capture")]
        {
            self.in_flight = None;
            if method != Method::CONNECT
                && is_cursor_host(&host)
                && let Some(capture) = &self.capture
                && capture.enabled.load(Ordering::Relaxed)
            {
                let initial_route = if backend.is_some() {
                    cursor_capture::ExchangeRoute::Local
                } else {
                    cursor_capture::ExchangeRoute::Upstream
                };
                let meta = cursor_capture::TrafficMeta {
                    method: method.to_string(),
                    url: original.to_string(),
                    host,
                    path,
                    request_headers: request.headers().clone(),
                    started_at: Utc::now(),
                    route: initial_route,
                };
                let (parts, body) = request.into_parts();
                let (tee, wrapped) = capture.recorder.tee_request(meta, body);
                request = Request::from_parts(parts, into_hudsucker_body(wrapped));
                self.in_flight = Some(InFlightCapture {
                    tee,
                    routed_to_backend: backend.is_some(),
                });
            }
        }

        if let Some(backend) = backend {
            let Ok(upstream) = original.to_string().parse() else {
                return bad_gateway("the original Cursor URL is not a valid header");
            };
            let path = original
                .path_and_query()
                .map_or("/", axum::http::uri::PathAndQuery::as_str);
            let Ok(uri) = format!("http://{backend}{path}").parse::<Uri>() else {
                return bad_gateway("could not build the local Cursor backend URL");
            };
            request.headers_mut().insert(UPSTREAM_URL_HEADER, upstream);
            *request.uri_mut() = uri;
        }
        request.into()
    }

    #[cfg(feature = "cursor-capture")]
    fn relay_response(&mut self, mut response: Response<Body>) -> Response<Body> {
        let forwarded_upstream = response
            .headers_mut()
            .remove(ROUTE_HEADER)
            .and_then(|value| value.to_str().ok().map(|text| text == "upstream"))
            .unwrap_or(false);
        let Some(in_flight) = self.in_flight.take() else {
            return response;
        };
        let route = if !in_flight.routed_to_backend || forwarded_upstream {
            cursor_capture::ExchangeRoute::Upstream
        } else {
            cursor_capture::ExchangeRoute::Local
        };
        let (parts, body) = response.into_parts();
        let wrapped =
            in_flight
                .tee
                .wrap_response(parts.status.as_u16(), &parts.headers, route, body);
        Response::from_parts(parts, into_hudsucker_body(wrapped))
    }

    #[cfg(feature = "cursor-capture")]
    fn relay_error(&mut self, error: &dyn std::fmt::Display) -> Response<Body> {
        if let Some(in_flight) = self.in_flight.take() {
            let route = if in_flight.routed_to_backend {
                cursor_capture::ExchangeRoute::Local
            } else {
                cursor_capture::ExchangeRoute::Upstream
            };
            in_flight.tee.fail(route, error);
        }
        tracing::error!(%error, "failed to forward Cursor request");
        Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(Body::empty())
            .expect("a static bad gateway response is valid")
    }
}

impl HttpHandler for CursorRelay {
    async fn handle_request(
        &mut self,
        _ctx: &HttpContext,
        mut request: Request<Body>,
    ) -> RequestOrResponse {
        let method = request.method().clone();
        if method == Method::CONNECT {
            let Some(authority) = request.uri().authority().cloned() else {
                return bad_request("CONNECT request is missing an authority");
            };
            let host = authority.host().to_owned();
            if !is_cursor_host(&host) {
                let port = authority.port_u16().unwrap_or(443);
                let route = self
                    .routing
                    .upstream_route_for(&host, port, TrafficKind::HttpsConnect);
                let mut tunnel = match upstream_proxy::dial_upstream_tunnel(&route, &host, port)
                    .await
                {
                    Ok(tunnel) => tunnel,
                    Err(error) => {
                        tracing::debug!(?error, host, port, "pass-through CONNECT tunnel failed");
                        return error.into_response().into();
                    }
                };
                tokio::spawn(async move {
                    match hudsucker::hyper::upgrade::on(&mut request).await {
                        Ok(upgraded) => {
                            let mut client = hudsucker::hyper_util::rt::TokioIo::new(upgraded);
                            if !tunnel.initial_read.is_empty()
                                && let Err(error) = client.write_all(&tunnel.initial_read).await
                            {
                                tracing::debug!(
                                    %error,
                                    host,
                                    port,
                                    "failed forwarding initial upstream CONNECT bytes"
                                );
                                return;
                            }
                            if let Err(error) =
                                tokio::io::copy_bidirectional(&mut client, &mut tunnel.stream).await
                            {
                                tracing::debug!(
                                    %error,
                                    host,
                                    port,
                                    "pass-through CONNECT tunnel closed with error"
                                );
                            }
                        }
                        Err(error) => {
                            tracing::debug!(
                                %error,
                                host,
                                port,
                                "CONNECT upgrade failed for pass-through tunnel"
                            );
                        }
                    }
                });
                return Response::new(Body::empty()).into();
            }
        } else if !request.headers().contains_key(UPGRADE)
            && let Some(host) = request.uri().host().map(str::to_owned)
            && !is_cursor_host(&host)
        {
            let port = request.uri().port_u16().unwrap_or(80);
            if let UpstreamRoute::Proxy(proxy) =
                self.routing
                    .upstream_route_for(&host, port, TrafficKind::PlainHttp)
            {
                return match upstream_proxy::forward_plain_http(&proxy, request).await {
                    Ok(response) => response.into(),
                    Err(error) => {
                        tracing::debug!(?error, host, port, "upstream plain HTTP forward failed");
                        error.into_response().into()
                    }
                };
            }
        }
        self.relay_request(request)
    }

    #[cfg(feature = "cursor-capture")]
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "hudsucker's HttpHandler trait declares every hook async"
    )]
    async fn handle_response(
        &mut self,
        _ctx: &HttpContext,
        response: Response<Body>,
    ) -> Response<Body> {
        self.relay_response(response)
    }

    #[cfg(feature = "cursor-capture")]
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "hudsucker's HttpHandler trait declares every hook async"
    )]
    async fn handle_error(
        &mut self,
        _ctx: &HttpContext,
        error: hudsucker::hyper_util::client::legacy::Error,
    ) -> Response<Body> {
        self.relay_error(&error)
    }

    /// Only Cursor's own hosts are decrypted; every other connection is
    /// tunneled byte for byte.
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "hudsucker's HttpHandler trait declares every hook async"
    )]
    async fn should_intercept_connect(
        &mut self,
        _ctx: &HttpContext,
        request: &Request<Body>,
    ) -> bool {
        request
            .uri()
            .authority()
            .is_some_and(|authority| is_cursor_host(authority.host()))
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "hudsucker's HttpHandler trait declares every hook async"
    )]
    async fn should_intercept_tls(
        &mut self,
        _ctx: &HttpContext,
        hello: hudsucker::rustls::server::ClientHello<'_>,
    ) -> bool {
        hello.server_name().is_some_and(is_cursor_host)
    }
}

#[cfg(feature = "cursor-capture")]
fn into_hudsucker_body(body: cursor_capture::CaptureBody<Body>) -> Body {
    let mut pinned: Pin<Box<cursor_capture::CaptureBody<Body>>> = Box::pin(body);
    Body::from_stream(futures_util::stream::poll_fn(
        move |cx: &mut Context<'_>| loop {
            match pinned.as_mut().poll_frame(cx) {
                Poll::Ready(Some(Ok(frame))) => {
                    if let Ok(data) = frame.into_data() {
                        return Poll::Ready(Some(Ok(data)));
                    }
                }
                Poll::Ready(Some(Err(err))) => return Poll::Ready(Some(Err(err))),
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Pending => return Poll::Pending,
            }
        },
    ))
}

fn bad_gateway(message: &'static str) -> RequestOrResponse {
    Response::builder()
        .status(StatusCode::BAD_GATEWAY)
        .body(Body::from(message))
        .expect("a static bad gateway response is valid")
        .into()
}

fn bad_request(message: &'static str) -> RequestOrResponse {
    Response::builder()
        .status(StatusCode::BAD_REQUEST)
        .body(Body::from(message))
        .expect("a static bad request response is valid")
        .into()
}

/// Loopback hosts that must always bypass the local MITM proxy so Cursor's
/// child processes, terminals, and local dev servers never loop through it.
pub(super) const REQUIRED_LOOPBACK_NO_PROXY: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

/// Portable POSIX (`sh` / `bash` / `zsh`) snippet without single quotes that
/// merges `$NO_PROXY` and `$no_proxy`, strips wildcard / `*.cursor.sh` entries,
/// deduplicates case-insensitively, appends loopback exclusions, and stores the
/// result in `_cbn_no_proxy`.
pub(super) const POSIX_NO_PROXY_SNIPPET: &str = r#"_cbn_no_proxy=""
_cbn_seen=","
_cbn_rest="$(printf "%s" "${NO_PROXY:-},${no_proxy:-},localhost,127.0.0.1,::1" | tr ";" ",")"
while [ -n "$_cbn_rest" ]; do
  case "$_cbn_rest" in
    *,*) _cbn_item="${_cbn_rest%%,*}"; _cbn_rest="${_cbn_rest#*,}" ;;
    *) _cbn_item="$_cbn_rest"; _cbn_rest="" ;;
  esac
  while :; do
    case "$_cbn_item" in
      " "*|"	"*) _cbn_item="${_cbn_item#?}" ;;
      *" "|*"	") _cbn_item="${_cbn_item%?}" ;;
      *) break ;;
    esac
  done
  [ -z "$_cbn_item" ] && continue
  [ "$_cbn_item" = "*" ] && continue
  _cbn_norm="$(printf "%s" "$_cbn_item" | tr A-Z a-z)"
  _cbn_host="${_cbn_norm#*://}"
  _cbn_host="${_cbn_host%%/*}"
  _cbn_host="${_cbn_host%%\?*}"
  _cbn_host="${_cbn_host%%#*}"
  case "$_cbn_host" in
    "["*"]"*) _cbn_host="${_cbn_host#\[}"; _cbn_host="${_cbn_host%%\]*}" ;;
    *:*:*) ;;
    *:[0-9]*)
      _cbn_port="${_cbn_host##*:}"
      case "$_cbn_port" in
        ""|*[!0-9]*) ;;
        *) _cbn_host="${_cbn_host%:*}" ;;
      esac
      ;;
  esac
  while [ "${_cbn_host#\*}" != "$_cbn_host" ]; do _cbn_host="${_cbn_host#\*}"; done
  while [ "${_cbn_host#.}" != "$_cbn_host" ]; do _cbn_host="${_cbn_host#.}"; done
  while [ "${_cbn_host%.}" != "$_cbn_host" ]; do _cbn_host="${_cbn_host%.}"; done
  case "$_cbn_host" in
    ""|sh|cursor.sh|*.cursor.sh) continue ;;
  esac
  case "$_cbn_seen" in
    *",$_cbn_norm,"*) continue ;;
  esac
  _cbn_seen="${_cbn_seen}${_cbn_norm},"
  _cbn_no_proxy="${_cbn_no_proxy:+$_cbn_no_proxy,}$_cbn_item"
done"#;

/// The hosts Cursor talks to for AI, account and dashboard traffic.
pub fn is_cursor_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    matches!(host.as_str(), "api2.cursor.sh" | "api3.cursor.sh") || host.ends_with(".cursor.sh")
}

/// Whether a `NO_PROXY` / `http.noProxy` token would bypass any `*.cursor.sh`
/// host (for example `*`, `cursor.sh`, `.cursor.sh`, `*.cursor.sh`,
/// `api2.cursor.sh`, or `.sh`).
#[must_use]
pub(super) fn no_proxy_entry_bypasses_cursor(entry: &str) -> bool {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed == "*" {
        return true;
    }
    let without_scheme = trimmed.split_once("://").map_or(trimmed, |(_, rest)| rest);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    let host_part = if authority.starts_with('[') {
        authority
            .split_once(']')
            .map_or(authority, |(bracketed, _)| &bracketed[1..])
    } else if authority.matches(':').count() == 1 {
        authority
            .rsplit_once(':')
            .filter(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
            .map_or(authority, |(host, _)| host)
    } else {
        authority
    };
    let normalized = host_part
        .trim_start_matches('*')
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if normalized.is_empty() {
        return false;
    }
    normalized == "sh" || normalized == "cursor.sh" || is_cursor_host(&normalized)
}

/// Keeps user `NO_PROXY` / `http.noProxy` entries that do not bypass
/// `*.cursor.sh`, deduplicates case-insensitively, and ensures required
/// loopback exclusions (`localhost`, `127.0.0.1`, `::1`) are present.
#[must_use]
pub(super) fn sanitize_no_proxy_entries<'a>(
    existing: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let mut entries = Vec::new();
    let mut seen = HashSet::new();

    for raw in existing {
        let entry = raw.trim();
        if entry.is_empty() || no_proxy_entry_bypasses_cursor(entry) {
            continue;
        }
        if seen.insert(entry.to_ascii_lowercase()) {
            entries.push(entry.to_owned());
        }
    }

    for loopback in REQUIRED_LOOPBACK_NO_PROXY {
        if seen.insert(loopback.to_owned()) {
            entries.push(loopback.to_owned());
        }
    }

    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::ca::CaManager;

    fn test_ca(dir: &std::path::Path) -> LoadedCa {
        let ca = CaManager::at(dir.join("ca"));
        ca.initialize().unwrap();
        ca.load().unwrap()
    }

    /// Binds `port` again, retrying while the kernel finishes releasing it.
    ///
    /// `stop` returns when the listener is gone from this process, but another
    /// test binding loopback ports concurrently can still win the race for it,
    /// and a just-released port can stay reserved for a moment.
    async fn bind_again(port: u16) -> TcpListener {
        for _ in 0..50 {
            match TcpListener::bind(("127.0.0.1", port)).await {
                Ok(listener) => return listener,
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(20)).await,
            }
        }
        panic!("port {port} was never released");
    }

    #[tokio::test]
    async fn starting_twice_returns_the_same_port_and_stopping_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut runtime = ProxyRuntime::default();

        let started = runtime
            .start(
                Routing::default(),
                test_ca(dir.path()),
                0,
                #[cfg(feature = "cursor-capture")]
                None,
            )
            .await
            .unwrap();
        assert!(started.port != 0);
        assert_eq!(runtime.url().as_deref(), Some(started.url.as_str()));
        assert_eq!(runtime.port(), Some(started.port));

        let again = runtime
            .start(
                Routing::default(),
                test_ca(dir.path()),
                0,
                #[cfg(feature = "cursor-capture")]
                None,
            )
            .await
            .unwrap();
        assert_eq!(again, started);

        runtime.stop().await;
        assert_eq!(runtime.url(), None);
        assert_eq!(runtime.port(), None);
        assert!(!runtime.running());
        let listener = bind_again(started.port).await;
        drop(listener);
    }

    #[tokio::test]
    async fn a_taken_port_falls_back_to_a_free_one() {
        let dir = tempfile::tempdir().unwrap();
        let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let taken = occupied.local_addr().unwrap().port();
        let mut runtime = ProxyRuntime::default();

        let started = runtime
            .start(
                Routing::default(),
                test_ca(dir.path()),
                taken,
                #[cfg(feature = "cursor-capture")]
                None,
            )
            .await
            .unwrap();

        assert_ne!(started.port, taken);
        runtime.stop().await;
    }

    #[tokio::test]
    async fn dropping_releases_the_listening_port() {
        let dir = tempfile::tempdir().unwrap();
        let mut runtime = ProxyRuntime::default();
        let started = runtime
            .start(
                Routing::default(),
                test_ca(dir.path()),
                0,
                #[cfg(feature = "cursor-capture")]
                None,
            )
            .await
            .unwrap();

        drop(runtime);
        tokio::task::yield_now().await;

        let listener = bind_again(started.port).await;
        drop(listener);
    }

    #[tokio::test]
    async fn non_cursor_connect_chains_through_upstream_http_proxy_and_reports_502_on_failure() {
        use tokio::io::AsyncReadExt as _;

        // Mock upstream HTTP proxy that accepts CONNECT to api.x.ai:443 and echoes one line.
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let upstream_task = tokio::spawn(async move {
            let (mut sock, _) = upstream_listener.accept().await.unwrap();
            let mut head = [0u8; 512];
            let n = sock.read(&mut head).await.unwrap();
            let text = String::from_utf8_lossy(&head[..n]);
            assert!(
                text.starts_with("CONNECT api.x.ai:443 HTTP/1.1\r\n"),
                "{text}"
            );
            sock.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            let mut body = [0u8; 4];
            sock.read_exact(&mut body).await.unwrap();
            assert_eq!(&body, b"ping");
            sock.write_all(b"pong").await.unwrap();
        });

        let dir = tempfile::tempdir().unwrap();
        let routing = Routing::default();
        routing.set_upstream_proxy(UpstreamProxyConfig::from_env_map(
            &std::collections::BTreeMap::from([(
                "HTTPS_PROXY".to_owned(),
                format!("http://127.0.0.1:{upstream_port}"),
            )]),
            None,
        ));
        let mut runtime = ProxyRuntime::default();
        let started = runtime
            .start(
                routing.clone(),
                test_ca(dir.path()),
                0,
                #[cfg(feature = "cursor-capture")]
                None,
            )
            .await
            .unwrap();

        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", started.port))
            .await
            .unwrap();
        client
            .write_all(b"CONNECT api.x.ai:443 HTTP/1.1\r\nHost: api.x.ai:443\r\n\r\n")
            .await
            .unwrap();
        let mut resp = [0u8; 128];
        let n = client.read(&mut resp).await.unwrap();
        let resp_text = String::from_utf8_lossy(&resp[..n]);
        assert!(resp_text.starts_with("HTTP/1.1 200"), "{resp_text}");
        client.write_all(b"ping").await.unwrap();
        let mut reply = [0u8; 4];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"pong");
        upstream_task.await.unwrap();

        // When upstream proxy refuses / is unreachable, client gets 502 instead of a silent 200.
        let dead_port = {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().port()
        };
        routing.set_upstream_proxy(UpstreamProxyConfig::from_env_map(
            &std::collections::BTreeMap::from([(
                "HTTPS_PROXY".to_owned(),
                format!("http://127.0.0.1:{dead_port}"),
            )]),
            None,
        ));
        let mut failing_client = tokio::net::TcpStream::connect(("127.0.0.1", started.port))
            .await
            .unwrap();
        failing_client
            .write_all(b"CONNECT api.x.ai:443 HTTP/1.1\r\nHost: api.x.ai:443\r\n\r\n")
            .await
            .unwrap();
        let n = failing_client.read(&mut resp).await.unwrap();
        let err_text = String::from_utf8_lossy(&resp[..n]);
        assert!(err_text.starts_with("HTTP/1.1 502"), "{err_text}");

        runtime.stop().await;
    }

    #[test]
    fn only_cursor_hosts_are_cursor_hosts() {
        for host in [
            "api2.cursor.sh",
            "api3.cursor.sh",
            "repo.cursor.sh",
            "API2.CURSOR.SH.",
        ] {
            assert!(is_cursor_host(host), "{host}");
        }
        for host in ["cursor.com", "notcursor.sh", "example.com", ""] {
            assert!(!is_cursor_host(host), "{host}");
        }
    }

    #[test]
    fn sanitizes_no_proxy_entries_preserving_user_rules_and_loopback() {
        for bypass in [
            "*",
            "cursor.sh",
            ".cursor.sh",
            "*.cursor.sh",
            "*.cursor.sh:443",
            "api2.cursor.sh",
            "API3.CURSOR.SH.",
            "https://api2.cursor.sh:443/v1",
            "sh",
            ".sh",
            "*.sh",
        ] {
            assert!(no_proxy_entry_bypasses_cursor(bypass), "{bypass}");
        }
        for safe in [
            "localhost",
            "127.0.0.1",
            "::1",
            "[::1]:8080",
            "localhost:3000",
            "10.0.0.0/8",
            ".corp.internal",
            "*.internal.example.com",
            "notcursor.sh",
            "cursor.com",
        ] {
            assert!(!no_proxy_entry_bypasses_cursor(safe), "{safe}");
        }

        let tokens = "*.corp.internal, *.cursor.sh, *, LOCALHOST, 10.0.0.0/8"
            .split([',', ';'])
            .chain("notcursor.sh; api2.cursor.sh; localhost; [::1]".split([',', ';']));
        assert_eq!(
            sanitize_no_proxy_entries(tokens).join(","),
            "*.corp.internal,LOCALHOST,10.0.0.0/8,notcursor.sh,[::1],127.0.0.1,::1"
        );
        assert_eq!(
            sanitize_no_proxy_entries(std::iter::empty()).join(","),
            "localhost,127.0.0.1,::1"
        );
    }

    #[cfg(unix)]
    #[test]
    fn posix_no_proxy_snippet_matches_rust_sanitizer_in_sh_and_zsh() {
        use std::process::Command;

        let script = format!("{POSIX_NO_PROXY_SNIPPET}\nprintf '%s' \"$_cbn_no_proxy\"\n");
        let mut shells: Vec<(&str, Vec<&str>)> = vec![("/bin/sh", vec!["-c", &script])];
        if std::path::Path::new("/bin/zsh").is_file() {
            shells.push(("/bin/zsh", vec!["-f", "-c", &script]));
        }

        for (shell, args) in shells {
            let output = Command::new(shell)
                .args(&args)
                .env(
                    "NO_PROXY",
                    "*.corp.internal, *.cursor.sh, *, LOCALHOST, 10.0.0.0/8",
                )
                .env(
                    "no_proxy",
                    "notcursor.sh; https://API2.CURSOR.SH:443/v1; localhost; [::1]",
                )
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{shell} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout),
                "*.corp.internal,LOCALHOST,10.0.0.0/8,notcursor.sh,[::1],127.0.0.1,::1",
                "shell={shell}"
            );
        }
    }

    fn test_local_paths(head: &RequestHead<'_>) -> bool {
        matches!(
            head.path,
            "/aiserver.v1.InferenceService/RunInferenceSSE"
                | "/aiserver.v1.BidiService/BidiAppend"
                | "/auth/stripe_profile"
        )
    }

    fn post_head<'a>(host: &'a str, path: &'a str) -> RequestHead<'a> {
        RequestHead {
            host,
            method: &Method::POST,
            path,
            content_type: Some("application/connect+proto"),
        }
    }

    #[test]
    fn a_backendless_takeover_routes_nothing() {
        let routing = Routing::default();
        assert_eq!(
            routing.decide(&post_head(
                "api2.cursor.sh",
                "/aiserver.v1.BidiService/BidiAppend"
            )),
            RouteDecision::Upstream
        );
    }

    /// The backend loop belongs to Cursor. Running it locally would need a
    /// `RunEngine`; without one, those turns must keep reaching the upstream.
    #[test]
    fn backend_loop_rpcs_stay_with_cursor_upstream() {
        let routing = Routing::default();
        routing.set_backend_addr(SocketAddr::from(([127, 0, 0, 1], 3000)), test_local_paths);
        for path in [
            "/agent.v1.AgentService/Run",
            "/agent.v1.AgentService/RunSSE",
            "/agent.v1.AgentService/RunPoll",
        ] {
            assert_eq!(
                routing.decide(&post_head("api2.cursor.sh", path)),
                RouteDecision::Upstream,
                "{path}"
            );
        }
    }

    /// The local loop only needs the client-owned inference read/write pair.
    #[test]
    fn the_local_loop_pair_is_routed_locally() {
        let routing = Routing::default();
        let backend = SocketAddr::from(([127, 0, 0, 1], 3000));
        routing.set_backend_addr(backend, test_local_paths);
        for path in [
            "/aiserver.v1.InferenceService/RunInferenceSSE",
            "/aiserver.v1.BidiService/BidiAppend",
        ] {
            assert_eq!(
                routing.decide(&post_head("api2.cursor.sh", path)),
                RouteDecision::Local(backend),
                "{path}"
            );
        }
    }

    #[test]
    fn a_configured_backend_routes_only_allowlisted_cursor_paths() {
        let routing = Routing::default();
        let backend = SocketAddr::from(([127, 0, 0, 1], 3000));
        routing.set_backend_addr(backend, test_local_paths);
        assert_eq!(
            routing.decide(&post_head(
                "api2.cursor.sh",
                "/aiserver.v1.BidiService/BidiAppend"
            )),
            RouteDecision::Local(backend)
        );
        assert_eq!(
            routing.decide(&post_head("api2.cursor.sh", "/auth/stripe_profile")),
            RouteDecision::Local(backend)
        );
        assert_eq!(
            routing.decide(&post_head(
                "api2.cursor.sh",
                "/aiserver.v1.AiService/SomeOtherMethod"
            )),
            RouteDecision::Upstream
        );
        assert_eq!(
            routing.decide(&post_head("example.com", "/auth/stripe_profile")),
            RouteDecision::Tunnel
        );
    }

    #[test]
    fn a_backend_arriving_after_start_updates_the_shared_route() {
        let routing = Routing::default();
        let relay = CursorRelay {
            routing: routing.clone(),
            #[cfg(feature = "cursor-capture")]
            capture: None,
            #[cfg(feature = "cursor-capture")]
            in_flight: None,
        };
        assert_eq!(
            relay
                .routing
                .decide(&post_head("api2.cursor.sh", "/auth/stripe_profile")),
            RouteDecision::Upstream
        );

        let backend = SocketAddr::from(([127, 0, 0, 1], 3000));
        routing.set_backend_addr(backend, test_local_paths);

        assert_eq!(
            relay
                .routing
                .decide(&post_head("api2.cursor.sh", "/auth/stripe_profile")),
            RouteDecision::Local(backend)
        );
    }

    #[test]
    fn a_non_loopback_backend_is_not_used() {
        let routing = Routing::default();
        routing.set_backend_addr(SocketAddr::from(([192, 0, 2, 1], 3000)), test_local_paths);
        assert_eq!(
            routing.decide(&post_head("api2.cursor.sh", "/auth/stripe_profile")),
            RouteDecision::Upstream
        );
    }

    #[cfg(feature = "cursor-capture")]
    #[tokio::test]
    async fn relay_captures_all_cursor_traffic_with_route_attribution() {
        async fn run_turn(
            routing: &Routing,
            capture: &ProxyCapture,
            url: &str,
            response_route: Option<&'static str>,
        ) -> (Uri, Option<hudsucker::hyper::header::HeaderValue>) {
            let mut relay = CursorRelay {
                routing: routing.clone(),
                capture: Some(capture.clone()),
                in_flight: None,
            };
            let req = Request::post(url).body(Body::from("req")).unwrap();
            let RequestOrResponse::Request(forwarded) = relay.relay_request(req) else {
                panic!("expected request");
            };
            let forwarded_uri = forwarded.uri().clone();
            let mut body = forwarded.into_body();
            while let Some(frame) =
                std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await
            {
                let _ = frame.unwrap();
            }
            let mut upstream_resp = Response::new(Body::from("resp"));
            if let Some(value) = response_route {
                upstream_resp.headers_mut().insert(
                    ROUTE_HEADER,
                    hudsucker::hyper::header::HeaderValue::from_static(value),
                );
            }
            let resp = relay.relay_response(upstream_resp);
            let leaked_header = resp.headers().get(ROUTE_HEADER).cloned();
            let mut resp_body = resp.into_body();
            while let Some(frame) =
                std::future::poll_fn(|cx| Pin::new(&mut resp_body).poll_frame(cx)).await
            {
                let _ = frame.unwrap();
            }
            (forwarded_uri, leaked_header)
        }

        let store = cursor_capture::ExchangeStore::memory(200);
        let recorder = cursor_capture::Recorder::new(store.clone());
        let enabled = Arc::new(AtomicBool::new(false));
        let capture = ProxyCapture {
            recorder: recorder.clone(),
            enabled: Arc::clone(&enabled),
        };
        let routing = Routing::default();
        routing.set_backend_addr(SocketAddr::from(([127, 0, 0, 1], 3000)), test_local_paths);

        let _ = run_turn(
            &routing,
            &capture,
            "https://api2.cursor.sh/aiserver.v1.BidiService/BidiAppend",
            None,
        )
        .await;
        recorder.flush();
        assert_eq!(store.summaries("").unwrap().len(), 0);

        enabled.store(true, Ordering::Relaxed);
        let (local_uri, _) = run_turn(
            &routing,
            &capture,
            "https://api2.cursor.sh/aiserver.v1.BidiService/BidiAppend",
            None,
        )
        .await;
        assert_eq!(local_uri.authority().unwrap().as_str(), "127.0.0.1:3000");

        let (_, leaked) = run_turn(
            &routing,
            &capture,
            "https://api2.cursor.sh/aiserver.v1.BidiService/BidiAppend",
            Some("upstream"),
        )
        .await;
        assert!(leaked.is_none());

        let (direct_uri, _) = run_turn(
            &routing,
            &capture,
            "https://api2.cursor.sh/agent.v1.AgentService/UploadConversationBlobs",
            None,
        )
        .await;
        assert_eq!(
            direct_uri.to_string(),
            "https://api2.cursor.sh/agent.v1.AgentService/UploadConversationBlobs"
        );

        recorder.flush();
        let summaries = store.summaries("").unwrap();
        assert_eq!(summaries.len(), 3, "{summaries:?}");
        assert_eq!(
            summaries[0].path,
            "/agent.v1.AgentService/UploadConversationBlobs"
        );
        assert_eq!(summaries[0].route, cursor_capture::ExchangeRoute::Upstream);
        assert_eq!(summaries[1].route, cursor_capture::ExchangeRoute::Upstream);
        assert_eq!(summaries[2].route, cursor_capture::ExchangeRoute::Local);
        assert_eq!(
            summaries[2].url,
            "https://api2.cursor.sh/aiserver.v1.BidiService/BidiAppend"
        );
    }
}
