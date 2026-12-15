//! Batched asynchronous reads (M0-36): the io_uring path of `--io uring` and `--io uring-direct`.
//!
//! A workload hands over every byte range it needs next (a k-hop frontier's lists, a batch of
//! rows). `Batch::read` sorts them, merges ranges that touch or overlap into segments (aligned to
//! 4 KiB for direct I/O), places the segments in one buffer, and reads them with up to
//! `depth` requests in flight on the calling thread's ring. The OS page cache serves `uring`;
//! `uring-direct` reads around it with `O_DIRECT`.

use crate::cache::{ALIGN, Aligned};
use std::fs::File;
use std::io;

/// One read: `len` bytes of the file at `off` into the buffer at `at`, done when the file has been
/// read up to `need` (a direct read may stop short at end of file, past what was asked for).
struct Seg {
    off: u64,
    at: usize,
    len: usize,
    need: u64,
    #[cfg_attr(
        not(target_os = "linux"),
        expect(dead_code, reason = "read by the Linux submit")
    )]
    done: usize,
}

/// Requested byte ranges and, after `read`, their bytes. Reused across batches by one thread.
pub struct Batch {
    ranges: Vec<(u64, u64)>,
    order: Vec<u32>,
    pos: Vec<usize>,
    segs: Vec<Seg>,
    buf: Option<Aligned>,
}

impl Batch {
    fn new() -> Self {
        Self {
            ranges: Vec::new(),
            order: Vec::new(),
            pos: Vec::new(),
            segs: Vec::new(),
            buf: None,
        }
    }

    pub fn clear(&mut self) {
        self.ranges.clear();
    }

    /// Asks for bytes `s..e`; `get` returns them by request index after `read`.
    pub fn push(&mut self, s: u64, e: u64) {
        self.ranges.push((s, e));
    }

    /// Reads every requested range from `file` (opened with `O_DIRECT` if `direct`).
    pub fn read(&mut self, file: &File, direct: bool, depth: usize) -> io::Result<()> {
        let align = if direct { ALIGN as u64 } else { 1 };
        let ranges = &self.ranges;
        self.order.clear();
        self.order.extend(0..ranges.len() as u32);
        self.order.sort_unstable_by_key(|&k| ranges[k as usize].0);
        self.pos.clear();
        self.pos.resize(ranges.len(), 0);
        self.segs.clear();
        let mut end = 0usize;
        for &k in &self.order {
            let (s, e) = ranges[k as usize];
            if e == s {
                continue;
            }
            let (lo, hi) = (s / align * align, e.div_ceil(align) * align);
            match self.segs.last_mut() {
                Some(g) if lo <= g.off + g.len as u64 => {
                    let g_end = g.off + g.len as u64;
                    if hi > g_end {
                        end += (hi - g_end) as usize;
                        g.len = (hi - g.off) as usize;
                    }
                    g.need = g.need.max(e);
                }
                _ => {
                    // Direct reads need an aligned buffer; cached ones keep u32 lists aligned.
                    end = end.next_multiple_of(if direct { ALIGN } else { 8 });
                    self.segs.push(Seg {
                        off: lo,
                        at: end,
                        len: (hi - lo) as usize,
                        need: e,
                        done: 0,
                    });
                    end += (hi - lo) as usize;
                }
            }
            let g = self.segs.last().expect("pushed or extended above");
            self.pos[k as usize] = g.at + (s - g.off) as usize;
        }
        if self.segs.is_empty() {
            return Ok(());
        }
        if self.buf.as_ref().is_none_or(|b| b.len() < end) {
            self.buf = Some(Aligned::new(end.next_power_of_two()));
        }
        let buf = self.buf.as_mut().expect("allocated above").as_mut();
        submit(file, &mut self.segs, buf, depth)
    }

    /// The bytes of request `k`.
    pub fn get(&self, k: usize) -> &[u8] {
        let (s, e) = self.ranges[k];
        match &self.buf {
            Some(b) if e > s => &b.as_slice()[self.pos[k]..self.pos[k] + (e - s) as usize],
            _ => &[],
        }
    }

    /// Request `k` as u32 words (its offset and length are multiples of 4).
    pub fn words(&self, k: usize) -> &[u32] {
        let b = self.get(k);
        if b.is_empty() {
            return &[];
        }
        assert!(b.len().is_multiple_of(4) && b.as_ptr().cast::<u32>().is_aligned());
        // SAFETY: checked aligned and a whole number of u32s; any bit pattern is a valid u32.
        unsafe { std::slice::from_raw_parts(b.as_ptr().cast::<u32>(), b.len() / 4) }
    }
}

thread_local! {
    static BATCH: std::cell::RefCell<Batch> = std::cell::RefCell::new(Batch::new());
}

/// Runs `f` with this thread's batch, so buffers are reused across queries.
pub fn with_batch<R>(f: impl FnOnce(&mut Batch) -> R) -> R {
    BATCH.with_borrow_mut(f)
}

#[cfg(target_os = "linux")]
thread_local! {
    /// One ring per thread, created on first use with room for `depth` requests.
    static RING: std::cell::RefCell<Option<io_uring::IoUring>> = const { std::cell::RefCell::new(None) };
}

#[cfg(target_os = "linux")]
fn submit(file: &File, segs: &mut [Seg], buf: &mut [u8], depth: usize) -> io::Result<()> {
    use io_uring::{IoUring, opcode, types};
    use std::os::fd::AsRawFd;
    let fd = types::Fd(file.as_raw_fd());
    let depth = depth.max(1);
    let base = buf.as_mut_ptr();
    RING.with(|cell| {
        let mut cell = cell.borrow_mut();
        let ring = match &mut *cell {
            Some(r) if r.params().sq_entries() as usize >= depth => r,
            slot => slot.insert(IoUring::new(depth.next_power_of_two() as u32)?),
        };
        let (mut next, mut inflight) = (0usize, 0usize);
        let mut retry: Vec<usize> = Vec::new();
        let mut err: Option<io::Error> = None;
        loop {
            while err.is_none() && inflight < depth {
                let k = match retry.pop() {
                    Some(k) => k,
                    None if next < segs.len() => {
                        next += 1;
                        next - 1
                    }
                    None => break,
                };
                let s = &segs[k];
                let len = u32::try_from(s.len - s.done).expect("a segment is under 4 GiB");
                // SAFETY: at + len never passes the end of `buf`, which segments were placed in.
                let at = unsafe { base.add(s.at + s.done) };
                let e = opcode::Read::new(fd, at, len)
                    .offset(s.off + s.done as u64)
                    .build()
                    .user_data(k as u64);
                // SAFETY: the target bytes belong to segment k alone and stay borrowed (`buf`)
                // until every request is reaped: this loop only returns with nothing in flight.
                unsafe { ring.submission().push(&e) }.expect("in flight < depth <= queue size");
                inflight += 1;
            }
            if inflight == 0 {
                return err.map_or(Ok(()), Err);
            }
            match ring.submit_and_wait(1) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                // Requests may still write into `buf`: unwinding would free it under them.
                Err(e) => {
                    eprintln!("csr: io_uring_enter failed with reads in flight: {e}");
                    std::process::abort();
                }
            }
            for cqe in ring.completion() {
                inflight -= 1;
                let k = cqe.user_data() as usize;
                let r = cqe.result();
                if r == -libc::EINTR || r == -libc::EAGAIN {
                    retry.push(k);
                    continue;
                }
                if r < 0 {
                    err.get_or_insert(io::Error::from_raw_os_error(-r));
                    continue;
                }
                let s = &mut segs[k];
                s.done += r as usize;
                if s.off + s.done as u64 >= s.need {
                    continue;
                }
                if r == 0 {
                    err.get_or_insert(io::ErrorKind::UnexpectedEof.into());
                } else {
                    retry.push(k);
                }
            }
        }
    })
}

#[cfg(not(target_os = "linux"))]
fn submit(_: &File, _: &mut [Seg], _: &mut [u8], _: usize) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "io_uring is Linux-only",
    ))
}
