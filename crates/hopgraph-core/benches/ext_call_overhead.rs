//! What calling a reader through its C descriptor costs over calling Rust directly
//! (specs/extension-abi.md, open question 4). Run with
//! `cargo bench -p hopgraph-core --bench ext_call_overhead`.
//!
//! - Per callback: `splits` through the descriptor (context, trampoline, panic guard).
//! - Per batch: a scan's stream through the Arrow C Stream Interface, against iterating the
//!   same batches in Rust, for 2,048-row batches (one morsel) of 2 and 8 columns.

use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

use arrow_array::{
    ArrayRef, RecordBatch, RecordBatchIterator, RecordBatchReader, StringArray, UInt64Array,
};
use arrow_schema::SchemaRef;
use hopgraph_core::ext::{
    Confidence, Ctx, ExtFile, HostFile, Operation, Reader, ReaderInfo, ReaderState,
    RegistryBuilder, ScanRequest,
};
use hopgraph_core::settings::{SessionContext, Settings};
use hopgraph_core::{Error, ErrorCode, Result};

const BATCHES: usize = 20_000;
const CALLS: usize = 1_000_000;

struct Bench {
    batch: RecordBatch,
}

struct State {
    batch: RecordBatch,
    _file: ExtFile,
}

impl Reader for Bench {
    type State = State;

    fn sniff(&self, _: &Ctx<'_>, _: &str, _: &[u8]) -> Result<Confidence> {
        Ok(Confidence::None)
    }

    fn open(&self, _: &Ctx<'_>, file: ExtFile, _: &str) -> Result<State> {
        Ok(State {
            batch: self.batch.clone(),
            _file: file,
        })
    }
}

impl ReaderState for State {
    fn schema(&mut self, _: &Ctx<'_>) -> Result<SchemaRef> {
        Ok(self.batch.schema())
    }

    fn splits(&mut self, _: &Ctx<'_>) -> Result<u64> {
        Ok(1)
    }

    fn scan(&mut self, _: &Ctx<'_>, _: &ScanRequest) -> Result<Box<dyn RecordBatchReader + Send>> {
        Ok(Box::new(stream(&self.batch)))
    }
}

fn stream(
    batch: &RecordBatch,
) -> RecordBatchIterator<
    std::vec::IntoIter<std::result::Result<RecordBatch, arrow_schema::ArrowError>>,
> {
    RecordBatchIterator::new(
        (0..BATCHES)
            .map(|_| Ok(batch.clone()))
            .collect::<Vec<_>>()
            .into_iter(),
        batch.schema(),
    )
}

fn batch(columns: usize) -> RecordBatch {
    let rows = 2048;
    let arrays: Vec<(String, ArrayRef)> = (0..columns)
        .map(|c| {
            let array: ArrayRef = if c % 2 == 0 {
                Arc::new(UInt64Array::from_iter_values(0..rows as u64))
            } else {
                Arc::new(StringArray::from_iter_values(
                    (0..rows).map(|i| format!("value-{i}")),
                ))
            };
            (format!("c{c}"), array)
        })
        .collect();
    RecordBatch::try_from_iter(arrays).unwrap()
}

fn nanos_per(start: Instant, n: usize) -> f64 {
    start.elapsed().as_nanos() as f64 / n as f64
}

fn main() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("hopgraph-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| Error::new(ErrorCode::IoError, e.to_string()))?;
    let input = dir.join("input");
    std::fs::write(&input, b"").map_err(|e| Error::new(ErrorCode::IoError, e.to_string()))?;
    let (settings, _) = Settings::open(SessionContext::probe(None), [], Vec::new())?;
    let op = Operation::new(settings.effective());

    println!("| Batch | Rust ns/batch | C descriptor ns/batch | Overhead ns/batch |");
    println!("| :--- | ---: | ---: | ---: |");
    for columns in [2, 8] {
        let batch = batch(columns);
        let mut builder = RegistryBuilder::new();
        builder.builtin("bench", "", |r| {
            r.reader(
                ReaderInfo {
                    format: "bench",
                    description: "",
                    file_extensions: &[],
                    headerless: true,
                },
                Bench {
                    batch: batch.clone(),
                },
            )
        })?;
        let registry = builder.build();
        let mut reader = registry.reader("bench").expect("registered").open(
            &op,
            HostFile::open(&input)?,
            "{}",
        )?;

        let mut best = (f64::MAX, f64::MAX);
        for _ in 0..5 {
            let start = Instant::now();
            for b in stream(&batch) {
                black_box(b.unwrap().num_rows());
            }
            best.0 = best.0.min(nanos_per(start, BATCHES));
            let start = Instant::now();
            for b in reader.scan(&op, &ScanRequest::default())? {
                black_box(b.unwrap().num_rows());
            }
            best.1 = best.1.min(nanos_per(start, BATCHES));
        }
        println!(
            "| 2,048 rows × {columns} columns | {:.0} | {:.0} | {:.0} |",
            best.0,
            best.1,
            best.1 - best.0
        );

        if columns == 2 {
            let mut fastest = f64::MAX;
            for _ in 0..5 {
                let start = Instant::now();
                for _ in 0..CALLS {
                    black_box(reader.splits(&op)?);
                }
                fastest = fastest.min(nanos_per(start, CALLS));
            }
            println!("\nOne callback (`splits`) through the descriptor: {fastest:.1} ns\n");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
