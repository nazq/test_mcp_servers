//! End-to-end tests for the capabilities added with the rmcp 3.x upgrade.
//!
//! Every test drives a real server over Streamable HTTP with the rmcp client,
//! on both lifecycles: `server/discover` (protocol `2026-07-28`) and the
//! `initialize` handshake of older protocol versions.

// A test binary has no public API to document, and panicking is how it fails.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// Each test holds its client for the whole test; dropping it earlier would
// only obscure the flow being tested.
#![allow(clippy::significant_drop_tightening)]

mod common;

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use common::TestServer;
use mcp_test_server::{
    Config,
    server::GATED_RESOURCE_URI,
    skills::{DYNAMIC_SKILL_URI, STATIC_SKILL_URI},
};
use rmcp::{
    ClientHandler, ErrorData,
    model::{
        CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, CancelTaskParams,
        ClientCapabilities, ClientConfig, ElicitRequestParams, ElicitResult, ElicitationAction,
        ErrorCode, GetPromptRequestParams, GetPromptResponse, GetSkillRequestParams, GetTaskParams,
        Implementation, InputRequest, InputResponses, JsonObject, NumberOrString,
        PaginatedRequestParams, ProgressNotificationParam, ProgressToken, ProtocolVersion,
        ReadResourceDirectoryRequestParams, ReadResourceRequestParams, ReadResourceResponse,
        RequestMetaObject, ResourceContents, ServerNotification, SubscribeRequestParams,
        SubscriptionFilter, TaskPayload, TaskStatus, UpdateTaskParams,
    },
    service::{
        ClientLifecycleMode, ClientServiceExt, NotificationContext, RequestContext, RoleClient,
        RunningService, ServiceError,
    },
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};

/// Longest any single wait in these tests may take.
const PATIENCE: Duration = Duration::from_secs(15);

/// What the test client's user "types" into a form.
const USER_NAME: &str = "Ferris";

/// A client that answers every server question and records notifications.
#[derive(Clone, Default)]
struct TestClient {
    tasks: bool,
    elicitations: Arc<AtomicUsize>,
    progress: Arc<Mutex<Vec<ProgressNotificationParam>>>,
    updated: Arc<Mutex<Vec<String>>>,
    tool_list_changes: Arc<AtomicUsize>,
}

impl TestClient {
    fn with_tasks() -> Self {
        Self {
            tasks: true,
            ..Self::default()
        }
    }
}

#[expect(
    deprecated,
    reason = "sampling and roots are deprecated by SEP-2577 but the server still asks for them"
)]
#[expect(
    clippy::unused_async_trait_impl,
    reason = "the SDK declares these handlers async; `async fn` reads better than `future::ready`"
)]
impl ClientHandler for TestClient {
    fn get_info(&self) -> ClientConfig {
        let capabilities = ClientCapabilities::builder()
            .enable_elicitation()
            .enable_sampling()
            .enable_roots();
        let mut capabilities = if self.tasks {
            capabilities.enable_tasks().build()
        } else {
            capabilities.build()
        };
        // Both elicitation modes: forms and URLs.
        let mut elicitation = rmcp::model::ElicitationCapability::new();
        elicitation.form = Some(rmcp::model::FormElicitationCapability::new());
        elicitation.url = Some(rmcp::model::UrlElicitationCapability::new());
        capabilities.elicitation = Some(elicitation);
        ClientConfig::new(
            capabilities,
            Implementation::new("rmcp3-test-client", "1.2.3"),
        )
    }

    async fn create_elicitation(
        &self,
        _request: ElicitRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        self.elicitations.fetch_add(1, Ordering::SeqCst);
        Ok(ElicitResult::new(ElicitationAction::Accept).with_content(json!({ "name": USER_NAME })))
    }

    async fn create_message(
        &self,
        _request: rmcp::model::CreateMessageRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<rmcp::model::CreateMessageResult, ErrorData> {
        Ok(rmcp::model::CreateMessageResult::new(
            rmcp::model::SamplingMessage::assistant_text("pong"),
            "test-model".into(),
        ))
    }

    async fn list_roots(
        &self,
        _context: RequestContext<RoleClient>,
    ) -> Result<rmcp::model::ListRootsResult, ErrorData> {
        Ok(rmcp::model::ListRootsResult::new(vec![
            rmcp::model::Root::new("file:///workspace"),
        ]))
    }

    async fn on_progress(
        &self,
        params: ProgressNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) {
        self.progress.lock().unwrap().push(params);
    }

    async fn on_resource_updated(
        &self,
        params: rmcp::model::ResourceUpdatedNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) {
        self.updated.lock().unwrap().push(params.uri);
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        self.tool_list_changes.fetch_add(1, Ordering::SeqCst);
    }
}

type Client = RunningService<RoleClient, TestClient>;

fn transport(server: &TestServer) -> StreamableHttpClientTransport<reqwest::Client> {
    StreamableHttpClientTransport::from_config(StreamableHttpClientTransportConfig::with_uri(
        server.mcp_url(),
    ))
}

/// Connect with `server/discover`, on protocol `2026-07-28`.
async fn modern(server: &TestServer, handler: TestClient) -> Client {
    handler
        .serve_with_lifecycle(
            transport(server),
            ClientLifecycleMode::Discover {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            },
        )
        .await
        .expect("discover lifecycle")
}

/// Connect with the `initialize` handshake, on protocol `2025-11-25`.
async fn legacy(server: &TestServer, handler: TestClient) -> Client {
    handler
        .serve_with_lifecycle(transport(server), ClientLifecycleMode::Initialize)
        .await
        .expect("initialize lifecycle")
}

/// A server that keeps sessions, as server-to-client requests need.
async fn session_server() -> TestServer {
    TestServer::start_with_config(Config::builder().legacy_session_mode(true).build()).await
}

/// A tool call that carries request metadata.
fn call_with_meta(
    name: &'static str,
    arguments: Value,
    meta: RequestMetaObject,
) -> CallToolRequestParams {
    use rmcp::model::RequestParamsMeta;

    let mut request = call(name, arguments);
    request.set_meta(meta);
    request
}

fn call(name: &'static str, arguments: Value) -> CallToolRequestParams {
    let arguments: JsonObject = serde_json::from_value(arguments).expect("object arguments");
    CallToolRequestParams::new(name).with_arguments(arguments)
}

/// A `tools/call` on protocol `2026-07-28` built by hand, for requests the
/// rmcp client would not send.
fn raw_tool_call(server: &TestServer, name: &str, arguments: &Value) -> reqwest::RequestBuilder {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": arguments,
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientInfo": { "name": "raw", "version": "0" },
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });
    reqwest::Client::new()
        .post(server.mcp_url())
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2026-07-28")
        .header("Mcp-Method", "tools/call")
        .header("Mcp-Name", name)
        .json(&body)
}

fn first_text(result: &CallToolResult) -> &str {
    &result.content[0].as_text().expect("text content").text
}

fn mcp_error(error: ServiceError) -> ErrorData {
    match error {
        ServiceError::McpError(error) => error,
        other => panic!("expected a protocol error, got {other:?}"),
    }
}

/// Wait until `condition` holds, or fail after [`PATIENCE`].
async fn eventually(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while !condition() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Start a task-backed tool call and return the task id.
async fn start_task(client: &Client, request: CallToolRequestParams) -> String {
    match client.call_tool_once(request).await.unwrap() {
        CallToolResponse::Task(created) => {
            assert_eq!(created.task.status, TaskStatus::Working);
            assert!(created.task.poll_interval_ms.is_some());
            created.task.task_id
        }
        other => panic!("expected a task, got {other:?}"),
    }
}

/// Poll a task until `done` accepts its payload.
async fn poll_until(
    client: &Client,
    task_id: &str,
    done: impl Fn(&TaskPayload) -> bool,
) -> TaskPayload {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let task = client
            .peer()
            .get_task(GetTaskParams::new(task_id))
            .await
            .unwrap()
            .task;
        if done(&task.payload) {
            return task.payload;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "task never reached the expected state: {:?}",
            task.payload
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn is_terminal(payload: &TaskPayload) -> bool {
    payload.status().is_terminal()
}

// Lifecycle and discovery

#[tokio::test]
async fn discover_negotiates_the_stateless_protocol() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;

    let info = client.peer_info().expect("server info");
    assert_eq!(info.protocol_version, ProtocolVersion::V_2026_07_28);
    assert_eq!(
        info.server_info.as_ref().map(|i| i.name.as_str()),
        Some("mcp-test-server")
    );
    assert!(info.capabilities.supports_tasks());
    assert!(info.capabilities.supports_skills());

    let result = client.call_tool(call("request_info", json!({}))).await;
    let seen = result.unwrap().structured_content.expect("structured");
    assert_eq!(seen["protocolVersion"], "2026-07-28");
    assert_eq!(seen["lifecycle"], "modern");
    assert_eq!(seen["clientName"], "rmcp3-test-client");
    assert_eq!(seen["clientVersion"], "1.2.3");
    assert_eq!(seen["clientSupportsFormElicitation"], true);
    assert_eq!(seen["clientSupportsTasks"], false);
    // SEP-2243: the method and the tool name travel as HTTP headers too.
    assert_eq!(seen["mcpHeaders"]["mcp-method"], "tools/call");
    assert_eq!(seen["mcpHeaders"]["mcp-name"], "request_info");
}

#[tokio::test]
async fn initialize_still_serves_older_clients() {
    let server = TestServer::start().await;
    let client = legacy(&server, TestClient::default()).await;

    let info = client.peer_info().expect("server info");
    assert_eq!(info.protocol_version, ProtocolVersion::V_2025_11_25);

    let result = client
        .call_tool(call("add", json!({ "a": 2, "b": 3 })))
        .await;
    assert_eq!(first_text(&result.unwrap()), "5");
}

#[tokio::test]
async fn request_info_reports_trace_context() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;

    let mut meta = RequestMetaObject::new();
    meta.set_traceparent("00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01");
    meta.set_tracestate("vendor=value");
    meta.set_baggage("tenant=acme");
    let request = call_with_meta("request_info", json!({}), meta);

    let seen = client.call_tool(request).await.unwrap().structured_content;
    let seen = seen.expect("structured");
    assert_eq!(
        seen["traceparent"],
        "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01"
    );
    assert_eq!(seen["tracestate"], "vendor=value");
    assert_eq!(seen["baggage"], "tenant=acme");
}

// Tools: listing, cache hints, structured output, headers, content

#[tokio::test]
async fn tool_list_is_complete_and_carries_cache_hints() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;

    let page = client.peer().list_tools(None).await.unwrap();
    assert_eq!(page.tools.len(), 54);
    assert_eq!(page.cache_scope, Some(CacheScope::Public));
    assert!(page.ttl_ms.is_some_and(|ttl| ttl > 0));

    let region = page.tools.iter().find(|t| t.name == "region_echo").unwrap();
    assert_eq!(
        region.input_schema["properties"]["region"]["x-mcp-header"],
        "Region"
    );
    let weather = page.tools.iter().find(|t| t.name == "structured_weather");
    assert!(weather.unwrap().output_schema.is_some());

    let cursor = PaginatedRequestParams::default().with_cursor(Some("bogus".to_owned()));
    let error = mcp_error(client.peer().list_tools(Some(cursor)).await.unwrap_err());
    assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
}

#[tokio::test]
async fn structured_output_may_be_any_json_value() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;

    let weather = client
        .call_tool(call("structured_weather", json!({ "city": "Lisbon" })))
        .await
        .unwrap();
    assert_eq!(weather.structured_content.unwrap()["city"], "Lisbon");

    let list = client
        .call_tool(call("structured_list", json!({ "count": 3 })))
        .await
        .unwrap();
    let items = list.structured_content.expect("array output");
    assert_eq!(items.as_array().map(Vec::len), Some(3));
    assert_eq!(items[0]["label"], "Item 1");

    let sum = client
        .call_tool(call("structured_scalar", json!({ "values": [1.5, 2.5] })))
        .await
        .unwrap();
    assert_eq!(sum.structured_content, Some(json!(4.0)));

    let error = client
        .call_tool(call("structured_list", json!({ "count": 101 })))
        .await
        .unwrap_err();
    assert_eq!(mcp_error(error).code, ErrorCode::INVALID_PARAMS);
}

#[tokio::test]
async fn non_object_structured_output_becomes_text_for_older_clients() {
    let server = TestServer::start().await;
    let client = legacy(&server, TestClient::default()).await;

    let list = client
        .call_tool(call("structured_list", json!({ "count": 2 })))
        .await
        .unwrap();
    // Before 2026-07-28 structured content had to be an object.
    assert!(list.structured_content.is_none());
    let items: Value = serde_json::from_str(first_text(&list)).unwrap();
    assert_eq!(items.as_array().map(Vec::len), Some(2));
}

#[tokio::test]
async fn header_mirrored_argument_round_trips() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;
    // The client learns which arguments to mirror from the tool list.
    client.peer().list_all_tools().await.unwrap();

    let result = client
        .call_tool(call("region_echo", json!({ "region": "eu-west-1" })))
        .await
        .unwrap();
    assert_eq!(first_text(&result), "region=eu-west-1");
}

#[tokio::test]
async fn header_that_disagrees_with_the_body_is_rejected() {
    let server = TestServer::start().await;
    let response = raw_tool_call(&server, "region_echo", &json!({ "region": "eu-west-1" }))
        .header("Mcp-Param-Region", "us-east-1")
        .send()
        .await
        .unwrap();

    let status = response.status();
    let text = response.text().await.unwrap();
    assert!(
        status.is_client_error() || text.contains("\"error\""),
        "mismatched header was accepted: {status} {text}"
    );
    assert!(!text.contains("region=eu-west-1"), "{text}");
}

#[tokio::test]
async fn multi_content_returns_every_content_type() {
    use rmcp::model::ContentBlock;

    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;

    let result = client.call_tool(call("multi_content", json!({}))).await;
    let content = result.unwrap().content;
    let has = |wanted: fn(&ContentBlock) -> bool| content.iter().any(wanted);
    assert!(has(|c| matches!(c, ContentBlock::Text(_))));
    assert!(has(|c| matches!(c, ContentBlock::Image(_))));
    assert!(has(|c| matches!(c, ContentBlock::Audio(_))));
    assert!(has(|c| matches!(c, ContentBlock::ResourceLink(_))));
    assert!(has(|c| matches!(c, ContentBlock::Resource(_))));
}

#[tokio::test]
async fn progress_is_reported_against_the_request_token() {
    let server = TestServer::start().await;
    let handler = TestClient::default();
    let client = modern(&server, handler.clone()).await;

    let mut meta = RequestMetaObject::new();
    meta.set_progress_token(ProgressToken(NumberOrString::String("steps".into())));
    let request = call_with_meta("progress_steps", json!({ "steps": 3, "delay_ms": 1 }), meta);
    let result = client.call_tool(request).await.unwrap();
    assert_eq!(first_text(&result), "Completed 3 steps (progress reported)");

    eventually("three progress notifications", || {
        handler.progress.lock().unwrap().len() == 3
    })
    .await;
    let last = handler.progress.lock().unwrap()[2].clone();
    assert_eq!(last.total, Some(3.0));
    assert_eq!(last.message.as_deref(), Some("Step 3 of 3"));

    // The rmcp client always attaches a token, so go without one by hand.
    let silent = raw_tool_call(
        &server,
        "progress_steps",
        &json!({ "steps": 1, "delay_ms": 1 }),
    );
    let silent = silent.send().await.unwrap().text().await.unwrap();
    assert!(silent.contains("no progressToken supplied"), "{silent}");

    let error = client
        .call_tool(call("progress_steps", json!({ "steps": 0 })))
        .await
        .unwrap_err();
    assert_eq!(mcp_error(error).code, ErrorCode::INVALID_PARAMS);
}

// Multi round-trip requests (SEP-2322)

#[tokio::test]
async fn form_elicitation_uses_input_required_on_the_stateless_protocol() {
    let server = TestServer::start().await;
    let handler = TestClient::default();
    let client = modern(&server, handler.clone()).await;

    // One raw round shows the question the server sends back.
    let request = call("elicit_form", json!({ "message": "Who goes there?" }));
    let first = client.call_tool_once(request.clone()).await.unwrap();
    let CallToolResponse::InputRequired(pending) = first else {
        panic!("expected an input request, got {first:?}");
    };
    assert!(pending.request_state.is_some());
    let questions = pending.input_requests.expect("a question");
    assert!(matches!(
        questions.get("answer"),
        Some(InputRequest::Elicitation(_))
    ));

    // The high-level call answers it through the client handler.
    let result = client.call_tool(request).await.unwrap();
    assert_eq!(first_text(&result), format!("Hello, {USER_NAME}!"));
    assert_eq!(handler.elicitations.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn form_and_url_elicitation_use_requests_in_a_legacy_session() {
    let server = session_server().await;
    let handler = TestClient::default();
    let client = legacy(&server, handler.clone()).await;

    let result = client
        .call_tool(call("elicit_form", json!({ "message": "Who goes there?" })))
        .await
        .unwrap();
    assert_eq!(first_text(&result), format!("Hello, {USER_NAME}!"));

    let result = client
        .call_tool(call(
            "elicit_url",
            json!({ "url": "https://example.com/go" }),
        ))
        .await
        .unwrap();
    assert!(first_text(&result).contains("accept"), "{result:?}");
    assert_eq!(handler.elicitations.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn url_elicitation_round_trips_and_validates_the_url() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;

    let result = client
        .call_tool(call(
            "elicit_url",
            json!({ "url": "https://example.com/go" }),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_text(&result),
        "URL elicitation finished with action: accept"
    );

    let error = client
        .call_tool(call("elicit_url", json!({ "url": "not a url" })))
        .await
        .unwrap_err();
    assert_eq!(mcp_error(error).code, ErrorCode::INVALID_PARAMS);
}

#[tokio::test]
async fn multi_round_state_only_and_multi_request_flows_complete() {
    let server = TestServer::start().await;
    let handler = TestClient::default();
    let client = modern(&server, handler.clone()).await;

    let rounds = client
        .call_tool(call("mrtr_multi_round", json!({ "rounds": 3 })))
        .await
        .unwrap();
    assert_eq!(
        first_text(&rounds),
        format!("Collected 3 answers: {USER_NAME}, {USER_NAME}, {USER_NAME}")
    );
    assert_eq!(handler.elicitations.load(Ordering::SeqCst), 3);

    let state_only = client
        .call_tool(call("mrtr_state_only", json!({ "rounds": 2 })))
        .await
        .unwrap();
    assert_eq!(
        first_text(&state_only),
        "Completed after 2 state-only rounds"
    );

    let several = client
        .call_tool(call("mrtr_multi_request", json!({})))
        .await
        .unwrap();
    assert!(first_text(&several).starts_with("Received responses for:"));

    let error = client
        .call_tool(call("mrtr_multi_round", json!({ "rounds": 0 })))
        .await
        .unwrap_err();
    assert_eq!(mcp_error(error).code, ErrorCode::INVALID_PARAMS);
}

#[tokio::test]
async fn request_state_is_signed_and_bound_to_its_tool() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;
    let answers = || -> InputResponses {
        [(
            "answer".to_owned(),
            json!({ "action": "accept", "content": { "name": USER_NAME } }),
        )]
        .into()
    };

    // Forged state is refused.
    let mut forged = call("elicit_form", json!({}));
    forged.request_state = Some("forged".to_owned());
    forged.input_responses = Some(answers());
    let error = mcp_error(client.call_tool_once(forged).await.unwrap_err());
    assert_eq!(error.code, ErrorCode::INVALID_PARAMS);

    // Genuine state from one tool is refused by another.
    let first = client.call_tool_once(call("elicit_form", json!({}))).await;
    let Ok(CallToolResponse::InputRequired(pending)) = first else {
        panic!("expected an input request, got {first:?}");
    };
    let mut replayed = call("mrtr_multi_round", json!({ "rounds": 1 }));
    replayed.request_state = pending.request_state;
    replayed.input_responses = Some(answers());
    let error = mcp_error(client.call_tool_once(replayed).await.unwrap_err());
    assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
}

#[tokio::test]
async fn prompt_and_resource_ask_for_input() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;

    let request = GetPromptRequestParams::new("mrtr_greeting");
    let first = client.get_prompt_once(request.clone()).await.unwrap();
    assert!(matches!(first, GetPromptResponse::InputRequired(_)));
    let prompt = client.get_prompt(request).await.unwrap();
    let text = &prompt.messages[0].content.as_text().unwrap().text;
    assert_eq!(text, &format!("Hello, {USER_NAME}!"));

    let request = ReadResourceRequestParams::new(GATED_RESOURCE_URI);
    let first = client.read_resource_once(request.clone()).await.unwrap();
    assert!(matches!(first, ReadResourceResponse::InputRequired(_)));
    let resource = client.read_resource(request).await.unwrap();
    assert_eq!(resource.cache_scope, Some(CacheScope::Private));
    let ResourceContents::TextResourceContents { text, .. } = &resource.contents[0] else {
        panic!("expected text, got {:?}", resource.contents);
    };
    assert_eq!(text, &format!("Gated content. Hello, {USER_NAME}!"));
}

// Tasks (SEP-2663)

#[tokio::test]
async fn task_completes_and_reports_its_result() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::with_tasks()).await;

    let request = call("task_slow_compute", json!({ "duration_secs": 1 }));
    let task_id = start_task(&client, request).await;

    match poll_until(&client, &task_id, is_terminal).await {
        TaskPayload::Completed { result } => {
            let result: CallToolResult = serde_json::from_value(Value::Object(result)).unwrap();
            assert_eq!(first_text(&result), "Computation complete after 1 seconds");
        }
        other => panic!("expected a completed task, got {other:?}"),
    }
}

#[tokio::test]
async fn task_can_be_cancelled_and_can_fail() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::with_tasks()).await;

    let request = call("task_cancellable", json!({ "duration_secs": 60 }));
    let task_id = start_task(&client, request).await;
    client
        .peer()
        .cancel_task(CancelTaskParams::new(task_id.clone()))
        .await
        .unwrap();
    let cancelled = poll_until(&client, &task_id, is_terminal).await;
    assert_eq!(cancelled.status(), TaskStatus::Cancelled);

    let request = call(
        "task_fail",
        json!({ "duration_secs": 0, "message": "boom" }),
    );
    let task_id = start_task(&client, request).await;
    match poll_until(&client, &task_id, is_terminal).await {
        TaskPayload::Failed { error } => assert_eq!(error["message"], "boom"),
        other => panic!("expected a failed task, got {other:?}"),
    }

    let unknown = client.peer().get_task(GetTaskParams::new("no-such-task"));
    assert!(unknown.await.is_err());
}

#[tokio::test]
async fn task_asks_for_input_while_it_runs() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::with_tasks()).await;

    let task_id = start_task(&client, call("task_input", json!({}))).await;
    let waiting = poll_until(&client, &task_id, |payload| {
        matches!(payload, TaskPayload::InputRequired { .. })
    })
    .await;
    let TaskPayload::InputRequired { input_requests } = waiting else {
        unreachable!("poll_until only returns the accepted payload");
    };
    assert!(input_requests.contains_key("name"));

    let answer: InputResponses = [(
        "name".to_owned(),
        json!({ "action": "accept", "content": { "name": USER_NAME } }),
    )]
    .into();
    client
        .peer()
        .update_task(UpdateTaskParams::new(task_id.clone(), answer))
        .await
        .unwrap();

    match poll_until(&client, &task_id, is_terminal).await {
        TaskPayload::Completed { result } => {
            let result: CallToolResult = serde_json::from_value(Value::Object(result)).unwrap();
            assert_eq!(first_text(&result), format!("Hello, {USER_NAME}!"));
        }
        other => panic!("expected a completed task, got {other:?}"),
    }
}

#[tokio::test]
async fn task_tools_run_inline_for_clients_without_the_extension() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;

    let inline = client
        .call_tool(call("task_slow_compute", json!({ "duration_secs": 0 })))
        .await
        .unwrap();
    assert_ne!(inline.is_error, Some(true));

    // A task that needs input cannot run inline; it says what is missing.
    let input = client
        .call_tool(call("task_input", json!({})))
        .await
        .unwrap();
    assert_eq!(input.is_error, Some(true));
    assert!(first_text(&input).contains("io.modelcontextprotocol/tasks"));
}

// Subscriptions (SEP-2575)

#[tokio::test]
async fn listen_delivers_list_changes_and_resource_updates() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;

    let filter = SubscriptionFilter::builder()
        .tools_list_changed()
        .prompts_list_changed()
        .resources_list_changed()
        .resource_subscriptions(vec![
            "test://dynamic/counter".to_owned(),
            "test://static/hello.txt".to_owned(),
        ])
        .build();
    let mut subscription = client.listen(filter).await.unwrap();
    // Static resources never change, so the server does not accept them.
    assert_eq!(
        subscription.acknowledged().resource_subscriptions,
        Some(vec!["test://dynamic/counter".to_owned()])
    );

    for (list, wanted) in [
        ("tools", "tool"),
        ("prompts", "prompt"),
        ("resources", "resource list"),
    ] {
        let said = client
            .call_tool(call("notify_list_changed", json!({ "list": list })))
            .await
            .unwrap();
        assert_eq!(first_text(&said), "Announced to 1 open subscription(s)");
        let notification = tokio::time::timeout(PATIENCE, subscription.next()).await;
        let notification = notification.unwrap().unwrap().expect(wanted);
        let matched = match list {
            "tools" => matches!(
                notification,
                ServerNotification::ToolListChangedNotification(_)
            ),
            "prompts" => matches!(
                notification,
                ServerNotification::PromptListChangedNotification(_)
            ),
            _ => matches!(
                notification,
                ServerNotification::ResourceListChangedNotification(_)
            ),
        };
        assert!(matched, "wrong notification for {list}: {notification:?}");
    }

    // An update of a resource nobody watches is not delivered...
    client
        .call_tool(call(
            "touch_resource",
            json!({ "uri": "test://dynamic/random" }),
        ))
        .await
        .unwrap();
    // ...so the next notification is the one for the watched resource.
    client
        .call_tool(call(
            "touch_resource",
            json!({ "uri": "test://dynamic/counter" }),
        ))
        .await
        .unwrap();
    let notification = tokio::time::timeout(PATIENCE, subscription.next()).await;
    match notification.unwrap().unwrap() {
        Some(ServerNotification::ResourceUpdatedNotification(updated)) => {
            assert_eq!(updated.params.uri, "test://dynamic/counter");
        }
        other => panic!("expected a resource update, got {other:?}"),
    }

    let refused = client
        .call_tool(call(
            "touch_resource",
            json!({ "uri": "test://static/hello.txt" }),
        ))
        .await
        .unwrap();
    assert_eq!(refused.is_error, Some(true));

    // A graceful close ends the stream with its final result.
    client
        .call_tool(call("close_subscriptions", json!({})))
        .await
        .unwrap();
    let end = tokio::time::timeout(PATIENCE, subscription.next()).await;
    assert!(end.unwrap().unwrap().is_none());
}

#[tokio::test]
async fn listen_delivers_ticks_for_self_updating_resources() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;

    let filter = SubscriptionFilter::builder()
        .resource_subscriptions(vec!["test://dynamic/timestamp".to_owned()])
        .build();
    let mut subscription = client.listen(filter).await.unwrap();

    let notification = tokio::time::timeout(PATIENCE, subscription.next()).await;
    match notification.unwrap().unwrap() {
        Some(ServerNotification::ResourceUpdatedNotification(updated)) => {
            assert_eq!(updated.params.uri, "test://dynamic/timestamp");
        }
        other => panic!("expected a resource update, got {other:?}"),
    }
    subscription.cancel().await.unwrap();
}

#[tokio::test]
async fn server_shutdown_ends_open_subscriptions() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;

    let filter = SubscriptionFilter::builder().tools_list_changed().build();
    let mut subscription = client.listen(filter).await.unwrap();
    server.server.shutdown();

    // Whether the stream ends with its final result or with the connection,
    // it must end promptly.
    let end = tokio::time::timeout(PATIENCE, subscription.next()).await;
    assert!(!matches!(end.expect("stream ended"), Ok(Some(_))));
}

#[tokio::test]
async fn disabled_tool_disappears_and_is_announced() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;
    let names = || async {
        let tools = client.peer().list_all_tools().await.unwrap();
        tools
            .into_iter()
            .map(|t| t.name.into_owned())
            .collect::<Vec<_>>()
    };

    let filter = SubscriptionFilter::builder().tools_list_changed().build();
    let mut subscription = client.listen(filter).await.unwrap();
    assert!(names().await.contains(&"toggle_target".to_owned()));

    let off = call("set_toggle_target_enabled", json!({ "enabled": false }));
    let said = client.call_tool(off.clone()).await.unwrap();
    assert_eq!(first_text(&said), "toggle_target is disabled (changed)");
    let notification = tokio::time::timeout(PATIENCE, subscription.next()).await;
    assert!(matches!(
        notification.unwrap().unwrap(),
        Some(ServerNotification::ToolListChangedNotification(_))
    ));

    assert!(!names().await.contains(&"toggle_target".to_owned()));
    assert!(
        client
            .call_tool(call("toggle_target", json!({})))
            .await
            .is_err()
    );
    let again = client.call_tool(off).await.unwrap();
    assert_eq!(first_text(&again), "toggle_target is disabled (unchanged)");

    let on = call("set_toggle_target_enabled", json!({ "enabled": true }));
    client.call_tool(on).await.unwrap();
    let back = client
        .call_tool(call("toggle_target", json!({})))
        .await
        .unwrap();
    assert_eq!(first_text(&back), "toggle_target is enabled");
}

#[tokio::test]
#[expect(
    deprecated,
    reason = "resources/subscribe is the only subscription older protocol versions have"
)]
async fn legacy_session_receives_subscribed_updates() {
    let server = session_server().await;
    let handler = TestClient::default();
    let client = legacy(&server, handler.clone()).await;
    let peer = client.peer();

    let counter = "test://dynamic/counter";
    peer.subscribe(SubscribeRequestParams::new(counter))
        .await
        .unwrap();
    peer.subscribe(SubscribeRequestParams::new("test://dynamic/timestamp"))
        .await
        .unwrap();
    let refused = peer.subscribe(SubscribeRequestParams::new("test://static/hello.txt"));
    assert!(refused.await.is_err());

    // The forwarder starts just after the handshake; announce until it hears.
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while !handler
        .updated
        .lock()
        .unwrap()
        .iter()
        .any(|uri| uri == counter)
    {
        assert!(tokio::time::Instant::now() < deadline, "no counter update");
        client
            .call_tool(call("touch_resource", json!({ "uri": counter })))
            .await
            .unwrap();
        // Not subscribed, so never delivered.
        client
            .call_tool(call(
                "touch_resource",
                json!({ "uri": "test://dynamic/random" }),
            ))
            .await
            .unwrap();
        client
            .call_tool(call("notify_list_changed", json!({ "list": "tools" })))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    eventually("a tool list change", || {
        handler.tool_list_changes.load(Ordering::SeqCst) > 0
    })
    .await;
    // The timestamp resource announces itself once a second.
    eventually("a timestamp tick", || {
        let updated = handler.updated.lock().unwrap();
        updated.iter().any(|uri| uri == "test://dynamic/timestamp")
    })
    .await;

    peer.unsubscribe(rmcp::model::UnsubscribeRequestParams::new(counter))
        .await
        .unwrap();
    let updated = handler.updated.lock().unwrap();
    assert!(!updated.iter().any(|uri| uri == "test://dynamic/random"));
}

// Skills (SEP-2640)

#[tokio::test]
async fn skills_are_listed_fetched_and_browsable() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;
    let peer = client.peer();

    let skills = peer.list_all_skills().await.unwrap();
    let uris: Vec<&str> = skills.iter().map(|skill| skill.uri.as_str()).collect();
    assert!(uris.contains(&STATIC_SKILL_URI) && uris.contains(&DYNAMIC_SKILL_URI));

    let skill = peer.get_skill(GetSkillRequestParams::new(STATIC_SKILL_URI));
    assert_eq!(skill.await.unwrap().skill.uri, STATIC_SKILL_URI);
    let missing = peer.get_skill(GetSkillRequestParams::new("skill://nowhere/SKILL.md"));
    assert!(missing.await.is_err());

    // The skill's files are ordinary resources.
    let body = client
        .read_resource(ReadResourceRequestParams::new(STATIC_SKILL_URI))
        .await
        .unwrap();
    let ResourceContents::TextResourceContents { text, .. } = &body.contents[0] else {
        panic!("expected text, got {:?}", body.contents);
    };
    assert!(text.starts_with("---"), "SKILL.md starts with frontmatter");

    let status = client
        .read_resource(ReadResourceRequestParams::new(DYNAMIC_SKILL_URI))
        .await
        .unwrap();
    assert_eq!(status.contents.len(), 1);

    let root = STATIC_SKILL_URI.trim_end_matches("/SKILL.md");
    let listing = peer
        .read_resource_directory(ReadResourceDirectoryRequestParams::new(root))
        .await
        .unwrap();
    let children: Vec<&str> = listing.resources.iter().map(|r| r.uri.as_str()).collect();
    assert!(children.contains(&STATIC_SKILL_URI), "{children:?}");
    assert!(
        listing
            .resources
            .iter()
            .any(|r| r.mime_type.as_deref() == Some("inode/directory")),
        "{children:?}"
    );

    let not_a_directory = ReadResourceDirectoryRequestParams::new(STATIC_SKILL_URI);
    assert!(peer.read_resource_directory(not_a_directory).await.is_err());

    let resources = peer.list_all_resources().await.unwrap();
    assert!(resources.iter().any(|r| r.uri == STATIC_SKILL_URI));
    assert!(resources.iter().any(|r| r.uri == GATED_RESOURCE_URI));
}

// Resources and prompts

#[tokio::test]
async fn unknown_resource_error_code_follows_the_protocol_version() {
    let server = TestServer::start().await;
    let request = || ReadResourceRequestParams::new("test://nonexistent");

    // SEP-2164: -32602 from 2026-07-28 on, -32002 before.
    let client = modern(&server, TestClient::default()).await;
    let error = mcp_error(client.read_resource(request()).await.unwrap_err());
    assert_eq!(error.code, ErrorCode::INVALID_PARAMS);

    let client = legacy(&server, TestClient::default()).await;
    let error = mcp_error(client.read_resource(request()).await.unwrap_err());
    assert_eq!(error.code, ErrorCode::RESOURCE_NOT_FOUND);
}

#[tokio::test]
async fn lists_and_reads_carry_cache_hints() {
    let server = TestServer::start().await;
    let client = modern(&server, TestClient::default()).await;
    let peer = client.peer();

    let prompts = peer.list_prompts(None).await.unwrap();
    assert_eq!(prompts.prompts.len(), 7);
    assert_eq!(prompts.cache_scope, Some(CacheScope::Public));
    assert!(prompts.ttl_ms.is_some_and(|ttl| ttl > 0));

    let templates = peer.list_resource_templates(None).await.unwrap();
    assert_eq!(templates.cache_scope, Some(CacheScope::Public));

    let hello = ReadResourceRequestParams::new("test://static/hello.txt");
    let hello = client.read_resource(hello).await.unwrap();
    assert_eq!(hello.cache_scope, Some(CacheScope::Public));

    let random = ReadResourceRequestParams::new("test://dynamic/random");
    let random = client.read_resource(random).await.unwrap();
    assert_eq!(random.ttl_ms, Some(0));
    assert_eq!(random.cache_scope, Some(CacheScope::Private));

    let cursor = PaginatedRequestParams::default().with_cursor(Some("bogus".to_owned()));
    assert!(peer.list_prompts(Some(cursor)).await.is_err());
}

#[tokio::test]
async fn completions_and_log_level_still_work() {
    let server = TestServer::start().await;
    let client = legacy(&server, TestClient::default()).await;

    let names = client
        .peer()
        .complete_prompt_simple("greeting", "name", "A")
        .await
        .unwrap();
    assert_eq!(names, vec!["Alice".to_owned()]);

    let files = client
        .peer()
        .complete_resource_simple("test://files/{path}", "path", "d")
        .await
        .unwrap();
    assert_eq!(files, vec!["data.json".to_owned()]);

    #[expect(deprecated, reason = "logging is still served to older clients")]
    client
        .peer()
        .set_level(rmcp::model::SetLevelRequestParams::new(
            rmcp::model::LoggingLevel::Debug,
        ))
        .await
        .unwrap();
}

// Transport configuration

#[tokio::test]
async fn json_response_mode_answers_without_a_stream() {
    let config = Config::builder().json_response(true).build();
    let server = TestServer::start_with_config(config).await;

    let response = raw_tool_call(&server, "add", &json!({ "a": 1, "b": 2 }))
        .send()
        .await
        .unwrap();

    assert!(response.status().is_success(), "{}", response.status());
    let content_type = response.headers()["content-type"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(
        content_type.starts_with("application/json"),
        "{content_type}"
    );
    let answer: Value = response.json().await.unwrap();
    assert_eq!(answer["result"]["content"][0]["text"], "3");

    // The rmcp client is content with it too.
    let client = modern(&server, TestClient::default()).await;
    let result = client
        .call_tool(call("add", json!({ "a": 2, "b": 2 })))
        .await;
    assert_eq!(first_text(&result.unwrap()), "4");
}

#[tokio::test]
async fn allowed_hosts_and_origins_are_enforced_when_configured() {
    let config = Config::builder()
        .allowed_hosts(vec!["mcp.example.com".to_owned()])
        .allowed_origins(vec!["https://app.example.com".to_owned()])
        .build();
    let server = TestServer::start_with_config(config).await;
    let post = |host: &'static str, origin: &'static str| {
        reqwest::Client::new()
            .post(server.mcp_url())
            .header("Host", host)
            .header("Origin", origin)
            .header("Accept", "application/json, text/event-stream")
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "server/discover" }))
            .send()
    };

    let wrong_host = post("evil.example.net", "https://app.example.com").await;
    assert_eq!(wrong_host.unwrap().status(), 403);
    let wrong_origin = post("mcp.example.com", "https://evil.example.net").await;
    assert_eq!(wrong_origin.unwrap().status(), 403);
    let allowed = post("mcp.example.com", "https://app.example.com").await;
    assert_ne!(allowed.unwrap().status(), 403);
}

#[tokio::test]
async fn strict_metadata_mode_rejects_requests_without_protocol_metadata() {
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let post = |server: &TestServer| {
        reqwest::Client::new()
            .post(server.mcp_url())
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2026-07-28")
            .header("Mcp-Method", "tools/list")
            .json(&request)
            .send()
    };

    let config = Config::builder().strict_protocol_metadata(true).build();
    let strict = TestServer::start_with_config(config).await;
    let response = post(&strict).await.unwrap();
    let status = response.status();
    let text = response.text().await.unwrap();
    assert!(
        status.is_client_error() || text.contains("\"error\""),
        "request without _meta was accepted: {status} {text}"
    );

    // A complete client is unaffected.
    let client = modern(&strict, TestClient::default()).await;
    assert_eq!(client.peer().list_all_tools().await.unwrap().len(), 54);
}
