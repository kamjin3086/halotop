# halotop — Strix Halo unified-memory fork of amdtop

> A personal fork of [lhl/amdtop](https://github.com/lhl/amdtop), based on
> v0.2.6 (`0f66724`). Published at
> [kamjin3086/halotop](https://github.com/kamjin3086/halotop), default branch
> `main`. **Not intended for upstream submission.**
>
> Everything below the divider is the upstream README, kept verbatim. Only the
> section above it describes this fork.

![halotop on a Strix Halo APU: the process table sorted by the combined sum with a root-owned model server on top, the expanded NPU client list, and the detail pane open underneath on a desktop process](docs/screenshot-fork.png)

*PROCESSES sorted by `SUM≈` (`RSS + SWAP + VRAM + GTT`) on a Ryzen AI MAX+ 395,
captured as root. The leader is a root-owned model server: 40.4G resident plus
**33.6G of GTT** the GPU driver holds on its behalf — invisible to
resident-only views. The highlighted row shows the same story for a desktop
process (622M GTT, 136M VRAM). The expanded NPU panel lists device clients
with per-context memory, and the `d` detail pane below expands the selected
process — here a desktop one — with its command line, owning systemd unit and
io counters.*

## Why this fork exists

On a Strix Halo (Ryzen AI MAX+) box, `btop`/`top` reported roughly 23 GiB of
memory in use while the process list added up to less than 10 GiB. That gap is
not a leak: a large part of unified memory is never part of any process' RSS —
zram-compressed swap pages, GPU GTT/VRAM, page cache, tmpfs/shmem and kernel
slab. amdtop's process table made this harder to reason about because it only
listed DRM clients, so a process that pins gigabytes through RSS + swap (as
containerised services often do) did not show up at all.

This fork turns the process table into an answer to *"what is actually holding
my unified memory, and what can I do about it?"* — without changing how the
rest of amdtop works.

## What this fork changes

| Area | Change |
|---|---|
| **Process list** | Lists **every** process, not just GPU clients, across the full terminal width. Kernel threads and zombies (no address space) are filtered out. `a` toggles back to GPU clients only. |
| **Combined allocations** | `RSS + SWAP + VRAM + GTT` ranks processes. Shared mappings may overlap; this is not reclaimable RAM. |
| **`SWAP` column** | `VmSwap` from `/proc/<pid>/status`. Swapped-out pages still occupy physical RAM inside zram, which is why a heavy process can look tiny in a resident-only view. |
| **Column-cursor sorting** | `←`/`→` walk the sortable columns and sort the focused one biggest-first; the cursor cycles, and from the unsorted view it enters at the combined sum. `Esc` clears. The active column is drawn as an inverted header cell with a `▼`. |
| **Detail pane** | `d` (or `Esc`) toggles a full-width pane under the table for the selected process: command line (wrapping to a second row), executable, cwd, state/uid/threads/ppid/uptime/fds, `RSS`/`PSS`/`HWM`/`SWAP`/`VmSize`, io counters, and the owning systemd unit or container scope with the command that manages it. GPU numbers are not repeated — the selected row already shows them. |
| **Graceful stop** | `x` opens a small confirmation dialog and sends **SIGTERM only**. Init (PID 1), halotop itself and other users' processes are refused up front; the dialog warns when the target belongs to a supervised unit whose restart policy may bring it back. halotop never calls `systemctl`/`docker`: those force-kill after their own timeout, which would break the "ask, never force" contract. |
| **Load dashboard** | At 120 columns or more on a single-GPU host, CPU and core history stay together, with memory and GPU alongside. Smaller windows stack them and prioritize the process table over core charts. The idle NPU uses a single line unless explicitly expanded. |
| **tmpfs line** | A dedicated `/tmp` + `/dev/shm` usage/limit line under the memory gauge: tmpfs pages are RAM that no process's RSS ever accounts for. |
| **Memory pressure** | Available RAM, shared memory, cache, dirty pages, swap-in/out rates and 10-second memory pressure (PSI10). |
| **CPU attribution** | `RSS` and `CPU%` stay together even at 80 columns. New profiles rank by combined allocations. Existing saved sort and filter choices still apply. |
| **Persistence** | Sort, all/GPU filter, skin, theme and block style persist in `state.json`. |
| **Presentation strategies** | Five skins share one data/input model: **Classic** (original stacked amdtop), **Signal** (warm alert dashboard), **Compact** (two-column dashboard), **Telemetry** (history charts) and **Cards** (resource cards beside processes). Skins only compose existing telemetry; selecting one suggests its palette. |
| **Themes** | 45 embedded themes; `t` cycles and `T` opens the picker. The Classic skin suggests `horizon` on fresh installs. Dim text carries a legibility contrast floor (intentionally below WCAG AA so already-readable themes keep their palette), so secondary lines (the tmpfs line included) stay legible on dark themes. |
| **Pickers** | `S`/`T` open overlay pickers for skins and themes: moving the highlight live-previews the entry on the main view, Enter commits and persists, Esc restores the previous skin/theme without writing state. |
| **Snapshot mode** | `--print` and `--print --detail` emit one-shot `key: value` snapshots for scripts and AI agents (see below). |

## Keys added by this fork

| Key | Action |
|---|---|
| `/` | Search process names, PIDs and readable commands. Enter applies; Esc clears; Ctrl+U clears the input. |
| `m` / `c` / `g` | Sort by resident RAM, CPU, or GTT allocation (not GPU activity) |
| `←` / `→` | Cycle sort keys; from PID order, start at the combined sum |
| `G` / `Enter` | Toggle grouping by process name; expand a group or collapse it from a child |
| `f` | Pin the current target or release it to return to live ranking. Moving the cursor also follows the selected target. |
| `e` | Toggle per-engine counters where space permits |
| `p` | Pause or resume sampling, keeping navigation available |
| `s` / `S` | `s` cycles the presentation skin; `S` opens the skin picker with live preview (arrows move, Enter commits, Esc restores). A skin brings its palette; `t`/`T` can override it |
| `t` / `T` | `t` cycles the embedded theme; `T` opens the theme picker with live preview (arrows move, Enter commits and persists, Esc restores the previous theme) |
| `?` | Toggle keyboard help |
| `Esc` | Dismiss the active dialog, search or details; clear filter, follow and sort one layer at a time, then quit |
| `d` | Show / hide the detail pane for the selected process |
| `x` | Stop the selected process (confirmation first, `SIGTERM` only) |
| `a` | Show all processes / GPU clients only |
| `j` `k`, `PgUp` `PgDn`, `Home` `End` | Scroll the process list |

Upstream keys (`q`/`Ctrl+C`, `Tab`, `Shift+Tab`, `Space`, `b`/`B`, and
the hidden `r` device refresh) are unchanged; `t` keeps cycling, `T` opens
the theme picker, and `Esc` became multi-stage.

## One-shot snapshot for scripts

`halotop --print` takes two samples about a second apart (so the rates are
real) and prints a compact line-oriented `key: value` overview — CPU, memory, tmpfs, swap, GPU, NPU and
the top processes by combined sum — then exits, which makes it easy for
scripts and AI agents to read host resource state. `--print --detail` extends
each of the top 20 processes with PSS, systemd unit and command line.
Without root, device attribution for processes you do not own reads `-`/`0`
(see [Permissions and `sudo`](#permissions-and-sudo)).

**Machine-readable output**: `--print --json` emits the same data as JSON
with a pinned `schema_version`, bytes as integers and `null` for unknowns;
the plain-text layout is not a contract. Exit codes: `0` success, `2` no AMD
GPU, `3` bad usage, `1` internal error. The full query contract (schema,
reading rules, root policy, examples) lives in
[docs/agent-query.md](docs/agent-query.md), and an installable agent skill
ships in `skills/halotop/`.

```text
halotop 0.2.6 | 12-30 03:09:29 UTC
cpu: AMD RYZEN AI MAX+ 395 w/ Radeon 8060S | load 5.11 2.63 2.14 | 6.6% idle 93.4% | 5.09 GHz 81°C 95W
mem: used 80.0G/124.9G 64% | avail 44.9G | shared 2.2G cache 60.3G dirty 187M
tmpfs: /tmp 6.0G/62.5G | /dev/shm 257M/62.5G | psi10 0.26%
swap: 8.0G/8.0G 100% | in 35K/s out 0K/s
gpu0: Radeon 8060S Graphics | 51% | 67°C 95W | VRAM 387M/512M free 124M | GTT 34.2G/124.0G
npu: Strix Halo | 0% | clients 0 | mem 0M
procs top 10 by total:
  4242 model-server sum=38.2G rss=38.1G cpu=60.0% gtt=- vram=- swap=106M
```

## Install this fork

Two supported methods: a prebuilt binary (x86_64 Linux, no build toolchain)
or building from source (any architecture). Do **not** run
`cargo install amdtop` — that installs the *upstream* release without any of
the features above.

### Prebuilt binary (x86_64 Linux)

No Rust toolchain or headers needed: the runtime only requires
`libdrm`/`libdrm_amdgpu`, which every amdgpu machine has. Release assets
are built on CI (ubuntu-24.04), so they need only a glibc from that era or
newer; the initial `v0.2.6-halotop.1` asset was built locally on Fedora 44
and has a higher floor.

```sh
sudo curl -fsSL -o /usr/local/bin/halotop \
  https://github.com/kamjin3086/halotop/releases/download/v0.3.1/halotop
sudo chmod 755 /usr/local/bin/halotop
```

Prebuilt assets never publish automatically: the Release workflow runs only
when a human dispatches it (Actions tab, or
`gh workflow run release.yml -f tag=v0.3.1`), and the tag must
already exist.

`halotop --check-update` prints the upgrade command for the latest release,
tailored to your install layout (download to a temp file, install by rename —
safe to run while halotop is running; `sudo` only when the binary is not yours
to write). It makes no network request and never replaces anything by itself.

### Build from source (any architecture, any glibc)

```sh
git clone https://github.com/kamjin3086/halotop.git
cd halotop
./install.sh
```

`install.sh` builds the fork, installs it into `~/.cargo/bin`, and links it
into `/usr/local/bin` so that **both** of these work out of the box:

```sh
halotop          # as your user
sudo halotop     # to attribute root/container GPU memory
```

The link is the point: `sudo` replaces `PATH` with the sudoers `secure_path`
(`/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:…`), which does not
contain `~/.cargo/bin`. Without a copy or link inside that path, `sudo halotop`
fails with `command not found` even though `halotop` itself works.

| Command | Result |
|---|---|
| `./install.sh` | `~/.cargo/bin/halotop` + symlink in `/usr/local/bin` (recommended) |
| `./install.sh --system` | installs only into `/usr/local/bin` |
| `./install.sh --no-symlink` | keeps `~/.cargo/bin` only; run as root with `sudo ~/.cargo/bin/halotop` |
| `sudo rm /usr/local/bin/halotop` | undoes the link |

Already installed and `sudo halotop` says `command not found`? You only missed
the link:

```sh
sudo ln -sf "$HOME/.cargo/bin/halotop" /usr/local/bin/halotop
```

Manual equivalents, if you prefer not to run a script:

```sh
# per-user plus the system-wide link
cargo install --path . --force
sudo ln -sf "$HOME/.cargo/bin/halotop" /usr/local/bin/halotop

# or system-wide
cargo build --release
sudo install -Dm755 target/release/halotop /usr/local/bin/halotop
```

Build prerequisites are the same as upstream: Rust 1.88 or newer and the
`libdrm` development headers (`libdrm-devel` on Fedora, `libdrm-dev` on
Debian/Ubuntu, `libdrm` on Arch), plus an AMD GPU/APU running the `amdgpu`
kernel driver.

The fork installs as `halotop`, so upstream `amdtop` (crates.io/AUR) stays
installed side by side; `sudo rm /usr/local/bin/halotop` drops the link.

### Updating

Yes — updating means overwriting the binary. The single binary *is* the
install; everything else (sort order, skin, theme, collapse flags) lives in
`~/.config/halotop` and must survive updates untouched.

- **Prebuilt**: download to a temp file, then replace atomically. Never stream
  `curl` straight onto the live binary — an interrupted download would leave a
  truncated executable.

  ```sh
  curl -fsSL -o /tmp/halotop.new \
    https://github.com/kamjin3086/halotop/releases/download/<tag>/halotop
  chmod 755 /tmp/halotop.new
  sudo install -m755 /tmp/halotop.new /usr/local/bin/halotop  # or mv into ~/.local/bin
  halotop --version
  ```

- **Source**: re-run `./install.sh` (or `cargo install --path . --force`).
  The `/usr/local/bin` symlink keeps `sudo halotop` working across updates.

- **State**: the fork copies upstream `amdtop` state once, and only while no
  halotop `state.json` exists yet (a saved halotop state always wins);
  the `state.json` schema is stable between halotop releases, so updates need
  no migration step.

### Installing with an AI agent

If an agent performs the install, this runbook keeps it smooth and clean.
Agents: follow the steps in order and ask only where marked.

1. Detect before writing: `uname -m` (x86_64 enables the prebuilt path), and
   `ls /sys/class/drm/ | grep -q card` for an AMD GPU — without `amdgpu` the
   binary installs but cannot run.
2. On x86_64 prefer the newest prebuilt release (resolve the tag via
   `gh release view --repo kamjin3086/halotop` or the GitHub API) and download
   its `halotop` asset.
3. Prefer a user-level target: `~/.local/bin/halotop` when it is on `PATH`.
   Use `/usr/local/bin` with `sudo` only when the user already uses sudo or
   asks for a system-wide install — ask once.
4. Verify, do not assume: `halotop --version` must print the new version.
   Optional smoke test: `halotop --print` (samples for ~1 s and exits; on
   non-AMD hardware it errors — that is a hardware limit, not a failed
   install).
5. Never touch `~/.config/halotop`, never run `cargo install amdtop`, and
   never `sudo` beyond placing the binary.
6. Updating later is the same runbook with a newer tag: overwrite the binary,
   keep the config directory.

## Reading the dashboard

- Check the combined sum to rank allocations. Move right to **RSS** for resident
  RAM, then **CPU%** for CPU usage (100% is one logical core). Press `d` for
  the selected process's command and proportional memory (PSS) where readable.
- Host CPU shows busy and idle percentages across all cores. The first sample
  establishes a baseline; `sampling` or a process `-` is not a measured zero.
  Load averages cover 1, 5 and 15 minutes. A temporary read error retries on
  the next tick without restarting.
- **avail** is Linux `MemAvailable`. `shared`, `cache` and `dirty` are the kernel's
  `Shmem`, `Cached` and `Dirty` fields. `/tmp` and `/dev/shm` appear only when backed
  by tmpfs, as file-system usage / limit, not directory sizes or guaranteed
  resident RAM. These counters overlap and tmpfs pages can be swapped out.
  Do not add them to RAM usage.
- **PSI10** is the percentage of the last ten seconds (Linux PSI `some avg10`)
  with at least one task stalled on memory. **swap in/out** measures paging
  traffic, so full swap alone does not mean the machine is actively paging.
- **VRAM free** subtracts kernel-reported usage from the physical heap size.
  It is not a guarantee that a single buffer of that size can be allocated.
  **GTT** shows usage / driver limit, not free system RAM. On an APU, check
  **avail** as well before starting another workload.

## Skins

Five presentation skins share the same data. `s`/`S` switches the layout
skin and `t`/`T` applies any embedded theme on top (capital `S`/`T` open
overlay pickers that live-preview each entry), and the two combine freely:
every design-backed skin also defaults to the palette sampled from its
reference design. In this fork the Classic skin's suggested palette is
`horizon`; upstream's default there is `tokyo-night`. The committed captures are rendered with
`JetBrainsMono Nerd Font Mono`; the portable Pillow renderer draws braille
gauges as sparse terminal-style dots so they stay legible.

### Classic — stacked dashboard (default)

![classic skin with the horizon theme](docs/screenshots/classic.png)

### Compact — two-card band

![compact skin with the cyan-phosphor theme](docs/screenshots/compact.png)

### Signal — anomaly callout banner

![signal skin with the violet-alert theme](docs/screenshots/signal.png)

### Telemetry — boxed tabs and history charts

![telemetry skin with the amber-crt theme](docs/screenshots/telemetry.png)

### Cards — rounded cards and memory bars

![cards skin with the soft-dusk theme](docs/screenshots/cards.png)

## Permissions and `sudo`

Most of the dashboard works as an ordinary user: CPU, memory, GPU and NPU
totals, sensors, and the per-process PID, name, RSS, CPU%, swap and
command line all come from world-readable `/proc` entries.

Two per-process sources are owner-or-root only:

- `/proc/<pid>/smaps_rollup` provides the `Pss` figure. For processes you
  do not own it is unreadable, so `--detail` omits `pss=` on those rows.
- `/proc/<pid>/fdinfo` provides per-process device attribution: the NPU
  client list and each process's VRAM/GTT. Without root, processes owned
  by other users (typically root services such as inference daemons) never
  appear as GPU/NPU clients and their VRAM/GTT read as `-`; on a
  single-user machine this can make the NPU client count read `0` even
  while a root service holds the device.

For the complete picture, start halotop with `sudo`: `sudo halotop`. That
is the recommended daily invocation whenever processes you do not own
matter. Note that state (theme, skin, collapse flags) is stored per user,
so a `sudo` session reads root's `~/.config/halotop` and does not share the
settings of your normal session.

## Notes and limitations

- The fork tracks upstream `v0.2.6`; `libamdgpu_top` is pinned to `=0.11.5`
  exactly as upstream does, so the fork inherits upstream's telemetry support
  for new kernels and firmware.
- Grouping combines matching names, not necessarily related programs. Groups
  contain only rows matching the current filters. Expand a group and select a
  real PID before opening details or requesting a stop. Following checks both
  PID and process start time on each refresh.
- The RSS change column compares the current sample to roughly one minute ago.
  A dash means there is no suitable baseline, not zero growth. A rising RSS
  alone does not establish a leak.
- Command matching reads a bounded command-line prefix only while search is
  active. Commands are not written to preferences. Pause freezes counters,
  but opening search or details can still read live process metadata.
  The query and command lines are not written to preferences.
- The allocation sum adds shared pages once per process, so summing the column over-counts
  memory that several processes map. Use it to rank processes, not to compute
  the system total; use the host RAM and swap counters instead.
- Device-wide GPU activity and per-process DRM engine time are independent.
  KFD/ROCm queues may not expose their compute time through fdinfo. A dash
  means the engine reading is not available. Holding GTT is not evidence
  of active compute. Disk rates are host totals over physical whole disks.
- GPU memory of processes you cannot read is not attributable: root processes
  (including anything running inside a root-owned container) do not expose
  `/proc/<pid>/fdinfo` to a normal user, so their GTT/VRAM shows as `-`. When
  the kernel's device counter exceeds the sum of readable processes by more
  than 512 MiB, the GPU box title reports the remainder, e.g.
  `GPU  74.5G unattributed`. Driver allocations and inaccessible clients can
  both contribute to this difference.
- Everything here was validated on a Strix Halo APU (Ryzen AI MAX+ 395, 32
  cores, XDNA NPU) under Fedora; discrete-GPU setups take the same code paths
  but have not been tested.

---

# amdtop

**amdtop is an independent terminal system monitor for AMD systems.** It is
inspired by the modern TUI visual style of
[nvitop](https://github.com/XuehaiPan/nvitop) and
[btop](https://github.com/aristocratos/btop), and leverages the published
[`libamdgpu_top`](https://crates.io/crates/libamdgpu_top) crate for AMD GPU
telemetry. It monitors CPUs, AMD GPUs (discrete and APUs), and Strix Halo XDNA
NPUs.

![amdtop screenshot](docs/screenshot.png)

## Why

`nvitop` is great but NVIDIA-only. On AMD — especially a Strix Halo box with an
APU **and** an XDNA NPU, or a workstation with multiple AMD cards there was no 
single TUI with that look-and-feel. amdtop fills that gap by combining its own
CPU/system monitoring with `libamdgpu_top` telemetry in a modern, themeable
layout.

## Features

- **Collapsible CPU / GPU / NPU / Processes sections** (state persists across runs)
- **CPU section, btop-style**: per-core grid with braille history mini-graphs,
  package temp/power, load average, plus system RAM/SWP
- **Multi-GPU**: one band or compact summary per device, labeled by index
- **APU-aware memory**: separate VRAM and GTT counters with GTT history on APUs
  and VRAM history on discrete cards
- **Adaptive memory-bandwidth telemetry**: shows memory-controller utilization
  where available alongside SoC DRAM read/write throughput on supported APUs
- **XDNA NPU**: presence detection on `/sys/class/accel`; utilization + per-context table when the `amdxdna` driver exposes DRM fdinfo telemetry
- **Process table**: per-process resident system memory (`RSS`), VRAM/GTT,
  and engine usage
- **41 native bundled themes**: available without btop or external data files;
  cycle live with `t`/`T`. Defaults to `tokyo-night`.
- nvitop-style fixed-track gauges with aligned numeric columns; braille area
  graphs with theme-gradient fills

## Install

Requires **Rust 1.88 or newer** and **`libdrm` development headers**, plus an
AMD GPU/APU running the `amdgpu` kernel driver.

Install from crates.io:

```sh
cargo install amdtop
```

On Arch Linux and derivatives, install the
[`amdtop`](https://aur.archlinux.org/packages/amdtop) AUR package
([pkg](https://github.com/lhl/amdtop-aur)):

```sh
yay -S amdtop
```

Or install the latest development version from Git:

```sh
cargo install --git https://github.com/lhl/amdtop
```

This installs the `amdtop` binary. The published `libamdgpu_top` crate is
pulled from crates.io and compiled automatically. The only runtime dependency
is `libdrm_amdgpu.so.1`, which is present on systems with AMD drivers.

Distro packages for the `libdrm` build headers:

| Distro | Package |
|---|---|
| Arch | `libdrm` |
| Debian/Ubuntu | `libdrm-dev` |
| Fedora | `libdrm-devel` |

### NPU telemetry requirements

`amdtop` detects AMD XDNA/Ryzen AI NPUs through the Linux accel class
(`/sys/class/accel` and `/dev/accel/accel*`). Device detection is enough to show
identity and firmware information, but not live utilization.

Utilization and per-context monitoring require a cumulative `drm-engine-*`
busy-time counter from the loaded `amdxdna` kernel module. A `drm-driver` line
or an installed DKMS package alone is not sufficient. XDNA driver trees also
currently emit more than one engine-key name, and released telemetry parsers do
not recognize all of them.

> **Temporary Arch/AUR caveat (checked 2026-07-22):** the examined
> `amdxdna-dkms` package's kernel allowlist permits only Linux 6.17, 6.18, and
> 6.19. On other kernel versions, installing the package may leave its source in
> `/usr/src` without building or loading a DKMS module. Check `dkms status` and
> the loaded module rather than treating package installation as success.

See the [XDNA NPU telemetry and workload guide](docs/NPU.md) for direct fdinfo
checks, the current driver/parser compatibility matrix, matched XRT/driver build
instructions, Arch package caveats, memlock setup, validation workloads, and
troubleshooting.

## Usage

```sh
amdtop
```

### GPU numbering

amdtop lists all physical GPUs in PCI BDF order and shows each BDF beside its
index. This normally matches the physical ordering from `rocm-smi` and
`rocminfo`. `HIP_VISIBLE_DEVICES` and `ROCR_VISIBLE_DEVICES` can hide or remap
GPU ordinals inside a particular compute process; they do not change amdtop's
system-wide numbering. Use the displayed PCI BDF as the authoritative mapping.

### Keybindings

| Key | Action |
|---|---|
| `q` / `Esc` / `Ctrl+C` | quit |
| `Tab` / `Shift+Tab` | move between sections |
| `Space` / `Enter` | collapse / expand the focused section |
| `t` / `T` | next / previous theme |
| `b` / `B` | next / previous gauge block style |

Section collapse state, the selected theme, and the gauge block style all
persist across runs.

## Configuration

amdtop stores its UI state in:

```text
$XDG_CONFIG_HOME/amdtop/state.json
```

If `XDG_CONFIG_HOME` is unset, it uses `~/.config/amdtop/state.json`.

### GPU power management

A GPU that is already runtime-suspended when amdtop starts remains listed as
`sleeping`; amdtop does not wake it merely to collect telemetry. When another
workload wakes the GPU, amdtop initializes its telemetry in place without
changing the GPU's index.

For GPUs that are awake when monitoring begins, amdtop keeps discrete-GPU
device handles open. This avoids stale utilization and sensor readings after a
low-power transition or system resume. To allow runtime D3Hot power management
while amdtop is running, set `AGT_NO_DROP=0`; doing so may make telemetry
unavailable until amdtop is restarted.

### Gauge block styles

Cycle the bar fill glyph with `b`/`B`:
`3/4` (▊, default), `smooth` (precise fractional █), `dotmatrix` (⣿ LED cell),
`lines` (━/─), `squares` (■/□), `rects` (▮/▯), `pills` (▰/▱).

## Themes

amdtop embeds 41 themes in its binary, so theme selection does not depend on
btop being installed. Native custom themes use amdtop's versioned TOML format
and can independently style CPU, GPU, memory, NPU, processes, borders, clocks,
power, fans, bandwidth, and positioned gradient stops.

User themes are loaded from `$XDG_CONFIG_HOME/amdtop/themes/` and
`~/.config/amdtop/themes/`; system themes may be installed under
`/usr/local/share/amdtop/themes/` or `/usr/share/amdtop/themes/`. A native file
with the same name as a bundled theme overrides it. See
[the native theme format](docs/THEMES.md) for the complete schema and examples.

## Credits

- AMD GPU telemetry: [`libamdgpu_top`](https://crates.io/crates/libamdgpu_top) by Umio-Yasuno
- Inspiration: [nvitop](https://github.com/XuehaiPan/nvitop), [btop](https://github.com/aristocratos/btop)
- Themes from btop and original theme authors; see [THIRD_PARTY.md](THIRD_PARTY.md)

## License

Apache-2.0
