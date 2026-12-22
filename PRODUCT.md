# Product

<!-- impeccable:product-schema 1 -->

## Platform

Linux terminal (Rust, Ratatui and Crossterm).

## Users

People monitoring AMD systems under load. The primary daily task is finding which programs use memory and CPU, then checking how much CPU and video memory remains available.

## Product Purpose

Make host and accelerator load understandable in the same live view as the processes that account for it. Show memory-backed temporary storage explicitly rather than asking users to infer it from RAM totals.

## Positioning

amdtop combines Linux process counters and AMD GPU allocations by PID, including on APUs where graphics and CPU workloads share physical memory. It also reports NPU activity when available.

## Operating Context

Keyboard-driven monitoring in resizable terminals, from a compact shell to a wide desktop. High load, multiple devices and idle hardware are normal operating conditions.

## Capabilities and Constraints

Keep light and dark themes, section navigation, process sorting, filtering, detail inspection and guarded process actions. Respect unavailable telemetry and distinguish it from measured zero. Process accounting and memory-backed file systems can overlap; their figures are not additive measures of physical RAM.
