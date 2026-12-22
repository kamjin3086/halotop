//! Compact two-column dashboard. Shared data, panels and keyboard behaviour
//! come from the common modules; this strategy only decides their placement.

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::{App, Section};
use crate::ui::{Dashboard, chrome, cpu, gpu, npu, processes};

pub(in crate::ui) fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let collapsed = app.is_collapsed(Section::Npu);
    let npu_rows = if !app.has_npu {
        0
    } else if collapsed {
        1
    } else {
        let contexts = npu::npu_ctx_count(app);
        if contexts == 0 {
            4
        } else {
            7 + contexts.min(6) as u16
        }
    };
    let panels = Dashboard::new(
        area,
        app.cpu.cores.len(),
        app.gpus.len(),
        npu_rows,
        app.is_collapsed(Section::Cpu),
        app.is_collapsed(Section::Gpu),
    );
    chrome::draw_header(f, panels.header, app);
    cpu::draw(f, panels.cpu, app);
    cpu::draw_memory(f, panels.mem, app);
    cpu::draw_core_grid(f, panels.cores, app, panels.cores.width);
    gpu::draw(f, panels.gpu, app);
    if app.has_npu {
        npu::draw(f, panels.npu, app);
    }
    processes::draw(f, panels.processes, app);
    chrome::draw_footer(f, panels.footer, app);
}
