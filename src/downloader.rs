//! Single-file download (M2).
//!
//! Streams an HTTP response body to disk and prints the audit-spec output
//! lines to stdout. Implements bonuses 1 (`Accept-Encoding: identity`) and
//! 2 (`--timeout`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::Client;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_LENGTH, HeaderMap, HeaderValue};
use tokio::fs::File;
use tokio::io::AsyncWriteExt;
use url::Url;

use crate::config::Config;
use crate::error::WgetError;

// Body streaming uses `reqwest::Response::chunk()` (async, returns
// `Result<Option<Bytes>, Error>`) — no `Stream` adapter is needed, so we
// avoid pulling in `tokio_stream` / `futures_util` (not in the locked
// dependency set).

/// Public entry point: download a single URL according to `cfg`.
///
/// On success prints the audit-spec output to stdout. On a non-success final
/// HTTP status, returns `WgetError::HttpStatus` so the caller can render the
/// stderr message and exit non-zero.
pub async fn download(url: &Url, cfg: &Config) -> Result<(), WgetError> {
    // ---- start-line ----
    println!("start at {}", current_timestamp());

    // ---- build client ----
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));

    let client = Client::builder()
        .default_headers(headers)
        .timeout(Duration::from_secs(cfg.timeout))
        .build()?;

    // ---- send request ----
    let resp = client.get(url.clone()).send().await?;
    let status = resp.status();
    println!(
        "sending request, awaiting response... status {} {}",
        status.as_u16(),
        status.canonical_reason().unwrap_or("")
    );

    if !status.is_success() {
        return Err(WgetError::HttpStatus(
            status.as_u16(),
            status.canonical_reason().unwrap_or("Unknown").to_string(),
        ));
    }

    // ---- content size ----
    let content_length: Option<u64> = resp
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());
    println!("content size: {}", format_content_size(content_length));

    // ---- saving file path ----
    let filename = derive_filename(url);
    let path = PathBuf::from(&filename);
    println!("saving file to: ./{}", filename);

    // ---- stream body to file ----
    write_response_to_file(resp, &path).await?;

    // ---- footer ----
    println!("Downloaded [{url}]");
    println!("finished at {}", current_timestamp());

    Ok(())
}

/// Stream the response body chunk-by-chunk to `path`.
async fn write_response_to_file(mut resp: reqwest::Response, path: &Path) -> Result<(), WgetError> {
    let mut file = File::create(path).await?;
    while let Some(chunk) = resp.chunk().await? {
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested below).
// ---------------------------------------------------------------------------

/// Derive a filename from a URL per the M2 simplification:
/// last non-empty path segment, percent-decoded; else `index.html`.
pub fn derive_filename(url: &Url) -> String {
    let last_segment = url
        .path_segments()
        .and_then(|segs| segs.rev().find(|s| !s.is_empty()))
        .map(|s| percent_decode(s));

    let name = match last_segment {
        Some(s) => s,
        None => return "index.html".to_string(),
    };

    let trimmed = name.trim();

    if trimmed.is_empty() || trimmed == "." || trimmed == ".." || trimmed.contains('/') {
        "index.html".to_string()
    } else {
        trimmed.to_string()
    }
}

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
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Format the `content size:` line value.
/// `content size: <bytes> [~<X>MB]` when known, else `content size: unknown`.
pub fn format_content_size(len: Option<u64>) -> String {
    match len {
        Some(bytes) => {
            let mb = bytes as f64 / 1_000_000.0;
            // Round to nearest integer MB; mirrors audit example "[~20MB]".
            format!("{} [~{}MB]", bytes, mb.round() as u64)
        }
        None => "unknown".to_string(),
    }
}

/// Current local time formatted as `YYYY-MM-DD HH:MM:SS`.
pub fn current_timestamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {

    use super::*;

    // ---- derive_filename ----

    #[test]
    fn derive_filename_simple() {
        let url = Url::parse("https://example.com/path/file.zip").unwrap();
        assert_eq!(derive_filename(&url), "file.zip");
    }

    #[test]
    fn derive_filename_root_path() {
        let url = Url::parse("https://example.com/").unwrap();
        assert_eq!(derive_filename(&url), "index.html");
    }

    #[test]
    fn derive_filename_empty_path() {
        let url = Url::parse("https://example.com").unwrap();
        assert_eq!(derive_filename(&url), "index.html");
    }

    #[test]
    fn derive_filename_trailing_slash_uses_last_segment() {
        let url = Url::parse("https://example.com/dir/").unwrap();
        assert_eq!(derive_filename(&url), "dir");
    }

    #[test]
    fn derive_filename_percent_decoded() {
        let url = Url::parse("https://example.com/hello%20world.txt").unwrap();
        assert_eq!(derive_filename(&url), "hello world.txt");
    }

    #[test]
    fn derive_filename_invalid_url() {
        let url = Url::parse("not a url").unwrap();
        assert_eq!(derive_filename(&url), "index.html");
    }

    #[test]
    fn derive_filename_query_ignored() {
        let url = Url::parse("https://example.com/data.bin?x=1&y=2").unwrap();
        assert_eq!(derive_filename(&url), "data.bin");
    }

    // ---- format_content_size ----

    #[test]
    fn content_size_known() {
        assert_eq!(format_content_size(Some(20_000_000)), "20000000 [~20MB]");
    }

    #[test]
    fn content_size_rounding() {
        // 20_500_000 bytes ≈ 20.5 MB → rounds to 21
        assert_eq!(format_content_size(Some(20_500_000)), "20500000 [~21MB]");
    }

    #[test]
    fn content_size_unknown() {
        assert_eq!(format_content_size(None), "unknown");
    }

    #[test]
    fn content_size_small() {
        assert_eq!(format_content_size(Some(123)), "123 [~0MB]");
    }

    // ---- timestamp ----

    #[test]
    fn current_timestamp_shape() {
        let s = current_timestamp();
        assert_eq!(s.len(), 19, "got: {s}");
        let b = s.as_bytes();
        assert_eq!(b[4], b'-');
        assert_eq!(b[7], b'-');
        assert_eq!(b[10], b' ');
        assert_eq!(b[13], b':');
        assert_eq!(b[16], b':');
        // Each non-separator byte must be an ASCII digit.
        for (i, &c) in b.iter().enumerate() {
            if matches!(i, 4 | 7 | 10 | 13 | 16) {
                continue;
            }
            assert!(c.is_ascii_digit(), "non-digit at {i} in {s}");
        }
    }

    // ---- percent_decode ----

    #[test]
    fn percent_decode_basic() {
        assert_eq!(percent_decode("a%20b"), "a b");
    }

    #[test]
    fn percent_decode_passthrough() {
        assert_eq!(percent_decode("plain.txt"), "plain.txt");
    }
}
