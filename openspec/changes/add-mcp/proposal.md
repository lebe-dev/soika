# Proposal

## Why

Integrations that use the Model Context Protocol (MCP) need access to Soika's public API operations. They also need a way to discover what their API token permits.

## What changes

- Expose MCP at `/api/mcp` over Streamable HTTP in the Soika binary.
- Use existing public API bearer tokens. Require `PUBLIC_API_ENABLED=true` and `MCP_ENABLED=true` to enable the MCP endpoint. `MCP_ENABLED` defaults to `false`.
- Place the MCP card immediately after API Tokens in the admin service settings. Show availability, disabled prerequisites, and connection instructions with the full endpoint URL and bearer authentication.
- Provide an MCP tool for each public API v1 operation. Apply the same authorization rules through both interfaces.
- Add a `get_permissions` tool that describes the current token's scope, mode, and permitted operations with their conditions.

## Capabilities

### New capabilities

- `mcp` covers the HTTP endpoint, public API parity, and token permission discovery.

### Modified capabilities

## Impact

This change depends on `add-public-api` for the public API v1 contract, including writes. It affects backend routing, shared public API operations, admin settings, and operator documentation. Existing API tokens work with both interfaces.
