//! Partition files and their two readers.
//!
//! A partition `<name>` (`out`, `in`, or `both`) is stored as:
//!
//! - `<name>.offsets`: u64 × (n + 1), entry offsets (shared by both encodings);
//! - `<name>.fixed`: u32 per entry (fixed-width encoding);
//! - `<name>.blocks` and `<name>.words`: block headers and packed words (packed encoding).
//!
//! All little-endian; every file starts at offset 0, so mmap gives page-aligned arrays.
//! `Io::Mmap` maps the files; `Io::Pread` keeps only the offsets in memory and reads neighbor
//! data with positioned reads into per-thread buffers, with no cache.

use crate::pack::{BlockHeader, Decoder};
use memmap2::Mmap;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;

#[cfg(not(target_endian = "little"))]
compile_error!("the spike's files are little-endian and read in place");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Io {
    Mmap,
    Pread,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Fixed,
    Packed,
}

/// A read-only array of `T`: mapped, or read on demand.
enum Array<T> {
    Map(Mmap, std::marker::PhantomData<T>),
    File(File, usize),
}

impl<T: Copy> Array<T> {
    fn open(path: &Path, io: Io) -> io::Result<Self> {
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
            Io::Mmap if bytes > 0 => {
                Array::Map(unsafe { Mmap::map(&file)? }, std::marker::PhantomData)
            }
            _ => Array::File(file, bytes / size_of::<T>()),
        })
    }

    fn len(&self) -> usize {
        match self {
            Array::Map(m, _) => m.len() / size_of::<T>(),
            Array::File(_, n) => *n,
        }
    }

    fn mapped(&self) -> Option<&[T]> {
        match self {
            // SAFETY: the map is page-aligned (so aligned for T), a whole number of Ts long, and
            // T is a plain-old-data type (u32, u64, BlockHeader) valid for any bit pattern.
            Array::Map(m, _) => {
                Some(unsafe { std::slice::from_raw_parts(m.as_ptr().cast::<T>(), self.len()) })
            }
            Array::File(..) => None,
        }
    }

    /// Elements `lo..hi`, from the map or read into `buf`.
    fn slice<'a>(&'a self, lo: usize, hi: usize, buf: &'a mut Vec<T>) -> &'a [T]
    where
        T: Default,
    {
        match self {
            Array::Map(..) => &self.mapped().unwrap()[lo..hi],
            Array::File(f, _) => {
                buf.clear();
                buf.resize(hi - lo, T::default());
                // SAFETY: T is plain old data; the buffer is exactly (hi - lo) elements.
                let bytes = unsafe {
                    std::slice::from_raw_parts_mut(
                        buf.as_mut_ptr().cast::<u8>(),
                        (hi - lo) * size_of::<T>(),
                    )
                };
                f.read_exact_at(bytes, (lo * size_of::<T>()) as u64)
                    .expect("pread");
                buf
            }
        }
    }

    fn read_all(&self) -> Vec<T>
    where
        T: Default,
    {
        if let Some(m) = self.mapped() {
            return m.to_vec();
        }
        let mut v = Vec::new();
        self.slice(0, self.len(), &mut v);
        v
    }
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
    pub fn open(dir: &Path, name: &str, io: Io, encoding: Encoding) -> io::Result<Self> {
        let off = Array::<u64>::open(&dir.join(format!("{name}.offsets")), io)?;
        let n = (off.len() - 1) as u32;
        let offsets = match io {
            Io::Mmap => Offsets::Map(off),
            Io::Pread => Offsets::Vec(off.read_all()),
        };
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
