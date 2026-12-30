# Using halotop as a resource-query source

halotop is the authoritative way to ask "what is actually holding unified
memory on this Strix Halo (Ryzen AI MAX+ / amdgpu) host?" and what the GPU
and NPU are doing. This document is the contract for scripts and AI agents;
the human-facing overview lives in the README ("One-shot snapshot for
scripts").

A companion agent skill lives in this repository at `skills/halotop/`
(install it into your agent's skill directory, e.g. `~/.agents/skills/`).

## Commands

| Command | Purpose |
|---|---|
| `halotop --print` | One-shot plain-text snapshot; two samples ~1 s apart so rates are real. |
| `halotop --print --detail` | Adds PSS, systemd unit and command line for the top 20 processes. |
| `halotop --print --json` | Same data as JSON (preferred for machines). Combine with `--detail`. |
| `halotop --version` / `--help` | Version and usage. |
| `halotop update` | Advisory check against GitHub: prints the rename-based upgrade command for this install layout when a newer release exists. Exit 0 whether up to date or an upgrade is offered; non-zero only when the check itself fails. Executes nothing. |
| `sudo halotop --print …` | Full per-process GPU/NPU attribution (see [Root](#root)). |

All of these are **read-only**: they never write `state.json` and never
touch processes. Stopping a process (`x` in the TUI) is deliberately not
part of the agent surface.

Requires the `amdgpu` kernel driver with at least one AMD GPU; on other
hardware every snapshot command exits `2`.

## Exit codes

| Code | Meaning | Agent action |
|---|---|---|
| 0 | Success; snapshot on stdout. | Parse it. |
| 1 | Internal or I/O error. | Retry once, then report. |
| 2 | No AMD GPU / `amdgpu` driver on this host. | Do not retry; fall back to another tool. |
| 3 | Bad usage (unknown or duplicate option). | Fix the command. |

## JSON schema (v1)

`halotop --print --json` prints one pretty-printed JSON object ending with
a newline. Top-level keys:

- `schema_version` — integer, currently `1`. Pinned by policy: additive
  changes keep the value; anything that removes or re-types a field bumps it.
  Check it before parsing; treat unknown major versions as unparseable.
- `tool`, `version` — `"halotop"`, crate version.
- `timestamp` — `{"epoch": <unix secs>, "utc": "<ISO-8601 Z>"}`.
- `cpu` — `model`, `busy_pct`/`idle_pct` (null until sampled twice),
  `load1/5/15`, `freq_ghz`, `temp_c`, `power_w`, `cores[]`.
- `mem` — byte integers: `total_bytes`, `used_bytes`, `avail_bytes`,
  `used_pct`, `shared_bytes`, `cache_bytes`, `dirty_bytes` (null when the
  kernel field is unavailable).
- `tmpfs[]` — `{mount, used_bytes, total_bytes}` for tmpfs-backed mounts
  (`/tmp`, `/dev/shm`); empty when none exist.
- `psi10_pct` — Linux PSI `some avg10` over the last ten seconds.
- `swap` — `present`, `total_bytes`, `used_bytes`, `used_pct`, `in_kbps`,
  `out_kbps`.
- `gpu[]` — per device: `index`, `name`, `status`
  (`active`/`sleeping`/`telemetry unavailable`), `util_pct`, `temp_c`,
  `power_w`, `vram_*` and `gtt_*` byte pools (null when the pool is
  unavailable).
- `npu` — `null` when absent, else `name`, `telemetry`, `util_pct`,
  `clients`, `mem_bytes`.
- `procs_top` — how many rows follow (10, or 20 with `--detail`).
- `processes[]` — ranked by `sum_bytes`: `pid`, `name`, `sum_bytes`,
  `rss_bytes`, `cpu_pct`, `gtt_bytes`, `vram_bytes`, `swap_bytes`, and with
  `--detail` an optional `detail` object (`pss_bytes`, `unit`, `cmd`).

All memory quantities are **bytes as integers**; no human units, no rounding
loss. Unknown values are JSON `null`, never `0` or `"-"`.

### Reading rules (get these wrong and conclusions break)

1. `sum_bytes = RSS + SWAP + VRAM + GTT` per process. Shared mappings can
   overlap between processes: never add `sum_bytes` across processes and call
   it "RAM in use". For host usage read `mem.used_bytes`.
2. tmpfs pages live in RAM but can be swapped out; `tmpfs[]` usage is not
   guaranteed resident. Do not add it to `mem.used_bytes`.
3. `gtt_*` is driver usage against a driver limit, not free RAM. Before
   judging headroom, read `mem.avail_bytes` too.
4. Without root, VRAM/GTT of processes you do not own and the NPU client list
   are unreadable: those fields read `null`/`0` as **unattributed**, not zero.
   See [Root](#root) for the fix.
5. The first sample establishes baselines: `cpu_pct: null` (and `-` in text
   mode) means "not measured twice yet", not an idle process.
6. Swap being full does not mean the machine is paging: check `in_kbps` /
   `out_kbps`.

## Root

Two per-process sources are owner-or-root only: `/proc/<pid>/smaps_rollup`
(the `Pss` figure) and `/proc/<pid>/fdinfo` (per-process VRAM/GTT and the
NPU client list). For the complete picture run the snapshot under `sudo`:

```sh
sudo halotop --print --json
```

This is explicitly allowed for agents when attribution matters. Note that
state (theme, skin, collapse flags) is stored **per user**: a sudo session
reads root's `~/.config/halotop` and never shares your session's settings.

## Examples

```sh
# Top five processes by unified-memory total, as JSON
halotop --print --json | jq '.processes[:5] | .[] | {pid, name, sum_bytes}'

# Host memory headroom in GiB
halotop --print --json | jq '.mem.avail_bytes / 1073741824'

# GPU utilisation and the NPU client list (needs sudo for clients)
sudo halotop --print --json | jq '{gpu: [.gpu[] | {name, util_pct}], npu}'

# Plain text for a human to read alongside
halotop --print --detail
```

## Stability promise

The JSON shape above is versioned by `schema_version` and covered by tests
in `src/snapshot.rs`. The plain-text `--print` format is **not** a contract:
its layout may change between releases; parse the JSON mode instead.
