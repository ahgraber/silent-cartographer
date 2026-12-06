# Tasks: implements-disclosure

## code-navigation

- [x] Render an empty `implements` or `implementers` answer with the coverage line instead of the definite-empty line; keep `containers` and `contains` definite.
- [x] Test: an empty `implements` answer for a Rust type that only derives traits, and for a Python method that overrides no method, renders the coverage line and does not call the result definite.
- [x] Test: `implements` of a Rust type with one hand-written trait implementation and several derived traits returns only the hand-written trait.
- [x] Update the `trace --relation` help text, the MCP `trace` tool description, and `docs/commands/trace.md`.
- [x] Add entries under `[Unreleased]` in `CHANGELOG.md` and `mcp/CHANGELOG.md`.
