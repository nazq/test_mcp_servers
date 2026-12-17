//! Configuration management for the MCP Test Server.

use std::env;
use std::net::IpAddr;

/// Server configuration loaded from environment variables.
#[derive(Debug, Clone)]
pub struct Config {
    /// Server bind address (default: 0.0.0.0)
    pub host: IpAddr,
    /// Server listen port (default: 3000)
    pub port: u16,
    /// Optional API key for authentication
    pub api_key: Option<String>,
    /// Log level (default: info)
    pub log_level: String,
    /// Streamable HTTP transport behaviour
    pub transport: TransportConfig,
    /// Secret used to sign multi round-trip `requestState` values.
    ///
    /// When unset, a random per-process key is generated at startup. Set it
    /// when several replicas must be able to open each other's state.
    pub request_state_key: Option<String>,
}

/// Streamable HTTP transport options.
///
/// These only change how the transport behaves; every MCP capability is
/// served regardless of the values chosen here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransportConfig {
    /// Keep an `Mcp-Session-Id` session for clients on protocol versions
    /// before `2026-07-28` (default: `false`, every request is stateless).
    ///
    /// Sessions are what let a legacy client receive server-initiated
    /// messages: classic elicitation, `resources/subscribe` updates and
    /// list-changed notifications. `2026-07-28` requests are always stateless.
    pub legacy_session_mode: bool,
    /// Prefer `application/json` replies over SSE for plain request/response
    /// calls (default: `false`).
    pub json_response: bool,
    /// Reject modern requests that do not carry per-request protocol metadata
    /// (default: `false`).
    pub strict_protocol_metadata: bool,
    /// `Host` values accepted by the transport. Empty disables the check,
    /// which is the default because the server usually runs in a container
    /// reached through an arbitrary hostname.
    pub allowed_hosts: Vec<String>,
    /// `Origin` values accepted by the transport. Empty disables the check.
    pub allowed_origins: Vec<String>,
}

/// Parse a boolean environment value (`1`, `true`, `yes`, `on`).
fn parse_flag(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Parse a comma separated list, dropping empty entries.
fn parse_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect()
}

impl TransportConfig {
    /// Load the transport options from environment variables.
    #[must_use]
    pub fn from_env() -> Self {
        let flag = |name: &str| env::var(name).is_ok_and(|value| parse_flag(&value));
        let list = |name: &str| env::var(name).map_or_default(|value| parse_list(&value));
        Self {
            legacy_session_mode: flag("MCP_LEGACY_SESSIONS"),
            json_response: flag("MCP_JSON_RESPONSE"),
            strict_protocol_metadata: flag("MCP_STRICT_PROTOCOL_METADATA"),
            allowed_hosts: list("MCP_ALLOWED_HOSTS"),
            allowed_origins: list("MCP_ALLOWED_ORIGINS"),
        }
    }
}

impl Config {
    /// Create a new configuration builder.
    ///
    /// # Example
    ///
    /// ```
    /// use mcp_test_server::Config;
    ///
    /// let config = Config::builder()
    ///     .port(8080)
    ///     .api_key("secret")
    ///     .build();
    ///
    /// assert_eq!(config.port, 8080);
    /// assert!(config.requires_auth());
    /// ```
    #[must_use]
    pub fn builder() -> ConfigBuilder {
        ConfigBuilder::default()
    }

    /// Load configuration from environment variables.
    ///
    /// # Panics
    ///
    /// This function will panic if the default host address "0.0.0.0" fails to parse,
    /// which should never happen under normal circumstances.
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            host: env::var("MCP_HOST")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or_else(|| "0.0.0.0".parse().unwrap()),
            port: env::var("MCP_PORT")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(3000),
            api_key: env::var("MCP_API_KEY").ok().filter(|s| !s.is_empty()),
            log_level: env::var("MCP_LOG_LEVEL").unwrap_or_else(|_| "info".to_string()),
            transport: TransportConfig::from_env(),
            request_state_key: env::var("MCP_REQUEST_STATE_KEY")
                .ok()
                .filter(|s| !s.is_empty()),
        }
    }

    /// Check if authentication is required.
    #[must_use]
    pub const fn requires_auth(&self) -> bool {
        self.api_key.is_some()
    }
}

/// Builder for creating [`Config`] instances with a fluent API.
///
/// # Example
///
/// ```
/// use mcp_test_server::Config;
/// use std::net::IpAddr;
///
/// let config = Config::builder()
///     .host("127.0.0.1".parse::<IpAddr>().unwrap())
///     .port(9000)
///     .api_key("my-secret-key")
///     .log_level("debug")
///     .build();
/// ```
#[derive(Debug, Default)]
pub struct ConfigBuilder {
    host: Option<IpAddr>,
    port: Option<u16>,
    api_key: Option<String>,
    log_level: Option<String>,
    transport: TransportConfig,
    request_state_key: Option<String>,
}

impl ConfigBuilder {
    /// Set the server bind address.
    #[must_use]
    pub const fn host(mut self, host: IpAddr) -> Self {
        self.host = Some(host);
        self
    }

    /// Set the server listen port.
    #[must_use]
    pub const fn port(mut self, port: u16) -> Self {
        self.port = Some(port);
        self
    }

    /// Set the API key for authentication.
    #[must_use]
    pub fn api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into());
        self
    }

    /// Set the log level.
    #[must_use]
    pub fn log_level(mut self, level: impl Into<String>) -> Self {
        self.log_level = Some(level.into());
        self
    }

    /// Keep `Mcp-Session-Id` sessions for clients on legacy protocol versions.
    #[must_use]
    pub const fn legacy_session_mode(mut self, enabled: bool) -> Self {
        self.transport.legacy_session_mode = enabled;
        self
    }

    /// Prefer plain JSON replies over SSE for request/response calls.
    #[must_use]
    pub const fn json_response(mut self, enabled: bool) -> Self {
        self.transport.json_response = enabled;
        self
    }

    /// Require per-request protocol metadata on stateless requests.
    #[must_use]
    pub const fn strict_protocol_metadata(mut self, enabled: bool) -> Self {
        self.transport.strict_protocol_metadata = enabled;
        self
    }

    /// Restrict the `Host` values the transport accepts.
    #[must_use]
    pub fn allowed_hosts(mut self, hosts: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.transport.allowed_hosts = hosts.into_iter().map(Into::into).collect();
        self
    }

    /// Restrict the `Origin` values the transport accepts.
    #[must_use]
    pub fn allowed_origins(mut self, origins: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.transport.allowed_origins = origins.into_iter().map(Into::into).collect();
        self
    }

    /// Set the secret used to sign multi round-trip `requestState` values.
    #[must_use]
    pub fn request_state_key(mut self, key: impl Into<String>) -> Self {
        self.request_state_key = Some(key.into());
        self
    }

    /// Build the configuration with defaults for unset values.
    ///
    /// # Panics
    ///
    /// This function will panic if the default host address "0.0.0.0" fails to parse,
    /// which should never happen under normal circumstances.
    #[must_use]
    pub fn build(self) -> Config {
        Config {
            host: self.host.unwrap_or_else(|| "0.0.0.0".parse().unwrap()),
            port: self.port.unwrap_or(3000),
            api_key: self.api_key,
            log_level: self.log_level.unwrap_or_else(|| "info".to_string()),
            transport: self.transport,
            request_state_key: self.request_state_key,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: "0.0.0.0".parse().unwrap(),
            port: 3000,
            api_key: None,
            log_level: "info".to_string(),
            transport: TransportConfig::default(),
            request_state_key: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        let config = Config::default();
        assert_eq!(config.port, 3000);
        assert!(!config.requires_auth());
        assert_eq!(config.log_level, "info");
        assert_eq!(config.host.to_string(), "0.0.0.0");
    }

    #[test]
    fn test_config_with_api_key() {
        let config = Config {
            api_key: Some("test-key".to_string()),
            ..Default::default()
        };
        assert!(config.requires_auth());
    }

    #[test]
    fn test_config_no_api_key() {
        let config = Config::default();
        assert!(!config.requires_auth());
    }

    #[test]
    fn test_config_custom_host() {
        let config = Config {
            host: "127.0.0.1".parse().unwrap(),
            port: 8080,
            api_key: Some("secret".to_string()),
            log_level: "debug".to_string(),
            ..Default::default()
        };
        assert_eq!(config.host.to_string(), "127.0.0.1");
        assert_eq!(config.port, 8080);
        assert!(config.requires_auth());
        assert_eq!(config.log_level, "debug");
    }

    #[test]
    fn test_config_clone() {
        use std::net::{IpAddr, Ipv4Addr};

        let config = Config {
            api_key: Some("test-key".to_string()),
            ..Default::default()
        };
        let cloned = config.clone();
        // Verify clone is independent
        drop(config);
        assert_eq!(cloned.port, 3000);
        assert_eq!(cloned.host, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        assert_eq!(cloned.api_key, Some("test-key".to_string()));
    }

    #[test]
    fn test_config_debug() {
        let config = Config::default();
        let debug_str = format!("{config:?}");
        assert!(debug_str.contains("Config"));
        assert!(debug_str.contains("3000"));
    }

    // Note: from_env() tests are skipped since env::set_var is unsafe in edition 2024
    // and requires unsafe blocks which are forbidden in this crate.
    // The from_env() function is tested indirectly through integration tests.

    // =============================================================================
    // BUILDER TESTS
    // =============================================================================

    #[test]
    fn test_builder_defaults() {
        let config = Config::builder().build();
        assert_eq!(config.port, 3000);
        assert_eq!(config.host.to_string(), "0.0.0.0");
        assert!(!config.requires_auth());
        assert_eq!(config.log_level, "info");
    }

    #[test]
    fn test_builder_with_port() {
        let config = Config::builder().port(8080).build();
        assert_eq!(config.port, 8080);
    }

    #[test]
    fn test_builder_with_host() {
        let config = Config::builder().host("127.0.0.1".parse().unwrap()).build();
        assert_eq!(config.host.to_string(), "127.0.0.1");
    }

    #[test]
    fn test_builder_with_api_key() {
        let config = Config::builder().api_key("test-key").build();
        assert!(config.requires_auth());
        assert_eq!(config.api_key, Some("test-key".to_string()));
    }

    #[test]
    fn test_builder_with_log_level() {
        let config = Config::builder().log_level("debug").build();
        assert_eq!(config.log_level, "debug");
    }

    #[test]
    fn test_builder_chaining() {
        let config = Config::builder()
            .host("127.0.0.1".parse().unwrap())
            .port(9000)
            .api_key("secret")
            .log_level("trace")
            .build();

        assert_eq!(config.host.to_string(), "127.0.0.1");
        assert_eq!(config.port, 9000);
        assert_eq!(config.api_key, Some("secret".to_string()));
        assert_eq!(config.log_level, "trace");
    }

    #[test]
    fn test_builder_transport_options() {
        let config = Config::builder()
            .legacy_session_mode(true)
            .json_response(true)
            .strict_protocol_metadata(true)
            .allowed_hosts(["localhost", "example.com:8080"])
            .allowed_origins(["http://localhost:*"])
            .request_state_key("0123456789abcdef0123456789abcdef")
            .build();

        assert!(config.transport.legacy_session_mode);
        assert!(config.transport.json_response);
        assert!(config.transport.strict_protocol_metadata);
        assert_eq!(config.transport.allowed_hosts.len(), 2);
        assert_eq!(config.transport.allowed_origins, ["http://localhost:*"]);
        assert_eq!(
            config.request_state_key.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
    }

    #[test]
    fn test_transport_defaults_are_permissive() {
        let transport = Config::default().transport;
        assert_eq!(transport, TransportConfig::default());
        assert!(!transport.legacy_session_mode);
        assert_eq!(transport.allowed_hosts, Vec::<String>::new());
    }

    #[test]
    fn test_parse_flag() {
        for truthy in ["1", "true", "TRUE", " yes ", "on"] {
            assert!(parse_flag(truthy), "{truthy} should be truthy");
        }
        for falsy in ["", "0", "false", "off", "nope"] {
            assert!(!parse_flag(falsy), "{falsy} should be falsy");
        }
    }

    #[test]
    fn test_parse_list() {
        assert_eq!(parse_list("a, b,,c "), ["a", "b", "c"]);
        assert_eq!(parse_list(" , "), Vec::<String>::new());
    }

    #[test]
    fn test_builder_debug() {
        let builder = Config::builder().port(8080);
        let debug_str = format!("{builder:?}");
        assert!(debug_str.contains("ConfigBuilder"));
        assert!(debug_str.contains("8080"));
    }
}
