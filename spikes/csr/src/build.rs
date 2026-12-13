//! Builds CSR partitions from a text edge list or from another build (reordering).
//!
//! Each partition is built in one pass over the source: edges become u64 keys
//! `(src << 32) | dst`, which land in buckets by source range, either in memory or in temporary
//! files (`--tmp`, out of core: Twitter-2010 on a 16 GB machine). Each bucket is then sorted and
//! written out in node order as offsets, fixed-width neighbors, and packed blocks.

use crate::pack::{BlockHeader, Encoder};
use crate::store::Partition;
use flate2::read::MultiGzDecoder;
use memmap2::Mmap;
use rayon::prelude::*;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Instant;

/// Nodes per out-of-core bucket: 2^20 nodes is about 40 buckets for Twitter-2010.
const BUCKET_SHIFT: u32 = 20;
/// IDs stay below 2^31 so a list's first entry, zigzag(v - u), fits in u32.
pub const MAX_ID: u64 = (1 << 31) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Emit {
    /// (u, v) -> u's list: `out`, or a pass over already-symmetric data.
    Forward,
    /// (u, v) -> v's list: `in`.
    Reverse,
    /// (u, v) -> both lists, a self-loop once: `both`.
    Symmetric,
}

fn emit(pairs: &[(u32, u32)], how: Emit, out: &mut Vec<u64>) {
    let key = |a: u32, b: u32| ((a as u64) << 32) | b as u64;
    for &(u, v) in pairs {
        match how {
            Emit::Forward => out.push(key(u, v)),
            Emit::Reverse => out.push(key(v, u)),
            Emit::Symmetric => {
                out.push(key(u, v));
                if u != v {
                    out.push(key(v, u));
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Text edge lists

/// Parses whitespace- or comma-separated `src dst` lines; `#` and `%` lines are comments.
pub fn parse_lines(buf: &[u8], out: &mut Vec<(u32, u32)>) -> Result<(), String> {
    let mut i = 0;
    let n = buf.len();
    let num = |i: &mut usize| -> Option<u64> {
        let start = *i;
        let mut v: u64 = 0;
        while *i < n && buf[*i].is_ascii_digit() {
            v = v * 10 + (buf[*i] - b'0') as u64;
            *i += 1;
        }
        (*i > start && *i - start <= 10).then_some(v)
    };
    while i < n {
        while i < n && (buf[i] == b' ' || buf[i] == b'\t') {
            i += 1;
        }
        if i >= n {
            break;
        }
        if matches!(buf[i], b'#' | b'%' | b'\n' | b'\r') {
            while i < n && buf[i] != b'\n' {
                i += 1;
            }
            i += 1;
            continue;
        }
        let line = i;
        let a = num(&mut i);
        while i < n && matches!(buf[i], b' ' | b'\t' | b',') {
            i += 1;
        }
        let b = num(&mut i);
        match (a, b) {
            (Some(a), Some(b)) if a <= MAX_ID && b <= MAX_ID => out.push((a as u32, b as u32)),
            _ => {
                let end = buf[line..]
                    .iter()
                    .position(|&c| c == b'\n')
                    .map_or(n, |p| line + p);
                return Err(format!(
                    "bad edge line: {:?}",
                    String::from_utf8_lossy(&buf[line..end])
                ));
            }
        }
        while i < n && buf[i] != b'\n' {
            i += 1;
        }
        i += 1;
    }
    Ok(())
}

/// Splits `buf` into about `parts` pieces at line boundaries.
fn split_lines(buf: &[u8], parts: usize) -> Vec<&[u8]> {
    let mut out = Vec::with_capacity(parts);
    let mut start = 0;
    let step = buf.len().div_ceil(parts.max(1)).max(1);
    while start < buf.len() {
        let mut end = (start + step).min(buf.len());
        while end < buf.len() && buf[end - 1] != b'\n' {
            end += 1;
        }
        out.push(&buf[start..end]);
        start = end;
    }
    out
}

/// Calls `sink` with batches of parsed edges, in no particular order.
pub fn for_each_edge_batch(path: &Path, sink: &mut dyn FnMut(Vec<(u32, u32)>)) -> io::Result<()> {
    let parse_par = |buf: &[u8]| -> Vec<Vec<(u32, u32)>> {
        split_lines(buf, rayon::current_num_threads() * 8)
            .into_par_iter()
            .map(|chunk| {
                let mut v = Vec::with_capacity(chunk.len() / 12);
                parse_lines(chunk, &mut v).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                v
            })
            .collect()
    };
    let file = File::open(path)?;
    if path.extension().is_some_and(|e| e == "gz") {
        // Decompression is serial; it runs on its own thread, handing whole-line buffers over.
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(2);
        let reader = std::thread::spawn(move || -> io::Result<()> {
            let mut gz = MultiGzDecoder::new(io::BufReader::with_capacity(4 << 20, file));
            let mut carry = Vec::new();
            loop {
                let mut buf = std::mem::take(&mut carry);
                let filled = buf.len();
                buf.resize(64 << 20, 0);
                let mut len = filled;
                while len < buf.len() {
                    let r = gz.read(&mut buf[len..])?;
                    if r == 0 {
                        break;
                    }
                    len += r;
                }
                buf.truncate(len);
                if len == 0 {
                    return Ok(());
                }
                let eof = len < 64 << 20;
                if !eof {
                    let cut = buf.iter().rposition(|&c| c == b'\n').map_or(0, |p| p + 1);
                    carry = buf[cut..].to_vec();
                    buf.truncate(cut);
                }
                if tx.send(buf).is_err() || eof {
                    return Ok(());
                }
            }
        });
        for buf in rx {
            for batch in parse_par(&buf) {
                sink(batch);
            }
        }
        reader.join().expect("gzip reader thread")?;
    } else {
        // SAFETY: the input file is not modified while the build reads it.
        let map = unsafe { Mmap::map(&file)? };
        for batch in parse_par(&map) {
            sink(batch);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Buckets

enum Buckets {
    Memory(Vec<u64>),
    Files {
        dir: PathBuf,
        writers: Vec<BufWriter<File>>,
        counts: Vec<u64>,
    },
}

impl Buckets {
    fn new(tmp: Option<&Path>, tag: &str) -> io::Result<Self> {
        Ok(match tmp {
            None => Buckets::Memory(Vec::new()),
            Some(t) => {
                let dir = t.join(format!("csr-buckets-{tag}-{}", std::process::id()));
                fs::create_dir_all(&dir)?;
                Buckets::Files {
                    dir,
                    writers: Vec::new(),
                    counts: Vec::new(),
                }
            }
        })
    }

    fn add(&mut self, keys: &mut Vec<u64>) -> io::Result<()> {
        match self {
            Buckets::Memory(all) => all.append(keys),
            Buckets::Files {
                dir,
                writers,
                counts,
            } => {
                keys.sort_unstable_by_key(|k| k >> (32 + BUCKET_SHIFT));
                for group in
                    keys.chunk_by(|a, b| a >> (32 + BUCKET_SHIFT) == b >> (32 + BUCKET_SHIFT))
                {
                    let b = (group[0] >> (32 + BUCKET_SHIFT)) as usize;
                    while writers.len() <= b {
                        let path = dir.join(format!("{}.bin", writers.len()));
                        writers.push(BufWriter::with_capacity(1 << 20, File::create(path)?));
                        counts.push(0);
                    }
                    // SAFETY: u64 slice viewed as bytes for writing; plain data.
                    let bytes = unsafe {
                        std::slice::from_raw_parts(group.as_ptr().cast::<u8>(), group.len() * 8)
                    };
                    writers[b].write_all(bytes)?;
                    counts[b] += group.len() as u64;
                }
                keys.clear();
            }
        }
        Ok(())
    }

    /// Yields each bucket's sorted keys in bucket order.
    fn drain_sorted(self, mut f: impl FnMut(&[u64]) -> io::Result<()>) -> io::Result<()> {
        match self {
            Buckets::Memory(mut all) => {
                all.par_sort_unstable();
                f(&all)
            }
            Buckets::Files {
                dir,
                writers,
                counts,
            } => {
                for (b, w) in writers.into_iter().enumerate() {
                    w.into_inner().map_err(|e| e.into_error())?.sync_data().ok();
                    let path = dir.join(format!("{b}.bin"));
                    let mut keys = vec![0u64; counts[b] as usize];
                    // SAFETY: reading back the u64 keys written above.
                    let bytes = unsafe {
                        std::slice::from_raw_parts_mut(
                            keys.as_mut_ptr().cast::<u8>(),
                            keys.len() * 8,
                        )
                    };
                    File::open(&path)?.read_exact(bytes)?;
                    fs::remove_file(&path)?;
                    keys.par_sort_unstable();
                    f(&keys)?;
                }
                fs::remove_dir(&dir)
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Partition writer

pub struct PartitionStats {
    pub entries: u64,
    pub max_degree: u32,
    pub fixed_bytes: u64,
    pub packed_bytes: u64,
    pub bits_histogram: [u64; 33],
}

struct Writer {
    offsets: BufWriter<File>,
    fixed: BufWriter<File>,
    blocks: BufWriter<File>,
    words: BufWriter<File>,
    enc: Encoder,
    next: u32,
    pos: u64,
    max_degree: u32,
    bits_histogram: [u64; 33],
}

fn create(dir: &Path, name: &str, ext: &str) -> io::Result<BufWriter<File>> {
    Ok(BufWriter::with_capacity(
        4 << 20,
        File::create(dir.join(format!("{name}.{ext}")))?,
    ))
}

fn write_pod<T: Copy>(w: &mut impl Write, v: &[T]) -> io::Result<()> {
    // SAFETY: T is plain old data (u32, u64, BlockHeader without padding).
    w.write_all(unsafe { std::slice::from_raw_parts(v.as_ptr().cast::<u8>(), size_of_val(v)) })
}

impl Writer {
    fn new(dir: &Path, name: &str) -> io::Result<Self> {
        let mut offsets = create(dir, name, "offsets")?;
        write_pod(&mut offsets, &[0u64])?;
        Ok(Self {
            offsets,
            fixed: create(dir, name, "fixed")?,
            blocks: create(dir, name, "blocks")?,
            words: create(dir, name, "words")?,
            enc: Encoder::default(),
            next: 0,
            pos: 0,
            max_degree: 0,
            bits_histogram: [0; 33],
        })
    }

    fn node(&mut self, u: u32, list: &[u32]) -> io::Result<()> {
        while self.next < u {
            write_pod(&mut self.offsets, &[self.pos])?;
            self.next += 1;
        }
        self.enc.push_list(u, list);
        write_pod(&mut self.fixed, list)?;
        self.pos += list.len() as u64;
        self.max_degree = self.max_degree.max(list.len() as u32);
        write_pod(&mut self.offsets, &[self.pos])?;
        self.next = u + 1;
        if self.enc.headers.len() >= 1 << 16 {
            let (h, w) = self.enc.drain();
            self.flush_blocks(&h, &w)?;
        }
        Ok(())
    }

    fn flush_blocks(&mut self, h: &[BlockHeader], w: &[u32]) -> io::Result<()> {
        for x in h {
            self.bits_histogram[x.bits as usize] += 1;
        }
        write_pod(&mut self.blocks, h)?;
        write_pod(&mut self.words, w)
    }

    fn finish(mut self, n: u32) -> io::Result<PartitionStats> {
        while self.next < n {
            write_pod(&mut self.offsets, &[self.pos])?;
            self.next += 1;
        }
        let (h, w) = self.enc.finish();
        self.flush_blocks(&h, &w)?;
        let mut sizes = [0u64; 4];
        for (i, mut f) in [self.offsets, self.fixed, self.blocks, self.words]
            .into_iter()
            .enumerate()
        {
            f.flush()?;
            sizes[i] = f.get_ref().metadata()?.len();
        }
        Ok(PartitionStats {
            entries: self.pos,
            max_degree: self.max_degree,
            fixed_bytes: sizes[0] + sizes[1],
            packed_bytes: sizes[0] + sizes[2] + sizes[3],
            bits_histogram: self.bits_histogram,
        })
    }
}

/// A source of edges that can be replayed once per partition.
pub trait EdgeSource {
    fn replay(&self, sink: &mut dyn FnMut(Vec<(u32, u32)>)) -> io::Result<()>;
}

pub struct TextSource(pub PathBuf);

impl EdgeSource for TextSource {
    fn replay(&self, sink: &mut dyn FnMut(Vec<(u32, u32)>)) -> io::Result<()> {
        for_each_edge_batch(&self.0, sink)
    }
}

/// Edges of an existing build's partition, renamed by `new_of_old`.
pub struct Relabeled<'a> {
    pub partition: &'a Partition,
    pub new_of_old: &'a [u32],
}

impl EdgeSource for Relabeled<'_> {
    fn replay(&self, sink: &mut dyn FnMut(Vec<(u32, u32)>)) -> io::Result<()> {
        const MORSEL: u32 = 1 << 16;
        let n = self.partition.n;
        let mut lo = 0;
        while lo < n {
            let hi = (lo + MORSEL * 16).min(n);
            let batches: Vec<Vec<(u32, u32)>> = (lo..hi)
                .step_by(MORSEL as usize)
                .collect::<Vec<_>>()
                .into_par_iter()
                .map(|a| {
                    let mut c = self.partition.cursor();
                    let mut v = Vec::new();
                    let nu = |x: u32| self.new_of_old[x as usize];
                    c.for_each(a, (a + MORSEL).min(hi), |u, l| {
                        v.extend(l.iter().map(|&w| (nu(u), nu(w))))
                    });
                    v
                })
                .collect();
            for b in batches {
                sink(b);
            }
            lo = hi;
        }
        Ok(())
    }
}

pub struct Built {
    pub stats: PartitionStats,
    pub n: u32,
    pub input_edges: u64,
    pub seconds: f64,
}

/// Builds partition `name` in `dir` from `src`. `n_hint` fixes the node count (otherwise it is
/// the largest ID + 1).
pub fn build_partition(
    src: &dyn EdgeSource,
    how: Emit,
    dir: &Path,
    name: &str,
    tmp: Option<&Path>,
    n_hint: Option<u32>,
) -> io::Result<Built> {
    let t = Instant::now();
    let mut buckets = Buckets::new(tmp, name)?;
    let mut max_id = 0u32;
    let mut input_edges = 0u64;
    let mut err = None;
    let mut keys = Vec::new();
    src.replay(&mut |batch| {
        input_edges += batch.len() as u64;
        max_id = batch.iter().fold(max_id, |m, &(u, v)| m.max(u).max(v));
        emit(&batch, how, &mut keys);
        if let Err(e) = buckets.add(&mut keys) {
            err.get_or_insert(e);
        }
    })?;
    if let Some(e) = err {
        return Err(e);
    }
    let n = n_hint.unwrap_or(if input_edges == 0 { 0 } else { max_id + 1 });
    let mut w = Writer::new(dir, name)?;
    let mut list = Vec::new();
    buckets.drain_sorted(|keys| {
        for group in keys.chunk_by(|a, b| a >> 32 == b >> 32) {
            list.clear();
            list.extend(group.iter().map(|&k| k as u32));
            w.node((group[0] >> 32) as u32, &list)?;
        }
        Ok(())
    })?;
    let stats = w.finish(n)?;
    Ok(Built {
        stats,
        n,
        input_edges,
        seconds: t.elapsed().as_secs_f64(),
    })
}
