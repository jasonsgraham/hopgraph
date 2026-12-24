//! The operating-system side of reading files ([decision 0008](../../../decisions/0008-io-mode.md)):
//! read-only maps with access hints, read-ahead for mapped ranges, positioned reads with
//! read-ahead, and zero-padded copies of a last partial block, for macOS, Linux, and Windows.
//!
//! `hopgraph-storage`'s VFS builds its backends on these; the extension host maps reader inputs
//! with them. Every file here is opened for reading only, so the OS refuses any write through it.
//!
//! Windows has no `pread`. A positioned `ReadFile` on a handle opened for synchronous I/O is
//! serialized per handle, so threads sharing a file would take turns. [`ReadOnlyFile`] therefore
//! opens with `FILE_FLAG_OVERLAPPED` and waits for each read on a per-thread event.

use std::fs::File;
use std::io;
use std::ops::{Deref, Range};
use std::path::Path;

/// How a map will be read. Windows takes the hint when the file is opened for the map, so it
/// is fixed for the map's life on every platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advice {
    /// No hint: the OS's default read-around.
    Normal,
    /// Neighbor lists, feature columns, index probes: `MADV_RANDOM`, or
    /// `FILE_FLAG_RANDOM_ACCESS` on Windows. Pair with [`Map::will_need`] for each frontier
    /// or batch.
    Random,
    /// Whole-file passes over a file that fits in memory: `MADV_SEQUENTIAL`, or
    /// `FILE_FLAG_SEQUENTIAL_SCAN` on Windows.
    Sequential,
}

/// A file opened for reading only, shareable across threads for positioned reads.
#[derive(Debug)]
pub struct ReadOnlyFile {
    file: File,
    len: u64,
}

impl ReadOnlyFile {
    /// Opens `path` for reading. On Windows the handle allows concurrent positioned reads and
    /// lets other processes read, rename, and delete the file, as Unix does.
    pub fn open(path: &Path) -> io::Result<ReadOnlyFile> {
        let file = platform::open_read(path)?;
        let len = file.metadata()?.len();
        Ok(ReadOnlyFile { file, len })
    }

    /// The file's length when it was opened. Files read through this module are written once
    /// and never change while open.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the file is empty.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The open file, for metadata.
    pub fn file(&self) -> &File {
        &self.file
    }

    /// Reads up to `buffer.len()` bytes at `offset`; fewer only at the end of the file.
    pub fn read_at(&self, offset: u64, buffer: &mut [u8]) -> io::Result<usize> {
        let mut done = 0;
        while done < buffer.len() {
            match platform::read_at(&self.file, &mut buffer[done..], offset + done as u64) {
                Ok(0) => break,
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(done)
    }

    /// Fills `buffer` from `offset`; the end of the file before that is `UnexpectedEof`.
    pub fn read_exact_at(&self, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
        if self.read_at(offset, buffer)? < buffer.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(())
    }

    /// Asks the OS to read `range` into its cache ahead of positioned reads: `F_RDADVISE` on
    /// macOS, `POSIX_FADV_WILLNEED` on Linux. Returns `false` where the OS has no such request
    /// for a file handle (Windows); the reads then run without it.
    pub fn read_ahead(&self, range: Range<u64>) -> io::Result<bool> {
        let range = clamp(range, self.len);
        if range.is_empty() {
            return Ok(true);
        }
        platform::read_ahead(&self.file, range)
    }

    /// Maps the whole file read-only with an access hint.
    pub fn map(&self, advice: Advice) -> io::Result<Map> {
        platform::map(&self.file, self.len, advice).map(|map| Map { map })
    }
}

/// A read-only map of a whole file. Dereferences to its bytes.
#[derive(Debug)]
pub struct Map {
    map: memmap2::Mmap,
}

impl Map {
    /// The mapped bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.map
    }

    /// Asks the OS to page in byte ranges ahead of use, such as a k-hop frontier's neighbor
    /// lists or a batch of feature rows: `MADV_WILLNEED` per range on Unix, one
    /// `PrefetchVirtualMemory` call for all of them on Windows. Ranges are clamped to the map;
    /// empty ones are skipped.
    pub fn will_need(&self, ranges: &[Range<u64>]) -> io::Result<()> {
        let len = self.map.len() as u64;
        platform::will_need(
            &self.map,
            ranges
                .iter()
                .map(|r| clamp(r.clone(), len))
                .filter(|r| !r.is_empty()),
        )
    }
}

impl Deref for Map {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.map
    }
}

/// `bytes` split for kernels that read whole blocks: the whole blocks in place, and the last
/// partial block copied into a zero-padded block so nothing reads past the end of a map.
#[derive(Debug)]
pub struct Blocks<'a> {
    /// The whole blocks, in place.
    pub whole: &'a [u8],
    /// One block holding the trailing bytes and zeros after them; empty when `bytes` is a
    /// whole number of blocks.
    pub tail: Box<[u8]>,
    /// How many of `tail`'s bytes are data.
    pub tail_len: usize,
}

impl Blocks<'_> {
    /// Splits `bytes` into whole blocks of `block` bytes and a padded tail.
    ///
    /// # Panics
    ///
    /// If `block` is 0.
    pub fn split(bytes: &[u8], block: usize) -> Blocks<'_> {
        assert!(block > 0, "a block has at least one byte");
        let whole_len = bytes.len() - bytes.len() % block;
        let (whole, rest) = bytes.split_at(whole_len);
        let tail = if rest.is_empty() {
            Box::default()
        } else {
            let mut tail = vec![0u8; block].into_boxed_slice();
            tail[..rest.len()].copy_from_slice(rest);
            tail
        };
        Blocks {
            whole,
            tail,
            tail_len: rest.len(),
        }
    }
}

/// Memory the OS can hand out right now without swapping: what a sequential scan's pages can
/// occupy in the page cache. Linux: `MemAvailable`, capped by the cgroup's remaining headroom.
/// macOS: free, inactive, and purgeable pages. Windows: available physical memory, capped by
/// the job object's remaining commit. Decision 0008 scans files larger than this with
/// positioned reads.
pub fn free_memory() -> u64 {
    platform::free_memory()
}

fn clamp(range: Range<u64>, len: u64) -> Range<u64> {
    range.start.min(len)..range.end.min(len)
}

#[cfg(unix)]
mod platform {
    use super::Advice;
    use std::fs::File;
    use std::io;
    use std::ops::Range;
    use std::path::Path;

    pub(super) fn open_read(path: &Path) -> io::Result<File> {
        File::open(path)
    }

    pub(super) fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        std::os::unix::fs::FileExt::read_at(file, buffer, offset)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn read_ahead(file: &File, range: Range<u64>) -> io::Result<bool> {
        use std::os::fd::AsRawFd;
        // F_RDADVISE takes an i32 count; ask in pieces.
        let mut start = range.start;
        while start < range.end {
            let count = (range.end - start).min(1 << 30);
            let advice = libc::radvisory {
                ra_offset: start as libc::off_t,
                ra_count: count as libc::c_int,
            };
            // SAFETY: F_RDADVISE reads a radvisory struct that outlives the call.
            if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_RDADVISE, &advice) } == -1 {
                return Err(io::Error::last_os_error());
            }
            start += count;
        }
        Ok(true)
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn read_ahead(file: &File, range: Range<u64>) -> io::Result<bool> {
        use std::os::fd::AsRawFd;
        // SAFETY: a plain system call on an open descriptor.
        let rc = unsafe {
            libc::posix_fadvise(
                file.as_raw_fd(),
                range.start as libc::off_t,
                (range.end - range.start) as libc::off_t,
                libc::POSIX_FADV_WILLNEED,
            )
        };
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        Ok(true)
    }

    pub(super) fn map(file: &File, _len: u64, advice: Advice) -> io::Result<memmap2::Mmap> {
        // SAFETY: files read through this module are written once and never modified while
        // open (bundle-format.md; readers' inputs are the caller's to keep still).
        let map = unsafe { memmap2::MmapOptions::new().map(file)? };
        match advice {
            Advice::Normal => {}
            Advice::Random => map.advise(memmap2::Advice::Random)?,
            Advice::Sequential => map.advise(memmap2::Advice::Sequential)?,
        }
        Ok(map)
    }

    pub(super) fn will_need(
        map: &memmap2::Mmap,
        ranges: impl Iterator<Item = Range<u64>>,
    ) -> io::Result<()> {
        for range in ranges {
            map.advise_range(
                memmap2::Advice::WillNeed,
                range.start as usize,
                (range.end - range.start) as usize,
            )?;
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub(super) fn free_memory() -> u64 {
        let available = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|m| meminfo_available(&m))
            .unwrap_or_else(crate::system::available_memory);
        let headroom = std::fs::read_to_string("/proc/self/cgroup")
            .ok()
            .and_then(|c| crate::system::cgroup_headroom(&c, Path::new("/sys/fs/cgroup")));
        headroom.map_or(available, |h| available.min(h))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn meminfo_available(meminfo: &str) -> Option<u64> {
        let line = meminfo.lines().find(|l| l.starts_with("MemAvailable:"))?;
        let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kib * 1024)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn free_memory() -> u64 {
        // SAFETY: vm_statistics64 is plain data; the count is its size in integers, as
        // host_statistics64 requires.
        unsafe {
            let mut stats: libc::vm_statistics64 = std::mem::zeroed();
            let mut count = libc::HOST_VM_INFO64_COUNT;
            #[allow(deprecated)]
            let host = libc::mach_host_self();
            let rc = libc::host_statistics64(
                host,
                libc::HOST_VM_INFO64,
                (&raw mut stats).cast(),
                &raw mut count,
            );
            if rc != libc::KERN_SUCCESS {
                return crate::system::available_memory();
            }
            let page = libc::sysconf(libc::_SC_PAGESIZE) as u64;
            // free_count includes the speculative pages; inactive and purgeable pages are
            // reclaimed before anything is swapped.
            (u64::from(stats.free_count)
                + u64::from(stats.inactive_count)
                + u64::from(stats.purgeable_count))
                * page
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::Advice;
    use std::fs::File;
    use std::io;
    use std::ops::Range;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::Path;
    use windows_sys::Win32::Foundation::{
        ERROR_HANDLE_EOF, ERROR_IO_PENDING, GENERIC_READ, GetLastError, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_OVERLAPPED, FILE_FLAG_RANDOM_ACCESS, FILE_FLAG_SEQUENTIAL_SCAN,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, ReOpenFile,
    };

    const SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

    pub(super) fn open_read(path: &Path) -> io::Result<File> {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(SHARE)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .open(path)
    }

    pub(super) fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        use windows_sys::Win32::Storage::FileSystem::ReadFile;
        use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};

        let handle = file.as_raw_handle();
        // One read moves at most 1 GiB; callers loop.
        let len = buffer.len().min(1 << 30) as u32;
        // SAFETY: OVERLAPPED is plain data; all zeros is its documented initial state.
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.Anonymous.Anonymous.Offset = offset as u32;
        overlapped.Anonymous.Anonymous.OffsetHigh = (offset >> 32) as u32;
        overlapped.hEvent = event()?;
        let eof_or = |code: u32| {
            if code == ERROR_HANDLE_EOF {
                Ok(0)
            } else {
                Err(io::Error::from_raw_os_error(code as i32))
            }
        };
        // SAFETY: `buffer` and `overlapped` outlive the read, which completes before this
        // returns: either ReadFile fails without starting it, or GetOverlappedResult waits.
        if unsafe {
            ReadFile(
                handle,
                buffer.as_mut_ptr(),
                len,
                std::ptr::null_mut(),
                &mut overlapped,
            )
        } == 0
        {
            // SAFETY: no preconditions.
            let code = unsafe { GetLastError() };
            if code != ERROR_IO_PENDING {
                return eof_or(code);
            }
        }
        let mut n = 0u32;
        // SAFETY: the structure the read started with; bWait = TRUE blocks until it is done.
        if unsafe { GetOverlappedResult(handle, &overlapped, &mut n, 1) } == 0 {
            // SAFETY: no preconditions.
            return eof_or(unsafe { GetLastError() });
        }
        Ok(n as usize)
    }

    pub(super) fn read_ahead(_: &File, _: Range<u64>) -> io::Result<bool> {
        Ok(false)
    }

    pub(super) fn map(file: &File, _len: u64, advice: Advice) -> io::Result<memmap2::Mmap> {
        let flags = match advice {
            Advice::Normal => 0,
            Advice::Random => FILE_FLAG_RANDOM_ACCESS,
            Advice::Sequential => FILE_FLAG_SEQUENTIAL_SCAN,
        };
        // The hint is an open flag on Windows; reopen the same file (not the path, which may
        // have been renamed) with it. The map keeps the section alive after the handle closes.
        // SAFETY: a valid handle; the result is checked and owned below.
        let handle = unsafe { ReOpenFile(file.as_raw_handle(), GENERIC_READ, SHARE, flags) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a fresh handle that nothing else owns.
        let hinted = File::from(unsafe { OwnedHandle::from_raw_handle(handle) });
        // SAFETY: as on Unix: the file is never modified while open.
        unsafe { memmap2::MmapOptions::new().map(&hinted) }
    }

    pub(super) fn will_need(
        map: &memmap2::Mmap,
        ranges: impl Iterator<Item = Range<u64>>,
    ) -> io::Result<()> {
        use windows_sys::Win32::System::Memory::{PrefetchVirtualMemory, WIN32_MEMORY_RANGE_ENTRY};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let base = map.as_ptr();
        let entries: Vec<WIN32_MEMORY_RANGE_ENTRY> = ranges
            .map(|r| WIN32_MEMORY_RANGE_ENTRY {
                // SAFETY: ranges are clamped to the map.
                VirtualAddress: unsafe { base.add(r.start as usize) }.cast_mut().cast(),
                NumberOfBytes: (r.end - r.start) as usize,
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

    pub(super) fn free_memory() -> u64 {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: MEMORYSTATUSEX is plain data; dwLength is set as the API requires.
        let available = unsafe {
            let mut status: MEMORYSTATUSEX = std::mem::zeroed();
            status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut status) == 0 {
                return crate::system::available_memory();
            }
            status.ullAvailPhys
        };
        crate::system::job_headroom().map_or(available, |h| available.min(h))
    }

    /// The calling thread's manual-reset event for overlapped reads, created on first use.
    fn event() -> io::Result<windows_sys::Win32::Foundation::HANDLE> {
        use std::cell::Cell;
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::System::Threading::CreateEventW;

        struct Event(Cell<HANDLE>);
        impl Drop for Event {
            fn drop(&mut self) {
                if !self.0.get().is_null() {
                    // SAFETY: this thread created the event and nothing else uses it.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("hopgraph-io-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn maps_and_reads_agree_under_every_hint() {
        let bytes: Vec<u8> = (0..100_000u32).map(|i| (i * 7) as u8).collect();
        let path = fixture("hints.bin", &bytes);
        let file = ReadOnlyFile::open(&path).unwrap();
        assert_eq!(file.len(), bytes.len() as u64);
        for advice in [Advice::Normal, Advice::Random, Advice::Sequential] {
            let map = file.map(advice).unwrap();
            assert_eq!(map.bytes(), &bytes[..]);
            map.will_need(&[0..10, 4096..70_000, 90_000..200_000, 5..5])
                .unwrap();
        }
        let mut buffer = vec![0u8; 5000];
        file.read_exact_at(99_000, &mut buffer[..1000]).unwrap();
        assert_eq!(&buffer[..1000], &bytes[99_000..]);
        assert_eq!(file.read_at(99_000, &mut buffer).unwrap(), 1000);
        assert_eq!(file.read_at(200_000, &mut buffer).unwrap(), 0);
        let eof = file.read_exact_at(99_500, &mut buffer).unwrap_err();
        assert_eq!(eof.kind(), io::ErrorKind::UnexpectedEof);
        let supported = file.read_ahead(0..200_000).unwrap();
        assert_eq!(supported, !cfg!(windows));
    }

    #[test]
    fn concurrent_positioned_reads_see_their_own_ranges() {
        let bytes: Vec<u8> = (0..1u32 << 20).map(|i| (i % 251) as u8).collect();
        let path = fixture("concurrent.bin", &bytes);
        let file = ReadOnlyFile::open(&path).unwrap();
        std::thread::scope(|s| {
            for t in 0..8u64 {
                let (file, bytes) = (&file, &bytes);
                s.spawn(move || {
                    let mut buffer = vec![0u8; 4093];
                    for i in 0..64u64 {
                        let offset = (t * 131_071 + i * 16_381) % (bytes.len() as u64 - 4093);
                        file.read_exact_at(offset, &mut buffer).unwrap();
                        assert_eq!(&buffer[..], &bytes[offset as usize..][..4093]);
                    }
                });
            }
        });
    }

    #[test]
    fn an_empty_file_maps_to_no_bytes() {
        let path = fixture("empty.bin", b"");
        let file = ReadOnlyFile::open(&path).unwrap();
        let map = file.map(Advice::Random).unwrap();
        assert!(map.is_empty());
        map.will_need(&[0..100, 200..300]).unwrap();
    }

    #[test]
    fn the_last_partial_block_is_copied_and_zero_padded() {
        let bytes: Vec<u8> = (1..=150u8).collect();
        let blocks = Blocks::split(&bytes, 64);
        assert_eq!(blocks.whole, &bytes[..128]);
        assert_eq!(blocks.tail_len, 22);
        assert_eq!(blocks.tail.len(), 64);
        assert_eq!(&blocks.tail[..22], &bytes[128..]);
        assert!(blocks.tail[22..].iter().all(|&b| b == 0));

        let exact = Blocks::split(&bytes[..128], 64);
        assert_eq!(exact.whole.len(), 128);
        assert!(exact.tail.is_empty());
        assert_eq!(exact.tail_len, 0);

        let short = Blocks::split(&bytes[..3], 64);
        assert!(short.whole.is_empty());
        assert_eq!((short.tail.len(), short.tail_len), (64, 3));
    }

    #[test]
    fn free_memory_is_positive_and_within_the_process_limit() {
        let free = free_memory();
        assert!(free > 0);
        assert!(free <= crate::system::available_memory(), "{free}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn meminfo_parsing_reads_mem_available() {
        let text = "MemTotal:       16000000 kB\nMemFree:  100 kB\nMemAvailable:    8000000 kB\n";
        assert_eq!(platform::meminfo_available(text), Some(8_000_000 * 1024));
        assert_eq!(platform::meminfo_available("MemTotal: 1 kB\n"), None);
    }
}
