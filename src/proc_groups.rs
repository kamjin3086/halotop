//! Name grouping for the PROCESSES panel.
//!
//! The same executable name usually runs many times (browsers, language
//! servers, container workers). Listing every PID separately hides the
//! question the panel exists to answer: which *programs* pin memory. This
//! module folds rows whose names match exactly into one aggregate header —
//! sentinel pid 0, no real uid, summed memory, GPU and CPU load — followed
//! by its member rows when the group is expanded.
//!
//! Grouping is presentation only: it never decides what a row action does.
//! [`RowKind`] distinguishes headers, single rows and children, and the
//! caller keeps full control of the UI.

use std::collections::{HashMap, HashSet};

use crate::processes::{GpuProc, ProcRow, SortKey, sort_rows};

/// Sentinel pid of an aggregate header; no real process owns pid 0.
const GROUP_PID: i32 = 0;

/// What one output row is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowKind {
    /// A name that appears exactly once; the row is the process itself.
    Single,
    /// Aggregate header for a name with two or more members.
    Group {
        name: String,
        count: usize,
        expanded: bool,
    },
    /// A member row shown under an expanded header.
    Child,
}

/// Folds `rows` into one entry per distinct name and returns the display
/// rows together with a parallel [`RowKind`] for each.
///
/// Names with a single member stay [`RowKind::Single`]; names with two or
/// more members become an aggregate header with sentinel pid 0 followed by
/// its children when the name is in `expanded`. Headers and singletons are
/// ordered by `sort` (highest value first, via
/// [`crate::processes::sort_rows`]) or alphabetically when `sort` is
/// `None`; children of an expanded group follow the same key, or pid order
/// without one.
pub fn group_rows(
    rows: Vec<ProcRow>,
    sort: Option<SortKey>,
    expanded: &HashSet<String>,
) -> (Vec<ProcRow>, Vec<RowKind>) {
    // Bucket by exact name, keeping first-seen order so groups with equal
    // sort values keep a stable order instead of HashMap iteration order.
    let mut buckets: Vec<(String, Vec<ProcRow>)> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    for row in rows {
        let index = match positions.get(&row.name) {
            Some(&index) => index,
            None => {
                positions.insert(row.name.clone(), buckets.len());
                buckets.push((row.name.clone(), Vec::new()));
                buckets.len() - 1
            }
        };
        buckets[index].1.push(row);
    }

    // One entry per name: the single process, or an aggregate header.
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut entries: Vec<ProcRow> = Vec::with_capacity(buckets.len());
    for (name, members) in &buckets {
        if members.len() == 1 {
            entries.push(members[0].clone());
        } else {
            counts.insert(name.clone(), members.len());
            entries.push(group_header(name, members));
        }
    }

    match sort {
        Some(key) => sort_rows(&mut entries, key),
        None => entries.sort_by(|a, b| a.name.cmp(&b.name)),
    }

    let mut out_rows = Vec::with_capacity(entries.len());
    let mut out_kinds = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.pid != GROUP_PID {
            out_rows.push(entry);
            out_kinds.push(RowKind::Single);
            continue;
        }
        let is_expanded = expanded.contains(&entry.name);
        let members = if is_expanded {
            positions.get(&entry.name).map(|&index| &buckets[index].1)
        } else {
            None
        };
        out_kinds.push(RowKind::Group {
            name: entry.name.clone(),
            count: counts.get(&entry.name).copied().unwrap_or(0),
            expanded: is_expanded,
        });
        out_rows.push(entry);
        if let Some(members) = members {
            let mut children = members.clone();
            match sort {
                Some(key) => sort_rows(&mut children, key),
                None => children.sort_by_key(|row| row.pid),
            }
            for child in children {
                out_kinds.push(RowKind::Child);
                out_rows.push(child);
            }
        }
    }

    (out_rows, out_kinds)
}

/// The aggregate row for a name with two or more members.
///
/// The header carries the group's combined footprint: resident and swapped
/// memory, GPU memory and engine load, and the summed CPU share. CPU is
/// `None` while any member has not been sampled yet — a partial sum would
/// read like a complete one, which is the misleading behaviour the process
/// model avoids everywhere else. Sums saturate instead of wrapping.
fn group_header(name: &str, members: &[ProcRow]) -> ProcRow {
    let mut header = ProcRow {
        pid: GROUP_PID,
        uid: 0,
        name: name.to_string(),
        ..ProcRow::default()
    };
    let mut cpu = Some(0.0);
    for member in members {
        header.mem_kb = header.mem_kb.saturating_add(member.mem_kb);
        header.swap_kb = header.swap_kb.saturating_add(member.swap_kb);
        cpu = cpu.zip(member.cpu_percent).map(|(sum, value)| sum + value);
    }
    header.rss_delta_kb = members
        .iter()
        .try_fold(0i64, |sum, row| Some(sum.saturating_add(row.rss_delta_kb?)));
    header.cpu_percent = cpu;
    header.gpu = aggregate_gpu(members);
    header
}

/// Combined GPU side of a group: memory and engine percentages are summed,
/// saturating. [`GpuProc::absorb`] keeps the engine maximum of two
/// snapshots, which is right for one process over time but not for a header
/// that has to show the group's total load. The GPU index is the first
/// member's, which is the group's index whenever all members live on the
/// same device.
fn aggregate_gpu(members: &[ProcRow]) -> Option<GpuProc> {
    let mut total: Option<GpuProc> = None;
    for member in members {
        let Some(gpu) = member.gpu.as_ref() else {
            continue;
        };
        let total = total.get_or_insert_with(|| GpuProc {
            gpu_index: gpu.gpu_index,
            ..GpuProc::default()
        });
        total.vram_kb = total.vram_kb.saturating_add(gpu.vram_kb);
        total.gtt_kb = total.gtt_kb.saturating_add(gpu.gtt_kb);
        total.engine_gap |= gpu.engine_gap;
        total.gfx = total.gfx.saturating_add(gpu.gfx);
        total.compute = total.compute.saturating_add(gpu.compute);
        total.dma = total.dma.saturating_add(gpu.dma);
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: i32, name: &str, mem_kb: u64) -> ProcRow {
        ProcRow {
            pid,
            uid: 1000,
            name: name.to_string(),
            mem_kb,
            ..ProcRow::default()
        }
    }

    fn gpu(vram_kb: u64, gtt_kb: u64, gfx: i64, compute: i64, dma: i64) -> GpuProc {
        GpuProc {
            gpu_index: 0,
            vram_kb,
            gtt_kb,
            gfx,
            compute,
            dma,
            engine_gap: false,
        }
    }

    #[test]
    fn no_rows_group_to_no_rows() {
        let (rows, kinds) = group_rows(Vec::new(), None, &HashSet::new());
        assert!(rows.is_empty());
        assert!(kinds.is_empty());
    }

    #[test]
    fn names_that_appear_once_stay_single_rows() {
        let rows = vec![process(2, "beta", 10), process(1, "alpha", 20)];
        let (out, kinds) = group_rows(rows, None, &HashSet::new());
        // Without a sort key the list is alphabetical by name.
        assert_eq!(kinds, vec![RowKind::Single, RowKind::Single]);
        assert_eq!(
            out.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
            vec!["alpha", "beta"]
        );
    }

    #[test]
    fn an_expanded_group_lists_its_children_under_the_header() {
        let rows = vec![
            process(30, "llama-server", 30),
            process(10, "llama-server", 10),
            process(20, "llama-server", 20),
        ];
        let expanded = HashSet::from(["llama-server".to_string()]);
        let (out, kinds) = group_rows(rows, None, &expanded);
        assert_eq!(
            kinds,
            vec![
                RowKind::Group {
                    name: "llama-server".to_string(),
                    count: 3,
                    expanded: true,
                },
                RowKind::Child,
                RowKind::Child,
                RowKind::Child,
            ]
        );
        // Without a sort key the children keep pid order.
        assert_eq!(out[1].pid, 10);
        assert_eq!(out[2].pid, 20);
        assert_eq!(out[3].pid, 30);
    }

    #[test]
    fn a_collapsed_group_emits_only_its_header() {
        let rows = vec![
            process(1, "llama-server", 10),
            process(2, "llama-server", 20),
            process(3, "llama-server", 30),
        ];
        let (out, kinds) = group_rows(rows, None, &HashSet::new());
        assert_eq!(
            kinds,
            vec![RowKind::Group {
                name: "llama-server".to_string(),
                count: 3,
                expanded: false,
            }]
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].pid, GROUP_PID, "the header carries the sentinel pid");
    }

    #[test]
    fn group_change_requires_a_baseline_for_every_member() {
        let mut members = vec![process(1, "p", 120), process(2, "p", 45)];
        members[0].rss_delta_kb = Some(-50);
        assert_eq!(group_header("p", &members).rss_delta_kb, None);
        members[1].rss_delta_kb = Some(20);
        assert_eq!(group_header("p", &members).rss_delta_kb, Some(-30));
    }

    #[test]
    fn group_headers_sum_memory_swap_and_cpu() {
        let rows = vec![
            ProcRow {
                pid: 1,
                uid: 1000,
                name: "server".to_string(),
                mem_kb: 100,
                swap_kb: 10,
                cpu_percent: Some(1.5),
                ..ProcRow::default()
            },
            ProcRow {
                pid: 2,
                uid: 1000,
                name: "server".to_string(),
                mem_kb: 50,
                swap_kb: 5,
                cpu_percent: Some(2.5),
                ..ProcRow::default()
            },
            ProcRow {
                pid: 3,
                uid: 1000,
                name: "server".to_string(),
                mem_kb: 25,
                swap_kb: 0,
                cpu_percent: Some(1.0),
                ..ProcRow::default()
            },
        ];
        let (out, kinds) = group_rows(rows, None, &HashSet::new());
        assert_eq!(
            kinds,
            vec![RowKind::Group {
                name: "server".to_string(),
                count: 3,
                expanded: false,
            }]
        );
        let header = &out[0];
        assert_eq!(header.pid, GROUP_PID);
        assert_eq!(header.uid, 0, "a group header has no real uid");
        assert_eq!(header.mem_kb, 175);
        assert_eq!(header.swap_kb, 15);
        assert_eq!(header.cpu_percent, Some(5.0));
        assert_eq!(header.gpu, None, "no member held a GPU context");
    }

    #[test]
    fn a_group_with_an_unsampled_member_reports_no_cpu() {
        let rows = vec![
            ProcRow {
                pid: 1,
                name: "server".to_string(),
                mem_kb: 10,
                cpu_percent: Some(3.0),
                ..ProcRow::default()
            },
            ProcRow {
                pid: 2,
                name: "server".to_string(),
                mem_kb: 10,
                cpu_percent: None,
                ..ProcRow::default()
            },
        ];
        let (out, _) = group_rows(rows, None, &HashSet::new());
        assert_eq!(
            out[0].cpu_percent, None,
            "a partial sum would read like a complete one"
        );
    }

    #[test]
    fn group_headers_sum_gpu_memory_and_engines() {
        let rows = vec![
            ProcRow {
                pid: 1,
                name: "renderer".to_string(),
                gpu: Some(gpu(100, 50, 10, 20, 5)),
                ..ProcRow::default()
            },
            ProcRow {
                pid: 2,
                name: "renderer".to_string(),
                gpu: Some(gpu(200, 25, 30, 40, 15)),
                ..ProcRow::default()
            },
        ];
        let (out, _) = group_rows(rows, None, &HashSet::new());
        assert_eq!(
            out[0].gpu,
            Some(GpuProc {
                gpu_index: 0,
                vram_kb: 300,
                gtt_kb: 75,
                gfx: 40,
                compute: 60,
                dma: 20,
                engine_gap: false,
            })
        );
    }

    #[test]
    fn group_header_takes_its_gpu_index_from_the_first_gpu_member() {
        let rows = vec![
            ProcRow {
                pid: 1,
                name: "renderer".to_string(),
                gpu: Some(GpuProc {
                    gpu_index: 1,
                    ..gpu(1, 1, 0, 0, 0)
                }),
                ..ProcRow::default()
            },
            ProcRow {
                pid: 2,
                name: "renderer".to_string(),
                gpu: Some(GpuProc {
                    gpu_index: 2,
                    ..gpu(2, 2, 0, 0, 0)
                }),
                ..ProcRow::default()
            },
        ];
        let (out, _) = group_rows(rows, None, &HashSet::new());
        assert_eq!(out[0].gpu_index(), Some(1));
    }

    #[test]
    fn header_sums_saturate_instead_of_overflowing() {
        let rows = vec![
            ProcRow {
                pid: 1,
                name: "server".to_string(),
                mem_kb: u64::MAX,
                ..ProcRow::default()
            },
            ProcRow {
                pid: 2,
                name: "server".to_string(),
                mem_kb: 10,
                ..ProcRow::default()
            },
        ];
        let (out, _) = group_rows(rows, None, &HashSet::new());
        assert_eq!(out[0].mem_kb, u64::MAX);
    }

    #[test]
    fn groups_and_singletons_sort_together_by_the_selected_key() {
        let rows = vec![
            process(1, "small", 10),
            process(2, "big-group", 100),
            process(3, "big-group", 200),
            process(4, "mid-group", 40),
            process(5, "mid-group", 40),
        ];
        let (out, kinds) = group_rows(rows, Some(SortKey::Total), &HashSet::new());
        assert_eq!(
            kinds,
            vec![
                RowKind::Group {
                    name: "big-group".to_string(),
                    count: 2,
                    expanded: false,
                },
                RowKind::Group {
                    name: "mid-group".to_string(),
                    count: 2,
                    expanded: false,
                },
                RowKind::Single,
            ]
        );
        assert_eq!(
            out.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
            vec!["big-group", "mid-group", "small"]
        );
    }

    #[test]
    fn children_sort_by_the_selected_key() {
        let rows = vec![
            process(10, "worker", 100),
            process(20, "worker", 300),
            process(30, "worker", 200),
        ];
        let expanded = HashSet::from(["worker".to_string()]);
        let (out, kinds) = group_rows(rows, Some(SortKey::Mem), &expanded);
        assert_eq!(kinds.len(), 4);
        assert_eq!(out[1].pid, 20, "largest memory first");
        assert_eq!(out[2].pid, 30);
        assert_eq!(out[3].pid, 10);
    }

    #[test]
    fn expanding_one_group_does_not_leak_into_another() {
        let rows = vec![
            process(1, "alpha", 10),
            process(2, "alpha", 10),
            process(3, "beta", 10),
            process(4, "beta", 10),
        ];
        let expanded = HashSet::from(["alpha".to_string()]);
        let (out, kinds) = group_rows(rows, Some(SortKey::Total), &expanded);
        assert_eq!(
            kinds,
            vec![
                RowKind::Group {
                    name: "alpha".to_string(),
                    count: 2,
                    expanded: true,
                },
                RowKind::Child,
                RowKind::Child,
                RowKind::Group {
                    name: "beta".to_string(),
                    count: 2,
                    expanded: false,
                },
            ]
        );
        // Tied totals fall back to first-seen order: alpha came first.
        assert_eq!(out[0].name, "alpha");
        assert_eq!(out[3].name, "beta");
    }
}
