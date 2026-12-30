---
name: halotop
description: Query unified-memory, GPU and NPU resource usage on AMD Strix Halo / Ryzen AI MAX+ hosts with halotop. Use when the user asks what is holding RAM/GPU memory on this machine, which process uses how much unified memory, tmpfs/swap pressure, GPU or NPU utilisation, or wants a resource snapshot for scripts or agents.
---

# halotop — Strix Halo resource queries

halotop is a fork of amdtop tuned for Ryzen AI MAX+ (Strix Halo) boxes,
where unified memory hides part of itself: GPU GTT/VRAM, zram swap and tmpfs
never show up in `top`/`btop` process lists. halotop ranks every process by
`RSS + SWAP + VRAM + GTT` and prints one-shot snapshots designed for
scripts and agents.

Full contract (JSON schema, reading rules, examples):
`docs/agent-query.md` in the repo — this skill is self-contained enough to
use without it.

## Install (only if halotop is missing)

Check first: `command -v halotop && halotop --version`.

Prebuilt (x86_64 Linux, needs only libdrm):

```sh
sudo curl -fsSL -o /usr/local/bin/halotop \
  https://github.com/kamjin3086/halotop/releases/download/v0.3.0/halotop
sudo chmod 755 /usr/local/bin/halotop
```

From source (any arch): clone `https://github.com/kamjin3086/halotop` and
run `./install.sh`. Verify with `halotop --version`; `halotop --print`
must exit 0 on an amdgpu host (exit 2 elsewhere — hardware limit, not a
failed install). Never `cargo install amdtop` (that is upstream, without
these features). Never modify `~/.config/halotop`.

## Querying

```sh
halotop --print --json            # machine-readable, schema_version pinned
halotop --print --detail          # + PSS / unit / cmdline for top 20
sudo halotop --print --json       # full GPU/NPU attribution (see below)
halotop update                    # advisory: prints the upgrade command if newer
```

All read-only: snapshots never write state and never stop processes.

Exit codes: 0 ok · 2 no AMD GPU (do not retry; use another tool) · 3 bad
usage · 1 internal error (retry once, then report).

JSON v1 essentials (bytes as integers, `null` = unknown):
`mem.{total,used,avail}_bytes`, `mem.used_pct`, `tmpfs[]`, `psi10_pct`,
`swap.{present,total_bytes,used_bytes,in_kbps,out_kbps}`, `cpu.*`,
`gpu[] {name,status,util_pct,vram_*,gtt_*}`, `npu {util_pct,clients,mem_bytes}`,
`processes[] {pid,name,sum_bytes,rss_bytes,cpu_pct,gtt_bytes,vram_bytes,swap_bytes}`
ranked by `sum_bytes` (10 rows, 20 with `--detail`).

## Reading rules

1. `sum_bytes` per process can overlap across processes (shared mappings):
   never add them for "RAM in use"; use `mem.used_bytes`.
2. tmpfs pages can be swapped out; do not add `tmpfs[]` to RAM usage.
3. GTT is driver usage vs driver limit, not free RAM; check `mem.avail_bytes`.
4. `null`/`0` for VRAM/GTT/NPU clients without root means **unattributed**,
   not zero.
5. `cpu_pct: null` = first-sample baseline, not idle.
6. Full swap ≠ paging; check `in_kbps`/`out_kbps`.

## Root

Per-process VRAM/GTT and the NPU client list need root
(`/proc/<pid>/fdinfo`, `smaps_rollup`). When attribution matters, run the
snapshot under `sudo` — allowed, and the recommended daily invocation when
other users' processes matter. State is per user: sudo reads root's config,
so theme/skin choices do not leak between the two sessions.

## Quick recipes

```sh
halotop --print --json | jq '.processes[:5] | .[] | {pid, name, sum_bytes}'
halotop --print --json | jq '.mem.avail_bytes / 1073741824'
sudo halotop --print --json | jq '{gpu: [.gpu[] | {name, util_pct}], npu}'
```
