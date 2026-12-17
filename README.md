# MCP Test Server

A comprehensive Model Context Protocol (MCP) test server written in Rust. Built on the [rmcp](https://crates.io/crates/rmcp) SDK, this server provides a complete implementation for testing MCP client libraries.

[![CI](https://github.com/nazq/test_mcp_servers/actions/workflows/ci.yml/badge.svg)](https://github.com/nazq/test_mcp_servers/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/nazq/test_mcp_servers/graph/badge.svg)](https://codecov.io/gh/nazq/test_mcp_servers)
[![License](https://img.shields.io/badge/license-Apache--2.0-green.svg)](LICENSE)

## Purpose

**This server is designed for MCP client developers** who need to thoroughly test their client implementations. It provides a complete, spec-compliant MCP server that exercises all protocol features—tools, resources, prompts, completions, and both transport types.

Use cases:
- **Integration testing** with [Testcontainers](https://testcontainers.com/) or similar container orchestration
- **CI/CD pipelines** for MCP client libraries
- **Local development** when building MCP clients
- **MCP Apps testing** — verify your host renders interactive tool UIs via `_meta.ui.resourceUri`
- **Protocol compliance verification** against the MCP 2026-07-28 specification and every earlier revision

The server is containerized and designed to be ephemeral—spin it up, run your tests, tear it down.

## Features

- **MCP 2026-07-28 and earlier** (rmcp 3.x SDK) — stateless `server/discover` clients and `initialize`-handshake clients back to 2024-11-05 are served side by side
- **Streamable HTTP transport** (`/mcp` endpoint)
- **OAuth 2.1 mock endpoints** — full RFC 9728/8414/7591 discovery, DCR, PKCE, and token exchange
- **Tasks extension** (SEP-2663) — long-running tools return a task to poll, cancel, or answer mid-flight
- **Multi round-trip requests** (SEP-2322) — tools, a prompt and a resource that ask for input with signed `requestState`
- **Subscriptions** (SEP-2575) — `subscriptions/listen` streams, plus `resources/subscribe` for legacy sessions
- **Skills extension** (SEP-2640) — `skills/list`, `skills/get` and a browsable `skill://` resource tree
- **Cache hints** (SEP-2549), **any-JSON structured output** (SEP-2106), **header-mirrored arguments** (SEP-2243), **resource-not-found errors** (SEP-2164) and W3C trace context
- **[MCP Apps](https://modelcontextprotocol.io/docs/extensions/apps) support** — 7 interactive UI tools with `_meta.ui.resourceUri`, served via `resources/read`
- **API key authentication** with constant-time comparison
- **54 tools** for comprehensive testing (math, string, encoding, utility, testing, tasks, protocol features, MCP Apps)
- **14 resources** (static, dynamic, and `ui://` app resources) with subscription support
- **7 prompts** with argument validation, multimodal content and an interactive prompt
- **Auto-completion** for prompt arguments and resource URIs
- **Logging level control** via MCP protocol

## Quick Start

### Using Docker

```bash
docker run -p 3000:3000 ghcr.io/nazq/mcp-test-server:latest
```

### From Source

```bash
git clone https://github.com/nazq/test_mcp_servers
cd test_mcp_servers
cargo run --release
```

## Configuration

All configuration is done via environment variables:

| Variable | Default | Description |
|----------|---------|-------------|
| `MCP_HOST` | `0.0.0.0` | Server bind address |
| `MCP_PORT` | `3000` | Server listen port |
| `MCP_API_KEY` | (none) | If set, requires `Authorization: Bearer <key>` header |
| `MCP_LOG_LEVEL` | `info` | Logging level: `trace`, `debug`, `info`, `warn`, `error` |
| `MCP_LEGACY_SESSIONS` | `false` | Keep `Mcp-Session-Id` sessions for clients on protocol versions before 2026-07-28. Needed for server-to-client requests (legacy elicitation) and `resources/subscribe` notifications |
| `MCP_JSON_RESPONSE` | `false` | Answer simple requests with `application/json` instead of an SSE stream |
| `MCP_STRICT_PROTOCOL_METADATA` | `false` | Reject 2026-07-28 requests that lack the per-request protocol metadata |
| `MCP_ALLOWED_HOSTS` | (any) | Comma-separated `Host` allow-list. Empty accepts any host, which suits containers |
| `MCP_ALLOWED_ORIGINS` | (localhost) | Comma-separated `Origin` allow-list, replacing the built-in localhost rule |
| `MCP_REQUEST_STATE_KEY` | (random) | Secret that signs multi round-trip `requestState`. Set it to keep state valid across restarts or replicas |

## Endpoints

### Streamable HTTP Transport
- `GET /mcp` - Open SSE stream for server-initiated messages
- `POST /mcp` - Send JSON-RPC request, receive SSE stream or `202 Accepted`
- `DELETE /mcp` - Close session

### Health Check
- `GET /health` - Returns `{"status": "ok"}` (no authentication required)

### OAuth 2.1 Mock Endpoints
- `GET /.well-known/oauth-protected-resource` - RFC 9728 protected resource metadata
- `GET /.well-known/oauth-authorization-server` - RFC 8414 authorization server metadata
- `POST /oauth/register` - RFC 7591 dynamic client registration
- `GET /oauth/authorize` - Authorization endpoint (auto-approves for testing)
- `POST /oauth/token` - Token endpoint (authorization_code + refresh_token grants)

## Tools

The server provides 54 tools organized by category:

### Math Tools
| Tool | Description |
|------|-------------|
| `add` | Add two numbers |
| `subtract` | Subtract second number from first |
| `multiply` | Multiply two numbers |
| `divide` | Divide first by second (with zero check) |

### String Tools
| Tool | Description |
|------|-------------|
| `echo` | Return input text unchanged |
| `concat` | Concatenate multiple strings |
| `uppercase` | Convert to uppercase |
| `lowercase` | Convert to lowercase |
| `reverse` | Reverse a string |
| `length` | Get string length |

### Encoding Tools
| Tool | Description |
|------|-------------|
| `json_parse` | Parse JSON string |
| `json_stringify` | Convert value to JSON string |
| `base64_encode` | Base64 encode text |
| `base64_decode` | Base64 decode text |
| `hash_sha256` | SHA-256 hash of text |

### Utility Tools
| Tool | Description |
|------|-------------|
| `random_number` | Random number in range [min, max] |
| `random_uuid` | Generate UUID v4 |
| `current_time` | Current UTC timestamp (RFC3339) |

### Testing Tools
| Tool | Description |
|------|-------------|
| `sleep` | Sleep for N milliseconds |
| `fail` | Always returns an error |
| `fail_with_message` | Returns error with custom message |
| `slow_echo` | Echo with configurable delay |
| `nested_data` | Generate deeply nested JSON |
| `large_response` | Generate large text payload |
| `binary_data` | Generate random binary data (base64) |
| `noop` | No-op tool that returns immediately |

### Task Tools (MCP Tasks)

These tools exercise the tasks extension (`io.modelcontextprotocol/tasks`, SEP-2663). A client that declares the extension gets a task back from `tools/call` and drives it with `tasks/get`, `tasks/update` and `tasks/cancel`; any other client gets the result inline.

| Tool | Description |
|------|-------------|
| `task_slow_compute` | Simulate a slow computation (default: 5s), supports cancellation |
| `task_cancellable` | Long-running cancellable operation (default: 30s) |
| `task_fail` | Task that fails after a delay (default: 2s) with custom error |
| `task_input` | Task that asks for a name while it runs (`input_required`, answered with `tasks/update`) |

### Protocol Feature Tools

| Tool | Description |
|------|-------------|
| `elicit_form` | Ask for a name with a form: an input request on 2026-07-28, `elicitation/create` in a legacy session |
| `elicit_url` | URL-mode elicitation, adaptive in the same way |
| `mrtr_multi_round` | One question per round, answers carried in signed `requestState` |
| `mrtr_state_only` | Retry rounds with `requestState` and no input requests |
| `mrtr_multi_request` | One round asking for a form, a sampling message and the roots list together |
| `structured_weather` / `structured_list` / `structured_scalar` | Structured output as an object, an array and a number |
| `region_echo` | Argument annotated with `x-mcp-header`, mirrored as `Mcp-Param-Region` |
| `request_info` | Reports protocol version, lifecycle, client identity and capabilities, trace context and MCP headers as the server saw them |
| `progress_steps` | Sends `notifications/progress` for each step |
| `multi_content` | Text, image, audio, resource link and embedded resource in one result |
| `notify_list_changed` / `touch_resource` | Push `list_changed` and `resources/updated` to open subscriptions |
| `set_toggle_target_enabled` / `toggle_target` | Disable and re-enable a tool at runtime |
| `close_subscriptions` | End every `subscriptions/listen` stream gracefully |

### MCP App Tools

These tools implement the [MCP Apps extension](https://modelcontextprotocol.io/docs/extensions/apps). Each declares `_meta.ui.resourceUri` on the tool description, telling compatible hosts (VS Code Insiders, Claude Desktop) to fetch interactive HTML via `resources/read` and render it in a sandboxed iframe. The tool result is plain text — the UI loads independently.

#### Basic UI Tools
| Tool | `resourceUri` | Description |
|------|---------------|-------------|
| `ui_resource_button` | `ui://button/app.html` | Single button that calls the `echo` tool via JSON-RPC bridge |
| `ui_resource_form` | `ui://form/app.html` | Form that calls the `concat` tool via JSON-RPC bridge |
| `ui_resource_carousel` | `ui://carousel/app.html` | 3-card carousel, each card calls `echo` via JSON-RPC bridge |
| `ui_internal_only` | `ui://internal_only/app.html` | App-only tool (hidden from LLM, tests visibility filtering) |

#### Rich UI Tools
| Tool | `resourceUri` | Description |
|------|---------------|-------------|
| `ui_resource_dashboard` | `ui://dashboard/app.html` | Chart.js dashboard with tool call metrics and live data visualization |
| `ui_resource_data_table` | `ui://data_table/app.html` | Tabulator.js data table with filtering, sorting, and vanilla fallback |
| `ui_resource_pipeline` | `ui://pipeline/app.html` | Interactive ETL pipeline visualizer with stage-by-stage execution |

The HTML templates include a JSON-RPC shim (`mcp-app-shim.js`) that handles `window.postMessage` ↔ host bridging per the MCP Apps spec. Rich UI tools load CDN libraries (Chart.js, Tabulator) with graceful fallback to vanilla HTML/JS when CSP blocks them.

## Resources

### Static Resources
| URI | Type | Description |
|-----|------|-------------|
| `test://static/hello.txt` | text/plain | Simple text content |
| `test://static/data.json` | application/json | JSON data |
| `test://static/image.png` | image/png | Base64-encoded PNG |
| `test://static/large.txt` | text/plain | Large file (>10KB) |

### MCP App Resources
| URI | Type | Description |
|-----|------|-------------|
| `ui://button/app.html` | text/html;profile=mcp-app | Interactive button app |
| `ui://form/app.html` | text/html;profile=mcp-app | Interactive form app |
| `ui://carousel/app.html` | text/html;profile=mcp-app | Interactive 3-card carousel app |
| `ui://internal_only/app.html` | text/html;profile=mcp-app | Internal-only app (visibility test) |
| `ui://dashboard/app.html` | text/html;profile=mcp-app | Chart.js dashboard with metrics |
| `ui://data_table/app.html` | text/html;profile=mcp-app | Tabulator.js data table |
| `ui://pipeline/app.html` | text/html;profile=mcp-app | ETL pipeline visualizer |

### Dynamic Resources
| URI | Type | Description |
|-----|------|-------------|
| `test://dynamic/counter` | text/plain | Increments on each read |
| `test://dynamic/timestamp` | text/plain | Current timestamp |
| `test://dynamic/random` | text/plain | Random data (subscribable) |

### Resource Templates
| Template | Description |
|----------|-------------|
| `test://files/{path}` | Parameterized file access |

## Prompts

| Prompt | Arguments | Description |
|--------|-----------|-------------|
| `greeting` | `name` (required) | Simple greeting message |
| `code_review` | `code`, `language` (required) | Code review prompt with user/assistant roles |
| `summarize` | `text` (required) | Text summarization prompt |
| `translate` | `text`, `language` (required) | Translation prompt |
| `with_resource` | (none) | Prompt referencing embedded resource |

## Auto-Completion

The server provides completions for prompt arguments:

- `greeting.name`: Alice, Bob, Charlie, World
- `code_review.language`: rust, python, javascript, typescript, go
- `translate.language`: Spanish, French, German, Japanese, Chinese

And for resource templates:
- `test://files/{path}`: example.txt, data.json, config.yaml

## OAuth 2.1 Mock

The server includes a complete OAuth 2.1 mock implementation for testing MCP client authentication flows. All endpoints are served alongside the MCP server — no external identity provider needed.

**Flow:**

1. **Discovery** — Client fetches `/.well-known/oauth-protected-resource` (RFC 9728) to find the authorization server, then `/.well-known/oauth-authorization-server` (RFC 8414) for endpoint URLs
2. **Registration** — Client registers via `POST /oauth/register` (RFC 7591 DCR), receives a `client_id`
3. **Authorization** — Client redirects to `/oauth/authorize` with PKCE challenge; the mock auto-approves and redirects back with an authorization code
4. **Token Exchange** — Client exchanges the code at `POST /oauth/token` for an access token + refresh token
5. **API Access** — Client uses `Authorization: Bearer <token>` on `/mcp`

All tokens are test-only opaque strings (no JWT). PKCE is supported but verification is simplified for testing.

## Security

### API Key Authentication

When `MCP_API_KEY` is set, all endpoints except `/health` require authentication:

```bash
curl -H "Authorization: Bearer your-api-key" http://localhost:3000/mcp
```

### Origin Validation

The server validates `Origin` headers to prevent DNS rebinding attacks. Allowed origins:
- `http://localhost:*`
- `http://127.0.0.1:*`
- `https://localhost:*`
- Requests without `Origin` header (non-browser clients)

Set `MCP_ALLOWED_ORIGINS` to replace this list, and `MCP_ALLOWED_HOSTS` to also validate the `Host` header.

## Development

### Requirements

- Rust 1.100+ (edition 2024); `rust-toolchain.toml` pins the exact compiler
- Docker (optional, for containerized builds)

### Building

```bash
cargo build --release
```

### Testing

```bash
# Run all tests
cargo test

# Run with coverage
cargo llvm-cov --html
```

### Linting

```bash
cargo clippy -- -D warnings
cargo fmt --check
```

## Docker

### Build

```bash
docker build -t mcp-test-server .
```

### Run

```bash
docker run -p 3000:3000 \
  -e MCP_API_KEY=secret \
  -e MCP_LOG_LEVEL=debug \
  mcp-test-server
```

## License

MIT License - see [LICENSE](LICENSE) for details.

## Contributing

Contributions welcome! Please ensure:
1. All tests pass (`cargo test`)
2. No clippy warnings (`cargo clippy -- -D warnings`)
3. Code is formatted (`cargo fmt`)
4. Coverage doesn't drop below 85%

## Transport Support

This server uses **Streamable HTTP** transport only. SSE transport was deprecated in the
MCP specification and removed from the rmcp SDK:

- [rmcp PR #561](https://github.com/modelcontextprotocol/rust-sdk/pull/561) - SSE transport deprecated
- [rmcp PR #562](https://github.com/modelcontextprotocol/rust-sdk/pull/562) - SSE transport removed

If you need SSE transport, use version 0.3.x or earlier of this server.

## References

- [MCP Specification 2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25)
- [MCP Apps Extension](https://modelcontextprotocol.io/docs/extensions/apps)
- [rmcp crate](https://crates.io/crates/rmcp)
