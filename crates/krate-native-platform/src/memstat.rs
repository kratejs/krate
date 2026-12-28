//! The memory of processes, in numbers that can be added up: summing resident
//! sizes counts each shared library once for every process.
//!
//! Linux splits shared pages among those who map them (`smaps_rollup`). macOS
//! has the footprint that Activity Monitor shows, and Windows the committed
//! private bytes; both stand for the shared and the private number here.

use std::io;

use serde::Serialize;

/// Bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub rss: u64,
    /// Private pages, and a share of the others.
    pub pss: u64,
    /// What the process costs the machine for certain.
    pub private_dirty: u64,
    pub private_clean: u64,
    pub anon: u64,
    pub swap: u64,
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, o: Self) {
        self.rss += o.rss;
        self.pss += o.pss;
        self.private_dirty += o.private_dirty;
        self.private_clean += o.private_clean;
        self.anon += o.anon;
        self.swap += o.swap;
    }
}

/// What a process of the engine does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebProcess {
    /// Runs pages.
    Web,
    Network,
    Gpu,
    Other,
}

/// Where the numbers come from.
pub const SOURCE: &str = if cfg!(target_os = "macos") {
    "phys_footprint"
} else if cfg!(windows) {
    "private_usage"
} else {
    "smaps_rollup"
};

/// The name and the memory of a process. An error of the kind `NotFound` when
/// it is gone.
pub fn sample(pid: u32) -> io::Result<(String, Usage)> {
    os::sample(pid)
}

/// Gives freed memory of this process back to the system. The C heap keeps it
/// for itself otherwise, for as long as the process lives. Takes a few
/// milliseconds, so it is for a process that is idle.
#[allow(unsafe_code)]
pub fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: it only touches free memory, under the locks of the heap.
    unsafe {
        libc::malloc_trim(0);
    }
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: no zone means all of them, and no goal as much as there is.
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    }
    #[cfg(windows)]
    os::trim();
}

#[cfg(not(any(windows, target_os = "macos")))]
mod os {
    use super::*;

    pub fn name(pid: u32) -> String {
        let exe = std::fs::read_link(format!("/proc/{pid}/exe"));
        let exe = exe
            .ok()
            .and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()));
        // Its file may have been replaced while it runs.
        exe.map(|n| n.trim_end_matches(" (deleted)").to_owned())
            .unwrap_or_default()
    }

    pub fn sample(pid: u32) -> io::Result<(String, Usage)> {
        let read = |file| std::fs::read_to_string(format!("/proc/{pid}/{file}"));
        // The sums of the kernel are newer than its list.
        let text = read("smaps_rollup").or_else(|_| read("smaps"))?;
        Ok((name(pid), super::parse(&text)))
    }
}

#[cfg(any(target_os = "linux", test))]
#[cfg_attr(test, allow(dead_code))]
fn parse(smaps: &str) -> Usage {
    let mut u = Usage::default();
    for line in smaps.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let to = match key {
            "Rss" => &mut u.rss,
            "Pss" => &mut u.pss,
            "Private_Dirty" => &mut u.private_dirty,
            "Private_Clean" => &mut u.private_clean,
            "Anonymous" => &mut u.anon,
            "Swap" => &mut u.swap,
            _ => continue,
        };
        let kb = value.trim().strip_suffix("kB");
        *to += kb.and_then(|n| n.trim().parse().ok()).unwrap_or(0) * 1024;
    }
    u
}

/// The processes of WebKitGTK, which are children of the app or, in a
/// sandbox, further down.
#[cfg(target_os = "linux")]
pub(crate) fn webkit_processes() -> Vec<(u32, WebProcess)> {
    let entries = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    let pids = entries.filter_map(|e| e.file_name().to_str()?.parse().ok());
    let parents: std::collections::HashMap<u32, u32> = pids
        .filter_map(|pid: u32| {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            Some((pid, parent(&stat)?))
        })
        .collect();
    let own = std::process::id();
    let is_own = |pid: &u32| {
        std::iter::successors(Some(*pid), |p| parents.get(p).copied())
            // Processes that end meanwhile could make a circle.
            .take(64)
            .any(|p| p == own)
    };
    let ours = parents.keys().copied().filter(|p| *p != own && is_own(p));
    ours.filter_map(|pid| Some((pid, webkit_kind(&os::name(pid))?)))
        .collect()
}

/// The parent in `/proc/<pid>/stat`. The name before it may have spaces.
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(test, allow(dead_code))]
fn parent(stat: &str) -> Option<u32> {
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(any(target_os = "linux", test))]
#[cfg_attr(test, allow(dead_code))]
fn webkit_kind(program: &str) -> Option<WebProcess> {
    Some(match program.strip_prefix("WebKit")? {
        s if s.starts_with("WebProcess") => WebProcess::Web,
        s if s.starts_with("NetworkProcess") => WebProcess::Network,
        s if s.starts_with("GPUProcess") => WebProcess::Gpu,
        _ => WebProcess::Other,
    })
}

#[cfg(target_os = "macos")]
mod os {
    use std::ffi::c_void;

    use super::*;

    const V4: i32 = 4;

    /// `rusage_info_v4`, of which only two numbers matter here.
    #[repr(C)]
    struct Rusage {
        uuid: [u8; 16],
        times: [u64; 6],
        resident: u64,
        footprint: u64,
        rest: [u64; 40],
    }

    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, info: *mut c_void) -> i32;
        fn proc_pidpath(pid: i32, buffer: *mut c_void, size: u32) -> i32;
    }

    pub fn sample(pid: u32) -> io::Result<(String, Usage)> {
        let mut info = Rusage {
            uuid: [0; 16],
            times: [0; 6],
            resident: 0,
            footprint: 0,
            rest: [0; 40],
        };
        // `PROC_PIDPATHINFO_MAXSIZE`. The name alone would be cut off after
        // 31 letters.
        let mut path = [0u8; 4096];
        let pid = pid.cast_signed();
        // SAFETY: the structure is larger than the one of this version, and
        // the buffer has the size given.
        let length = unsafe {
            if proc_pid_rusage(pid, V4, (&raw mut info).cast()) != 0 {
                let e = io::Error::last_os_error();
                return Err(match e.raw_os_error() {
                    Some(libc::ESRCH) => io::ErrorKind::NotFound.into(),
                    _ => e,
                });
            }
            proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32)
        };
        let path = &path[..usize::try_from(length).unwrap_or(0).min(path.len())];
        let path = String::from_utf8_lossy(path);
        let name = path.rsplit('/').next().unwrap_or_default();
        let usage = Usage {
            rss: info.resident,
            pss: info.footprint,
            private_dirty: info.footprint,
            ..Usage::default()
        };
        Ok((name.to_owned(), usage))
    }
}

#[cfg(windows)]
mod os {
    use std::path::Path;

    use windows::Win32::Foundation::{CloseHandle, E_INVALIDARG, HANDLE};
    use windows::Win32::System::Memory::{
        GetProcessHeap, HEAP_FLAGS, HeapCompact, HeapOptimizeResources, HeapSetInformation,
    };
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::SystemServices::{
        HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::core::{PWSTR, Result};

    use super::*;

    #[allow(unsafe_code)]
    pub fn trim() {
        let all = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
            Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
            Flags: 0,
        };
        // SAFETY: the structure has the size given, and the heap is that of
        // the process, which lives as long as it.
        unsafe {
            // Without a heap it is about the caches of all of them.
            let _ = HeapSetInformation(
                None,
                HeapOptimizeResources,
                Some((&raw const all).cast()),
                size_of_val(&all),
            );
            if let Ok(heap) = GetProcessHeap() {
                HeapCompact(heap, HEAP_FLAGS(0));
            }
        }
    }

    fn read(process: HANDLE) -> Result<(String, Usage)> {
        let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        // SAFETY: the structure and the buffer have the sizes given.
        unsafe {
            GetProcessMemoryInfo(process, (&raw mut c).cast(), size)?;
            let to = PWSTR(path.as_mut_ptr());
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, to, &raw mut length)?;
        }
        let path = String::from_utf16_lossy(&path[..length as usize]);
        let name = Path::new(&path).file_name().unwrap_or_default();
        let usage = Usage {
            rss: c.WorkingSetSize as u64,
            pss: c.PrivateUsage as u64,
            private_dirty: c.PrivateUsage as u64,
            ..Usage::default()
        };
        Ok((name.to_string_lossy().into_owned(), usage))
    }

    pub fn sample(pid: u32) -> io::Result<(String, Usage)> {
        // SAFETY: the handle is this function's own.
        let done = unsafe {
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).and_then(|process| {
                let read = read(process);
                let _ = CloseHandle(process);
                read
            })
        };
        // The answer for a number that no process has.
        done.map_err(|e| match e.code() {
            E_INVALIDARG => io::ErrorKind::NotFound.into(),
            _ => io::Error::other(e),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_the_kernel() {
        let u = parse(
            "55d0-7ffe ---p 00000000 00:00 0  [rollup]\nRss:  100 kB\nPss:  40 kB\n\
             Private_Clean: 1 kB\nPrivate_Dirty: 2 kB\nAnonymous: 3 kB\nSwap: 0 kB\n\
             THPeligible: 1\nRss: 1 kB\n",
        );
        assert_eq!((u.rss, u.pss), (101 * 1024, 40 * 1024));
        assert_eq!(
            (u.private_clean, u.private_dirty, u.anon),
            (1024, 2048, 3072)
        );
        assert_eq!(parent("7 (a ) b) S 42 7 7 0"), Some(42));
        assert_eq!(parent("7"), None);
        for (program, kind) in [
            ("WebKitWebProcess", Some(WebProcess::Web)),
            ("WebKitNetworkProcess", Some(WebProcess::Network)),
            ("WebKitGPUProcess", Some(WebProcess::Gpu)),
            ("WebKitPluginProcess", Some(WebProcess::Other)),
            ("bwrap", None),
        ] {
            assert_eq!(webkit_kind(program), kind, "{program}");
        }
    }

    #[test]
    fn the_heap_gives_back_what_is_free() {
        // Small blocks, and one at the end that keeps the heap from shrinking.
        let mut blocks: Vec<Vec<u8>> = (0..64 << 10).map(|_| vec![1; 1000]).collect();
        let last = blocks.pop();
        drop(blocks);
        let used = || {
            sample(std::process::id())
                .expect("a sample")
                .1
                .private_dirty
        };
        let before = used();
        trim();
        let after = used();
        // Other tests run too, so only the system whose heap keeps the most
        // has a number here.
        if cfg!(all(target_os = "linux", target_env = "gnu")) {
            assert!(after + (30 << 20) < before, "{before} to {after}");
        }
        drop(last);
    }

    #[test]
    fn this_process_has_memory() {
        let (name, usage) = sample(std::process::id()).expect("a sample");
        let own = std::env::current_exe().expect("a path");
        assert_eq!(Some(name.as_ref()), own.file_name());
        assert!(usage.rss > 0 && usage.pss > 0, "{usage:?}");
        let e = sample(u32::MAX / 2).expect_err("no such process");
        assert_eq!(e.kind(), io::ErrorKind::NotFound, "{e}");
    }
}
