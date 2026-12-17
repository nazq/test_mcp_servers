//! Multi round-trip requests (SEP-2322).
//!
//! From protocol `2026-07-28` a server can no longer send a request to the
//! client. A handler that needs something from the user instead answers with
//! an `InputRequiredResult`: a set of input requests plus an opaque
//! `requestState`. The client fulfils the requests and calls again, echoing
//! the state back.
//!
//! The echoed state is client-controlled, so everything this server puts in
//! it is signed with [`StateCodec`], bound to the request it was issued for,
//! and expires after [`STATE_TTL`].

use std::{sync::Arc, time::Duration};

use rmcp::{
    ErrorData as McpError,
    model::{
        ElicitRequest, ElicitRequestParams, ElicitationSchema, InputRequest, InputRequests,
        InputRequiredResult, RequestStateCodec, SealOptions,
    },
};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

/// How long a client has to answer before its `requestState` is refused.
pub const STATE_TTL: Duration = Duration::from_secs(600);

/// Key of the answer every single-question tool asks for.
pub const ANSWER_KEY: &str = "answer";

/// Signs and verifies `requestState` values.
#[derive(Clone)]
pub struct StateCodec {
    codec: Arc<RequestStateCodec>,
}

impl std::fmt::Debug for StateCodec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The signing key must never reach a log line.
        f.debug_struct("StateCodec").finish_non_exhaustive()
    }
}

impl StateCodec {
    /// Create a codec from a configured secret, or from a random per-process
    /// key when none is configured.
    #[must_use]
    pub fn new(secret: Option<&str>) -> Self {
        // Hashing gives a key of the required length whatever the secret's.
        let key: [u8; 32] = secret.map_or_else(rand::random, |secret| {
            Sha256::digest(secret.as_bytes()).into()
        });
        Self {
            // A SHA-256 digest is always long enough for the codec.
            codec: Arc::new(RequestStateCodec::new_unchecked(key.to_vec())),
        }
    }

    /// Seal `value` so that only a retry of the request named by `scope` can
    /// open it.
    ///
    /// # Errors
    ///
    /// Returns an internal error when `value` cannot be serialized.
    pub fn seal<T: Serialize>(&self, scope: &str, value: &T) -> Result<String, McpError> {
        let options = SealOptions::new()
            .associated_data(scope.as_bytes())
            .ttl(STATE_TTL);
        self.codec
            .seal_json_with(value, &options)
            .map_err(|error| McpError::internal_error(error.to_string(), None))
    }

    /// Open a `requestState` echoed by the client.
    ///
    /// # Errors
    ///
    /// Returns `-32602` when the value was forged, altered, issued for another
    /// request, or has expired.
    pub fn open<T: DeserializeOwned>(&self, scope: &str, sealed: &str) -> Result<T, McpError> {
        self.codec
            .open_json_with(sealed, scope.as_bytes())
            .map_err(|error| {
                McpError::invalid_params(format!("requestState was rejected: {error}"), None)
            })
    }
}

/// A form elicitation asking for a single `name` string.
#[must_use]
pub fn name_form_request(message: &str) -> ElicitRequest {
    ElicitRequest::new(ElicitRequestParams::FormElicitationParams {
        meta: None,
        message: message.to_owned(),
        requested_schema: ElicitationSchema::builder()
            .required_string("name")
            .description("Who should be greeted")
            .build_unchecked(),
    })
}

/// A URL elicitation sending the user to `url`.
#[must_use]
pub fn url_request(message: &str, url: &str, elicitation_id: &str) -> ElicitRequest {
    ElicitRequest::new(ElicitRequestParams::UrlElicitationParams {
        meta: None,
        message: message.to_owned(),
        url: url.to_owned(),
        elicitation_id: elicitation_id.to_owned(),
    })
}

/// An `InputRequiredResult` carrying one input request under [`ANSWER_KEY`].
#[must_use]
pub fn ask(request: InputRequest, request_state: String) -> InputRequiredResult {
    let mut requests = InputRequests::new();
    requests.insert(ANSWER_KEY.to_owned(), request);
    InputRequiredResult::new(Some(requests), Some(request_state))
}

/// The `action` of an elicitation response (`accept`, `decline` or `cancel`).
#[must_use]
pub fn response_action(response: &serde_json::Value) -> &str {
    response["action"].as_str().unwrap_or("cancel")
}

/// Turn the answer to [`name_form_request`] into the text a tool returns.
#[must_use]
pub fn greeting_from_response(response: &serde_json::Value) -> String {
    match response_action(response) {
        "accept" => response["content"]["name"].as_str().map_or_else(
            || "The form was accepted without a name.".to_owned(),
            |name| format!("Hello, {name}!"),
        ),
        "decline" => "The request for a name was declined.".to_owned(),
        _ => "The request for a name was cancelled.".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::json;

    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Progress {
        round: u32,
    }

    #[test]
    fn state_round_trips_within_its_scope() {
        let codec = StateCodec::new(Some("a configured secret"));
        let sealed = codec
            .seal("tools/call:demo", &Progress { round: 2 })
            .unwrap();
        let opened: Progress = codec.open("tools/call:demo", &sealed).unwrap();
        assert_eq!(opened, Progress { round: 2 });
    }

    #[test]
    fn state_is_bound_to_the_request_it_was_issued_for() {
        let codec = StateCodec::new(None);
        let sealed = codec
            .seal("tools/call:demo", &Progress { round: 1 })
            .unwrap();
        let error = codec
            .open::<Progress>("tools/call:other", &sealed)
            .expect_err("another request must not open the state");
        assert_eq!(error.code, rmcp::model::ErrorCode::INVALID_PARAMS);
    }

    #[test]
    fn tampered_and_forged_state_is_rejected() {
        let codec = StateCodec::new(None);
        let sealed = codec.seal("scope", &Progress { round: 1 }).unwrap();

        let mut tampered = sealed.clone();
        let last = if tampered.ends_with('A') { 'B' } else { 'A' };
        tampered.pop();
        tampered.push(last);
        assert!(codec.open::<Progress>("scope", &tampered).is_err());
        assert!(
            codec
                .open::<Progress>("scope", "not a sealed value")
                .is_err()
        );

        // A value sealed with another key is a forgery.
        let other = StateCodec::new(Some("another secret"));
        assert!(other.open::<Progress>("scope", &sealed).is_err());
    }

    #[test]
    fn the_same_secret_opens_state_across_instances() {
        let first = StateCodec::new(Some("shared"));
        let second = StateCodec::new(Some("shared"));
        let sealed = first.seal("scope", &Progress { round: 3 }).unwrap();
        assert_eq!(
            second.open::<Progress>("scope", &sealed).unwrap(),
            Progress { round: 3 }
        );
    }

    #[test]
    fn debug_output_hides_the_key() {
        let rendered = format!("{:?}", StateCodec::new(Some("super-secret")));
        assert!(!rendered.contains("super-secret"));
    }

    #[test]
    fn name_form_asks_for_a_required_name() {
        let request = serde_json::to_value(name_form_request("Who are you?")).unwrap();
        assert_eq!(request["method"], "elicitation/create");
        assert_eq!(request["params"]["mode"], "form");
        assert_eq!(request["params"]["message"], "Who are you?");
        assert_eq!(
            request["params"]["requestedSchema"]["required"],
            json!(["name"])
        );
    }

    #[test]
    fn url_request_carries_the_url() {
        let request =
            serde_json::to_value(url_request("Sign in", "https://example.com/login", "id-1"))
                .unwrap();
        assert_eq!(request["params"]["mode"], "url");
        assert_eq!(request["params"]["url"], "https://example.com/login");
        assert_eq!(request["params"]["elicitationId"], "id-1");
    }

    #[test]
    fn ask_wraps_one_request_with_its_state() {
        let result = ask(
            InputRequest::Elicitation(name_form_request("Name?")),
            "sealed".to_owned(),
        );
        let requests = result.input_requests.expect("one request");
        assert!(requests.contains_key(ANSWER_KEY));
        assert_eq!(result.request_state.as_deref(), Some("sealed"));
    }

    #[test]
    fn greeting_reflects_the_users_choice() {
        let accepted = json!({"action": "accept", "content": {"name": "Ada"}});
        assert_eq!(greeting_from_response(&accepted), "Hello, Ada!");
        assert_eq!(
            greeting_from_response(&json!({"action": "accept"})),
            "The form was accepted without a name."
        );
        assert_eq!(
            greeting_from_response(&json!({"action": "decline"})),
            "The request for a name was declined."
        );
        assert_eq!(
            greeting_from_response(&json!({"action": "cancel"})),
            "The request for a name was cancelled."
        );
        assert_eq!(
            greeting_from_response(&json!({})),
            "The request for a name was cancelled."
        );
    }
}
