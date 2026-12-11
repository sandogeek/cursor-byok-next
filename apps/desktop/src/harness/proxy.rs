//! The HTTP proxy Cursor is pointed at.
//!
//! It decrypts only `*.cursor.sh` (every other host stays an opaque tunnel),
//! and routes a request to the local backend only when one is configured and
//! the path is on the allowlist. Everything else is forwarded to Cursor
//! untouched, so an app with no backend yet still leaves Cursor fully working.

use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
};
#[cfg(feature = "cursor-capture")]
use std::{
    pin::Pin,
    sync::atomic::AtomicBool,
    task::{Context, Poll},
};

use chrono::Utc;
#[cfg(feature = "cursor-capture")]
use hudsucker::hyper::body::Body as HttpBody;
use hudsucker::{
    Body, HttpContext, HttpHandler, Proxy, RequestOrResponse,
    certificate_authority::RcgenAuthority,
    hyper::{Method, Request, Response, StatusCode, Uri, header::CONTENT_TYPE},
    rustls::crypto::aws_lc_rs,
};
use parking_lot::RwLock;
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};

use super::{Error, Result, ca::LoadedCa};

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

/// Request headers set by Cursor Glass's `agent-host-daemon` on outbound Cursor RPCs.
const GLASS_RENDERER_HEADER: &str = "x-cursor-glass-renderer";
const GLASS_DAEMON_VERSION_HEADER: &str = "x-cursor-agent-host-daemon-version";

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

/// Which requests go to the local backend, plus live observation of Glass daemon
/// traffic passing through the proxy. The relay reads this shared value for
/// every request, so a backend can arrive after the proxy has started.
#[derive(Clone, Default)]
pub struct Routing {
    backend: Arc<RwLock<Option<BackendTarget>>>,
    glass_last_seen_ms: Arc<AtomicI64>,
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
            .field("glass_last_seen_ms", &self.glass_last_seen_ms())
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
    fn backend(&self) -> Option<SocketAddr> {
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

    /// Records that a live Cursor Glass daemon request passed through the proxy.
    pub fn record_glass_traffic(&self) {
        let now = Utc::now().timestamp_millis().max(1);
        self.glass_last_seen_ms.store(now, Ordering::Relaxed);
    }

    /// Clears the recorded Glass traffic timestamp (e.g. when stopping takeover
    /// or relaunching Cursor).
    pub fn clear_glass_traffic(&self) {
        self.glass_last_seen_ms.store(0, Ordering::Relaxed);
    }

    /// Epoch milliseconds when Glass daemon traffic was last observed on this proxy.
    #[must_use]
    pub fn glass_last_seen_ms(&self) -> Option<i64> {
        let ts = self.glass_last_seen_ms.load(Ordering::Relaxed);
        (ts > 0).then_some(ts)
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
        if method != Method::CONNECT
            && is_cursor_host(&host)
            && is_glass_daemon_request(request.headers())
        {
            self.routing.record_glass_traffic();
        }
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
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "hudsucker's HttpHandler trait declares every hook async"
    )]
    async fn handle_request(
        &mut self,
        _ctx: &HttpContext,
        request: Request<Body>,
    ) -> RequestOrResponse {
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

fn is_glass_daemon_request(headers: &hudsucker::hyper::HeaderMap) -> bool {
    headers.contains_key(GLASS_RENDERER_HEADER) || headers.contains_key(GLASS_DAEMON_VERSION_HEADER)
}

/// The hosts Cursor talks to for AI, account and dashboard traffic.
pub fn is_cursor_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    matches!(host.as_str(), "api2.cursor.sh" | "api3.cursor.sh") || host.ends_with(".cursor.sh")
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

    #[test]
    fn relay_observes_glass_daemon_headers_only_for_cursor_hosts() {
        let routing = Routing::default();
        let mut relay = CursorRelay {
            routing: routing.clone(),
            #[cfg(feature = "cursor-capture")]
            capture: None,
            #[cfg(feature = "cursor-capture")]
            in_flight: None,
        };
        assert_eq!(routing.glass_last_seen_ms(), None);

        let foreign = Request::post("https://example.com/api")
            .header(GLASS_RENDERER_HEADER, "molten")
            .body(Body::empty())
            .unwrap();
        let _ = relay.relay_request(foreign);
        assert_eq!(routing.glass_last_seen_ms(), None);

        let plain_cursor = Request::post("https://api2.cursor.sh/auth/stripe_profile")
            .body(Body::empty())
            .unwrap();
        let _ = relay.relay_request(plain_cursor);
        assert_eq!(routing.glass_last_seen_ms(), None);

        let glass_cursor =
            Request::post("https://api2.cursor.sh/aiserver.v1.BidiService/BidiAppend")
                .header(GLASS_RENDERER_HEADER, "molten")
                .body(Body::empty())
                .unwrap();
        let _ = relay.relay_request(glass_cursor);
        assert!(routing.glass_last_seen_ms().is_some());

        routing.clear_glass_traffic();
        assert_eq!(routing.glass_last_seen_ms(), None);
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
