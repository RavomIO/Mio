use mio_embedded::{ComboCommit, ComboOption, ComboboxDraft};

const OPTIONS: &[ComboOption<'static>] = &[
    ComboOption::new(1, "嵌入式"),
    ComboOption::new(2, "嵌入动画"),
    ComboOption::disabled(3, "嵌入排版"),
    ComboOption::new(4, "中文引擎"),
];

fn prefix_filter(opt: &ComboOption<'_>, query: &str) -> bool {
    query.is_empty() || opt.label.starts_with(query)
}

#[test]
fn cjk_prefix_clear_nomatch_and_cancel_preserve_committed_key() {
    let mut cb = ComboboxDraft::<32>::new(Some(4));
    assert_eq!(cb.committed_key(), Some(4));

    // Typing a CJK prefix updates only the draft, never the committed key.
    cb.set_query("嵌入");
    assert_eq!(cb.query(), "嵌入");
    assert!(cb.is_open());
    assert!(cb.is_query_dirty());
    assert_eq!(cb.committed_key(), Some(4));
    assert_eq!(cb.active_candidate(), None);

    // Moving highlight still does not commit.
    assert_eq!(cb.move_active(1, OPTIONS, prefix_filter), Some(0));
    assert_eq!(cb.move_active(1, OPTIONS, prefix_filter), Some(1));
    assert_eq!(cb.committed_key(), Some(4));

    // Query with no match cannot commit and leaves committed key unchanged.
    cb.set_query("支持");
    assert_eq!(cb.confirm(OPTIONS, prefix_filter), ComboCommit::NoMatch);
    assert_eq!(cb.committed_key(), Some(4));

    // Clearing query preserves committed key.
    cb.clear_query();
    assert_eq!(cb.query(), "");
    assert!(!cb.is_query_dirty());
    assert_eq!(cb.committed_key(), Some(4));

    // Cancel discards draft and closes popup without touching committed key.
    cb.append_query("嵌入");
    cb.cancel();
    assert_eq!(cb.query(), "");
    assert!(!cb.is_open());
    assert!(!cb.is_query_dirty());
    assert_eq!(cb.committed_key(), Some(4));
}

#[test]
fn same_frame_type_then_confirm_enforces_current_candidates_and_disabled() {
    let mut cb = ComboboxDraft::<32>::new(Some(4));

    // Narrow to "嵌入": candidates are [1:嵌入式, 2:嵌入动画, 3:嵌入排版 (disabled)].
    cb.set_query("嵌入");

    // Key 4 (中文引擎) is no longer in the filtered candidate set.
    assert_eq!(cb.confirm_key(4, OPTIONS, prefix_filter), ComboCommit::NoMatch);
    assert_eq!(cb.committed_key(), Some(4));

    // Disabled candidate (index 2 / key 3) cannot be selected.
    assert_eq!(cb.confirm_at(2, OPTIONS, prefix_filter), ComboCommit::Disabled);
    assert_eq!(cb.confirm_key(3, OPTIONS, prefix_filter), ComboCommit::Disabled);
    assert_eq!(cb.committed_key(), Some(4));

    // Valid enabled candidate (index 1: 嵌入动画) commits cleanly and resets draft.
    assert_eq!(cb.confirm_at(1, OPTIONS, prefix_filter), ComboCommit::Committed(2));
    assert_eq!(cb.committed_key(), Some(2));
    assert_eq!(cb.query(), "");
    assert!(!cb.is_open());
    assert!(!cb.is_query_dirty());
}
