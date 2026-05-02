//! Live progress bar (M3).
//!
//! Renders a single-line, in-place progress indicator to **stderr** while a
//! download streams. TTY-gated by the caller via the `enabled` flag passed to
//! [`ProgressBar::new`]; when disabled, every method is a no-op (no stderr
//! output, no allocations beyond the struct itself).
//!
//! All audit log lines (`start at`, `sending request`, `Downloaded`, …) go to
//! stdout from `downloader.rs`; the progress bar is the only stderr writer
//! during a download, so the two streams never interleave on the same line.

use std::io::{self, Write};
use std::time::Instant;

/// Width of the visual bar region (inside the brackets).
const BAR_WIDTH: usize = 25;
/// Minimum interval between repaints (~10 Hz).
const REFRESH_MS: u128 = 100;
/// Maximum filename width before truncation with `…`.
const FILENAME_WIDTH: usize = 15;

/// Mutable progress-bar state. One instance per download.
pub struct ProgressBar {
    filename: String,
    total: Option<u64>,
    enabled: bool,
    downloaded: u64,
    started: Instant,
    last_render: Option<Instant>,
    rendered_once: bool,
    last_line_len: usize,
}

impl ProgressBar {
    /// Create a new progress bar.
    ///
    /// `enabled` should be `false` when stderr is not a TTY, when `--quiet` is
    /// set, or when running in background mode. A disabled bar performs no
    /// I/O and allocates nothing on the hot path.
    pub fn new(filename: String, total: Option<u64>, enabled: bool) -> Self {
        Self {
            filename,
            total,
            enabled,
            downloaded: 0,
            started: Instant::now(),
            last_render: None,
            rendered_once: false,
            last_line_len: 0,
        }
    }

    /// Record `bytes` newly written and (rate-limited) repaint the bar.
    pub fn update(&mut self, bytes: u64) {
        if !self.enabled {
            return;
        }
        self.downloaded = self.downloaded.saturating_add(bytes);

        let now = Instant::now();
        let due = match self.last_render {
            None => true,
            Some(prev) => now.duration_since(prev).as_millis() >= REFRESH_MS,
        };
        if !due {
            return;
        }
        self.last_render = Some(now);
        self.render();
    }

    /// Final repaint, then clear the line so the audit log on stdout is the
    /// only visible artifact after the download.
    pub fn finish(&mut self) {
        if !self.enabled {
            return;
        }
        // Force a final render so the bar shows 100% / final size briefly,
        // then clear.
        self.render();
        self.clear_line();
    }

    // -- internals ----------------------------------------------------------

    fn render(&mut self) {
        let elapsed = self.started.elapsed().as_secs_f64();
        let speed = if elapsed > 0.0 {
            self.downloaded as f64 / elapsed
        } else {
            0.0
        };

        let name = truncate_filename(&self.filename, FILENAME_WIDTH);

        let (pct_field, bar, eta_field) = match self.total {
            Some(total) if total > 0 => {
                let pct = (self.downloaded as f64 / total as f64).clamp(0.0, 1.0);
                let pct_str = format!("{:>3}%", (pct * 100.0) as u64);
                let bar = render_bar(pct, BAR_WIDTH);
                let remaining = total.saturating_sub(self.downloaded);
                let eta = format_eta(remaining, speed);
                let eta_field = if eta.is_empty() {
                    String::new()
                } else {
                    format!("eta {eta}")
                };
                (pct_str, bar, eta_field)
            }
            _ => {
                let pct_str = " N/A".to_string();
                let bar = render_unknown_bar(self.downloaded, BAR_WIDTH);
                (pct_str, bar, String::new())
            }
        };

        let line = format!(
            "{name:<width$} {pct} [{bar}]   {size}  {speed}    {eta}",
            name = name,
            width = FILENAME_WIDTH,
            pct = pct_field,
            bar = bar,
            size = format_size(self.downloaded),
            speed = format_speed(speed),
            eta = eta_field,
        );

        let mut stderr = io::stderr().lock();
        // Pad to previous line length so we always overwrite leftover chars.
        let pad = self.last_line_len.saturating_sub(line.chars().count());
        let _ = write!(stderr, "\r{line}{:pad$}", "", pad = pad);
        let _ = stderr.flush();

        self.last_line_len = line.chars().count();
        self.rendered_once = true;
    }

    fn clear_line(&mut self) {
        if !self.rendered_once {
            return;
        }
        let mut stderr = io::stderr().lock();
        let _ = write!(stderr, "\r{:width$}\r", "", width = self.last_line_len);
        let _ = stderr.flush();
        self.last_line_len = 0;
    }
}

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested below).
// ---------------------------------------------------------------------------

/// Format a byte count as `"X.YKiB"` (< 1 MiB) or `"X.YMiB"` (≥ 1 MiB).
pub fn format_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= MIB {
        format!("{:.1}MiB", b / MIB)
    } else {
        format!("{:.1}KiB", b / KIB)
    }
}

/// Format a bytes-per-second rate using the same scale as [`format_size`].
pub fn format_speed(bps: f64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    if bps >= MIB {
        format!("{:.1}MiB/s", bps / MIB)
    } else {
        format!("{:.1}KiB/s", bps / KIB)
    }
}

/// Format an ETA in whole seconds, or `""` when speed is zero / unknown.
pub fn format_eta(remaining: u64, speed: f64) -> String {
    if speed <= 0.0 {
        return String::new();
    }
    let secs = (remaining as f64 / speed).round() as u64;
    format!("{secs}s")
}

/// Render a fixed-width bar. `pct` is clamped to `[0.0, 1.0]`.
///
/// Format: `=` for completed cells, a single `>` at the frontier (when
/// neither at 0% nor 100%), spaces for the remainder.
pub fn render_bar(pct: f64, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let pct = pct.clamp(0.0, 1.0);
    let filled = (pct * width as f64).floor() as usize;
    let filled = filled.min(width);

    if filled == width {
        return "=".repeat(width);
    }

    let eq = "=".repeat(filled);
    let spaces = " ".repeat(width - filled - 1);
    format!("{eq}>{spaces}")
}

/// Render an "unknown total" bar: a marker that walks across the bar so the
/// user sees something is happening even without content-length.
fn render_unknown_bar(downloaded: u64, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    // Step every ~64 KiB so the marker visibly advances during a download
    // and wraps cleanly. No ETA, no percent in this branch.
    let pos = ((downloaded / 65_536) as usize) % width;
    let mut bar = vec![b' '; width];
    bar[pos] = b'<';
    // Use a bracketed indicator so it's distinct from the known-length bar.
    String::from_utf8(bar).unwrap_or_else(|_| " ".repeat(width))
}

/// Truncate `name` to at most `max` chars, appending `…` when shortened.
pub fn truncate_filename(name: &str, max: usize) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= max {
        return name.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let cut: String = chars.iter().take(max - 1).collect();
    format!("{cut}…")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // ---- format_size ----

    #[test]
    fn format_size_kib() {
        assert_eq!(format_size(1536), "1.5KiB");
    }

    #[test]
    fn format_size_mib() {
        assert_eq!(format_size(2_621_440), "2.5MiB");
    }

    #[test]
    fn format_size_zero() {
        assert_eq!(format_size(0), "0.0KiB");
    }

    #[test]
    fn format_size_mib_boundary() {
        // Exactly 1 MiB should switch to MiB scale.
        assert_eq!(format_size(1024 * 1024), "1.0MiB");
    }

    // ---- format_speed ----

    #[test]
    fn format_speed_kib() {
        assert_eq!(format_speed(2048.0), "2.0KiB/s");
    }

    #[test]
    fn format_speed_mib() {
        assert_eq!(format_speed(2_097_152.0), "2.0MiB/s");
    }

    #[test]
    fn format_speed_zero() {
        assert_eq!(format_speed(0.0), "0.0KiB/s");
    }

    // ---- format_eta ----

    #[test]
    fn format_eta_known() {
        assert_eq!(format_eta(30_000, 1000.0), "30s");
    }

    #[test]
    fn format_eta_zero_speed() {
        assert_eq!(format_eta(1000, 0.0), "");
    }

    #[test]
    fn format_eta_negative_speed_treated_as_zero() {
        assert_eq!(format_eta(1000, -5.0), "");
    }

    #[test]
    fn format_eta_zero_remaining() {
        assert_eq!(format_eta(0, 1024.0), "0s");
    }

    // ---- render_bar ----

    #[test]
    fn render_bar_full() {
        let bar = render_bar(1.0, 10);
        assert_eq!(bar, "==========");
    }

    #[test]
    fn render_bar_empty() {
        let bar = render_bar(0.0, 10);
        // 0% → no `=`, frontier `>` at index 0, then 9 spaces.
        assert_eq!(bar.len(), 10);
        assert!(bar.starts_with('>'));
        assert_eq!(&bar[1..], "         ");
    }

    #[test]
    fn render_bar_half() {
        let bar = render_bar(0.5, 10);
        assert_eq!(bar.len(), 10);
        let eq_count = bar.chars().filter(|&c| c == '=').count();
        let gt_count = bar.chars().filter(|&c| c == '>').count();
        let sp_count = bar.chars().filter(|&c| c == ' ').count();
        assert_eq!(eq_count, 5);
        assert_eq!(gt_count, 1);
        assert_eq!(sp_count, 4);
        assert!(bar.starts_with("====="));
    }

    #[test]
    fn render_bar_clamps_above_one() {
        let bar = render_bar(2.0, 8);
        assert_eq!(bar, "========");
    }

    #[test]
    fn render_bar_zero_width() {
        assert_eq!(render_bar(0.5, 0), "");
    }

    // ---- truncate_filename ----

    #[test]
    fn truncate_filename_short_unchanged() {
        assert_eq!(truncate_filename("file.zip", 15), "file.zip");
    }

    #[test]
    fn truncate_filename_long_shortened() {
        let out = truncate_filename("verylongfilename.tar.gz", 10);
        assert_eq!(out.chars().count(), 10);
        assert!(out.ends_with('…'));
    }

    // ---- ProgressBar behavior ----

    #[test]
    fn progress_disabled_no_output() {
        // Disabled bar must not panic and must perform no I/O.
        let mut pb = ProgressBar::new("file.bin".into(), Some(1000), false);
        pb.update(100);
        pb.update(900);
        pb.finish();
        // Nothing to assert beyond "did not panic"; we verify by construction
        // (no stderr writes happen on the disabled branch).
        assert_eq!(pb.downloaded, 0, "disabled bar must not mutate counters");
    }

    #[test]
    fn progress_enabled_accumulates() {
        let mut pb = ProgressBar::new("file.bin".into(), Some(1000), true);
        pb.update(250);
        pb.update(250);
        assert_eq!(pb.downloaded, 500);
    }

    #[test]
    fn progress_unknown_total_renders() {
        // Should not panic when total is None.
        let mut pb = ProgressBar::new("file.bin".into(), None, true);
        pb.update(1024);
        pb.finish();
    }
}
