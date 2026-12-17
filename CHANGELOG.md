# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [4.0.0] - 2026-12-17

### Features

- Upgrade rmcp SDK to 3.x and exercise its new capabilities ([#60](https://github.com/nazq/test_mcp_servers/pull/60)) **BREAKING**


## [3.0.0] - 2026-03-06

### Documentation

- Remove temp planning docs, consolidate CI/CD documentation ([#41](https://github.com/nazq/test_mcp_servers/pull/41))

### Features

- Upgrade rmcp SDK from 0.16 to 1.x ([#46](https://github.com/nazq/test_mcp_servers/pull/46)) **BREAKING**


### Changed

- **BREAKING**: Upgrade rmcp SDK from 0.16 to 1.x
  - All model structs now use `#[non_exhaustive]` — migrated from struct literals to `::new()` + `.with_*()` builder pattern
  - `ProtocolVersion::LATEST` is `2025-06-18` in rmcp 1.x (SDK has not yet added `2025-11-25`)
  - `CompletionInfo::new()` now validates MAX_VALUES=100
  - Paginated results use `::with_all_items()` constructor
  - Filed upstream fix for `#[task_handler]` macro deprecated type aliases ([rust-sdk#727](https://github.com/modelcontextprotocol/rust-sdk/pull/727))

## [2.0.0] - 2026-02-27

### Dependencies

- Bump rust from 1.91-alpine to 1.93-alpine ([#33](https://github.com/nazq/test_mcp_servers/pull/33)) *(docker)*

### Features

- Deps update, MCP Tasks, OAuth 2.1 mock, rich UI tools ([#40](https://github.com/nazq/test_mcp_servers/pull/40))
- Upgrade rmcp 0.10 to 0.16 with MCP Apps and server icons ([#39](https://github.com/nazq/test_mcp_servers/pull/39)) **BREAKING**


## [0.4.0] - 2025-12-08

### Features

- Release v1.0.0 - SSE transport removed ([#24](https://github.com/nazq/test_mcp_servers/pull/24)) **BREAKING**


## [0.3.1] - 2025-12-08

### Performance

- Use Swatinem/rust-cache and amd64-only Docker builds


## [0.3.0] - 2025-12-08

### Bug Fixes

- Filter release-plz output for GitHub Actions
- Use release-plz CLI with registry-manifest-path for unpublished packages
- Add packages write permission for Docker release
- Simplify release-plz workflow to use action directly ([#16](https://github.com/nazq/test_mcp_servers/pull/16))

### Features

- Clarify Docker image tag in documentation ([#17](https://github.com/nazq/test_mcp_servers/pull/17))


## [0.2.0] - 2025-12-08

### Bug Fixes

- Use release-plz CLI with registry-manifest-path for unpublished packages
- Use git tag for release-plz comparison on unpublished packages

### Features

- Add Docker image reference to crate documentation ([#14](https://github.com/nazq/test_mcp_servers/pull/14))

## [0.1.0] - 2025-12-07

### 🚀 Features

- Add MCP test server implementation

### 🐛 Bug Fixes

- Resolve CI clippy warnings and add dependabot

### 💼 Other

- Consolidate dependency updates

### ⚙️ Miscellaneous Tasks

- Add Cargo.lock for reproducible builds

### Added

- Initial project structure
- MCP test server with SSE and Streamable HTTP transports
- 25 test tools for comprehensive client testing
- 8 test resources including static and dynamic content
- 5 test prompts with argument support
- API key authentication via Bearer token
- Docker image for testcontainers integration
