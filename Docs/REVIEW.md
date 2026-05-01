## M1 Gate A — APPROVE
Date: 2026-05-01

### Checklist
- [x] `cargo build` succeeds, zero errors
- [x] `cargo clippy -- -D warnings` zero warnings
- [x] `cargo fmt --check` clean
- [x] No `unwrap()` / `expect()` outside `#[cfg(test)]`
- [x] No `panic!` in library code
- [x] All fallible paths return `Result<_, WgetError>`
- [x] No new external crates beyond the locked set: `clap 4`, `tokio 1`, `reqwest 0.12`, `url 2`
- [x] Functions under 60 lines where reasonable
- [x] No dead code beyond the documented `#[allow(dead_code)]` on `Config`
- [x] `scripts/test-m1.sh` is executable and self-contained

### Notes
All Gate A checks pass cleanly.

- Build, clippy (`-D warnings`), and `fmt --check` all return exit 0 with no diagnostics.
- `grep` over `src/` for `unwrap()`, `.expect(`, and `panic!` returns no matches.
- `Cargo.toml` declares exactly the four locked crates: `clap 4` (derive), `tokio 1` (full), `reqwest 0.12` (stream + rustls-tls), `url 2`.
- Function sizes: `Config::from_args` ~30 lines, `validate` ~14 lines, `parse_rate` ~19 lines, `WgetError` impls trivial. All comfortably under 60.
- `#[allow(dead_code)]` appears once, on `Config`, with the documented rationale comment ("fields wired up across later milestones"). Acceptable per checklist.
- Error type is minimal and forward-looking: `ParseError(String)` and `Io(std::io::Error)` with a `From<io::Error>` impl and proper `Error::source()` chaining. Good shape for future milestone expansion.
- `main` delegates to `run() -> Result<(), WgetError>` and exits 1 on error — the only place a process exit happens, with no panicking paths.
- `scripts/test-m1.sh` is `0755`, uses `set -u`, traps cleanup, builds with `cargo build`, creates a self-managed `./wget` symlink, and runs 14 cases covering parse-accept and parse-reject paths. Self-contained: no network, no external fixtures.

Minor observation (non-blocking, informational only): `parse_rate` will reject suffixes other than `k/K/m/M` via the fallthrough arm, which is the intended behaviour — worth a unit test in a later milestone to lock it in. Not a Gate A concern.

Verdict: APPROVE.

## M2 Gate A — CHANGES REQUESTED
Date: 2026-05-01

### Checklist
- [x] `cargo build` zero errors (`Finished dev profile ... in 0.98s`)
- [x] `cargo clippy -- -D warnings` zero warnings (`Finished dev profile ... in 0.27s`, no diagnostics)
- [x] `cargo fmt --check` clean (exit 0, no diff)
- [x] `cargo test` all pass — **31 tests passed, 0 failed, 0 ignored** (16 new in `downloader::tests`, 15 carried from M1)
- [x] No `unwrap()` / `expect()` outside `#[cfg(test)]` (grep over `src/{downloader,main,error}.rs` returns no matches)
- [x] No `panic!` in non-test code (same grep)
- [x] No new crates beyond locked set — `Cargo.toml` still lists exactly `clap 4`, `tokio 1`, `reqwest 0.12`, `url 2`
- [x] `unsafe` block has a safety comment and the usage is sound (see Notes)
- [x] Functions under 60 lines (longest: `download` 55, `local_time_parts` 53; all others ≤ 28)
- [x] `WgetError::HttpStatus` IDE false-positive — actually constructed at `downloader.rs:53` and matched at `main.rs:11`; clippy is clean with no `#[allow(dead_code)]` hiding it
- [ ] **Audit-spec output format matches the 6-line PROJECT.md / audit.md fixture — FAILS**

### Notes

**Tooling gates — all green.**
- `cargo build`, `cargo clippy -- -D warnings`, `cargo fmt --check`, `cargo test` all return exit 0 with no diagnostics. 31 tests pass.
- The IDE warning that `WgetError::HttpStatus` is never constructed is stale/incorrect: it is constructed at `src/downloader.rs:53` (`return Err(WgetError::HttpStatus(...))`) and consumed at `src/main.rs:11` (the `match &e { WgetError::HttpStatus(...) => ... }` arm) and `src/error.rs:24,32` (`Display` and `Error::source`). Clippy with `-D warnings` confirms the variant is fully reachable — no `#[allow(dead_code)]` needed or present on `WgetError`.

**`unsafe` block (`src/downloader.rs:192-243`) — sound.**
- Uses `localtime_r(3)` (thread-safe variant — correct choice) declared inline via `unsafe extern "C"` to avoid pulling the `libc` crate.
- Safety comment present at lines 214-216 explaining the invariants: pointer to a stack-allocated `CTm`, valid `time_t` pointer, null-return handled.
- `CTm` layout includes `tm_gmtoff: i64` and `tm_zone: *const i8` after the standard fields — this matches glibc, musl, and Apple libc (the BSD extension). Linux/macOS targets are the documented support set, so the `repr(C)` layout is correct.
- Null-return path is handled (line 232-234) and falls back to UTC via `utc_time_parts` (lines 175 and 250-278), which is a pure-Rust Howard Hinnant civil-date implementation — has unit tests for both Unix epoch and 2026-05-01.
- `#[cfg(unix)]` / `#[cfg(not(unix))]` split is correct: non-Unix returns `None` and gracefully falls back to UTC. Acceptable.

**Other code-quality observations (non-blocking).**
- `derive_filename` correctly handles invalid URL, empty path, root path, trailing slash (uses last segment), percent-decoded filenames, query strings, and the traversal sanitisation (`.`, `..`, `/` rejected to `index.html`). 7 unit tests cover this matrix.
- `format_content_size` matches PROJECT.md spec (rounded integer MB). Audit.md example uses two decimals (`0.06MB`) but PROJECT.md is the locked decision — implementation follows the lock.
- `percent_decode` is a hand-rolled minimal decoder; correctly bounded, falls back to `String::from_utf8_lossy`. Acceptable for M2.
- `client.timeout(...)` in reqwest is a **total** request timeout, not connect+read split as PROJECT.md "HTTP client defaults" describes. Functionally fine for M2 — the spec language is loose ("Per-request connect+read timeout"). No change required this milestone.

---

### Blocking issues

#### [C1] Audit-spec output format has an extra blank line before `Downloaded [...]`
**File:** `src/downloader.rs:75-78`
**Severity:** Critical
**Category:** Contract / Audit-spec

**Problem.**
PROJECT.md "`wget-log` file format" and `Docs/audit.md` (lines 83-90) both lock the output as **six contiguous lines**:

```
start at <yyyy-mm-dd hh:mm:ss>
sending request, awaiting response... status 200 OK
content size: <bytes> [~<rounded>MB]
saving file to: ./<filename>
Downloaded [<url>]
finished at <yyyy-mm-dd hh:mm:ss>
```

The current implementation injects a blank line via `println!();` at line 76 before `Downloaded [...]`:

```rust
// ---- footer ----
println!();
println!("Downloaded [{url}]");
println!("finished at {}", format_local_timestamp(SystemTime::now()));
```

This produces a 7-line output (6 content lines + 1 blank). The audit question for M7 is *"Is the structure of the file organized like above?"* — a stray blank line in the middle of the block is a visible structural deviation against the locked fixture. It will also leak straight into M7's `wget-log` writer (which reuses these println paths). M3 will additionally print the progress bar between line 4 and `Downloaded`, so any "spacer" the blank line is intended to provide should be the responsibility of M3, not M2.

**Fix.**
Remove the bare `println!();` at `src/downloader.rs:76`. The footer should be:

```rust
// ---- footer ----
println!("Downloaded [{url}]");
println!("finished at {}", format_local_timestamp(SystemTime::now()));
```

If a separator before `Downloaded` is wanted in M3 once the progress bar lands, gate it behind the progress writer (which owns its own newline-after-final-render), not the audit-spec output writer.

---

### Required before M3 is unblocked

- Fix [C1]: remove the stray `println!();` at `src/downloader.rs:76`.
- Re-run `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` — all must remain green.
- Manually verify with `./wget https://pbs.twimg.com/media/EMtmPFLWkAA8CIS.jpg` that stdout is exactly six lines matching the PROJECT.md / audit.md fixture.

**Agents responsible:** rust-backend ([C1]).

Verdict: **CHANGES REQUESTED**.

---

## M2 Gate A (re-review) — APPROVE
Date: 2026-05-01

**Scope:** Re-review of `src/downloader.rs` only (sole file changed since prior CHANGES REQUESTED verdict).

### Fix verification

**[C1] Blank `println!()` removed — RESOLVED.**
`src/downloader.rs` lines 67–77 now emit exactly six print statements in spec order:
1. `start at <ts>` (L32)
2. `sending request, awaiting response... status <code> <reason>` (L46–50)
3. `content size: <bytes> [~<X>MB]` | `unknown` (L65)
4. `saving file to: ./<filename>` (L70)
5. `Downloaded [<url>]` (L76)
6. `finished at <ts>` (L77)

No blank line between `saving file to:` and `Downloaded`. Format matches PROJECT.md fixture exactly.

**[C2 / dead-code] `#[cfg(not(unix))]` resolved via `compile_error!` — RESOLVED.**
`src/downloader.rs` L194–195:
```rust
#[cfg(not(unix))]
compile_error!("wget targets unix only; localtime_r is required");
```
This is the correct pattern: on unix targets the attribute is inactive (no warning, no dead code); on non-unix targets compilation fails fast with a clear message rather than silently falling back. No inactive `cfg`-gated stub function remains.

### Tooling gates (exact output)

| Gate | Result |
|---|---|
| `cargo build` | `Finished \`dev\` profile [unoptimized + debuginfo] target(s) in 0.84s` — clean |
| `cargo clippy -- -D warnings` | `Finished \`dev\` profile ...` — zero warnings |
| `cargo fmt --check` | exit 0 — clean |
| `cargo test` | `test result: ok. 31 passed; 0 failed; 0 ignored` |

### Verdict

**APPROVE** — both blocking findings from the prior round are resolved, all four tooling gates pass cleanly, and the six-line stdout format conforms to PROJECT.md.

## M2 Gate A (final) — APPROVE
Date: 2026-05-01
