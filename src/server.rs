//! Core MCP server implementation.

use std::{
    borrow::Cow,
    collections::HashSet,
    sync::{
        Arc, Mutex, PoisonError, RwLock,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Instant,
};

use axum::{Router, middleware, response::Json, routing::get};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use chrono::Utc;
use rand::RngExt;
use rmcp::{
    ErrorData as McpError,
    handler::server::{
        ServerHandler, common::reject_cursor, router::tool::ToolRouter, tool::ToolCallContext,
        wrapper::Parameters,
    },
    model::{
        CacheScope, CallToolRequestParams, CallToolResponse, CancelTaskParams,
        CompleteRequestParams, CompleteResult, CompletionInfo, CreateTaskResult,
        ExtensionCapabilities, GetPromptRequestParams, GetPromptResponse, GetSkillRequestParams,
        GetSkillResult, GetTaskParams, GetTaskResult, Icon, Implementation, InputRequest,
        ListPromptsResult, ListResourceTemplatesResult, ListResourcesResult, ListSkillsResult,
        ListToolsResult, MetaObject, PaginatedRequestParams, ProtocolVersion,
        ReadResourceDirectoryRequestParams, ReadResourceDirectoryResult, ReadResourceRequestParams,
        ReadResourceResponse, ReadResourceResult, Reference, Resource, ResourceContents,
        ResourceUpdatedNotificationParam, ServerCapabilities, ServerConfig, SubscribeRequestParams,
        SubscriptionFilter, Tool, UnsubscribeRequestParams, UpdateTaskParams,
    },
    service::{NotificationContext, Peer, RequestContext, RoleServer, SubscriptionContext},
    task_manager::TaskManager,
    tool, tool_router,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use tower_http::cors::CorsLayer;

use crate::{
    auth::auth_middleware,
    config::Config,
    mrtr::{self, StateCodec},
    notifications::{NotificationHub, ServerEvent, TICK_INTERVAL, TICKING_RESOURCES},
    skills::SkillSet,
    tasks::TaskTool,
    tools::{
        encoding::{
            Base64DecodeParams, Base64EncodeParams, HashSha256Params, JsonParseParams,
            JsonStringifyParams,
        },
        math::{AddParams, DivideParams, MultiplyParams, SubtractParams},
        string::{
            ConcatParams, EchoParams, LengthParams, LowercaseParams, ReverseParams, UppercaseParams,
        },
        testing::{
            BinaryDataParams, FailParams, FailWithMessageParams, LargeResponseParams,
            NestedDataParams, SleepParams, SlowEchoParams, TaskCancellableParams, TaskFailParams,
            TaskSlowComputeParams,
        },
        ui::{
            UiInternalOnlyParams, UiResourceButtonParams, UiResourceCarouselParams,
            UiResourceDashboardParams, UiResourceDataTableParams, UiResourceFormParams,
            UiResourcePipelineParams,
        },
        utility::{CurrentTimeParams, RandomNumberParams, RandomUuidParams},
    },
};

mod protocol_tools;

/// URI of the resource that can only be read after answering a question.
pub const GATED_RESOURCE_URI: &str = "test://mrtr/gated";

/// How long a client may reuse the tool list, in milliseconds.
///
/// Short, because `set_toggle_target_enabled` changes the list at runtime.
const TOOL_LIST_TTL_MS: u64 = 5_000;

/// How long a client may reuse the prompt list, in milliseconds.
const PROMPT_LIST_TTL_MS: u64 = 300_000;

/// Build `_meta` for a UI tool linking it to its MCP App resource.
///
/// Sets the new format (`_meta.ui.resourceUri` + `_meta.ui.visibility`) and
/// legacy flat key (`_meta["ui/resourceUri"]`) for backward compatibility.
///
/// `visibility` controls where the tool appears:
/// - `"both"` — visible to both the LLM and the UI iframe
/// - `"app"` — only callable from the iframe, hidden from the LLM
fn ui_meta(resource_uri: &str, visibility: &str) -> MetaObject {
    debug_assert!(
        visibility == "both" || visibility == "app",
        "Invalid UI visibility: {visibility}"
    );

    let mut meta = MetaObject::new();
    meta.insert(
        "ui".to_string(),
        serde_json::json!({ "resourceUri": resource_uri, "visibility": visibility }),
    );
    // Legacy flat key — only carries resourceUri. Visibility is new and not
    // supported by hosts that still read the flat key format.
    tracing::warn!(
        resource_uri,
        "Emitting deprecated flat key `ui/resourceUri` in tool _meta — \
         migrate clients to `_meta.ui.resourceUri`"
    );
    meta.insert(
        "ui/resourceUri".to_string(),
        serde_json::json!(resource_uri),
    );
    meta
}

/// Helper function to create nested JSON data.
fn create_nested(depth: usize) -> serde_json::Value {
    if depth == 0 {
        serde_json::json!("leaf")
    } else {
        serde_json::json!({
            "level": depth,
            "nested": create_nested(depth - 1)
        })
    }
}

/// Health check response.
#[derive(Debug, Serialize, Deserialize)]
struct HealthResponse {
    status: String,
}

/// Health check handler.
async fn health_check() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
    })
}

/// What one legacy session asked to be told about.
///
/// A session only exists for clients on protocol versions before
/// `2026-07-28`, and only when the transport keeps sessions. Newer clients
/// subscribe with `subscriptions/listen`, which carries its own filter.
#[derive(Debug, Default)]
struct SessionState {
    /// Resources the session subscribed to with `resources/subscribe`.
    subscriptions: Mutex<HashSet<String>>,
    /// Whether change notifications are already being forwarded to it.
    forwarding: AtomicBool,
}

impl SessionState {
    fn is_subscribed(&self, uri: &str) -> bool {
        self.subscriptions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(uri)
    }
}

/// Why a subscription loop woke up.
enum Wake {
    /// The server is shutting down or the subscription ended.
    Stop,
    /// Time to announce the self-updating resources.
    Tick,
    /// Something published an event.
    Event(ServerEvent),
}

/// Wait for the next thing a subscription has to react to.
async fn next_wake(
    events: &mut broadcast::Receiver<ServerEvent>,
    ticker: &mut tokio::time::Interval,
    stop: impl Future<Output = ()>,
) -> Wake {
    tokio::select! {
        () = stop => Wake::Stop,
        _ = ticker.tick() => Wake::Tick,
        event = events.recv() => match event {
            Ok(event) => Wake::Event(event),
            // A subscriber that fell behind lost events it cannot get back;
            // it carries on from the next one.
            Err(broadcast::error::RecvError::Lagged(_)) => Wake::Tick,
            Err(broadcast::error::RecvError::Closed) => Wake::Stop,
        },
    }
}

/// An interval that starts one period from now and never bursts to catch up.
fn tick_interval() -> tokio::time::Interval {
    let mut ticker =
        tokio::time::interval_at(tokio::time::Instant::now() + TICK_INTERVAL, TICK_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker
}

/// The main MCP test server.
///
/// This server provides a comprehensive set of tools, prompts, and resources
/// for testing MCP client implementations.
#[derive(Clone)]
pub struct McpTestServer {
    config: Config,
    /// Shared by every session so a tool disabled at runtime is disabled for all.
    tool_router: Arc<RwLock<ToolRouter<Self>>>,
    resource_handler: crate::resources::ResourceHandler,
    log_level: Arc<AtomicU8>,
    /// Background tasks (SEP-2663 tasks extension).
    tasks: TaskManager,
    /// Signs the `requestState` of multi round-trip requests (SEP-2322).
    state_codec: StateCodec,
    /// Change events for open subscriptions.
    hub: NotificationHub,
    skills: SkillSet,
    started_at: Instant,
    /// Cancelled when the server shuts down.
    shutdown: CancellationToken,
    /// Per-session state; every other field is shared by all sessions.
    session: Arc<SessionState>,
}

impl std::fmt::Debug for McpTestServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpTestServer")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl McpTestServer {
    /// Create a new MCP test server with the given configuration.
    #[must_use]
    pub fn new(config: Config) -> Self {
        let state_codec = StateCodec::new(config.request_state_key.as_deref());
        Self {
            config,
            tool_router: Arc::new(RwLock::new(
                Self::tool_router() + Self::protocol_tool_router(),
            )),
            resource_handler: crate::resources::ResourceHandler::new(),
            // Default to Info level (1)
            log_level: Arc::new(AtomicU8::new(1)),
            tasks: TaskManager::new(),
            state_codec,
            hub: NotificationHub::new(),
            skills: SkillSet::new(),
            started_at: Instant::now(),
            shutdown: CancellationToken::new(),
            session: Arc::new(SessionState::default()),
        }
    }

    /// A handle on the same server for one more session: everything is
    /// shared except the session's own subscriptions.
    #[must_use]
    pub fn for_session(&self) -> Self {
        Self {
            session: Arc::new(SessionState::default()),
            ..self.clone()
        }
    }

    /// Build the Streamable HTTP transport configuration.
    fn transport_config(&self) -> StreamableHttpServerConfig {
        let transport = &self.config.transport;
        let config = StreamableHttpServerConfig::default()
            .with_sse_keep_alive(Some(std::time::Duration::from_secs(15)))
            .with_sse_retry(Some(std::time::Duration::from_secs(3)))
            .with_legacy_session_mode(transport.legacy_session_mode)
            .with_json_response(transport.json_response)
            .with_stateless_protocol_metadata_required(transport.strict_protocol_metadata)
            .with_cancellation_token(self.shutdown.child_token());
        // The SDK only accepts loopback hosts by default. This server usually
        // runs in a container reached through some other name, so the check
        // is opt-in.
        let config = if transport.allowed_hosts.is_empty() {
            config.disable_allowed_hosts()
        } else {
            config.with_allowed_hosts(transport.allowed_hosts.iter().cloned())
        };
        if transport.allowed_origins.is_empty() {
            config
        } else {
            config.with_allowed_origins(transport.allowed_origins.iter().cloned())
        }
    }

    /// Build the HTTP application: `/health`, the OAuth mock and `/mcp`.
    pub fn router(&self, public_url: String) -> Router {
        let server = self.clone();
        let streamable_http_service = StreamableHttpService::new(
            move || Ok(server.for_session()),
            Arc::new(LocalSessionManager::default()),
            self.transport_config(),
        );

        // Build protected routes with auth middleware
        let protected_routes = Router::new()
            .route_service("/mcp", streamable_http_service)
            .layer(middleware::from_fn_with_state(
                self.config.clone(),
                auth_middleware,
            ));

        // Build OAuth mock endpoints (public — these ARE the auth provider)
        let oauth_state = crate::oauth::OAuthState::new(public_url);
        let oauth_routes = crate::oauth::oauth_router(oauth_state);

        // Build the main router combining public, OAuth, and protected routes
        Router::new()
            .route("/health", get(health_check))
            .merge(oauth_routes)
            .merge(protected_routes)
            .layer(CorsLayer::permissive())
    }

    /// Run the server, listening on the configured host and port.
    ///
    /// # Errors
    ///
    /// Returns an error if the server fails to bind or encounters a runtime error.
    ///
    /// # Panics
    ///
    /// Panics if the Ctrl+C signal handler cannot be installed.
    pub async fn run(&self) -> anyhow::Result<()> {
        let addr = std::net::SocketAddr::new(self.config.host, self.config.port);
        tracing::info!(%addr, "Starting MCP Test Server");
        let listener = tokio::net::TcpListener::bind(addr).await?;
        self.serve(listener).await
    }

    /// Serve on an already bound listener until Ctrl+C or [`Self::shutdown`].
    ///
    /// Binding the listener yourself (for example on port `0`) means the
    /// address is known, and connectable, before this is awaited.
    ///
    /// # Errors
    ///
    /// Returns an error if the listener's address cannot be read or the
    /// server encounters a runtime error.
    ///
    /// # Panics
    ///
    /// Panics if the Ctrl+C signal handler cannot be installed.
    pub async fn serve(&self, listener: tokio::net::TcpListener) -> anyhow::Result<()> {
        let addr = listener.local_addr()?;
        let app = self.router(format!("http://{addr}"));
        tracing::info!(%addr, "Server listening on Streamable HTTP (/mcp) transport");

        // Setup graceful shutdown
        let shutdown_ct = self.shutdown.clone();
        let shutdown = async move {
            tokio::select! {
                result = tokio::signal::ctrl_c() => {
                    result.expect("Failed to listen for Ctrl+C");
                    tracing::info!("Shutdown signal received, draining connections...");
                    shutdown_ct.cancel();
                }
                () = shutdown_ct.cancelled() => {
                    tracing::info!("Shutdown requested, draining connections...");
                }
            }
        };

        // Run the server with graceful shutdown
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown)
            .await?;

        self.tasks.shutdown();
        tracing::info!("Server shutdown complete");
        Ok(())
    }

    /// Ask a running server to stop: open streams end and [`Self::serve`] returns.
    pub fn shutdown(&self) {
        self.shutdown.cancel();
    }

    /// Get the server configuration.
    #[must_use]
    pub const fn config(&self) -> &Config {
        &self.config
    }

    /// The codec that signs multi round-trip request state.
    pub(crate) const fn state_codec(&self) -> &StateCodec {
        &self.state_codec
    }

    /// A snapshot of the tool router, for a call that outlives the lock.
    fn tools(&self) -> ToolRouter<Self> {
        self.tool_router
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Enable or disable a tool for every client, announcing the change.
    ///
    /// Returns whether the tool's state changed.
    fn set_tool_enabled(&self, name: &'static str, enabled: bool) -> bool {
        let changed = {
            let mut router = self
                .tool_router
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            if enabled {
                router.enable_route(name)
            } else {
                router.disable_route(name)
            }
        };
        if changed {
            self.hub.publish(ServerEvent::ToolsChanged);
        }
        changed
    }

    /// Read the resource that asks for a name before it shows its content.
    fn read_gated_resource(
        &self,
        request: ReadResourceRequestParams,
    ) -> Result<ReadResourceResponse, McpError> {
        const SCOPE: &str = "resources/read:test://mrtr/gated";

        let Some(sealed) = request.request_state else {
            let state = self.state_codec.seal(SCOPE, &request.uri)?;
            let question = InputRequest::Elicitation(mrtr::name_form_request(
                "Who is asking for the gated resource?",
            ));
            return Ok(mrtr::ask(question, state).into());
        };
        self.state_codec.open::<String>(SCOPE, &sealed)?;
        let response = request
            .input_responses
            .and_then(|mut responses| responses.remove(mrtr::ANSWER_KEY))
            .ok_or_else(|| McpError::invalid_params("inputResponses is missing `answer`", None))?;
        let contents = ResourceContents::text(
            format!("Gated content. {}", mrtr::greeting_from_response(&response)),
            request.uri,
        );
        // The content depends on who answered, so it must not be shared.
        Ok(ReadResourceResult::new(vec![contents])
            .with_ttl_ms(0)
            .with_cache_scope(CacheScope::Private)
            .into())
    }

    /// Forward change notifications to a legacy session until it goes away.
    async fn forward_to_session(self, peer: Peer<RoleServer>) {
        let mut events = self.hub.subscribe();
        let mut ticker = tick_interval();
        loop {
            let wake = next_wake(&mut events, &mut ticker, self.shutdown.cancelled()).await;
            if peer.is_transport_closed() {
                return;
            }
            let sent = match wake {
                Wake::Stop => return,
                Wake::Tick => {
                    let mut sent = Ok(());
                    for uri in TICKING_RESOURCES {
                        if sent.is_ok() && self.session.is_subscribed(uri) {
                            sent = peer
                                .notify_resource_updated(ResourceUpdatedNotificationParam::new(
                                    *uri,
                                ))
                                .await;
                        }
                    }
                    sent
                }
                Wake::Event(ServerEvent::ToolsChanged) => peer.notify_tool_list_changed().await,
                Wake::Event(ServerEvent::PromptsChanged) => peer.notify_prompt_list_changed().await,
                Wake::Event(ServerEvent::ResourcesChanged) => {
                    peer.notify_resource_list_changed().await
                }
                Wake::Event(ServerEvent::ResourceUpdated(uri)) => {
                    if self.session.is_subscribed(&uri) {
                        peer.notify_resource_updated(ResourceUpdatedNotificationParam::new(uri))
                            .await
                    } else {
                        Ok(())
                    }
                }
                // Only `subscriptions/listen` streams have a graceful end.
                Wake::Event(ServerEvent::CloseSubscriptions) => Ok(()),
            };
            if let Err(error) = sent {
                tracing::debug!(%error, "session stopped accepting notifications");
                return;
            }
        }
    }
}

/// Tool router implementation for aggregating tools.
#[tool_router]
impl McpTestServer {
    // Math tools

    /// Add two numbers together.
    #[tool(description = "Add two numbers together")]
    async fn add(&self, Parameters(params): Parameters<AddParams>) -> String {
        let result = params.a + params.b;
        result.to_string()
    }

    /// Subtract two numbers.
    #[tool(description = "Subtract second number from first number")]
    async fn subtract(&self, Parameters(params): Parameters<SubtractParams>) -> String {
        let result = params.a - params.b;
        result.to_string()
    }

    /// Multiply two numbers.
    #[tool(description = "Multiply two numbers together")]
    async fn multiply(&self, Parameters(params): Parameters<MultiplyParams>) -> String {
        let result = params.a * params.b;
        result.to_string()
    }

    /// Divide two numbers with zero check.
    #[tool(description = "Divide first number by second number")]
    async fn divide(&self, Parameters(params): Parameters<DivideParams>) -> Result<String, String> {
        if params.b == 0.0 {
            return Err("Division by zero".to_string());
        }
        let result = params.a / params.b;
        Ok(result.to_string())
    }

    // String tools

    /// Echo text back to the caller.
    #[tool(description = "Echo the input text back")]
    async fn echo(&self, Parameters(params): Parameters<EchoParams>) -> String {
        params.text
    }

    /// Concatenate multiple strings.
    #[tool(description = "Concatenate multiple strings together")]
    async fn concat(&self, Parameters(params): Parameters<ConcatParams>) -> String {
        params.strings.join("")
    }

    /// Convert text to uppercase.
    #[tool(description = "Convert text to uppercase")]
    async fn uppercase(&self, Parameters(params): Parameters<UppercaseParams>) -> String {
        params.text.to_uppercase()
    }

    /// Convert text to lowercase.
    #[tool(description = "Convert text to lowercase")]
    async fn lowercase(&self, Parameters(params): Parameters<LowercaseParams>) -> String {
        params.text.to_lowercase()
    }

    /// Reverse a string.
    #[tool(description = "Reverse a string")]
    async fn reverse(&self, Parameters(params): Parameters<ReverseParams>) -> String {
        params.text.chars().rev().collect()
    }

    /// Get the length of a string.
    #[tool(description = "Get the length of a string")]
    async fn length(&self, Parameters(params): Parameters<LengthParams>) -> String {
        params.text.len().to_string()
    }

    // Encoding tools

    /// Parse a JSON string into a value.
    #[tool(description = "Parse a JSON string")]
    async fn json_parse(
        &self,
        Parameters(params): Parameters<JsonParseParams>,
    ) -> Result<String, String> {
        let value: serde_json::Value =
            serde_json::from_str(&params.json).map_err(|e| e.to_string())?;
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())
    }

    /// Convert a value to a JSON string.
    #[tool(description = "Convert a value to JSON string")]
    async fn json_stringify(
        &self,
        Parameters(params): Parameters<JsonStringifyParams>,
    ) -> Result<String, String> {
        serde_json::to_string(&params.value).map_err(|e| e.to_string())
    }

    /// Base64 encode a string.
    #[tool(description = "Base64 encode a string")]
    async fn base64_encode(&self, Parameters(params): Parameters<Base64EncodeParams>) -> String {
        BASE64.encode(params.text.as_bytes())
    }

    /// Base64 decode a string.
    #[tool(description = "Base64 decode a string")]
    async fn base64_decode(
        &self,
        Parameters(params): Parameters<Base64DecodeParams>,
    ) -> Result<String, String> {
        let decoded = BASE64
            .decode(params.encoded.as_bytes())
            .map_err(|e| e.to_string())?;
        String::from_utf8(decoded).map_err(|e| e.to_string())
    }

    /// Generate SHA-256 hash of text.
    #[tool(description = "Generate SHA-256 hash of text")]
    async fn hash_sha256(&self, Parameters(params): Parameters<HashSha256Params>) -> String {
        let mut hasher = Sha256::new();
        hasher.update(params.text.as_bytes());
        hasher
            .finalize()
            .iter()
            .fold(String::with_capacity(64), |mut hex, byte| {
                use std::fmt::Write;
                // Writing to a String cannot fail.
                let _ = write!(hex, "{byte:02x}");
                hex
            })
    }

    // Utility tools

    /// Generate a random number in the specified range.
    #[tool(description = "Generate a random number in range [min, max]")]
    async fn random_number(
        &self,
        Parameters(params): Parameters<RandomNumberParams>,
    ) -> Result<String, String> {
        if params.min > params.max {
            return Err("min must be less than or equal to max".to_string());
        }
        let mut rng = rand::rng();
        let result = rng.random_range(params.min..=params.max);
        Ok(result.to_string())
    }

    /// Generate a random UUID v4.
    #[tool(description = "Generate a random UUID v4")]
    async fn random_uuid(&self, Parameters(_params): Parameters<RandomUuidParams>) -> String {
        let uuid = uuid::Uuid::new_v4();
        uuid.to_string()
    }

    /// Get the current UTC timestamp.
    #[tool(description = "Get the current UTC timestamp")]
    async fn current_time(&self, Parameters(_params): Parameters<CurrentTimeParams>) -> String {
        let now = Utc::now();
        now.to_rfc3339()
    }

    // Testing tools

    /// Sleep for a specified duration.
    #[tool(description = "Sleep for specified milliseconds")]
    async fn sleep(&self, Parameters(params): Parameters<SleepParams>) -> String {
        tokio::time::sleep(tokio::time::Duration::from_millis(params.duration_ms)).await;
        format!("Slept for {}ms", params.duration_ms)
    }

    /// Always returns an error.
    #[tool(description = "Always returns an error")]
    async fn fail(&self, Parameters(_params): Parameters<FailParams>) -> Result<String, String> {
        Err("This tool always fails".to_string())
    }

    /// Returns an error with a custom message.
    #[tool(description = "Returns an error with custom message")]
    async fn fail_with_message(
        &self,
        Parameters(params): Parameters<FailWithMessageParams>,
    ) -> Result<String, String> {
        Err(params.message)
    }

    /// Echo text after a delay.
    #[tool(description = "Echo text after specified delay")]
    async fn slow_echo(&self, Parameters(params): Parameters<SlowEchoParams>) -> String {
        tokio::time::sleep(tokio::time::Duration::from_millis(params.delay_ms)).await;
        params.text
    }

    /// Generate deeply nested JSON data.
    #[tool(description = "Generate deeply nested JSON data")]
    async fn nested_data(
        &self,
        Parameters(params): Parameters<NestedDataParams>,
    ) -> Result<String, String> {
        let data = create_nested(params.depth);
        serde_json::to_string_pretty(&data).map_err(|e| e.to_string())
    }

    /// Generate a large text response.
    #[tool(description = "Generate a large text response")]
    async fn large_response(&self, Parameters(params): Parameters<LargeResponseParams>) -> String {
        let line = "This is a line of text to create a large response.
";
        let lines_needed = params.size_bytes.div_ceil(line.len());
        line.repeat(lines_needed)
    }

    /// Generate random binary data and return as base64.
    #[tool(description = "Generate random binary data as base64")]
    async fn binary_data(&self, Parameters(params): Parameters<BinaryDataParams>) -> String {
        let mut rng = rand::rng();
        let data: Vec<u8> = (0..params.size_bytes).map(|_| rng.random()).collect();
        BASE64.encode(&data)
    }

    /// No-operation tool for testing tool invocation without side effects.
    #[tool(description = "No-op tool that returns immediately")]
    async fn noop(&self) -> String {
        "ok".to_string()
    }

    // Task tools — async long-running operations (MCP Tasks spec)
    //
    // These tools simulate long-running operations. When called as tasks
    // (via `enqueue_task`), they run in the background and clients poll
    // for status and results. The `#[task_handler]` macro on ServerHandler
    // wires up the task lifecycle automatically.

    /// Simulate a slow computation that takes N seconds.
    ///
    /// When invoked as a task, the client can poll for status. The tool
    /// sleeps in 1-second increments, allowing cancellation between ticks.
    #[tool(
        description = "Simulate a slow computation (for task testing). Returns after duration_secs."
    )]
    async fn task_slow_compute(
        &self,
        #[allow(unused)] ct: CancellationToken,
        Parameters(params): Parameters<TaskSlowComputeParams>,
    ) -> String {
        for i in 0..params.duration_secs {
            if ct.is_cancelled() {
                return format!("Cancelled after {i} seconds");
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        format!(
            "Computation complete after {} seconds",
            params.duration_secs
        )
    }

    /// Simulate a cancellable long-running operation.
    ///
    /// Same as `task_slow_compute` but defaults to a longer duration (30s),
    /// designed for testing client-initiated cancellation.
    #[tool(
        description = "Simulate a cancellable long-running operation (for task cancellation testing)."
    )]
    async fn task_cancellable(
        &self,
        #[allow(unused)] ct: CancellationToken,
        Parameters(params): Parameters<TaskCancellableParams>,
    ) -> String {
        for i in 0..params.duration_secs {
            if ct.is_cancelled() {
                return format!("Cancelled after {i} seconds");
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        format!("Operation complete after {} seconds", params.duration_secs)
    }

    /// Start a task that fails after a delay.
    ///
    /// Tests client handling of the `Failed` task status.
    #[tool(description = "Start a task that fails after a delay (for task failure testing).")]
    async fn task_fail(
        &self,
        Parameters(params): Parameters<TaskFailParams>,
    ) -> Result<String, String> {
        tokio::time::sleep(std::time::Duration::from_secs(params.duration_secs)).await;
        Err(params.message)
    }

    // MCP App tools
    //
    // These tools declare `_meta.ui.resourceUri` so MCP Apps-capable hosts
    // (VS Code Insiders, Claude Desktop) fetch and render the interactive HTML
    // from the corresponding `ui://` resource via `resources/read`.
    // The tool itself returns plain text — the host pushes it to the iframe
    // via `ui/notifications/tool-result`.

    /// Interactive button app — host renders `ui://button/app.html`.
    #[tool(
        description = "Returns a single interactive UI button (tests single UI resource rendering)",
        meta = ui_meta("ui://button/app.html", "both")
    )]
    async fn ui_resource_button(
        &self,
        Parameters(_params): Parameters<UiResourceButtonParams>,
    ) -> String {
        "Button UI ready. Click the button to call the echo tool.".to_string()
    }

    /// Interactive form app — host renders `ui://form/app.html`.
    #[tool(
        description = "Returns a single interactive UI form (tests single UI resource rendering)",
        meta = ui_meta("ui://form/app.html", "both")
    )]
    async fn ui_resource_form(
        &self,
        Parameters(_params): Parameters<UiResourceFormParams>,
    ) -> String {
        "Form UI ready. Fill in the form and submit to call the concat tool.".to_string()
    }

    /// Interactive carousel app — host renders `ui://carousel/app.html`.
    #[tool(
        description = "Returns 3 interactive UI cards (tests multi-resource carousel rendering)",
        meta = ui_meta("ui://carousel/app.html", "both")
    )]
    async fn ui_resource_carousel(
        &self,
        Parameters(_params): Parameters<UiResourceCarouselParams>,
    ) -> String {
        "Carousel UI ready. 3 interactive cards loaded. Click a card to call the echo tool."
            .to_string()
    }

    /// Internal-only UI tool — hidden from the LLM, only callable from the iframe.
    ///
    /// Tests client-side tool filtering based on `_meta.ui.visibility: "app"`.
    #[tool(
        description = "Internal tool only callable from a UI iframe (tests app-only visibility filtering)",
        meta = ui_meta("ui://internal_only/app.html", "app")
    )]
    async fn ui_internal_only(
        &self,
        Parameters(_params): Parameters<UiInternalOnlyParams>,
    ) -> String {
        serde_json::json!({
            "status": "ok",
            "message": "Internal-only tool called successfully",
            "visibility": "app"
        })
        .to_string()
    }

    // Rich MCP App tools — complex interactive UIs with CDN library fallbacks

    /// Dashboard with Chart.js charts and tool call metrics.
    #[tool(
        description = "Interactive dashboard with Chart.js charts and tool call metrics (MCP App)",
        meta = ui_meta("ui://dashboard/app.html", "both")
    )]
    async fn ui_resource_dashboard(
        &self,
        Parameters(_params): Parameters<UiResourceDashboardParams>,
    ) -> String {
        "Dashboard UI ready. Calls add and current_time tools for live metrics.".to_string()
    }

    /// Filterable, sortable data table of the server's tool registry.
    #[tool(
        description = "Filterable tool registry table with Tabulator.js and vanilla fallback (MCP App)",
        meta = ui_meta("ui://data_table/app.html", "both")
    )]
    async fn ui_resource_data_table(
        &self,
        Parameters(_params): Parameters<UiResourceDataTableParams>,
    ) -> String {
        "Data table UI ready. Uses Tabulator (CDN) with vanilla table fallback.".to_string()
    }

    /// Interactive ETL pipeline visualizer.
    #[tool(
        description = "Interactive ETL pipeline visualizer with stage-by-stage execution (MCP App)",
        meta = ui_meta("ui://pipeline/app.html", "both")
    )]
    async fn ui_resource_pipeline(
        &self,
        Parameters(_params): Parameters<UiResourcePipelineParams>,
    ) -> String {
        "Pipeline UI ready. Run the pipeline to execute all stages sequentially.".to_string()
    }
}

#[expect(
    deprecated,
    reason = "logging is deprecated by SEP-2577 but still served to clients on older protocol versions"
)]
#[expect(
    clippy::unused_async_trait_impl,
    reason = "the SDK declares these handlers async; `async fn` reads better than `future::ready`"
)]
impl ServerHandler for McpTestServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_tool_list_changed()
                .enable_prompts()
                .enable_prompts_list_changed()
                .enable_resources()
                .enable_resources_list_changed()
                .enable_resources_subscribe()
                .enable_logging()
                .enable_completions()
                .enable_extensions_with({
                    let mut ext = ExtensionCapabilities::new();
                    ext.insert(
                        "io.modelcontextprotocol/ui".to_string(),
                        serde_json::Map::new(),
                    );
                    ext
                })
                .enable_tasks()
                .enable_skills_with_directory_read()
                .build(),
        )
        .with_server_info(
            Implementation::new("mcp-test-server", env!("CARGO_PKG_VERSION"))
                .with_title("MCP Test Server")
                .with_description(
                    "Comprehensive MCP test server for validating client implementations.",
                )
                .with_icons(vec![
                    Icon::new(crate::icons::SERVER_ICON_SVG)
                        .with_mime_type("image/svg+xml")
                        .with_sizes(vec!["any".to_string()]),
                ])
                .with_website_url("https://github.com/nazq/test_mcp_servers"),
        )
        .with_instructions(
            "A comprehensive MCP test server providing tools, prompts, and resources \
             for testing MCP client implementations.",
        )
    }

    /// Every protocol revision the SDK knows is served, from `2024-11-05`
    /// (`initialize` handshake) to `2026-07-28` (`server/discover`).
    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(ProtocolVersion::KNOWN_VERSIONS)
    }

    // Tools

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        // A client that declared the tasks extension gets a task handle for
        // the long-running tools; everyone else gets the result inline.
        let client_supports_tasks = context
            .client_capabilities()
            .is_some_and(|capabilities| capabilities.supports_tasks());
        if client_supports_tasks
            && let Some(tool) = TaskTool::parse(&request.name, request.arguments.clone())?
        {
            let task = tool.spawn(&self.tasks);
            return Ok(CreateTaskResult::new(task).into());
        }

        let router = self.tools();
        router
            .call(ToolCallContext::new(self, request, context))
            .await
    }

    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        reject_cursor(request.as_ref())?;
        Ok(ListToolsResult::with_all_items(self.tools().list_all())
            .with_ttl_ms(TOOL_LIST_TTL_MS)
            .with_cache_scope(CacheScope::Public))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tool_router
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .cloned()
    }

    // Tasks (SEP-2663)

    async fn get_task(
        &self,
        request: GetTaskParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetTaskResult, McpError> {
        Ok(GetTaskResult::new(self.tasks.get_task(&request.task_id)?))
    }

    async fn update_task(
        &self,
        request: UpdateTaskParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<(), McpError> {
        self.tasks
            .update_task(&request.task_id, request.input_responses)
    }

    async fn cancel_task(
        &self,
        request: CancelTaskParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<(), McpError> {
        self.tasks.cancel_task(&request.task_id)
    }

    // Prompts

    async fn list_prompts(
        &self,
        request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, McpError> {
        reject_cursor(request.as_ref())?;
        Ok(
            ListPromptsResult::with_all_items(crate::prompts::templates::get_all_prompts())
                .with_ttl_ms(PROMPT_LIST_TTL_MS)
                .with_cache_scope(CacheScope::Public),
        )
    }

    async fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, McpError> {
        self.get_prompt_impl(request)
    }

    // Resources

    async fn list_resources(
        &self,
        request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        let mut result = self.resource_handler.list_resources(request.as_ref())?;
        result.resources.push(
            Resource::new(GATED_RESOURCE_URI, "gated")
                .with_title("Gated Resource")
                .with_description(
                    "Asks who is reading before it returns its content (multi round-trip read)",
                )
                .with_mime_type("text/plain"),
        );
        result.resources.extend(self.skills.resources());
        Ok(result)
    }

    async fn list_resource_templates(
        &self,
        request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, McpError> {
        self.resource_handler
            .list_resource_templates(request.as_ref())
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        if request.uri == GATED_RESOURCE_URI {
            return self.read_gated_resource(request);
        }
        if let Some(result) = self.skills.read(&request.uri, self.started_at.elapsed()) {
            return Ok(result.into());
        }
        self.resource_handler
            .read_resource(&request)
            .map(Into::into)
    }

    // Subscriptions

    /// Protocol `2026-07-28`: which of the requested notifications this
    /// server will deliver on a `subscriptions/listen` stream.
    fn accepted_subscription_filter(
        &self,
        requested: &SubscriptionFilter,
    ) -> Option<SubscriptionFilter> {
        let mut accepted = requested.supported_by(&self.get_info().capabilities);
        accepted.resource_subscriptions = accepted
            .resource_subscriptions
            .map(|uris| {
                uris.into_iter()
                    .filter(|uri| crate::resources::is_subscribable(uri))
                    .collect::<Vec<_>>()
            })
            .filter(|uris| !uris.is_empty());
        Some(accepted)
    }

    /// Protocol `2026-07-28`: deliver notifications on one open
    /// `subscriptions/listen` stream until the client cancels it, the server
    /// shuts down, or `close_subscriptions` ends it gracefully.
    async fn listen(&self, context: SubscriptionContext) -> Result<(), McpError> {
        let accepted = context.accepted().clone();
        let watches = |uri: &str| {
            accepted
                .resource_subscriptions
                .as_ref()
                .is_some_and(|uris| uris.iter().any(|watched| watched == uri))
        };
        let sink = context.sink();
        let mut events = self.hub.subscribe();
        let mut ticker = tick_interval();

        loop {
            let stop = async {
                tokio::select! {
                    () = context.cancelled() => {}
                    () = self.shutdown.cancelled() => {}
                }
            };
            let sent = match next_wake(&mut events, &mut ticker, stop).await {
                Wake::Stop | Wake::Event(ServerEvent::CloseSubscriptions) => return Ok(()),
                Wake::Tick => {
                    let mut sent = Ok(());
                    for uri in TICKING_RESOURCES {
                        if sent.is_ok() && watches(uri) {
                            sent = sink.notify_resource_updated(*uri).await;
                        }
                    }
                    sent
                }
                Wake::Event(ServerEvent::ToolsChanged) if accepted.tools_list_changed.is_some() => {
                    sink.notify_tool_list_changed().await
                }
                Wake::Event(ServerEvent::PromptsChanged)
                    if accepted.prompts_list_changed.is_some() =>
                {
                    sink.notify_prompt_list_changed().await
                }
                Wake::Event(ServerEvent::ResourcesChanged)
                    if accepted.resources_list_changed.is_some() =>
                {
                    sink.notify_resource_list_changed().await
                }
                Wake::Event(ServerEvent::ResourceUpdated(uri)) if watches(&uri) => {
                    sink.notify_resource_updated(uri).await
                }
                // Not something this subscription asked for.
                Wake::Event(_) => Ok(()),
            };
            if let Err(error) = sent {
                tracing::debug!(%error, "subscription stopped accepting notifications");
                return Ok(());
            }
        }
    }

    /// Legacy protocols: remember the subscription for this session.
    async fn subscribe(
        &self,
        request: SubscribeRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<(), McpError> {
        self.resource_handler.subscribe(&request)?;
        self.session
            .subscriptions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(request.uri);
        Ok(())
    }

    /// Legacy protocols: forget the subscription for this session.
    async fn unsubscribe(
        &self,
        request: UnsubscribeRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<(), McpError> {
        self.resource_handler.unsubscribe(&request)?;
        self.session
            .subscriptions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&request.uri);
        Ok(())
    }

    /// Legacy protocols: once the handshake is done, start pushing change
    /// notifications to the session.
    async fn on_initialized(&self, context: NotificationContext<RoleServer>) {
        tracing::info!("client initialized");
        // Without sessions the connection ends with this notification, so
        // there is nobody to push to.
        if !self.config.transport.legacy_session_mode {
            return;
        }
        if !self.session.forwarding.swap(true, Ordering::SeqCst) {
            tokio::spawn(self.clone().forward_to_session(context.peer));
        }
    }

    // Skills (SEP-2640)

    async fn list_skills(
        &self,
        request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListSkillsResult, McpError> {
        reject_cursor(request.as_ref())?;
        Ok(self.skills.list())
    }

    async fn get_skill(
        &self,
        request: GetSkillRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetSkillResult, McpError> {
        self.skills.get(&request.uri)
    }

    async fn read_resource_directory(
        &self,
        request: ReadResourceDirectoryRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceDirectoryResult, McpError> {
        if request.cursor.is_some() {
            return Err(McpError::invalid_params(
                "this server did not issue a cursor",
                None,
            ));
        }
        self.skills.read_directory(&request.uri)
    }

    // Completions and logging

    async fn complete(
        &self,
        request: CompleteRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CompleteResult, McpError> {
        // Provide completions based on the reference type and argument
        let values: Vec<String> = match &request.r#ref {
            Reference::Prompt(prompt_ref) => {
                // For prompt arguments, provide completions based on the prompt name and argument
                match (prompt_ref.name.as_str(), request.argument.name.as_str()) {
                    ("greeting", "name") => {
                        vec![
                            "Alice".into(),
                            "Bob".into(),
                            "Charlie".into(),
                            "World".into(),
                        ]
                    }
                    ("code_review", "language") => {
                        vec![
                            "rust".into(),
                            "python".into(),
                            "javascript".into(),
                            "typescript".into(),
                            "go".into(),
                        ]
                    }
                    ("translate", "language") => {
                        vec![
                            "Spanish".into(),
                            "French".into(),
                            "German".into(),
                            "Japanese".into(),
                            "Chinese".into(),
                        ]
                    }
                    _ => vec![],
                }
            }
            Reference::Resource(resource_ref) => {
                // For resource URIs, provide some example paths
                if resource_ref.uri.starts_with("test://files/") {
                    vec![
                        "example.txt".into(),
                        "data.json".into(),
                        "config.yaml".into(),
                    ]
                } else {
                    vec![]
                }
            }
            // A reference kind added by a later protocol revision.
            _ => vec![],
        };

        // Filter values based on the argument value prefix if provided
        let filtered: Vec<String> = if request.argument.value.is_empty() {
            values
        } else {
            let prefix = &request.argument.value;
            values
                .into_iter()
                .filter(|v| v.starts_with(prefix))
                .collect()
        };

        Ok(CompleteResult::new(CompletionInfo::new(filtered).map_err(
            |e| McpError::new(rmcp::model::ErrorCode::INTERNAL_ERROR, e, None),
        )?))
    }

    async fn set_level(
        &self,
        request: rmcp::model::SetLevelRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<(), McpError> {
        // Map LoggingLevel to u8 for atomic storage
        let level = match request.level {
            rmcp::model::LoggingLevel::Debug => 0,
            rmcp::model::LoggingLevel::Info => 1,
            rmcp::model::LoggingLevel::Notice => 2,
            rmcp::model::LoggingLevel::Warning => 3,
            rmcp::model::LoggingLevel::Error => 4,
            rmcp::model::LoggingLevel::Critical => 5,
            rmcp::model::LoggingLevel::Alert => 6,
            rmcp::model::LoggingLevel::Emergency => 7,
        };

        self.log_level.store(level, Ordering::SeqCst);
        tracing::info!("Log level set to {:?}", request.level);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Helper to create test server
    fn test_server() -> McpTestServer {
        McpTestServer::new(Config::default())
    }

    // =============================================================================
    // MATH TOOL TESTS
    // =============================================================================

    #[tokio::test]
    async fn test_add() {
        let server = test_server();
        let result = server.add(Parameters(AddParams { a: 1.5, b: 2.5 })).await;
        assert_eq!(result, "4");
    }

    #[tokio::test]
    async fn test_subtract() {
        let server = test_server();
        let result = server
            .subtract(Parameters(SubtractParams { a: 10.0, b: 3.0 }))
            .await;
        assert_eq!(result, "7");
    }

    #[tokio::test]
    async fn test_multiply() {
        let server = test_server();
        let result = server
            .multiply(Parameters(MultiplyParams { a: 4.0, b: 5.0 }))
            .await;
        assert_eq!(result, "20");
    }

    #[tokio::test]
    async fn test_divide() {
        let server = test_server();
        let result = server
            .divide(Parameters(DivideParams { a: 20.0, b: 4.0 }))
            .await
            .unwrap();
        assert_eq!(result, "5");
    }

    #[tokio::test]
    async fn test_divide_by_zero() {
        let server = test_server();
        let result = server
            .divide(Parameters(DivideParams { a: 10.0, b: 0.0 }))
            .await;
        assert!(result.is_err());
        assert_eq!(result.unwrap_err(), "Division by zero");
    }

    // =============================================================================
    // STRING TOOL TESTS
    // =============================================================================

    #[tokio::test]
    async fn test_echo() {
        let server = test_server();
        let result = server
            .echo(Parameters(EchoParams {
                text: "hello".to_string(),
            }))
            .await;
        assert_eq!(result, "hello");
    }

    #[tokio::test]
    async fn test_concat() {
        let server = test_server();
        let result = server
            .concat(Parameters(ConcatParams {
                strings: vec!["a".to_string(), "b".to_string(), "c".to_string()],
            }))
            .await;
        assert_eq!(result, "abc");
    }

    #[tokio::test]
    async fn test_uppercase() {
        let server = test_server();
        let result = server
            .uppercase(Parameters(UppercaseParams {
                text: "hello".to_string(),
            }))
            .await;
        assert_eq!(result, "HELLO");
    }

    #[tokio::test]
    async fn test_lowercase() {
        let server = test_server();
        let result = server
            .lowercase(Parameters(LowercaseParams {
                text: "HELLO".to_string(),
            }))
            .await;
        assert_eq!(result, "hello");
    }

    #[tokio::test]
    async fn test_reverse() {
        let server = test_server();
        let result = server
            .reverse(Parameters(ReverseParams {
                text: "abc".to_string(),
            }))
            .await;
        assert_eq!(result, "cba");
    }

    #[tokio::test]
    async fn test_length() {
        let server = test_server();
        let result = server
            .length(Parameters(LengthParams {
                text: "hello".to_string(),
            }))
            .await;
        assert_eq!(result, "5");
    }

    // =============================================================================
    // ENCODING TOOL TESTS
    // =============================================================================

    #[tokio::test]
    async fn test_json_parse() {
        let server = test_server();
        let result = server
            .json_parse(Parameters(JsonParseParams {
                json: r#"{"key": "value"}"#.to_string(),
            }))
            .await
            .unwrap();
        assert!(result.contains("key"));
        assert!(result.contains("value"));
    }

    #[tokio::test]
    async fn test_json_parse_invalid() {
        let server = test_server();
        let result = server
            .json_parse(Parameters(JsonParseParams {
                json: "not valid json".to_string(),
            }))
            .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_json_stringify() {
        let server = test_server();
        let result = server
            .json_stringify(Parameters(JsonStringifyParams {
                value: serde_json::json!({"foo": "bar"}),
            }))
            .await
            .unwrap();
        assert!(result.contains("foo"));
        assert!(result.contains("bar"));
    }

    #[tokio::test]
    async fn test_base64_encode() {
        let server = test_server();
        let result = server
            .base64_encode(Parameters(Base64EncodeParams {
                text: "hello".to_string(),
            }))
            .await;
        assert_eq!(result, "aGVsbG8=");
    }

    #[tokio::test]
    async fn test_base64_decode() {
        let server = test_server();
        let result = server
            .base64_decode(Parameters(Base64DecodeParams {
                encoded: "aGVsbG8=".to_string(),
            }))
            .await
            .unwrap();
        assert_eq!(result, "hello");
    }

    #[tokio::test]
    async fn test_base64_decode_invalid() {
        let server = test_server();
        let result = server
            .base64_decode(Parameters(Base64DecodeParams {
                encoded: "not valid base64!!!".to_string(),
            }))
            .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_hash_sha256() {
        let server = test_server();
        let result = server
            .hash_sha256(Parameters(HashSha256Params {
                text: "hello".to_string(),
            }))
            .await;
        // SHA256 of "hello"
        assert_eq!(
            result,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    // =============================================================================
    // UTILITY TOOL TESTS
    // =============================================================================

    #[tokio::test]
    async fn test_random_number() {
        let server = test_server();
        let result = server
            .random_number(Parameters(RandomNumberParams { min: 1, max: 10 }))
            .await
            .unwrap();
        let num: i64 = result.parse().unwrap();
        assert!((1..=10).contains(&num));
    }

    #[tokio::test]
    async fn test_random_number_invalid_range() {
        let server = test_server();
        let result = server
            .random_number(Parameters(RandomNumberParams { min: 10, max: 1 }))
            .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_random_uuid() {
        let server = test_server();
        let result = server.random_uuid(Parameters(RandomUuidParams {})).await;
        // UUID format check
        assert_eq!(result.len(), 36);
        assert_eq!(result.chars().filter(|c| *c == '-').count(), 4);
    }

    #[tokio::test]
    async fn test_current_time() {
        let server = test_server();
        let result = server.current_time(Parameters(CurrentTimeParams {})).await;
        // Should be valid RFC3339
        assert!(result.contains('T'));
    }

    // =============================================================================
    // TESTING TOOL TESTS
    // =============================================================================

    #[tokio::test]
    async fn test_sleep() {
        let server = test_server();
        let start = std::time::Instant::now();
        let result = server
            .sleep(Parameters(SleepParams { duration_ms: 50 }))
            .await;
        let elapsed = start.elapsed();
        assert!(elapsed.as_millis() >= 50);
        assert!(result.contains("50"));
    }

    #[tokio::test]
    async fn test_fail() {
        let server = test_server();
        let result = server.fail(Parameters(FailParams {})).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("always fails"));
    }

    #[tokio::test]
    async fn test_fail_with_message() {
        let server = test_server();
        let result = server
            .fail_with_message(Parameters(FailWithMessageParams {
                message: "custom error".to_string(),
            }))
            .await;
        assert!(result.is_err());
        assert_eq!(result.unwrap_err(), "custom error");
    }

    #[tokio::test]
    async fn test_slow_echo() {
        let server = test_server();
        let start = std::time::Instant::now();
        let result = server
            .slow_echo(Parameters(SlowEchoParams {
                text: "hello".to_string(),
                delay_ms: 50,
            }))
            .await;
        let elapsed = start.elapsed();
        assert!(elapsed.as_millis() >= 50);
        assert_eq!(result, "hello");
    }

    #[tokio::test]
    async fn test_nested_data() {
        let server = test_server();
        let result = server
            .nested_data(Parameters(NestedDataParams { depth: 3 }))
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(parsed["level"], 3);
        assert_eq!(parsed["nested"]["level"], 2);
        assert_eq!(parsed["nested"]["nested"]["level"], 1);
    }

    #[tokio::test]
    async fn test_large_response() {
        let server = test_server();
        let result = server
            .large_response(Parameters(LargeResponseParams { size_bytes: 1000 }))
            .await;
        assert!(result.len() >= 1000);
    }

    #[tokio::test]
    async fn test_binary_data() {
        use base64::{Engine, engine::general_purpose::STANDARD as BASE64};

        let server = test_server();
        let result = server
            .binary_data(Parameters(BinaryDataParams { size_bytes: 100 }))
            .await;
        // Should be valid base64
        let decoded = BASE64.decode(&result).unwrap();
        assert_eq!(decoded.len(), 100);
    }

    // =============================================================================
    // SERVER INFO TESTS
    // =============================================================================

    #[test]
    fn test_server_info() {
        let server = test_server();
        let info = server.get_info();

        assert_eq!(info.server_info.name, "mcp-test-server");
        assert!(info.capabilities.tools.is_some());
        assert!(info.capabilities.resources.is_some());
        assert!(info.capabilities.prompts.is_some());
        assert!(info.capabilities.logging.is_some());
        assert!(info.capabilities.completions.is_some());
    }

    #[test]
    fn test_server_advertises_ui_extension() {
        let server = test_server();
        let info = server.get_info();
        let extensions = info
            .capabilities
            .extensions
            .as_ref()
            .expect("extensions should be Some");
        assert!(
            extensions.contains_key("io.modelcontextprotocol/ui"),
            "should advertise io.modelcontextprotocol/ui extension"
        );
    }

    #[test]
    fn test_config_accessor() {
        let config = Config::default();
        let server = McpTestServer::new(config.clone());
        assert_eq!(server.config().port, config.port);
    }

    // =============================================================================
    // HELPER FUNCTION TESTS
    // =============================================================================

    #[test]
    fn test_create_nested() {
        let nested = create_nested(0);
        assert_eq!(nested, "leaf");

        let nested = create_nested(2);
        assert_eq!(nested["level"], 2);
        assert_eq!(nested["nested"]["level"], 1);
        assert_eq!(nested["nested"]["nested"], "leaf");
    }

    // =============================================================================
    // UI RESOURCE TOOL TESTS
    // =============================================================================

    #[tokio::test]
    async fn test_ui_resource_button() {
        let server = test_server();
        let result = server
            .ui_resource_button(Parameters(UiResourceButtonParams {}))
            .await;
        assert!(result.contains("Button UI ready"));
    }

    #[tokio::test]
    async fn test_ui_resource_form() {
        let server = test_server();
        let result = server
            .ui_resource_form(Parameters(UiResourceFormParams {}))
            .await;
        assert!(result.contains("Form UI ready"));
    }

    #[tokio::test]
    async fn test_ui_resource_carousel() {
        let server = test_server();
        let result = server
            .ui_resource_carousel(Parameters(UiResourceCarouselParams {}))
            .await;
        assert!(result.contains("Carousel UI ready"));
    }

    #[tokio::test]
    async fn test_ui_internal_only() {
        let server = test_server();
        let result = server
            .ui_internal_only(Parameters(UiInternalOnlyParams {}))
            .await;
        let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(parsed["status"], "ok");
        assert_eq!(parsed["visibility"], "app");
    }

    // =============================================================================
    // TASK TOOL TESTS
    // =============================================================================

    #[tokio::test]
    async fn test_task_slow_compute() {
        let server = test_server();
        let ct = CancellationToken::new();
        let result = server
            .task_slow_compute(ct, Parameters(TaskSlowComputeParams { duration_secs: 1 }))
            .await;
        assert!(result.contains("Computation complete"));
        assert!(result.contains("1 seconds"));
    }

    #[tokio::test]
    async fn test_task_slow_compute_cancelled() {
        let server = test_server();
        let ct = CancellationToken::new();
        ct.cancel(); // pre-cancel
        let result = server
            .task_slow_compute(ct, Parameters(TaskSlowComputeParams { duration_secs: 60 }))
            .await;
        assert!(result.contains("Cancelled"));
    }

    #[tokio::test]
    async fn test_task_cancellable() {
        let server = test_server();
        let ct = CancellationToken::new();
        let result = server
            .task_cancellable(ct, Parameters(TaskCancellableParams { duration_secs: 1 }))
            .await;
        assert!(result.contains("Operation complete"));
    }

    #[tokio::test]
    async fn test_task_cancellable_cancelled() {
        let server = test_server();
        let ct = CancellationToken::new();
        ct.cancel();
        let result = server
            .task_cancellable(ct, Parameters(TaskCancellableParams { duration_secs: 60 }))
            .await;
        assert!(result.contains("Cancelled"));
    }

    #[tokio::test]
    async fn test_task_fail() {
        let server = test_server();
        let result = server
            .task_fail(Parameters(TaskFailParams {
                duration_secs: 0,
                message: "boom".to_string(),
            }))
            .await;
        assert!(result.is_err());
        assert_eq!(result.unwrap_err(), "boom");
    }

    #[test]
    fn test_server_advertises_tasks_capability() {
        let server = test_server();
        let info = server.get_info();
        assert!(
            info.capabilities.supports_tasks(),
            "should advertise tasks capability"
        );
    }
}
