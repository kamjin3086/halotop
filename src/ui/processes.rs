use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Paragraph, Row, Table};

use crate::app::{App, Section};
use crate::proc_groups::RowKind;
use crate::processes::{ProcRow, SortKey};
use crate::theme::SectionBox;

use super::detail;
use super::section_block;

/// One display column of the process table.
struct Column {
    header: &'static str,
    sort: Option<SortKey>,
    /// Fixed width; `None` marks a column that absorbs spare width.
    width: Option<u16>,
    /// Smallest terminal width at which the column shows; `0` shows always.
    min_width: u16,
    /// Engine columns render only with the engines view on, or as the active
    /// sort.
    engine: bool,
    align: Alignment,
}

// Column indices, in display order. The memory block starts at SUM≈ so the
// first right-arrow press is the useful one.
const PID_COLUMN: usize = 0;
const NAME_COLUMN: usize = 1;
const TOTAL_COLUMN: usize = 2;
const RSS_COLUMN: usize = 3;
const CPU_COLUMN: usize = 4;
const DELTA_COLUMN: usize = 5;
const GTT_COLUMN: usize = 6;
const VRAM_COLUMN: usize = 7;
const SWAP_COLUMN: usize = 8;
const GPU_COLUMN: usize = 9;
const GFX_COLUMN: usize = 10;
const COMP_COLUMN: usize = 11;
const DMA_COLUMN: usize = 12;

const COLUMNS: [Column; 13] = [
    Column {
        header: "PID",
        sort: None,
        width: Some(7),
        min_width: 0,
        engine: false,
        align: Alignment::Right,
    },
    Column {
        header: "NAME",
        sort: None,
        width: None,
        min_width: 0,
        engine: false,
        align: Alignment::Left,
    },
    Column {
        header: "SUM≈",
        sort: Some(SortKey::Total),
        width: Some(8),
        min_width: 0,
        engine: false,
        align: Alignment::Right,
    },
    Column {
        header: "RSS",
        sort: Some(SortKey::Mem),
        width: Some(7),
        min_width: 0,
        engine: false,
        align: Alignment::Right,
    },
    Column {
        header: "CPU%",
        sort: Some(SortKey::Cpu),
        width: Some(5),
        min_width: 0,
        engine: false,
        align: Alignment::Right,
    },
    Column {
        header: "ΔRSS60",
        sort: None,
        width: Some(8),
        min_width: 72,
        engine: false,
        align: Alignment::Right,
    },
    Column {
        header: "GTT",
        sort: Some(SortKey::Gtt),
        width: Some(7),
        min_width: 68,
        engine: false,
        align: Alignment::Right,
    },
    Column {
        header: "VRAM",
        sort: Some(SortKey::Vram),
        width: Some(7),
        min_width: 68,
        engine: false,
        align: Alignment::Right,
    },
    Column {
        header: "SWAP",
        sort: Some(SortKey::Swap),
        width: Some(7),
        min_width: 77,
        engine: false,
        align: Alignment::Right,
    },
    Column {
        header: "GPU",
        sort: None,
        width: Some(3),
        min_width: 84,
        engine: false,
        align: Alignment::Right,
    },
    Column {
        header: "GFX%",
        sort: Some(SortKey::Gfx),
        width: Some(5),
        min_width: 0,
        engine: true,
        align: Alignment::Right,
    },
    Column {
        header: "COMP%",
        sort: Some(SortKey::Compute),
        width: Some(6),
        min_width: 0,
        engine: true,
        align: Alignment::Right,
    },
    Column {
        header: "DMA%",
        sort: Some(SortKey::Dma),
        width: Some(5),
        min_width: 0,
        engine: true,
        align: Alignment::Right,
    },
];

impl Column {
    fn shown(&self, width: u16, sort: Option<SortKey>, engines: bool) -> bool {
        let active = sort.is_some() && sort == self.sort;
        if self.engine {
            return engines || active;
        }
        width >= self.min_width || active
    }
}

/// One blank cell between columns keeps the table tight.
const COLUMN_SPACING: u16 = 1;

/// Group header glyphs, matching the collapse indicator used elsewhere.
const EXPANDED: &str = "▾";
const COLLAPSED: &str = "▸";

/// Visible columns and their widths for a terminal width.
struct TableLayout {
    /// Visible column indices, in display order.
    columns: Vec<usize>,
    /// Width of each visible column, parallel to `columns`.
    widths: Vec<u16>,
}

fn table_layout(width: u16, sort: Option<SortKey>, engines: bool) -> TableLayout {
    let mut columns: Vec<usize> = (0..COLUMNS.len())
        .filter(|&index| COLUMNS[index].shown(width, sort, engines))
        .collect();
    let base = |index: usize| COLUMNS[index].width.unwrap_or(6);
    let needed = |columns: &[usize]| -> u16 {
        columns.iter().map(|&i| base(i)).sum::<u16>()
            + (columns.len().saturating_sub(1) as u16) * COLUMN_SPACING
    };
    // Priorities: PID, NAME, RSS, CPU, and the combined sum for context.
    // Hide optional columns before squeezing identity or resident/CPU.
    for optional in [
        GPU_COLUMN,
        SWAP_COLUMN,
        VRAM_COLUMN,
        GTT_COLUMN,
        DELTA_COLUMN,
        DMA_COLUMN,
        COMP_COLUMN,
        GFX_COLUMN,
        TOTAL_COLUMN,
    ] {
        if needed(&columns) <= width {
            break;
        }
        if let Some(index) = columns.iter().position(|&i| i == optional) {
            if sort.is_some() && COLUMNS[optional].sort == sort {
                continue;
            }
            if optional == TOTAL_COLUMN && needed(&columns) <= width + 9 {
                continue;
            }
            columns.remove(index);
        }
    }
    let mut widths: Vec<u16> = columns.iter().map(|&i| base(i)).collect();
    let free = width.saturating_sub(needed(&columns));
    let name = columns.iter().position(|&i| i == NAME_COLUMN);
    let mut spare = free;
    if let Some(slot) = name {
        let grow = spare.min(24);
        widths[slot] += grow;
        spare -= grow;
    }
    // Numeric columns get breathing room so the right edge never crowds
    // header glyphs together.
    for (slot, &column) in columns.iter().enumerate() {
        if column == NAME_COLUMN || spare == 0 {
            continue;
        }
        let grow = spare.min(6);
        widths[slot] += grow;
        spare -= grow;
    }
    // Whatever is left goes to the name column so the table always reaches
    // the right edge instead of leaving a dead zone.
    if let Some(slot) = name {
        widths[slot] += spare;
    }
    TableLayout { columns, widths }
}

pub(super) fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let layout = table_layout(
        area.width.saturating_sub(2),
        app.proc_sort,
        app.view.engines,
    );
    let block = process_block(app, area.width);
    let inner = block.inner(area);
    f.render_widget(block, area);

    if app.is_collapsed(Section::Processes) {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" {} processes ", app.proc_rows.len()),
                Style::default().fg(app.theme.graph_text()),
            ))),
            inner,
        );
        return;
    }

    if app.proc_rows.is_empty() {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " no processes ",
                Style::default().fg(app.theme.graph_text()),
            ))),
            inner,
        );
        return;
    }

    let header = header_row(app, &layout.columns);
    let rows: Vec<Row> = app
        .proc_rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            // GPU clients are tinted by engine activity; CPU-only processes
            // keep a neutral tint so a big SUM row stays readable.
            let color = if row.has_gpu() {
                app.theme
                    .process()
                    .sample(row.gpu_activity() as f64 / 100.0)
            } else {
                app.theme.proc_misc()
            };
            let (pid, name) = row_texts(row, app.view.kinds.get(index), app.view.grouped);
            let cells = layout
                .columns
                .iter()
                .map(|&column| cell_for(row, column, app, &pid, &name))
                .collect::<Vec<_>>();
            Row::new(cells).style(Style::default().fg(color))
        })
        .collect();

    let widths = layout.widths.iter().map(|&width| Constraint::Length(width));
    // Detail pane sits directly under the table, full width, only while open.
    // Its height follows the content so a wrapped command line fits.
    let detail_lines = app
        .proc_detail
        .as_ref()
        .map(|detail| detail::lines(app, detail, inner.width));
    let detail_height = detail_lines.as_ref().map_or(0, |lines| {
        ((lines.len() + 1) as u16).min(inner.height.saturating_sub(3))
    });
    let parts =
        Layout::vertical([Constraint::Min(3), Constraint::Length(detail_height)]).split(inner);
    let table_area = parts[0];

    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(COLUMN_SPACING)
        .row_highlight_style(row_highlight_style(app));

    f.render_stateful_widget(table, table_area, &mut app.proc_state);

    if detail_height > 0
        && let Some(lines) = detail_lines
        && let Some(detail) = app.proc_detail.as_ref()
    {
        detail::draw(f, parts[1], app, detail, lines);
    }
}

/// Box title carries the current sort column, direction and filter, plus the
/// key hints — the panel is self-describing instead of relying on the footer.
fn process_block(app: &App, width: u16) -> Block<'static> {
    let sort = match app.proc_sort {
        Some(key) => format!("{}{}", key.label(), SORT_ARROW),
        None => "none".to_string(),
    };
    if let Some(notice) = app.notice() {
        return section_block(app, Section::Processes, "PROCESSES", SectionBox::Proc).title_top(
            Line::from(Span::styled(
                format!(" {notice} "),
                Style::default()
                    .fg(app.theme.hi_fg())
                    .add_modifier(Modifier::BOLD),
            ))
            .alignment(Alignment::Right),
        );
    }
    let scope = if app.proc_all { "all" } else { "gpu" };
    // Only advertise the keys while the panel is focused; the arrows do
    // nothing from other sections.
    // Keep the border short: the footer carries the key hints while this
    // section is focused, and long titles get clipped by the border corners.
    let hints = if app.section == Section::Processes {
        // The sort is a mode; say how to leave it while it is active.
        if app.proc_sort.is_some() {
            " · Esc clear "
        } else {
            ""
        }
    } else if width < 96 {
        ""
    } else {
        " · tab to focus "
    };
    let info = format!(
        " sort {} · {} {}{}",
        sort,
        scope,
        app.proc_rows.len(),
        hints
    );

    section_block(app, Section::Processes, "PROCESSES", SectionBox::Proc).title_top(
        Line::from(Span::styled(
            info,
            Style::default().fg(app.theme.proc_misc()),
        ))
        .alignment(Alignment::Right),
    )
}

fn header_row(app: &App, columns: &[usize]) -> Row<'static> {
    let base = Style::default()
        .fg(app.theme.proc_misc())
        .add_modifier(Modifier::BOLD);
    // The active column is the cursor: inverted so it reads as a selection.
    let active = Style::default()
        .fg(app.theme.selected_fg())
        .bg(app.theme.selected_bg())
        .add_modifier(Modifier::BOLD);

    let cells = columns.iter().map(|column| {
        let spec = &COLUMNS[*column];
        let is_active = spec.sort.is_some() && spec.sort == app.proc_sort;
        let label = if is_active {
            format!("{}{SORT_ARROW}", spec.header)
        } else {
            spec.header.to_string()
        };
        let style = if is_active { active } else { base };
        Cell::from(Line::from(label).alignment(spec.align)).style(style)
    });

    Row::new(cells)
}

/// PID and NAME cells for a row, accounting for the grouped view kinds: a
/// group header carries its expand glyph and member count in the PID column,
/// children are indented under it.
fn row_texts(row: &ProcRow, kind: Option<&RowKind>, grouped: bool) -> (String, String) {
    if !grouped {
        return (row.pid.to_string(), row.name.clone());
    }
    match kind {
        Some(RowKind::Group {
            name,
            count,
            expanded,
        }) => (
            format!("{} {count}", if *expanded { EXPANDED } else { COLLAPSED }),
            name.clone(),
        ),
        Some(RowKind::Child) => (row.pid.to_string(), format!("  {}", row.name)),
        Some(RowKind::Single) | None => (row.pid.to_string(), row.name.clone()),
    }
}

fn cell_for(row: &ProcRow, column: usize, app: &App, pid: &str, name: &str) -> Cell<'static> {
    // Placeholders are dimmed so real numbers stand out.
    let dim = Style::default().fg(app.theme.inactive_fg());
    match column {
        PID_COLUMN => right(pid.to_string()),
        NAME_COLUMN => Cell::from(name.to_string()),
        TOTAL_COLUMN => right(fmt_kib(Some(row.total_kb()))),
        RSS_COLUMN => right(fmt_kib(Some(row.mem_kb))),
        CPU_COLUMN => {
            let text = fmt_cpu(row.cpu());
            if row.cpu().is_some() {
                right(text)
            } else {
                dimmed(text, dim)
            }
        }
        DELTA_COLUMN => {
            let text = fmt_delta_kib(row.rss_delta_kb);
            if row.rss_delta_kb.is_some() {
                right(text)
            } else {
                dimmed(text, dim)
            }
        }
        GTT_COLUMN => match row.gtt_kb() {
            Some(kib) => right(fmt_kib(Some(kib))),
            None => dimmed("-".to_string(), dim),
        },
        VRAM_COLUMN => match row.vram_kb() {
            Some(kib) => right(fmt_kib(Some(kib))),
            None => dimmed("-".to_string(), dim),
        },
        SWAP_COLUMN => {
            let text = fmt_opt_kib(row.swap_kb);
            if row.swap_kb == 0 {
                dimmed(text, dim)
            } else {
                right(text)
            }
        }
        GPU_COLUMN => match row.gpu_index() {
            Some(index) => right(index.to_string()),
            None => dimmed("-".to_string(), dim),
        },
        _ => match engine_text(row, engine_percent(row, column)) {
            Some(text) => right(text),
            None => dimmed("-".to_string(), dim),
        },
    }
}

/// Engine utilization of a column; callers only pass the three engine
/// columns, so the fallback never renders.
fn engine_percent(row: &ProcRow, column: usize) -> i64 {
    match column {
        GFX_COLUMN => row.gfx(),
        COMP_COLUMN => row.compute(),
        DMA_COLUMN => row.dma(),
        _ => 0,
    }
}

/// Engine value for a row; `None` for processes without a GPU context, which
/// render as `-` instead of a misleading `0`.
fn engine_text(row: &ProcRow, value: i64) -> Option<String> {
    if row
        .gpu
        .as_ref()
        .is_some_and(|gpu| !gpu.engine_gap || value > 0)
    {
        Some(value.to_string())
    } else {
        None
    }
}

/// CPU column: share of one core (summed over every thread), one decimal
/// below 10%, whole percent above, or `-` while the process has no second
/// sample to compare against.
fn fmt_cpu(percent: Option<f32>) -> String {
    match percent {
        Some(percent) if percent < 10.0 => format!("{percent:.1}"),
        Some(percent) => format!("{percent:.0}"),
        None => "-".to_string(),
    }
}

/// ΔRSS60 column: signed change of the resident set in compact binary units
/// (`+512K`, `-2M`, `+3.0G`); `-` while no delta has been measured and `0`
/// for an exactly flat one.
fn fmt_delta_kib(delta: Option<i64>) -> String {
    const KIB_PER_MIB: u64 = 1 << 10;
    const KIB_PER_GIB: u64 = 1 << 20;

    let Some(delta) = delta else {
        return "-".to_string();
    };
    if delta == 0 {
        return "0".to_string();
    }
    let sign = if delta < 0 { '-' } else { '+' };
    let kib = delta.unsigned_abs();
    let magnitude = if kib >= KIB_PER_GIB {
        format!("{:.1}G", kib as f64 / KIB_PER_GIB as f64)
    } else if kib >= KIB_PER_MIB {
        format!("{}M", kib / KIB_PER_MIB)
    } else {
        format!("{}K", kib)
    };
    format!("{sign}{magnitude}")
}

fn row_highlight_style(app: &App) -> Style {
    highlight_style(
        app.theme.selected_bg(),
        app.theme.selected_fg(),
        app.section == Section::Processes,
    )
}

/// The selected row is emphasised only while the processes panel owns the
/// focus; elsewhere it stays a context band without bold or bright text.
fn highlight_style(selected_bg: Color, selected_fg: Color, focused: bool) -> Style {
    let mut style = Style::default().bg(selected_bg).fg(selected_fg);
    if focused {
        style = style.add_modifier(Modifier::BOLD);
    }
    style
}

fn dimmed(text: String, style: Style) -> Cell<'static> {
    Cell::from(Line::from(text).alignment(Alignment::Right)).style(style)
}

fn right(text: String) -> Cell<'static> {
    Cell::from(Line::from(text).alignment(Alignment::Right))
}

/// Sorting is always descending (biggest first), so a single arrow is enough.
const SORT_ARROW: &str = "▼";

pub(super) fn fmt_kib(kib: Option<u64>) -> String {
    const KIB_PER_MIB: u64 = 1 << 10;
    const KIB_PER_GIB: u64 = 1 << 20;

    let Some(kib) = kib else {
        return "-".to_string();
    };
    if kib >= KIB_PER_GIB {
        format!("{:.1}G", kib as f64 / KIB_PER_GIB as f64)
    } else {
        format!("{}M", kib / KIB_PER_MIB)
    }
}

/// Like `fmt_kib`, but an exact zero renders as `-` (e.g. no swap used).
fn fmt_opt_kib(kib: u64) -> String {
    if kib == 0 {
        "-".to_string()
    } else {
        fmt_kib(Some(kib))
    }
}
#[cfg(test)]
mod tests {
    use ratatui::style::{Color, Modifier, Style};

    use super::{
        CPU_COLUMN, DELTA_COLUMN, NAME_COLUMN, RSS_COLUMN, SortKey, TOTAL_COLUMN, TableLayout,
        engine_text, fmt_cpu, fmt_delta_kib, fmt_kib, fmt_opt_kib, highlight_style, row_texts,
        table_layout,
    };
    use crate::proc_groups::RowKind;
    use crate::processes::{GpuProc, ProcRow};

    fn row(pid: i32, name: &str, gpu: Option<GpuProc>) -> ProcRow {
        ProcRow {
            pid,
            uid: 1000,
            name: name.to_string(),
            mem_kb: 100,
            rss_delta_kb: None,
            swap_kb: 0,
            cpu_percent: None,
            gpu,
            ..Default::default()
        }
    }

    fn client(pid: i32) -> ProcRow {
        row(
            pid,
            "client",
            Some(GpuProc {
                gpu_index: 0,
                vram_kb: 0,
                gtt_kb: 0,
                gfx: 0,
                compute: 0,
                dma: 0,
                engine_gap: false,
            }),
        )
    }

    fn column_for_sort(key: SortKey) -> usize {
        super::COLUMNS
            .iter()
            .position(|column| column.sort == Some(key))
            .expect("sort key has a column")
    }

    fn width_of(layout: &TableLayout, column: usize) -> u16 {
        layout
            .columns
            .iter()
            .position(|&visible| visible == column)
            .map(|position| layout.widths[position])
            .unwrap_or(0)
    }

    #[test]
    fn cpu_shows_one_decimal_below_ten_percent() {
        assert_eq!(fmt_cpu(None), "-");
        assert_eq!(fmt_cpu(Some(0.4)), "0.4");
        assert_eq!(fmt_cpu(Some(9.94)), "9.9");
        assert_eq!(fmt_cpu(Some(12.0)), "12");
        assert_eq!(fmt_cpu(Some(1_501.4)), "1501");
    }

    #[test]
    fn delta_rss_renders_signed_kib() {
        assert_eq!(fmt_delta_kib(None), "-");
        assert_eq!(fmt_delta_kib(Some(0)), "0");
        assert_eq!(fmt_delta_kib(Some(512)), "+512K");
        assert_eq!(fmt_delta_kib(Some(-2_048)), "-2M");
        assert_eq!(fmt_delta_kib(Some(3 << 20)), "+3.0G");
        assert_eq!(fmt_delta_kib(Some(-(3 << 20))), "-3.0G");
    }

    #[test]
    fn identity_columns_survive_any_width() {
        for width in [40, 60, 79, 80, 120, 206] {
            let layout = table_layout(width, None, false);
            for column in [super::PID_COLUMN, NAME_COLUMN, TOTAL_COLUMN] {
                assert!(
                    layout.columns.contains(&column),
                    "column {column} missing at width {width}"
                );
            }
        }
    }

    #[test]
    fn cpu_rss_and_delta_appear_at_eighty_columns() {
        for width in [50, 64, 78] {
            let narrow = table_layout(width, None, false);
            assert!(narrow.columns.contains(&RSS_COLUMN) && narrow.columns.contains(&CPU_COLUMN));
        }
        let wide = table_layout(80, None, false);
        for column in [RSS_COLUMN, CPU_COLUMN, DELTA_COLUMN] {
            assert!(
                wide.columns.contains(&column),
                "column {column} missing at width 80"
            );
        }
    }

    #[test]
    fn the_active_sort_column_is_never_hidden() {
        for key in SortKey::ALL {
            let layout = table_layout(40, Some(key), false);
            assert!(
                layout.columns.contains(&column_for_sort(key)),
                "sort column {key:?} hidden at width 40"
            );
        }
    }

    #[test]
    fn engine_columns_need_a_reason_to_show() {
        let engines = [SortKey::Gfx, SortKey::Compute, SortKey::Dma];
        let plain = table_layout(200, None, false);
        for key in engines {
            assert!(
                !plain.columns.contains(&column_for_sort(key)),
                "{key:?} shown without a reason"
            );
        }
        let forced = table_layout(200, None, true);
        for key in engines {
            assert!(
                forced.columns.contains(&column_for_sort(key)),
                "{key:?} missing with engines on"
            );
        }
        let sorted = table_layout(60, Some(SortKey::Gfx), false);
        assert!(sorted.columns.contains(&column_for_sort(SortKey::Gfx)));
        assert!(!sorted.columns.contains(&column_for_sort(SortKey::Compute)));
    }

    #[test]
    fn wide_tables_spread_to_the_full_width() {
        for w in [120, 206, 260] {
            let layout = table_layout(w, None, false);
            let total: u16 =
                layout.widths.iter().sum::<u16>() + (layout.columns.len().saturating_sub(1)) as u16;
            assert_eq!(total, w, "table must reach the right edge at {w}");
        }
        let layout = table_layout(120, None, true);
        let keys: Vec<_> = layout
            .columns
            .iter()
            .filter_map(|&index| super::COLUMNS[index].sort)
            .collect();
        assert_eq!(keys, SortKey::ALL);
    }

    #[test]
    fn wide_tables_grow_the_name_column_and_keep_numeric_columns_tight() {
        for width in [120, 206, 260] {
            let layout = table_layout(width, Some(SortKey::Total), false);
            let total: u16 =
                layout.widths.iter().sum::<u16>() + (layout.columns.len().saturating_sub(1)) as u16;
            assert_eq!(total, width);
            // Numeric columns keep breathing room so the right edge never
            // crowds header glyphs together.
            assert!(width_of(&layout, RSS_COLUMN) >= 12, "{width}");
            for &index in &layout.columns {
                if index == NAME_COLUMN {
                    continue;
                }
                assert!(
                    width_of(&layout, index) <= 14,
                    "{width}: {}",
                    super::COLUMNS[index].header
                );
            }
        }
        assert_eq!(
            table_layout(206, Some(SortKey::Total), false).columns.len(),
            10
        );
        let layout = table_layout(206, Some(SortKey::Total), true);
        assert!(layout.columns.contains(&column_for_sort(SortKey::Gfx)));
    }

    #[test]
    fn group_headers_carry_the_expand_glyph_and_count_in_the_pid_column() {
        let row = row(10, "firefox", None);
        let collapsed = RowKind::Group {
            name: "firefox".to_string(),
            count: 4,
            expanded: false,
        };
        let expanded = RowKind::Group {
            name: "firefox".to_string(),
            count: 4,
            expanded: true,
        };
        let (pid, name) = row_texts(&row, Some(&collapsed), true);
        assert_eq!(pid, format!("{} 4", super::COLLAPSED));
        assert_eq!(name, "firefox");
        let (pid, _) = row_texts(&row, Some(&expanded), true);
        assert_eq!(pid, format!("{} 4", super::EXPANDED));
    }

    #[test]
    fn grouped_children_indent_and_grouping_off_leaves_rows_alone() {
        let row = row(11, "Worker", None);
        let (pid, name) = row_texts(&row, Some(&RowKind::Child), true);
        assert_eq!(pid, "11");
        assert_eq!(name, "  Worker");
        let (pid, name) = row_texts(&row, Some(&RowKind::Child), false);
        assert_eq!((pid.as_str(), name.as_str()), ("11", "Worker"));
        let (pid, name) = row_texts(&row, Some(&RowKind::Single), true);
        assert_eq!((pid.as_str(), name.as_str()), ("11", "Worker"));
        let (pid, name) = row_texts(&row, None, true);
        assert_eq!((pid.as_str(), name.as_str()), ("11", "Worker"));
    }

    #[test]
    fn selection_stays_readable_when_the_panel_loses_focus() {
        let focused = highlight_style(Color::Blue, Color::White, true);
        assert_eq!(
            focused,
            Style::default()
                .bg(Color::Blue)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD)
        );
        let unfocused = highlight_style(Color::Blue, Color::White, false);
        assert_eq!(unfocused, Style::default().bg(Color::Blue).fg(Color::White));
    }

    #[test]
    fn zero_engine_time_is_not_evidence_of_an_idle_kfd_queue() {
        let mut row = client(7);
        row.gpu.as_mut().unwrap().engine_gap = true;
        assert_eq!(engine_text(&row, 0), None);
        assert_eq!(engine_text(&row, 3), Some("3".into()));
    }

    #[test]
    fn engine_cells_dash_out_processes_without_a_gpu_context() {
        assert_eq!(engine_text(&client(1), 0), Some("0".to_string()));
        assert_eq!(engine_text(&row(2, "plain", None), 0), None);
    }

    #[test]
    fn memory_columns_use_compact_binary_units() {
        assert_eq!(fmt_kib(Some(512 << 10)), "512M");
        assert_eq!(fmt_kib(Some(3 << 20)), "3.0G");
        assert_eq!(fmt_kib(None), "-");
    }

    #[test]
    fn zero_optional_columns_render_as_a_dash() {
        assert_eq!(fmt_opt_kib(0), "-");
        assert_eq!(fmt_opt_kib(2 << 10), "2M");
    }
}
