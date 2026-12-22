//! Volatile table state. Synthetic summary rows must never become process targets.
use std::collections::HashSet;

use crate::proc_groups::{RowKind, group_rows};
use crate::processes::{self, ProcRow, SortKey};

#[derive(Default)]
pub struct ProcView {
    pub grouped: bool,
    pub engines: bool,
    pub editing: bool,
    pub query: String,
    pub kinds: Vec<RowKind>,
    expanded: HashSet<String>,
    tracking: Option<Target>,
}

enum Target {
    Process(i32, u64),
    Group(String),
}

impl ProcView {
    pub fn build(
        &mut self,
        snapshot: &[ProcRow],
        gpu_only: bool,
        sort: Option<SortKey>,
    ) -> Vec<ProcRow> {
        let mut rows = processes::filter_rows(snapshot, gpu_only);
        if !self.query.is_empty() {
            let needle = self.query.to_lowercase();
            rows.retain(|r| {
                r.name.to_lowercase().contains(&needle)
                    || r.pid.to_string().contains(&needle)
                    || r.command.to_lowercase().contains(&needle)
            });
        }
        if self.grouped {
            let (rows, kinds) = group_rows(rows, sort, &self.expanded);
            self.kinds = kinds;
            rows
        } else {
            self.kinds.clear();
            match sort {
                Some(key) => processes::sort_rows(&mut rows, key),
                None => processes::sort_by_pid(&mut rows),
            }
            rows
        }
    }

    pub fn toggle_group(&mut self, index: usize, row: &ProcRow) -> bool {
        let name = match self.kinds.get(index) {
            Some(RowKind::Group { name, .. }) => name.clone(),
            Some(RowKind::Child) => row.name.clone(),
            _ => return false,
        };
        if !self.expanded.remove(&name) {
            self.expanded.insert(name.clone());
        }
        self.tracking = Some(Target::Group(name));
        true
    }

    pub fn follow(&mut self, index: usize, row: &ProcRow) {
        self.tracking = match self.kinds.get(index) {
            Some(RowKind::Group { name, .. }) => Some(Target::Group(name.clone())),
            _ => row.start_ticks.map(|start| Target::Process(row.pid, start)),
        };
    }

    pub fn following(&self) -> bool {
        self.tracking.is_some()
    }

    pub fn release(&mut self) {
        self.tracking = None;
    }

    /// None = live ranking. An absent target must close detail, not inspect its replacement.
    pub fn locate(&mut self, rows: &[ProcRow]) -> Result<Option<usize>, String> {
        let Some(target) = &self.tracking else {
            return Ok(None);
        };
        let found = match target {
            Target::Process(pid, start) => rows
                .iter()
                .position(|r| r.pid == *pid && r.start_ticks == Some(*start)),
            Target::Group(name) => self
                .kinds
                .iter()
                .position(|kind| matches!(kind, RowKind::Group {name:n,..} if n==name)),
        };
        if let Some(i) = found {
            return Ok(Some(i));
        }
        let notice = match target {
            Target::Process(pid, _) => format!("PID {pid} no longer visible"),
            Target::Group(name) => format!("Group {name} no longer visible"),
        };
        self.release();
        Err(notice)
    }
}
