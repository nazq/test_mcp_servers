//! Tools that each exercise one protocol capability.
//!
//! They live in their own router so the capability they demonstrate is easy
//! to find; [`McpTestServer::new`] merges it with the general purpose tools.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use rmcp::{
    ErrorData as McpError,
    handler::server::{
        tool::{InputResponses as ToolInputResponses, RequestState},
        wrapper::{Json, Parameters},
    },
    model::{
        Annotations, CallToolResponse, CallToolResult, ContentBlock, InputRequest, InputRequests,
        InputRequiredResult, JsonObject, ProgressNotificationParam, ProtocolVersion, Resource,
        ResourceContents, Role, TextContent,
    },
    service::{ElicitationError, RequestContext, RoleServer},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::McpTestServer;
use crate::{
    mrtr::{self, ANSWER_KEY},
    notifications::ServerEvent,
    tools::{
        protocol::{
            CloseSubscriptionsParams, ElicitFormParams, ElicitUrlParams, ListItem, ListKind,
            MrtrMultiRequestParams, MrtrMultiRoundParams, MrtrStateOnlyParams, MultiContentParams,
            NotifyListChangedParams, ProgressStepsParams, RegionEchoParams, RequestInfo,
            RequestInfoParams, SetToggleTargetEnabledParams, StructuredListParams,
            StructuredScalarParams, StructuredWeatherParams, ToggleTargetParams,
            TouchResourceParams, WeatherReport,
        },
        testing::TaskInputParams,
    },
};

/// Name of the one tool that can be switched off at runtime.
pub(super) const TOGGLE_TARGET: &str = "toggle_target";

/// Most rounds a multi round-trip tool will run.
const MAX_ROUNDS: u8 = 5;

/// How long a legacy client has to answer a server-initiated elicitation.
const LEGACY_ELICITATION_TIMEOUT: Duration = Duration::from_secs(120);

/// Answer to the form a legacy client is sent by `elicit_form`.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
struct NameAnswer {
    /// Who should be greeted
    name: String,
}
rmcp::elicit_safe!(NameAnswer);

/// Progress of `mrtr_multi_round`, carried in the signed request state.
#[derive(Debug, Serialize, Deserialize)]
struct MultiRoundState {
    total: u8,
    answers: Vec<String>,
}

/// Progress of `mrtr_state_only`, carried in the signed request state.
#[derive(Debug, Serialize, Deserialize)]
struct StateOnlyProgress {
    total: u8,
    completed: u8,
}

/// Whether the request is served under the `2026-07-28` lifecycle, where the
/// server may not send requests to the client and asks through
/// `InputRequiredResult` instead.
fn uses_input_required(context: &RequestContext<RoleServer>) -> bool {
    context
        .protocol_version()
        .is_some_and(|version| version >= ProtocolVersion::V_2026_07_28)
}

fn text(text: impl Into<String>) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(text)])
}

fn error_text(text: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(text)])
}

/// The response the client gave to the single question a tool asked.
fn answer(responses: Option<rmcp::model::InputResponses>) -> Result<serde_json::Value, McpError> {
    responses
        .and_then(|mut responses| responses.remove(ANSWER_KEY))
        .ok_or_else(|| {
            McpError::invalid_params(
                format!("inputResponses is missing the `{ANSWER_KEY}` response"),
                None,
            )
        })
}

fn validate_rounds(rounds: u8) -> Result<(), McpError> {
    if (1..=MAX_ROUNDS).contains(&rounds) {
        Ok(())
    } else {
        Err(McpError::invalid_params(
            format!("rounds must be between 1 and {MAX_ROUNDS}"),
            None,
        ))
    }
}

/// Input schema of `region_echo`.
///
/// Written by hand because `region` carries the `x-mcp-header` annotation
/// (SEP-2243): a client mirrors the argument into the `Mcp-Param-Region` HTTP
/// header, and the transport rejects a request whose header and body disagree.
fn region_echo_schema() -> Arc<JsonObject> {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "region": {
                "type": "string",
                "description": "Region to echo; mirrored into the Mcp-Param-Region HTTP header",
                "x-mcp-header": "Region"
            }
        },
        "required": ["region"]
    });
    let serde_json::Value::Object(schema) = schema else {
        unreachable!("the schema literal is an object")
    };
    Arc::new(schema)
}

/// A one-sample 8 kHz mono WAV file, base64 encoded.
fn silent_wav_base64() -> String {
    let mut wav = Vec::with_capacity(46);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&38_u32.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1_u16.to_le_bytes()); // mono
    wav.extend_from_slice(&8_000_u32.to_le_bytes()); // sample rate
    wav.extend_from_slice(&16_000_u32.to_le_bytes()); // byte rate
    wav.extend_from_slice(&2_u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16_u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&2_u32.to_le_bytes());
    wav.extend_from_slice(&0_i16.to_le_bytes());
    BASE64.encode(wav)
}

#[tool_router(router = protocol_tool_router, vis = "pub(super)")]
impl McpTestServer {
    // Elicitation and multi round-trip requests

    /// Ask the user for a name, whichever way the negotiated protocol allows.
    #[tool(
        description = "Ask the user for their name with a form elicitation. On protocol 2026-07-28 the question is returned as an input request (multi round-trip); on older versions it is sent as an elicitation/create request, which needs a session.",
        annotations(title = "Elicit a form", read_only_hint = true)
    )]
    async fn elicit_form(
        &self,
        Parameters(params): Parameters<ElicitFormParams>,
        RequestState(request_state): RequestState,
        ToolInputResponses(responses): ToolInputResponses,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        const SCOPE: &str = "tools/call:elicit_form";

        if !uses_input_required(&context) {
            let greeting = match context
                .peer
                .elicit_with_timeout::<NameAnswer>(params.message, Some(LEGACY_ELICITATION_TIMEOUT))
                .await
            {
                Ok(Some(answer)) => format!("Hello, {}!", answer.name),
                Ok(None) | Err(ElicitationError::NoContent) => {
                    "The form was accepted without a name.".to_owned()
                }
                Err(ElicitationError::UserDeclined) => {
                    "The request for a name was declined.".to_owned()
                }
                Err(ElicitationError::UserCancelled) => {
                    "The request for a name was cancelled.".to_owned()
                }
                Err(error) => return Ok(error_text(format!("Elicitation failed: {error}")).into()),
            };
            return Ok(text(greeting).into());
        }

        let Some(sealed) = request_state else {
            let state = self.state_codec.seal(SCOPE, &params.message)?;
            let request = InputRequest::Elicitation(mrtr::name_form_request(&params.message));
            return Ok(mrtr::ask(request, state).into());
        };
        self.state_codec.open::<String>(SCOPE, &sealed)?;
        let response = answer(responses)?;
        Ok(text(mrtr::greeting_from_response(&response)).into())
    }

    /// Send the user to a URL, whichever way the negotiated protocol allows.
    #[tool(
        description = "Ask the user to visit a URL with a URL elicitation, as an input request on protocol 2026-07-28 and as an elicitation/create request on older versions.",
        annotations(
            title = "Elicit a URL visit",
            read_only_hint = true,
            open_world_hint = true
        )
    )]
    async fn elicit_url(
        &self,
        Parameters(params): Parameters<ElicitUrlParams>,
        RequestState(request_state): RequestState,
        ToolInputResponses(responses): ToolInputResponses,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        const SCOPE: &str = "tools/call:elicit_url";
        const MESSAGE: &str = "Open the link to continue.";

        let url = url::Url::parse(&params.url).map_err(|error| {
            McpError::invalid_params(format!("url is not valid: {error}"), None)
        })?;
        let elicitation_id = uuid::Uuid::new_v4().to_string();

        if !uses_input_required(&context) {
            let outcome = context
                .peer
                .elicit_url_with_timeout(
                    MESSAGE,
                    url,
                    elicitation_id,
                    Some(LEGACY_ELICITATION_TIMEOUT),
                )
                .await;
            return Ok(match outcome {
                Ok(action) => text(format!(
                    "URL elicitation finished with action: {}",
                    serde_json::to_value(action)
                        .ok()
                        .and_then(|value| value.as_str().map(str::to_owned))
                        .unwrap_or_default()
                )),
                Err(error) => error_text(format!("Elicitation failed: {error}")),
            }
            .into());
        }

        let Some(sealed) = request_state else {
            let state = self.state_codec.seal(SCOPE, &elicitation_id)?;
            let request = InputRequest::Elicitation(mrtr::url_request(
                MESSAGE,
                url.as_str(),
                &elicitation_id,
            ));
            return Ok(mrtr::ask(request, state).into());
        };
        self.state_codec.open::<String>(SCOPE, &sealed)?;
        let response = answer(responses)?;
        Ok(text(format!(
            "URL elicitation finished with action: {}",
            mrtr::response_action(&response)
        ))
        .into())
    }

    /// Ask one question per round, carrying the answers in the request state.
    #[tool(
        description = "Multi round-trip request with several rounds: asks one question per round and keeps the answers collected so far in a signed requestState. Requires protocol 2026-07-28.",
        annotations(title = "Multi-round input", read_only_hint = true)
    )]
    async fn mrtr_multi_round(
        &self,
        Parameters(params): Parameters<MrtrMultiRoundParams>,
        RequestState(request_state): RequestState,
        ToolInputResponses(responses): ToolInputResponses,
    ) -> Result<CallToolResponse, McpError> {
        const SCOPE: &str = "tools/call:mrtr_multi_round";

        let state = match request_state {
            None => {
                validate_rounds(params.rounds)?;
                MultiRoundState {
                    total: params.rounds,
                    answers: Vec::new(),
                }
            }
            Some(sealed) => {
                let mut state: MultiRoundState = self.state_codec.open(SCOPE, &sealed)?;
                let response = answer(responses)?;
                state.answers.push(
                    response["content"]["name"]
                        .as_str()
                        .unwrap_or_else(|| mrtr::response_action(&response))
                        .to_owned(),
                );
                state
            }
        };

        if state.answers.len() >= usize::from(state.total) {
            return Ok(text(format!(
                "Collected {} answers: {}",
                state.answers.len(),
                state.answers.join(", ")
            ))
            .into());
        }

        let question = format!(
            "Question {} of {}: what is your name?",
            state.answers.len() + 1,
            state.total
        );
        let sealed = self.state_codec.seal(SCOPE, &state)?;
        let request = InputRequest::Elicitation(mrtr::name_form_request(&question));
        Ok(mrtr::ask(request, sealed).into())
    }

    /// Make the client retry with nothing but the request state.
    #[tool(
        description = "Multi round-trip request with no input requests: the client is told to retry with only the requestState, as a server does to shed load or resume later. Requires protocol 2026-07-28.",
        annotations(title = "State-only rounds", read_only_hint = true)
    )]
    async fn mrtr_state_only(
        &self,
        Parameters(params): Parameters<MrtrStateOnlyParams>,
        RequestState(request_state): RequestState,
    ) -> Result<CallToolResponse, McpError> {
        const SCOPE: &str = "tools/call:mrtr_state_only";

        let progress = match request_state {
            None => {
                validate_rounds(params.rounds)?;
                StateOnlyProgress {
                    total: params.rounds,
                    completed: 0,
                }
            }
            Some(sealed) => {
                let progress: StateOnlyProgress = self.state_codec.open(SCOPE, &sealed)?;
                StateOnlyProgress {
                    total: progress.total,
                    completed: progress.completed.saturating_add(1),
                }
            }
        };

        if progress.completed >= progress.total {
            return Ok(text(format!(
                "Completed after {} state-only rounds",
                progress.total
            ))
            .into());
        }
        let sealed = self.state_codec.seal(SCOPE, &progress)?;
        Ok(InputRequiredResult::from_request_state(sealed).into())
    }

    /// Ask for an elicitation, a sample and the roots in a single round.
    #[tool(
        description = "Multi round-trip request with three input requests in one round: a form elicitation (`form`), a sampling request (`sample`) and a roots listing (`roots`). Requires protocol 2026-07-28.",
        annotations(title = "Several input requests", read_only_hint = true)
    )]
    async fn mrtr_multi_request(
        &self,
        Parameters(_params): Parameters<MrtrMultiRequestParams>,
        RequestState(request_state): RequestState,
        ToolInputResponses(responses): ToolInputResponses,
    ) -> Result<CallToolResponse, McpError> {
        const SCOPE: &str = "tools/call:mrtr_multi_request";
        const KEYS: [&str; 3] = ["form", "roots", "sample"];

        let Some(sealed) = request_state else {
            let mut requests = InputRequests::new();
            requests.insert(
                "form".to_owned(),
                InputRequest::Elicitation(mrtr::name_form_request("What is your name?")),
            );
            #[expect(
                deprecated,
                reason = "sampling and roots are deprecated by SEP-2577 but are still valid input requests"
            )]
            {
                requests.insert(
                    "sample".to_owned(),
                    InputRequest::CreateMessage(rmcp::model::CreateMessageRequest::new(
                        rmcp::model::CreateMessageRequestParams::new(
                            vec![rmcp::model::SamplingMessage::user_text(
                                "Reply with the single word: pong",
                            )],
                            16,
                        ),
                    )),
                );
                requests.insert(
                    "roots".to_owned(),
                    InputRequest::ListRoots(rmcp::model::ListRootsRequest::default()),
                );
            }
            let state = self.state_codec.seal(SCOPE, &KEYS)?;
            return Ok(InputRequiredResult::new(Some(requests), Some(state)).into());
        };

        self.state_codec.open::<Vec<String>>(SCOPE, &sealed)?;
        let responses = responses.unwrap_or_default();
        let missing: Vec<&str> = KEYS
            .into_iter()
            .filter(|key| !responses.contains_key(*key))
            .collect();
        if !missing.is_empty() {
            return Err(McpError::invalid_params(
                format!("inputResponses is missing: {}", missing.join(", ")),
                None,
            ));
        }
        Ok(text(format!("Received responses for: {}", KEYS.join(", "))).into())
    }

    /// Ask a question from inside a background task.
    #[tool(
        description = "Start a task that asks the user for their name while it runs (tasks/get reports input_required, tasks/update delivers the answer). Needs a client that declared the tasks extension."
    )]
    async fn task_input(&self, Parameters(_params): Parameters<TaskInputParams>) -> CallToolResult {
        // A client that declared the tasks extension never gets here: the
        // call is turned into a task before the router sees it.
        error_text(
            "task_input needs the io.modelcontextprotocol/tasks extension: \
             declare it in the client capabilities and call again.",
        )
    }

    // Structured output

    /// Return an object as structured content.
    #[tool(
        description = "Returns a weather report as structured content with an object output schema. The report is derived from the city name, so the same city always gives the same report.",
        annotations(
            title = "Structured object output",
            read_only_hint = true,
            idempotent_hint = true
        )
    )]
    async fn structured_weather(
        &self,
        Parameters(params): Parameters<StructuredWeatherParams>,
    ) -> Json<WeatherReport> {
        let seed = params.city.bytes().fold(0_u32, |seed, byte| {
            seed.wrapping_mul(31).wrapping_add(u32::from(byte))
        });
        let conditions = ["sunny", "cloudy", "rainy", "windy"];
        Json(WeatherReport {
            temperature_celsius: f64::from(seed % 350) / 10.0,
            conditions: conditions[(seed % 4) as usize].to_owned(),
            // `% 101` keeps the value within `u8`.
            humidity_percent: u8::try_from(seed % 101).unwrap_or(u8::MAX),
            city: params.city,
        })
    }

    /// Return an array as structured content.
    #[tool(
        description = "Returns a JSON array as structured content (SEP-2106 allows any JSON value from protocol 2026-07-28; older clients receive the array as text).",
        annotations(
            title = "Structured array output",
            read_only_hint = true,
            idempotent_hint = true
        )
    )]
    async fn structured_list(
        &self,
        Parameters(params): Parameters<StructuredListParams>,
    ) -> Result<Json<Vec<ListItem>>, McpError> {
        if params.count > 100 {
            return Err(McpError::invalid_params("count must be at most 100", None));
        }
        Ok(Json(
            (1..=u32::from(params.count))
                .map(|id| ListItem {
                    id,
                    label: format!("Item {id}"),
                })
                .collect(),
        ))
    }

    /// Return a number as structured content.
    #[tool(
        description = "Returns the sum of the values as a bare JSON number in structured content (SEP-2106).",
        annotations(
            title = "Structured scalar output",
            read_only_hint = true,
            idempotent_hint = true
        )
    )]
    async fn structured_scalar(
        &self,
        Parameters(params): Parameters<StructuredScalarParams>,
    ) -> Json<f64> {
        Json(params.values.iter().sum())
    }

    // Request introspection and headers

    /// Echo an argument that is also sent as an HTTP header.
    #[tool(
        description = "Echoes `region`, an argument annotated with x-mcp-header: clients on protocol 2026-07-28 also send it as the Mcp-Param-Region header and the server rejects a request whose header and body disagree (SEP-2243).",
        input_schema = region_echo_schema(),
        annotations(title = "Header-mirrored argument", read_only_hint = true, idempotent_hint = true)
    )]
    async fn region_echo(&self, Parameters(params): Parameters<RegionEchoParams>) -> String {
        format!("region={}", params.region)
    }

    /// Report what the server saw of the request.
    #[tool(
        description = "Reports how the server saw this request: negotiated protocol version, lifecycle (initialize or per-request metadata), client identity and capabilities, W3C trace context from _meta, and the MCP HTTP headers.",
        annotations(title = "Request introspection", read_only_hint = true)
    )]
    async fn request_info(
        &self,
        Parameters(_params): Parameters<RequestInfoParams>,
        context: RequestContext<RoleServer>,
    ) -> Json<RequestInfo> {
        let client = context.client_info();
        let capabilities = context.client_capabilities();
        let elicitation = capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.elicitation.as_ref());
        let mcp_headers: BTreeMap<String, String> = context
            .extensions
            .get::<http::request::Parts>()
            .map_or_default(|parts| {
                parts
                    .headers
                    .iter()
                    .filter(|(name, _)| name.as_str().starts_with("mcp-"))
                    .filter_map(|(name, value)| {
                        Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
                    })
                    .collect()
            });

        Json(RequestInfo {
            protocol_version: context
                .protocol_version()
                .map(|version| version.as_str().to_owned()),
            lifecycle: if context.meta.protocol_version().is_some() {
                "modern"
            } else {
                "legacy"
            }
            .to_owned(),
            client_name: client.as_ref().map(|client| client.name.clone()),
            client_version: client.as_ref().map(|client| client.version.clone()),
            client_supports_tasks: capabilities
                .as_ref()
                .is_some_and(rmcp::model::ClientCapabilities::supports_tasks),
            client_supports_form_elicitation: elicitation
                .is_some_and(rmcp::model::ElicitationCapability::supports_form),
            client_supports_url_elicitation: elicitation
                .is_some_and(rmcp::model::ElicitationCapability::supports_url),
            traceparent: context.meta.get_traceparent().map(str::to_owned),
            tracestate: context.meta.get_tracestate().map(str::to_owned),
            baggage: context.meta.get_baggage().map(str::to_owned),
            mcp_headers,
        })
    }

    // Progress and content

    /// Report progress while working through a number of steps.
    #[tool(
        description = "Works through a number of steps and sends a notifications/progress after each one when the request carries a progressToken.",
        annotations(title = "Progress notifications", read_only_hint = true)
    )]
    async fn progress_steps(
        &self,
        Parameters(params): Parameters<ProgressStepsParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<String, McpError> {
        if !(1..=100).contains(&params.steps) {
            return Err(McpError::invalid_params(
                "steps must be between 1 and 100",
                None,
            ));
        }
        let token = context.meta.get_progress_token();
        for step in 1..=params.steps {
            tokio::time::sleep(Duration::from_millis(params.delay_ms)).await;
            if let Some(token) = &token {
                let progress = ProgressNotificationParam::new(token.clone(), f64::from(step))
                    .with_total(f64::from(params.steps))
                    .with_message(format!("Step {step} of {}", params.steps));
                if let Err(error) = context.peer.notify_progress(progress).await {
                    tracing::debug!(%error, "client stopped listening for progress");
                    break;
                }
            }
        }
        Ok(format!(
            "Completed {} steps ({})",
            params.steps,
            if token.is_some() {
                "progress reported"
            } else {
                "no progressToken supplied"
            }
        ))
    }

    /// Return one block of every content type.
    #[tool(
        description = "Returns one content block of every type: annotated text, image, audio, a resource link and an embedded resource.",
        annotations(
            title = "Every content type",
            read_only_hint = true,
            idempotent_hint = true
        )
    )]
    async fn multi_content(
        &self,
        Parameters(_params): Parameters<MultiContentParams>,
    ) -> CallToolResult {
        let annotated = TextContent::new("Annotated text for the user").with_annotations(
            Annotations::default()
                .with_audience(vec![Role::User])
                .with_priority(0.8),
        );
        let image = crate::resources::static_resources::IMAGE_PNG_BASE64;
        CallToolResult::success(vec![
            ContentBlock::Text(annotated),
            ContentBlock::image(image, "image/png"),
            ContentBlock::audio(silent_wav_base64(), "audio/wav"),
            ContentBlock::resource_link(
                Resource::new("test://static/hello.txt", "hello.txt")
                    .with_description("A simple hello world text file")
                    .with_mime_type("text/plain"),
            ),
            ContentBlock::resource(ResourceContents::text(
                "Hello, World!",
                "test://static/hello.txt",
            )),
        ])
    }

    // Subscriptions and list changes

    /// Announce a list change to every subscriber.
    #[tool(
        description = "Sends a list_changed notification for the chosen list (tools, prompts or resources) to every open subscription. The list itself does not change.",
        annotations(title = "Announce a list change", read_only_hint = true)
    )]
    async fn notify_list_changed(
        &self,
        Parameters(params): Parameters<NotifyListChangedParams>,
    ) -> String {
        let event = match params.list {
            ListKind::Tools => ServerEvent::ToolsChanged,
            ListKind::Prompts => ServerEvent::PromptsChanged,
            ListKind::Resources => ServerEvent::ResourcesChanged,
        };
        let subscriptions = self.hub.publish(event);
        format!("Announced to {subscriptions} open subscription(s)")
    }

    /// Announce an update of one resource to its subscribers.
    #[tool(
        description = "Sends notifications/resources/updated for a subscribable resource (test://dynamic/counter, test://dynamic/timestamp or test://dynamic/random) to every subscription watching it.",
        annotations(title = "Announce a resource update", read_only_hint = true)
    )]
    async fn touch_resource(
        &self,
        Parameters(params): Parameters<TouchResourceParams>,
    ) -> Result<String, String> {
        if !crate::resources::is_subscribable(&params.uri) {
            return Err(format!(
                "Resource does not support subscriptions: {}",
                params.uri
            ));
        }
        let subscriptions = self.hub.publish(ServerEvent::ResourceUpdated(params.uri));
        Ok(format!("Announced to {subscriptions} open subscription(s)"))
    }

    /// Switch the `toggle_target` tool on or off.
    #[tool(
        description = "Enables or disables the `toggle_target` tool at runtime. A disabled tool disappears from tools/list and cannot be called; every change sends notifications/tools/list_changed. The switch is shared by all clients of this server.",
        annotations(
            title = "Toggle a tool",
            destructive_hint = false,
            idempotent_hint = true
        )
    )]
    async fn set_toggle_target_enabled(
        &self,
        Parameters(params): Parameters<SetToggleTargetEnabledParams>,
    ) -> String {
        let changed = self.set_tool_enabled(TOGGLE_TARGET, params.enabled);
        format!(
            "{TOGGLE_TARGET} is {} ({})",
            if params.enabled {
                "enabled"
            } else {
                "disabled"
            },
            if changed { "changed" } else { "unchanged" }
        )
    }

    /// The tool `set_toggle_target_enabled` switches on and off.
    #[tool(
        description = "Does nothing. It exists to be switched on and off with `set_toggle_target_enabled`.",
        annotations(title = "Toggle target", read_only_hint = true, idempotent_hint = true)
    )]
    async fn toggle_target(&self, Parameters(_params): Parameters<ToggleTargetParams>) -> String {
        format!("{TOGGLE_TARGET} is enabled")
    }

    /// End every `subscriptions/listen` stream gracefully.
    #[tool(
        description = "Ends every open subscriptions/listen stream gracefully: each one receives its final result instead of being cut off.",
        annotations(title = "Close subscriptions", destructive_hint = false)
    )]
    async fn close_subscriptions(
        &self,
        Parameters(_params): Parameters<CloseSubscriptionsParams>,
    ) -> String {
        let subscriptions = self.hub.publish(ServerEvent::CloseSubscriptions);
        format!("Closing {subscriptions} open subscription(s)")
    }
}
