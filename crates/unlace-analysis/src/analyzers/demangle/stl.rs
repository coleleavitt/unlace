//! Recognition of C++ Standard Library container types from demangled names.
//!
//! The Itanium C++ ABI mangles every member function with the fully qualified
//! class name, template arguments included, so a demangled signature such as
//! `std::vector<int, std::allocator<int> >::push_back` exposes both the
//! container kind (`vector`) and its element type (`int`). This module takes
//! the namespace path and class name produced by the demangler and returns a
//! conservative container label such as `std::vector<int>`.
//!
//! The recogniser is name-driven and fires only when the leading namespace is
//! `std`. The layout matchers at the bottom are pure field-shape checks that a
//! caller may use as a corroborating signal; they never decide a name alone.
//! Nothing calls this module yet: it is a port of the archived recogniser and
//! is wired only once a corpus measurement justifies it (issue #1343).

/// A recognised C++ Standard Library container type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StlType {
    /// `std::vector<T>`: three pointers (begin, end, end_cap).
    Vector { elem: String },
    /// `std::basic_string<char, ...>` (`std::string`): pointer, size, capacity.
    String,
    /// `std::basic_string` over a non-`char` character type.
    BasicString { char_type: String },
    /// `std::map<K, V>`: node-based ordered map.
    Map { key: String, value: String },
    /// `std::set<K>`: node-based ordered set.
    Set { elem: String },
    /// `std::unordered_map<K, V>`: hash-bucketed map.
    UnorderedMap { key: String, value: String },
    /// `std::unordered_set<K>`: hash-bucketed set.
    UnorderedSet { elem: String },
    /// `std::list<T>`: doubly linked list.
    List { elem: String },
    /// `std::deque<T>`: double-ended queue.
    Deque { elem: String },
    /// `std::array<T, N>`: stack-allocated array.
    Array { elem: String, size: String },
    /// `std::shared_ptr<T>`: reference-counted pointer.
    SharedPtr { pointee: String },
    /// `std::weak_ptr<T>`: non-owning weak reference.
    WeakPtr { pointee: String },
    /// `std::unique_ptr<T>`: single-owner pointer.
    UniquePtr { pointee: String },
    /// `std::function<R(Args...)>`: type-erased callable wrapper.
    Function { signature: String },
}

impl StlType {
    /// Render the type as it should appear in C-like output, e.g.
    /// `std::vector<int>` or `std::shared_ptr<Foo>`.
    pub fn display(&self) -> String {
        match self {
            StlType::Vector { elem } => format!("std::vector<{}>", elem),
            StlType::String => "std::string".to_string(),
            StlType::BasicString { char_type } => match char_type.as_str() {
                "char" => "std::string".to_string(),
                "wchar_t" => "std::wstring".to_string(),
                "char16_t" => "std::u16string".to_string(),
                "char32_t" => "std::u32string".to_string(),
                other => format!("std::basic_string<{}>", other),
            },
            StlType::Map { key, value } => format!("std::map<{}, {}>", key, value),
            StlType::Set { elem } => format!("std::set<{}>", elem),
            StlType::UnorderedMap { key, value } => {
                format!("std::unordered_map<{}, {}>", key, value)
            }
            StlType::UnorderedSet { elem } => format!("std::unordered_set<{}>", elem),
            StlType::List { elem } => format!("std::list<{}>", elem),
            StlType::Deque { elem } => format!("std::deque<{}>", elem),
            StlType::Array { elem, size } => format!("std::array<{}, {}>", elem, size),
            StlType::SharedPtr { pointee } => format!("std::shared_ptr<{}>", pointee),
            StlType::WeakPtr { pointee } => format!("std::weak_ptr<{}>", pointee),
            StlType::UniquePtr { pointee } => format!("std::unique_ptr<{}>", pointee),
            StlType::Function { signature } => format!("std::function<{}>", signature),
        }
    }

    /// Size in bytes on a 64-bit target when it is fixed by the container
    /// kind alone (the libcxx layouts). Node-based containers and arrays
    /// depend on the element type, so they return `None`.
    pub fn size_bytes(&self) -> Option<u64> {
        match self {
            StlType::Vector { .. } | StlType::String | StlType::BasicString { .. } => Some(24),
            StlType::SharedPtr { .. } | StlType::WeakPtr { .. } => Some(16),
            StlType::UniquePtr { .. } => Some(8),
            StlType::Function { .. } => Some(32),
            StlType::Map { .. }
            | StlType::Set { .. }
            | StlType::UnorderedMap { .. }
            | StlType::UnorderedSet { .. }
            | StlType::List { .. }
            | StlType::Deque { .. }
            | StlType::Array { .. } => None,
        }
    }
}

/// Recognise a Standard Library container from a demangled name.
///
/// `namespaces` is the qualifier path with the templated class as its last
/// segment (for example `["std", "vector<int, std::allocator<int> >"]`), and
/// `class_name` is the bare class identifier (`"vector"`). Returns `None`
/// unless the first namespace is `std`, the class is a known container, and
/// its template arguments parse. Anything else keeps the caller's fallback.
pub fn recognize_stl(namespaces: &[&str], class_name: &str) -> Option<StlType> {
    if namespaces.first().copied() != Some("std") {
        return None;
    }
    let templated = namespaces.last()?;
    let args = extract_template_args(templated)?;

    match class_name {
        "vector" => Some(StlType::Vector {
            elem: args.first()?.clone(),
        }),
        "basic_string" => {
            let char_type = args.first()?.clone();
            if char_type == "char" {
                Some(StlType::String)
            } else {
                Some(StlType::BasicString { char_type })
            }
        }
        "map" => Some(StlType::Map {
            key: args.first()?.clone(),
            value: args.get(1)?.clone(),
        }),
        "set" => Some(StlType::Set {
            elem: args.first()?.clone(),
        }),
        "unordered_map" => Some(StlType::UnorderedMap {
            key: args.first()?.clone(),
            value: args.get(1)?.clone(),
        }),
        "unordered_set" => Some(StlType::UnorderedSet {
            elem: args.first()?.clone(),
        }),
        "list" => Some(StlType::List {
            elem: args.first()?.clone(),
        }),
        "deque" => Some(StlType::Deque {
            elem: args.first()?.clone(),
        }),
        "array" => Some(StlType::Array {
            elem: args.first()?.clone(),
            size: args.get(1)?.clone(),
        }),
        "shared_ptr" => Some(StlType::SharedPtr {
            pointee: args.first()?.clone(),
        }),
        "weak_ptr" => Some(StlType::WeakPtr {
            pointee: args.first()?.clone(),
        }),
        "unique_ptr" => Some(StlType::UniquePtr {
            pointee: args.first()?.clone(),
        }),
        "function" => Some(StlType::Function {
            signature: args.first()?.clone(),
        }),
        _ => None,
    }
}

/// Top-level template arguments of a string such as
/// `vector<int, std::allocator<int> >`, each trimmed, with nested arguments
/// kept verbatim. `None` when there is no `<` or the brackets are unbalanced.
fn extract_template_args(s: &str) -> Option<Vec<String>> {
    let open = s.find('<')?;
    let bytes = s.as_bytes();
    let mut depth = 0i32;
    let mut close = None;
    for (i, &b) in bytes.iter().enumerate().skip(open) {
        match b {
            b'<' => depth += 1,
            b'>' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    Some(split_top_level_commas(&s[open + 1..close]))
}

/// Split on commas at template depth zero, trimming each piece and dropping
/// an empty tail.
fn split_top_level_commas(s: &str) -> Vec<String> {
    let bytes = s.as_bytes();
    let mut depth = 0i32;
    let mut start = 0usize;
    let mut out = Vec::new();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'<' => depth += 1,
            b'>' if depth > 0 => depth -= 1,
            b',' if depth == 0 => {
                out.push(s[start..i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
    }
    let tail = s[start..].trim();
    if !tail.is_empty() {
        out.push(tail.to_string());
    }
    out
}

/// Whether a `(offset, size)` field layout is three 8-byte slots at 0, 8, 16:
/// the `std::vector<T>` layout on a 64-bit target.
pub fn looks_like_vector_layout(fields: &[(u64, u8)]) -> bool {
    fields == [(0, 8), (8, 8), (16, 8)]
}

/// Whether a field layout matches the libcxx long-string `std::string` shape.
/// It is byte-identical to the vector shape, so the demangled name must
/// disambiguate.
pub fn looks_like_string_layout(fields: &[(u64, u8)]) -> bool {
    fields == [(0, 8), (8, 8), (16, 8)]
}

/// Whether a field layout matches `std::shared_ptr<T>`: an object pointer and
/// a control-block pointer at offsets 0 and 8.
pub fn looks_like_shared_ptr_layout(fields: &[(u64, u8)]) -> bool {
    fields == [(0, 8), (8, 8)]
}

/// Whether a field layout matches `std::unique_ptr<T>` with the default
/// deleter: a single 8-byte pointer at offset 0.
pub fn looks_like_unique_ptr_layout(fields: &[(u64, u8)]) -> bool {
    fields == [(0, 8)]
}

#[cfg(test)]
mod tests;
