//! Recursive site mirror.
//!
//! Crawls the start URL, following references to same-host pages and
//! assets, and saves everything to a directory rooted at the host name.
//! Honours `--reject`, `--exclude-directories`, and `--convert-links`.
//!
//! Concurrency is bounded by [`MAX_MIRROR_CONCURRENCY`].
//! Same-host policy follows CONTRACT Rule 5: a target is in-scope only when
//! its `(scheme, host, port)` tuple matches the start URL's.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::Client;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_TYPE, HeaderValue};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;
use url::Url;

use crate::config::Config;
use crate::consts::MAX_MIRROR_CONCURRENCY;
use crate::error::WgetError;
use crate::scanner::{self, UrlRef};

/// Crawl `start` and write the mirrored site under `./<host>/`.
pub async fn mirror(start: &Url, cfg: &Config) -> Result<(), WgetError> {
    let crawler = Crawler::build(start.clone(), cfg.clone())?;
    crawler.run().await
}

/// Shared state across all crawl tasks.
struct Crawler {
    start: Url,
    cfg: Config,
    client: Client,
    base_dir: PathBuf,
    visited: Mutex<HashSet<String>>,
    sem: Semaphore,
}

impl Crawler {
    fn build(start: Url, cfg: Config) -> Result<Arc<Self>, WgetError> {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
        let client = Client::builder()
            .default_headers(headers)
            .connect_timeout(Duration::from_secs(cfg.timeout))
            .build()?;
        let host = start.host_str().unwrap_or("site").to_string();
        Ok(Arc::new(Self {
            start,
            cfg,
            client,
            base_dir: PathBuf::from(host),
            visited: Mutex::new(HashSet::new()),
            sem: Semaphore::new(MAX_MIRROR_CONCURRENCY),
        }))
    }

    /// Drive the crawl until the work queue and the in-flight set both drain.
    async fn run(self: Arc<Self>) -> Result<(), WgetError> {
        let (tx, mut rx) = mpsc::unbounded_channel::<Url>();
        let mut set: JoinSet<()> = JoinSet::new();

        tx.send(self.start.clone())
            .expect("freshly-constructed channel must accept first send");

        loop {
            // No tasks running: drain remaining queue or terminate.
            if set.is_empty() {
                match rx.try_recv() {
                    Ok(url) => Self::spawn(&self, &mut set, &tx, url),
                    Err(_) => break,
                }
                continue;
            }
            // Otherwise wait for either new work or a task completion.
            tokio::select! {
                biased;
                Some(url) = rx.recv() => Self::spawn(&self, &mut set, &tx, url),
                Some(_) = set.join_next() => {}
            }
        }
        Ok(())
    }

    fn spawn(
        crawler: &Arc<Self>,
        set: &mut JoinSet<()>,
        tx: &mpsc::UnboundedSender<Url>,
        url: Url,
    ) {
        let crawler = Arc::clone(crawler);
        let tx = tx.clone();
        set.spawn(async move {
            if let Err(e) = Self::process(crawler, url, tx).await {
                eprintln!("mirror: {e}");
            }
        });
    }

    async fn process(
        crawler: Arc<Self>,
        url: Url,
        tx: mpsc::UnboundedSender<Url>,
    ) -> Result<(), WgetError> {
        // Mark visited up front; bail out if another task got here first.
        {
            let mut visited = crawler
                .visited
                .lock()
                .expect("visited mutex must not be poisoned");
            if !visited.insert(url.as_str().to_string()) {
                return Ok(());
            }
        }

        let _permit = crawler
            .sem
            .acquire()
            .await
            .expect("mirror semaphore is never closed");

        if !crawler.cfg.quiet {
            println!("downloading {url}");
        }

        let mut outcome = None;
        for attempt in 1..=crawler.cfg.tries {
            let resp = match crawler.client.get(url.clone()).send().await {
                Ok(r) => r,
                Err(e) => {
                    if attempt < crawler.cfg.tries {
                        eprintln!("mirror: {url} attempt {attempt}/{} failed: {e}, retrying...", crawler.cfg.tries);
                    } else {
                        eprintln!("mirror: {url} failed after {} attempt(s): {e}", crawler.cfg.tries);
                    }
                    continue;
                }
            };
            if !resp.status().is_success() {
                eprintln!("mirror: {} returned {}", url, resp.status());
                return Ok(());
            }
            let content_type = parse_content_type(resp.headers());
            match resp.bytes().await {
                Ok(bytes) => {
                    outcome = Some((content_type, bytes));
                    break;
                }
                Err(e) => {
                    if attempt < crawler.cfg.tries {
                        eprintln!("mirror: {url} attempt {attempt}/{} failed: {e}, retrying...", crawler.cfg.tries);
                    } else {
                        eprintln!("mirror: {url} failed after {} attempt(s): {e}", crawler.cfg.tries);
                    }
                }
            }
        }
        let Some((content_type, bytes)) = outcome else {
            return Ok(());
        };

        let path = url_to_filesystem_path(&url, &crawler.base_dir);
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        // Extract references for both enqueueing and (optional) rewriting.
        let body_str = std::str::from_utf8(&bytes).unwrap_or("");
        let refs = if is_html(&content_type) {
            let mut refs = scanner::extract_urls_from_html(body_str);

            // ALSO scan inline CSS inside <style> blocks
            let css_refs = scanner::extract_urls_from_css(body_str);

            refs.extend(css_refs);

            refs
        } else if is_css(&content_type) {
            scanner::extract_urls_from_css(body_str)
        } else {
            Vec::new()
        };

        for r in &refs {
            if let Some(target) = normalize(&r.raw, &url)
                && crawler.passes_filters(&target)
            {
                let _ = tx.send(target);
            }
        }

        let to_write = if crawler.cfg.convert_links {
            rewrite_content(&crawler, &bytes, &refs, &url, &path)
        } else {
            bytes.to_vec()
        };
        tokio::fs::write(&path, to_write).await?;

        Ok(())
    }

    fn passes_filters(&self, url: &Url) -> bool {
        if !same_host(url, &self.start) {
            return false;
        }
        if self
            .visited
            .lock()
            .expect("visited mutex must not be poisoned")
            .contains(url.as_str())
        {
            return false;
        }
        if let Some(ext) = file_ext(url.path())
            && self.cfg.reject.iter().any(|r| r.eq_ignore_ascii_case(ext))
        {
            return false;
        }
        for excluded in &self.cfg.exclude_directories {
            let prefix = if excluded.starts_with('/') {
                excluded.clone()
            } else {
                format!("/{excluded}")
            };
            if url.path().starts_with(&prefix) {
                return false;
            }
        }
        true
    }
}

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested below)
// ---------------------------------------------------------------------------

/// Resolve `raw` against `base` and strip any fragment.
fn normalize(raw: &str, base: &Url) -> Option<Url> {
    let mut url = base.join(raw).ok()?;
    url.set_fragment(None);
    Some(url)
}

/// `(scheme, host, port)` equality per CONTRACT Rule 5.
fn same_host(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

/// Map a URL to its on-disk path. Strips `.` and `..` path segments to keep
/// writes contained inside `base_dir`.
fn url_to_filesystem_path(url: &Url, base_dir: &Path) -> PathBuf {
    let mut path = base_dir.to_path_buf();
    let url_path = url.path();
    let ends_slash = url_path.ends_with('/');

    for segment in url_path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            continue;
        }
        path.push(segment);
    }

    if url_path.is_empty() || url_path == "/" || ends_slash {
        path.push("index.html");
    }
    path
}

/// Compute the relative path from directory `from` to file `to`. Both inputs
/// must be relative (or both absolute) for the result to make sense.
fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let from: Vec<_> = from.components().collect();
    let to: Vec<_> = to.components().collect();
    let common = from
        .iter()
        .zip(to.iter())
        .take_while(|(a, b)| a == b)
        .count();

    let mut out = PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    for component in &to[common..] {
        out.push(component);
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Replace each same-host URL in `bytes` with its relative on-disk path.
/// Cross-host URLs and unresolvable references are left as-is.
fn rewrite_content(
    crawler: &Crawler,
    bytes: &[u8],
    refs: &[UrlRef],
    page_url: &Url,
    page_path: &Path,
) -> Vec<u8> {
    let mut sorted: Vec<&UrlRef> = refs.iter().collect();
    sorted.sort_by_key(|r| r.span.start);

    let mut out = Vec::with_capacity(bytes.len());
    let mut last = 0;

    for r in sorted {
        // Skip invalid spans safely
        if r.span.start < last || r.span.end > bytes.len() {
            continue;
        }

        // Copy untouched chunk
        out.extend_from_slice(&bytes[last..r.span.start]);

        let replacement = match normalize(&r.raw, page_url) {
            Some(target) if same_host(&target, &crawler.start) => {
                // Only rewrite if we actually mirror it

                let target_path = url_to_filesystem_path(&target, &crawler.base_dir);

                // strip base_dir before computing relative path
                let from_rel = page_path
                    .strip_prefix(&crawler.base_dir)
                    .unwrap_or(page_path);

                let to_rel = target_path
                    .strip_prefix(&crawler.base_dir)
                    .unwrap_or(&target_path);

                let from_dir = from_rel.parent().unwrap_or(Path::new(""));

                relative_path(from_dir, to_rel)
                    .to_string_lossy()
                    .into_owned()
            }

            // keep original URL unchanged
            _ => r.raw.clone(),
        };

        out.extend_from_slice(replacement.as_bytes());
        last = r.span.end;
    }

    // Copy remaining tail
    out.extend_from_slice(&bytes[last..]);

    out
}

/// Extract the bare lower-cased MIME type from a `Content-Type` header
/// (parameters like `; charset=utf-8` are dropped). Empty when missing.
fn parse_content_type(headers: &reqwest::header::HeaderMap) -> String {
    headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| {
            s.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
        .unwrap_or_default()
}

fn is_html(ct: &str) -> bool {
    ct == "text/html" || ct == "application/xhtml+xml"
}

fn is_css(ct: &str) -> bool {
    ct == "text/css"
}

/// Extension of the last path segment, without the dot. `None` for paths
/// with no extension or that end in a dot.
fn file_ext(path: &str) -> Option<&str> {
    let last = path.rsplit('/').next().unwrap_or("");
    let dot = last.rfind('.')?;
    if dot == 0 || dot == last.len() - 1 {
        return None;
    }
    Some(&last[dot + 1..])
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

    // -------- url_to_filesystem_path --------

    #[test]
    fn path_root_becomes_index_html() {
        let p = url_to_filesystem_path(&url("http://x.io/"), Path::new("x.io"));
        assert_eq!(p, PathBuf::from("x.io/index.html"));
    }

    #[test]
    fn path_no_path_becomes_index_html() {
        let p = url_to_filesystem_path(&url("http://x.io"), Path::new("x.io"));
        assert_eq!(p, PathBuf::from("x.io/index.html"));
    }

    #[test]
    fn path_with_file() {
        let p = url_to_filesystem_path(&url("http://x.io/a/b.html"), Path::new("x.io"));
        assert_eq!(p, PathBuf::from("x.io/a/b.html"));
    }

    #[test]
    fn path_trailing_slash() {
        let p = url_to_filesystem_path(&url("http://x.io/dir/"), Path::new("x.io"));
        assert_eq!(p, PathBuf::from("x.io/dir/index.html"));
    }

    #[test]
    fn path_strips_traversal() {
        let p = url_to_filesystem_path(&url("http://x.io/../../etc/passwd"), Path::new("x.io"));
        assert_eq!(p, PathBuf::from("x.io/etc/passwd"));
    }

    // -------- relative_path --------

    #[test]
    fn relative_sibling() {
        let r = relative_path(Path::new("x.io/a"), Path::new("x.io/a/b.css"));
        assert_eq!(r, PathBuf::from("b.css"));
    }

    #[test]
    fn relative_parent_descent() {
        let r = relative_path(Path::new("x.io/a"), Path::new("x.io/css/style.css"));
        assert_eq!(r, PathBuf::from("../css/style.css"));
    }

    #[test]
    fn relative_deep_to_shallow() {
        let r = relative_path(Path::new("x.io/a/b/c"), Path::new("x.io/index.html"));
        assert_eq!(r, PathBuf::from("../../../index.html"));
    }

    #[test]
    fn relative_same_dir_index() {
        let r = relative_path(Path::new("x.io"), Path::new("x.io/index.html"));
        assert_eq!(r, PathBuf::from("index.html"));
    }

    // -------- same_host --------

    #[test]
    fn same_host_match() {
        assert!(same_host(&url("http://x.io/a"), &url("http://x.io/b")));
    }

    #[test]
    fn same_host_scheme_mismatch() {
        assert!(!same_host(&url("https://x.io/"), &url("http://x.io/")));
    }

    #[test]
    fn same_host_subdomain_mismatch() {
        assert!(!same_host(&url("http://cdn.x.io/"), &url("http://x.io/")));
    }

    #[test]
    fn same_host_default_ports_equal() {
        assert!(same_host(&url("http://x.io:80/"), &url("http://x.io/")));
    }

    // -------- normalize --------

    #[test]
    fn normalize_strips_fragment() {
        let n = normalize("page#section", &url("http://x.io/")).unwrap();
        assert_eq!(n.as_str(), "http://x.io/page");
    }

    #[test]
    fn normalize_resolves_relative() {
        let n = normalize("../up", &url("http://x.io/a/b/")).unwrap();
        assert_eq!(n.as_str(), "http://x.io/a/up");
    }

    #[test]
    fn normalize_keeps_absolute() {
        let n = normalize("https://other.io/x", &url("http://x.io/")).unwrap();
        assert_eq!(n.as_str(), "https://other.io/x");
    }

    // -------- file_ext --------

    #[test]
    fn ext_simple() {
        assert_eq!(file_ext("/path/file.gif"), Some("gif"));
    }

    #[test]
    fn ext_none() {
        assert_eq!(file_ext("/path/file"), None);
    }

    #[test]
    fn ext_dotfile() {
        assert_eq!(file_ext("/.gitignore"), None);
    }

    #[test]
    fn ext_trailing_dot() {
        assert_eq!(file_ext("/file."), None);
    }

    #[test]
    fn ext_root() {
        assert_eq!(file_ext("/"), None);
    }

    // -------- content type --------

    #[test]
    fn html_detection() {
        assert!(is_html("text/html"));
        assert!(is_html("application/xhtml+xml"));
        assert!(!is_html("text/css"));
    }

    #[test]
    fn css_detection() {
        assert!(is_css("text/css"));
        assert!(!is_css("text/html"));
    }
}
