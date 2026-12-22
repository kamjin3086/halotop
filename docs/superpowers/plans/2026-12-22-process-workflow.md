# Process workflow implementation plan

**Goal:** Attribute memory and load without confusing allocation with activity. Keep a live PID list by default, with optional grouping, and stable wide panels even when GPU is folded.

**Architecture:** Linux procfs and DRM snapshots feed a separate in-memory view. Group headers are synthetic and never actionable. Identify a process by PID and start ticks; sorting without a user-selected target continues to show the leaders. No long-term storage of command lines or search history. Rust/Ratatui only.

### 1. Independent modules

- [x] Test and implement PID identity, bounded RSS change over 60s and on-demand command reads in src/processes.rs. Check reuse and missing counters.
- [x] Test and implement grouping in src/proc_groups.rs; sort within each group and document non-additivity.
- [x] Verify GPU sources and add whole-disk IO with counter reset tests in src/disk.rs.
- [x] Test and implement fixed CPU / memory and GPU columns in src/ui.rs and src/ui/cpu.rs, including folded and short layouts.
- [x] Test and implement compact and expanded columns in src/ui/processes.rs: adjacent RSS and CPU, changes, distinguish no GPU record from zero.

### 2. State and input integration

- [x] Exercise filtering, expansion, process exit and PID reuse with focused tests before integrating src/app.rs and src/proc_view.rs. Ensure no operation targets a group or a silently replaced process.
- [x] Test keyboard routing before changing src/main.rs. Search mode captures printable keys; pause freezes snapshots, not interaction. Preserve confirmation precedence. Update hints, help and GPU attribution.

### 3. Acceptance

- [x] Validate in isolated terminal sessions, review integrated code, address defects. Document key bindings and accounting limits in README.md.
- [x] Run cargo fmt --all --check, cargo clippy --locked --all-targets --all-features -- -D warnings and cargo test --locked --all-targets --all-features. Review staged changes, commit and verify clean status. No installation or push.

Validation: 179 unit tests and 3 CLI tests pass, cargo fmt and Clippy clean. Checked release build at 80×24, 120×32 and 206×56 in isolated sessions. Verified grouping, search, details and PID tracking, folded GPU summary with full GTT limit at 120 columns. GPU attribution is limited by exported DRM/KFD counters; multi-GPU layout and missing-source behavior are covered by deterministic tests, not multiple devices.
