//! Flat-file workloads for the I/O mode study (M0-36), on any file through the same readers as
//! the graph: random row fetch (GNN feature gathering) and a parallel sequential scan.

use crate::kernels::khop;
use crate::store::Array;
use crate::uring;
use rayon::prelude::*;
use std::io;
use std::time::Instant;

pub struct RowsOutput {
    pub rows: u64,
    /// Wrapping sum of every fetched u32 word: equal across I/O modes for the same seed.
    pub checksum: u64,
    pub batch_latencies_s: Vec<f64>,
}

/// Gathers `batches` batches of `batch` uniformly random rows of `row_bytes` each, one batch per
/// task, into a per-task batch buffer. Under `Io::Uring` a batch's rows are read as one batch.
pub fn rows(
    file: &Array<u8>,
    row_bytes: usize,
    batch: usize,
    batches: usize,
    seed: u64,
    prefetch: bool,
) -> io::Result<RowsOutput> {
    assert!(row_bytes.is_multiple_of(4), "rows are whole u32 words");
    let n = (file.len() / row_bytes) as u32;
    let ids = khop::sources(n, batch * batches, seed);
    let results: Vec<(f64, u64)> = ids
        .par_chunks(batch)
        .with_max_len(1)
        .map_init(
            || (vec![0u8; batch * row_bytes], Vec::new()),
            |(out, buf), ids| -> io::Result<(f64, u64)> {
                let t = Instant::now();
                if file.batched() {
                    uring::with_batch(|b| -> io::Result<()> {
                        b.clear();
                        let rb = row_bytes as u64;
                        for &r in ids {
                            b.push(u64::from(r) * rb, (u64::from(r) + 1) * rb);
                        }
                        file.read_batch(b)?;
                        for i in 0..ids.len() {
                            out[i * row_bytes..(i + 1) * row_bytes].copy_from_slice(b.get(i));
                        }
                        Ok(())
                    })?;
                } else {
                    if prefetch {
                        let mut ranges: Vec<(u64, u64)> = ids
                            .iter()
                            .map(|&r| {
                                (
                                    r as u64 * row_bytes as u64,
                                    (r as u64 + 1) * row_bytes as u64,
                                )
                            })
                            .collect();
                        ranges.sort_unstable();
                        file.prefetch(&ranges)?;
                    }
                    for (i, &r) in ids.iter().enumerate() {
                        let lo = r as usize * row_bytes;
                        out[i * row_bytes..(i + 1) * row_bytes].copy_from_slice(file.slice(
                            lo,
                            lo + row_bytes,
                            buf,
                        ));
                    }
                }
                let sum = word_sum(&out[..ids.len() * row_bytes]);
                Ok((t.elapsed().as_secs_f64(), sum))
            },
        )
        .collect::<io::Result<_>>()?;
    Ok(RowsOutput {
        rows: ids.len() as u64,
        checksum: results.iter().fold(0u64, |a, r| a.wrapping_add(r.1)),
        batch_latencies_s: results.iter().map(|r| r.0).collect(),
    })
}

pub struct ScanOutput {
    pub bytes: u64,
    pub checksum: u64,
}

/// Reads the whole file in `chunk`-byte pieces, in parallel, summing its u32 words. Buffered
/// mode reads around its block cache: a scan should not evict the cache's working set.
pub fn scan(file: &Array<u8>, chunk: usize) -> ScanOutput {
    let len = file.len();
    let checksum = (0..len.div_ceil(chunk))
        .into_par_iter()
        .with_max_len(1)
        .map_init(Vec::new, |buf, c| {
            let lo = c * chunk;
            let hi = (lo + chunk).min(len);
            word_sum(file.slice_uncached(lo, hi, buf))
        })
        .reduce(|| 0, u64::wrapping_add);
    ScanOutput {
        bytes: len as u64,
        checksum,
    }
}

fn word_sum(bytes: &[u8]) -> u64 {
    let (words, rest) = bytes.as_chunks::<4>();
    let mut sum = words.iter().fold(0u64, |a, w| {
        a.wrapping_add(u64::from(u32::from_le_bytes(*w)))
    });
    for &b in rest {
        sum = sum.wrapping_add(u64::from(b));
    }
    sum
}
