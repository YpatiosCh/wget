//! URL extraction from HTML documents and CSS source.
//!
//! This module provides two scanners that walk raw text and emit a list of
//! [`UrlRef`]s, each carrying the URL string and its byte range in the
//! original input. The byte ranges are preserved so callers can perform
//! in-place rewrites (e.g. rewriting relative paths to absolute URLs)
//! without re-parsing.
//!
//! # Design notes
//!
//! Both scanners are intentionally **lexical**, not full parsers. They do
//! the minimum work required to locate URL-bearing constructs:
//!
//! - [`extract_urls_from_html`] only inspects tags listed in
//!   [`HTML_TARGETS`] and reads a single attribute from each. Comments and
//!   `<script>` bodies are skipped wholesale to avoid misinterpreting their
//!   contents as markup.
//! - [`extract_urls_from_css`] scans for `url(...)` tokens and supports the
//!   three CSS quoting styles (double-quoted, single-quoted, unquoted).
//!
//! Neither scanner builds a DOM or CSSOM, allocates intermediate buffers
//! per tag, or attempts to validate the URLs it extracts.
//!
//! # Byte offsets
//!
//! All ranges are byte offsets into the original input. The helpers operate
//! on slices, so `str::find` returns offsets relative to the slice it was
//! called on; the caller is responsible for translating those back into
//! absolute offsets by adding the slice's start position. This pattern
//! recurs throughout the module.

use std::ops::Range;

use crate::consts::HTML_TARGETS;

/// A URL discovered in a source document.
///
/// `span` is the byte range of the URL within the original input string
/// (exclusive end), and `raw` is the URL text itself. The two are kept
/// together so callers can replace the URL in place using `span` without
/// re-scanning, while still being able to inspect `raw` directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlRef {
    /// Byte range of the URL in the original input. Exclusive end.
    pub span: Range<usize>,
    /// The URL text, copied out of the input.
    pub raw: String,
}

/// Extracts URLs from an HTML document.
///
/// Walks `html` tag by tag and, for each tag whose name appears in
/// [`HTML_TARGETS`], extracts the value of the associated attribute (e.g.
/// `href` for `<a>`, `src` for `<img>`). HTML comments and `<script>`
/// element bodies are skipped to avoid spurious matches inside them.
///
/// The scanner is forgiving of malformed input: an unterminated comment or
/// tag causes the function to return whatever URLs have been collected so
/// far rather than panicking.
///
/// # Limitations
///
/// - Only the attributes declared in [`HTML_TARGETS`] are recognised.
/// - HTML entities in URLs (e.g. `&amp;`) are returned verbatim and are
///   not decoded.
/// - The scanner is ASCII-aware (case-insensitive tag and attribute
///   matching) but does not normalise Unicode.
pub fn extract_urls_from_html(html: &str) -> Vec<UrlRef> {
    let mut urls: Vec<UrlRef> = Vec::new();

    // Cursor: byte offset of the next position to scan from.
    let mut i: usize = 0;

    while let Some(rel) = html[i..].find('<') {
        // `find` returned a position relative to `html[i..]`; translate it
        // back to an absolute offset in `html`.
        let lt = i + rel;
        let after = &html[lt..];

        // Comments may legitimately contain `<` and `>`, so they must be
        // skipped as a single unit before the normal tag logic runs.
        if let Some(after_open) = after.strip_prefix("<!--") {
            i = match after_open.find("-->") {
                // `4` is the length of "<!--"; `3` is the length of "-->".
                // The result lands one byte past the comment's close.
                Some(end) => lt + 4 + end + 3,
                // Unterminated comment — bail out with what we have.
                None => return urls,
            };
            continue;
        }

        // Locate the matching `>`. If there isn't one, the document is
        // truncated mid-tag; return what we've found rather than looping
        // forever.
        let Some(gt_rel) = after.find('>') else {
            return urls;
        };

        // `inside` is the tag body — everything strictly between `<` and
        // `>`. For `<a href="...">`, `inside` is `a href="..."`.
        let inside_start = lt + 1;
        let inside_end = lt + gt_rel;
        let inside = &html[inside_start..inside_end];

        // The tag name runs from the start of `inside` to the first
        // whitespace, `/` (self-closing marker), or `>`. Closing tags like
        // `</a>` produce an empty tag name here, which never matches a
        // target — that's how they're silently ignored.
        let tag_name_end = inside
            .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
            .unwrap_or(inside.len());
        let tag_name = &inside[..tag_name_end];

        for (target_tag, target_attr) in HTML_TARGETS {
            if tag_name.eq_ignore_ascii_case(target_tag)
                && let Some(value_span) = locate_attr_value(inside, target_attr)
            {
                // `value_span` is relative to `inside`; shift by
                // `inside_start` to get absolute offsets in `html`.
                let span = inside_start + value_span.start..inside_start + value_span.end;
                urls.push(UrlRef {
                    raw: html[span.clone()].to_string(),
                    span,
                });
                // A tag has at most one URL-bearing attribute we care
                // about; stop checking the remaining targets.
                break;
            }
        }

        // Default advance: one byte past the closing `>`.
        let mut next = inside_end + 1;

        // `<script>` bodies are JavaScript, not HTML. A stray `<` in JS
        // would otherwise be misread as a tag start. Skip directly to
        // `</script>`. Self-closing `<script ... />` has no body to skip.
        if matches!(tag_name.to_ascii_lowercase().as_str(), "script")
            && !inside.trim_end().ends_with("/")
        {
            let close_tag = format!("</{}>", tag_name.to_ascii_lowercase());
            if let Some(rel) = find_ascii_ci(&html[next..], &close_tag) {
                next = next + rel + close_tag.len();
            }
            // If the closing tag is missing, fall through with `next`
            // unchanged; the outer loop will continue scanning and will
            // simply find no more `<` if the rest of the input is text.
        }

        i = next;
    }

    urls
}

/// Extracts URLs from CSS source.
///
/// Scans for `url(...)` tokens and returns the value of each. All three
/// CSS quoting styles are supported:
///
/// ```css
/// url("path/to/asset.png")
/// url('path/to/asset.png')
/// url(path/to/asset.png)
/// ```
///
/// Whitespace between `url(` and the value is tolerated. Malformed tokens
/// (e.g. unterminated quotes) are skipped without aborting the scan.
///
/// # Limitations
///
/// - CSS comments are not stripped; a `url(...)` inside `/* ... */` will
///   still be matched.
/// - CSS escapes inside the URL value are returned verbatim.
pub fn extract_urls_from_css(css: &str) -> Vec<UrlRef> {
    let mut urls: Vec<UrlRef> = Vec::new();
    let mut i = 0;

    while let Some(rel) = find_ascii_ci(&css[i..], "url(") {
        // First byte after the opening `(`. The literal `4` is the length
        // of the matched token `url(`.
        let open = i + rel + 4;

        // Skip any whitespace between `(` and the value. `trim_start`
        // returns a slice; the difference in length is the count of
        // leading whitespace bytes that were trimmed.
        let trimmed = &css[open..];
        let leading_ws = trimmed.len() - trimmed.trim_start().len();
        let value_start = open + leading_ws;
        let after = &css[value_start..];

        // Three quoting styles. The unquoted form terminates at the first
        // `)` or whitespace. In every case, the returned span uses
        // absolute offsets in `css`, with the surrounding quotes excluded.
        let span = if let Some(rest) = after.strip_prefix('"') {
            let end = rest.find('"');
            end.map(|e| value_start + 1..value_start + 1 + e)
        } else if let Some(rest) = after.strip_prefix('\'') {
            let end = rest.find('\'');
            end.map(|e| value_start + 1..value_start + 1 + e)
        } else {
            // Unquoted: also reject empty values (`url()` with no value),
            // hence the `filter(|&e| e > 0)`.
            after
                .find(|c: char| c == ')' || c.is_whitespace())
                .filter(|&e| e > 0)
                .map(|e| value_start..value_start + e)
        };

        // Malformed token — couldn't locate a value. Advance just past the
        // opening `(` and keep scanning; this lets us recover from things
        // like `url("unterminated` without aborting the whole scan.
        let Some(span) = span else {
            i = open;
            continue;
        };

        urls.push(UrlRef {
            span: span.clone(),
            raw: css[span.clone()].to_string(),
        });

        // Advance past the closing `)`. If the token is malformed and `)`
        // is missing, fall back to the end of the value to make forward
        // progress.
        i = match css[span.end..].find(')') {
            Some(e) => span.end + 1 + e,
            None => span.end,
        }
    }

    urls
}

/// Returns the byte range of `attr_name`'s value within `tag_body`.
///
/// `tag_body` is the contents of a tag with the angle brackets removed
/// (i.e. what `extract_urls_from_html` calls `inside`). The returned range
/// is relative to `tag_body` and excludes any surrounding quotes.
///
/// Matching is case-insensitive on the attribute name. To avoid false
/// positives on attributes that share a suffix (e.g. matching `href` inside
/// `data-href`), the byte preceding the candidate match must be either the
/// start of the body or whitespace.
fn locate_attr_value(tag_body: &str, attr_name: &str) -> Option<Range<usize>> {
    // Search for `name=` rather than just `name` so we don't match a
    // boolean attribute or a substring of another attribute name.
    let key = format!("{}=", attr_name.to_ascii_lowercase());
    let bytes = tag_body.as_bytes();
    let mut from: usize = 0;

    while let Some(rel) = find_ascii_ci(&tag_body[from..], &key) {
        let abs = from + rel;

        // Boundary check: the attribute must start at the body's beginning
        // or be preceded by whitespace. Without this, `data-href=` would
        // match because it contains `href=` as a substring.
        let preceed_ok = abs == 0 || bytes[abs - 1].is_ascii_whitespace();
        if preceed_ok {
            return value_at(tag_body, abs + key.len());
        }

        // Not a real attribute boundary; advance one byte and keep
        // searching. We can't just skip past `key` because the next
        // candidate could overlap (rare in practice, but cheap to handle).
        from = abs + 1;
    }

    None
}

/// Case-insensitive ASCII substring search. Returns the byte offset of
/// the first occurrence of `needle` in `haystack`, or `None` if absent.
///
/// This is a naive O(n·m) scan rather than a smarter algorithm; in this
/// module both `needle` and `haystack` are short (attribute names within
/// a tag body), so the simpler implementation is preferred.
///
/// Only ASCII case is folded — non-ASCII bytes are compared exactly. That
/// is sufficient for HTML tag and attribute names, which are ASCII by
/// specification.
fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }

    let h = haystack.as_bytes();
    let n = needle.as_bytes();

    // Guard against underflow in the loop bound below: `usize` subtraction
    // panics on overflow, so we have to handle the short-haystack case
    // explicitly before computing `h.len() - n.len()`.
    if h.len() < n.len() {
        return None;
    }

    // Inclusive upper bound: when haystack and needle are the same length,
    // index 0 is still a valid starting position.
    'outer: for i in 0..=(h.len() - n.len()) {
        for j in 0..n.len() {
            if !h[i + j].eq_ignore_ascii_case(&n[j]) {
                continue 'outer;
            }
        }
        return Some(i);
    }

    None
}

/// Returns the byte range of an attribute value beginning at `start`
/// within `tag_body`. The range is relative to `tag_body` and excludes
/// any surrounding quotes.
///
/// Handles the three forms HTML allows for attribute values:
///
/// - `attr="value"` — terminated by the matching double quote
/// - `attr='value'` — terminated by the matching single quote
/// - `attr=value`   — terminated by whitespace, `/`, or `>`
///
/// Returns `None` if the value is empty or, for quoted forms, the closing
/// quote is missing.
fn value_at(tag_body: &str, start: usize) -> Option<Range<usize>> {
    let s = &tag_body[start..];

    if let Some(rest) = s.strip_prefix('"') {
        // `start + 1` skips past the opening quote. `rest.find('"')`
        // returns an offset relative to `rest`, so the closing-quote
        // position is `start + 1 + end`, which is also our exclusive end.
        let end = rest.find('"')?;
        Some(start + 1..start + 1 + end)
    } else if let Some(rest) = s.strip_prefix('\'') {
        let end = rest.find('\'')?;
        Some(start + 1..start + 1 + end)
    } else {
        // Unquoted. Per the HTML spec, the value ends at the next
        // whitespace, `/` (which may be a self-closing marker), or `>`.
        let end = s
            .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
            .unwrap_or(s.len());

        // Reject an empty unquoted value (`attr=` followed immediately by
        // a terminator). Quoted forms reach this branch only when the
        // opening quote was absent, so an empty span there is also
        // meaningless.
        if end == 0 {
            return None;
        } else {
            Some(start..start + end)
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn raws(refs: &[UrlRef]) -> Vec<&str> {
        refs.iter().map(|r| r.raw.as_str()).collect()
    }

    // -------- HTML --------

    #[test]
    fn html_anchor() {
        let h = r#"<a href="page.html">x</a>"#;
        assert_eq!(raws(&extract_urls_from_html(h)), vec!["page.html"]);
    }

    #[test]
    fn html_img_src() {
        let h = r#"<img src="cat.jpg" alt="c"/>"#;
        assert_eq!(raws(&extract_urls_from_html(h)), vec!["cat.jpg"]);
    }

    #[test]
    fn html_link_href() {
        let h = r#"<link rel="stylesheet" href="/css/style.css">"#;
        assert_eq!(raws(&extract_urls_from_html(h)), vec!["/css/style.css"]);
    }

    #[test]
    fn html_script_src() {
        let h = r#"<script src="app.js"></script>"#;
        assert_eq!(raws(&extract_urls_from_html(h)), vec!["app.js"]);
    }

    #[test]
    fn html_source_src() {
        let h = r#"<source src="vid.mp4">"#;
        assert_eq!(raws(&extract_urls_from_html(h)), vec!["vid.mp4"]);
    }

    #[test]
    fn html_single_quotes() {
        let h = r#"<a href='page.html'>"#;
        assert_eq!(raws(&extract_urls_from_html(h)), vec!["page.html"]);
    }

    #[test]
    fn html_unquoted() {
        let h = "<a href=page.html>";
        assert_eq!(raws(&extract_urls_from_html(h)), vec!["page.html"]);
    }

    #[test]
    fn html_case_insensitive() {
        let h = r#"<A HREF="X.HTML"></A>"#;
        assert_eq!(raws(&extract_urls_from_html(h)), vec!["X.HTML"]);
    }

    #[test]
    fn html_skips_comments() {
        let h = r#"<!-- <a href="bad.html"> --><a href="good.html">"#;
        assert_eq!(raws(&extract_urls_from_html(h)), vec!["good.html"]);
    }

    #[test]
    fn html_skips_script_body() {
        let h = r#"<script src="real.js">var x = '<a href="fake">';</script>"#;
        assert_eq!(raws(&extract_urls_from_html(h)), vec!["real.js"]);
    }

    #[test]
    fn html_ignores_unknown_tags() {
        let h = r#"<iframe src="page.html"></iframe><video poster="p.jpg">"#;
        assert!(extract_urls_from_html(h).is_empty());
    }

    #[test]
    fn html_data_href_not_matched() {
        let h = r#"<div data-href="x"></div>"#;
        assert!(extract_urls_from_html(h).is_empty());
    }

    #[test]
    fn html_span_matches_raw() {
        let h = r#"<a href="abc">"#;
        let refs = extract_urls_from_html(h);
        assert_eq!(refs[0].raw, &h[refs[0].span.clone()]);
    }

    #[test]
    fn html_multiple_attrs() {
        let h = r#"<a class="x" href="page.html" id="y">"#;
        assert_eq!(raws(&extract_urls_from_html(h)), vec!["page.html"]);
    }

    #[test]
    fn html_attrs_before_href() {
        let h = r#"<img alt="cat" src="cat.jpg">"#;
        assert_eq!(raws(&extract_urls_from_html(h)), vec!["cat.jpg"]);
    }

    #[test]
    fn html_empty() {
        assert!(extract_urls_from_html("").is_empty());
    }

    #[test]
    fn html_unclosed_tag() {
        let h = r#"<a href="x"#; // never closed
        assert!(extract_urls_from_html(h).is_empty());
    }

    // -------- CSS --------

    #[test]
    fn css_double_quoted() {
        let css = r#"body { background: url("bg.png"); }"#;
        assert_eq!(raws(&extract_urls_from_css(css)), vec!["bg.png"]);
    }

    #[test]
    fn css_single_quoted() {
        let css = "@import url('style.css');";
        assert_eq!(raws(&extract_urls_from_css(css)), vec!["style.css"]);
    }

    #[test]
    fn css_unquoted() {
        let css = "background: url(bg.png);";
        assert_eq!(raws(&extract_urls_from_css(css)), vec!["bg.png"]);
    }

    #[test]
    fn css_whitespace_inside() {
        let css = "background: url(  bg.png  );";
        assert_eq!(raws(&extract_urls_from_css(css)), vec!["bg.png"]);
    }

    #[test]
    fn css_multiple() {
        let css = r#"
            .a { background: url("a.png"); }
            .b { background: url('b.png'); }
            .c { background: url(c.png); }
        "#;
        assert_eq!(
            raws(&extract_urls_from_css(css)),
            vec!["a.png", "b.png", "c.png"]
        );
    }

    #[test]
    fn css_url_case_insensitive() {
        let css = r#"background: URL("bg.png");"#;
        assert_eq!(raws(&extract_urls_from_css(css)), vec!["bg.png"]);
    }

    #[test]
    fn css_span_matches_raw() {
        let css = r#"url("img.png")"#;
        let refs = extract_urls_from_css(css);
        assert_eq!(refs[0].raw, &css[refs[0].span.clone()]);
    }

    #[test]
    fn css_empty_url_skipped() {
        // url() with no value should not panic; nothing extracted.
        let css = "background: url();";
        assert!(extract_urls_from_css(css).is_empty());
    }
}
