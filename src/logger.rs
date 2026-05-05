//! Log sink abstraction (M7).
//!
//! [`Logger`] routes the 6 audit log lines to stdout (normal mode), a
//! mutex-protected `wget-log` file (`-B`), or nowhere (`-q`). It is
//! `Clone + Send + Sync` so each concurrent download task can hold its own
//! handle without extra `Arc` wrapping at the call site.

use std::io::Write;
use std::sync::{Arc, Mutex};

use crate::config::Config;
use crate::error::WgetError;

#[derive(Clone)]
enum LogDest {
    Stdout,
    Quiet,
    File(Arc<Mutex<std::fs::File>>),
}

const OUTPUT_FILENAME: &str = "wget-log";

/// Cloneable, thread-safe log sink.
#[derive(Clone)]
pub struct Logger {
    dest: LogDest,
}

impl Logger {
    /// Build a logger from the parsed config.
    ///
    /// For `-B`: prints the required terminal notice and opens `OUTPUT_FILENAME`.
    /// For `-q`: all writes are silently discarded.
    /// Otherwise: writes go to stdout via `println!`.
    pub fn from_config(cfg: &Config) -> Result<Self, WgetError> {
        let dest = if cfg.background {
            println!("Output will be written to '{}'.", OUTPUT_FILENAME);
            let file = std::fs::File::create(OUTPUT_FILENAME).map_err(WgetError::Io)?;
            LogDest::File(Arc::new(Mutex::new(file)))
        } else if cfg.quiet {
            LogDest::Quiet
        } else {
            LogDest::Stdout
        };
        Ok(Self { dest })
    }

    /// Write one log line to the configured destination.
    pub fn write(&self, s: &str) {
        match &self.dest {
            LogDest::Stdout => println!("{s}"),
            LogDest::Quiet => {}
            LogDest::File(f) => {
                if let Ok(mut f) = f.lock() {
                    let _ = writeln!(f, "{s}");
                }
            }
        }
    }
}
