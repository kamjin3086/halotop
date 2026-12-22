# Load dashboard

Mode: Operate. Keep the existing theme, key bindings and sort state. The first scan should answer: which PID is using memory and CPU, and how much CPU and graphics memory is left? Then distinguish capacity from memory pressure. Use the existing terminal renderer and live kernel counters.

## Direction contract

See the [terminal surface brief](../../../.impeccable/surfaces/src-ui-rs.md) for the approved layout. Use one process table below the dashboard at every width rather than splitting attribution across tabs. Prefer available RAM over a free-page count and distinguish swap traffic from capacity.

## Accuracy

Treat missing samples, warm-up and zero as distinct. Do not sum tmpfs into RAM or imply that an APU's GTT limit is free physical memory. Validate short terminals, real hardware, unavailable data and repeated samples.
