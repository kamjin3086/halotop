# 设计稿配色还原计划（tmp/ 四图 ↔ 四个 skin）

## 背景与现状

- 主题系统：`src/theme.rs` + `themes/*.toml`（41 个内建主题，`schema = 1`，语义角色
  `[palette] [ui] [stats] [borders] [gradients.*]`；`[palette]` 必须是字面量，角色可用 `$ref`）。
- 五个 skin（`src/ui/skin.rs`）各自带 `default_theme()` 建议配色，当前为
  classic→tokyo-night、signal→gruvbox_material_dark、compact→tokyo-storm、
  telemetry→everforest-dark-hard、cards→nord。
- **skin 渲染完全主题驱动**：skin 代码不硬编码颜色（`Color::` 只出现在测试与
  `theme.rs` 内部）；例如 signal 的告警横幅色 = `theme.temp().sample(0.5)`，
  边框色 = `theme.box_color(SectionBox)`，选中行 = `selected_bg/selected_fg`。
- 结论：**还原配色 = 新增 4 个主题 TOML + 改 `default_theme()` 绑定**，
  不动 skin 结构、共享遥测与交互。旧配色作为 skin 默认值全部摒弃。

## 映射结论（代码特征定位，已核对源码）

| 设计稿（tmp/）   | skin      | 定位特征                                                       |
| ---------------- | --------- | -------------------------------------------------------------- |
| `60f5be4c….webp` | signal    | ` ANOMALY CALLOUT BANNER ` 圆角横幅、分组进程树、左侧资源栏   |
| `c8b43c70….webp` | compact   | 顶部双卡带：左 CPU+NPU 脚注、右 MEM 上 GPU 下、下方宽表       |
| `d35c38d5….webp` | telemetry | 盒式焦点页签 `[ Overview ]…`、三块历史图表（Load/GTT/Power）  |
| `d66cd7da….webp` | cards     | 圆角卡片、自定义 MEMORY BAR 进程表、语义色 bullet 标题        |
| （无设计稿）     | classic   | 纵向堆叠全宽旧版布局；本次无设计输入 → 见决策点 Q1             |

## 决策点（待确认）

- **Q1 classic**：无设计稿。默认保持现状（tokyo-night）；或补第五张设计稿。
- **Q2 旧主题文件**：41 个第三方主题仍保留在 `t/T` 循环中供用户选择（仅不再是 skin
  默认）？还是从 bundle 移除？默认建议保留。
- **Q3 命名**：新主题命名建议见 Phase 2 表，可改。

## Phase 1 — 调色板校准（Pillow + numpy，已验证可用）

1. 写采样脚本（一次性；如入库则命名 `scripts/sample_palette.py` 并按仓库惯例补测试）：
   - 全局主导色直方图（量化 8）→ 背景、前景、面板色。
   - 语义区域众数色（按设计稿坐标裁矩形）：顶栏品牌色、边框线、段标题、选中行
     背景/前景、keybar 键色、各 bar 分段色（左/中/右段 → gradient stops）、
     图表点色、告警/警告色。
2. 产出每张图的「角色 → hex」校准表，作为注释写在对应主题 TOML 头部。
3. 已观察的初始校准值（实现时以区域采样定稿）：
   - **signal（indigo-violet）**：bg `#1e212b`、fg `#c8cdd6`、标题金 `~#d9b96f`、
     边框灰 `~#7d8590`、选中紫 `#b48ff0`、键青 `#7dd3f0`、绿 `#50e080`、
     GPU bar 段 绿→黄绿 `#e0f090`→粉 `#f070c0`、横幅橙（=temp 中点）`~#e09550`、
     品牌品红 `~#e060c0`、RAM bar 紫 `#b090f0→#c0a0f0`。
   - **compact（cyan-phosphor）**：bg `#060a10`、fg `#e8eef2`、边框/标题青 `~#00b8d4`、
     警告琥珀 `#f0a000`、核块绿 `~#4aa56f`、选中行深青 `~#0d2f3a`、
     VRAM bar 琥珀、GTT bar 青。
   - **telemetry（amber-crt）**：bg `#0a0a0a`、主琥珀 `#f09000`、暗琥珀 `~#b08050`、
     活跃绿 `~#3ddc7a`、SWAP 红 `~#e05252`、选中底琥珀+黑字、图表点 琥珀/绿。
   - **cards（soft-dusk）**：outer bg `#171a26`、面板 `#1d2130`、边框板岩 `#384050`、
     fg `#dfe3ee`、标签青 `~#7fc8d8`、lavender bar `~#aab0f0`、teal 段 `~#7fd0cf`、
     GPU bar 鲑 `~#f0b090`、活跃绿 `~#7ec98f`、选中行 `~#262b3d`、muted `~#5b6274`。

## Phase 2 — 主题实现（RED/GREEN TDD）

新增 4 个 TOML 并注册进 `src/theme/builtin.rs` 的 `BUILTIN_THEMES`：

| 文件（建议名）             | 绑定 skin | 要点                                                               |
| -------------------------- | --------- | ------------------------------------------------------------------ |
| `themes/violet-alert.toml`  | signal    | temp 中点=横幅橙；memory=紫；gpu stops 绿→黄→粉；selected=紫底    |
| `themes/cyan-phosphor.toml` | compact   | borders.*=青；temp 中点=琥珀；memory=青；gpu=琥珀；selected=深青  |
| `themes/amber-crt.toml`     | telemetry | 单色琥珀（含 borders/selected）；gradients 琥珀系+活跃绿+红       |
| `themes/soft-dusk.toml`     | cards     | borders=板岩；title=青；memory=lavender→teal；gpu=鲑；selected 略亮 |

角色映射原则（逐图核对 skin 源码后填表）：

- `ui.background/foreground/title/highlight/selected_*/inactive/graph_text/misc`
  ← 背景、正文、段标题、焦点/品牌、选中行、暗值、图表文本、keybar。
- `stats.clock/power/fan/bandwidth` ← 顶栏时间、W 值等。
- `borders.cpu/gpu/memory/npu/processes` ← 四个设计稿边框均为单色，逐节同色。
- `gradients.temperature` 中点必须等于设计稿横幅/警告色（signal 横幅、
  compact 温度药丸、telemetry 主色都采样自它）。
- `gradients.cpu/gpu/memory/npu/process` 的 stops 取设计稿各 bar 分段众数色。

**RED**：`src/theme.rs` 测试模块新增每主题断言（解析后关键角色 == 校准 hex、
gradient stops 匹配、schema=1）；先跑红。
**GREEN**：落 TOML + 注册；跑绿。
**REFACTOR**：TOML 内用 `$ref` 指向 `[palette]` 字面量，减少重复。

## Phase 3 — 绑定与目视验证

1. `SkinKind::default_theme()` 改指新主题 id；更新 `skin.rs` 测试加精确映射断言。
2. `scripts/generate_screenshot.py` 扩展 `--skin`：`write_capture_state` 写入
   `skin` 字段（`config.rs` 已有 `skin: String`）；同步更新
   `scripts/test_generate_screenshot.py`。
3. 按设计稿布局尺寸（约 188x46）渲染四张 skin+新主题对比图，与 tmp/ 设计稿逐张
   比对（配色、边框、选中行、bar 分段、keybar）。

## Phase 4 — 全量验证与提交

```bash
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
```

提交拆分（各自完整、信息祈使句）：

1. `Add --skin capture option to screenshot script`（含脚本测试）。
2. `Add four design-derived built-in themes`（TOML + builtin 注册 + 主题测试）。
3. `Bind skins to their design palettes by default`（default_theme + 测试）。

## Status

Implemented 2026-12-29. Decisions confirmed: Classic keeps `tokyo-night`; the 41
legacy themes stay selectable but are no longer skin defaults; palette-derived
names approved. Calibrated palettes landed as `violet-alert` (signal),
`cyan-phosphor` (compact), `amber-crt` (telemetry), `soft-dusk` (cards), wired
through `SkinKind::default_theme`. The shared footer no longer paints
`selected_background`: keys use the `misc` role bold and labels `inactive`,
matching all four comps. Calibration used Pillow+numpy region sampling; the
compact memory gradient ramps cyan→amber above 72% fill to mirror the comp's
VRAM/SWP bars. Validated: 235 unit + 3 CLI tests, fmt/clippy clean, and
188x46 pty captures of all four skins compared against the comps. Notes:
SWP bars dim to `inactive` under `swap_quiet` (pre-existing behavior); the
cards GPU bar follows `gradients.gpu`, so its salmon fill depends on the
gradient cap, not the memory ramp.

Parity pass (second round): a data-item audit across the four skins found
missing facts (PSI10/swap rates, /dev/shm, dirty, VRAM free, telemetry CPU
sensor tail, NPU stats while collapsed, cards table numeric columns). All
four skins now surface the union set: telemetry CPU card gained the
GHz/°C/W tail and the MEM & GPU card the shared/tmpfs/PSI/swap-rate line;
signal MEM card gained PSI10 + swap rates and the collapsed NPU card title
carries pct/clients/memory; cards gained dirty + /dev/shm + VRAM free and the
process table now carries SUM (renamed from MEM), ΔRSS60, GTT, VRAM, SWAP
with the bar clamped so names stay readable. 240 tests green; captures
re-verified at 188x46. A follow-up gave the classic (default) CPU box the
same tmpfs row (`tmpfs /tmp … · /dev/shm …`), bringing 241 tests green.

## 约束与风险

- 不改共享遥测/交互逻辑（既有 plans 约束）；只动主题数据与默认绑定。
- `tmp/` 为未跟踪目录，采样后原样保留，不入库。
- 设计稿为 1344x756（≈188 列终端）；signal 需 `width >= WIDE_MIN` 才出双栏布局，
  截图验证用宽尺寸。
- 旧主题若保留（Q2），`t/T` 循环与 fallback（tokyo-night）不变。
The process table now absorbs spare width with the NAME column so every
skin reaches the right border of its box (no trailing dead zone); the
old "modest padding" contract and its tests were replaced by fill tests.
