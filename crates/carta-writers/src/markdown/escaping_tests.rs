use super::{MarkdownConfig, State};
use carta_core::{Extension, Extensions, WrapMode};

fn state(extensions: Extensions, cmark: bool) -> State {
    State::new(
        MarkdownConfig {
            extensions,
            cmark,
            notebook: false,
            tab_stop: 4,
        },
        72,
        WrapMode::Auto,
    )
}

#[test]
fn citation_marker_sees_word_start_after_a_verbatim_run() {
    let state = state(Extensions::from_list(&[Extension::Citations]), false);
    assert_eq!(state.escape_str("see @cite"), "see \\@cite");
    assert_eq!(state.escape_str("user@host"), "user@host");
}

#[test]
fn underscore_escaping_depends_on_neighbors_across_verbatim_runs() {
    let intraword = state(Extensions::empty(), true);
    assert_eq!(intraword.escape_str("snake_case"), "snake_case");
    assert_eq!(intraword.escape_str("a _b"), "a \\_b");
    let plain = state(Extensions::empty(), false);
    assert_eq!(plain.escape_str("snake_case"), "snake\\_case");
}

#[test]
fn backslash_is_doubled_unless_an_alphanumeric_follows() {
    let cmark = state(Extensions::empty(), true);
    assert_eq!(cmark.escape_str("a\\b"), "a\\b");
    assert_eq!(cmark.escape_str("\\x\\"), "\\x\\\\");
    assert_eq!(cmark.escape_str("x\\\\"), "x\\\\\\\\");
    assert_eq!(cmark.escape_str("\\*"), "\\\\\\*");
    assert_eq!(cmark.escape_str("a\\#b a\\~b"), "a\\\\#b a\\\\~b");
    assert_eq!(cmark.escape_str("a\\ b"), "a\\\\ b");
    let smart = state(Extensions::from_list(&[Extension::Smart]), true);
    assert_eq!(smart.escape_str("\\\u{2019}"), "\\\\'");
}

#[test]
fn colon_runs_are_escaped_only_with_fenced_divs() {
    let fenced = state(Extensions::from_list(&[Extension::FencedDivs]), true);
    assert_eq!(fenced.escape_str("a:::b ::"), "a\\:::b ::");
    assert_eq!(fenced.escape_str("::::"), "\\::::");
    assert_eq!(fenced.escape_str("\\:::"), "\\\\\\:::");
    let plain = state(Extensions::empty(), true);
    assert_eq!(plain.escape_str("a:::b"), "a:::b");
}

#[test]
fn an_escaped_bang_leaves_the_bracket_after_it_bare() {
    let state = state(Extensions::empty(), false);
    assert_eq!(state.escape_str("a![b]"), "a\\![b\\]");
    assert_eq!(state.escape_str("a[b"), "a\\[b");
}
