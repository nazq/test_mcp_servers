//! Parameters and results for the protocol feature tools.
//!
//! These tools exist to exercise one protocol capability each: multi
//! round-trip requests, structured output, standard HTTP headers, progress,
//! subscriptions and request introspection.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

// =============================================================================
// ELICITATION AND MULTI ROUND-TRIP REQUESTS
// =============================================================================

/// Parameters for the `elicit_form` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ElicitFormParams {
    /// Question shown to the user (default: "What is your name?")
    #[serde(default = "default_form_message")]
    pub message: String,
}

/// Parameters for the `elicit_url` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ElicitUrlParams {
    /// URL the user is sent to (default: `https://example.com/authorize`)
    #[serde(default = "default_elicit_url")]
    pub url: String,
}

/// Parameters for the `mrtr_multi_round` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct MrtrMultiRoundParams {
    /// Number of questions to ask, one per round (1-5, default: 2)
    #[serde(default = "default_rounds")]
    pub rounds: u8,
}

/// Parameters for the `mrtr_state_only` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct MrtrStateOnlyParams {
    /// Number of state-only rounds before the result (1-5, default: 2)
    #[serde(default = "default_rounds")]
    pub rounds: u8,
}

/// Parameters for the `mrtr_multi_request` tool (no input needed).
#[derive(Debug, Deserialize)]
pub struct MrtrMultiRequestParams {}
super::empty_params_schema!(
    MrtrMultiRequestParams,
    "Parameters for the `mrtr_multi_request` tool (no input needed)."
);

fn default_form_message() -> String {
    "What is your name?".to_string()
}

fn default_elicit_url() -> String {
    "https://example.com/authorize".to_string()
}

const fn default_rounds() -> u8 {
    2
}

// =============================================================================
// STRUCTURED OUTPUT
// =============================================================================

/// Parameters for the `structured_weather` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct StructuredWeatherParams {
    /// City to report on
    pub city: String,
}

/// Weather report returned by `structured_weather`.
#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct WeatherReport {
    /// City the report is for
    pub city: String,
    /// Temperature in degrees Celsius
    pub temperature_celsius: f64,
    /// Sky conditions
    pub conditions: String,
    /// Relative humidity, in percent
    pub humidity_percent: u8,
}

/// Parameters for the `structured_list` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct StructuredListParams {
    /// Number of items to return (0-100, default: 3)
    #[serde(default = "default_item_count")]
    pub count: u8,
}

/// One item returned by `structured_list`.
#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct ListItem {
    /// Position of the item, starting at 1
    pub id: u32,
    /// Display label
    pub label: String,
}

/// Parameters for the `structured_scalar` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct StructuredScalarParams {
    /// Values to add up
    pub values: Vec<f64>,
}

const fn default_item_count() -> u8 {
    3
}

// =============================================================================
// REQUEST INTROSPECTION AND HEADERS
// =============================================================================

/// Parameters for the `region_echo` tool.
///
/// The schema is written by hand (see `region_echo_schema`) because `region`
/// carries the `x-mcp-header` annotation.
#[derive(Debug, Deserialize)]
pub struct RegionEchoParams {
    /// Region to echo; mirrored into the `Mcp-Param-Region` HTTP header
    pub region: String,
}

/// Parameters for the `request_info` tool (no input needed).
#[derive(Debug, Deserialize)]
pub struct RequestInfoParams {}
super::empty_params_schema!(
    RequestInfoParams,
    "Parameters for the `request_info` tool (no input needed)."
);

/// What the server saw of a request, returned by `request_info`.
#[derive(Debug, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RequestInfo {
    /// Protocol version this request is served under
    pub protocol_version: Option<String>,
    /// `modern` when the request carried its own protocol metadata
    /// (`2026-07-28` lifecycle), `legacy` when it relies on `initialize`
    pub lifecycle: String,
    /// Name of the calling client, if it identified itself
    pub client_name: Option<String>,
    /// Version of the calling client, if it identified itself
    pub client_version: Option<String>,
    /// Whether the client declared the tasks extension
    pub client_supports_tasks: bool,
    /// Whether the client declared form elicitation
    pub client_supports_form_elicitation: bool,
    /// Whether the client declared URL elicitation
    pub client_supports_url_elicitation: bool,
    /// W3C `traceparent` from the request `_meta`, if any
    pub traceparent: Option<String>,
    /// W3C `tracestate` from the request `_meta`, if any
    pub tracestate: Option<String>,
    /// W3C `baggage` from the request `_meta`, if any
    pub baggage: Option<String>,
    /// MCP HTTP headers the request arrived with, lower-cased
    pub mcp_headers: std::collections::BTreeMap<String, String>,
}

// =============================================================================
// PROGRESS AND CONTENT
// =============================================================================

/// Parameters for the `progress_steps` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ProgressStepsParams {
    /// Number of steps to report (1-100, default: 3)
    #[serde(default = "default_steps")]
    pub steps: u8,
    /// Pause between steps in milliseconds (default: 50)
    #[serde(default = "default_step_delay")]
    pub delay_ms: u64,
}

/// Parameters for the `multi_content` tool (no input needed).
#[derive(Debug, Deserialize)]
pub struct MultiContentParams {}
super::empty_params_schema!(
    MultiContentParams,
    "Parameters for the `multi_content` tool (no input needed)."
);

const fn default_steps() -> u8 {
    3
}

const fn default_step_delay() -> u64 {
    50
}

// =============================================================================
// SUBSCRIPTIONS AND LIST CHANGES
// =============================================================================

/// Which list a `notify_list_changed` call announces a change of.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ListKind {
    /// `notifications/tools/list_changed`
    Tools,
    /// `notifications/prompts/list_changed`
    Prompts,
    /// `notifications/resources/list_changed`
    Resources,
}

/// Parameters for the `notify_list_changed` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct NotifyListChangedParams {
    /// List to announce a change of
    pub list: ListKind,
}

/// Parameters for the `touch_resource` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct TouchResourceParams {
    /// URI of the resource to announce an update of
    pub uri: String,
}

/// Parameters for the `set_toggle_target_enabled` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetToggleTargetEnabledParams {
    /// Whether `toggle_target` should be listed and callable
    pub enabled: bool,
}

/// Parameters for the `toggle_target` tool (no input needed).
#[derive(Debug, Deserialize)]
pub struct ToggleTargetParams {}
super::empty_params_schema!(
    ToggleTargetParams,
    "Parameters for the `toggle_target` tool (no input needed)."
);

/// Parameters for the `close_subscriptions` tool (no input needed).
#[derive(Debug, Deserialize)]
pub struct CloseSubscriptionsParams {}
super::empty_params_schema!(
    CloseSubscriptionsParams,
    "Parameters for the `close_subscriptions` tool (no input needed)."
);
