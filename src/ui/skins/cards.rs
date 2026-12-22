//! Cards skin: a split desktop layout. Wide terminals stack fixed-height
//! resource cards on the left (~44%) and keep the shared process table at
//! full height on the right (~56%); narrow or short terminals fall back to
//! compact stacked cards with a protected process-row floor. Placement only:
//! data, interaction and styling all come from the shared modules.

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::{App, Section};
use crate::ui::{chrome, cpu, gpu, npu, processes};

/// Both dimensions must clear these for the two-column split.
const WIDE_MIN_WIDTH: u16 = 150;
const WIDE_MIN_HEIGHT: u16 = 40;
/// The resource column takes ~44% of the width; the table keeps the rest.
const LEFT_PERCENT: u32 = 44;
/// Row budgets, matching the shared dashboard boxes.
const CPU_ROWS: u16 = 5;
const CPU_FOLDED_ROWS: u16 = 3;
const MEM_ROWS: u16 = 7;
const MEM_MIN_ROWS: u16 = 3;
const GPU_ROWS: u16 = 9;
const GPU_TIGHT_ROWS: u16 = 3;
const GPU_FOLDED_ROWS: u16 = 3;
const NPU_ROWS: u16 = 3;
const NPU_SUMMARY_ROWS: u16 = 1;
/// The narrow stack degrades cards before the table drops below this.
const TABLE_MIN_NARROW: u16 = 8;

/// Placement of every card for one frame. A zero height means "skipped":
/// cramped terminal, folded or absent section.
struct CardsPanels {
    header: Rect,
    cpu: Rect,
    cores: Rect,
    mem: Rect,
    gpu: Rect,
    npu: Rect,
    processes: Rect,
    footer: Rect,
}

/// Pure layout: no drawing, no app state. Heights are fixed budgets; optional
/// detail trims in a fixed order so rectangles never overlap or leave the
/// frame. The wide table column is full height and never competes with the
/// left stack, so the grid is dropped before anything else optional.
fn cards_panels(
    area: Rect,
    cores: usize,
    devices: usize,
    has_npu: bool,
    cpu_folded: bool,
    gpu_folded: bool,
    npu_folded: bool,
) -> CardsPanels {
    let wide = area.width >= WIDE_MIN_WIDTH && area.height >= WIDE_MIN_HEIGHT;
    let header = Rect::new(area.x, area.y, area.width, area.height.min(1));
    let footer = Rect::new(
        area.x,
        area.y + area.height.saturating_sub(1),
        area.width,
        area.height.min(1),
    );
    let mut rest = Rect::new(
        area.x,
        area.y + header.height,
        area.width,
        area.height.saturating_sub(header.height + footer.height),
    );
    // Width of the resource column in the wide split; the table keeps the rest.
    let left =
        ((area.width as u32 * LEFT_PERCENT / 100) as u16).clamp(1, area.width.saturating_sub(1));
    let mut cpu = if cpu_folded {
        CPU_FOLDED_ROWS
    } else {
        CPU_ROWS
    };
    let mut grid;
    let mut mem = MEM_ROWS;
    let mut gpu;
    let mut npu;
    if wide {
        // The left stack occupies only the resource column; the table column
        // is sized from `left` below. The stack is top-aligned, so spare
        // rows stay empty under the last card.
        rest.width = left;
        grid = if cores > 0 && !cpu_folded {
            cpu::grid_dimensions(cores, left.saturating_sub(2))
                .1
                .min(u16::MAX as usize) as u16
        } else {
            0
        };
        gpu = if devices == 0 || gpu_folded {
            GPU_FOLDED_ROWS
        } else {
            GPU_ROWS
        };
        npu = if !has_npu {
            0
        } else if npu_folded {
            NPU_SUMMARY_ROWS
        } else {
            NPU_ROWS
        };
        // Only the left stack trims: NPU detail, then the grid, then GPU
        // slack, then MEM counters, then the CPU chart.
        while cpu as u32 + grid as u32 + mem as u32 + gpu as u32 + npu as u32 > rest.height as u32 {
            if npu > NPU_SUMMARY_ROWS {
                npu = NPU_SUMMARY_ROWS;
            } else if grid > 0 {
                grid = 0;
            } else if gpu > GPU_TIGHT_ROWS {
                gpu = GPU_TIGHT_ROWS;
            } else if gpu > GPU_FOLDED_ROWS {
                gpu = GPU_FOLDED_ROWS;
            } else if mem > MEM_MIN_ROWS {
                mem = MEM_MIN_ROWS;
            } else if cpu > CPU_FOLDED_ROWS {
                cpu = CPU_FOLDED_ROWS;
            } else {
                break;
            }
        }
    } else {
        // Narrow stack: no core grid; the summary NPU line is the only form.
        grid = 0;
        gpu = if devices == 0 || gpu_folded {
            GPU_FOLDED_ROWS
        } else {
            GPU_TIGHT_ROWS
        };
        npu = if has_npu { NPU_SUMMARY_ROWS } else { 0 };
        let cap = rest.height.saturating_sub(TABLE_MIN_NARROW);
        while cpu as u32 + mem as u32 + gpu as u32 + npu as u32 > cap as u32 {
            if gpu > GPU_FOLDED_ROWS {
                gpu = GPU_FOLDED_ROWS;
            } else if mem > MEM_MIN_ROWS {
                mem = MEM_MIN_ROWS;
            } else if cpu > CPU_FOLDED_ROWS {
                cpu = CPU_FOLDED_ROWS;
            } else if npu > 0 {
                npu = 0;
            } else {
                break;
            }
        }
    }
    let body_height = rest.height;
    let cpu = take(&mut rest, cpu);
    let grid = take(&mut rest, grid);
    // The borderless grid aligns inside the CPU box borders.
    let cores = Rect::new(
        grid.x + 1,
        grid.y,
        grid.width.saturating_sub(2),
        grid.height,
    );
    let mem = take(&mut rest, mem);
    let gpu = take(&mut rest, gpu);
    let npu = take(&mut rest, npu);
    let processes = if wide {
        Rect::new(
            area.x + left,
            area.y + header.height,
            area.width.saturating_sub(left),
            body_height,
        )
    } else {
        rest
    };
    CardsPanels {
        header,
        cpu,
        cores,
        mem,
        gpu,
        npu,
        processes,
        footer,
    }
}

/// Carve `height` rows off the top of `rest`, clamped to what is left.
fn take(rest: &mut Rect, height: u16) -> Rect {
    let height = height.min(rest.height);
    let rows = Rect { height, ..*rest };
    rest.y += height;
    rest.height -= height;
    rows
}

pub(in crate::ui) fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let panels = cards_panels(
        area,
        app.cpu.cores.len(),
        app.gpus.len(),
        app.has_npu,
        app.is_collapsed(Section::Cpu),
        app.is_collapsed(Section::Gpu),
        app.is_collapsed(Section::Npu),
    );
    chrome::draw_header(f, panels.header, app);
    if panels.cpu.height > 0 {
        cpu::draw(f, panels.cpu, app);
    }
    if panels.cores.height > 0 {
        cpu::draw_core_grid(f, panels.cores, app, panels.cores.width);
    }
    if panels.mem.height > 0 {
        cpu::draw_memory(f, panels.mem, app);
    }
    if panels.gpu.height > 0 {
        gpu::draw(f, panels.gpu, app);
    }
    if panels.npu.height > 0 && app.has_npu {
        npu::draw(f, panels.npu, app);
    }
    if panels.processes.height > 0 {
        processes::draw(f, panels.processes, app);
    }
    chrome::draw_footer(f, panels.footer, app);
}

#[cfg(test)]
mod tests {
    use super::{CardsPanels, cards_panels, cpu};
    use crate::app::App;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;

    fn panels(w: u16, h: u16, cores: usize, devices: usize, has_npu: bool) -> CardsPanels {
        let area = Rect::new(0, 0, w, h);
        cards_panels(area, cores, devices, has_npu, false, false, false)
    }

    fn within(p: &CardsPanels, w: u16, h: u16) {
        for rect in [
            p.header,
            p.cpu,
            p.cores,
            p.mem,
            p.gpu,
            p.npu,
            p.processes,
            p.footer,
        ] {
            assert!(
                rect.x + rect.width <= w && rect.y + rect.height <= h,
                "{rect:?} exceeds {w}x{h}"
            );
        }
    }

    #[test]
    fn wide_split_keeps_full_height_processes_right_of_stacked_cards() {
        for (w, h) in [(206, 56), (150, 40), (300, 60)] {
            let p = panels(w, h, 32, 1, true);
            assert!(w >= 150 && h >= 40, "{w}x{h}");
            within(&p, w, h);
            // Table column: right of the ~44% split, full body height.
            let pct = p.processes.x as u32 * 100 / w as u32;
            assert!((40..=50).contains(&pct), "{w}x{h}: {pct}%");
            assert!(p.processes.height >= 10, "{w}x{h}");
            assert_eq!(p.processes.y, 1, "{w}x{h}");
            assert_eq!(p.processes.bottom(), h - 1, "{w}x{h}");
            // Left stack: fixed budgets, ordered, no overlap.
            let left = (w as u32 * 44 / 100) as u16;
            assert_eq!(p.cpu.y, 1, "{w}x{h}");
            assert_eq!(p.cpu.height, 5, "{w}x{h}");
            assert_eq!(p.cpu.width, left, "{w}x{h}");
            let grid = cpu::grid_dimensions(32, left.saturating_sub(2)).1 as u16;
            assert_eq!(p.cores.y, p.cpu.bottom(), "{w}x{h}");
            assert_eq!(p.cores.height, grid, "{w}x{h}");
            assert_eq!(p.cores.x, 1, "{w}x{h}");
            assert_eq!(p.cores.width, left - 2, "{w}x{h}");
            assert_eq!(p.mem.y, p.cores.bottom(), "{w}x{h}");
            assert_eq!(p.mem.height, 7, "{w}x{h}");
            assert_eq!(p.gpu.y, p.mem.bottom(), "{w}x{h}");
            assert!(matches!(p.gpu.height, 9 | 3), "{w}x{h}");
            assert_eq!(p.npu.y, p.gpu.bottom(), "{w}x{h}");
            assert!(matches!(p.npu.height, 1 | 3), "{w}x{h}");
            // Cards never reach into the table column.
            assert!(
                [p.cpu, p.cores, p.mem, p.gpu, p.npu]
                    .into_iter()
                    .all(|r| r.right() <= p.processes.x),
                "{w}x{h}"
            );
            assert_eq!(p.footer.y, h - 1, "{w}x{h}");
        }
    }

    #[test]
    fn narrow_and_short_terminals_stack_compact_cards_without_the_grid() {
        for (w, h) in [(80, 30), (100, 30), (120, 32), (149, 56), (150, 39)] {
            let p = panels(w, h, 32, 1, true);
            assert!(w < 150 || h < 40, "{w}x{h}");
            within(&p, w, h);
            assert_eq!(p.cores.height, 0, "{w}x{h}");
            assert_eq!(p.cpu.height, 5, "{w}x{h}");
            assert_eq!(p.mem.height, 7, "{w}x{h}");
            assert_eq!(p.gpu.height, 3, "{w}x{h}");
            assert_eq!(p.npu.height, 1, "{w}x{h}");
            assert!(p.cpu.y < p.mem.y && p.mem.y < p.gpu.y, "{w}x{h}");
            assert!(p.gpu.y < p.npu.y && p.npu.y <= p.processes.y, "{w}x{h}");
            assert!(p.processes.height >= 8, "{w}x{h}");
            assert_eq!(p.processes.bottom(), h - 1, "{w}x{h}");
        }
    }

    #[test]
    fn cramped_terminals_degrade_cards_before_the_process_table() {
        // 80x24 narrow: GPU slack and MEM detail give way first.
        let p = panels(80, 24, 32, 1, true);
        within(&p, 80, 24);
        assert!(p.processes.height >= 8);
        assert_eq!(p.processes.bottom(), 23);
        assert!(p.gpu.height <= 3, "{:?}", p.gpu);
        assert!(p.mem.height <= 5, "{:?}", p.mem);
        assert!(p.cpu.height >= 3);
        // Wide but core-rich: the grid drops, the table keeps its height.
        let p = panels(150, 40, 256, 1, true);
        within(&p, 150, 40);
        assert_eq!(p.cores.height, 0);
        assert!(p.processes.height >= 10);
        assert_eq!(p.processes.bottom(), 39);
        // Tiny terminal: everything stays inside the frame.
        let p = panels(40, 10, 8, 1, false);
        within(&p, 40, 10);
    }

    /// Deterministic app for render checks: no GPU or NPU, default theme,
    /// swap filled but quiet, one idle plus one busy core per host line.
    fn test_app() -> App {
        let mut app = App::init();
        app.gpus.clear();
        app.has_npu = false;
        app.npu_info = None;
        app.collapse = crate::config::CollapseState::default();
        app.theme = crate::theme::Theme::load("__amdtop_test_missing_theme__");
        app.cpu_model = "Test CPU".to_string();
        app.cpu.tick();
        for (index, core) in app.cpu.cores.iter_mut().enumerate() {
            core.percent = Some(if index == 0 { 0.0 } else { 42.0 });
        }
        for id in app.cpu.cores.iter().map(|core| core.id).collect::<Vec<_>>() {
            app.hist_cores
                .entry(id)
                .or_insert_with(|| crate::history::History::new(4));
        }
        app.mem.mem_total_kb = 32 << 20;
        app.mem.mem_avail_kb = 20 << 20;
        app.mem.has_swap_info = true;
        app.mem.swap_total_kb = 8 << 20;
        app.mem.swap_free_kb = 7 << 20;
        app.mem.activity.psi10 = Some(0.0);
        app.mem.activity.swap_kbps = Some((0, 0));
        app
    }

    fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
        buf.content().iter().map(|cell| cell.symbol()).collect()
    }

    #[test]
    fn render_keeps_labels_and_survives_the_required_sizes() {
        for (w, h) in [(80, 24), (120, 32), (206, 56)] {
            let mut app = test_app();
            let area = Rect::new(0, 0, w, h);
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|frame| super::draw(frame, area, &mut app))
                .unwrap();
            let text = buffer_text(terminal.backend().buffer());
            assert!(text.contains("amdtop"), "{w}x{h}");
            assert!(text.contains("CPU"), "{w}x{h}");
            assert!(text.contains("MEM"), "{w}x{h}");
            assert!(text.contains("GPU"), "{w}x{h}");
            assert!(text.contains("PROCESSES"), "{w}x{h}");
            assert!(text.contains("q quit"), "{w}x{h}");
            if (w, h) == (206, 56) {
                assert!(text.contains("C0"), "{w}x{h}");
            }
        }
    }

    #[test]
    fn render_shows_the_npu_card_when_an_npu_is_present() {
        let mut app = test_app();
        app.has_npu = true;
        app.npu_info = Some(crate::app::NpuInfo {
            name: "XDNA 2".into(),
            bdf: "04:00.0".into(),
            fw_version: None,
            fdinfo_supported: false,
        });
        let area = Rect::new(0, 0, 206, 56);
        let mut terminal = Terminal::new(TestBackend::new(206, 56)).unwrap();
        terminal
            .draw(|frame| super::draw(frame, area, &mut app))
            .unwrap();
        assert!(buffer_text(terminal.backend().buffer()).contains("NPU"));
    }

    #[test]
    fn folded_sections_still_fit_the_wide_stack() {
        let p = cards_panels(Rect::new(0, 0, 206, 56), 32, 1, true, true, true, true);
        within(&p, 206, 56);
        assert_eq!(p.cpu.height, 3);
        assert_eq!(p.cores.height, 0);
        assert_eq!(p.gpu.height, 3);
        assert_eq!(p.npu.height, 1);
        assert!(p.processes.height >= 10);
    }
}
