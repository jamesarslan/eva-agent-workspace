//! One process table per refresh. Account each process to the nearest verified
//! root. Matching on a program name, folder or stored PID alone is ambiguous.
use super::{HashMap, Snapshot};
use serde::Serialize;
use std::{collections::BTreeMap, sync::Weak};

/// Held by one Work driver. On Windows only an actual child can supply a
/// counter handle, never a saved session, PID or path.
pub(crate) struct WorkProcess {
    pub(crate) pid: u32,
    #[cfg(windows)]
    direct: Option<super::windows::Probe<std::os::windows::io::OwnedHandle>>,
}

impl WorkProcess {
    pub(crate) fn capture(child: &tokio::process::Child) -> Option<Self> {
        Some(Self {
            pid: child.id()?,
            #[cfg(windows)]
            direct: super::windows::Probe::capture(child),
        })
    }

    #[cfg(test)]
    pub(crate) fn fixture(pid: u32) -> Self {
        Self {
            pid,
            #[cfg(windows)]
            direct: None,
        }
    }
}

#[derive(Serialize)]
pub(in crate::watch) struct Reading {
    source: &'static str,
    session_id: String,
    pid: u32,
    processes: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    direct_instance: Option<String>,
    cpu_percent: Option<f64>,
    rss_bytes: Option<u64>,
    gpu_percent: Option<u8>,
}

impl Reading {
    fn new(source: &'static str, session_id: String, pid: u32) -> Self {
        Self {
            source,
            session_id,
            pid,
            processes: 0,
            direct_instance: None,
            cpu_percent: Some(0.0),
            rss_bytes: Some(0),
            gpu_percent: None,
        }
    }
}

// nvidia-smi pmon -s u starts with device, pid, type, SM utilization.
// "-" is an unavailable counter, including on unsupported GPUs. Never add
// percentages for concurrent kernels or separate devices.
pub(super) fn gpu_usage(text: &str) -> HashMap<u32, u8> {
    let mut peaks = HashMap::<u32, u8>::new();
    for (pid, sm) in text.lines().filter_map(|line| {
        let mut fields = line.split_ascii_whitespace();
        fields.next()?.parse::<u32>().ok()?;
        let pid = fields.next()?.parse::<u32>().ok()?;
        fields.next()?;
        let sm = fields.next()?.parse::<u8>().ok()?;
        (pid != 0 && sm <= 100).then_some((pid, sm))
    }) {
        let peak = peaks.entry(pid).or_default();
        *peak = sm.max(*peak);
    }
    peaks
}

impl Snapshot {
    pub(in crate::watch) fn resources(
        &self,
        work: Vec<(String, Weak<WorkProcess>)>,
        gpu: &HashMap<u32, u8>,
        daemon: u32,
    ) -> Vec<Reading> {
        let mut roots = BTreeMap::new();
        for (session, process) in work {
            let Some(child) = process.upgrade() else {
                continue;
            };
            let pid = child.pid;
            #[cfg(windows)]
            if let Some(probe) = &child.direct {
                let Some(sample) = probe.sample(std::time::Instant::now()) else {
                    continue;
                };
                drop(child);
                if process.strong_count() > 0 {
                    roots.insert(
                        pid,
                        Reading {
                            source: "Work",
                            session_id: session,
                            pid,
                            processes: 1,
                            direct_instance: Some(sample.instance),
                            cpu_percent: sample.cpu,
                            rss_bytes: sample.memory,
                            gpu_percent: None,
                        },
                    );
                }
                continue;
            }
            if self.table.get(&pid).is_some_and(|p| p.parent == daemon) {
                roots.insert(pid, Reading::new("Work", session, pid));
            }
        }
        for target in &self.sessions {
            roots.insert(
                target.pid,
                Reading::new("Outside", target.id.clone(), target.pid),
            );
        }
        if roots.is_empty() {
            return Vec::new();
        }
        for p in self.table.values() {
            let mut pid = p.pid;
            for _ in 0..64 {
                if let Some(row) = roots.get_mut(&pid) {
                    row.processes += 1;
                    row.cpu_percent = row
                        .cpu_percent
                        .zip(p.cpu_percent)
                        .map(|(sum, n)| sum + n)
                        .filter(|sum| sum.is_finite());
                    row.rss_bytes = row
                        .rss_bytes
                        .zip(p.rss_bytes)
                        .and_then(|(sum, n)| sum.checked_add(n));
                    row.gpu_percent = row.gpu_percent.max(gpu.get(&p.pid).copied());
                    break;
                }
                let Some(parent) = self.table.get(&pid).map(|p| p.parent) else {
                    break;
                };
                if parent == pid || parent == daemon {
                    break;
                }
                pid = parent;
            }
        }
        roots.into_values().filter(|r| r.processes > 0).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch::machine::{Process, Target};
    use std::sync::Arc;

    fn snapshot() -> Snapshot {
        let table = [
            "101 91 600 101 0 ?? 1.5 1024 Mon Jan 12 03:04:05 2026 wrapper",
            "102 101 600 101 0 ?? 122.0 2048 Mon Jan 12 03:04:05 2026 agent",
            "103 102 600 101 0 ?? 0.0 10 Mon Jan 12 03:04:05 2026 tool",
            "104 101 601 101 0 ?? 99.0 20 Mon Jan 12 03:04:05 2026 other-owner",
            "105 91 600 105 0 ?? 92.4 50 Mon Jan 12 03:04:05 2026 unrelated",
            "106 1 600 106 0 ?? 0.0 100 Mon Jan 12 03:04:05 2026 codex",
            "107 106 600 106 0 ?? - - Mon Jan 12 03:04:05 2026 omp",
        ]
        .into_iter()
        .filter_map(|s| Process::parse(s, 600))
        .map(|p| (p.pid, p))
        .collect();
        Snapshot {
            table,
            ..Default::default()
        }
    }

    #[test]
    fn watch_counts_only_attached_process_trees_and_real_gpu_samples() {
        let sample = snapshot();
        let owned = Arc::new(WorkProcess::fixture(101));
        let foreign = Arc::new(WorkProcess::fixture(106));
        let work = vec![
            ("a".into(), Arc::downgrade(&owned)),
            ("b".into(), Arc::downgrade(&foreign)),
            (
                "gone".into(),
                Arc::downgrade(&Arc::new(WorkProcess::fixture(105))),
            ),
        ];
        let gpu = gpu_usage(
            "# gpu pid type sm mem enc dec command
            0 101 C - - - - wrapper
            0 102 C 36 78 0 0 agent
            1 102 C 49 15 0 0 agent
            1 103 G 0 1 0 0 tool
            0 104 C 90 2 0 0 other-owner
            0 105 C 101 0 0 0 unrelated
            2 - - - - - - -",
        );
        assert_eq!(gpu.get(&103), Some(&0));
        assert!(!gpu.contains_key(&101) && !gpu.contains_key(&105));
        let rows = sample.resources(work, &gpu, 91);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!((&*row.session_id, row.pid, row.processes), ("a", 101, 3));
        assert_eq!(row.cpu_percent, Some(123.5));
        assert_eq!(row.rss_bytes, Some(3082 * 1024));
        assert_eq!(row.gpu_percent, Some(49));
        assert!(!serde_json::to_string(row).unwrap().contains("wrapper"));
    }

    #[test]
    fn nested_agents_keep_separate_readings_and_unknown_is_not_zero() {
        let mut sample = snapshot();
        for pid in [106, 107] {
            sample.sessions.push(Target {
                id: pid.to_string(),
                pid,
                can_control: false,
                can_preview: false,
                harness: "omp",
                cwd: "demo".into(),
                pane: None,
                reason: None,
                binding: None,
            });
        }
        let rows = sample.resources(vec![], &HashMap::new(), 91);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].processes, 1);
        assert_eq!(rows[0].cpu_percent, Some(0.0));
        assert_eq!(rows[0].rss_bytes, Some(102400));
        assert_eq!(rows[0].gpu_percent, None);
        assert_eq!(rows[1].cpu_percent, None);
        assert_eq!(rows[1].rss_bytes, None);
    }
}
