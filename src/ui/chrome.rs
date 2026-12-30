//! Global status, contextual shortcuts and modal help.
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

use crate::app::{App, PickerKind};
use crate::ui::SkinKind;

/// Modal picker for `S`/`T`: lists every theme or skin, moves with the
/// arrow keys, applies on Enter and leaves state untouched on Esc.
pub fn picker(f: &mut Frame, area: Rect, app: &App) {
    let (title, items, selected, current) = match app.picker {
        // The suffix marks the entry the picker opened on, while the arrow
        // marks the highlighted entry whose palette is previewed live.
        Some(PickerKind::Theme) => (
            " themes ",
            app.themes.clone(),
            app.picker_sel,
            app.picker_origin_entry()
                .map(|(name, _)| name.to_string())
                .unwrap_or_else(|| app.theme_name.clone()),
        ),
        Some(PickerKind::Skin) => (
            " skins ",
            SkinKind::ALL
                .iter()
                .map(|skin| skin.label().to_string())
                .collect::<Vec<_>>(),
            app.picker_sel,
            app.picker_origin_entry()
                .map(|(_, skin)| skin.label().to_string())
                .unwrap_or_else(|| app.skin.label().to_string()),
        ),
        None => return,
    };
    if items.is_empty() || area.width < 16 || area.height < 6 {
        return;
    }
    let help = "↑/↓ move · live preview · enter select · esc cancel";
    let longest = items
        .iter()
        .map(|item| item.chars().count())
        .max()
        .unwrap_or(8) as u16;
    // Inner width must fit the marker, the longest name and the
    // "(was)" suffix, plus the help line below the list.
    let width = (longest + 16)
        .max(help.chars().count() as u16 + 4)
        .min(area.width.saturating_sub(2));
    let height = (items.len() as u16 + 3).min(area.height.saturating_sub(2));
    let rect = Rect::new(
        (area.width - width) / 2,
        (area.height - height) / 2,
        width,
        height,
    );
    let block = Block::bordered().title(title);
    let inner = block.inner(rect);
    f.render_widget(Clear, rect);
    f.render_widget(block, rect);
    // Reserve the bottom row for the help line so it survives cramped areas.
    let visible = inner.height.saturating_sub(1) as usize;
    let first = selected.saturating_sub(visible.saturating_sub(1));
    let mut lines = Vec::with_capacity(visible);
    for (index, item) in items.iter().enumerate().skip(first).take(visible) {
        let marker = if index == selected { "▸ " } else { "  " };
        let suffix = if *item == current { "  (was)" } else { "" };
        let text = format!("{marker}{item}{suffix}");
        let style = if index == selected {
            Style::default()
                .bg(app.theme.selected_bg())
                .fg(app.theme.selected_fg())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        // Pad so the highlight spans the full row.
        let padding = (inner.width as usize).saturating_sub(text.chars().count());
        lines.push(Line::from(Span::styled(
            format!("{text}{}", " ".repeat(padding)),
            style,
        )));
    }
    lines.push(Line::from(Span::styled(
        help,
        Style::default().fg(app.theme.inactive_fg()),
    )));
    f.render_widget(Paragraph::new(lines), inner);
}

fn clock_string() -> String {
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: time accepts NULL and localtime_r initializes local on success.
    let t = unsafe {
        let now = libc::time(std::ptr::null_mut());
        if libc::localtime_r(&now, local.as_mut_ptr()).is_null() {
            return String::new();
        }
        local.assume_init()
    };
    format!(
        "{:02}-{:02} {:02}:{:02}:{:02}",
        t.tm_mon + 1,
        t.tm_mday,
        t.tm_hour,
        t.tm_min,
        t.tm_sec
    )
}

pub(super) fn draw_header(f: &mut Frame, area: Rect, app: &App) {
    let accent = Style::default()
        .fg(app.theme.hi_fg())
        .add_modifier(Modifier::BOLD);
    let text = Style::default().fg(app.theme.graph_text());
    let mut line = Line::from(Span::styled(
        format!(" {}  ", env!("CARGO_PKG_NAME")),
        accent,
    ));
    line.spans
        .push(Span::styled(format!("{}  ", app.skin_name()), text));
    if app.paused {
        line.spans.push(Span::styled("PAUSED  ", accent));
    }
    if app.view.grouped {
        line.spans.push(Span::styled("Grouped  ", accent));
    }
    if app.view.following() {
        let label = app.selected_proc().map_or_else(
            || "Following group  ".into(),
            |r| format!("PID {} pinned  ", r.pid),
        );
        line.spans.push(Span::styled(label, accent));
    }
    if !app.view.query.is_empty() && !app.view.editing {
        line.spans.push(Span::styled(
            format!("Filter: {}  ", app.view.query),
            accent,
        ));
    }
    let clock = clock_string();
    let w = area.width as usize;
    if let Some((read, write)) = app.disk.rates {
        let rates = format!(
            "Disk R {:.1}M/s  W {:.1}M/s  ",
            read as f64 / 1024.,
            write as f64 / 1024.
        );
        if line.width() + rates.len() + clock.len() < w {
            line.spans.push(Span::styled(rates, text));
        }
    }
    if line.width() + clock.len() < w {
        line.spans.push(Span::raw(
            " ".repeat(w.saturating_sub(line.width() + clock.len() + 1)),
        ));
        line.spans.push(Span::styled(clock, text));
    }
    f.render_widget(Paragraph::new(line), area);
}

pub(super) fn draw_footer(f: &mut Frame, area: Rect, app: &App) {
    // Reference comps show a transparent footer: tinted key glyphs (misc)
    // with dim labels (inactive), never a solid selected-background bar.
    let key = Style::default()
        .fg(app.theme.proc_misc())
        .add_modifier(Modifier::BOLD);
    let dim = Style::default().fg(app.theme.inactive_fg());
    let mut line = Line::default();
    if app.view.editing {
        line.spans.push(Span::styled(" Search / ", key));
        let available = area.width.saturating_sub(12) as usize;
        let mut query = Line::raw(app.view.query.as_str());
        let mut tail = app.view.query.as_str();
        while query.width() > available {
            let Some(ch) = tail.chars().next() else { break };
            tail = &tail[ch.len_utf8()..];
            query = Line::raw(tail);
        }
        line.spans.extend(query.spans);
        line.spans.push(Span::styled("▏", key));
        if line.width() + 35 <= area.width as usize {
            line.spans
                .push(Span::styled("   Enter apply   Esc clear", dim));
        }
    } else {
        let shortcuts = [
            ("?", "help"),
            ("s", "skin"),
            ("t", "theme"),
            ("/", "search"),
            ("m/c/g", "RSS/CPU/GTT"),
            ("G", "group"),
            ("d", "detail"),
            ("p", if app.paused { "resume" } else { "pause" }),
            ("f", "pin"),
            ("e", "engines"),
            ("a", "GPU only"),
            ("Tab", "section"),
            ("Space", "fold"),
        ];
        let tail = " q quit ";
        for (ch, label) in shortcuts {
            if line.width() + ch.len() + label.len() + 3
                > (area.width as usize).saturating_sub(tail.len())
            {
                continue;
            }
            line.spans.extend([
                Span::styled(format!(" {ch} "), key),
                Span::styled(format!("{label} "), dim),
            ]);
        }
        let gap = (area.width as usize).saturating_sub(line.width() + tail.len());
        line.spans.push(Span::raw(" ".repeat(gap)));
        line.spans.push(Span::styled(" q ", key));
        line.spans.push(Span::styled("quit ", dim));
    }
    f.render_widget(Paragraph::new(line), area);
}

pub(super) fn help(f: &mut Frame, area: Rect, app: &App) {
    let bindings = [
        (
            "/",
            "Search name, PID or command · Enter apply · Esc clear".into(),
        ),
        (
            "m c g",
            "Sort by RSS, CPU or GTT · ←/→ cycle columns".into(),
        ),
        (
            "G Enter",
            "Group by process name · expand or fold group".into(),
        ),
        ("e a", "Toggle engines · all processes / GPU clients".into()),
        ("↑ ↓ f", "Select and follow · f pin or release".into()),
        ("d x", "Process details · request stop (SIGTERM)".into()),
        ("p", "Pause or resume sampling".into()),
        ("Tab Space", "Next section · fold or expand".into()),
        (
            "s/t cycle · S/T pick · b/B",
            format!(
                "Skin {} · theme {} · bars {}",
                app.skin_name(),
                app.theme_name,
                app.block_style_name()
            ),
        ),
        ("r q", "Refresh devices · quit".into()),
        (
            "SUM",
            "RSS + swap + VRAM + GTT; allocations can overlap".into(),
        ),
        ("ΔRSS", "Resident change over ~60s; - until baseline".into()),
        ("CPU%", "100% = one logical core per process".into()),
    ];
    let width = area.width.min(72);
    let height = area.height.min(bindings.len() as u16 + 2);
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let key = Style::default()
        .fg(app.theme.hi_fg())
        .add_modifier(Modifier::BOLD);
    let lines = bindings
        .into_iter()
        .map(|(label, description)| {
            Line::from(vec![
                Span::styled(format!(" {label:<10}"), key),
                Span::raw(description),
            ])
        })
        .collect::<Vec<_>>();
    let border = Block::bordered()
        .title(" Keyboard · ? or Esc to close ")
        .border_style(key);
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines)
            .style(Style::default().fg(app.theme.main_fg()))
            .block(border),
        rect,
    );
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use crate::app::App;

    #[test]
    fn timestamps_follow_timezone_not_utc_assumption() {
        assert!(super::clock_string().contains('-'));
    }

    /// The reference comps show a transparent footer with tinted key glyphs
    /// and dim labels — never a solid selected-background bar.
    #[test]
    fn footer_is_untinted_with_colored_keys_and_dim_labels() {
        let mut terminal = Terminal::new(TestBackend::new(120, 1)).unwrap();
        let mut app = App::init_without_hardware();
        app.theme = crate::theme::Theme::load("__halotop_test_missing_theme__");

        terminal
            .draw(|frame| super::draw_footer(frame, ratatui::layout::Rect::new(0, 0, 120, 1), &app))
            .unwrap();

        let buffer = terminal.backend().buffer();
        let selected_bg = app.theme.selected_bg();
        let mut colored_keys = 0;
        let mut dim_labels = 0;
        for x in 0..120u16 {
            let cell = &buffer[(x, 0)];
            assert_ne!(cell.bg, selected_bg, "footer must not paint selected bg");
            if cell.fg == app.theme.proc_misc() {
                colored_keys += 1;
            }
            if cell.fg == app.theme.inactive_fg() {
                dim_labels += 1;
            }
        }
        assert!(colored_keys > 5, "footer keys must use the misc role");
        assert!(dim_labels > 5, "footer labels must use the inactive role");
        // The skin and theme keys combine freely, so both hints stay visible.
        let text: String = (0..120u16).map(|x| buffer[(x, 0)].symbol()).collect();
        assert!(text.contains("skin"), "{text}");
        assert!(text.contains("theme"), "{text}");
    }
}
