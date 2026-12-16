//! Local HTTP backend Cursor talks to after takeover.

mod account;
mod analytics;
mod auto_review;
pub mod backup;
pub(crate) mod catalog;
mod commit_message;
mod compatibility;
mod context;
pub(crate) mod image_gen;
mod knowledge;
mod labeling;
mod proxy;
mod server_config;
pub(crate) mod web_tools;

pub use context::{ContextChoice, ContextPreset};

use std::{net::SocketAddr, sync::Arc};

/// Most a buffered Cursor RPC may carry. Cursor's own `BidiAppend` and
/// knowledge-base bodies are tens of kilobytes; anything near this is either a
/// bug or an attempt to exhaust memory before the local loop sees the frames.
pub(crate) const MAX_BUFFERED_BYTES: usize = 64 * 1024 * 1024;

use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    extract::Extension,
    http::{HeaderValue, Request, Response, header},
    routing::{get, post},
};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tower_http::decompression::RequestDecompressionLayer;

use crate::{
    Result,
    calls::CallStore,
    harness,
    loop_service::{InferenceRoute, InferenceService, KnowledgeService, decode_append},
    protocol::{
        self,
        proto::{agent::v1 as agent, aiserver::v1 as ai, inference::v1 as inference},
    },
    providers::ProviderStore,
};

pub struct Backend {
    addr: SocketAddr,
    /// Fires the graceful shutdown the axum server waits on.
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    /// The serving task. `None` once [`Backend::shutdown`] has awaited it.
    task: Option<JoinHandle<()>>,
}

/// How long [`Backend::shutdown`] waits for in-flight requests to finish.
const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

impl std::fmt::Debug for Backend {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Backend")
            .field("addr", &self.addr)
            .field("serving", &self.task.is_some())
            .finish_non_exhaustive()
    }
}

impl Backend {
    pub async fn start(
        providers: ProviderStore,
        calls: CallStore,
        #[cfg(feature = "cursor-capture")] exchange_store: Option<cursor_capture::ExchangeStore>,
    ) -> Result<Self> {
        Self::start_with(
            providers,
            calls,
            crate::storage::data_subdir("rules")?,
            catalog::shared_settings()?,
            #[cfg(feature = "cursor-capture")]
            exchange_store,
        )
        .await
    }

    async fn start_with(
        providers: ProviderStore,
        calls: CallStore,
        rules_dir: std::path::PathBuf,
        catalog: Arc<catalog::CatalogSettings>,
        #[cfg(feature = "cursor-capture")] exchange_store: Option<cursor_capture::ExchangeStore>,
    ) -> Result<Self> {
        let knowledge = KnowledgeService::with_root(rules_dir)?;
        let web_tools_settings = web_tools::shared_settings()?;
        let web_tools_runtime = web_tools::WebToolsRuntime::new()?;
        let image_gen_settings = image_gen::shared_settings()?;
        let inference = InferenceService::with_settings(
            providers.clone(),
            knowledge.clone(),
            calls.clone(),
            catalog.subscribe_auto_review(),
            catalog.subscribe_ask_question(),
            catalog.subscribe_subagent_mode(),
            harness::subscribe_grok_side_call_models(),
        );
        let proxy = proxy::CursorProxy::default();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let app = router(
            RouterServices {
                providers,
                calls,
                inference,
                proxy,
                knowledge,
                catalog,
                web_tools_settings,
                web_tools_runtime,
                image_gen_settings,
            },
            addr,
            #[cfg(feature = "cursor-capture")]
            exchange_store,
        );
        Ok(Self::serve(listener, addr, app))
    }

    fn serve(listener: TcpListener, addr: SocketAddr, app: Router) -> Self {
        let (shutdown, stopped) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let serving = axum::serve(listener, app).with_graceful_shutdown(async move {
                let _ = stopped.await;
            });
            if let Err(error) = serving.await {
                tracing::error!(%error, "local loop backend stopped unexpectedly");
            }
        });
        Self {
            addr,
            shutdown: Some(shutdown),
            task: Some(task),
        }
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Stops the server and waits until it released the port.
    ///
    /// Requests already running get [`SHUTDOWN_GRACE`] to finish; anything
    /// longer is cut off, because a stopped backend must not keep the port.
    pub async fn shutdown(mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        let Some(task) = self.task.take() else {
            return;
        };
        match tokio::time::timeout(SHUTDOWN_GRACE, task).await {
            Ok(Ok(())) => tracing::debug!(addr = %self.addr, "the local loop backend stopped"),
            Ok(Err(error)) => tracing::warn!(%error, "the local loop backend task failed"),
            Err(_) => tracing::warn!(
                addr = %self.addr,
                "the local loop backend did not stop within the grace period"
            ),
        }
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        // `Drop` cannot await, so it only signals and aborts. A backend dropped
        // without `shutdown` stops serving instead of lingering detached.
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(task) = self.task.take() {
            task.abort();
            tracing::debug!(addr = %self.addr, "aborted the local loop backend");
        }
    }
}

/// Paths served by [`inference_routes`], in route order.
pub(crate) const INFERENCE_PATHS: [&str; 2] = [
    "/aiserver.v1.InferenceService/RunInferenceSSE",
    "/aiserver.v1.BidiService/BidiAppend",
];

/// Paths served by [`account_routes`], in route order.
pub(crate) const ACCOUNT_PATHS: [&str; 9] = [
    "/aiserver.v1.AuthService/GetEmail",
    "/aiserver.v1.AuthService/GetUserMeta",
    "/aiserver.v1.DashboardService/GetMe",
    "/aiserver.v1.DashboardService/GetTeams",
    "/aiserver.v1.DashboardService/GetUserProfile",
    "/aiserver.v1.DashboardService/GetCurrentPeriodUsage",
    "/aiserver.v1.DashboardService/GetUsageLimitStatusAndActiveGrants",
    "/auth/full_stripe_profile",
    "/auth/stripe_profile",
];

/// Paths served by [`catalog_routes`], in route order.
pub(crate) const CATALOG_PATHS: [&str; 7] = [
    "/aiserver.v1.AiService/AvailableModels",
    "/agent.v1.AgentService/GetUsableModels",
    "/aiserver.v1.AiService/GetUsableModels",
    "/agent.v1.AgentService/GetDefaultModelForCli",
    "/aiserver.v1.AiService/GetDefaultModelForCli",
    "/aiserver.v1.AiService/GetDefaultModel",
    "/aiserver.v1.AiService/GetDefaultModelNudgeData",
];

/// Paths served by [`knowledge_routes`], in route order.
pub(crate) const KNOWLEDGE_PATHS: [&str; 4] = [
    "/aiserver.v1.AiService/KnowledgeBaseAdd",
    "/aiserver.v1.AiService/KnowledgeBaseList",
    "/aiserver.v1.AiService/KnowledgeBaseUpdate",
    "/aiserver.v1.AiService/KnowledgeBaseRemove",
];

/// Paths served by [`misc_routes`], in route order.
pub(crate) const MISC_PATHS: [&str; 8] = [
    "/aiserver.v1.AiService/AvailableDocs",
    "/aiserver.v1.DashboardService/GetEffectiveUserPlugins",
    "/aiserver.v1.DashboardService/GetUserPrivacyMode",
    "/agent.v1.AgentService/UpdateConversationMetadata",
    "/aiserver.v1.AiService/GetServerConfig",
    "/aiserver.v1.ServerConfigService/GetServerConfig",
    "/aiserver.v1.NetworkService/IsConnected",
    analytics::BOOTSTRAP_STATSIG_PATH,
];

/// Every Cursor RPC this backend answers. The MITM layer rewrites exactly these
/// paths to the local port; a route added below without an entry here would
/// still reach Cursor's own host.
///
/// Each path lives in the group constant next to the handler that serves it, so
/// the route table and this list cannot drift apart.
pub(crate) fn provided_paths() -> impl Iterator<Item = &'static str> {
    const GROUPS: [&[&str]; 10] = [
        &INFERENCE_PATHS,
        &labeling::LABELING_PATHS,
        &ACCOUNT_PATHS,
        &CATALOG_PATHS,
        &KNOWLEDGE_PATHS,
        &auto_review::AUTO_REVIEW_PATHS,
        &commit_message::COMMIT_MESSAGE_PATHS,
        &web_tools::WEB_TOOLS_PATHS,
        &image_gen::IMAGE_GEN_PATHS,
        &MISC_PATHS,
    ];
    GROUPS.into_iter().flatten().copied()
}

/// Whether this backend owns the request, which is what the MITM layer checks
/// before rewriting a Cursor request to the local port.
pub(crate) fn provides(head: &crate::harness::RequestHead<'_>) -> bool {
    provided_paths().any(|owned| owned == head.path)
}

struct RouterServices {
    providers: ProviderStore,
    calls: CallStore,
    inference: InferenceService,
    proxy: proxy::CursorProxy,
    knowledge: KnowledgeService,
    catalog: Arc<catalog::CatalogSettings>,
    web_tools_settings: Arc<web_tools::WebToolsSettings>,
    web_tools_runtime: web_tools::WebToolsRuntime,
    image_gen_settings: Arc<image_gen::ImageGenSettings>,
}

fn router(
    services: RouterServices,
    listen_addr: SocketAddr,
    #[cfg(feature = "cursor-capture")] exchange_store: Option<cursor_capture::ExchangeStore>,
) -> Router {
    let RouterServices {
        providers,
        calls,
        inference,
        proxy,
        knowledge,
        catalog,
        web_tools_settings,
        web_tools_runtime,
        image_gen_settings,
    } = services;
    let router = inference_routes(Router::new())
        .merge(labeling_routes())
        .merge(account_routes())
        .merge(catalog_routes())
        .merge(knowledge_routes())
        .merge(auto_review_routes())
        .merge(commit_message_routes())
        .merge(web_tools_routes())
        .merge(image_gen_routes())
        .merge(misc_routes())
        // A browser reaches the account endpoints with a CORS preflight first.
        // That `OPTIONS` has no local handler; answering it locally would drop
        // every `access-control-*` header, so Chromium would fail the whole
        // request before Cursor ever reads a membership profile.
        .method_not_allowed_fallback(forward_method_not_allowed);
    #[cfg(feature = "cursor-capture")]
    let router = {
        let store = exchange_store.unwrap_or_else(|| cursor_capture::ExchangeStore::memory(200));
        router.merge(cursor_capture::debug_router_with(
            store,
            listen_addr.to_string(),
            cursor_capture::DEFAULT_UPSTREAM_URL,
        ))
    };
    #[cfg(not(feature = "cursor-capture"))]
    let _ = listen_addr;
    router
        .layer(axum::extract::DefaultBodyLimit::disable())
        .layer(RequestDecompressionLayer::new())
        .layer(Extension(proxy))
        .layer(Extension(account::FreeAccountCache::default()))
        .layer(Extension(knowledge))
        .layer(Extension(inference))
        .layer(Extension(providers))
        .layer(Extension(calls))
        .layer(Extension(catalog))
        .layer(Extension(web_tools_settings))
        .layer(Extension(web_tools_runtime))
        .layer(Extension(image_gen_settings))
}

/// A request whose path is local but whose method has no handler goes upstream
/// unchanged. The one that matters is the browser's CORS preflight: answering
/// `OPTIONS` locally without `access-control-*` headers makes Chromium fail the
/// whole request, so Cursor never reads an account or membership response.
async fn forward_method_not_allowed(
    Extension(proxy): Extension<proxy::CursorProxy>,
    request: Request<Body>,
) -> Result<Response<Body>> {
    proxy::forward_request(&proxy, request).await
}

fn inference_routes(router: Router) -> Router {
    router
        .route(INFERENCE_PATHS[0], post(run_inference_sse))
        .route(INFERENCE_PATHS[1], post(bidi_append))
}

fn labeling_routes() -> Router {
    Router::new()
        .route(
            labeling::LABELING_PATHS[0],
            post(labeling::record_followup_classification),
        )
        .route(
            labeling::LABELING_PATHS[1],
            post(labeling::record_post_turn_labeling),
        )
}

fn account_routes() -> Router {
    Router::new()
        .route(ACCOUNT_PATHS[0], post(account::get_email))
        .route(ACCOUNT_PATHS[1], post(account::get_user_meta))
        .route(ACCOUNT_PATHS[2], post(account::get_me))
        .route(ACCOUNT_PATHS[3], post(account::get_teams))
        .route(ACCOUNT_PATHS[4], post(account::get_user_profile))
        .route(ACCOUNT_PATHS[5], post(account::current_period_usage))
        .route(ACCOUNT_PATHS[6], post(account::usage_limit_status))
        .route(ACCOUNT_PATHS[7], get(account::stripe_profile))
        .route(ACCOUNT_PATHS[8], get(account::stripe_profile))
}

fn catalog_routes() -> Router {
    Router::new()
        .route(CATALOG_PATHS[0], post(catalog::available_models))
        .route(CATALOG_PATHS[1], post(catalog::usable_models))
        .route(CATALOG_PATHS[2], post(catalog::usable_models))
        .route(CATALOG_PATHS[3], post(catalog::default_model_for_cli))
        .route(CATALOG_PATHS[4], post(catalog::default_model_for_cli))
        .route(CATALOG_PATHS[5], post(catalog::default_model))
        .route(CATALOG_PATHS[6], post(catalog::default_model_nudge))
}

fn knowledge_routes() -> Router {
    Router::new()
        .route(KNOWLEDGE_PATHS[0], post(knowledge::add))
        .route(KNOWLEDGE_PATHS[1], post(knowledge::list))
        .route(KNOWLEDGE_PATHS[2], post(knowledge::update))
        .route(KNOWLEDGE_PATHS[3], post(knowledge::remove))
}

fn auto_review_routes() -> Router {
    Router::new().route(
        auto_review::AUTO_REVIEW_PATHS[0],
        post(auto_review::classify),
    )
}

fn commit_message_routes() -> Router {
    Router::new().route(
        commit_message::COMMIT_MESSAGE_PATHS[0],
        post(commit_message::generate),
    )
}

fn web_tools_routes() -> Router {
    Router::new()
        .route(
            web_tools::WEB_TOOLS_PATHS[0],
            post(web_tools::run_web_search),
        )
        .route(
            web_tools::WEB_TOOLS_PATHS[1],
            post(web_tools::run_web_fetch),
        )
}

fn image_gen_routes() -> Router {
    Router::new().route(
        image_gen::IMAGE_GEN_PATHS[0],
        post(image_gen::run_generate_image),
    )
}

fn misc_routes() -> Router {
    Router::new()
        .route(MISC_PATHS[0], post(compatibility::empty_metadata))
        .route(MISC_PATHS[1], post(compatibility::empty_metadata))
        .route(MISC_PATHS[2], post(compatibility::empty_metadata))
        .route(
            MISC_PATHS[3],
            post(compatibility::update_conversation_metadata),
        )
        .route(MISC_PATHS[4], post(server_config::get))
        .route(MISC_PATHS[5], post(server_config::get))
        .route(MISC_PATHS[6], post(is_connected))
        .route(MISC_PATHS[7], post(analytics::bootstrap_statsig))
}

async fn is_connected() -> Result<Response<Body>> {
    Ok(proto_bytes_response(protocol::encode_message(
        &ai::IsConnectedResponse {},
    )?))
}

async fn run_inference_sse(
    Extension(inference_service): Extension<InferenceService>,
    Extension(proxy): Extension<proxy::CursorProxy>,
    request: Request<Body>,
) -> Result<Response<Body>> {
    let (parts, body) = buffered(request).await?;
    let request: agent::BidiRequestId = protocol::decode_unary(&body)?;
    let request_id = request.request_id;
    match inference_service.wait_route(&request_id).await? {
        InferenceRoute::Upstream => proxy::forward_bytes(&proxy, parts, body).await,
        InferenceRoute::Local(run) => {
            let (mut receiver, subscription) = inference_service.subscribe(request_id, run);
            let stream = async_stream::stream! {
                let _subscription = subscription;
                while let Some(frame) = receiver.recv().await {
                    let complete = protocol::chunk_ends_stream(&frame);
                    yield Ok::<Bytes, std::convert::Infallible>(frame);
                    if complete {
                        return;
                    }
                }
            };
            let mut response = Response::new(Body::from_stream(stream));
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/event-stream"),
            );
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            response
                .headers_mut()
                .insert("connect-protocol-version", HeaderValue::from_static("1"));
            Ok(response)
        }
    }
}

async fn bidi_append(
    Extension(proxy): Extension<proxy::CursorProxy>,
    Extension(inference_service): Extension<InferenceService>,
    request: Request<Body>,
) -> Result<Response<Body>> {
    let (parts, body) = buffered(request).await?;
    let mut request: ai::BidiAppendRequest = protocol::decode_unary(&body)?;
    // Owned, so the payload can be moved out of the request below without a
    // copy and without holding a borrow of `request`.
    let request_id = request
        .request_id
        .take()
        .map(|id| id.request_id)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| crate::Error::Protocol("BidiAppend request_id is required".into()))?;
    let payload = if request.data_binary.is_empty() {
        hex::decode(&request.data)
            .map_err(|error| crate::Error::Protocol(format!("invalid BidiAppend hex: {error}")))?
    } else {
        std::mem::take(&mut request.data_binary)
    };
    let candidate = decode_append(&payload).ok();
    let start = candidate.as_ref().filter(|message| {
        matches!(
            message.message.as_ref(),
            Some(inference::run_inference_client_message::Message::RunRequest(run))
                if !run.conversation_id.is_empty()
                    && run.requested_model.as_ref().is_some_and(|model| !model.model_id.is_empty())
        )
    });
    let route = match start {
        Some(start) => Some(inference_service.begin(&request_id, start).await?),
        None => inference_service.followup_route(&request_id).await?,
    };
    if let Some(route) = route {
        let message = candidate
            .ok_or_else(|| crate::Error::Protocol("invalid RunInference client message".into()))?;
        match route {
            InferenceRoute::Local(run) => {
                run.append(request.append_seqno, message).await?;
                let mut response = Response::new(Body::empty());
                response.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/proto"),
                );
                return Ok(response);
            }
            InferenceRoute::Upstream => {
                let finished = matches!(
                    message.message,
                    Some(inference::run_inference_client_message::Message::FinishRun(
                        _
                    ))
                );
                let response = proxy::forward_bytes(&proxy, parts, body).await;
                if finished {
                    inference_service.finish(&request_id);
                }
                return response;
            }
        }
    }
    proxy::forward_bytes(&proxy, parts, body).await
}

pub(crate) async fn buffered(
    request: Request<Body>,
) -> Result<(axum::http::request::Parts, Bytes)> {
    let (parts, body) = request.into_parts();
    Ok((parts, read_body(body).await?))
}

/// Reads a whole request body, refusing anything past [`MAX_BUFFERED_BYTES`].
pub(crate) async fn read_body(body: Body) -> Result<Bytes> {
    to_bytes(body, MAX_BUFFERED_BYTES)
        .await
        .map_err(|error| crate::Error::Protocol(format!("cannot read request body: {error}")))
}

/// Wire encoding a Connect unary request expects in its response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConnectFormat {
    Proto,
    Json,
}

impl ConnectFormat {
    pub(crate) fn from_headers(headers: &axum::http::HeaderMap) -> Self {
        let is_json = headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|content_type| {
                content_type.split(';').next().is_some_and(|media_type| {
                    media_type.trim().eq_ignore_ascii_case("application/json")
                })
            });
        if is_json { Self::Json } else { Self::Proto }
    }
}

/// Encodes `message` as an `application/proto` response.
pub(crate) fn proto_response(message: &impl prost::Message) -> Response<Body> {
    proto_bytes_response(message.encode_to_vec())
}

/// Wraps an already-encoded protobuf body as an `application/proto` response.
pub(crate) fn proto_bytes_response(body: impl Into<Bytes>) -> Response<Body> {
    typed_bytes_response(body, "application/proto")
}

/// Encodes `value` as an `application/json` response.
pub(crate) fn json_response(value: &impl serde::Serialize) -> Result<Response<Body>> {
    Ok(json_bytes_response(serde_json::to_vec(value)?))
}

/// Wraps an already-encoded JSON body as an `application/json` response.
pub(crate) fn json_bytes_response(body: impl Into<Bytes>) -> Response<Body> {
    typed_bytes_response(body, "application/json")
}

fn typed_bytes_response(body: impl Into<Bytes>, content_type: &'static str) -> Response<Body> {
    let body = body.into();
    let length = body.len();
    let mut response = Response::new(Body::from(body));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
        .headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    response
}

/// Resolves a local-vs-forward decision for an account RPC. `local` runs only
/// when the request carries this app's own Cursor token; the body is drained so
/// the client sees a complete request/response pair either way.
pub(crate) async fn local_or_forward(
    proxy: &proxy::CursorProxy,
    request: Request<Body>,
    local: impl FnOnce() -> Response<Body>,
) -> Result<Response<Body>> {
    respond_or_forward(proxy, request, |headers| {
        harness::request_uses_local_cursor_token(headers).then(local)
    })
    .await
}

/// Resolves a local-vs-forward decision using `local(headers)`. When a local
/// response is returned, the request body is drained and any `Origin` header is
/// mirrored for browser `fetch` callers.
pub(crate) async fn respond_or_forward(
    proxy: &proxy::CursorProxy,
    request: Request<Body>,
    local: impl FnOnce(&axum::http::HeaderMap) -> Option<Response<Body>>,
) -> Result<Response<Body>> {
    if let Some(response) = local(request.headers()) {
        let origin = request.headers().get(header::ORIGIN).cloned();
        read_body(request.into_body()).await?;
        return Ok(account::with_cors_headers(response, origin));
    }
    proxy::forward_request(proxy, request).await
}

#[cfg(test)]
pub(crate) fn router_for_test(knowledge: KnowledgeService, proxy: proxy::CursorProxy) -> Router {
    // The store owns the file for the test's lifetime, so the directory has to
    // outlive this function.
    let directory = tempfile::tempdir().expect("temporary call store").keep();
    let providers =
        ProviderStore::at(directory.join("providers.json")).expect("temporary provider store");
    let calls = CallStore::at(directory.join("calls.db"));
    let catalog = catalog::CatalogSettings::at(directory.join("catalog.json"));
    let web_tools_settings = web_tools::WebToolsSettings::at(directory.join("web-tools.json"));
    let web_tools_runtime = web_tools::WebToolsRuntime::new().expect("temporary web tools runtime");
    let image_gen_settings = image_gen::ImageGenSettings::at(directory.join("image-gen.json"));
    let (_, grok_side_call_models) =
        tokio::sync::watch::channel(harness::GrokSideCallModels::default());
    let inference = InferenceService::with_settings(
        providers.clone(),
        knowledge.clone(),
        calls.clone(),
        catalog.subscribe_auto_review(),
        catalog.subscribe_ask_question(),
        catalog.subscribe_subagent_mode(),
        grok_side_call_models,
    );
    router(
        RouterServices {
            providers,
            calls,
            inference,
            proxy,
            knowledge,
            catalog: Arc::new(catalog),
            web_tools_settings: Arc::new(web_tools_settings),
            web_tools_runtime,
            image_gen_settings: Arc::new(image_gen_settings),
        },
        "127.0.0.1:0".parse().expect("loopback test address"),
        #[cfg(feature = "cursor-capture")]
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::proto::{agent::v1 as agent, aiserver::v1 as ai, inference::v1 as pb};
    use axum::{
        body::Body,
        http::{HeaderValue, Request, StatusCode, header},
        response::Response,
    };
    use futures_util::StreamExt;
    use prost::Message;
    use tower::ServiceExt;

    fn custom_model_id() -> String {
        "custom:missing/model".into()
    }

    #[test]
    fn every_provided_path_has_a_route_and_no_path_is_listed_twice() {
        let owned: Vec<&str> = provided_paths().collect();
        assert_eq!(
            owned.len(),
            2 + 2 + 9 + 7 + 4 + 1 + 1 + 2 + 1 + 8,
            "route count changed"
        );
        for (index, path) in owned.iter().enumerate() {
            assert!(
                path.starts_with('/') && !path.contains("//"),
                "{path} is not a request path"
            );
            assert!(
                !owned[..index].contains(path),
                "{path} is listed twice; `route` would panic on a duplicate"
            );
        }
    }

    /// A stand-in for Cursor's upstream host. Every forwarded request gets a
    /// CORS reply, so tests that exercise the method fallback stay offline.
    async fn upstream_stub() -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().fallback(|| async {
            let mut response = Response::new(Body::empty());
            response.headers_mut().insert(
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("vscode-file://vscode-app"),
            );
            response.headers_mut().insert(
                header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
                HeaderValue::from_static("true"),
            );
            response
        });
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), task)
    }

    #[tokio::test]
    async fn every_provided_path_is_actually_served_locally() {
        let root = tempfile::tempdir().unwrap();
        let knowledge = KnowledgeService::with_root(root.path().join("rules")).unwrap();
        let (upstream, server) = upstream_stub().await;
        let router = router_for_test(knowledge, proxy::CursorProxy::at(&upstream));
        for path in provided_paths() {
            // `DELETE` has no local handler: a registered path forwards it to the
            // stub, an unregistered one is still a 404.
            let response = router
                .clone()
                .oneshot(Request::delete(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::OK,
                "{path} is advertised to the MITM layer but has no local route"
            );
        }
        let response = router
            .oneshot(
                Request::delete("/not-a-local-path")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        server.abort();
    }

    /// Chromium sends `OPTIONS` before a `fetch` that carries `Authorization`.
    /// A local 405 without CORS headers makes it drop the whole request; the
    /// preflight has to reach the upstream exactly like Cursor's own traffic.
    #[tokio::test]
    async fn a_cors_preflight_is_forwarded_to_the_upstream() {
        let root = tempfile::tempdir().unwrap();
        let knowledge = KnowledgeService::with_root(root.path().join("rules")).unwrap();
        let (upstream, server) = upstream_stub().await;
        let router = router_for_test(knowledge, proxy::CursorProxy::at(&upstream));
        let response = router
            .oneshot(
                Request::builder()
                    .method(axum::http::Method::OPTIONS)
                    .uri("/auth/full_stripe_profile")
                    .header(header::ORIGIN, "vscode-file://vscode-app")
                    .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
                    .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "authorization")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|value| value.to_str().ok()),
            Some("vscode-file://vscode-app")
        );
        server.abort();
    }

    async fn append(
        router: &Router,
        request_id: &str,
        seqno: i64,
        message: pb::RunInferenceClientMessage,
    ) {
        let payload = message.encode_to_vec();
        let body = protocol::encode_message(&ai::BidiAppendRequest {
            data: String::new(),
            request_id: Some(ai::BidiRequestId {
                request_id: request_id.into(),
            }),
            append_seqno: seqno,
            data_binary: payload,
        })
        .unwrap();
        let response = router
            .clone()
            .oneshot(
                Request::post("/aiserver.v1.BidiService/BidiAppend")
                    .header(header::CONTENT_TYPE, "application/proto")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn custom_model_starts_a_local_inference_run() {
        let root = tempfile::tempdir().unwrap();
        let knowledge = KnowledgeService::with_root(root.path().join("rules")).unwrap();
        std::fs::write(
            root.path().join("rules").join("local-always.md"),
            "使用中文输出结果",
        )
        .unwrap();
        let router = router_for_test(knowledge, proxy::CursorProxy::default());
        append(
            &router,
            "inference-test",
            0,
            pb::RunInferenceClientMessage {
                message: Some(pb::run_inference_client_message::Message::RunRequest(
                    pb::RunInferenceRunRequest {
                        conversation_id: "conversation-test".into(),
                        requested_model: Some(pb::InferenceRequestedModel {
                            model_id: custom_model_id(),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                )),
            },
        )
        .await;
        let response = router
            .clone()
            .oneshot(
                Request::post("/aiserver.v1.InferenceService/RunInferenceSSE")
                    .header(header::CONTENT_TYPE, "application/proto")
                    .body(Body::from(
                        protocol::encode_message(&agent::BidiRequestId {
                            request_id: "inference-test".into(),
                        })
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let mut stream = response.into_body().into_data_stream();
        let frame = tokio::time::timeout(std::time::Duration::from_secs(3), stream.next())
            .await
            .expect("run ready must arrive")
            .expect("stream started")
            .unwrap();
        let ready: pb::RunInferenceServerMessage = protocol::decode_unary(&frame).unwrap();
        let Some(pb::run_inference_server_message::Message::RunReady(ready)) = ready.message else {
            panic!("expected RunReady");
        };
        assert_eq!(ready.non_file_rules.len(), 1);
        assert_eq!(ready.non_file_rules[0].full_path, "local-always");
        assert_eq!(ready.non_file_rules[0].content, "使用中文输出结果");
        assert_eq!(
            ready.non_file_rules[0].source,
            i32::from(agent::CursorRuleSource::User)
        );
    }

    #[tokio::test]
    async fn out_of_order_bidi_append_completes_local_inference_run() {
        let root = tempfile::tempdir().unwrap();
        let knowledge = KnowledgeService::with_root(root.path().join("rules")).unwrap();
        let router = router_for_test(knowledge, proxy::CursorProxy::default());
        append(
            &router,
            "ooo-run",
            0,
            pb::RunInferenceClientMessage {
                message: Some(pb::run_inference_client_message::Message::RunRequest(
                    pb::RunInferenceRunRequest {
                        conversation_id: "conversation-ooo".into(),
                        requested_model: Some(pb::InferenceRequestedModel {
                            model_id: custom_model_id(),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                )),
            },
        )
        .await;
        let response = router
            .clone()
            .oneshot(
                Request::post("/aiserver.v1.InferenceService/RunInferenceSSE")
                    .header(header::CONTENT_TYPE, "application/proto")
                    .body(Body::from(
                        protocol::encode_message(&agent::BidiRequestId {
                            request_id: "ooo-run".into(),
                        })
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let mut stream = response.into_body().into_data_stream();
        let first = tokio::time::timeout(std::time::Duration::from_secs(3), stream.next())
            .await
            .expect("run ready must arrive")
            .expect("stream started")
            .unwrap();
        let ready: pb::RunInferenceServerMessage = protocol::decode_unary(&first).unwrap();
        assert!(
            matches!(
                ready.message,
                Some(pb::run_inference_server_message::Message::RunReady(_))
            ),
            "expected RunReady first"
        );

        // Send seqno 2 (`FinishRun`) before seqno 1 (`ClientHeartbeat`), as happens
        // under Cursor's concurrent `AppendWindow(32)`.
        append(
            &router,
            "ooo-run",
            2,
            pb::RunInferenceClientMessage {
                message: Some(pb::run_inference_client_message::Message::FinishRun(
                    pb::RunInferenceFinishRun {
                        aborted: false,
                        ..Default::default()
                    },
                )),
            },
        )
        .await;
        // Stream must still stay open while waiting for seqno 1.
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), stream.next())
                .await
                .is_err(),
            "FinishRun at seqno 2 must wait for missing seqno 1"
        );

        append(
            &router,
            "ooo-run",
            1,
            pb::RunInferenceClientMessage {
                message: Some(pb::run_inference_client_message::Message::ClientHeartbeat(
                    pb::RunInferenceClientHeartbeat::default(),
                )),
            },
        )
        .await;
        let end_frame = tokio::time::timeout(std::time::Duration::from_secs(3), stream.next())
            .await
            .expect("end-of-stream must arrive once seqno 1 fills the gap")
            .expect("end-of-stream frame")
            .unwrap();
        assert!(
            protocol::chunk_ends_stream(&end_frame),
            "expected Connect end-of-stream frame"
        );
    }

    #[tokio::test]
    async fn shutdown_releases_the_port_and_drop_stops_serving() {
        let root = tempfile::tempdir().unwrap();
        let knowledge = KnowledgeService::with_root(root.path().join("rules")).unwrap();
        let app = router_for_test(knowledge.clone(), proxy::CursorProxy::default());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let backend = Backend::serve(listener, addr, app);
        assert_eq!(backend.addr(), addr);

        backend.shutdown().await;

        // The port must be bindable again: a stopped backend cannot keep it.
        let rebound = TcpListener::bind(addr)
            .await
            .expect("the port was released");
        drop(rebound);

        let app = router_for_test(knowledge, proxy::CursorProxy::default());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let backend = Backend::serve(listener, addr, app);
        drop(backend);

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let rebound = TcpListener::bind(addr)
            .await
            .expect("Drop stopped the server");
        drop(rebound);
    }

    #[cfg(feature = "cursor-capture")]
    #[tokio::test]
    async fn start_without_a_store_uses_memory_and_serves_the_debug_ui() {
        let root = tempfile::tempdir().unwrap();
        let providers = ProviderStore::at(root.path().join("providers.json")).unwrap();
        let calls = CallStore::at(root.path().join("calls.db"));
        let catalog = Arc::new(catalog::CatalogSettings::at(
            root.path().join("catalog.json"),
        ));
        let backend =
            Backend::start_with(providers, calls, root.path().join("rules"), catalog, None)
                .await
                .unwrap();
        let url = format!("http://{}/__debuger__/", backend.addr());
        let response = reqwest::Client::new().get(&url).send().await.unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let html = response.text().await.unwrap();
        assert!(html.contains("Cursor 协议调试器"), "{html}");
        backend.shutdown().await;
    }

    #[cfg(feature = "cursor-capture")]
    #[tokio::test]
    async fn router_for_test_serves_the_debug_api_on_the_backend_port() {
        let root = tempfile::tempdir().unwrap();
        let knowledge = KnowledgeService::with_root(root.path().join("rules")).unwrap();
        let app = router_for_test(knowledge, proxy::CursorProxy::default());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/__debuger__/api/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let payload: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(response.into_body(), MAX_BUFFERED_BYTES)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(payload["running"], true);
        assert_eq!(payload["debugPath"], "/__debuger__/");
    }

    #[cfg(not(feature = "cursor-capture"))]
    #[tokio::test]
    async fn debug_ui_is_absent_when_the_feature_is_off() {
        let root = tempfile::tempdir().unwrap();
        let knowledge = KnowledgeService::with_root(root.path().join("rules")).unwrap();
        let app = router_for_test(knowledge, proxy::CursorProxy::default());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/__debuger__/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "the debug UI must not ship in default builds"
        );
    }
}
