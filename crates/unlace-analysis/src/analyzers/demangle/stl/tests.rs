use super::*;

#[test]
fn vector_element_is_first_template_argument() {
    let got = recognize_stl(&["std", "vector<int, std::allocator<int> >"], "vector");
    assert_eq!(
        got,
        Some(StlType::Vector {
            elem: "int".to_string()
        })
    );
}

#[test]
fn nested_template_argument_is_kept_whole() {
    let got = recognize_stl(
        &[
            "std",
            "vector<std::pair<int, int>, std::allocator<std::pair<int, int> > >",
        ],
        "vector",
    );
    assert_eq!(
        got,
        Some(StlType::Vector {
            elem: "std::pair<int, int>".to_string()
        })
    );
}

#[test]
fn char_basic_string_collapses_to_std_string() {
    let got = recognize_stl(
        &[
            "std",
            "basic_string<char, std::char_traits<char>, std::allocator<char> >",
        ],
        "basic_string",
    );
    assert_eq!(got, Some(StlType::String));
}

#[test]
fn wide_basic_string_keeps_char_type() {
    let got = recognize_stl(
        &[
            "std",
            "basic_string<wchar_t, std::char_traits<wchar_t>, std::allocator<wchar_t> >",
        ],
        "basic_string",
    );
    assert_eq!(
        got,
        Some(StlType::BasicString {
            char_type: "wchar_t".to_string()
        })
    );
}

#[test]
fn map_takes_key_and_value() {
    let got = recognize_stl(
        &[
            "std",
            "map<int, std::string, std::less<int>, std::allocator<int> >",
        ],
        "map",
    );
    assert_eq!(
        got,
        Some(StlType::Map {
            key: "int".to_string(),
            value: "std::string".to_string()
        })
    );
}

#[test]
fn array_takes_element_and_size() {
    let got = recognize_stl(&["std", "array<double, 4>"], "array");
    assert_eq!(
        got,
        Some(StlType::Array {
            elem: "double".to_string(),
            size: "4".to_string()
        })
    );
}

#[test]
fn shared_ptr_takes_pointee() {
    let got = recognize_stl(&["std", "shared_ptr<Foo>"], "shared_ptr");
    assert_eq!(
        got,
        Some(StlType::SharedPtr {
            pointee: "Foo".to_string()
        })
    );
}

#[test]
fn non_std_namespace_is_rejected() {
    assert_eq!(recognize_stl(&["mylib", "vector<int>"], "vector"), None);
}

#[test]
fn unknown_class_is_rejected() {
    assert_eq!(recognize_stl(&["std", "span<int>"], "span"), None);
}

#[test]
fn unbalanced_brackets_are_rejected() {
    assert_eq!(recognize_stl(&["std", "vector<int"], "vector"), None);
}

#[test]
fn missing_template_arguments_are_rejected() {
    assert_eq!(recognize_stl(&["std", "vector"], "vector"), None);
}

#[test]
fn display_spells_container_with_std_prefix() {
    let v = StlType::Vector {
        elem: "int".to_string(),
    };
    assert_eq!(v.display(), "std::vector<int>");
    assert_eq!(StlType::String.display(), "std::string");
    assert_eq!(
        StlType::BasicString {
            char_type: "char16_t".to_string()
        }
        .display(),
        "std::u16string"
    );
}

#[test]
fn size_bytes_fixed_only_for_libcxx_layouts() {
    assert_eq!(StlType::String.size_bytes(), Some(24));
    assert_eq!(
        StlType::SharedPtr {
            pointee: "Foo".to_string()
        }
        .size_bytes(),
        Some(16)
    );
    assert_eq!(
        StlType::Map {
            key: "int".to_string(),
            value: "int".to_string()
        }
        .size_bytes(),
        None
    );
}

#[test]
fn layout_matchers_accept_exact_shapes_only() {
    assert!(looks_like_vector_layout(&[(0, 8), (8, 8), (16, 8)]));
    assert!(!looks_like_vector_layout(&[(0, 8), (8, 8)]));
    assert!(looks_like_shared_ptr_layout(&[(0, 8), (8, 8)]));
    assert!(looks_like_unique_ptr_layout(&[(0, 8)]));
    assert!(!looks_like_unique_ptr_layout(&[(0, 4)]));
}
