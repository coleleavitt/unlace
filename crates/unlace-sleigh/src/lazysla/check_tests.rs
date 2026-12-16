use super::*;

#[test]
fn a_layout_the_stream_cannot_back_is_refused() {
    let ok = Layout {
        templates: 4,
        rest: vec![Span { start: 0, end: 8 }],
        ..Layout::default()
    };
    assert!(ok.check(8).is_ok());
    let templates = Layout {
        templates: usize::MAX / 2,
        ..Layout::default()
    };
    assert!(templates.check(8).is_err());
    let run = Layout {
        rest: vec![Span {
            start: 0,
            end: usize::MAX / 2,
        }],
        ..Layout::default()
    };
    assert!(run.check(8).is_err());
    let overlapping = Layout {
        rest: vec![Span { start: 0, end: 8 }; 3],
        ..Layout::default()
    };
    assert!(overlapping.check(8).is_err());
}
