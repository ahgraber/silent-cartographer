# Design: prek-0-6-shims

## Verification Overrides

- **Finding:** run `2026-12-14-215442-fd1eba9-dirty` is advisory because the working tree held uncommitted spec files of other changes (`.specs/changes/multi-language-builds/proposal.md`, `.specs/changes/skill-and-mcp-install/`, `.specs/changes/user-onboarding/`).
  **Stage:** verify **Reason:** none of those files belongs to this change or touches its code or specs, so the run checked this change's committed state.
  **Constraints:** applies to that run only; any change to this change's code or specs after `fd1eba9` still needs a new run.
  **Follow-up task:** none.
  **Approved by:** user **Recorded:** 2026-12-14
