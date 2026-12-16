use super::*;

fn member(stored: &str) -> Member<'static> {
    Member {
        name: stored.to_string(),
        stored: stored.to_string(),
        data: &[],
        file: None,
        packed: None,
        size: 0,
        object: OnceCell::new(),
    }
}

#[test]
fn a_repeat_selector_never_names_another_member() {
    let mut members = vec![member("foo"), member("foo#1"), member("foo")];
    number_repeats(&mut members);
    let names: Vec<&str> = members.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["foo#2", "foo#1", "foo#3"]);
}
