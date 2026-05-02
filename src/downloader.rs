//! Single-file download (M2).
//!
//! Streams an HTTP response body to disk and prints the audit-spec output
//! lines to stdout. Implements bonuses 1 (`Accept-Encoding: identity`) and
//! 2 (`--timeout`).

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::Client;
use reqwest::header::{
    ACCEPT_ENCODING, CONTENT_DISPOSITION, CONTENT_LENGTH, HeaderMap, HeaderValue,
};
use tokio::fs::File;
use tokio::io::AsyncWriteExt;
use url::Url;

use crate::config::Config;
use crate::error::WgetError;
use crate::filename::{derive_filename, resolve_directory};
use crate::progress::ProgressBar;
use crate::rate_limiter::RateLimiter;

// Body streaming uses `reqwest::Response::chunk()` (async, returns
// `Result<Option<Bytes>, Error>`) — no `Stream` adapter is needed, so we
// avoid pulling in `tokio_stream` / `futures_util` (not in the locked
// dependency set).

/// Download a single URL according to `cfg`, printing the 6-line audit log
/// to stdout and a live progress bar to stderr (TTY-gated).
pub async fn download(url: &Url, cfg: &Config) -> Result<(), WgetError> {
    println!("start at {}", current_timestamp());

    // ---- build client ----
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));

    let client = Client::builder()
        .default_headers(headers)
        .connect_timeout(Duration::from_secs(cfg.timeout))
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
    let cd_header = resp
        .headers()
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let source_filename = derive_filename(url, cd_header.as_deref());

    let mut filename = match &cfg.output_document {
        Some(file) => file.clone(),
        None => source_filename.clone(),
    };

    if Path::new(&filename).extension().is_none()
        && let Some(ext) = Path::new(&source_filename).extension()
    {
        filename.push('.');
        filename.push_str(ext.to_str().unwrap());
    }

    let directory = resolve_directory(&cfg.directory_prefix);
    tokio::fs::create_dir_all(&directory).await?;

    let path: PathBuf = directory.join(&filename);
    println!("saving file to: {}/{}", directory.display(), filename);

    // ---- stream body to file with live progress on stderr ----
    let show_progress = std::io::stderr().is_terminal() && !cfg.quiet && !cfg.background;
    let mut pb = ProgressBar::new(filename.clone(), content_length, show_progress);

    let mut resp = resp;
    let mut file = File::create(&path).await?;
    let mut limiter = match cfg.rate_limit {
        Some(rate) => RateLimiter::new(rate),
        None => RateLimiter::new(u64::MAX),
    };
    while let Some(chunk) = resp.chunk().await? {
        file.write_all(&chunk).await?;
        pb.update(chunk.len() as u64);
        limiter.throttle(chunk.len() as u64).await;
    }
    file.flush().await?;
    pb.finish();

    // ---- footer ----
    println!("Downloaded [{url}]");
    println!("finished at {}", current_timestamp());

    Ok(())
}

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested below).
// ---------------------------------------------------------------------------

/// Format the `content size:` line value.
/// `content size: <bytes> [~<X>MB]` when known, else `content size: unknown`.
pub fn format_content_size(len: Option<u64>) -> String {
    match len {
        Some(bytes) => {
            let mb = bytes as f64 / 1_000_000.0;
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

    // ---- format_content_size ----

    #[test]
    fn content_size_known() {
        assert_eq!(format_content_size(Some(20_000_000)), "20000000 [~20MB]");
    }

    #[test]
    fn content_size_rounding() {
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
        for (i, &c) in b.iter().enumerate() {
            if matches!(i, 4 | 7 | 10 | 13 | 16) {
                continue;
            }
            assert!(c.is_ascii_digit(), "non-digit at {i} in {s}");
        }
    }
}
