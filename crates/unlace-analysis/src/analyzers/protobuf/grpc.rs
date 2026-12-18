//! gRPC method paths: the `/package.Service/Method` string every generated
//! client stub sends as the HTTP/2 `:path`.
//!
//! A path is kept when it is a whole NUL-terminated string (so a prefix of a
//! longer file path is not), its service and method names are UpperCamel
//! identifiers (a capital first, a lower-case letter somewhere), and its
//! package is a dotted identifier list.

use memchr::memchr_iter;

use super::descriptor::is_identifier;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrpcMethod {
    /// Offset of the leading `/` in the region.
    pub offset: usize,
    /// Bytes of the path, without its NUL.
    pub len: usize,
    pub package: Option<String>,
    pub service: String,
    pub method: String,
}

impl GrpcMethod {
    /// `package.Service`, or `Service` without a package.
    pub fn full_service(&self) -> String {
        match &self.package {
            Some(p) => format!("{p}.{}", self.service),
            None => self.service.clone(),
        }
    }

    pub fn path(&self) -> String {
        format!("/{}/{}", self.full_service(), self.method)
    }
}

/// An UpperCamel name: an identifier with a leading capital and a
/// lower-case letter somewhere (`CODE_TYPE` is a constant, not a service).
fn upper_ident(s: &str) -> bool {
    is_identifier(s)
        && s.as_bytes()[0].is_ascii_uppercase()
        && s.bytes().any(|b| b.is_ascii_lowercase())
}

/// Parse `path` (no NUL) as a method path.
pub fn parse(path: &str) -> Option<(Option<String>, String, String)> {
    let rest = path.strip_prefix('/')?;
    let (full, method) = rest.split_once('/')?;
    if !upper_ident(method) {
        return None;
    }
    let (package, service) = match full.rsplit_once('.') {
        Some((p, s)) => {
            if !p.split('.').all(is_identifier) {
                return None;
            }
            (Some(p.to_string()), s)
        }
        None => (None, full),
    };
    upper_ident(service).then(|| (package, service.to_string(), method.to_string()))
}

/// Every method path in `data`.
pub fn scan(data: &[u8]) -> Vec<GrpcMethod> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for nul in memchr_iter(0, data) {
        let s = &data[start..nul];
        let at = start;
        start = nul + 1;
        if s.len() < 4 || s[0] != b'/' || s.len() > 512 {
            continue;
        }
        let Ok(text) = std::str::from_utf8(s) else {
            continue;
        };
        if let Some((package, service, method)) = parse(text) {
            out.push(GrpcMethod {
                offset: at,
                len: s.len(),
                package,
                service,
                method,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_paths_only() {
        let data =
            b"\0/helloworld.Greeter/SayHello\0/Echo/Ping\0x/a.B/C\0/tmp.X/Data/more\0/a.b/C\0/CODE_TYPE/CODE_AGE\0";
        let got: Vec<String> = scan(data).iter().map(GrpcMethod::path).collect();
        assert_eq!(got, ["/helloworld.Greeter/SayHello", "/Echo/Ping"]);
        assert_eq!(scan(data)[0].offset, 1);
    }
}
