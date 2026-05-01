# CONTRACT — wget Rust Reimplementation

This document is the **law**. Every agent (and the user, where applicable)
operates under these rules. Violations are blocking. The architect is the only
party who can amend this contract; amendments are versioned at the bottom.

---

## Hard Rule 1 — Strict Milestone-by-Milestone Execution

The Rust agent works **one milestone at a time** and **stops immediately** at
the milestone's end.

- No batching. No "I'll do M2 and M3 together because they're small."
- No skipping. If M5 depends on M4, M4 must be fully gated-through first.
- No proceeding past a milestone without an **explicit unblock message** from
  the architect.
- The agent's milestone task description will end with the literal sentence:
  *"Stop after this milestone. Do NOT proceed. Hand back to architect with the
  handoff note."*

Violation = failed gate, work reverted, milestone re-run.

---

## Hard Rule 2 — Two-Gate Handoff per Milestone

Every milestone closes with **two independent gates**. Both must explicitly
pass before the next milestone is unblocked.

### Gate A — Reviewer (Code Quality)

The `reviewer` agent runs at milestone end. Reviewer's checklist:
- `cargo build --release` succeeds, zero warnings.
- `cargo clippy -- -D warnings` zero warnings.
- `cargo fmt --check` clean.
- Module structure matches `PROJECT.md` workspace layout.
- Error handling: no `unwrap()` / `expect()` outside tests except in
  documented invariant cases. All fallible paths return `Result<_, WgetError>`.
- No `panic!` in library code.
- No new external crates beyond Cargo.toml's locked set.
- 01-edu good-practices: no dead code, meaningful names, functions <60 lines
  where reasonable, no copy-pasted logic.
- Reviewer appends a milestone section to `REVIEW.md` with verdict
  `APPROVE` or `CHANGES REQUESTED`. Changes-requested → architect creates fix
  tasks, reviewer re-runs.

### Gate B — User (Functional)

The user runs `scripts/test-mX.sh` (and any audit command listed in the
milestone's row of the schedule) on real hardware with real network. User
returns `PASS` or `FAIL: <reason>` to the architect.

### Gating logic

| Gate A | Gate B | Outcome                                              |
|--------|--------|------------------------------------------------------|
| PASS   | PASS   | Architect unblocks next milestone.                   |
| PASS   | FAIL   | Architect creates fix task. Both gates re-run.       |
| FAIL   | PASS   | Architect creates fix task. Gate A re-runs.          |
| FAIL   | FAIL   | Architect creates fix task. Both gates re-run.       |

The user's PASS is recorded by the architect in the milestone's task
completion. The reviewer's PASS is in `REVIEW.md`.

---

## Hard Rule 3 — Per-Milestone Deliverables

Every milestone, the Rust agent produces:

1. **Implementation** — code changes within the agent's owned files.
2. **Rust unit tests** — `#[cfg(test)]` module at the bottom of every file that
   contains testable logic. Tests cover the happy path and key error cases for
   that module's functions. Use `clap`'s `try_parse_from` for CLI parsing tests.
   `cargo test` must pass with zero failures before handoff.
3. **Handoff note** — 1 to 3 bullets in the agent's reply message:
   - What files changed/created.
   - How to verify (`cargo test`).
   - Anything the reviewer or user must know.

Missing any of items 1–3 = Gate A automatic FAIL.

Gate B (user functional check) is done by the user running the binary manually against real URLs — no scripts required.

---

## Hard Rule 4 — Flag Parsing Rules (verbatim)

Flag parsing is handled by clap v4 derive (`src/config.rs`). The following
rules describe the **advertised and tested** behavior:

1. Long flags accept BOTH `--flag=value` AND `--flag value`.
2. Short flags with values accept `-X=value` AND `-X value`. (`-Xvalue` is not
   advertised; clap may silently accept it for POSIX compliance — that is acceptable.)
3. Boolean flags take no value; repeating is a no-op.
4. List-valued flags (`-R`, `-X`) accept comma-separated values; repeating the
   flag accumulates entries.
5. First non-flag token (not consumed as a value) is treated as a positional
   URL. Multiple positional URLs are allowed.
6. `--` terminates flag parsing; everything after is positional.
7. Unknown flags → clap error with usage hint, exit code 2.

Mutual-exclusion rules:
- `-O` + `-i` with **1 URL in the file** → allowed; `-O` names the single output file.
- `-O` + `-i` with **>1 URLs in the file** → runtime error (checked after reading the file, not at parse time).
- `-R` / `-X` / `--convert-links` without `--mirror` → parse error.
- `--mirror` + `-O` → warning, `-O` discarded.

---

## Hard Rule 5 — Same-Host-Only Mirror Policy

The `--mirror` crawler MUST follow only URLs whose `(scheme, host, port)` tuple
matches the start URL's tuple. Cross-host references are:
- NOT enqueued.
- NOT downloaded.
- Left unrewritten by `--convert-links` (they remain absolute URLs).

---

## Hard Rule 6 — `-B` Stdout String (exact bytes)

When `-B` is used, the parent process MUST print exactly:

```
Output will be written to ‘wget-log’.\n
```

- Curly single quotes: U+2018 (`‘`) and U+2019 (`’`).
- Single trailing period.
- Single trailing newline.
- No leading whitespace, no extra trailing characters.

The `wget-log` file content MUST match the audit format exactly: 6 lines, no
progress bar, no `\r` characters, no ANSI escapes.

---

## Hard Rule 7 — Mirror Tag Set

The HTML scanner MUST extract URL attributes from these tags only:

- `<a href="...">`
- `<link href="...">`
- `<img src="...">`
- `<script src="...">`
- `<source src="...">`

The CSS scanner MUST extract URL references from `url(...)` syntax (handling
optional single quotes, double quotes, or no quotes; whitespace tolerant).

No other tags. No `<iframe>`, no `<video poster>`, no `srcset`, no inline
`style="..."` attributes.

---

## Hard Rule 8 — Concurrency Caps

- `-i` multi-file mode: `tokio::sync::Semaphore` of size **16**.
- `--mirror` crawler: `tokio::sync::Semaphore` of size **8**.

Both as named constants in `src/main.rs` (or a dedicated `src/consts.rs`):
```rust
pub const MAX_INPUT_FILE_CONCURRENCY: usize = 16;
pub const MAX_MIRROR_CONCURRENCY: usize = 8;
```

---

## Hard Rule 9 — Rate-Limit Units

- Pure number = bytes/second (`--rate-limit=1024`).
- Suffix `k` or `K` = ×1000 (`--rate-limit=300k` = 300_000 B/s).
- Suffix `m` or `M` = ×1_000_000 (`--rate-limit=2M` = 2_000_000 B/s).
- All other suffixes → parse error.

The observed download speed in the progress bar MUST always be ≤ the configured
cap. Burst tolerance is acceptable but the rolling 1-second average must
respect the cap.

---

## Hard Rule 10 — Binary Name

The binary MUST be named `wget`. Achieved via:

```toml
# Cargo.toml (single crate root)
[[bin]]
name = "wget"
path = "src/main.rs"
```

After `cargo build --release`, the audit binary is
`target/release/wget`. The user invokes it as `./wget` (with a symlink or
copy at the workspace root, set up by the test scripts).

---

## Hard Rule 11 — No Git Operations

The Rust agent MUST NOT run `git init`, `git add`, `git commit`, `git push`,
or any other `git` command. The user handles all version control.

The agent MAY:
- Read files in the workspace.
- Write files within owned directories.
- Run `cargo`, `rustc`, `bash`, `./wget`, and project test scripts.

The agent MAY NOT:
- Modify `.gitignore` without architect approval.
- Create `.git/` or any git metadata.
- Push or fetch from remotes.

---

## Hard Rule 12 — Locked Dependency Set

`Cargo.toml` (single crate) MUST contain only:

```toml
tokio = { version = "1", features = ["full"] }
reqwest = { version = "0.12", features = ["stream", "rustls-tls"] }
url = "2"
clap = { version = "4", features = ["derive"] }
chrono = { version = "0.4", features = ["clock"] }
```

Adding any other crate (including dev-dependencies) requires an explicit
architect-approved amendment to this contract. Justification must include:
- Why stdlib + locked set cannot do it.
- Maintenance status of the proposed crate.
- Compile-time and binary-size impact.

---

## Hard Rule 13 — Persistent Rust-Backend Agent

A single `rust-backend` agent instance handles **all 12 milestones**.

- The agent is spawned once at the start of M1.
- The agent stays alive across milestone gates (re-prompted, not re-spawned).
- The architect's per-milestone messages are appended to the same agent
  thread; the agent retains context across milestones.
- The agent is decommissioned only after M12 has passed both gates and the
  user confirms project completion.
- Re-spawning would lose accumulated context (codebase shape, decisions made
  mid-implementation, naming conventions). This is forbidden.

If the agent thread becomes unrecoverable, the architect coordinates a clean
restart with a recap message that re-establishes context from `PROJECT.md`,
`CONTRACT.md`, and the current milestone state.

---

## Agent Ownership Map

| Path                         | Owner          | Notes                                    |
|------------------------------|----------------|------------------------------------------|
| `Cargo.toml`                 | rust-backend   | Single crate manifest + all deps.        |
| `src/`                       | rust-backend   | All application code.                    |
| `Docs/PROJECT.md`            | architect      | Read-only for everyone else.             |
| `Docs/CONTRACT.md`           | architect      | Read-only for everyone else.             |
| `REVIEW.md`                  | reviewer       | Append-only per milestone.               |
| `Docs/audit.md` / `Docs/README.md` / `Docs/plan.md` | user (read-only)| Source documents, never modified. |
| `.git/`, `.gitignore`        | user           | Hands-off for all agents.                |

---

## Communication Protocol

- **Architect → rust-backend** at milestone start: a self-contained task
  message including milestone number, goal, files in scope, exact deliverables,
  and the literal stop-after-this-milestone sentence.
- **rust-backend → architect** at milestone end: handoff note with the 3
  bullets, plus confirmation that `scripts/test-mX.sh` runs cleanly.
- **Architect → reviewer** after handoff: spawn or re-prompt reviewer with
  Gate A checklist + the milestone's diff context.
- **Reviewer → architect**: PASS or CHANGES REQUESTED in `REVIEW.md`.
- **Architect → user** when Gate A passes: "Gate A approved. Please run
  `scripts/test-mX.sh` and confirm Gate B."
- **User → architect**: PASS or FAIL with reason.
- **Architect → rust-backend** on full pass: "Both gates approved. Begin MX+1."

---

## Amendments

| Date       | Section   | Change                                                          | Approved by |
|------------|-----------|-----------------------------------------------------------------|-------------|
| 2026-04-30 | —         | Initial contract.                                               | architect   |
| 2026-05-01 | Rule 4    | Dropped `-Xvalue` from advertised syntax; `-X=value` and `-X value` only. | user |
| 2026-05-01 | Rule 12   | Added `clap = { version = "4", features = ["derive"] }` to locked dep set. | user |
| 2026-05-01 | Rules 4,8,10,12; Ownership | Switched to single binary crate; removed lib/bin split; all paths updated. | user |
| 2026-05-01 | Rule 4    | `-O` + `-i` no longer a parse-time error. Allowed when input file has exactly 1 URL; runtime error when >1. | user |
| 2026-05-01 | Rule 12   | Added `chrono = { version = "0.4", features = ["clock"] }`. Replaces inline unsafe `localtime_r` FFI — one-liner for local timestamps, no unsafe code. | user |
