---
name: mcp-client-testing
description: Exercise an MCP client against the MCP test server, one protocol capability at a time
license: MIT
---

# MCP client testing

Use this skill when validating an MCP client implementation against the MCP
test server.

1. Connect with the lifecycle your client supports: `initialize` for protocol
   versions up to `2025-11-25`, `server/discover` for `2026-07-28`.
2. Walk the capability checklist in `references/checklist.md`.
3. Compare what your client negotiated with `references/protocol/versions.md`.

Every tool on the server is deterministic unless its description says
otherwise, so results can be asserted on directly.
