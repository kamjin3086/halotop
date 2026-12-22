# Five interface strategies

The App model, collection and interaction logic remain shared. Presentation is selected at runtime through SkinKind and Skin strategy objects. Five strategies: Classic (earlier upstream look), Signal (warm alert dashboard), Compact (current two-column layout), Telemetry (green history charts), Cards (split resource cards and processes).

Data scope is the intersection of existing shared telemetry. Do not add skin-specific collectors or fake inactive tabs. Each skin composes shared CPU/GPU/NPU/memory widgets and the shared process table so sorting, search, grouping, follow, details and guarded stop keep identical behavior. Narrow terminals fall back to readable vertical layouts. Skin selection persists separately from theme; selecting a skin suggests its palette and t/T remain independent.

Validation: unit strategy/persistence tests, TestBackend rendering at 80x24/120x32/206x56, release captures, fmt/clippy/tests. Default remains Classic for old configurations. No installation or push.

## Status

Implemented Classic, Signal, Compact, Telemetry and Cards behind SkinKind/Skin strategies. Existing telemetry is shared; no new collectors or fake tabs. Skin switching and theme suggestions persist separately. Validated 209 unit + 3 CLI tests, fmt/clippy, and release captures for all five skins at 80x24, 120x32 and 206x56; cycle and persistence checked through an isolated config. Multi-GPU remains covered by shared widget/layout tests, not hardware.

## Refinement pass

Compared each strategy with the original design references: Signal now uses narrow card column with alert banner over processes; Compact uses two combined CPU/MEM-GPU cards with airy core grid; Telemetry restores overview cards, boxed focus tabs and axes-filled history charts; Cards has custom memory-bar process table and custom resource cards; Classic restores explicit NPU expansion, 4-column core grid and two-column legacy GPU card. Shared telemetry and interaction code unchanged.
