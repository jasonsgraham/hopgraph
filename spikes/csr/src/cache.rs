//! The buffered I/O mode (architecture §1.3, M0-36): positioned reads that bypass the OS page
//! cache (`F_NOCACHE` on macOS, `O_DIRECT` on Linux) into a block cache of fixed capacity, the
//! cache a buffered-mode engine charges to `memory_limit`. Eviction is CLOCK, per shard.
//!
//! Readers copy out of the cache (no pinning), which is enough to measure the I/O pattern.
//! `prefetch` loads a set of missing blocks with parallel reads on dedicated I/O threads: the
//! closest macOS gets to asynchronous I/O, and the queue depth is the thread count.

use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};

/// Direct reads need buffers, offsets, and lengths aligned to the device's logical block.
pub const ALIGN: usize = 4096;

/// A file opened for reads that bypass the page cache where the platform allows it.
pub struct DirectFile {
    file: Arc<File>,
    id: u32,
    /// Whether the OS cache is actually bypassed (Linux falls back when O_DIRECT is refused).
    pub direct: bool,
}

impl DirectFile {
    pub fn open(path: &Path, id: u32) -> io::Result<Self> {
        let (file, direct) = open_uncached(path)?;
        Ok(Self {
            file: Arc::new(file),
            id,
            direct,
        })
    }

    /// Reads `out.len()` bytes at `off` without the block cache, through aligned bounce buffers.
    pub fn read_at(&self, off: u64, out: &mut [u8]) -> io::Result<()> {
        read_direct(&self.file, off, out)
    }
}

/// Reads `out.len()` bytes at `off` from a file opened by `open_uncached`, through an aligned
/// bounce buffer, so neither `off` nor `out` needs to be aligned.
pub fn read_direct(file: &File, off: u64, out: &mut [u8]) -> io::Result<()> {
    let mut buf = Aligned::new(out.len().min(1 << 20) + ALIGN);
    let mut done = 0;
    while done < out.len() {
        let pos = off + done as u64;
        let start = pos / ALIGN as u64 * ALIGN as u64;
        let skip = (pos - start) as usize;
        let got = read_full(file, start, buf.as_mut())?;
        if got <= skip {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let n = (got - skip).min(out.len() - done);
        out[done..done + n].copy_from_slice(&buf.as_mut()[skip..skip + n]);
        done += n;
    }
    Ok(())
}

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

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn open_uncached(path: &Path) -> io::Result<(File, bool)> {
    Ok((File::open(path)?, false))
}

/// Reads at an aligned offset until `buf` is full or the file ends; returns the bytes read.
fn read_full(file: &File, off: u64, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match file.read_at(&mut buf[got..], off + got as u64) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
        // A short read ends at EOF; with O_DIRECT the next read must start aligned.
        if got % ALIGN != 0 {
            break;
        }
    }
    Ok(got)
}

/// A heap buffer aligned for direct I/O.
pub struct Aligned {
    ptr: *mut u8,
    layout: Layout,
}

impl Aligned {
    pub fn new(len: usize) -> Self {
        let layout = Layout::from_size_align(len.next_multiple_of(ALIGN), ALIGN).unwrap();
        // SAFETY: the layout has a non-zero size.
        let ptr = unsafe { alloc_zeroed(layout) };
        assert!(!ptr.is_null(), "out of memory");
        Self { ptr, layout }
    }

    pub fn len(&self) -> usize {
        self.layout.size()
    }

    pub fn as_mut(&mut self) -> &mut [u8] {
        // SAFETY: ptr is a live allocation of layout.size() initialized bytes, owned by self.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.layout.size()) }
    }

    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: as in as_mut.
        unsafe { std::slice::from_raw_parts(self.ptr, self.layout.size()) }
    }
}

impl Drop for Aligned {
    fn drop(&mut self) {
        // SAFETY: allocated in new() with this layout.
        unsafe { dealloc(self.ptr, self.layout) }
    }
}

struct Shard {
    slot_of: HashMap<u64, u32>,
    keys: Vec<u64>,
    referenced: Vec<bool>,
    data: Vec<u8>,
    hand: usize,
    hits: u64,
    misses: u64,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub prefetched: u64,
    pub capacity_bytes: u64,
    pub block_bytes: u64,
    /// Every file opened bypasses the OS page cache.
    pub direct: bool,
}

/// The cache's blocks, shared with the I/O threads.
struct Store {
    block: usize,
    slots: usize,
    shards: Vec<Mutex<Shard>>,
}

impl Store {
    fn shard(&self, key: u64) -> &Mutex<Shard> {
        let h = key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
        &self.shards[h as usize % self.shards.len()]
    }

    fn copy_if_cached(&self, key: u64, skip: usize, dst: &mut [u8]) -> bool {
        let mut s = self.shard(key).lock().unwrap();
        match s.slot_of.get(&key).copied() {
            Some(slot) => {
                let slot = slot as usize;
                s.referenced[slot] = true;
                let at = slot * self.block + skip;
                dst.copy_from_slice(&s.data[at..at + dst.len()]);
                s.hits += 1;
                true
            }
            None => {
                s.misses += 1;
                false
            }
        }
    }

    fn contains(&self, key: u64) -> bool {
        self.shard(key).lock().unwrap().slot_of.contains_key(&key)
    }

    /// Reads block `b` of `file` (outside any lock).
    fn fetch(&self, file: &File, b: u64) -> io::Result<Aligned> {
        let mut buf = Aligned::new(self.block);
        read_full(file, b * self.block as u64, buf.as_mut())?;
        Ok(buf)
    }

    fn insert(&self, key: u64, bytes: &[u8]) {
        let mut s = self.shard(key).lock().unwrap();
        if s.slot_of.contains_key(&key) {
            return; // another thread loaded it meanwhile
        }
        let slot = if s.keys.len() < self.slots {
            s.keys.push(key);
            s.referenced.push(false);
            s.keys.len() - 1
        } else {
            // CLOCK: skip (and clear) referenced slots until an unreferenced one turns up.
            loop {
                let h = s.hand;
                s.hand = (h + 1) % self.slots;
                if s.referenced[h] {
                    s.referenced[h] = false;
                } else {
                    let old = s.keys[h];
                    s.slot_of.remove(&old);
                    s.keys[h] = key;
                    break h;
                }
            }
        };
        s.slot_of.insert(key, slot as u32);
        s.data[slot * self.block..(slot + 1) * self.block].copy_from_slice(&bytes[..self.block]);
    }
}

/// One block for an I/O thread to load, and the batch it belongs to.
struct Job {
    file: Arc<File>,
    key: u64,
    block: u64,
    batch: Arc<Batch>,
}

/// A prefetch batch: blocks still outstanding, and the first error.
struct Batch {
    state: Mutex<(usize, Option<io::Error>)>,
    done: Condvar,
}

pub struct BlockCache {
    store: Arc<Store>,
    next_file: AtomicU32,
    prefetched: AtomicU64,
    direct: AtomicBool,
    jobs: mpsc::Sender<Job>,
    pub queue_depth: usize,
}

impl std::fmt::Debug for BlockCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = &self.store;
        write!(
            f,
            "BlockCache({} × {} B)",
            s.slots * s.shards.len(),
            s.block
        )
    }
}

impl BlockCache {
    /// A cache of about `capacity` bytes in blocks of `block` bytes (a multiple of ALIGN), with
    /// `queue_depth` I/O threads for prefetching. The threads exit when the cache is dropped.
    pub fn new(capacity: usize, block: usize, queue_depth: usize) -> Self {
        assert!(
            block >= ALIGN && block.is_multiple_of(ALIGN),
            "block size must be a multiple of {ALIGN}"
        );
        let total = (capacity / block).max(1);
        let shards = total.min(256);
        let slots = total / shards;
        let store = Arc::new(Store {
            block,
            slots,
            shards: (0..shards)
                .map(|_| {
                    Mutex::new(Shard {
                        slot_of: HashMap::with_capacity(slots),
                        keys: Vec::with_capacity(slots),
                        referenced: Vec::with_capacity(slots),
                        // Zeroed allocations are mapped lazily: memory is used as blocks arrive.
                        data: vec![0; slots * block],
                        hand: 0,
                        hits: 0,
                        misses: 0,
                    })
                })
                .collect(),
        });
        let queue_depth = queue_depth.max(1);
        let (jobs, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for i in 0..queue_depth {
            let (rx, store) = (Arc::clone(&rx), Arc::clone(&store));
            std::thread::Builder::new()
                .name(format!("io-{i}"))
                .spawn(move || {
                    loop {
                        let job = rx.lock().unwrap().recv();
                        let Ok(job) = job else { return };
                        let loaded = store.fetch(&job.file, job.block);
                        if let Ok(buf) = &loaded {
                            store.insert(job.key, buf.as_slice());
                        }
                        let mut st = job.batch.state.lock().unwrap();
                        st.0 -= 1;
                        if let Err(e) = loaded {
                            st.1.get_or_insert(e);
                        }
                        if st.0 == 0 {
                            job.batch.done.notify_all();
                        }
                    }
                })
                .expect("I/O thread");
        }
        Self {
            store,
            next_file: AtomicU32::new(0),
            prefetched: AtomicU64::new(0),
            direct: AtomicBool::new(true),
            jobs,
            queue_depth,
        }
    }

    pub fn open(&self, path: &Path) -> io::Result<DirectFile> {
        let f = DirectFile::open(path, self.next_file.fetch_add(1, Ordering::Relaxed))?;
        if !f.direct {
            self.direct.store(false, Ordering::Relaxed);
        }
        Ok(f)
    }

    pub fn stats(&self) -> CacheStats {
        let s = &self.store;
        let (mut hits, mut misses) = (0, 0);
        for sh in &s.shards {
            let sh = sh.lock().unwrap();
            hits += sh.hits;
            misses += sh.misses;
        }
        CacheStats {
            hits,
            misses,
            prefetched: self.prefetched.load(Ordering::Relaxed),
            capacity_bytes: (s.slots * s.shards.len() * s.block) as u64,
            block_bytes: s.block as u64,
            direct: self.direct.load(Ordering::Relaxed),
        }
    }

    fn key(f: &DirectFile, block: u64) -> u64 {
        (u64::from(f.id) << 40) | block
    }

    /// Copies `out.len()` bytes at byte `off` of `f` through the cache.
    pub fn read(&self, f: &DirectFile, off: u64, out: &mut [u8]) -> io::Result<()> {
        let s = &self.store;
        let block = s.block as u64;
        let mut done = 0usize;
        while done < out.len() {
            let pos = off + done as u64;
            let b = pos / block;
            let skip = (pos - b * block) as usize;
            let n = (s.block - skip).min(out.len() - done);
            let dst = &mut out[done..done + n];
            let key = Self::key(f, b);
            if !s.copy_if_cached(key, skip, dst) {
                let buf = s.fetch(&f.file, b)?;
                dst.copy_from_slice(&buf.as_slice()[skip..skip + n]);
                s.insert(key, buf.as_slice());
            }
            done += n;
        }
        Ok(())
    }

    /// Loads the blocks covering the byte ranges that are not cached yet, `queue_depth` at a
    /// time, and waits for all of them.
    pub fn prefetch(&self, f: &DirectFile, ranges: &[(u64, u64)]) -> io::Result<()> {
        let block = self.store.block as u64;
        let mut want: Vec<u64> = ranges
            .iter()
            .filter(|(s, e)| e > s)
            .flat_map(|&(s, e)| s / block..=(e - 1) / block)
            .collect();
        want.sort_unstable();
        want.dedup();
        want.retain(|&b| !self.store.contains(Self::key(f, b)));
        if want.is_empty() {
            return Ok(());
        }
        self.prefetched
            .fetch_add(want.len() as u64, Ordering::Relaxed);
        let batch = Arc::new(Batch {
            state: Mutex::new((want.len(), None)),
            done: Condvar::new(),
        });
        for b in want {
            let job = Job {
                file: Arc::clone(&f.file),
                key: Self::key(f, b),
                block: b,
                batch: Arc::clone(&batch),
            };
            self.jobs
                .send(job)
                .expect("the I/O threads live as long as the cache");
        }
        let mut st = batch.state.lock().unwrap();
        while st.0 > 0 {
            st = batch.done.wait(st).unwrap();
        }
        st.1.take().map_or(Ok(()), Err)
    }
}

/// Process-wide page-in counters, for every mode (mmap faults count as major faults).
#[derive(Debug, Clone, Copy)]
pub struct Rusage {
    pub major_faults: i64,
    pub block_inputs: i64,
}

pub fn rusage() -> Rusage {
    // SAFETY: getrusage writes the whole struct; zeroed is a valid initial value.
    let mut r: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: r is a valid out-pointer.
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut r) };
    Rusage {
        major_faults: r.ru_majflt,
        block_inputs: r.ru_inblock,
    }
}
