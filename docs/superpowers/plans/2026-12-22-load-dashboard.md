# Load dashboard implementation plan

**Goal:** Make CPU, GPU, memory headroom and per-process attribution visible on the first screen.

**Architecture:** Keep the synchronous Rust sampler, with pure parsers and bounded Ratatui layouts. Preserve terminal controls, history and persisted settings. See ../specs/2026-12-22-load-dashboard-design.md.

### Task 1: Sample memory pressure and tmpfs

- [x] In src/memory.rs, test missing/valid Linux pressure, swap deltas including reset and first read, and tmpfs accounting. Run cargo test --locked memory::tests; expect missing implementation.
- [x] Implement optional metrics from procfs and statfs using existing libc. Integrate through SystemMem::tick in src/cpu.rs; rerun focused tests, expect pass.

### Task 2: Recover CPU sampling

- [x] Test initial baseline, failed reads, real zero and recovery in src/cpu.rs. Run cargo test --locked cpu::tests, expect missing recovery.
- [x] Implement counter validation and avoid invalid history samples in src/app.rs. Rerun tests; expect pass.

### Task 3: Reflow the monitor

- [x] Add failing layout and column tests in src/ui.rs and src/ui/processes.rs. Run cargo test --locked ui::, expect missing fields/columns.
- [x] Pair CPU and GPU on wide terminals, render pressure, tmpfs, idle and VRAM headroom, bound core height and fold idle NPU. Keep process metrics near PID and name. Test snapshots and column priorities; expect pass.
- [x] Update README.md, inspect wide and compact terminals, check expand/collapse, review and fix regressions.

## Validation

- [x] Run cargo fmt --all --check, cargo clippy --locked --all-targets --all-features -- -D warnings and cargo test --locked --all-targets --all-features. Expect exit 0. Stage explicit paths, review, commit coherent changes and inspect git status.

Validation: 127 unit tests and 3 CLI tests passed. Checked the release build on a Ryzen AI MAX+ 395 with one GPU and XDNA in isolated tmux sessions at 80×24, 100×30, 120×32 and 206×56. Each went from sampling to live CPU usage without restarting. Confirmed tmpfs, separate VRAM and GTT readouts, sorting, process detail and section folding. Multi-GPU coverage is deterministic layout testing, not a hardware capture. The reported persistent CPU loss was not reproduced.
