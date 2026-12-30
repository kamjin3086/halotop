//! Modern TUI rendering: rounded borders, theme-defined gradients, braille
//! history graphs, collapsible CPU/GPU/NPU/Processes sections.
//!
//! Dashboard rows are budgeted before drawing, so charts never crowd out the table.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders};

use crate::app::{App, Section};
use crate::gauge;
use crate::theme::SectionBox;

mod chrome;
mod cpu;
mod detail;
mod gpu;
mod kill;
mod npu;
pub(crate) mod processes;
mod skin;
mod skins;
pub use skin::SkinKind;

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    if let Some(bg) = app.theme.main_bg() {
        f.render_widget(Block::default().style(Style::default().bg(bg)), area);
    }

    skin::strategy(app.skin).draw(f, area, app);

    if app.help {
        chrome::help(f, area, app);
    }
    // Modal last so it covers everything, including all skin chrome.
    if let Some(target) = app.kill_prompt.clone() {
        kill::draw(f, area, app, &target);
    }
    if app.picker.is_some() {
        chrome::picker(f, area, app);
    }
}

/// Rows the process table keeps whenever the terminal can spare them.
const TABLE_MIN: u16 = 10;
/// CPU box: two border rows plus gauge, loadavg and one history row.
const CPU_ROWS: u16 = 5;
/// CPU box at its smallest: title plus one summary line.
const CPU_FOLDED_ROWS: u16 = 3;
/// MEM box: two border rows plus avail, tmpfs, pressure, RAM, SWP, metrics.
const MEM_ROWS: u16 = 7;
/// One GPU: two border rows plus seven detail rows; the compact form keeps
/// a single summary row per device.
const GPU_EXPANDED_ROWS: u16 = 9;
const GPU_COMPACT_ROWS: u16 = 3;

struct Dashboard {
    header: Rect,
    cpu: Rect,
    mem: Rect,
    gpu: Rect,
    cores: Rect,
    npu: Rect,
    processes: Rect,
    footer: Rect,
}

impl Dashboard {
    fn new(
        area: Rect,
        cores: usize,
        devices: usize,
        npu_rows: u16,
        cpu_folded: bool,
        gpu_folded: bool,
    ) -> Self {
        let mut rest = area;
        let header = take_rows(&mut rest, 1);
        let footer = Rect::new(
            area.x,
            rest.bottom().saturating_sub(1),
            area.width,
            rest.height.min(1),
        );
        rest.height = rest.height.saturating_sub(1);
        let devices = devices.clamp(1, u16::MAX as usize / 8) as u16;
        // Wide terminals with one GPU keep two stable columns: CPU plus core
        // grid on the left, MEM above GPU on the right. Folding the GPU only
        // shrinks its own column; folding the CPU ends the pairing.
        let pair = area.width >= 120 && devices == 1 && !cpu_folded;
        let grid_columns = if pair { area.width / 2 } else { area.width };
        let grid_rows = if cores > 0 && !cpu_folded {
            cpu::grid_dimensions(cores, grid_columns.saturating_sub(2)).1 as u16
        } else {
            0
        };
        let paired = if pair {
            paired_band(rest.height, grid_rows, gpu_folded, npu_rows)
        } else {
            None
        };
        let (cpu, mem, gpu, cores, npu_height) = if let Some((band, grid, gpu_rows, npu)) = paired {
            let left = area.width / 2;
            let cpu = Rect::new(rest.x, rest.y, left, CPU_ROWS);
            let cores = Rect::new(rest.x + 1, cpu.bottom(), left.saturating_sub(2), grid);
            let mem = Rect::new(rest.x + left, rest.y, area.width - left, MEM_ROWS);
            let gpu = Rect::new(mem.x, mem.bottom(), mem.width, gpu_rows);
            rest.y += band;
            rest.height = rest.height.saturating_sub(band);
            (cpu, mem, gpu, cores, npu)
        } else {
            let (cpu_rows, grid, mem_rows, gpu_rows, npu) = stacked_rows(
                rest.height,
                grid_rows,
                devices,
                npu_rows,
                cpu_folded,
                gpu_folded,
            );
            let cpu = take_rows(&mut rest, cpu_rows);
            let mut cores = take_rows(&mut rest, grid);
            cores.x = cores.x.saturating_add(1);
            cores.width = cores.width.saturating_sub(2);
            let mem = take_rows(&mut rest, mem_rows);
            let gpu = take_rows(&mut rest, gpu_rows);
            (cpu, mem, gpu, cores, npu)
        };
        let npu = take_rows(&mut rest, npu_height);
        Self {
            header,
            cpu,
            mem,
            gpu,
            cores,
            npu,
            processes: rest,
            footer,
        }
    }
}

/// Paired two-column band height for one GPU. Candidates drop the core grid
/// first, then the GPU detail; `None` means the pair cannot keep the table
/// floor and the caller stacks instead.
fn paired_band(
    rest_height: u16,
    grid_rows: u16,
    gpu_folded: bool,
    npu_rows: u16,
) -> Option<(u16, u16, u16, u16)> {
    let candidates: &[(u16, u16)] = if gpu_folded {
        &[(grid_rows, GPU_COMPACT_ROWS), (0, GPU_COMPACT_ROWS)]
    } else {
        &[
            (grid_rows, GPU_EXPANDED_ROWS),
            (0, GPU_EXPANDED_ROWS),
            (0, GPU_COMPACT_ROWS),
        ]
    };
    for &(grid, gpu_rows) in candidates {
        let band = (CPU_ROWS + grid).max(MEM_ROWS + gpu_rows);
        let npu = if npu_rows == 0 {
            0
        } else if band + npu_rows + TABLE_MIN <= rest_height {
            npu_rows
        } else {
            1
        };
        if band + npu + TABLE_MIN <= rest_height {
            return Some((band, grid, gpu_rows, npu));
        }
    }
    None
}

/// Stacked column heights. Degrades in a fixed order — core grid, GPU
/// detail, MEM detail, CPU detail, NPU detail, the MEM box — so the process
/// table keeps `TABLE_MIN` rows whenever the terminal can spare them.
fn stacked_rows(
    rest_height: u16,
    grid_rows: u16,
    devices: u16,
    npu_rows: u16,
    cpu_folded: bool,
    gpu_folded: bool,
) -> (u16, u16, u16, u16, u16) {
    let gpu_expanded = 2 + 7 * devices;
    let gpu_compact = 2 + devices;
    let cap = rest_height.saturating_sub(TABLE_MIN);
    let mut cpu = if cpu_folded {
        CPU_FOLDED_ROWS
    } else {
        CPU_ROWS
    };
    let mut grid = grid_rows;
    let mut mem = MEM_ROWS;
    let mut gpu = if gpu_folded {
        gpu_compact
    } else {
        gpu_expanded
    };
    let mut npu = npu_rows;
    while cpu + grid + mem + gpu + npu > cap {
        if grid > 0 {
            grid = 0;
        } else if gpu > gpu_compact {
            gpu = gpu_compact;
        } else if cpu > CPU_FOLDED_ROWS {
            cpu = if cpu > 4 { 4 } else { CPU_FOLDED_ROWS };
        } else if mem > 3 {
            mem = if mem > 5 { 5 } else { 3 };
        } else if npu > 1 {
            npu = 1;
        } else if mem > 0 {
            mem = 0;
        } else {
            break;
        }
    }
    (cpu, grid, mem, gpu, npu)
}

fn take_rows(rest: &mut Rect, wanted: u16) -> Rect {
    let height = wanted.min(rest.height);
    let rows = Rect { height, ..*rest };
    rest.y = rows.bottom();
    rest.height -= height;
    rows
}

fn section_block(app: &App, s: Section, title: &str, box_kind: SectionBox) -> Block<'static> {
    let focused = app.section == s;
    let indicator = collapse_indicator(app.is_collapsed(s));
    let title_span = Span::styled(
        format!(" {indicator} {title} "),
        Style::default()
            .fg(if focused {
                app.theme.hi_fg()
            } else {
                app.theme.title()
            })
            .add_modifier(Modifier::BOLD),
    );
    let border_color = if focused {
        app.theme.hi_fg()
    } else {
        app.theme.box_color(box_kind)
    };
    Block::default()
        .borders(Borders::ALL)
        .border_set(border::ROUNDED)
        .border_style(Style::default().fg(border_color))
        .title(title_span)
}

fn collapse_indicator(collapsed: bool) -> &'static str {
    if collapsed { "▸" } else { "▾" }
}

/// The MEM panel is informational, not a focusable section: it never takes
/// the focus highlight and carries no collapse indicator.
pub(super) fn mem_block(app: &App) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_set(border::ROUNDED)
        .border_style(Style::default().fg(app.theme.box_color(SectionBox::Cpu)))
        .title(Span::styled(
            " MEM ",
            Style::default()
                .fg(app.theme.title())
                .add_modifier(Modifier::BOLD),
        ))
}

fn render_bar(app: &App, bar: gauge::Bar<'_>) -> Line<'static> {
    gauge::bar(bar, &app.theme, gauge::block_style(app.block_style))
}

#[cfg(test)]
mod tests {
    use super::{Dashboard, Rect, collapse_indicator};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn row_text(buf: &ratatui::buffer::Buffer, width: u16, y: u16) -> String {
        let start = y as usize * width as usize;
        buf.content()[start..start + width as usize]
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    fn find_row(buf: &ratatui::buffer::Buffer, width: u16, needle: &str) -> Option<u16> {
        (0..buf.area().height).find(|&y| row_text(buf, width, y).contains(needle))
    }

    /// Cell x of `needle` on row `y`. Byte offsets are useless here: braille
    /// glyphs are three bytes each, so positions must come from cells.
    fn cell_x_of(buf: &ratatui::buffer::Buffer, width: u16, y: u16, needle: &str) -> u16 {
        let letters: Vec<char> = needle.chars().collect();
        let start = y as usize * width as usize;
        let row = &buf.content()[start..start + width as usize];
        (0..row.len())
            .find(|&x| {
                x + letters.len() <= row.len()
                    && letters
                        .iter()
                        .enumerate()
                        .all(|(i, letter)| row[x + i].symbol().starts_with(*letter))
            })
            .expect("needle rendered") as u16
    }

    /// Deterministic app for render checks: no GPU or NPU, default theme,
    /// swap filled but quiet, and one idle plus one busy core when the host
    /// exposes at least one CPU line.
    /// Draw with the theme picker open and return one string per rendered row.
    fn picker_row_texts(width: u16, height: u16) -> Vec<String> {
        let mut app = test_app();
        app.open_picker(crate::app::PickerKind::Theme);
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| super::draw(frame, &mut app)).unwrap();
        let buf = terminal.backend().buffer();
        let width = buf.area().width;
        (0..buf.area().height)
            .map(|y| row_text(buf, width, y))
            .collect()
    }

    fn test_app() -> crate::app::App {
        let mut app = crate::app::App::init_without_hardware();
        app.gpus.clear();
        app.has_npu = false;
        app.npu_info = None;
        app.collapse = crate::config::CollapseState::default();
        app.apply_skin(crate::ui::SkinKind::Compact);
        app.theme = crate::theme::Theme::load("__halotop_test_missing_theme__");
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

    #[test]
    fn wide_terminals_keep_stable_two_columns_with_the_grid_under_cpu() {
        for w in [120u16, 160, 206] {
            let h = 56;
            let p = Dashboard::new(Rect::new(0, 0, w, h), 32, 1, 1, false, false);
            // Two stable columns: CPU left, MEM above GPU on the right.
            assert_eq!(p.cpu.x, 0, "{w}");
            assert_eq!(p.mem.x, w / 2, "{w}");
            assert_eq!(p.cpu.y, p.mem.y, "{w}");
            assert_eq!(p.mem.height, 7, "{w}");
            assert_eq!(p.gpu.y, p.mem.bottom(), "{w}");
            assert!(matches!(p.gpu.height, 3 | 9), "{w}");
            // The per-core grid sits directly below the CPU box, never after
            // the GPU, and is never partial.
            let grid = super::cpu::grid_dimensions(32, w / 2 - 2).1 as u16;
            assert_eq!(p.cores.height, grid, "{w}");
            assert_eq!(p.cores.y, p.cpu.bottom(), "{w}");
            // The grid lives in the CPU column, never in the GPU column.
            assert!(p.cores.x < p.mem.x, "{w}");
            // The table keeps its floor and reaches the footer.
            assert!(p.processes.height >= 10, "{w}");
            assert_eq!(p.processes.bottom(), h - 1);
        }
    }

    #[test]
    fn folding_the_gpu_shrinks_only_its_column_and_frees_rows_for_the_table() {
        let unfolded = Dashboard::new(Rect::new(0, 0, 206, 56), 32, 1, 1, false, false);
        let folded = Dashboard::new(Rect::new(0, 0, 206, 56), 32, 1, 1, false, true);
        // The two-column shape survives the fold; only the GPU column shrinks.
        assert_eq!(folded.cpu.y, folded.mem.y);
        assert_eq!(folded.mem.height, 7);
        assert_eq!(folded.gpu.height, 3);
        assert_eq!(folded.cores.y, folded.cpu.bottom());
        // The reclaimed rows reach the process table instead of blank space.
        assert!(folded.processes.height > unfolded.processes.height);
        assert_eq!(folded.processes.bottom(), 55);
    }

    #[test]
    fn narrow_terminals_stack_in_resource_order_and_protect_the_table() {
        for w in [60, 80, 100] {
            for h in 20..=40 {
                let p = Dashboard::new(Rect::new(0, 0, w, h), 32, 2, 1, false, false);
                // Stack order: CPU, grid (when shown), MEM, GPU, NPU, table.
                assert!(p.cpu.y <= p.mem.y, "{w}x{h}");
                assert!(p.mem.y <= p.gpu.y, "{w}x{h}");
                assert!(p.gpu.y <= p.npu.y, "{w}x{h}");
                assert!(p.npu.y <= p.processes.y, "{w}x{h}");
                if p.cores.height > 0 {
                    assert_eq!(p.cores.y, p.cpu.bottom(), "{w}x{h}");
                    assert!(p.cores.y < p.mem.y, "{w}x{h}");
                }
                assert!(p.processes.height >= 6, "{w}x{h}");
                assert_eq!(p.processes.bottom(), h - 1);
            }
        }
    }

    #[test]
    fn dashboard_reserves_process_rows_and_only_shows_complete_core_grids() {
        for (w, h) in [(80, 24), (100, 30), (120, 32), (206, 56)] {
            let panels = Dashboard::new(Rect::new(0, 0, w, h), 32, 1, 1, false, false);
            assert!(panels.processes.height >= 10, "{w}x{h}");
            assert_eq!(panels.npu.height, 1);
            assert_eq!(panels.processes.bottom(), h - 1);
            if w >= 120 {
                assert_eq!(panels.cpu.y, panels.mem.y, "{w}x{h}");
            }
            if panels.cores.height > 0 {
                assert_eq!(panels.cores.y, panels.cpu.bottom(), "{w}x{h}");
            }
        }
    }

    #[test]
    fn short_terminals_keep_process_rows_and_each_gpu_summary() {
        for height in 16..=32 {
            let p = Dashboard::new(Rect::new(0, 0, 80, height), 32, 2, 1, false, false);
            assert!(p.processes.height >= 6, "{height}");
            assert!(p.gpu.height >= 4, "{height}");
        }
    }

    #[test]
    fn render_puts_memory_above_gpu_and_deemphasizes_idle_cores() {
        let mut app = test_app();
        let mut terminal = Terminal::new(TestBackend::new(206, 56)).unwrap();
        terminal.draw(|frame| super::draw(frame, &mut app)).unwrap();
        let buf = terminal.backend().buffer();
        let width = buf.area().width;
        let mem_title = find_row(buf, width, "MEM").expect("MEM panel title");
        let avail = find_row(buf, width, "avail").expect("RAM avail row");
        let gpu_title = find_row(buf, width, "GPU").expect("GPU panel title");
        assert!(mem_title < avail && avail < gpu_title);
        // Quiet swap (no traffic, no pressure) renders dim.
        let swp = find_row(buf, width, "SWP").expect("SWP gauge");
        let swp_x = cell_x_of(buf, width, swp, "SWP");
        assert_eq!(buf.cell((swp_x, swp)).unwrap().fg, app.theme.inactive_fg());
        // The idle core is dimmed and shows one decimal; the busy core is not.
        if let Some(c0) = find_row(buf, width, "C0") {
            let text = row_text(buf, width, c0);
            let c0_x = cell_x_of(buf, width, c0, "C0");
            assert_eq!(buf.cell((c0_x, c0)).unwrap().fg, app.theme.inactive_fg());
            assert!(text.contains("0.0%"), "{c0}: {text}");
            if let Some(c1) = find_row(buf, width, "C1") {
                let c1_x = cell_x_of(buf, width, c1, "C1");
                assert_ne!(buf.cell((c1_x, c1)).unwrap().fg, app.theme.inactive_fg());
            }
        }
    }

    #[test]
    fn render_marks_swap_traffic_and_survives_tiny_terminals() {
        let mut app = test_app();
        app.mem.activity.swap_kbps = Some((16, 0));
        let mut terminal = Terminal::new(TestBackend::new(206, 56)).unwrap();
        terminal.draw(|frame| super::draw(frame, &mut app)).unwrap();
        let buf = terminal.backend().buffer();
        let width = buf.area().width;
        let swp = find_row(buf, width, "SWP").expect("SWP gauge");
        let swp_x = cell_x_of(buf, width, swp, "SWP");
        assert_ne!(buf.cell((swp_x, swp)).unwrap().fg, app.theme.inactive_fg());

        for (w, h) in [(40, 10), (80, 16), (120, 22)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|frame| super::draw(frame, &mut app)).unwrap();
            let footer = row_text(terminal.backend().buffer(), w, h - 1);
            assert!(footer.contains("q quit"), "{w}x{h}: {footer}");
            assert!(footer.contains("? help"), "{w}x{h}: {footer}");
        }
    }

    #[test]
    fn collapse_indicator_matches_disclosure_conventions() {
        assert_eq!(collapse_indicator(true), "▸");
        assert_eq!(collapse_indicator(false), "▾");
    }

    #[test]
    fn picker_box_width_fits_the_longest_theme_name() {
        let longest = {
            let mut app = test_app();
            app.themes
                .iter()
                .map(|name| name.as_str())
                .max_by_key(|name| name.chars().count())
                .expect("at least one theme name")
                .to_string()
        };
        assert!(
            picker_row_texts(200, 40)
                .iter()
                .any(|row| row.contains(&longest)),
            "longest name {longest:?} must render without truncation"
        );
    }

    #[test]
    fn picker_help_line_stays_visible_when_the_list_outgrows_the_area() {
        assert!(
            picker_row_texts(120, 10)
                .iter()
                .any(|row| row.contains("esc cancel")),
            "help line must survive areas shorter than the list"
        );
    }

    #[test]
    fn theme_picker_overlay_marks_the_current_theme_and_lists_every_name() {
        let mut app = test_app();
        app.open_picker(crate::app::PickerKind::Theme);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|frame| super::draw(frame, &mut app)).unwrap();
        let buf = terminal.backend().buffer();
        let width = buf.area().width;
        let title = find_row(buf, width, "themes").expect("picker title");
        assert!(find_row(buf, width, "▸").is_some(), "selected marker");
        let marker_row = (0..buf.area().height)
            .find(|y| row_text(buf, width, *y).contains('▸'))
            .expect("marker row");
        assert!(
            row_text(buf, width, marker_row).contains(app.theme_name.as_str()),
            "marker must sit on the current theme"
        );
        let listed = (0..buf.area().height)
            .filter(|y| {
                let text = row_text(buf, width, *y);
                app.themes.iter().any(|name| text.contains(name.as_str()))
            })
            .count();
        assert!(listed >= 2, "overlay must list theme names, saw {listed}");
        assert!(title < marker_row, "title above the list");
    }
}
