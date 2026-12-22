//! Platform I/O primitives shared by the readers (M0-36): positioned reads, opens that bypass the
//! page cache, read-ahead for positioned reads, map hints, and page-in counters, for macOS, Linux,
//! and Windows.
//!
//! Windows has no `pread`. A positioned `ReadFile` on a handle opened for synchronous I/O is
//! serialized per handle by the I/O manager, so the threads sharing a file would take turns.
//! Handles read by `read_at` are therefore opened with `FILE_FLAG_OVERLAPPED` (`open_read`,
//! `open_uncached`), and each read waits for its own completion on a per-thread event.

use crate::store::Advice;
use memmap2::Mmap;
use std::fs::File;
use std::io;
use std::path::Path;

/// Opens a file for `read_at` from many threads at once.
#[cfg(unix)]
pub fn open_read(path: &Path) -> io::Result<File> {
    File::open(path)
}

#[cfg(windows)]
pub fn open_read(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OVERLAPPED;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OVERLAPPED)
        .open(path)
}

/// Opens a file for `read_at` with reads that bypass the page cache where the platform allows it
/// (`F_NOCACHE` on macOS, `O_DIRECT` on Linux, `FILE_FLAG_NO_BUFFERING` on Windows); the flag
/// says whether it does. Offsets, lengths, and buffers must then be aligned to `cache::ALIGN`.
#[cfg(target_os = "macos")]
pub fn open_uncached(path: &Path) -> io::Result<(File, bool)> {
    use std::os::fd::AsRawFd;
    let file = File::open(path)?;
    // SAFETY: fcntl on an fd this function owns; F_NOCACHE takes an int argument.
    let ok = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_NOCACHE, 1) } == 0;
    Ok((file, ok))
}

#[cfg(target_os = "linux")]
pub fn open_uncached(path: &Path) -> io::Result<(File, bool)> {
    use std::os::unix::fs::OpenOptionsExt;
    match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECT)
        .open(path)
    {
        Ok(f) => Ok((f, true)),
        // tmpfs and some other filesystems refuse O_DIRECT.
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => Ok((File::open(path)?, false)),
        Err(e) => Err(e),
    }
}

#[cfg(windows)]
pub fn open_uncached(path: &Path) -> io::Result<(File, bool)> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_NO_BUFFERING, FILE_FLAG_OVERLAPPED};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_OVERLAPPED)
        .open(path)?;
    Ok((file, true))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn open_uncached(path: &Path) -> io::Result<(File, bool)> {
    Ok((open_read(path)?, false))
}

/// Reads into `buf` at `off` from a file opened by `open_read` or `open_uncached`; returns the
/// bytes read, 0 at end of file.
#[cfg(unix)]
pub fn read_at(f: &File, buf: &mut [u8], off: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(f, buf, off)
}

#[cfg(windows)]
pub fn read_at(f: &File, buf: &mut [u8], off: u64) -> io::Result<usize> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{ERROR_HANDLE_EOF, ERROR_IO_PENDING, GetLastError};
    use windows_sys::Win32::Storage::FileSystem::ReadFile;
    use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};

    let h = f.as_raw_handle();
    // One read moves at most 1 GiB; callers loop.
    let len = buf.len().min(1 << 30) as u32;
    // SAFETY: OVERLAPPED is plain data; all-zero is its documented initial state.
    let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
    ov.Anonymous.Anonymous.Offset = off as u32;
    ov.Anonymous.Anonymous.OffsetHigh = (off >> 32) as u32;
    ov.hEvent = win::event()?;
    let eof_or = |e: u32| {
        if e == ERROR_HANDLE_EOF {
            Ok(0)
        } else {
            Err(io::Error::from_raw_os_error(e as i32))
        }
    };
    // SAFETY: `buf` and `ov` outlive the read, which completes before this function returns:
    // either ReadFile fails without starting it, or GetOverlappedResult waits for it.
    if unsafe { ReadFile(h, buf.as_mut_ptr(), len, std::ptr::null_mut(), &mut ov) } == 0 {
        let e = unsafe { GetLastError() };
        if e != ERROR_IO_PENDING {
            return eof_or(e);
        }
    }
    let mut n = 0u32;
    // SAFETY: `ov` is the structure the read was started with; bWait = TRUE blocks until done.
    if unsafe { GetOverlappedResult(h, &ov, &mut n, 1) } == 0 {
        return eof_or(unsafe { GetLastError() });
    }
    Ok(n as usize)
}

/// Fills `buf` from `off`; end of file before that is an error.
pub fn read_exact_at(f: &File, mut buf: &mut [u8], mut off: u64) -> io::Result<()> {
    while !buf.is_empty() {
        match read_at(f, buf, off) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buf = &mut buf[n..];
                off += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Asks the OS to read `len` bytes at `off` into its cache ahead of positioned reads: `F_RDADVISE`
/// on macOS, `POSIX_FADV_WILLNEED` on Linux. Windows has no such request for a file handle (its
/// read-ahead hint, `PrefetchVirtualMemory`, takes mapped memory), so this is unsupported there.
#[cfg(target_os = "macos")]
pub fn readahead(f: &File, off: u64, len: u64) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let ra = libc::radvisory {
        ra_offset: off as libc::off_t,
        ra_count: len.min(i32::MAX as u64) as libc::c_int,
    };
    // SAFETY: F_RDADVISE reads a radvisory struct that outlives the call.
    if unsafe { libc::fcntl(f.as_raw_fd(), libc::F_RDADVISE, &ra) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn readahead(f: &File, off: u64, len: u64) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: plain syscall on an open fd.
    let r = unsafe {
        libc::posix_fadvise(
            f.as_raw_fd(),
            off as libc::off_t,
            len as libc::off_t,
            libc::POSIX_FADV_WILLNEED,
        )
    };
    if r != 0 {
        return Err(io::Error::from_raw_os_error(r));
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn readahead(_: &File, _: u64, _: u64) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "this OS has no read-ahead request for positioned reads; use --io mmap with --prefetch",
    ))
}

/// Maps a whole file with an access hint. Unix applies it to the mapping with `madvise`. Windows
/// has no hint for a mapping; the closest is opening the file with `FILE_FLAG_RANDOM_ACCESS` or
/// `FILE_FLAG_SEQUENTIAL_SCAN`, a hint to the cache manager, and whether the memory manager's
/// read-around honors it for mapped views is for the I/O study to measure.
pub fn map(path: &Path, advice: Advice) -> io::Result<Mmap> {
    #[cfg(unix)]
    {
        let file = File::open(path)?;
        // SAFETY: the bundle files are written once by `build` and never modified while mapped.
        let m = unsafe { Mmap::map(&file)? };
        match advice {
            Advice::Normal => {}
            Advice::Random => m.advise(memmap2::Advice::Random)?,
            Advice::Sequential => m.advise(memmap2::Advice::Sequential)?,
        }
        Ok(m)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_RANDOM_ACCESS, FILE_FLAG_SEQUENTIAL_SCAN,
        };
        let flags = match advice {
            Advice::Normal => 0,
            Advice::Random => FILE_FLAG_RANDOM_ACCESS,
            Advice::Sequential => FILE_FLAG_SEQUENTIAL_SCAN,
        };
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(flags)
            .open(path)?;
        // SAFETY: as above.
        unsafe { Mmap::map(&file) }
    }
}

/// Asks the OS to page in byte ranges of a map ahead of use: `MADV_WILLNEED` per range on Unix,
/// one `PrefetchVirtualMemory` call for all of them on Windows.
pub fn will_need(m: &Mmap, ranges: &[(u64, u64)]) -> io::Result<()> {
    #[cfg(unix)]
    {
        for &(s, e) in ranges {
            m.advise_range(memmap2::Advice::WillNeed, s as usize, (e - s) as usize)?;
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Memory::{PrefetchVirtualMemory, WIN32_MEMORY_RANGE_ENTRY};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let base = m.as_ptr();
        let entries: Vec<WIN32_MEMORY_RANGE_ENTRY> = ranges
            .iter()
            .filter(|&&(s, e)| e > s)
            .map(|&(s, e)| WIN32_MEMORY_RANGE_ENTRY {
                // SAFETY: callers pass ranges within the map.
                VirtualAddress: unsafe { base.add(s as usize) }.cast_mut().cast(),
                NumberOfBytes: (e - s) as usize,
            })
            .collect();
        if entries.is_empty() {
            return Ok(());
        }
        // SAFETY: every entry lies within the live map; the call only reads `entries`.
        let ok = unsafe {
            PrefetchVirtualMemory(GetCurrentProcess(), entries.len(), entries.as_ptr(), 0)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Process-wide page-in counters, for every mode (mmap faults count as major faults).
#[derive(Debug, Clone, Copy)]
pub struct Rusage {
    pub major_faults: i64,
    pub block_inputs: i64,
}

/// `getrusage` on Unix. Windows counts hard faults only through event tracing, so there is none.
#[cfg(unix)]
pub fn rusage() -> Option<Rusage> {
    // SAFETY: getrusage writes the whole struct; zeroed is a valid initial value.
    let mut r: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: r is a valid out-pointer.
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut r) };
    Some(Rusage {
        major_faults: r.ru_majflt,
        block_inputs: r.ru_inblock,
    })
}

#[cfg(not(unix))]
pub fn rusage() -> Option<Rusage> {
    None
}

#[cfg(windows)]
mod win {
    use std::cell::Cell;
    use std::io;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::CreateEventW;

    /// The calling thread's manual-reset event for overlapped reads, created on first use.
    pub fn event() -> io::Result<HANDLE> {
        struct Event(Cell<HANDLE>);
        impl Drop for Event {
            fn drop(&mut self) {
                if !self.0.get().is_null() {
                    // SAFETY: the event was created by this thread and is used by no one else.
                    unsafe { CloseHandle(self.0.get()) };
                }
            }
        }
        thread_local! {
            static EVENT: Event = const { Event(Cell::new(std::ptr::null_mut())) };
        }
        EVENT.with(|e| {
            if e.0.get().is_null() {
                // SAFETY: default security, manual reset, initially unsignaled, unnamed.
                let h = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
                if h.is_null() {
                    return Err(io::Error::last_os_error());
                }
                e.0.set(h);
            }
            Ok(e.0.get())
        })
    }
}
