//! Filename derivation from URL and HTTP response headers.
//!
//! Priority order:
//! 1. `Content-Disposition: filename*=UTF-8''...` (RFC 5987, percent-encoded UTF-8)
//! 2. `Content-Disposition: filename=...` (plain or quoted fallback)
//! 3. Last non-empty percent-decoded path segment of the URL.
//! 4. `index.html` when nothing else applies.
//!
//! All results are sanitized: any directory component is stripped, `.` and
//! `..` are rejected, and an empty result becomes `index.html`.

use std::path::{Path, PathBuf};

use url::Url;

/// Derive a save filename from the response headers + URL.
///
/// `content_disposition` is the raw `Content-Disposition` header value,f
/// or `None` if the server did not send one.
pub fn derive_filename(url: &Url, content_disposition: Option<&str>) -> String {
    if let Some(header) = content_disposition
        && let Some(name) = filename_from_content_disposition(header)
    {
        return sanitize(&name);
    }

    let last_segment = url
        .path_segments()
        .and_then(|segs| segs.rev().find(|s| !s.is_empty()))
        .map(percent_decode);

    match last_segment {
        Some(s) => sanitize(&s),
        None => "index.html".to_string(),
    }
}

/// Resolve the directory prefix to a concrete path, expanding a leading `~`
/// to the value of `$HOME` when present.
pub fn resolve_directory(prefix: &str) -> PathBuf {
    if let Some(rest) = prefix.strip_prefix('~')
        && let Ok(home) = std::env::var("HOME")
    {
        let trimmed = rest.strip_prefix('/').unwrap_or(rest);
        if trimmed.is_empty() {
            return PathBuf::from(home);
        }
        return Path::new(&home).join(trimmed);
    }
    PathBuf::from(prefix)
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/// Minimal percent-decoder: decodes `%XX` triplets into bytes, then
/// interprets the result as UTF-8 (replacing invalid sequences).
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((h << 4) | l); // combine high nibble and low nibble into one byte
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse a `Content-Disposition` header value and extract the filename.
///
/// Looks for `filename*=UTF-8''<value>` (RFC 5987) first, then falls back to
/// `filename="<value>"` or unquoted `filename=<value>`.
fn filename_from_content_disposition(header: &str) -> Option<String> {
    if let Some(name) = extract_param_star(header) {
        return Some(name);
    }
    extract_param_plain(header)
}

/// Extract `filename*=UTF-8''<value>` (case-insensitive parameter name).
fn extract_param_star(header: &str) -> Option<String> {
    let lower = header.to_ascii_lowercase();
    let key = "filename*=";
    let idx = lower.find(key)?;
    let rest = &header[idx + key.len()..];

    // Expect `<charset>'<lang>'<value>` per RFC 5987. We only honour UTF-8.
    let lower_rest = rest.to_ascii_lowercase();
    let prefix = "utf-8''";
    if !lower_rest.starts_with(prefix) {
        return None;
    }
    let value = &rest[prefix.len()..];
    let value = value.split(';').next().unwrap_or(value).trim();
    if value.is_empty() {
        return None;
    }
    Some(percent_decode(value))
}

/// Extract `filename=<value>` (quoted or unquoted, case-insensitive name).
fn extract_param_plain(header: &str) -> Option<String> {
    let lower = header.to_ascii_lowercase();
    let key = "filename=";
    let idx = lower.find(key)?;

    let rest = &header[idx + key.len()..];
    let value = if let Some(stripped) = rest.strip_prefix('"') {
        let end = stripped.find('"')?;
        &stripped[..end]
    } else {
        rest.split(';').next().unwrap_or(rest).trim()
    };

    if value.is_empty() {
        return None;
    }
    Some(value.to_string())
}

/// Strip directory components, reject `.` / `..` / empty → `index.html`.
fn sanitize(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "index.html".to_string();
    }

    // Take basename only — strips any `dir/` or `../` prefix.
    let basename = Path::new(trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");

    let basename = basename.trim();

    if basename.is_empty()
        || basename == "."
        || basename == ".."
        || basename.contains('/')
        || basename.contains('\\')
    {
        return "index.html".to_string();
    }

    basename.to_string()
}

/// Convert a single ASCII hex digit byte to its numeric value (`0`–`15`),
/// returning `None` for non-hex characters.
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).expect("test URL must parse")
    }

    // ---- resolve_directory ----

    #[test]
    fn resolve_directory_plain() {
        assert_eq!(resolve_directory("./out"), PathBuf::from("./out"));
    }

    #[test]
    fn resolve_directory_dot() {
        assert_eq!(resolve_directory("."), PathBuf::from("."));
    }

    #[test]
    fn resolve_directory_tilde_expands() {
        // SAFETY: setting an environment variable is unsafe in Rust 2024.
        unsafe {
            std::env::set_var("HOME", "/tmp/wget-test-home");
        }
        assert_eq!(
            resolve_directory("~/downloads"),
            PathBuf::from("/tmp/wget-test-home/downloads")
        );
    }

    #[test]
    fn resolve_directory_tilde_only() {
        // SAFETY: setting an environment variable is unsafe in Rust 2024.
        unsafe {
            std::env::set_var("HOME", "/tmp/wget-test-home2");
        }
        assert_eq!(
            resolve_directory("~"),
            PathBuf::from("/tmp/wget-test-home2")
        );
    }

    // -------- derive_filename: URL only --------

    #[test]
    fn derive_filename_from_url_simple() {
        assert_eq!(
            derive_filename(&url("https://example.com/path/file.zip"), None),
            "file.zip"
        );
    }

    #[test]
    fn derive_filename_from_url_query_stripped() {
        assert_eq!(
            derive_filename(&url("https://example.com/data.bin?x=1&y=2"), None),
            "data.bin"
        );
    }

    #[test]
    fn derive_filename_from_url_root() {
        assert_eq!(
            derive_filename(&url("https://example.com/"), None),
            "index.html"
        );
    }

    #[test]
    fn derive_filename_from_url_no_path() {
        assert_eq!(
            derive_filename(&url("https://example.com"), None),
            "index.html"
        );
    }

    #[test]
    fn derive_filename_from_url_percent_decoded() {
        assert_eq!(
            derive_filename(&url("https://example.com/hello%20world.txt"), None),
            "hello world.txt"
        );
    }

    // -------- derive_filename: Content-Disposition --------

    #[test]
    fn derive_filename_content_disposition_quoted() {
        assert_eq!(
            derive_filename(
                &url("https://example.com/x"),
                Some("attachment; filename=\"report.pdf\""),
            ),
            "report.pdf"
        );
    }

    #[test]
    fn derive_filename_content_disposition_unquoted() {
        assert_eq!(
            derive_filename(
                &url("https://example.com/x"),
                Some("attachment; filename=report.pdf"),
            ),
            "report.pdf"
        );
    }

    #[test]
    fn derive_filename_content_disposition_star() {
        assert_eq!(
            derive_filename(
                &url("https://example.com/x"),
                Some("attachment; filename*=UTF-8''report%20final.pdf"),
            ),
            "report final.pdf"
        );
    }

    #[test]
    fn derive_filename_content_disposition_path_stripped() {
        assert_eq!(
            derive_filename(
                &url("https://example.com/x"),
                Some("attachment; filename=\"/etc/passwd\""),
            ),
            "passwd"
        );
    }

    #[test]
    fn derive_filename_content_disposition_star_preferred() {
        // When both are present, the star form wins.
        assert_eq!(
            derive_filename(
                &url("https://example.com/x"),
                Some("attachment; filename=\"plain.txt\"; filename*=UTF-8''fancy%20name.txt"),
            ),
            "fancy name.txt"
        );
    }

    #[test]
    fn derive_filename_content_disposition_case_insensitive() {
        assert_eq!(
            derive_filename(
                &url("https://example.com/x"),
                Some("ATTACHMENT; FILENAME=\"report.pdf\""),
            ),
            "report.pdf"
        );
    }

    // -------- derive_filename: sanitization --------

    #[test]
    fn derive_filename_sanitize_dotdot() {
        assert_eq!(
            derive_filename(
                &url("https://example.com/x"),
                Some("attachment; filename=\"..\""),
            ),
            "index.html"
        );
    }

    #[test]
    fn derive_filename_sanitize_dot() {
        assert_eq!(
            derive_filename(
                &url("https://example.com/x"),
                Some("attachment; filename=\".\""),
            ),
            "index.html"
        );
    }

    #[test]
    fn derive_filename_sanitize_traversal_prefix() {
        assert_eq!(
            derive_filename(
                &url("https://example.com/x"),
                Some("attachment; filename=\"../../etc/passwd\""),
            ),
            "passwd"
        );
    }

    #[test]
    fn derive_filename_sanitize_empty() {
        assert_eq!(
            derive_filename(
                &url("https://example.com/x"),
                Some("attachment; filename=\"\""),
            ),
            "x"
        );
    }

    // -------- percent_decode --------

    #[test]
    fn percent_decode_basic() {
        assert_eq!(percent_decode("a%20b"), "a b");
    }

    #[test]
    fn percent_decode_passthrough() {
        assert_eq!(percent_decode("plain.txt"), "plain.txt");
    }

    #[test]
    fn percent_decode_invalid_triplet_passthrough() {
        assert_eq!(percent_decode("a%ZZb"), "a%ZZb");
    }

    #[test]
    fn percent_decode_uppercase_hex() {
        assert_eq!(percent_decode("%2F"), "/");
    }

    #[test]
    fn percent_decode_lowercase_hex() {
        assert_eq!(percent_decode("%2f"), "/");
    }

    #[test]
    fn percent_decode_multibyte_utf8() {
        // %C3%A9 is the UTF-8 encoding of é (U+00E9).
        assert_eq!(percent_decode("%C3%A9"), "é");
    }

    #[test]
    fn percent_decode_truncated_triplet_at_end() {
        // A `%` with fewer than two hex digits remaining must pass through as-is.
        assert_eq!(percent_decode("a%2"), "a%2");
    }
}
