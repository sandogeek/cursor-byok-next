//! Unit and integration tests for local Web Search & Web Fetch.

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    routing::post,
};
use prost::Message;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

use crate::{
    backend::{
        self,
        proxy::CursorProxy,
        web_tools::{
            RunWebFetchRequest, RunWebFetchResponse, RunWebSearchRequest, RunWebSearchResponse,
            WebToolsRuntime,
            config::{
                FetchProviderKind, SearchProviderKind, SearchProviderPatch, WebToolMode,
                WebToolsPatch, WebToolsSettings,
            },
            fetch::{HostPolicy, fetch_builtin_inner, validate_public_url},
            html::{html_to_markdown, parse_duckduckgo_html},
            run_web_fetch, run_web_search,
        },
    },
    calls::CallStore,
    protocol,
    providers::{AddModelInput, ProtocolKind, ProviderStore},
};

async fn spawn_http_mock(
    status_line: &'static str,
    content_type: &'static str,
    body: &'static str,
) -> (String, tokio::sync::oneshot::Receiver<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = vec![0_u8; 8192];
        let read = socket.read(&mut buf).await.unwrap();
        let req = String::from_utf8_lossy(&buf[..read]).into_owned();
        let _ = tx.send(req);
        let resp = format!(
            "HTTP/1.1 {status_line}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(resp.as_bytes()).await.unwrap();
    });
    (format!("http://{addr}"), rx)
}

#[test]
fn html_to_markdown_strips_chrome_and_preserves_structure() {
    let html = r#"
    <!doctype html>
    <html>
      <head><title>Ignored</title><style>.x{}</style><script>alert(1)</script></head>
      <body>
        <nav><a href="/home">Home</a></nav>
        <main>
          <h1>Guide &amp; Docs</h1>
          <p>Read <a href="/docs/start">Getting Started</a> for <strong>fast</strong> setup.</p>
          <ul><li>First</li><li>Second</li></ul>
          <pre><code>let x = 1;</code></pre>
        </main>
        <footer>Copyright</footer>
      </body>
    </html>"#;
    let md = html_to_markdown(html, "https://example.com/blog/post");
    assert!(md.contains("# Guide & Docs"), "md={md}");
    assert!(
        md.contains("[Getting Started](https://example.com/docs/start)"),
        "md={md}"
    );
    assert!(md.contains("**fast**"), "md={md}");
    assert!(md.contains("- First"), "md={md}");
    assert!(md.contains("```\nlet x = 1;\n```"), "md={md}");
    assert!(!md.contains("Home"), "nav must be stripped: {md}");
    assert!(!md.contains("Copyright"), "footer must be stripped: {md}");
    assert!(!md.contains("alert(1)"), "script must be stripped: {md}");
}

#[test]
fn parses_duckduckgo_html_and_decodes_uddg_urls() {
    let html = r#"
    <div class="result">
      <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Frust-lang.org%2Flearn&amp;rut=1">Learn &amp; Rust</a>
      <a class="result__snippet">Official Rust learning resources.</a>
    </div>"#;
    let refs = parse_duckduckgo_html(html, 5);
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].title, "Learn & Rust");
    assert_eq!(refs[0].url, "https://rust-lang.org/learn");
    assert_eq!(refs[0].chunk, "Official Rust learning resources.");
}

#[test]
fn validate_public_url_blocks_localhost_and_private_ips() {
    for blocked in [
        "http://localhost:3000/api",
        "http://sub.localhost/x",
        "http://127.0.0.1:8080/",
        "http://[::1]/",
        "http://10.0.0.5/secret",
        "http://172.16.0.1/",
        "http://192.168.1.1/",
        "http://169.254.169.254/latest/meta-data",
        "file:///etc/passwd",
    ] {
        assert!(
            validate_public_url(blocked).is_err(),
            "{blocked} must be rejected"
        );
    }
    let clean = validate_public_url("https://user:pass@example.com/docs?a=1").unwrap();
    assert_eq!(clean.as_str(), "https://example.com/docs?a=1");
}

#[test]
fn settings_persist_and_preserve_masked_secrets_when_patch_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("web-tools.json");
    let settings = WebToolsSettings::at(path.clone());
    let initial = settings.snapshot();
    assert_eq!(initial.search_mode, WebToolMode::Local);
    assert_eq!(initial.fetch_mode, WebToolMode::Local);
    assert_eq!(initial.fetch_provider, FetchProviderKind::Builtin);

    let updated = settings
        .update(&WebToolsPatch {
            search_mode: WebToolMode::Local,
            search_providers: vec![SearchProviderPatch {
                kind: SearchProviderKind::Tavily,
                enabled: true,
                api_key: Some("tvly-1234567890abcd".into()),
                base_url: None,
                model_id: None,
            }],
            search_parallel: true,
            search_max_results: 15,
            fetch_mode: WebToolMode::Local,
            fetch_provider: FetchProviderKind::Jina,
            fetch_jina_api_key: Some("jina-secret-9999".into()),
            fetch_firecrawl_api_key: None,
            fetch_firecrawl_base_url: None,
        })
        .unwrap();
    let tavily = updated
        .search_providers
        .iter()
        .find(|p| p.kind == SearchProviderKind::Tavily)
        .unwrap();
    assert!(tavily.enabled);
    assert!(tavily.has_api_key);
    assert_eq!(tavily.masked_api_key, "tvly...abcd");
    assert!(updated.fetch_jina_has_key);

    // Updating without passing api_key preserves saved secrets.
    let preserved = settings
        .update(&WebToolsPatch {
            search_mode: WebToolMode::Local,
            search_providers: vec![SearchProviderPatch {
                kind: SearchProviderKind::Tavily,
                enabled: true,
                api_key: None,
                base_url: None,
                model_id: None,
            }],
            search_parallel: false,
            search_max_results: 99,
            fetch_mode: WebToolMode::Local,
            fetch_provider: FetchProviderKind::Builtin,
            fetch_jina_api_key: None,
            fetch_firecrawl_api_key: None,
            fetch_firecrawl_base_url: None,
        })
        .unwrap();
    assert_eq!(preserved.search_max_results, 25);
    let reopened = WebToolsSettings::at(path);
    let reloaded = reopened.snapshot();
    assert!(reloaded.fetch_jina_has_key);
    assert!(
        reloaded
            .search_providers
            .iter()
            .find(|p| p.kind == SearchProviderKind::Tavily)
            .unwrap()
            .has_api_key
    );
}

#[tokio::test]
async fn builtin_fetch_converts_html_and_rejects_binary() {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let (base, _rx) = spawn_http_mock(
        "200 OK",
        "text/html; charset=utf-8",
        "<html><body><h1>Hello</h1><p>World</p></body></html>",
    )
    .await;
    let md = fetch_builtin_inner(&client, &base, HostPolicy::AllowAny)
        .await
        .unwrap();
    assert!(md.contains("# Hello"));
    assert!(md.contains("World"));

    let (bin_base, _rx) = spawn_http_mock("200 OK", "application/pdf", "%PDF-1.4").await;
    let err = fetch_builtin_inner(&client, &bin_base, HostPolicy::AllowAny)
        .await
        .unwrap_err();
    assert!(err.message.contains("binary content type"));
}

fn build_web_tools_test_router(
    dir: &std::path::Path,
    providers: ProviderStore,
    settings: Arc<WebToolsSettings>,
) -> Router {
    let calls = CallStore::at(dir.join("calls.db"));
    let runtime = WebToolsRuntime::new().unwrap();
    Router::new()
        .route("/aiserver.v1.AiService/RunWebSearch", post(run_web_search))
        .route("/aiserver.v1.AiService/RunWebFetch", post(run_web_fetch))
        .layer(axum::Extension(settings))
        .layer(axum::Extension(runtime))
        .layer(axum::Extension(providers))
        .layer(axum::Extension(calls))
        .layer(axum::Extension(CursorProxy::default()))
}

#[tokio::test]
async fn run_web_search_executes_byok_model_with_native_search_and_citations() {
    let sse = concat!(
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Rust 2024 is stable.\"}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"Rust 2024 is stable.\",\"annotations\":[{\"type\":\"url_citation\",\"url\":\"https://blog.rust-lang.org/\",\"title\":\"Rust Blog\"}]}]}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":10,\"output_tokens\":5,\"total_tokens\":15}}}\n\n",
    );
    let (base_url, rx) = spawn_http_mock("200 OK", "text/event-stream", sse).await;

    let dir = tempfile::tempdir().unwrap();
    let providers = ProviderStore::at(dir.path().join("providers.json")).unwrap();
    let (pid, _) = providers
        .create_provider(
            "OpenAI",
            &base_url,
            ProtocolKind::OpenAiResponses,
            None,
            Some("sk-test"),
        )
        .unwrap();
    providers
        .add_models(
            &pid,
            vec![AddModelInput {
                id: "gpt-5".into(),
                display_name: "GPT-5".into(),
                protocol: None,
                images: false,
                max_output_tokens: None,
                context_window: None,
                price: None,
                efforts: None,
                fast: false,
                system_prompt: None,
                headers: Vec::new(),
            }],
        )
        .unwrap();

    let settings = Arc::new(WebToolsSettings::at(dir.path().join("web-tools.json")));
    settings
        .update(&WebToolsPatch {
            search_mode: WebToolMode::Local,
            search_providers: vec![
                SearchProviderPatch {
                    kind: SearchProviderKind::ByokModel,
                    enabled: true,
                    api_key: None,
                    base_url: None,
                    model_id: None, // follow turn model
                },
                SearchProviderPatch {
                    kind: SearchProviderKind::Duckduckgo,
                    enabled: false,
                    api_key: None,
                    base_url: None,
                    model_id: None,
                },
            ],
            search_parallel: false,
            search_max_results: 10,
            fetch_mode: WebToolMode::Local,
            fetch_provider: FetchProviderKind::Builtin,
            fetch_jina_api_key: None,
            fetch_firecrawl_api_key: None,
            fetch_firecrawl_base_url: None,
        })
        .unwrap();

    let app = build_web_tools_test_router(dir.path(), providers, settings);
    let req_bytes = protocol::encode_message(&RunWebSearchRequest {
        search_term: "rust 2024 edition".into(),
        explanation: Some("Check latest Rust edition".into()),
        model_id: format!("custom:{pid}/gpt-5"),
        snapshot_as_of: None,
        call_signature: None,
        turn_token: None,
    })
    .unwrap();
    let resp = app
        .oneshot(
            Request::post("/aiserver.v1.AiService/RunWebSearch")
                .header(header::CONTENT_TYPE, "application/proto")
                .body(Body::from(req_bytes))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = backend::read_body(resp.into_body()).await.unwrap();
    let decoded = RunWebSearchResponse::decode(body.as_ref()).unwrap();
    assert_eq!(decoded.answer.as_deref(), Some("Rust 2024 is stable."));
    assert_eq!(decoded.documents.len(), 1);
    assert_eq!(decoded.documents[0].url, "https://blog.rust-lang.org/");
    assert_eq!(decoded.documents[0].title, "Rust Blog");

    let captured_http_req = rx.await.unwrap();
    assert!(
        captured_http_req.contains(r#""type":"web_search""#),
        "native web_search tool must be sent to Responses API: {captured_http_req}"
    );
}

#[tokio::test]
async fn run_web_fetch_rejects_localhost_with_proto_error() {
    let dir = tempfile::tempdir().unwrap();
    let providers = ProviderStore::at(dir.path().join("providers.json")).unwrap();
    let settings = Arc::new(WebToolsSettings::at(dir.path().join("web-tools.json")));
    let app = build_web_tools_test_router(dir.path(), providers, settings);

    let fetch_req = protocol::encode_message(&RunWebFetchRequest {
        url: "http://127.0.0.1:9999/secret".into(),
        snapshot_as_of: None,
        call_signature: None,
        turn_token: None,
    })
    .unwrap();
    let fetch_resp = app
        .oneshot(
            Request::post("/aiserver.v1.AiService/RunWebFetch")
                .header(header::CONTENT_TYPE, "application/proto")
                .body(Body::from(fetch_req))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(fetch_resp.status(), StatusCode::OK);
    let fetch_body = backend::read_body(fetch_resp.into_body()).await.unwrap();
    let fetch_decoded = RunWebFetchResponse::decode(fetch_body.as_ref()).unwrap();
    match fetch_decoded.result {
        Some(backend::web_tools::run_web_fetch_response::Result::Error(err)) => {
            assert!(err.error.contains("blocked private or local URL host"));
            assert!(!err.is_timeout);
        }
        other => panic!("expected RunWebFetchError, got {other:?}"),
    }
}
