//! Windows measures the process Eva started, using its handle for the entire
//! turn. Never open a PID supplied by a caller or enumerate other programs.
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub(super) trait Counters {
    /// Creation time and cumulative CPU ticks in 100 ns units.
    fn times(&self) -> Option<(u64, u64)>;
    fn working_set(&self) -> Option<u64>;
}

pub(super) struct Probe<T> {
    handle: T,
    created: u64,
    previous: Mutex<(Instant, u64)>,
}

pub(super) struct Sample {
    pub instance: String,
    pub cpu: Option<f64>,
    pub memory: Option<u64>,
}

impl<T: Counters> Probe<T> {
    pub(super) fn attach(handle: T, now: Instant) -> Option<Self> {
        let (created, ticks) = handle.times()?;
        Some(Self {
            handle,
            created,
            previous: Mutex::new((now, ticks)),
        })
    }

    pub(super) fn sample(&self, now: Instant) -> Option<Sample> {
        let mut last = self.previous.lock().ok()?;
        let memory = self.handle.working_set();
        // Recheck identity and liveness after reading the working set.
        let (created, ticks) = self.handle.times()?;
        if created != self.created {
            return None;
        }
        let elapsed = now.checked_duration_since(last.0)?;
        // Rapid concurrent refreshes must not starve the next usable interval.
        let cpu = if elapsed >= Duration::from_millis(100) {
            let delta = ticks.checked_sub(last.1);
            *last = (now, ticks);
            delta.map(|n| n as f64 / (100_000.0 * elapsed.as_secs_f64()))
        } else {
            None
        };
        Some(Sample {
            instance: format!("{created:x}"),
            cpu,
            memory,
        })
    }
}

#[cfg(windows)]
mod native {
    use super::{Counters, Probe};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::time::Instant;
    use windows_sys::Win32::{
        Foundation::{DuplicateHandle, FILETIME, WAIT_TIMEOUT},
        System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::{
                GetCurrentProcess, GetProcessId, GetProcessTimes, WaitForSingleObject,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            },
        },
    };

    impl Probe<OwnedHandle> {
        pub(in crate::watch::machine) fn capture(child: &tokio::process::Child) -> Option<Self> {
            let source = child.raw_handle()?;
            let mut raw = std::ptr::null_mut();
            // SAFETY: child owns the live source handle for this call. On success
            // the non-inheritable duplicate is new and transferred once to Rust.
            let handle = unsafe {
                let owner = GetCurrentProcess();
                let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
                if DuplicateHandle(owner, source, owner, &mut raw, rights, 0, 0) == 0 {
                    return None;
                }
                let handle = OwnedHandle::from_raw_handle(raw);
                if GetProcessId(raw) != child.id()? {
                    return None;
                }
                handle
            };
            Self::attach(handle, Instant::now())
        }
    }

    impl Counters for OwnedHandle {
        fn times(&self) -> Option<(u64, u64)> {
            let mut created = FILETIME::default();
            let mut exit = FILETIME::default();
            let mut kernel = FILETIME::default();
            let mut user = FILETIME::default();
            let raw = self.as_raw_handle();
            // SAFETY: all four outputs are distinct, initialized FILETIMEs.
            // This borrow keeps the handle open through the nonblocking wait.
            unsafe {
                if GetProcessTimes(raw, &mut created, &mut exit, &mut kernel, &mut user) == 0
                    || WaitForSingleObject(raw, 0) != WAIT_TIMEOUT
                {
                    return None;
                }
            }
            let ticks =
                |v: FILETIME| (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime);
            Some((ticks(created), ticks(kernel).checked_add(ticks(user))?))
        }

        fn working_set(&self) -> Option<u64> {
            let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            let mut data = PROCESS_MEMORY_COUNTERS {
                cb: size,
                ..Default::default()
            };
            // SAFETY: the live query handle is borrowed and the buffer has exactly
            // the requested size. Only the current working set is retained.
            let ok = unsafe { K32GetProcessMemoryInfo(self.as_raw_handle(), &mut data, size) };
            (ok != 0).then_some(data.WorkingSetSize as u64)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Fake {
        times: Cell<Option<(u64, u64)>>,
        memory: Cell<Option<u64>>,
    }

    impl Counters for Fake {
        fn times(&self) -> Option<(u64, u64)> {
            self.times.get()
        }
        fn working_set(&self) -> Option<u64> {
            self.memory.get()
        }
    }

    #[test]
    fn windows_watch_requires_a_live_identical_process_and_measures_interval_cpu() {
        let now = Instant::now();
        let data = Fake {
            times: Cell::new(Some((91, 100))),
            memory: Cell::new(Some(4096)),
        };
        let probe = Probe::attach(data, now).unwrap();
        let first = probe.sample(now + Duration::from_millis(10)).unwrap();
        assert_eq!(first.memory, Some(4096));
        assert_eq!(first.cpu, None);
        probe.handle.times.set(Some((91, 25_000_100)));
        let next = probe.sample(now + Duration::from_secs(2)).unwrap();
        assert_eq!(next.instance, first.instance);
        assert_eq!(next.cpu, Some(125.0));
        probe.handle.memory.set(None);
        let idle = probe.sample(now + Duration::from_secs(3)).unwrap();
        assert_eq!(idle.memory, None);
        assert_eq!(idle.cpu, Some(0.0));
        probe.handle.times.set(Some((92, 30_000_100)));
        assert!(probe.sample(now + Duration::from_secs(4)).is_none());
        probe.handle.times.set(None);
        assert!(probe.sample(now + Duration::from_secs(4)).is_none());
    }

    // Exercise only our own isolated test executable on Windows. The child
    // stays alive on a private pipe, with no shell or process lookup.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_watch_stops_sampling_the_spawned_child_after_exit() {
        use std::{io::Read, process::Stdio};
        use tokio::{process::Command, time};
        const CHILD: &str = "EVA_WATCH_TEST_PIPE";
        if std::env::var_os(CHILD).is_some() {
            std::io::stdin().read(&mut [0u8]).unwrap();
            return;
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("watch::machine::windows::tests::windows_watch_stops_sampling_the_spawned_child_after_exit")
            .env_clear()
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .spawn().unwrap();
        let probe = Probe::capture(&child).unwrap();
        time::sleep(Duration::from_millis(150)).await;
        let active = probe.sample(Instant::now()).unwrap();
        assert!(active.cpu.is_some_and(|n| n >= 0.0));
        assert!(active.memory.is_some_and(|bytes| bytes > 0));
        drop(child.stdin.take());
        let status = time::timeout(Duration::from_secs(10), child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(status.success());
        assert!(probe.sample(Instant::now()).is_none());
    }
}
