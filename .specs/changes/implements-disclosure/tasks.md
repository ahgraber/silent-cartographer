# Tasks: implements-disclosure

## code-navigation

- [ ] Render an empty `implements` or `implementers` answer with the coverage line instead of the definite-empty line; keep `containers` and `contains` definite.
- [ ] Test: an empty `implements` answer for a Rust type that only derives traits, and for a Python method that overrides no method, renders the coverage line and does not call the result definite.
- [ ] Test: `implements` of a Rust type with one hand-written trait implementation and several derived traits returns only the hand-written trait.
- [ ] Update the `trace --relation` help text, the MCP `trace` tool description, and `docs/commands/trace.md`.
- [ ] Add entries under `[Unreleased]` in `CHANGELOG.md` and `mcp/CHANGELOG.md`.
