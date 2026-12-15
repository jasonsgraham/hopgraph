//! Partition files and their two readers.
//!
//! A partition `<name>` (`out`, `in`, or `both`) is stored as:
//!
//! - `<name>.offsets`: u64 × (n + 1), entry offsets (shared by both encodings);
//! - `<name>.fixed`: u32 per entry (fixed-width encoding);
//! - `<name>.blocks` and `<name>.words`: block headers and packed words (packed encoding).
//!
//! All little-endian; every file starts at offset 0, so mmap gives page-aligned arrays.
//! `Io::Mmap` maps the files, with an optional `madvise` hint. `Io::Pread` keeps only the offsets
//! in memory and reads neighbor data with positioned reads into per-thread buffers, through the OS
//! page cache and with no cache of its own. `Io::Buffered` does the same with reads that bypass the
//! page cache, through a `BlockCache`. `Io::Uring` reads a whole frontier or batch at once through
//! io_uring (Linux), with or without the page cache (M0-36).

use crate::cache::{self, BlockCache, DirectFile};
use crate::pack::{BlockHeader, Decoder};
use crate::uring::{self, Batch};
use memmap2::Mmap;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::Arc;

#[cfg(not(target_endian = "little"))]
compile_error!("the spike's files are little-endian and read in place");

#[derive(Clone, Debug)]
pub enum Io {
    Mmap(Advice),
    Pread,
    Buffered(Arc<BlockCache>),
    /// Batched reads with up to `depth` in flight per thread; `direct` bypasses the page cache.
    Uring {
        direct: bool,
        depth: usize,
    },
}

/// The `madvise` hint for a whole mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advice {
    Normal,
    Random,
    Sequential,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Fixed,
    Packed,
}

/// A read-only array of `T`: mapped, or read on demand (through the OS cache or the block cache,
/// or in batches through io_uring).
pub enum Array<T> {
    Map(Mmap, std::marker::PhantomData<T>),
    File(File, usize),
    Cached(DirectFile, Arc<BlockCache>, usize),
    Ring {
        file: File,
        direct: bool,
        depth: usize,
        n: usize,
    },
}

impl<T: Copy> Array<T> {
    pub fn open(path: &Path, io: &Io) -> io::Result<Self> {
        let file = File::open(path)?;
        let bytes = file.metadata()?.len() as usize;
        assert_eq!(
            bytes % size_of::<T>(),
            0,
            "{} has a partial element",
            path.display()
        );
        Ok(match io {
            // SAFETY: the bundle files are written once by `build` and never modified while mapped.
            Io::Mmap(advice) if bytes > 0 => {
                let m = unsafe { Mmap::map(&file)? };
                match advice {
                    Advice::Normal => {}
                    Advice::Random => m.advise(memmap2::Advice::Random)?,
                    Advice::Sequential => m.advise(memmap2::Advice::Sequential)?,
                }
                Array::Map(m, std::marker::PhantomData)
            }
            Io::Buffered(cache) => {
                Array::Cached(cache.open(path)?, Arc::clone(cache), bytes / size_of::<T>())
            }
            &Io::Uring { direct, depth } => {
                let file = if direct {
                    let (f, ok) = cache::open_uncached(path)?;
                    if !ok {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            format!("{}: the filesystem refuses O_DIRECT", path.display()),
                        ));
                    }
                    f
                } else {
                    file
                };
                Array::Ring {
                    file,
                    direct,
                    depth,
                    n: bytes / size_of::<T>(),
                }
            }
            _ => Array::File(file, bytes / size_of::<T>()),
        })
    }

    pub fn len(&self) -> usize {
        match self {
            Array::Map(m, _) => m.len() / size_of::<T>(),
            Array::File(_, n) | Array::Cached(_, _, n) | Array::Ring { n, .. } => *n,
        }
    }

    pub fn mapped(&self) -> Option<&[T]> {
        match self {
            // SAFETY: the map is page-aligned (so aligned for T), a whole number of Ts long, and
            // T is a plain-old-data type (u32, u64, BlockHeader) valid for any bit pattern.
            Array::Map(m, _) => {
                Some(unsafe { std::slice::from_raw_parts(m.as_ptr().cast::<T>(), self.len()) })
            }
            Array::File(..) | Array::Cached(..) | Array::Ring { .. } => None,
        }
    }

    /// Elements `lo..hi`, from the map or read into `buf`.
    pub fn slice<'a>(&'a self, lo: usize, hi: usize, buf: &'a mut Vec<T>) -> &'a [T]
    where
        T: Default,
    {
        self.read_into(lo, hi, buf, true)
    }

    /// Like `slice`, but a buffered array reads around its block cache (for scans).
    pub fn slice_uncached<'a>(&'a self, lo: usize, hi: usize, buf: &'a mut Vec<T>) -> &'a [T]
    where
        T: Default,
    {
        self.read_into(lo, hi, buf, false)
    }

    fn read_into<'a>(&'a self, lo: usize, hi: usize, buf: &'a mut Vec<T>, cached: bool) -> &'a [T]
    where
        T: Default,
    {
        if let Some(m) = self.mapped() {
            return &m[lo..hi];
        }
        buf.clear();
        buf.resize(hi - lo, T::default());
        // SAFETY: T is plain old data; the buffer is exactly (hi - lo) elements.
        let bytes = unsafe {
            std::slice::from_raw_parts_mut(
                buf.as_mut_ptr().cast::<u8>(),
                (hi - lo) * size_of::<T>(),
            )
        };
        let off = (lo * size_of::<T>()) as u64;
        match self {
            Array::Map(..) => unreachable!(),
            Array::File(f, _) => f.read_exact_at(bytes, off).expect("pread"),
            Array::Cached(f, c, _) if cached => c.read(f, off, bytes).expect("buffered read"),
            Array::Cached(f, _, _) => f.read_at(off, bytes).expect("direct read"),
            Array::Ring {
                file,
                direct: false,
                ..
            } => file.read_exact_at(bytes, off).expect("pread"),
            Array::Ring { file, .. } => cache::read_direct(file, off, bytes).expect("direct read"),
        }
        buf
    }

    pub fn read_all(&self) -> Vec<T>
    where
        T: Default,
    {
        let mut v = Vec::new();
        self.slice_uncached(0, self.len(), &mut v).to_vec()
    }

    /// Asks for byte ranges ahead of use: `MADV_WILLNEED` for a map, read-ahead into the OS cache
    /// for pread (`F_RDADVISE` on macOS, `POSIX_FADV_WILLNEED` on Linux), parallel loads into the
    /// block cache for buffered mode.
    pub fn prefetch(&self, ranges: &[(u64, u64)]) -> io::Result<()> {
        match self {
            Array::Map(m, _) => {
                for &(s, e) in ranges {
                    m.advise_range(memmap2::Advice::WillNeed, s as usize, (e - s) as usize)?;
                }
                Ok(())
            }
            Array::File(f, _) => {
                for &(s, e) in ranges {
                    os_readahead(f, s, e - s)?;
                }
                Ok(())
            }
            Array::Cached(f, c, _) => c.prefetch(f, ranges),
            Array::Ring { .. } => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "uring arrays are read in batches (read_batch), not prefetched",
            )),
        }
    }

    /// Whether this array is read in batches (`Io::Uring`).
    pub fn batched(&self) -> bool {
        matches!(self, Array::Ring { .. })
    }

    /// Reads every byte range requested in `b` (`Io::Uring` only).
    pub fn read_batch(&self, b: &mut Batch) -> io::Result<()> {
        match self {
            Array::Ring {
                file,
                direct,
                depth,
                ..
            } => b.read(file, *direct, *depth),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "batched reads need --io uring or uring-direct",
            )),
        }
    }
}

#[cfg(target_os = "macos")]
fn os_readahead(f: &File, off: u64, len: u64) -> io::Result<()> {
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
fn os_readahead(f: &File, off: u64, len: u64) -> io::Result<()> {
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
fn os_readahead(_: &File, _: u64, _: u64) -> io::Result<()> {
    Ok(())
}

/// Offsets stay mapped in mmap mode and are read into memory in pread mode (the directory is
/// 8 bytes per node, small next to the neighbors, and needed for every access).
enum Offsets {
    Map(Array<u64>),
    Vec(Vec<u64>),
}

pub struct Partition {
    pub n: u32,
    offsets: Offsets,
    encoding: Encoding,
    fixed: Option<Array<u32>>,
    blocks: Option<Array<BlockHeader>>,
    words: Option<Array<u32>>,
}

impl Partition {
    pub fn open(dir: &Path, name: &str, io: &Io, encoding: Encoding) -> io::Result<Self> {
        let path = dir.join(format!("{name}.offsets"));
        let offsets = match io {
            Io::Mmap(_) => Offsets::Map(Array::open(&path, io)?),
            // The directory goes to memory, read plainly: it must not occupy the block cache.
            Io::Pread | Io::Buffered(_) | Io::Uring { .. } => {
                Offsets::Vec(Array::<u64>::open(&path, &Io::Pread)?.read_all())
            }
        };
        let n = match &offsets {
            Offsets::Map(a) => a.len() - 1,
            Offsets::Vec(v) => v.len() - 1,
        } as u32;
        let (fixed, blocks, words) = match encoding {
            Encoding::Fixed => (
                Some(Array::open(&dir.join(format!("{name}.fixed")), io)?),
                None,
                None,
            ),
            Encoding::Packed => (
                None,
                Some(Array::open(&dir.join(format!("{name}.blocks")), io)?),
                Some(Array::open(&dir.join(format!("{name}.words")), io)?),
            ),
        };
        Ok(Self {
            n,
            offsets,
            encoding,
            fixed,
            blocks,
            words,
        })
    }

    pub fn offsets(&self) -> &[u64] {
        match &self.offsets {
            Offsets::Map(a) => a.mapped().unwrap_or(&[0]),
            Offsets::Vec(v) => v,
        }
    }

    pub fn entries(&self) -> u64 {
        *self.offsets().last().unwrap()
    }

    pub fn degree(&self, u: u32) -> u32 {
        let o = self.offsets();
        (o[u as usize + 1] - o[u as usize]) as u32
    }

    pub fn cursor(&self) -> Cursor<'_> {
        Cursor {
            p: self,
            out: Vec::new(),
            fixed_buf: Vec::new(),
            hdr_buf: Vec::new(),
            word_buf: Vec::new(),
            dec: Decoder::default(),
        }
    }

    /// The whole partition decoded into memory: the fixed-width "decoded cache" (§4.5).
    pub fn decode_all(&self) -> Vec<u32> {
        if let Some(f) = &self.fixed {
            return f.read_all();
        }
        let mut out = Vec::with_capacity(self.entries() as usize);
        let mut c = self.cursor();
        c.for_each(0, self.n, |_, l| out.extend_from_slice(l));
        out
    }

    /// Prefetches the neighbor lists of `nodes` (fixed encoding only). Ranges closer than 16 KiB
    /// are merged, trading a little extra reading for fewer requests.
    pub fn prefetch(&self, nodes: &[u32]) -> io::Result<()> {
        let Some(f) = &self.fixed else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "prefetch needs the fixed encoding",
            ));
        };
        let o = self.offsets();
        let mut ranges: Vec<(u64, u64)> = nodes
            .iter()
            .map(|&u| (o[u as usize] * 4, o[u as usize + 1] * 4))
            .filter(|(s, e)| e > s)
            .collect();
        ranges.sort_unstable();
        let mut merged: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
        for (s, e) in ranges {
            match merged.last_mut() {
                Some(last) if s <= last.1 + 16384 => last.1 = last.1.max(e),
                _ => merged.push((s, e)),
            }
        }
        f.prefetch(&merged)
    }

    /// Whether lists are read in batches (`Io::Uring` with the fixed encoding).
    pub fn batched(&self) -> bool {
        self.fixed.as_ref().is_some_and(Array::batched)
    }

    /// Calls `f` with the neighbor lists of `nodes`, in order, reading them in batches of about
    /// `BATCH_BYTES` (one batch for a small frontier, bounded memory for a hub's).
    pub fn for_lists(&self, nodes: &[u32], mut f: impl FnMut(&[u32])) -> io::Result<()> {
        const BATCH_BYTES: u64 = 16 << 20;
        let fixed = self
            .fixed
            .as_ref()
            .expect("batched reads use the fixed encoding");
        let o = self.offsets();
        uring::with_batch(|b| {
            let mut i = 0;
            while i < nodes.len() {
                b.clear();
                let (mut j, mut bytes) = (i, 0);
                while j < nodes.len() && (j == i || bytes < BATCH_BYTES) {
                    let v = nodes[j] as usize;
                    b.push(o[v] * 4, o[v + 1] * 4);
                    bytes += (o[v + 1] - o[v]) * 4;
                    j += 1;
                }
                fixed.read_batch(b)?;
                for k in 0..j - i {
                    f(b.words(k));
                }
                i = j;
            }
            Ok(())
        })
    }
}

/// Per-thread reader state.
pub struct Cursor<'a> {
    p: &'a Partition,
    out: Vec<u32>,
    fixed_buf: Vec<u32>,
    hdr_buf: Vec<BlockHeader>,
    word_buf: Vec<u32>,
    dec: Decoder,
}

impl Cursor<'_> {
    /// Node `u`'s sorted neighbors.
    pub fn neighbors(&mut self, u: u32) -> &[u32] {
        let o = self.p.offsets();
        let (s, e) = (o[u as usize], o[u as usize + 1]);
        self.load(s, e);
        self.list(u, s, e, s)
    }

    /// Calls `f(u, neighbors)` for every node in `lo..hi`, reading the range's data at once.
    pub fn for_each(&mut self, lo: u32, hi: u32, mut f: impl FnMut(u32, &[u32])) {
        let o = self.p.offsets();
        let (s, e) = (o[lo as usize], o[hi as usize]);
        self.load(s, e);
        for u in lo..hi {
            let (us, ue) = (o[u as usize], o[u as usize + 1]);
            let l = self.list(u, us, ue, s);
            f(u, l);
        }
    }

    /// Brings entries `s..e` into the buffers (no-op for mmap).
    fn load(&mut self, s: u64, e: u64) {
        match self.p.encoding {
            Encoding::Fixed => {
                let f = self.p.fixed.as_ref().unwrap();
                if f.mapped().is_none() {
                    f.slice(s as usize, e as usize, &mut self.fixed_buf);
                }
            }
            Encoding::Packed => {
                let blocks = self.p.blocks.as_ref().unwrap();
                if blocks.mapped().is_none() && e > s {
                    let (b0, b1) = ((s / 128) as usize, ((e - 1) / 128) as usize + 1);
                    blocks.slice(b0, b1, &mut self.hdr_buf);
                    let words = self.p.words.as_ref().unwrap();
                    let w0 = self.hdr_buf[0].word_off as usize;
                    let last = self.hdr_buf[b1 - b0 - 1];
                    let w1 = last.word_off as usize + 4 * last.bits as usize;
                    words.slice(w0, w1, &mut self.word_buf);
                    self.dec.invalidate();
                }
            }
        }
    }

    /// The neighbors of u (entries s..e), given that the buffers hold entries from `base`.
    fn list(&mut self, u: u32, s: u64, e: u64, base: u64) -> &[u32] {
        match self.p.encoding {
            Encoding::Fixed => {
                let f = self.p.fixed.as_ref().unwrap();
                match f.mapped() {
                    Some(m) => &m[s as usize..e as usize],
                    None => &self.fixed_buf[(s - base) as usize..(e - base) as usize],
                }
            }
            Encoding::Packed => {
                self.out.clear();
                if e > s {
                    let blocks = self.p.blocks.as_ref().unwrap();
                    let words = self.p.words.as_ref().unwrap();
                    match (blocks.mapped(), words.mapped()) {
                        (Some(h), Some(w)) => self.dec.decode(h, 0, w, 0, u, s, e, &mut self.out),
                        _ => {
                            let first_block = (base / 128) as usize;
                            let word_base = self.hdr_buf[0].word_off;
                            self.dec.decode(
                                &self.hdr_buf,
                                first_block,
                                &self.word_buf,
                                word_base,
                                u,
                                s,
                                e,
                                &mut self.out,
                            );
                        }
                    }
                }
                &self.out
            }
        }
    }
}
