# wget — Rust Reimplementation Plan

## Overview

A from-scratch reimplementation of GNU wget's core functionality in Rust.  
Runtime: **Tokio**. HTTP: **reqwest** (stream feature). Everything else: stdlib.  
No clap, no indicatif, no html parsers.

---

## Workspace Architecture

```
wget/
├── Cargo.toml                  # workspace root
├── wget-lib/
│   ├── Cargo.toml
│   └── src/
│       ├── lib.rs              # public API surface, re-exports
│       ├── config.rs           # Config struct, flag parsing
│       ├── downloader.rs       # HTTP fetch, chunk streaming, file write
│       ├── progress.rs         # ProgressWriter — custom progress bar
│       ├── rate_limiter.rs     # token bucket, manual impl
│       ├── mirror.rs           # BFS crawler, concurrency, fs mirroring
│       ├── html_parser.rs      # zero-dep tag/attr scanner
│       └── logger.rs           # output abstraction (stdout vs file)
└── wget-bin/
    ├── Cargo.toml
    └── src/
        └── main.rs             # thin entry point — parse → dispatch → exit
```

### Crate Responsibilities

| Crate | Role |
|---|---|
| `wget-lib` | All logic. Fully testable in isolation. |
| `wget-bin` | Wires `Config` from args, calls into lib, handles top-level errors. |

### Dependencies

```toml
# wget-lib/Cargo.toml
[dependencies]
tokio  = { version = "1", features = ["full"] }
reqwest = { version = "0.12", features = ["stream"] }

# wget-bin/Cargo.toml
[dependencies]
wget-lib = { path = "../wget-lib" }
tokio    = { version = "1", features = ["full"] }
```

---

## Config Struct

All flag state lives in one place, resolved once at startup, passed by reference everywhere.

```rust
pub struct Config {
    pub urls: Vec<String>,         // positional args or from -i file
    pub output_name: Option<String>,  // -O
    pub output_dir: Option<String>,   // -P
    pub rate_limit: Option<u64>,      // --rate-limit, bytes/sec
    pub background: bool,             // -B
    pub input_file: Option<String>,   // -i
    pub mirror: bool,                 // --mirror
    pub reject: Vec<String>,          // -R, file suffixes to skip
    pub exclude: Vec<String>,         // -X, path prefixes to skip
    pub convert_links: bool,          // --convert-links
}
```

---

## Flag Reference

### `-B` — Background Mode

Downloads immediately in the background. Output is redirected to `wget-log`.

**Mechanism**: Re-exec the current binary as a detached child process via `std::process::Command`,
stripping `-B` from the forwarded args. Redirect child's stdout + stderr to `wget-log`. 
Parent prints the message and exits.

```console
$ wget -B https://example.com/file.zip
Output will be written to "wget-log".
$ cat wget-log
start at 2024-01-01 12:00:00
...
```

---

### `-O=<name>` — Output Filename

Save the downloaded file under a different name instead of deriving it from the URL.

```console
$ wget -O=meme.jpg https://example.com/image.jpg
saving file to: ./meme.jpg
```

---

### `-P=<path>` — Output Directory

Save the downloaded file into a specific directory. Compatible with `-O`.

```console
$ wget -P=~/Downloads/ -O=meme.jpg https://example.com/image.jpg
saving file to: ~/Downloads/meme.jpg
```

**Path resolution**: expand `~` manually (no shellexpand crate), then join with output name.

---

### `--rate-limit=<value>` — Speed Cap

Throttle download speed. Accepts `k` (kilobytes/sec) and `M` (megabytes/sec) suffixes.

```console
$ wget --rate-limit=400k https://example.com/large.zip
$ wget --rate-limit=2M  https://example.com/large.zip
```

**Mechanism**: Token bucket in `rate_limiter.rs`. After writing each chunk, compute how far
ahead of the allowed rate we are and call `tokio::time::sleep` for the deficit. No external crate.

---

### `-i=<file>` — Input File (Multi-download)

Read a file of newline-separated URLs and download all of them asynchronously.

```console
$ cat links.txt
https://example.com/a.zip
https://example.com/b.zip
$ wget -i=links.txt
```

**Mechanism**: Read lines → spawn a `tokio::task` per URL → `join_all`. Print per-file 
completion on separate lines (no in-place multi-bar fighting without a crate).

---

### `--mirror` — Mirror a Website

Download an entire website recursively into a local folder named after the domain.

```console
$ wget --mirror https://example.com
# Creates: ./example.com/index.html, ./example.com/css/style.css, ...
```

**Mechanism**: BFS crawler using `VecDeque` as frontier, `HashSet` for visited URLs.
Bounded concurrency via `tokio::sync::Semaphore`. Per page: fetch → parse → extract links
→ filter → enqueue. Files saved mirroring URL path under `<domain>/` folder.

**Scope**: Only follows links within the same domain. External links are downloaded as
assets but not crawled further.

---

### `--mirror -R=<suffixes>` — Reject File Types

Used with `--mirror`. Skip downloading files with the given extensions.

```console
$ wget --mirror -R=jpg,gif https://example.com
```

**Mechanism**: Pre-fetch filter in the crawler. Check URL extension against the reject list
before enqueuing or fetching.

---

### `--mirror -X=<paths>` — Exclude Directories

Used with `--mirror`. Skip any URL whose path starts with an excluded prefix.

```console
$ wget --mirror -X=/assets,/css https://example.com
```

**Mechanism**: Pre-fetch filter. Check URL path prefix against the exclude list before
enqueuing.

---

### `--mirror --convert-links` — Offline Link Rewriting

Used with `--mirror`. After download, rewrite all links in HTML/CSS files to point to
locally saved resources instead of remote URLs.

```console
$ wget --mirror --convert-links https://example.com
```

**Mechanism**: Post-download pass over saved HTML/CSS files. Reuse the HTML scanner to
locate URLs, compute relative paths to the local equivalents, write the rewritten file back.

---

## Module Design

### `config.rs` — Flag Parsing

Manual parse of `std::env::args()`. Handles:
- `--flag=value` and `-F=value` patterns via `split_once('=')`
- bare flags (`-B`, `--mirror`, `--convert-links`)
- positional URL args (anything not starting with `-`)

Returns a `Result<Config, String>` so `main.rs` can print usage and exit cleanly.

---

### `downloader.rs` — Core Download

```
fetch_url(url, config, writer) -> Result<()>
```

1. Print `start at <timestamp>`
2. Send GET, check status — abort with error if not 200
3. Print content size
4. Print save path
5. Stream body chunks through `ProgressWriter` (and optionally `RateLimiter`) into file
6. Print `Downloaded [url]` + `finished at <timestamp>`

Timestamp formatting: `SystemTime` → manual `yyyy-mm-dd hh:mm:ss` without chrono.

---

### `progress.rs` — Progress Bar

A wrapper that sits between the response stream and the file writer.  
Tracks: `bytes_written`, `content_length`, `start_time`, rolling speed window.

Output format (printed with `\r` to stderr):
```
 55.05 KiB / 55.05 KiB [====================================] 100.00% 1.24 MiB/s 0s
```

Units auto-scale: bytes → KiB → MiB → GiB based on file size.

---

### `rate_limiter.rs` — Token Bucket

```rust
pub struct RateLimiter {
    rate: u64,          // bytes per second
    allowance: f64,     // current token balance
    last_check: Instant,
}

impl RateLimiter {
    pub async fn throttle(&mut self, bytes_written: u64);
}
```

After each chunk write: refill tokens based on elapsed time, consume chunk size from
allowance, sleep if allowance goes negative.

---

### `html_parser.rs` — Tag Scanner

Zero-dependency byte-level scanner. No DOM construction. State machine that finds:
- `<a href="...">`
- `<link href="...">`
- `<img src="...">`

Returns `Vec<String>` of raw attribute values. Handles both `"` and `'` quoted attributes.
Used by both the mirror crawler (link extraction) and the convert-links rewriter (URL replacement).

---

### `mirror.rs` — BFS Crawler

```
mirror(start_url, config) -> Result<()>
```

State:
- `frontier: VecDeque<String>` — URLs to visit
- `visited: HashSet<String>` — already processed
- `semaphore: Arc<Semaphore>` — bound concurrency (e.g. 8 workers)

Per URL:
1. Apply `-R` and `-X` filters — skip if matched
2. Fetch page
3. Save to `<domain>/<url-path>` on disk, creating dirs as needed
4. If HTML: parse links, resolve relative URLs to absolute, enqueue unseen same-domain links
5. If `--convert-links`: queue file for post-pass rewrite

---

### `logger.rs` — Output Abstraction

```rust
pub enum Output {
    Stdout,
    File(tokio::fs::File),
}
```

All print statements in the library go through `Output::write(msg)`.  
In `-B` mode the parent sets up the log file before re-execing. The child inherits it.

---

## Build Order (Step by Step)

### Step 1 — Workspace Scaffold
- Init workspace `Cargo.toml`
- Create `wget-lib` and `wget-bin` crates
- Define `Config` struct with all fields
- Implement flag parser — returns `Config` or usage error
- Wire `main.rs`: parse args → print config (debug) → exit
- **Goal**: `cargo build` succeeds, all flags parse correctly

### Step 2 — Basic Download + Output Formatting
- Implement `downloader::fetch_url`
- HTTP GET via reqwest, check status code
- Stream body to file
- Print all required output lines with correct timestamp format
- **Goal**: `wget https://example.com/file.jpg` downloads and prints correct output

### Step 3 — Progress Bar
- Implement `ProgressWriter` wrapping the byte stream
- Track bytes, compute speed, estimate ETA
- Print `\r`-terminated progress line to stderr
- Auto-scale units (KiB/MiB)
- **Goal**: Live progress bar matches spec format exactly

### Step 4 — `-O` and `-P` Flags
- Resolve final save path in `Config` or a helper
- Expand `~` in `-P` path manually
- Join dir + filename correctly
- **Goal**: `-O=meme.jpg -P=~/Downloads/` saves to right location

### Step 5 — `--rate-limit`
- Implement `RateLimiter` token bucket
- Parse `400k` / `2M` suffix in config
- Integrate into download chunk loop
- **Goal**: Download visibly throttled, progress bar shows capped speed

### Step 6 — `-B` Background Mode
- Re-exec self via `std::process::Command` without `-B` flag
- Redirect child stdout+stderr to `wget-log`
- Parent prints message and exits
- **Goal**: `-B` returns to shell immediately, `wget-log` fills up

### Step 7 — `-i` Multi-file Async
- Read input file, collect URLs
- Spawn `tokio::task` per URL
- `join_all`, print per-file result
- **Goal**: Multiple files download concurrently

### Step 8 — `--mirror` Crawler Core
- Implement BFS loop in `mirror.rs`
- HTML parser in `html_parser.rs`
- URL resolution (relative → absolute)
- Filesystem path mirroring
- Domain boundary enforcement
- **Goal**: `--mirror` downloads a small static site into correct folder structure

### Step 9 — `-R` and `-X` Filters
- Add pre-enqueue checks in crawler
- `-R`: match URL file extension
- `-X`: match URL path prefix
- **Goal**: Excluded file types and paths are skipped during mirror

### Step 10 — `--convert-links`
- Post-download pass over saved HTML/CSS
- Scan for remote URLs present in the downloaded set
- Rewrite to relative local paths
- Write files back
- **Goal**: Mirrored site opens in browser with all internal links working offline

---

## Testing Strategy

Each step is independently testable:

- Steps 1–7: use real URLs (small public files) or a local `python3 -m http.server`
- Steps 8–10: spin up a local static site with known link structure for deterministic mirror tests
- Rate limiter: verify with a large file + `--rate-limit=50k`, confirm speed in progress bar

---

## Key Implementation Notes

- **No `chrono`**: Format timestamps manually from `SystemTime` using `UNIX_EPOCH` offset arithmetic
- **No `~` expansion crate**: Resolve `~` via `std::env::var("HOME")`
- **No regex**: All parsing (flags, HTML, URLs) done with `split`, `find`, `chars()`, or byte scanning
- **Error handling**: Use `thiserror` only if needed — otherwise `Box<dyn std::error::Error>` throughout to keep deps at zero beyond tokio + reqwest
- **Relative URL resolution**: Implement a minimal resolver — join base URL with relative href handling `./`, `../`, absolute paths (`/foo`), and protocol-relative (`//foo`)