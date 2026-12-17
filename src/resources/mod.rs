//! Resource implementations for the MCP test server.

use std::sync::Arc;

use rmcp::{
    ErrorData,
    handler::server::common::reject_cursor,
    model::{
        CacheScope, ListResourceTemplatesResult, ListResourcesResult, PaginatedRequestParams,
        ReadResourceRequestParams, ReadResourceResult, ResourceTemplate, SubscribeRequestParams,
        UnsubscribeRequestParams,
    },
};

pub mod dynamic_resources;
pub mod static_resources;

use dynamic_resources::CounterState;

/// How long a client may reuse a resource listing, in milliseconds.
const LIST_TTL_MS: u64 = 60_000;

/// How long a client may reuse the content of a static resource, in milliseconds.
const STATIC_CONTENT_TTL_MS: u64 = 3_600_000;

/// Resources a client can subscribe to: the ones whose content changes.
const SUBSCRIBABLE_RESOURCES: &[&str] = &[
    "test://dynamic/counter",
    "test://dynamic/timestamp",
    "test://dynamic/random",
];

/// Whether update notifications are sent for the resource at `uri`.
#[must_use]
pub fn is_subscribable(uri: &str) -> bool {
    SUBSCRIBABLE_RESOURCES.contains(&uri)
}

/// Content that is different on every read: never reusable, and specific to
/// the caller that read it.
fn fresh(content: rmcp::model::ResourceContents) -> ReadResourceResult {
    ReadResourceResult::new(vec![content])
        .with_ttl_ms(0)
        .with_cache_scope(CacheScope::Private)
}

/// Resource handler implementation.
///
/// This struct provides methods to handle MCP resource requests.
#[derive(Debug, Clone)]
pub struct ResourceHandler {
    counter_state: Arc<CounterState>,
}

impl ResourceHandler {
    /// Create a new resource handler.
    #[must_use]
    pub fn new() -> Self {
        Self {
            counter_state: Arc::new(CounterState::new()),
        }
    }

    /// List all available resources.
    ///
    /// # Errors
    ///
    /// Returns `-32602` when the request carries a cursor, because the
    /// listing is a single page and no cursor was ever issued.
    pub fn list_resources(
        &self,
        request: Option<&PaginatedRequestParams>,
    ) -> Result<ListResourcesResult, ErrorData> {
        reject_cursor(request)?;
        let mut resources = Vec::new();

        // Add static resources
        resources.extend(static_resources::list_static_resources());

        // Add dynamic resources
        resources.extend(dynamic_resources::list_dynamic_resources());

        // Add template resource
        // Note: The template itself is not listed as a resource, only via list_resource_templates

        Ok(ListResourcesResult::with_all_items(resources)
            .with_ttl_ms(LIST_TTL_MS)
            .with_cache_scope(CacheScope::Public))
    }

    /// List all available resource templates.
    ///
    /// # Errors
    ///
    /// Returns `-32602` when the request carries a cursor, because the
    /// listing is a single page and no cursor was ever issued.
    pub fn list_resource_templates(
        &self,
        request: Option<&PaginatedRequestParams>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        reject_cursor(request)?;
        let template = ResourceTemplate::new("test://files/{path}", "files")
            .with_title("File Template")
            .with_description("Access files by path using a parameterized URI")
            .with_mime_type("text/plain");

        Ok(ListResourceTemplatesResult::with_all_items(vec![template])
            .with_ttl_ms(LIST_TTL_MS)
            .with_cache_scope(CacheScope::Public))
    }

    /// Read a resource by URI.
    ///
    /// # Errors
    ///
    /// Returns a resource-not-found error (SEP-2164) if the URI is unknown.
    /// The SDK reports it as `-32002` to clients before protocol
    /// `2026-07-28` and as `-32602` from that version on.
    pub fn read_resource(
        &self,
        request: &ReadResourceRequestParams,
    ) -> Result<ReadResourceResult, ErrorData> {
        let uri = &request.uri;

        // Try static resources first
        if let Some(content) = static_resources::read_static_resource(uri) {
            // Static content never changes and is the same for everyone.
            return Ok(ReadResourceResult::new(vec![content])
                .with_ttl_ms(STATIC_CONTENT_TTL_MS)
                .with_cache_scope(CacheScope::Public));
        }

        // Try dynamic resources
        match uri.as_str() {
            "test://dynamic/counter" => {
                let value = self.counter_state.increment();
                return Ok(fresh(dynamic_resources::get_counter_content(value)));
            }
            "test://dynamic/timestamp" => {
                return Ok(fresh(dynamic_resources::get_timestamp_content()));
            }
            "test://dynamic/random" => {
                return Ok(fresh(dynamic_resources::get_random_content()));
            }
            _ => {}
        }

        // Try template resource: test://files/{path}
        if let Some(path) = uri.strip_prefix("test://files/") {
            let content = rmcp::model::ResourceContents::TextResourceContents {
                uri: uri.clone(),
                mime_type: Some("text/plain".to_string()),
                text: format!("File content for path: {path}"),
                meta: None,
            };
            // The content is a pure function of the URI.
            return Ok(ReadResourceResult::new(vec![content])
                .with_ttl_ms(STATIC_CONTENT_TTL_MS)
                .with_cache_scope(CacheScope::Public));
        }

        // Unknown resource
        Err(ErrorData::resource_not_found(
            format!("Unknown resource URI: {uri}"),
            Some(serde_json::json!({ "uri": uri })),
        ))
    }

    /// Subscribe to resource updates.
    ///
    /// # Errors
    ///
    /// Returns an error if the resource does not support subscriptions.
    pub fn subscribe(&self, request: &SubscribeRequestParams) -> Result<(), ErrorData> {
        // Only resources whose content changes can be subscribed to. The
        // caller records the subscription against its session.
        let uri = &request.uri;
        if is_subscribable(uri) {
            Ok(())
        } else {
            Err(ErrorData::invalid_request(
                format!("Resource does not support subscriptions: {uri}"),
                None,
            ))
        }
    }

    /// Unsubscribe from resource updates.
    ///
    /// # Errors
    ///
    /// This function currently does not return errors, but returns `Result`
    /// for API consistency with the MCP protocol.
    pub const fn unsubscribe(&self, _request: &UnsubscribeRequestParams) -> Result<(), ErrorData> {
        // Unsubscribing from something that was never subscribed is not an error.
        Ok(())
    }
}

impl Default for ResourceHandler {
    fn default() -> Self {
        Self::new()
    }
}
