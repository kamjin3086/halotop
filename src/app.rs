//! Application state: `libamdgpu_top` apps, samplers, history, and UI state.

use std::collections::HashMap;
use std::fs;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use libamdgpu_top::app::{AppAmdgpuTop, AppOption};
use libamdgpu_top::{DevicePath, stat};
use ratatui::widgets::TableState;

use crate::config::CollapseState;
use crate::cpu::{CpuSampler, SystemMem, cpu_model};
use crate::history::History;
use crate::kill::{self, KillTarget};
use crate::processes::{self, GpuProc, ProcDetail, ProcRow, ProcessCpuSampler, SortKey};
use crate::theme::{DEFAULT_THEME, Theme};
use crate::ui::SkinKind;

const HISTORY_CAPACITY: usize = 80;
/// How long a one-line action result stays in the panel title.
const NOTICE_TTL: Duration = Duration::from_secs(4);
const PROCESS_INDEX_REFRESH_SECS: u64 = 5;

#[derive(PartialEq, Eq, Copy, Clone)]
pub enum Section {
    Cpu,
    Gpu,
    Npu,
    Processes,
}

impl Section {
    pub const ALL: [Section; 4] = [Section::Cpu, Section::Gpu, Section::Npu, Section::Processes];
}

pub struct GpuDevice {
    pub device_path: DevicePath,
    pub app: Option<AppAmdgpuTop>,
    pub hist_gpu: History,
    pub hist_mem: History,
}

impl GpuDevice {
    fn new(device_path: DevicePath, app: Option<AppAmdgpuTop>) -> Self {
        Self {
            device_path,
            app,
            hist_gpu: History::new(HISTORY_CAPACITY),
            hist_mem: History::new(HISTORY_CAPACITY),
        }
    }

    pub fn is_sleeping(&self) -> bool {
        !self.device_path.check_if_device_is_active()
    }

    fn try_activate(&mut self) -> bool {
        let is_awake = self.device_path.check_if_device_is_active();
        let device_path = self.device_path.clone();
        activate_if_awake(&mut self.app, is_awake, || {
            let amdgpu_dev = device_path.init().ok()?;
            AppAmdgpuTop::new(amdgpu_dev, device_path, &AppOption::default())
        })
    }
}

/// Overlay opened by `S`/`T` to pick a skin or theme by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKind {
    Theme,
    Skin,
}

pub struct App {
    pub gpus: Vec<GpuDevice>,
    pub cpu: CpuSampler,
    pub mem: SystemMem,
    /// Rows behind the PROCESSES panel; every process, GPU client or not.
    pub proc_rows: Vec<ProcRow>,
    /// Baselines for the per-process CPU column, one entry per live pid.
    pub proc_cpu: ProcessCpuSampler,
    /// Every process of the last `/proc` sample, before the `a` filter.
    proc_snapshot: Vec<ProcRow>,
    /// `None` = unsorted (PID order). Sorting is always descending; the
    /// left/right arrows walk the columns.
    pub proc_sort: Option<SortKey>,
    /// `true`: list every process. `false`: only DRM clients.
    pub proc_all: bool,
    /// Selected row + scroll offset for the PROCESSES table.
    pub proc_state: TableState,
    pub view: crate::proc_view::ProcView,
    pub disk: crate::disk::DiskSampler,
    pub paused: bool,
    pub help: bool,
    /// Non-empty while the "stop process?" confirmation is on screen.
    pub kill_prompt: Option<KillTarget>,
    /// `Some` while the S/T picker overlay is open.
    pub picker: Option<PickerKind>,
    /// Highlighted row inside the picker overlay.
    pub picker_sel: usize,
    /// Theme/skin pair saved when the picker opened; cancelling restores it.
    picker_origin: Option<(String, SkinKind)>,
    /// `Some` while the detail pane under the table is open.
    pub proc_detail: Option<ProcDetail>,
    /// Transient result of the last action (SIGTERM sent, refusal, …).
    notice: Option<(String, Instant)>,
    pub collapse: CollapseState,
    pub section: Section,
    pub hist_cpu: History,
    pub hist_npu: History,
    pub hist_cores: std::collections::BTreeMap<usize, History>, // per logical CPU
    pub npu_info: Option<NpuInfo>,
    pub has_npu: bool,
    pub theme: Theme,
    pub skin: SkinKind,
    pub theme_name: String,
    pub themes: Vec<String>,
    pub block_style: usize,
    pub cpu_model: String,
    process_index_sender: Sender<Vec<DevicePath>>,
}

#[derive(Clone, Debug)]
pub struct NpuInfo {
    pub name: String,
    pub bdf: String,
    pub fw_version: Option<String>,
    pub fdinfo_supported: bool,
}

struct DiscoveredDevices {
    gpus: Vec<GpuDevice>,
    process_device_paths: Vec<DevicePath>,
    npu_info: Option<NpuInfo>,
}

impl App {
    pub fn init() -> Self {
        let DiscoveredDevices {
            gpus,
            process_device_paths,
            npu_info,
        } = discover_devices();
        Self::new(
            gpus,
            npu_info,
            spawn_process_index_thread(process_device_paths),
            CollapseState::load(),
        )
    }

    /// Test-only twin of [`Self::init`] that skips hardware discovery so the
    /// suite also passes on machines (or CI runners) without an amdgpu device.
    #[cfg(test)]
    pub(crate) fn init_without_hardware() -> Self {
        Self::new(
            Vec::new(),
            None,
            spawn_process_index_thread(Vec::new()),
            CollapseState::default(),
        )
    }

    fn new(
        gpus: Vec<GpuDevice>,
        npu_info: Option<NpuInfo>,
        process_index_sender: Sender<Vec<DevicePath>>,
        collapse: CollapseState,
    ) -> Self {
        let has_npu = npu_info.is_some();
        let theme_name = if collapse.theme.is_empty() {
            DEFAULT_THEME.to_string()
        } else {
            collapse.theme.clone()
        };
        let skin = SkinKind::from_id(&collapse.skin).unwrap_or(SkinKind::Classic);
        let theme = Theme::load(&theme_name);
        let block_style = collapse.block_style % crate::gauge::BLOCK_STYLES.len();
        let proc_sort = SortKey::from_id(&collapse.proc_sort);
        let proc_all = collapse.proc_all;

        Self {
            gpus,
            cpu: CpuSampler::default(),
            mem: SystemMem::default(),
            proc_rows: Vec::new(),
            proc_cpu: ProcessCpuSampler::default(),
            proc_snapshot: Vec::new(),
            proc_sort,
            proc_all,
            proc_state: TableState::default(),
            view: Default::default(),
            disk: Default::default(),
            paused: false,
            help: false,
            kill_prompt: None,
            picker: None,
            picker_sel: 0,
            picker_origin: None,
            proc_detail: None,
            notice: None,
            collapse,
            section: Section::Gpu,
            hist_cpu: History::new(HISTORY_CAPACITY),
            hist_npu: History::new(HISTORY_CAPACITY),
            hist_cores: Default::default(),
            npu_info,
            has_npu,
            skin,
            theme,
            theme_name,
            themes: Theme::list_available(),
            block_style,
            cpu_model: cpu_model(),
            process_index_sender,
        }
    }

    pub fn refresh_devices(&mut self) {
        let DiscoveredDevices {
            gpus,
            process_device_paths,
            npu_info,
        } = discover_devices();
        let previous_gpus = std::mem::take(&mut self.gpus);

        self.gpus = pair_by_key(
            gpus,
            previous_gpus,
            |gpu| {
                let device = &gpu.device_path;
                (device.pci, device.device_id, device.revision_id)
            },
            |gpu| {
                let device = &gpu.device_path;
                (device.pci, device.device_id, device.revision_id)
            },
        )
        .into_iter()
        .map(|(mut refreshed, previous)| {
            if let Some(previous) = previous {
                refreshed.hist_gpu = previous.hist_gpu;
                refreshed.hist_mem = previous.hist_mem;
            }
            refreshed
        })
        .collect();

        if !same_npu_device(self.npu_info.as_ref(), npu_info.as_ref()) {
            self.hist_npu = History::new(HISTORY_CAPACITY);
        }
        self.npu_info = npu_info;
        self.has_npu = self.npu_info.is_some();
        let _ = self.process_index_sender.send(process_device_paths);
    }

    /// Open the S/T picker overlay on the currently selected entry.
    pub fn open_picker(&mut self, kind: PickerKind) {
        if self.picker.is_none() {
            self.picker_origin = Some((self.theme_name.clone(), self.skin));
        }
        self.picker_sel = match kind {
            PickerKind::Theme => self
                .themes
                .iter()
                .position(|t| t == &self.theme_name)
                .unwrap_or(0),
            PickerKind::Skin => SkinKind::ALL
                .iter()
                .position(|skin| *skin == self.skin)
                .unwrap_or(0),
        };
        self.picker = Some(kind);
    }

    /// Move the picker highlight with wrap-around at both ends.
    pub fn picker_move(&mut self, delta: isize) {
        let len = match self.picker {
            Some(PickerKind::Theme) => self.themes.len(),
            Some(PickerKind::Skin) => SkinKind::ALL.len(),
            None => return,
        };
        if len == 0 {
            return;
        }
        let len = len as isize;
        self.picker_sel = (self.picker_sel as isize + delta).rem_euclid(len) as usize;
        self.preview_picker();
    }

    /// Render the highlighted entry immediately so the picker doubles as a
    /// live preview; only [`Self::picker_confirm`] persists the result.
    fn preview_picker(&mut self) {
        match self.picker {
            Some(PickerKind::Theme) => {
                if let Some(name) = self.themes.get(self.picker_sel).cloned() {
                    self.theme_name = name.clone();
                    self.theme = Theme::load(&name);
                }
            }
            Some(PickerKind::Skin) => {
                if let Some(&skin) = SkinKind::ALL.get(self.picker_sel) {
                    self.apply_skin(skin);
                }
            }
            None => {}
        }
    }

    /// Commit the previewed picker entry and persist it.
    pub fn picker_confirm(&mut self) -> std::io::Result<()> {
        if self.picker.is_some() {
            self.collapse.theme = self.theme_name.clone();
            self.save_state()?;
        }
        self.picker = None;
        self.picker_origin = None;
        Ok(())
    }

    /// Close the picker without writing state: theme and skin return to the
    /// pair that was active when it opened.
    pub fn picker_cancel(&mut self) {
        if let Some((name, skin)) = self.picker_origin.take() {
            self.theme_name = name.clone();
            self.skin = skin;
            self.theme = Theme::load(&self.theme_name);
            self.collapse.theme = name;
            self.collapse.skin = self.skin.id().to_string();
        }
        self.picker = None;
    }

    /// Theme/skin pair active when the picker opened; `None` while closed.
    pub fn picker_origin_entry(&self) -> Option<(&str, SkinKind)> {
        self.picker_origin
            .as_ref()
            .map(|(name, skin)| (name.as_str(), *skin))
    }

    /// Cycle presentation strategies without changing collection or input state.
    pub fn cycle_skin(&mut self, forward: bool) -> std::io::Result<()> {
        self.apply_skin(self.skin.next(forward));
        self.save_state()
    }

    pub fn apply_skin(&mut self, skin: SkinKind) {
        self.skin = skin;
        self.collapse.skin = skin.id().to_string();
        // A skin brings its intended palette; theme cycling remains independent.
        self.theme_name = skin.default_theme().to_string();
        self.theme = Theme::load(&self.theme_name);
        self.collapse.theme = self.theme_name.clone();
    }

    pub fn skin_name(&self) -> &'static str {
        self.skin.label()
    }

    pub fn cycle_theme(&mut self, forward: bool) -> std::io::Result<()> {
        if self.themes.is_empty() {
            return Ok(());
        }
        let idx = self
            .themes
            .iter()
            .position(|t| t == &self.theme_name)
            .unwrap_or(0);
        let len = self.themes.len();
        let next = if forward {
            (idx + 1) % len
        } else {
            (idx + len - 1) % len
        };
        self.theme_name = self.themes[next].clone();
        self.theme = Theme::load(&self.theme_name);
        self.collapse.theme = self.theme_name.clone();
        self.save_state()
    }

    pub fn cycle_block(&mut self, forward: bool) -> std::io::Result<()> {
        let len = crate::gauge::BLOCK_STYLES.len();
        self.block_style = if forward {
            (self.block_style + 1) % len
        } else {
            (self.block_style + len - 1) % len
        };
        self.collapse.block_style = self.block_style;
        self.save_state()
    }

    pub fn block_style_name(&self) -> &'static str {
        crate::gauge::block_style(self.block_style).name
    }

    pub fn active_apps(&self) -> impl Iterator<Item = &AppAmdgpuTop> {
        self.gpus.iter().filter_map(|gpu| gpu.app.as_ref())
    }

    pub fn sample(&mut self, interval: Duration) {
        let mut device_activated = false;
        for gpu in &mut self.gpus {
            device_activated |= gpu.try_activate();
            if let Some(app) = gpu.app.as_mut() {
                app.update(interval);
            }
        }
        send_process_targets_after_activation(&self.process_index_sender, device_activated, || {
            process_device_paths(&self.gpus)
        });
        self.sample_processes(interval);
        self.cpu.tick();
        self.mem.tick();
        self.disk.tick();

        if let Some(percent) = self.cpu.cpu_percent {
            self.hist_cpu.push(percent.round() as u64);
        }
        self.hist_cores.retain(|id, _| {
            self.cpu
                .cores
                .binary_search_by_key(id, |core| core.id)
                .is_ok()
        });
        for core in &self.cpu.cores {
            let history = self
                .hist_cores
                .entry(core.id)
                .or_insert_with(|| History::new(HISTORY_CAPACITY));
            if let Some(percent) = core.percent {
                history.push(percent.round() as u64);
            }
        }

        // GPU / MEM history per device. Leave sleeping-device histories
        // untouched so sleep is not misrepresented as measured zero activity.
        for gpu in &mut self.gpus {
            if gpu.is_sleeping() {
                continue;
            }
            if let Some(app) = gpu.app.as_ref() {
                if let Some(gfx) = app.stat.activity.gfx {
                    gpu.hist_gpu.push(u64::from(gfx));
                }
                let memory = gpu_mem_info(app);
                if memory.total_bytes > 0 {
                    gpu.hist_mem.push(memory.percent.round() as u64);
                }
            }
        }

        // NPU aggregate (sum of per-context npu%, clamped)
        let npu_sum = self
            .active_apps()
            .flat_map(|app| &app.stat.xdna_fdinfo.proc_usage)
            .map(|process| process.usage.npu.max(0))
            .sum::<i64>();
        self.hist_npu.push(npu_sum.clamp(0, 100) as u64);
    }

    fn sample_processes(&mut self, interval: Duration) {
        let mut gpu_map: HashMap<i32, GpuProc> = HashMap::new();
        for (gpu_index, gpu) in self.gpus.iter().enumerate() {
            let Some(app) = gpu.app.as_ref() else {
                continue;
            };
            for usage in &app.stat.fdinfo.proc_usage {
                let entry = GpuProc {
                    engine_gap: usage.is_kfd_process || usage.ids_count == 0,
                    gpu_index,
                    vram_kb: usage.usage.vram_usage,
                    gtt_kb: usage.usage.gtt_usage,
                    gfx: usage.usage.gfx,
                    compute: usage.usage.compute,
                    dma: usage.usage.dma,
                };
                gpu_map
                    .entry(usage.pid)
                    .and_modify(|existing| existing.absorb(&entry))
                    .or_insert(entry);
            }
        }

        let rows = processes::collect(&mut self.proc_cpu, &gpu_map, interval);
        self.proc_snapshot = rows;
        self.rebuild_proc_view();
    }

    /// Derive the visible table from the last `/proc` snapshot. The filter is a
    /// pure view on top of it, so `a` does not need a second read of `/proc`
    /// whose CPU delta would cover a fraction of the sampling interval.
    fn rebuild_proc_view(&mut self) {
        // Read commands only while searching; paused snapshots are refreshed
        // from live procfs without changing CPU baselines.
        let capture = self.view.editing || !self.view.query.is_empty();
        if capture != self.proc_cpu.capture_commands {
            self.proc_cpu.capture_commands = capture;
            for row in &mut self.proc_snapshot {
                if !capture {
                    row.command.clear();
                } else if row.command.is_empty()
                    && let Some(start) = row.start_ticks
                    && live_start(row.pid) == Some(start)
                {
                    row.command = processes::read_command(std::path::Path::new("/proc"), row.pid);
                }
            }
        }
        self.proc_rows = self
            .view
            .build(&self.proc_snapshot, !self.proc_all, self.proc_sort);
        let index = match self.view.locate(&self.proc_rows) {
            Ok(index) => index.unwrap_or(0),
            Err(message) => {
                self.proc_detail = None;
                self.set_notice(message);
                0
            }
        };
        self.proc_state
            .select((!self.proc_rows.is_empty()).then_some(index));
        self.sync_proc_detail();
    }

    fn reset_view(&mut self) {
        self.proc_detail = None;
        self.view.release();
        self.rebuild_proc_view();
    }

    pub fn update_query(&mut self) {
        self.section = Section::Processes;
        self.collapse.processes = false;
        self.reset_view();
    }

    pub fn toggle_groups(&mut self) {
        self.view.grouped = !self.view.grouped;
        self.update_query();
    }

    pub fn toggle_group(&mut self) -> bool {
        let Some(index) = self.proc_state.selected() else {
            return false;
        };
        let Some(row) = self.proc_rows.get(index) else {
            return false;
        };
        if !self.view.toggle_group(index, row) {
            return false;
        }
        self.proc_detail = None;
        self.rebuild_proc_view();
        true
    }

    fn follow_selection(&mut self) {
        if let Some(index) = self.proc_state.selected()
            && let Some(row) = self.proc_rows.get(index)
        {
            self.view.follow(index, row);
        }
    }

    pub fn toggle_follow(&mut self) {
        if self.view.following() {
            self.reset_view();
        } else {
            self.follow_selection();
            if !self.view.following() {
                self.set_notice("Cannot follow: process identity unavailable".into());
            }
        }
    }

    fn persist_proc_prefs(&mut self) {
        self.collapse.proc_sort = self
            .proc_sort
            .map(|key| key.id().to_string())
            .unwrap_or_default();
        self.collapse.proc_all = self.proc_all;
    }

    /// Right arrow: move the column cursor right and sort that column
    /// biggest-first. From "no sort" the cursor enters the cycle at TOTAL and
    /// wraps around after the last column.
    pub fn proc_sort_right(&mut self) {
        self.set_proc_sort(match self.proc_sort {
            None => SortKey::Total,
            Some(key) => key.next_column(),
        });
    }

    /// Left arrow: same ring, walked backwards. From "no sort" it also enters
    /// at TOTAL, then wraps to the last column.
    pub fn proc_sort_left(&mut self) {
        self.set_proc_sort(match self.proc_sort {
            None => SortKey::Total,
            Some(key) => key.prev_column(),
        });
    }

    pub fn set_proc_sort(&mut self, key: SortKey) {
        self.proc_sort = Some(key);
        self.rebuild_proc_view();
        self.persist_proc_prefs();
    }

    /// Esc closes the detail pane when it is open.
    pub fn close_proc_detail(&mut self) -> bool {
        self.proc_detail.take().is_some()
    }

    /// Esc unwinds one layer per press: detail pane, then column sort.
    /// Returns false when there is nothing left to dismiss (so Esc can quit).
    pub fn dismiss_top_layer(&mut self) -> bool {
        if self.close_proc_detail() {
            return true;
        }
        if !self.view.query.is_empty() {
            self.view.query.clear();
            self.reset_view();
            return true;
        }
        if self.view.following() {
            self.reset_view();
            return true;
        }
        self.cancel_proc_sort()
    }

    /// Esc: drop the column sort and return to the PID-ordered view.
    /// Returns false when there was nothing to cancel (so Esc can still quit).
    pub fn cancel_proc_sort(&mut self) -> bool {
        if self.proc_sort.is_none() {
            return false;
        }
        self.proc_sort = None;
        self.reset_view();
        self.persist_proc_prefs();
        true
    }

    /// `a`: every process vs. GPU clients only.
    pub fn toggle_proc_filter(&mut self) {
        self.proc_all = !self.proc_all;
        self.reset_view();
        self.persist_proc_prefs();
    }

    pub fn proc_scroll(&mut self, delta: isize) {
        if self.proc_rows.is_empty() {
            self.proc_state.select(None);
            return;
        }
        let last = (self.proc_rows.len() - 1) as isize;
        let current = self.proc_state.selected().unwrap_or(0) as isize;
        self.proc_state
            .select(Some((current + delta).clamp(0, last) as usize));
        self.follow_selection();
        self.sync_proc_detail();
    }

    pub fn proc_select_edge(&mut self, last: bool) {
        if self.proc_rows.is_empty() {
            self.proc_state.select(None);
            return;
        }
        let index = if last { self.proc_rows.len() - 1 } else { 0 };
        self.proc_state.select(Some(index));
        self.follow_selection();
        self.sync_proc_detail();
    }

    /// GPU memory that cannot be attributed to a readable process, summed over
    /// every device (VRAM + GTT).
    pub fn gpu_unattributed_bytes(&self) -> u64 {
        let mut system_used = 0u64;
        let mut attributed_kib = 0u64;
        for gpu in &self.gpus {
            let Some(app) = gpu.app.as_ref() else {
                continue;
            };
            let usage = &app.stat.vram_usage.0;
            system_used += usage.vram.heap_usage + usage.gtt.heap_usage;
            for process in &app.stat.fdinfo.proc_usage {
                attributed_kib += process.usage.vram_usage + process.usage.gtt_usage;
            }
        }
        unattributed_gpu_bytes(system_used, attributed_kib)
    }

    /// Row currently under the cursor.
    pub fn selected_proc(&self) -> Option<&ProcRow> {
        self.proc_state
            .selected()
            .and_then(|index| self.proc_rows.get(index))
            .filter(|row| row.pid > 0)
    }

    /// `d`: show / hide the detail pane for the selected process.
    pub fn toggle_proc_detail(&mut self) {
        if self.proc_detail.is_some() {
            self.proc_detail = None;
            return;
        }
        if self.selected_proc().is_none() {
            self.set_notice("Select an individual process (Enter expands a group)".into());
            return;
        }
        self.follow_selection();
        self.read_selected_detail();
    }

    /// Re-read the detail pane for whatever row is selected now.
    fn sync_proc_detail(&mut self) {
        if self.proc_detail.is_none() {
            return;
        }
        self.read_selected_detail();
    }

    fn read_selected_detail(&mut self) {
        self.proc_detail = self.selected_proc().and_then(|row| {
            let start = row.start_ticks?;
            let detail = processes::collect_detail(row.pid)?;
            (live_start(row.pid) == Some(start)).then_some(detail)
        });
        if self.proc_detail.is_none() {
            self.set_notice("Process changed or details unavailable".into());
        }
    }

    /// `x`: open the confirmation dialog for the selected process.
    pub fn request_kill(&mut self) {
        let Some(row) = self.selected_proc() else {
            self.set_notice("no process selected".to_string());
            return;
        };
        let Some(start_ticks) = row
            .start_ticks
            .filter(|start| live_start(row.pid) == Some(*start))
        else {
            self.set_notice("Process changed or no longer readable".into());
            return;
        };
        let unit = processes::cgroup_info(row.pid);
        let target = KillTarget {
            start_ticks,
            pid: row.pid,
            name: row.name.clone(),
            total_kb: row.total_kb(),
            mem_kb: row.mem_kb,
            swap_kb: row.swap_kb,
            unit: unit.may_restart().then_some(unit.unit),
        };
        match kill::check_target(row.pid, row.uid, kill::effective_uid(), kill::self_pid()) {
            Ok(()) => self.kill_prompt = Some(target),
            Err(refusal) => self.set_notice(format!("{refusal}: {}", target.name)),
        }
    }

    /// `y` / Enter in the dialog: send SIGTERM (never SIGKILL).
    pub fn confirm_kill(&mut self) {
        let Some(target) = self.kill_prompt.take() else {
            return;
        };
        if live_start(target.pid) != Some(target.start_ticks) {
            self.set_notice("Process changed; signal cancelled".into());
            return;
        }
        let message = match kill::send_sigterm(target.pid) {
            Ok(()) => format!("SIGTERM sent to {} ({})", target.name, target.pid),
            Err(error) => format!(
                "{}: {} ({})",
                kill::describe_error(&error),
                target.name,
                target.pid
            ),
        };
        self.set_notice(message);
    }

    /// `n` / Esc / q in the dialog.
    pub fn cancel_kill(&mut self) {
        self.kill_prompt = None;
    }

    fn set_notice(&mut self, message: String) {
        self.notice = Some((message, Instant::now()));
    }

    /// Fresh status message for the panel title, if it has not expired yet.
    pub fn notice(&self) -> Option<&str> {
        self.notice
            .as_ref()
            .and_then(|(message, at)| (at.elapsed() < NOTICE_TTL).then_some(message.as_str()))
    }

    pub fn save_state(&self) -> std::io::Result<()> {
        self.collapse.save()
    }

    pub fn next_section(&mut self) {
        let order: &[Section] = if self.has_npu {
            &Section::ALL
        } else {
            &[Section::Cpu, Section::Gpu, Section::Processes]
        };
        let idx = order.iter().position(|&s| s == self.section).unwrap_or(0);
        self.section = order[(idx + 1) % order.len()];
    }

    pub fn prev_section(&mut self) {
        let order: &[Section] = if self.has_npu {
            &Section::ALL
        } else {
            &[Section::Cpu, Section::Gpu, Section::Processes]
        };
        let idx = order.iter().position(|&s| s == self.section).unwrap_or(0);
        self.section = order[(idx + order.len() - 1) % order.len()];
    }

    pub fn toggle_collapse(&mut self) -> std::io::Result<()> {
        match self.section {
            Section::Cpu => self.collapse.cpu = !self.collapse.cpu,
            Section::Gpu => self.collapse.gpu = !self.collapse.gpu,
            Section::Npu => {
                self.collapse.npu_expanded = self.is_collapsed(Section::Npu);
                self.collapse.npu = !self.collapse.npu_expanded;
            }
            Section::Processes => self.collapse.processes = !self.collapse.processes,
        }
        self.save_state()
    }

    pub fn is_collapsed(&self, s: Section) -> bool {
        match s {
            Section::Cpu => self.collapse.cpu,
            Section::Gpu => self.collapse.gpu,
            Section::Npu => {
                self.collapse.npu || (!self.collapse.npu_expanded && self.hist_npu.latest() == 0)
            }
            Section::Processes => self.collapse.processes,
        }
    }
}

fn live_start(pid: i32) -> Option<u64> {
    processes::parse_cpu_ticks(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
        .map(|ticks| ticks.start_ticks)
}

fn discover_devices() -> DiscoveredDevices {
    let mut device_paths = DevicePath::get_device_path_list();
    // libamdgpu_top discovers devices through read_dir(), whose order is
    // unspecified. PCI order is deterministic and matches the physical
    // ordering used by ROCm's system-management tools.
    device_paths.sort_by_key(|device| {
        let pci = device.pci;
        (pci.domain, pci.bus, pci.dev, pci.func)
    });
    for device_path in &mut device_paths {
        device_path.fill_amdgpu_device_name();
    }

    // Initialize only devices that are already awake. The backend's
    // suspended-list helper wakes one device when every GPU is asleep,
    // which is undesirable for a system monitor.
    let active_apps: Vec<AppAmdgpuTop> = device_paths
        .iter()
        .filter(|device_path| device_path.check_if_device_is_active())
        .filter_map(|device_path| {
            let amdgpu_device = device_path.init().ok()?;
            AppAmdgpuTop::new(amdgpu_device, device_path.clone(), &AppOption::default())
        })
        .collect();
    let npu_info = detect_npu(&active_apps);
    let gpus = pair_by_key(
        device_paths,
        active_apps,
        |device_path| device_path.pci,
        |app| app.device_path.pci,
    )
    .into_iter()
    .map(|(device_path, app)| GpuDevice::new(device_path, app))
    .collect::<Vec<_>>();

    let process_device_paths = process_device_paths(&gpus);

    DiscoveredDevices {
        gpus,
        process_device_paths,
        npu_info,
    }
}

fn process_device_paths(gpus: &[GpuDevice]) -> Vec<DevicePath> {
    let mut device_paths = Vec::with_capacity(gpus.len() * 2);
    device_paths.extend(gpus.iter().map(|gpu| gpu.device_path.clone()));
    device_paths.extend(
        gpus.iter()
            .filter_map(|gpu| gpu.app.as_ref()?.xdna_device_path.clone()),
    );
    device_paths
}

fn send_process_targets_after_activation<T>(
    sender: &Sender<T>,
    device_activated: bool,
    targets: impl FnOnce() -> T,
) {
    if device_activated {
        let _ = sender.send(targets());
    }
}

// Keep one process-index worker for the application's lifetime, but let device
// activation or manual refresh replace its targets. This avoids leaking a
// permanent backend worker whenever the target set changes.
fn spawn_process_index_thread(initial_device_paths: Vec<DevicePath>) -> Sender<Vec<DevicePath>> {
    let (sender, receiver) = mpsc::channel();

    std::thread::spawn(move || {
        let mut device_paths = initial_device_paths;
        let mut index = Vec::new();
        let interval = Duration::from_secs(PROCESS_INDEX_REFRESH_SECS);

        loop {
            if !device_paths.is_empty() {
                let all_processes = stat::get_process_list();

                for device_path in &device_paths {
                    let paths: &[&PathBuf] = if device_path.is_amdgpu() {
                        &[&device_path.render, &device_path.card]
                    } else {
                        &[&device_path.accel]
                    };
                    stat::update_index_by_all_proc(&mut index, paths, &all_processes);

                    if let Ok(mut current_index) = device_path.arc_proc_index.lock() {
                        current_index.clone_from(&index);
                    }
                }
            }

            match receiver.recv_timeout(interval) {
                Ok(refreshed_device_paths) => {
                    device_paths = refreshed_device_paths;
                    while let Ok(newer_device_paths) = receiver.try_recv() {
                        device_paths = newer_device_paths;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });

    sender
}

fn pair_by_key<L, R, K: PartialEq>(
    left: Vec<L>,
    mut right: Vec<R>,
    left_key: impl Fn(&L) -> K,
    right_key: impl Fn(&R) -> K,
) -> Vec<(L, Option<R>)> {
    left.into_iter()
        .map(|left_item| {
            let key = left_key(&left_item);
            let right_item = right
                .iter()
                .position(|right_item| right_key(right_item) == key)
                .map(|position| right.remove(position));
            (left_item, right_item)
        })
        .collect()
}

fn same_npu_device(previous: Option<&NpuInfo>, refreshed: Option<&NpuInfo>) -> bool {
    match (previous, refreshed) {
        (Some(previous), Some(refreshed)) => {
            previous.bdf == refreshed.bdf && previous.name == refreshed.name
        }
        (None, None) => true,
        _ => false,
    }
}

fn activate_if_awake<T>(
    app: &mut Option<T>,
    is_awake: bool,
    initialize: impl FnOnce() -> Option<T>,
) -> bool {
    if app.is_some() || !is_awake {
        return false;
    }

    *app = initialize();
    app.is_some()
}

fn detect_npu(apps: &[AppAmdgpuTop]) -> Option<NpuInfo> {
    if let Some(info) = apps.iter().find_map(|app| {
        app.xdna_device_path.as_ref().map(|device_path| {
            NpuInfo::from_device_path(device_path, app.xdna_fw_version.clone(), true)
        })
    }) {
        return Some(info);
    }

    detect_npu_from_sysfs()
}

impl NpuInfo {
    fn from_device_path(
        device_path: &DevicePath,
        fw_version: Option<String>,
        fdinfo_supported: bool,
    ) -> Self {
        let name = if device_path.device_name.trim().is_empty() {
            read_trim(device_path.sysfs_path.join("vbnv")).unwrap_or_else(|| "XDNA NPU".to_string())
        } else {
            device_path.device_name.clone()
        };
        let fw_version = fw_version.or_else(|| device_path.get_xdna_fw_version().ok());

        Self {
            name,
            bdf: device_path.pci.to_string(),
            fw_version,
            fdinfo_supported,
        }
    }
}

fn detect_npu_from_sysfs() -> Option<NpuInfo> {
    let entries = fs::read_dir("/sys/class/accel").ok()?;

    for entry in entries.flatten() {
        let accel_name = entry.file_name();
        let accel_path = PathBuf::from("/dev/accel").join(&accel_name);
        let Ok(sysfs_path) = fs::canonicalize(entry.path().join("device")) else {
            continue;
        };

        // AMD XDNA accel devices expose these attributes via amdxdna. This is a
        // presence check only; fdinfo telemetry is optional and may be missing on
        // newer kernels even when the NPU itself is usable.
        if !(sysfs_path.join("device_type").exists() && sysfs_path.join("vbnv").exists()) {
            continue;
        }

        let name = read_trim(sysfs_path.join("vbnv")).unwrap_or_else(|| "XDNA NPU".to_string());
        let bdf = sysfs_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("unknown")
            .to_string();
        let fw_version = read_trim(sysfs_path.join("fw_version"));
        let fdinfo_supported = fdinfo_has_drm_driver(&accel_path);

        return Some(NpuInfo {
            name,
            bdf,
            fw_version,
            fdinfo_supported,
        });
    }

    None
}

fn read_trim(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn fdinfo_has_drm_driver(accel_path: &Path) -> bool {
    let Ok(file) = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(accel_path)
    else {
        return false;
    };
    let fd = file.as_raw_fd();

    fs::read_to_string(format!("/proc/self/fdinfo/{fd}"))
        .is_ok_and(|s| s.lines().any(|line| line.starts_with("drm-driver")))
}

/// APU-aware memory usage. APUs use the GTT (system RAM) pool; discrete GPUs
/// use VRAM.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MemInfo {
    pub percent: f64,
    pub used_bytes: u64,
    pub total_bytes: u64,
}

/// GPU memory the kernel reports for a device minus what per-process fdinfo
/// accounts for. A large remainder means a holder is not readable at this
/// privilege level: root processes (including containers) do not expose
/// `/proc/<pid>/fdinfo`, so their GTT/VRAM cannot be attributed.
pub fn unattributed_gpu_bytes(system_used_bytes: u64, attributed_kib: u64) -> u64 {
    system_used_bytes.saturating_sub(attributed_kib.saturating_mul(1024))
}

/// heap_usage includes kernel allocations. usable_heap_size may exclude them
/// and can be smaller than current usage on APUs.
pub fn gpu_pool(heap: &libamdgpu_top::AMDGPU::drm_amdgpu_heap_info) -> (u64, u64) {
    (heap.heap_usage, heap.total_heap_size)
}

pub fn gpu_mem_info(app: &AppAmdgpuTop) -> MemInfo {
    let usage = &app.stat.vram_usage.0;
    memory_info(
        app.device_info.is_apu,
        gpu_pool(&usage.vram),
        gpu_pool(&usage.gtt),
    )
}

fn memory_info(is_apu: bool, vram: (u64, u64), gtt: (u64, u64)) -> MemInfo {
    let (used_bytes, total_bytes) = if is_apu { gtt } else { vram };
    let percent = if total_bytes == 0 {
        0.0
    } else {
        (used_bytes as f64 / total_bytes as f64 * 100.0).clamp(0.0, 100.0)
    };
    MemInfo {
        percent,
        used_bytes,
        total_bytes,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, TryRecvError};

    use super::{
        NpuInfo, activate_if_awake, memory_info, pair_by_key, same_npu_device,
        send_process_targets_after_activation,
    };

    #[test]
    fn device_merge_retains_sleeping_gpus_in_discovery_order() {
        let devices = vec![1, 2, 3];
        let active = vec![(3, "gpu3"), (1, "gpu1")];

        let merged = pair_by_key(devices, active, |device| *device, |app| app.0);

        assert_eq!(
            merged,
            vec![(1, Some((1, "gpu1"))), (2, None), (3, Some((3, "gpu3"))),]
        );
    }

    #[test]
    fn device_refresh_preserves_state_only_for_the_same_hardware() {
        let discovered = vec![(1, 10, 1), (2, 20, 1), (3, 30, 1), (4, 40, 1)];
        let previous = vec![
            (1, 10, 1, "gpu1-history"),
            (2, 99, 1, "different-device"),
            (3, 30, 2, "different-revision"),
            (5, 50, 1, "removed"),
        ];

        let paired = pair_by_key(
            discovered,
            previous,
            |device| (device.0, device.1, device.2),
            |device| (device.0, device.1, device.2),
        );

        assert_eq!(
            paired,
            vec![
                ((1, 10, 1), Some((1, 10, 1, "gpu1-history"))),
                ((2, 20, 1), None),
                ((3, 30, 1), None),
                ((4, 40, 1), None),
            ]
        );
    }

    #[test]
    fn workflow_keeps_pid_not_rank_and_rejects_pid_reuse() {
        let mut app = fixture();
        app.proc_snapshot = vec![row(10, "app", 50), row(11, "worker", 20)];
        app.rebuild_proc_view();
        app.proc_scroll(1);
        app.proc_snapshot[1].mem_kb = 80;
        app.rebuild_proc_view();
        assert_eq!(app.selected_proc().unwrap().pid, 11);
        assert_eq!(app.proc_state.selected(), Some(0));
        app.proc_snapshot[1].start_ticks = Some(9999);
        app.rebuild_proc_view();
        assert!(app.notice().unwrap().contains("11"));
        assert!(!app.view.following());
    }

    fn fixture() -> super::App {
        super::App::new(vec![], None, mpsc::channel().0, Default::default())
    }

    fn row(pid: i32, name: &str, mem_kb: u64) -> super::ProcRow {
        super::ProcRow {
            pid,
            name: name.into(),
            mem_kb,
            start_ticks: Some(pid as u64),
            ..Default::default()
        }
    }

    #[test]
    fn workflow_stale_snapshot_cannot_open_confirmation() {
        let mut app = fixture();
        let mut row = row(super::kill::self_pid(), "old", 100);
        row.start_ticks = Some(u64::MAX);
        app.proc_snapshot = vec![row];
        app.rebuild_proc_view();
        app.request_kill();
        assert!(app.kill_prompt.is_none());
        assert!(app.notice().unwrap().contains("changed"));
    }

    #[test]
    fn workflow_group_headers_never_target_a_process() {
        let mut app = fixture();
        app.proc_snapshot = vec![
            row(10, "python", 80),
            row(11, "python", 60),
            row(12, "other", 3),
        ];
        app.toggle_groups();
        assert_eq!(app.proc_rows.len(), 2);
        assert!(app.selected_proc().is_none());
        app.request_kill();
        assert!(app.kill_prompt.is_none());
        app.toggle_proc_detail();
        assert!(app.proc_detail.is_none());
        app.toggle_group();
        assert_eq!(app.proc_rows.len(), 4);
        app.proc_scroll(1);
        assert_eq!(app.selected_proc().unwrap().pid, 10);
        app.toggle_group();
        assert_eq!(app.proc_rows.len(), 2);
    }

    #[test]
    fn workflow_detail_prioritizes_memory_and_command() {
        let detail = super::ProcDetail {
            pss_kb: Some(2048),
            cmd: "python model.py".into(),
            ..Default::default()
        };
        let mut app = fixture();
        app.proc_rows.push(row(123, "python", 2048));
        app.proc_detail = Some(detail);
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        t.draw(|frame| crate::ui::draw(frame, &mut app)).unwrap();
        let rows: Vec<_> = t
            .backend()
            .buffer()
            .content
            .chunks(80)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect();
        let title = rows
            .iter()
            .position(|line| line.contains("detail ·"))
            .unwrap();
        assert!(rows[title + 1].contains("PSS 2M"));
        assert!(rows[title + 2].contains("python model.py"));
    }

    #[test]
    fn workflow_render_modes_even_in_compact_windows() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = fixture();
        app.apply_skin(super::SkinKind::Compact);
        app.proc_snapshot = vec![row(123, "python", 100), row(456, "python", 200)];
        app.toggle_groups();
        app.paused = true;
        for (w, h) in [(80, 24), (120, 32), (206, 56)] {
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            for mode in ["groups", "search", "help"] {
                app.help = mode == "help";
                app.view.editing = mode == "search";
                term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
                let text = term
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .map(|c| c.symbol())
                    .collect::<String>();
                let expected = match mode {
                    "help" => "Keyboard",
                    "search" => "Search",
                    _ => "PAUSED",
                };
                assert!(text.contains(expected), "missing {expected} at {w}x{h}");
                if mode == "groups" {
                    assert!(
                        text.contains("python") && text.contains("RSS") && text.contains("CPU%")
                    );
                }
            }
        }
    }

    #[test]
    fn ui_strategies_switch_without_touching_data_and_render_at_every_size() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = fixture();
        assert_eq!(app.skin, super::SkinKind::Classic);
        app.proc_snapshot = vec![row(123, "python", 2048)];
        app.rebuild_proc_view();
        for kind in super::SkinKind::ALL {
            app.apply_skin(kind);
            assert_eq!(app.skin_name(), kind.label());
            assert_eq!(app.theme_name, kind.default_theme());
            assert_eq!(app.proc_rows[0].pid, 123);
            for (w, h) in [(80, 24), (120, 32), (206, 56)] {
                let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
                term.draw(|frame| crate::ui::draw(frame, &mut app)).unwrap();
            }
        }
    }

    #[test]
    fn workflow_search_reads_commands_from_the_paused_snapshot() {
        let mut app = fixture();
        let pid = super::kill::self_pid();
        let mut current = row(pid, "test", 1);
        current.start_ticks = super::live_start(pid);
        app.proc_snapshot = vec![current];
        app.paused = true;
        crate::handle_key(
            &mut app,
            crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char('/')),
        )
        .unwrap();
        crate::handle_key(
            &mut app,
            crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char('m')),
        )
        .unwrap();
        assert!(!app.proc_snapshot[0].command.is_empty());
        assert!(app.view.query.ends_with('m'));
        crate::handle_key(
            &mut app,
            crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Esc),
        )
        .unwrap();
        app.update_query();
        assert!(app.view.query.is_empty());
        assert!(app.proc_rows[0].command.is_empty());
    }

    #[test]
    fn workflow_search_and_shortcuts_are_modal() {
        use crossterm::event::{KeyCode::*, KeyEvent, KeyModifiers};
        let mut app = fixture();
        app.proc_snapshot = vec![row(10, "python", 8), row(11, "Python", 2)];
        app.proc_snapshot[1].command = "python qX".into();
        app.rebuild_proc_view();
        let key = |app: &mut super::App, code| {
            assert!(!crate::handle_key(app, KeyEvent::new(code, KeyModifiers::NONE)).unwrap())
        };
        for code in [Char('/'), Char('q'), Char('x'), Enter] {
            key(&mut app, code);
        }
        assert_eq!(app.proc_rows.len(), 1);
        assert_eq!(app.proc_rows[0].pid, 11);
        assert!(app.kill_prompt.is_none());
        key(&mut app, Esc);
        assert_eq!(app.proc_rows.len(), 2);
        for (ch, sort) in [
            ('m', super::SortKey::Mem),
            ('c', super::SortKey::Cpu),
            ('g', super::SortKey::Gtt),
        ] {
            key(&mut app, Char(ch));
            assert_eq!(app.proc_sort, Some(sort));
        }
        key(&mut app, Char('?'));
        key(&mut app, Char('x'));
        assert!(app.kill_prompt.is_none());
        key(&mut app, Esc);
        key(&mut app, Char('p'));
        assert!(app.paused);
        key(&mut app, Char('p'));
        assert!(!app.paused);
    }

    #[test]
    fn dashboard_shows_headroom_tmpfs_and_idle_npu_without_hardware() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = super::App::new(
            vec![],
            Some(NpuInfo {
                name: "NPU Test".into(),
                bdf: "00:00".into(),
                fw_version: None,
                fdinfo_supported: true,
            }),
            std::sync::mpsc::channel().0,
            Default::default(),
        );
        app.apply_skin(super::SkinKind::Compact);
        app.mem.activity.tmp = Some((5 << 20, 62 << 20));
        app.mem.activity.shm = Some((1 << 20, 32 << 20));
        app.mem.activity.psi10 = Some(1.23);
        app.mem.activity.swap_kbps = Some((16, 0));
        app.mem.mem_avail_kb = 25 << 20;
        app.mem.mem_total_kb = 32 << 20;
        for (w, h) in [(80, 24), (120, 32), (206, 56)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            for percent in [None, Some(75.0)] {
                app.cpu.cpu_percent = percent;
                terminal
                    .draw(|frame| crate::ui::draw(frame, &mut app))
                    .unwrap();
                let text = terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .map(|c| c.symbol())
                    .collect::<String>();
                for expected in [
                    "/tmp 5.0G/62.0G",
                    "/dev/shm 1.0G/32.0G",
                    "PSI10 1.23%",
                    "16K/s",
                    "avail 25.0G",
                    "NPU  Test",
                    if percent.is_some() {
                        "idle 25%"
                    } else {
                        "sampling"
                    },
                ] {
                    assert!(text.contains(expected), "{w}x{h}: missing {expected}");
                }
            }
        }
    }

    #[test]
    fn npu_refresh_preserves_state_only_for_the_same_hardware() {
        let previous = NpuInfo {
            name: "Ryzen AI".into(),
            bdf: "0000:c4:00.1".into(),
            fw_version: Some("1".into()),
            fdinfo_supported: false,
        };
        let same_npu_new_firmware = NpuInfo {
            fw_version: Some("2".into()),
            fdinfo_supported: true,
            ..previous.clone()
        };
        let replacement = NpuInfo {
            name: "Different NPU".into(),
            ..previous.clone()
        };

        assert!(same_npu_device(
            Some(&previous),
            Some(&same_npu_new_firmware)
        ));
        assert!(!same_npu_device(Some(&previous), Some(&replacement)));
        assert!(!same_npu_device(Some(&previous), None));
        assert!(same_npu_device(None, None));
    }

    #[test]
    fn sleeping_gpu_is_initialized_only_after_it_wakes() {
        let mut app = None;
        let mut initialization_count = 0;

        assert!(!activate_if_awake(&mut app, false, || {
            initialization_count += 1;
            Some("active")
        }));
        assert_eq!(app, None);
        assert_eq!(initialization_count, 0);

        assert!(activate_if_awake(&mut app, true, || {
            initialization_count += 1;
            Some("active")
        }));
        assert_eq!(app, Some("active"));
        assert_eq!(initialization_count, 1);

        assert!(!activate_if_awake(&mut app, true, || {
            initialization_count += 1;
            Some("replacement")
        }));
        assert_eq!(app, Some("active"));
        assert_eq!(initialization_count, 1);
    }

    #[test]
    fn awake_gpu_initialization_can_be_retried_after_a_failure() {
        let mut app = None;

        assert!(!activate_if_awake(&mut app, true, || None::<&str>));
        assert_eq!(app, None);
        assert!(activate_if_awake(&mut app, true, || Some("active")));
        assert_eq!(app, Some("active"));
    }

    #[test]
    fn device_activation_replaces_process_index_targets() {
        let (sender, receiver) = mpsc::channel();
        let mut collected_targets = false;

        send_process_targets_after_activation(&sender, false, || {
            collected_targets = true;
            vec![1, 2]
        });
        assert!(!collected_targets);
        assert_eq!(receiver.try_recv(), Err(TryRecvError::Empty));

        send_process_targets_after_activation(&sender, true, || {
            collected_targets = true;
            vec![1, 2]
        });
        assert!(collected_targets);
        assert_eq!(receiver.recv().unwrap(), vec![1, 2]);
    }

    #[test]
    fn memory_info_selects_gtt_for_apus_and_vram_for_discrete_gpus() {
        let apu = memory_info(true, (10, 100), (20, 200));
        let discrete = memory_info(false, (10, 100), (20, 200));

        assert_eq!(
            (apu.used_bytes, apu.total_bytes, apu.percent),
            (20, 200, 10.0)
        );
        assert_eq!(
            (discrete.used_bytes, discrete.total_bytes, discrete.percent),
            (10, 100, 10.0)
        );
    }

    #[test]
    fn reported_gpu_usage_includes_kernel_reservations() {
        let heap = libamdgpu_top::AMDGPU::drm_amdgpu_heap_info {
            total_heap_size: 512,
            usable_heap_size: 356,
            heap_usage: 439,
            max_allocation: 0,
        };
        assert_eq!(super::gpu_pool(&heap), (439, 512));
    }

    #[test]
    fn memory_info_handles_zero_and_overcommitted_pools() {
        assert_eq!(memory_info(false, (10, 0), (0, 0)).percent, 0.0);
        assert_eq!(memory_info(false, (200, 100), (0, 0)).percent, 100.0);
    }
    #[test]
    fn gpu_unattributed_is_the_gap_between_kernel_and_fdinfo() {
        // nothing attributed: the whole device usage is a gap
        assert_eq!(super::unattributed_gpu_bytes(10 << 30, 0), 10 << 30);
        // 4 GiB reported by fdinfo (in KiB) out of 10 GiB used
        assert_eq!(super::unattributed_gpu_bytes(10 << 30, 4 << 20), 6 << 30);
        // fdinfo may slightly exceed the device counter (shared accounting)
        assert_eq!(super::unattributed_gpu_bytes(1 << 30, 2 << 20), 0);
    }

    #[test]
    fn theme_picker_opens_on_the_current_theme_and_confirms_by_selection() {
        let mut app = super::App::init_without_hardware();
        let current = app
            .themes
            .iter()
            .position(|t| t == &app.theme_name)
            .unwrap();
        app.open_picker(super::PickerKind::Theme);
        assert_eq!(app.picker, Some(super::PickerKind::Theme));
        assert_eq!(app.picker_sel, current);
        app.picker_move(1);
        app.picker_confirm().unwrap();
        assert_eq!(app.picker, None);
        let expected = app.themes[(current + 1) % app.themes.len()].clone();
        assert_eq!(app.theme_name, expected);
        assert_eq!(app.collapse.theme, expected);
        assert_eq!(
            app.theme.main_bg(),
            crate::theme::Theme::load(&expected).main_bg()
        );
    }

    #[test]
    fn picker_cancel_keeps_theme_and_skin_untouched() {
        let mut app = super::App::init_without_hardware();
        let theme_before = app.theme_name.clone();
        app.open_picker(super::PickerKind::Theme);
        app.picker_move(3);
        app.picker_cancel();
        assert_eq!(app.picker, None);
        assert_eq!(app.theme_name, theme_before);

        app.open_picker(super::PickerKind::Skin);
        app.picker_move(1);
        app.picker_cancel();
        assert_eq!(app.picker, None);
        assert_eq!(app.skin, crate::ui::SkinKind::Classic);
    }

    #[test]
    fn theme_picker_previews_on_move_and_cancel_restores_the_previous_theme() {
        let mut app = super::App::init_without_hardware();
        let name_before = app.theme_name.clone();
        let bg_before = app.theme.main_bg();
        app.open_picker(super::PickerKind::Theme);
        app.picker_move(1);
        let preview = app.themes[app.picker_sel].clone();
        assert_eq!(app.theme_name, preview, "move must preview live");
        assert_eq!(
            app.theme.main_bg(),
            crate::theme::Theme::load(&preview).main_bg()
        );
        app.picker_cancel();
        assert_eq!(app.theme_name, name_before);
        assert_eq!(app.theme.main_bg(), bg_before);
    }

    #[test]
    fn skin_picker_previews_on_move_and_cancel_restores_the_previous_skin() {
        let mut app = super::App::init_without_hardware();
        app.open_picker(super::PickerKind::Skin);
        app.picker_move(1);
        let preview = crate::ui::SkinKind::ALL[app.picker_sel];
        assert_eq!(app.skin, preview, "move must preview live");
        app.picker_cancel();
        assert_eq!(app.skin, crate::ui::SkinKind::Classic);
    }

    #[test]
    fn skin_picker_confirms_the_selected_skin() {
        let mut app = super::App::init_without_hardware();
        let idx = crate::ui::SkinKind::ALL
            .iter()
            .position(|skin| *skin == app.skin)
            .unwrap();
        app.open_picker(super::PickerKind::Skin);
        assert_eq!(app.picker_sel, idx);
        app.picker_move(1);
        app.picker_confirm().unwrap();
        let expected = crate::ui::SkinKind::ALL[(idx + 1) % crate::ui::SkinKind::ALL.len()];
        assert_eq!(app.skin, expected);
        assert_eq!(app.collapse.skin, expected.id().to_string());
    }
}
