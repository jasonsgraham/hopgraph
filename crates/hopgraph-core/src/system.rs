//! Available memory and CPUs, as specs/settings.md defines them for the `memory_limit` and
//! `threads` defaults.

use std::num::NonZeroUsize;
use std::path::PathBuf;

/// What a session's setting defaults are resolved against. [`SystemInfo::probe`] measures
/// the running process; tests construct one directly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemInfo {
    /// The smaller of physical RAM and the memory limit imposed on the process.
    pub available_memory: u64,
    /// Logical CPUs the process may use.
    pub available_cpus: usize,
    /// The OS temp directory: `$TMPDIR` (or `/tmp`) on Unix, `GetTempPath2` on Windows.
    pub os_temp_dir: PathBuf,
}

impl SystemInfo {
    /// Measures the running process. Sessions call it once, when they open.
    pub fn probe() -> SystemInfo {
        SystemInfo {
            available_memory: available_memory(),
            available_cpus: available_cpus(),
            os_temp_dir: std::env::temp_dir(),
        }
    }
}

/// The smaller of physical RAM and the process's memory limit: the cgroup limit on Linux and
/// the job-object limit on Windows.
pub fn available_memory() -> u64 {
    let physical = platform::physical_memory();
    match platform::process_memory_limit() {
        Some(limit) => physical.min(limit),
        None => physical,
    }
}

/// What the process's cgroup still lets it use: the tightest of `limit − usage` over its
/// cgroup's ancestors (v2: `memory.max − memory.current`; v1: `memory.limit_in_bytes −
/// memory.usage_in_bytes`). `None` without a limit.
#[cfg(target_os = "linux")]
pub(crate) fn cgroup_headroom(cgroups: &str, root: &std::path::Path) -> Option<u64> {
    platform::cgroup_memory(cgroups, root, platform::Measure::Headroom)
}

/// What the job object still lets the process commit: the per-process limit minus the
/// process's committed memory, or the job limit minus the job's peak. `None` without a limit.
#[cfg(windows)]
pub(crate) fn job_headroom() -> Option<u64> {
    platform::job_headroom()
}

/// Logical CPUs the process may use: the affinity mask, capped by the cgroup CPU quota on
/// Linux (rounded up to a whole CPU), and the job object's affinity on Windows. Performance
/// and efficiency cores all count.
pub fn available_cpus() -> usize {
    platform::available_cpus()
}

#[cfg(target_os = "linux")]
mod platform {
    use std::fs;
    use std::path::Path;

    pub(super) fn physical_memory() -> u64 {
        // SAFETY: sysconf has no preconditions.
        let (pages, page_size) = unsafe {
            (
                libc::sysconf(libc::_SC_PHYS_PAGES),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        u64::try_from(pages).unwrap_or(0) * u64::try_from(page_size).unwrap_or(0)
    }

    pub(super) fn available_cpus() -> usize {
        // The standard library applies the affinity mask and the cgroup CPU quota, rounding the
        // quota up.
        super::std_available_cpus()
    }

    /// The tightest cgroup memory limit on the process's path, v2 or v1.
    pub(super) fn process_memory_limit() -> Option<u64> {
        let cgroups = fs::read_to_string("/proc/self/cgroup").ok()?;
        cgroup_memory_limit(&cgroups, Path::new("/sys/fs/cgroup"))
    }

    pub(super) fn cgroup_memory_limit(cgroups: &str, root: &Path) -> Option<u64> {
        cgroup_memory(cgroups, root, Measure::Limit)
    }

    /// What [`cgroup_memory`] reports for each cgroup with a limit.
    #[derive(Clone, Copy)]
    pub(super) enum Measure {
        Limit,
        Headroom,
    }

    /// The tightest limit, or limit minus usage, over the process's cgroups and their
    /// ancestors.
    pub(super) fn cgroup_memory(cgroups: &str, root: &Path, measure: Measure) -> Option<u64> {
        let value = |limit_file: &Path, usage_file: &Path| {
            let limit = read_limit(limit_file)?;
            match measure {
                Measure::Limit => Some(limit),
                Measure::Headroom => {
                    let usage = read_limit(usage_file).unwrap_or(0);
                    Some(limit.saturating_sub(usage))
                }
            }
        };
        let mut limit: Option<u64> = None;
        let mut tighten = |value: Option<u64>| {
            if let Some(v) = value {
                limit = Some(limit.map_or(v, |l| l.min(v)));
            }
        };
        for line in cgroups.lines() {
            let mut parts = line.splitn(3, ':');
            let (Some(id), Some(controllers), Some(path)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let relative = path.trim_start_matches('/');
            if id == "0" && controllers.is_empty() {
                // cgroup v2: every ancestor's memory.max applies.
                let mut dir = root.join(relative);
                loop {
                    tighten(value(&dir.join("memory.max"), &dir.join("memory.current")));
                    if dir == root || !dir.pop() {
                        break;
                    }
                }
            } else if controllers.split(',').any(|c| c == "memory") {
                // cgroup v1. Inside a container the hierarchy is often mounted at its own root.
                let base = root.join("memory");
                let own = base.join(relative);
                tighten(
                    value(
                        &own.join("memory.limit_in_bytes"),
                        &own.join("memory.usage_in_bytes"),
                    )
                    .or_else(|| {
                        value(
                            &base.join("memory.limit_in_bytes"),
                            &base.join("memory.usage_in_bytes"),
                        )
                    }),
                );
            }
        }
        limit
    }

    /// A limit file's value; `max` and v1's "unlimited" (a value near `i64::MAX`) are `None`.
    fn read_limit(file: &Path) -> Option<u64> {
        let text = fs::read_to_string(file).ok()?;
        let value: u64 = text.trim().parse().ok()?;
        (value < (1 << 62)).then_some(value)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    pub(super) fn physical_memory() -> u64 {
        let mut bytes: u64 = 0;
        let mut len = std::mem::size_of::<u64>();
        // SAFETY: the name is NUL-terminated, and `bytes` and `len` describe a u64 buffer.
        let rc = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&raw mut bytes).cast(),
                &raw mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 { bytes } else { 0 }
    }

    pub(super) fn available_cpus() -> usize {
        super::std_available_cpus()
    }

    pub(super) fn process_memory_limit() -> Option<u64> {
        None
    }
}

#[cfg(windows)]
mod platform {
    use windows_sys::Win32::System::JobObjects::{
        JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        QueryInformationJobObject,
    };
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessAffinityMask};

    pub(super) fn physical_memory() -> u64 {
        // SAFETY: MEMORYSTATUSEX is plain data; dwLength is set as the API requires.
        unsafe {
            let mut status: MEMORYSTATUSEX = std::mem::zeroed();
            status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut status) != 0 {
                status.ullTotalPhys
            } else {
                0
            }
        }
    }

    /// The process affinity mask, which a job object's affinity limit narrows.
    pub(super) fn available_cpus() -> usize {
        let (mut process, mut system) = (0usize, 0usize);
        // SAFETY: the pseudo-handle needs no closing; both out-pointers are valid.
        let ok = unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut process, &mut system) };
        if ok != 0 && process != 0 {
            process.count_ones() as usize
        } else {
            super::std_available_cpus()
        }
    }

    /// The job object's per-process or per-job commit limit, whichever is tighter.
    pub(super) fn process_memory_limit() -> Option<u64> {
        // SAFETY: a null job handle queries the job of the calling process; the buffer is the
        // size the information class requires.
        let info = unsafe {
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            let ok = QueryInformationJobObject(
                std::ptr::null_mut(),
                JobObjectExtendedLimitInformation,
                (&raw mut info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                std::ptr::null_mut(),
            );
            if ok == 0 {
                return None;
            }
            info
        };
        let flags = info.BasicLimitInformation.LimitFlags;
        let process =
            (flags & JOB_OBJECT_LIMIT_PROCESS_MEMORY != 0).then_some(info.ProcessMemoryLimit);
        let job = (flags & JOB_OBJECT_LIMIT_JOB_MEMORY != 0).then_some(info.JobMemoryLimit);
        process.into_iter().chain(job).map(|v| v as u64).min()
    }

    pub(super) fn job_headroom() -> Option<u64> {
        use windows_sys::Win32::System::ProcessStatus::{
            GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
        };
        // SAFETY: as in `process_memory_limit`; the counters are plain data sized for the call.
        let (info, committed) = unsafe {
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            if QueryInformationJobObject(
                std::ptr::null_mut(),
                JobObjectExtendedLimitInformation,
                (&raw mut info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                std::ptr::null_mut(),
            ) == 0
            {
                return None;
            }
            let mut counters: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
            counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
            let ok =
                GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), counters.cb);
            (
                info,
                if ok != 0 {
                    counters.PrivateUsage as u64
                } else {
                    0
                },
            )
        };
        let flags = info.BasicLimitInformation.LimitFlags;
        let process = (flags & JOB_OBJECT_LIMIT_PROCESS_MEMORY != 0)
            .then(|| (info.ProcessMemoryLimit as u64).saturating_sub(committed));
        let job = (flags & JOB_OBJECT_LIMIT_JOB_MEMORY != 0)
            .then(|| (info.JobMemoryLimit as u64).saturating_sub(info.PeakJobMemoryUsed as u64));
        process.into_iter().chain(job).min()
    }
}

fn std_available_cpus() -> usize {
    std::thread::available_parallelism().map_or(1, NonZeroUsize::get)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_measures_something() {
        let info = SystemInfo::probe();
        assert!(info.available_memory > 64 << 20, "{info:?}");
        assert!(info.available_cpus >= 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cgroup_limits_take_the_tightest_ancestor() {
        let root =
            std::env::temp_dir().join(format!("hopgraph-cgroup-test-{}", std::process::id()));
        let leaf = root.join("a/b");
        std::fs::create_dir_all(&leaf).unwrap();
        std::fs::write(root.join("a/memory.max"), "1073741824\n").unwrap();
        std::fs::write(leaf.join("memory.max"), "max\n").unwrap();
        assert_eq!(
            platform::cgroup_memory_limit("0::/a/b\n", &root),
            Some(1 << 30)
        );
        std::fs::write(leaf.join("memory.max"), "536870912\n").unwrap();
        assert_eq!(
            platform::cgroup_memory_limit("0::/a/b\n", &root),
            Some(1 << 29)
        );
        assert_eq!(platform::cgroup_memory_limit("0::/\n", &root), None);
        // Headroom: the leaf has 512 MiB with 200 MiB used; the parent 1 GiB with 900 MiB.
        std::fs::write(leaf.join("memory.current"), "209715200\n").unwrap();
        std::fs::write(root.join("a/memory.current"), "943718400\n").unwrap();
        assert_eq!(
            cgroup_headroom("0::/a/b\n", &root),
            Some((1 << 30) - 943_718_400)
        );
        std::fs::write(root.join("a/memory.max"), "max\n").unwrap();
        assert_eq!(
            cgroup_headroom("0::/a/b\n", &root),
            Some((1 << 29) - 209_715_200)
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
