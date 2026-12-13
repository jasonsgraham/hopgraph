//! Blocked delta + bit-packed neighbor encoding (architecture §1.1).
//!
//! The neighbor stream (every node's sorted list, in node order) is cut into blocks of 128
//! entries, so low-degree nodes share blocks. Each entry is stored as a gap:
//!
//! - the first entry of a node's list: `zigzag(v - u)`, relative to the source node `u`;
//! - any other entry: `v - previous`, which is non-negative because lists are sorted;
//! - the first entry of a block: 0, because the block header holds its absolute value.
//!
//! A block's 128 gaps are bit-packed at the block's width in four interleaved lanes (value `i`
//! in lane `i % 4`, as in BitPacker4x), so unpacking is the same shift-and-mask on four adjacent
//! words at a time: one 128-bit SIMD operation. It is written with NEON (aarch64) and SSE2
//! (x86-64) intrinsics, both baseline on their architectures. LLVM vectorized the portable loop
//! only in part (aarch64: 176 scalar shifts left, twice the code of the NEON version); it is
//! kept as `unpack_scalar`, the fallback for other architectures and the tests' oracle.

pub const BLOCK: usize = 128;

/// One per block, in `<partition>.blocks`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlockHeader {
    /// Absolute neighbor ID of the block's first entry.
    pub first: u32,
    /// Bit width of the block's gaps (0..=32).
    pub bits: u32,
    /// Offset of the block's packed words in `<partition>.words`, in u32 words.
    pub word_off: u64,
}

#[inline]
pub fn zigzag(d: i64) -> u32 {
    let z = ((d << 1) ^ (d >> 63)) as u64;
    debug_assert!(z <= u32::MAX as u64);
    z as u32
}

#[inline]
pub fn unzigzag(z: u32) -> i64 {
    ((z >> 1) as i64) ^ -((z & 1) as i64)
}

pub fn bits_for(max: u32) -> u32 {
    32 - max.leading_zeros()
}

/// Packs 128 values at `bits` each, appending `4 * bits` words.
pub fn pack(vals: &[u32; BLOCK], bits: u32, out: &mut Vec<u32>) {
    let base = out.len();
    out.resize(base + 4 * bits as usize, 0);
    if bits == 0 {
        return;
    }
    let words = &mut out[base..];
    for k in 0..32usize {
        let bit = k as u32 * bits;
        let (w, s) = ((bit / 32) as usize, bit % 32);
        for lane in 0..4 {
            let v = vals[4 * k + lane];
            debug_assert!(bits == 32 || v < (1 << bits));
            words[4 * w + lane] |= v << s;
            if s + bits > 32 {
                words[4 * (w + 1) + lane] |= v >> (32 - s);
            }
        }
    }
}

/// Portable unpack: the fallback, and the reference the SIMD versions are tested against.
#[cfg(any(test, not(any(target_arch = "aarch64", target_arch = "x86_64"))))]
fn unpack_scalar<const B: u32>(words: &[u32], out: &mut [u32; BLOCK]) {
    if B == 0 {
        out.fill(0);
        return;
    }
    let words = &words[..4 * B as usize];
    let mask: u32 = if B == 32 { u32::MAX } else { (1u32 << B) - 1 };
    for k in 0..32usize {
        let bit = k as u32 * B;
        let (w, s) = ((bit / 32) as usize, bit % 32);
        for lane in 0..4 {
            let lo = words[4 * w + lane] >> s;
            let v = if s + B > 32 {
                lo | (words[4 * (w + 1) + lane] << (32 - s))
            } else {
                lo
            };
            out[4 * k + lane] = v & mask;
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
fn unpack_simd<const B: u32>(words: &[u32], out: &mut [u32; BLOCK]) {
    use core::arch::aarch64::*;
    if B == 0 {
        out.fill(0);
        return;
    }
    let words = &words[..4 * B as usize];
    let mask: u32 = if B == 32 { u32::MAX } else { (1u32 << B) - 1 };
    // SAFETY: NEON is mandatory on aarch64. Loads read words[4w..4w + 4] with w + 1 < B when
    // the high word is needed, inside the 4 * B words checked above; stores write out[4k..4k + 4].
    unsafe {
        let mask = vdupq_n_u32(mask);
        for k in 0..32usize {
            let bit = k as u32 * B;
            let (w, s) = ((bit / 32) as usize, bit % 32);
            let mut v = vshlq_u32(
                vld1q_u32(words.as_ptr().add(4 * w)),
                vdupq_n_s32(-(s as i32)),
            );
            if s + B > 32 {
                let hi = vld1q_u32(words.as_ptr().add(4 * (w + 1)));
                v = vorrq_u32(v, vshlq_u32(hi, vdupq_n_s32((32 - s) as i32)));
            }
            vst1q_u32(out.as_mut_ptr().add(4 * k), vandq_u32(v, mask));
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn unpack_simd<const B: u32>(words: &[u32], out: &mut [u32; BLOCK]) {
    use core::arch::x86_64::*;
    if B == 0 {
        out.fill(0);
        return;
    }
    let words = &words[..4 * B as usize];
    let mask: u32 = if B == 32 { u32::MAX } else { (1u32 << B) - 1 };
    // SAFETY: SSE2 is part of the x86-64 baseline. Unaligned loads and stores stay inside the
    // 4 * B words checked above and out's 128 values, as in the aarch64 version.
    unsafe {
        let mask = _mm_set1_epi32(mask as i32);
        for k in 0..32usize {
            let bit = k as u32 * B;
            let (w, s) = ((bit / 32) as usize, bit % 32);
            let lo = _mm_loadu_si128(words.as_ptr().add(4 * w).cast());
            let mut v = _mm_srl_epi32(lo, _mm_cvtsi32_si128(s as i32));
            if s + B > 32 {
                let hi = _mm_loadu_si128(words.as_ptr().add(4 * (w + 1)).cast());
                v = _mm_or_si128(v, _mm_sll_epi32(hi, _mm_cvtsi32_si128((32 - s) as i32)));
            }
            _mm_storeu_si128(out.as_mut_ptr().add(4 * k).cast(), _mm_and_si128(v, mask));
        }
    }
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
use unpack_scalar as unpack_simd;

macro_rules! dispatch {
    ($f:ident, $bits:expr, $words:expr, $out:expr, $($b:literal)*) => {
        match $bits { $($b => $f::<$b>($words, $out),)* _ => panic!("bit width {} > 32", $bits) }
    };
}

/// Unpacks one block of 128 values packed at `bits`.
#[inline]
pub fn unpack(words: &[u32], bits: u32, out: &mut [u32; BLOCK]) {
    dispatch!(unpack_simd, bits, words, out, 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32);
}

#[cfg(test)]
fn unpack_portable(words: &[u32], bits: u32, out: &mut [u32; BLOCK]) {
    dispatch!(unpack_scalar, bits, words, out, 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32);
}

/// Streams sorted neighbor lists, in node order, into blocks.
pub struct Encoder {
    gaps: [u32; BLOCK],
    n: usize,
    first: u32,
    pub headers: Vec<BlockHeader>,
    pub words: Vec<u32>,
    word_off: u64,
}

impl Default for Encoder {
    fn default() -> Self {
        Self {
            gaps: [0; BLOCK],
            n: 0,
            first: 0,
            headers: Vec::new(),
            words: Vec::new(),
            word_off: 0,
        }
    }
}

impl Encoder {
    pub fn push_list(&mut self, u: u32, list: &[u32]) {
        let mut prev = 0u32;
        for (i, &v) in list.iter().enumerate() {
            let gap = if self.n == 0 {
                self.first = v;
                0
            } else if i == 0 {
                zigzag(v as i64 - u as i64)
            } else {
                v - prev
            };
            self.gaps[self.n] = gap;
            self.n += 1;
            prev = v;
            if self.n == BLOCK {
                self.flush();
            }
        }
    }

    fn flush(&mut self) {
        if self.n == 0 {
            return;
        }
        self.gaps[self.n..].fill(0);
        let bits = bits_for(self.gaps.iter().copied().max().unwrap_or(0));
        self.headers.push(BlockHeader {
            first: self.first,
            bits,
            word_off: self.word_off,
        });
        pack(&self.gaps, bits, &mut self.words);
        self.word_off += 4 * bits as u64;
        self.n = 0;
    }

    /// Takes the finished blocks and words so far (for streaming them to disk).
    pub fn drain(&mut self) -> (Vec<BlockHeader>, Vec<u32>) {
        (
            std::mem::take(&mut self.headers),
            std::mem::take(&mut self.words),
        )
    }

    pub fn finish(&mut self) -> (Vec<BlockHeader>, Vec<u32>) {
        self.flush();
        self.drain()
    }
}

/// Decodes neighbor lists from (part of) a packed partition. `headers[0]` is block
/// `first_block`, and `words[0]` is word `word_base` of the partition.
pub struct Decoder {
    buf: [u32; BLOCK],
    cached: usize,
}

impl Default for Decoder {
    fn default() -> Self {
        Self {
            buf: [0; BLOCK],
            cached: usize::MAX,
        }
    }
}

impl Decoder {
    pub fn invalidate(&mut self) {
        self.cached = usize::MAX;
    }

    /// Appends node `u`'s neighbors (entries `s..e` of the partition) to `out`.
    // `i` is the slot in the block: the first slot holds the header's absolute ID.
    #[allow(clippy::too_many_arguments, clippy::needless_range_loop)]
    pub fn decode(
        &mut self,
        headers: &[BlockHeader],
        first_block: usize,
        words: &[u32],
        word_base: u64,
        u: u32,
        s: u64,
        e: u64,
        out: &mut Vec<u32>,
    ) {
        let mut p = s;
        let mut prev = 0u32;
        while p < e {
            let b = (p / BLOCK as u64) as usize;
            let h = headers[b - first_block];
            if self.cached != b {
                let w = (h.word_off - word_base) as usize;
                unpack(&words[w..], h.bits, &mut self.buf);
                self.cached = b;
            }
            let start = (p % BLOCK as u64) as usize;
            let end = (e - b as u64 * BLOCK as u64).min(BLOCK as u64) as usize;
            for i in start..end {
                let g = self.buf[i];
                let v = if i == 0 {
                    h.first
                } else if p == s {
                    (u as i64 + unzigzag(g)) as u32
                } else {
                    prev.wrapping_add(g)
                };
                out.push(v);
                prev = v;
                p += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(lists: &[(u32, Vec<u32>)]) {
        let mut enc = Encoder::default();
        let mut offsets = vec![0u64];
        for (u, l) in lists {
            enc.push_list(*u, l);
            offsets.push(offsets.last().unwrap() + l.len() as u64);
        }
        let (headers, words) = enc.finish();
        let mut dec = Decoder::default();
        for (i, (u, l)) in lists.iter().enumerate() {
            let mut out = Vec::new();
            dec.decode(
                &headers,
                0,
                &words,
                0,
                *u,
                offsets[i],
                offsets[i + 1],
                &mut out,
            );
            assert_eq!(&out, l, "node {u}");
        }
        // Random access order must not depend on the cached block.
        for (i, (u, l)) in lists.iter().enumerate().rev() {
            let mut out = Vec::new();
            dec.decode(
                &headers,
                0,
                &words,
                0,
                *u,
                offsets[i],
                offsets[i + 1],
                &mut out,
            );
            assert_eq!(&out, l);
        }
    }

    #[test]
    fn every_bit_width_roundtrips() {
        for bits in 0..=32u32 {
            let mut vals = [0u32; BLOCK];
            for (i, v) in vals.iter_mut().enumerate() {
                let x = (i as u64 * 2_654_435_761) as u32;
                *v = if bits == 32 {
                    x
                } else {
                    x & ((1u32 << bits).wrapping_sub(1))
                };
            }
            let mut words = Vec::new();
            pack(&vals, bits, &mut words);
            assert_eq!(words.len(), 4 * bits as usize);
            let mut out = [0u32; BLOCK];
            unpack(&words, bits, &mut out);
            assert_eq!(out, vals, "simd, bits {bits}");
            let mut scalar = [0u32; BLOCK];
            unpack_portable(&words, bits, &mut scalar);
            assert_eq!(scalar, vals, "scalar, bits {bits}");
        }
    }

    #[test]
    fn zigzag_roundtrips() {
        for d in [-5_000_000i64, -1, 0, 1, 7, 1 << 30, -(1 << 30)] {
            assert_eq!(unzigzag(zigzag(d)), d);
        }
    }

    #[test]
    fn lists_spanning_and_sharing_blocks() {
        let mut lists = vec![(0, vec![]), (1, vec![5]), (2, vec![0, 1, 2]), (9, vec![])];
        lists.push((10, (0..300).map(|i| i * 7 + 3).collect())); // spans three blocks
        for u in 11..200u32 {
            lists.push((u, vec![u - 1, u + 1, u * 100])); // low degree, shared blocks
        }
        lists.push((200, vec![2_000_000_000, 2_000_000_000, (1 << 31) - 1])); // duplicates, huge gap from u
        lists.push((201, (0..128).collect())); // exactly one block
        roundtrip(&lists);
    }
}
