/// Maximum number of concurrent file reads (input pipeline).
/// Controls how many local files can be processed at the same time
/// to avoid saturating disk I/O and memory.
pub const MAX_INPUT_FILE_CONCURRENCY: usize = 16;

/// Maximum number of concurrent network/mirror fetch tasks.
/// Limits in-flight HTTP requests during recursive crawling.
pub const MAX_MIRROR_CONCURRENCY: usize = 8;

/// File used to store progress/output when `-B` (background/log mode) is enabled.
///
/// Instead of printing progress to stdout/stderr, the program redirects
/// all runtime output (e.g. progress, logs) into this file.
pub const OUTPUT_FILENAME: &str = "wget-log";

/// Width of the progress bar (number of visual segments inside brackets).
/// Used by the renderer to scale progress display consistently.
pub const BAR_WIDTH: usize = 25;

/// Minimum time between UI redraws (milliseconds).
/// Prevents excessive terminal flickering and CPU usage (~10 FPS).
pub const REFRESH_MS: u128 = 100;

/// Maximum visible filename length in progress UI.
/// Longer names are truncated and replaced with an ellipsis (`…`).
pub const FILENAME_WIDTH: usize = 15;

/// Binary kilobyte factor used for human-readable size formatting.
pub const KIB: f64 = 1024.0;

/// Binary megabyte factor used for human-readable size formatting.
pub const MIB: f64 = 1024.0 * 1024.0;

/// HTML tags and attributes that are scanned for downloadable URLs.
///
/// Only these pairs are allowed per spec.
/// Expanding this would change crawler scope and may introduce unintended downloads.
pub const HTML_TARGETS: &[(&str, &str)] = &[
    ("a", "href"),
    ("link", "href"),
    ("img", "src"),
    ("script", "src"),
    ("source", "src"),
];
