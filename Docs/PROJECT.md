# Project: wget — Rust Reimplementation

## Goal

Reimplement the core functionality of GNU `wget` in Rust, sufficient to pass the
01-edu audit (`audit.md`) plus a small set of polish bonuses. The deliverable is
a single binary named `wget` that handles single-file downloads, multi-file
async downloads, background mode, rate limiting, and full website mirroring with
offline link conversion.

- **Deadline**: 2026-05-07 (1 week from kickoff 2026-04-30).
- **Definition of done**:
  - Every audit question in `audit.md` answered "yes".
  - The 5 locked bonus features (see below) implemented.
  - `cargo clippy -- -D warnings` clean. `cargo fmt --check` clean.
  - Reviewer agent + user both signed off on every milestone.

## Stack

- **Language**: Rust (edition 2021), locked.
- **Runtime**: `tokio = { version = "1", features = ["full"] }`
- **HTTP**: `reqwest = { version = "0.12", features = ["stream", "rustls-tls"] }`
- **URL parsing/resolution**: `url = "2"` (justified: same-host policy + relative
  URL resolution + percent-encoding correctness for the mirror crawler are
  audit-graded; hand-rolling is high-risk for ~2 days of edge-case bugs).
- **CLI flag parsing**: `clap = { version = "4", features = ["derive"] }` (justified:
  custom proc-derive ruled out; clap's derive API is the clean alternative with
  zero hand-rolled parser code and built-in `--help` generation).
- **No other external crates** without architect approval.
- **Stdlib only** for: timestamp formatting, HTML byte scanner,
  CSS `url(...)` scanner, token-bucket rate limiter, progress bar.
- **Binary name**: `wget`, enforced via `[[bin]] name = "wget"` in
  `wget/Cargo.toml`. Invoke as `./wget` from the workspace root.

## Workspace Layout

Single binary crate — no lib/bin split. All modules live under `wget/src/`.

```
wget/                           # repo root (also the single Cargo workspace member)
├── Cargo.toml                  # [[bin]] name = "wget", all dependencies here
├── Docs/
│   ├── PROJECT.md              # this file (architect-owned)
│   ├── CONTRACT.md             # hard rules (architect-owned)
│   ├── audit.md                # source of truth for grading
│   ├── plan.md                 # original plan (historical reference)
│   └── README.md               # original requirements
├── REVIEW.md                   # produced by reviewer at end of each milestone
└── src/
    ├── main.rs                 # parse args (clap) → dispatch → exit
    ├── error.rs                # WgetError enum
    ├── config.rs               # Config struct (clap derive)
    ├── output.rs               # Output channels (log / progress / error)
    ├── downloader.rs           # HTTP fetch, streaming, file write
    ├── progress.rs             # ProgressWriter (~10Hz refresh, TTY-gated)
    ├── rate_limiter.rs         # token bucket (1000-based)
    ├── filename.rs             # filename derivation rules
    ├── html_parser.rs          # tag + attr byte scanner
    ├── css_parser.rs           # url(...) byte scanner
    ├── url_resolver.rs         # thin wrapper over `url` crate
    └── mirror.rs               # BFS crawler + post-pass convert-links
```

## Flag Reference (locked)

### Parsing rules

Handled by clap v4 derive. Documented behavior (clap may silently accept supersets):

1. Long flags accept `--flag=value` and `--flag value`.
2. Short flags with values accept `-X=value` and `-X value`. (`-Xvalue` is not
   advertised; clap may accept it silently for POSIX compliance — that is fine.)
3. Boolean flags take no value; repeats are no-ops.
4. List-valued flags (`-R`, `-X`) accept comma-separated values; repeating the
   flag accumulates entries.
5. First non-flag token (not consumed as a value) is a positional URL. Multiple
   URLs allowed.
6. `--` terminates flag parsing; everything after is positional.
7. Unknown flags → clap error with usage hint, exit code 2.

### Flag table

| Short | Long                       | Value         | Default   | Behavior                                                                                          | Source       |
|-------|----------------------------|---------------|-----------|---------------------------------------------------------------------------------------------------|--------------|
| `-O`  | `--output-document`        | `<name>`      | derived   | Save downloaded file under this exact name (single-file mode only).                               | Audit        |
| `-P`  | `--directory-prefix`       | `<dir>`       | `.`       | Save into this directory. Expand `~`. Auto-create dir if missing.                                 | Audit        |
| `-i`  | `--input-file`             | `<file>`      | —         | Read newline-separated URLs from file; download all concurrently.                                 | Audit        |
| `-B`  | `--background`             | (none)        | off       | Re-exec into background, redirect stdout+stderr to `wget-log`, suppress progress bar in child.    | Audit        |
| `-R`  | `--reject`                 | `<list>`      | —         | Comma-sep file extensions to skip during `--mirror` (matched on URL last segment).                | Audit        |
| `-X`  | `--exclude-directories`    | `<list>`      | —         | Comma-sep URL path prefixes to skip during `--mirror`. Matches `prefix` and `prefix/...`.         | Audit        |
| —     | `--rate-limit`             | `<n[k\|K\|m\|M]>` | —     | Cap download speed. `k`/`K`=1000 B/s, `m`/`M`=1_000_000 B/s. Plain number = bytes/s.              | Audit        |
| —     | `--mirror`                 | (none)        | off       | Recursively mirror site into `<host>/` folder. Same-host only.                                    | Audit        |
| —     | `--convert-links`          | (none)        | off       | After mirror, rewrite HTML and CSS URLs to local relative paths.                                  | Audit        |
| —     | `--timeout`                | `<seconds>`   | `30`      | Per-request connect+read timeout.                                                                  | Bonus        |
| —     | `--tries`                  | `<n>`         | `3`       | Retry attempts on network errors. Exponential backoff 1s/2s/4s. No retry on 4xx/5xx.              | Bonus        |
| `-q`  | `--quiet`                  | (none)        | off       | Suppress all non-error output.                                                                     | Bonus        |
| `-h`  | `--help`                   | (none)        | —         | Print usage, exit 0.                                                                               | Polish       |
| `-V`  | `--version`                | (none)        | —         | Print `wget-rs <version>`, exit 0.                                                                 | Polish       |

### Flag combination rules

- `-O` + `-i` with 1 URL in the file: allowed, `-O` names the output file.
- `-O` + `-i` with >1 URLs: runtime error after reading the file (not parse-time).
- `--mirror` ignores `-O` (parse-time warning, `-O` discarded).
- `-R`, `-X`, `--convert-links` only valid with `--mirror` (parse-time error otherwise).
- `-B` + `-i` allowed; all output goes to `wget-log`.

## Locked Decisions

### Mirror policy
- **Same-host only**: scheme + host (port included) must match the start URL's
  host. Cross-host links are NOT followed and NOT downloaded.
- **Tag set extracted**: `a[href]`, `link[href]`, `img[src]`, `script[src]`,
  `source[src]`, and CSS `url(...)` references.
- **Filesystem layout**: `<host>/<url-path>`. Directory roots (URL ending in `/`
  or empty path) become `<host>/.../index.html`.
- **Concurrency cap**: `tokio::sync::Semaphore` of size `8`.

### `-i` multi-download
- **Concurrency cap**: semaphore of size `16`. Per-URL spawn, `join_all`,
  separate completion lines (no in-place multi-bar rendering).

### Rate limiter
- **Units**: 1000-based. Accept both lowercase and uppercase: `k`/`K`=1000 B/s,
  `m`/`M`=1_000_000 B/s. Plain integer = bytes/s.
- **Mechanism**: token bucket, refilled per elapsed time, sleeps via
  `tokio::time::sleep` when allowance goes negative. Applied after each chunk
  write.

### Filename derivation (when `-O` not provided)
1. If response includes `Content-Disposition: filename=...`, use that (sanitized
   to basename only).
2. Else, last non-empty segment of the URL path, percent-decoded.
3. Else (URL ends in `/` or path empty), `index.html`.
4. Sanitize: strip path traversal (`../`), forbid empty result, replace any
   resulting empty with `index.html`.

### `-B` exact stdout string
```
Output will be written to ‘wget-log’.\n
```
Curly single quotes (`U+2018` and `U+2019`), trailing period, single newline.
Audit grader is the source of truth.

### `wget-log` file format (no progress bar, no `\r`)
```
start at <yyyy-mm-dd hh:mm:ss>
sending request, awaiting response... status 200 OK
content size: <bytes> [~<rounded>MB]
saving file to: ./<filename>
Downloaded [<url>]
finished at <yyyy-mm-dd hh:mm:ss>
```

### Output channels
Three logical channels resolved once in `main`:
- **log**: stdout in foreground, file in `-B` mode, `/dev/null` in `-q` mode.
- **progress**: stderr only when stderr is a TTY and not in `-B` or `-q` mode.
- **error**: stderr always (color-prefixed `error:` when stderr is TTY).

### HTTP client defaults
- `Accept-Encoding: identity` always (keep `Content-Length` honest).
- Follow 3xx redirects (reqwest default).
- Reject TLS errors by default (no `--no-check-certificate`).
- Per-request timeout from `--timeout` (default 30s).
- Retry on network errors per `--tries` (default 3) with 1s/2s/4s backoff.

## Bonus Features (5 locked)

| # | Feature                          | Lands in milestone |
|---|----------------------------------|--------------------|
| 1 | `Accept-Encoding: identity` always | M2                |
| 2 | `--timeout=<seconds>` (default 30) | M2                |
| 3 | `-q` / `--quiet`                   | M7                |
| 4 | Color error output (TTY-gated)     | M11               |
| 5 | `--tries=N` w/ exp backoff 1s/2s/4s | M11               |

Tier 1 polish (from earlier round, also locked): `--help`, `--version`,
clippy clean, rustfmt clean, atomic writes (`.partial` → rename), HEAD-request
optimization in mirror (skip when content type rules out HTML/asset early),
typed `WgetError` enum, graceful `Ctrl+C` handler.

## Out of Scope (explicit)

- FTP protocol.
- `-c` / resume / partial-content range requests.
- Retry on 4xx/5xx (only network errors retry).
- `-r` / `-l` (level-bounded recursion separate from `--mirror`).
- `-N` / timestamp-based downloading.
- `-S` / server-response printing.
- `--user-agent` flag.
- `--no-check-certificate`.
- Multi-bar concurrent progress rendering for `-i` mode.
- Cross-host asset fetching during mirror.
- Cookies, auth, proxies.
- Resume on partial files.

## Audit Test URLs (reference fixtures)

Single file:
- `https://pbs.twimg.com/media/EMtmPFLWkAA8CIS.jpg`
- `https://golang.org/dl/go1.16.3.linux-amd64.tar.gz`
- `https://assets.01-edu.org/wgetDataSamples/Sample.zip`

Path/name:
- `https://assets.01-edu.org/wgetDataSamples/20MB.zip` (with `-O` and `-P`)

Rate limit:
- `https://assets.01-edu.org/wgetDataSamples/20MB.zip` at `300k`, `700k`, `2M`

Multi-file (`downloads.txt`):
```
https://assets.01-edu.org/wgetDataSamples/Image_20MB.zip
https://assets.01-edu.org/wgetDataSamples/20MB.zip
https://assets.01-edu.org/wgetDataSamples/Image_10MB.zip
```

Background:
- `./wget -B https://assets.01-edu.org/wgetDataSamples/20MB.zip`

Mirror:
- `./wget --mirror --convert-links http://corndog.io/`
- `./wget --mirror https://oct82.com/`
- `./wget --mirror --reject=gif https://oct82.com/`
- `./wget --mirror https://trypap.com/` (expected: `css  img  index.html`)
- `./wget --mirror -X=/img https://trypap.com/` (expected: `css  index.html`)
- `./wget --mirror https://theuselessweb.com/`

## Schedule (12 milestones, 1 week)

| Day                | Milestone | Goal                                                | Gate B — run manually                                                                                |
|--------------------|-----------|-----------------------------------------------------|-------------------------------------------------------------------------------------------------------|
| Day 1 (Thu Apr 30) | **M1**    | Workspace + Config + flag parser + binary `wget`    | `cargo test` (15 tests); `./wget --help`                                                              |
| Day 2 (Fri May 1)  | **M2**    | Single-file download + output formatting + bonuses 1–2 | `./wget https://pbs.twimg.com/media/EMtmPFLWkAA8CIS.jpg`                                           |
| Day 2 (Fri May 1)  | **M3**    | Progress bar (~10Hz, TTY-gated, KiB/MiB scale)      | `./wget https://assets.01-edu.org/wgetDataSamples/Sample.zip`                                         |
| Day 3 (Sat May 2)  | **M4**    | `-O` and `-P` flags                                 | `./wget -O=test_20MB.zip -P=~/Downloads/ https://assets.01-edu.org/wgetDataSamples/20MB.zip`         |
| Day 3 (Sat May 2)  | **M5**    | `--rate-limit` (300k / 700k / 2M)                   | `./wget --rate-limit=300k https://assets.01-edu.org/wgetDataSamples/20MB.zip`                         |
| Day 4 (Sun May 3)  | **M6**    | `-i` multi-file async                               | `./wget -i=downloads.txt` (3 URLs, finish order ≠ input order)                                        |
| Day 4 (Sun May 3)  | **M7**    | `-B` background + `-q` quiet                        | `./wget -B https://assets.01-edu.org/wgetDataSamples/20MB.zip`                                        |
| Day 5 (Mon May 4)  | **M8**    | `--mirror` BFS core (same-host, fs layout)          | `./wget --mirror https://trypap.com/` → `css  img  index.html`                                        |
| Day 6 (Tue May 5)  | **M9**    | `-R` / `-X` filters                                 | `./wget --mirror --reject=gif https://oct82.com/` ; `./wget --mirror -X=/img https://trypap.com/`    |
| Day 6 (Tue May 5)  | **M10**   | `--convert-links` + CSS `url()` rewriting           | `./wget --mirror --convert-links http://corndog.io/` (open in browser)                                |
| Day 7 (Wed May 6)  | **M11**   | Bonus polish: color errors, `--tries`, atomic writes, `--help`, `--version`, ctrl+c | `cargo test && ./wget --help && ./wget --version`          |
| Day 7 (Wed May 6)  | **M12**   | Full audit dry-run                                  | Run every audit command from `Docs/audit.md` manually                                                 |
| Buffer (Thu May 7) | —         | Slack for any failed audit question                 | —                                                                                                     |

## Team

- **architect**: this session — owns PROJECT.md, CONTRACT.md, milestone gating.
- **rust-backend**: persistent agent, kept alive across all 12 milestones, one
  task at a time. Owns `src/`, `Cargo.toml`, `scripts/`.
- **reviewer**: spawned at the end of every milestone. Owns Gate A (code
  quality). Produces section in `REVIEW.md`.
- **user**: human. Owns Gate B (functional verification). Runs
  `scripts/test-mX.sh` and confirms behavior.

No `infra` agent (user handles git + environment). No `nextjs-frontend` /
`designer` (no UI). No `optimizer` until after final reviewer approval.

## Decisions Log

- **2026-04-30**: Locked Rust + tokio + reqwest(stream, rustls-tls) + url v2 + clap v4.
  Justified `url` crate over hand-roll: mirror correctness is audit-graded; URL
  resolution edge cases (`./`, `../`, `//host`, percent-encoding, query strings,
  fragments) are 2 days of bug surface. Justified `clap`: custom proc-derive macro
  ruled out; clap derive is the clean production alternative.
- **2026-05-01**: Switched to single binary crate (no lib/bin split). All modules
  under `src/`. Simpler structure for a standalone CLI — no external consumers of
  the library.
- **2026-04-30**: Same-host-only mirror policy. Trypap.com audit expectation
  (`css img index.html` only) confirms cross-host CDN assets are NOT expected to
  be fetched.
- **2026-04-30**: Tag set extended beyond README's `a/link/img` to include
  `script[src]` and `source[src]` (corndog.io needs JS to render in browser),
  plus CSS `url(...)` (oct82.com needs CSS-loaded backgrounds).
- **2026-04-30**: Milestone-by-milestone strict gating with two-gate
  (reviewer + user) handoff. No batching. Hard-stop after every milestone.
- **2026-04-30**: Dropped `--user-agent` from bonus list (user choice). Kept
  `Accept-Encoding: identity`, `--timeout`, `-q/--quiet`, color errors,
  `--tries`.
- **2026-04-30**: `-B` stdout uses curly quotes (`‘ ’`, U+2018/U+2019) per audit
  literal text.
