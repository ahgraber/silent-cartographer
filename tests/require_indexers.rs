//! The shared skip helper: a missing tool fails the test when `C10R_REQUIRE_INDEXERS` is set and is
//! skipped otherwise.

mod support;

#[test]
#[should_panic(expected = "C10R_REQUIRE_INDEXERS is set, but no-such-tool-c10r not installed")]
fn a_missing_tool_fails_when_indexers_are_required() {
    support::tool_present_or_skip_with(false, "no-such-tool-c10r not installed", true);
}

#[test]
fn a_missing_tool_is_skipped_when_indexers_are_not_required() {
    assert!(!support::tool_present_or_skip_with(
        false,
        "no-such-tool-c10r not installed",
        false
    ));
}

#[test]
fn a_present_tool_passes_either_way() {
    assert!(support::tool_present_or_skip_with(true, "unused", true));
    assert!(support::tool_present_or_skip_with(true, "unused", false));
}
