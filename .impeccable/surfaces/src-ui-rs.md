---
version: 1
slug: "src-ui-rs"
primary_target: "src/ui.rs"
related_targets: ["src/ui/cpu.rs","src/ui/gpu.rs","src/ui/processes.rs"]
---

# Load dashboard

Mode: Operate. Keep the existing theme, key bindings and sort state. The first scan should answer: which PID is using memory and CPU, and how much CPU and graphics memory is left? Then distinguish capacity from memory pressure. Use the existing terminal renderer and live kernel counters.

## Direction contract

THESIS: Compare processes and headroom at a glance instead of giving idle devices as much space as active ones.

OWN-WORLD: Keep theme gradients, box-drawing focus borders, right-aligned numbers and small braille histories. Compact the data into aligned rows, not isolated cards.

STORY: Read CPU idle and graphics headroom together. Check available RAM, swap traffic, pressure and tmpfs usage. Follow the high allocation to a PID and inspect it.

FIRST VIEWPORT: Pair CPU and GPU on wide terminals, stack when narrow. Reserve rows for process data before core charts. Summarize idle NPU contexts unless expanded. Keep attribution hints and selected sort keys visible.

FORM: seed: none (pinned) — “我认可B方案，请实施”. Preserve keyboard focus, folding and theme controls. Use a compact process name column next to numerical data.

FINISH: "unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance"

## Accuracy

Treat missing samples, warm-up and zero as distinct. Do not sum tmpfs into RAM or imply that an APU's GTT limit is free physical memory. Validate short terminals, real hardware, unavailable data and repeated samples.
