//! The registration points of specs/extension-abi.md, exercised through the C descriptors and
//! host table, as built-ins and extensions use them.

use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use arrow_array::{Array, ArrayRef, RecordBatch, RecordBatchIterator, StringArray, UInt64Array};
use arrow_schema::{DataType, Field, Schema, SchemaRef};

use super::abi::*;
use super::*;
use crate::error::{Error, ErrorCode, Result, WarningCode};
use crate::progress::{CancellationToken, Progress, ProgressSink, ProgressUnit};
use crate::settings::{Origin as SettingOrigin, SessionContext, Settings};

// -------------------------------------------------------------------------------------------
// Fixtures.

fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hopgraph-ext-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// An operation with `threads = 3` and its temp directory under `dir`.
fn operation(dir: &Path) -> Operation {
    let temp = dir.join("tmp");
    let temp = temp.to_str().unwrap();
    let (settings, _) = Settings::open(
        SessionContext::probe(None),
        [
            ("threads", "3", SettingOrigin::Argument),
            ("temp_directory", temp, SettingOrigin::Argument),
        ],
        Vec::new(),
    )
    .unwrap();
    Operation::new(settings.effective())
}

/// The `kv` test format: `#kv` on the first line, then `key<TAB>value` lines.
const MAGIC: &[u8] = b"#kv\n";

fn kv_file(dir: &Path, name: &str, rows: &[(u64, &str)]) -> PathBuf {
    let mut text = String::from_utf8(MAGIC.to_vec()).unwrap();
    for (k, v) in rows {
        text.push_str(&format!("{k}\t{v}\n"));
    }
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn kv_schema() -> SchemaRef {
    Arc::new(Schema::new(vec![
        Field::new("key", DataType::UInt64, false),
        Field::new("value", DataType::Utf8, false),
    ]))
}

/// What the `kv` reader saw, for assertions.
#[derive(Default)]
struct Seen {
    requests: Vec<ScanRequest>,
}

struct KvReader {
    seen: Arc<Mutex<Seen>>,
}

struct KvState {
    rows: Vec<(u64, String)>,
    seen: Arc<Mutex<Seen>>,
    _file: ExtFile,
}

impl Reader for KvReader {
    type State = KvState;

    fn sniff(&self, _: &Ctx<'_>, _: &str, head: &[u8]) -> Result<Confidence> {
        Ok(if head.starts_with(MAGIC) {
            Confidence::High
        } else {
            Confidence::None
        })
    }

    fn open(&self, ctx: &Ctx<'_>, file: ExtFile, options_json: &str) -> Result<KvState> {
        assert_eq!(options_json, r#"{"strict":true}"#);
        let size = file.info(ctx)?.size as usize;
        let mut bytes = vec![0; size];
        // Read in two pieces so a remote file takes several range reads.
        let half = size / 2;
        let first = file.read_at(ctx, 0, &mut bytes[..half])?;
        let second = file.read_at(ctx, half as u64, &mut bytes[half..])?;
        assert_eq!(first + second, size);
        let text = String::from_utf8(bytes)
            .map_err(|e| Error::new(ErrorCode::ParseError, e.to_string()))?;
        let Some(body) = text.strip_prefix("#kv\n") else {
            return Err(Error::new(ErrorCode::ParseError, "no #kv header").with_detail("line", "1"));
        };
        let rows = body
            .lines()
            .map(|l| {
                let (k, v) = l.split_once('\t').unwrap();
                (k.parse().unwrap(), v.to_owned())
            })
            .collect();
        Ok(KvState {
            rows,
            seen: Arc::clone(&self.seen),
            _file: file,
        })
    }
}

impl KvState {
    fn batch(&self, rows: &[(u64, String)], columns: &Option<Vec<usize>>) -> RecordBatch {
        let keys: ArrayRef = Arc::new(UInt64Array::from_iter_values(rows.iter().map(|r| r.0)));
        let values: ArrayRef = Arc::new(StringArray::from_iter_values(
            rows.iter().map(|r| r.1.as_str()),
        ));
        let all = RecordBatch::try_new(kv_schema(), vec![keys, values]).unwrap();
        match columns {
            None => all,
            Some(c) => all.project(c).unwrap(),
        }
    }
}

impl ReaderState for KvState {
    const RANDOM_ACCESS: bool = true;

    fn schema(&mut self, _: &Ctx<'_>) -> Result<SchemaRef> {
        Ok(kv_schema())
    }

    fn splits(&mut self, _: &Ctx<'_>) -> Result<u64> {
        Ok(2)
    }

    fn scan(
        &mut self,
        _: &Ctx<'_>,
        request: &ScanRequest,
    ) -> Result<Box<dyn arrow_array::RecordBatchReader + Send>> {
        self.seen.lock().unwrap().requests.push(request.clone());
        let half = self.rows.len().div_ceil(2);
        let rows = if request.split == 0 {
            &self.rows[..half]
        } else {
            &self.rows[half..]
        };
        let limit = request
            .limit
            .map_or(rows.len(), |l| rows.len().min(l as usize));
        // One batch per row, to exercise several get_next calls. Key 0 is a parse error,
        // raised mid-stream.
        let batches: Vec<_> = rows[..limit]
            .iter()
            .map(|r| match r.0 {
                0 => Err(stream_error(Error::new(
                    ErrorCode::ParseError,
                    format!("key 0 is reserved (value {})", r.1),
                ))),
                _ => Ok(self.batch(std::slice::from_ref(r), &request.columns)),
            })
            .collect();
        let schema = self.batch(&[], &request.columns).schema();
        Ok(Box::new(RecordBatchIterator::new(batches, schema)))
    }

    fn row_count(&mut self, _: &Ctx<'_>) -> Result<u64> {
        Ok(self.rows.len() as u64)
    }

    fn take(&mut self, _: &Ctx<'_>, column: usize, rows: &[u64]) -> Result<ArrayRef> {
        let picked: Vec<_> = rows
            .iter()
            .map(|&r| self.rows[r as usize].clone())
            .collect();
        Ok(self.batch(&picked, &None).column(column).clone())
    }
}

const KV: ReaderInfo = ReaderInfo {
    format: "kv",
    description: "Key-value test files",
    file_extensions: &["kv", "KVS"],
    headerless: false,
};

type Probe = Box<dyn Fn(&Ctx<'_>) -> Result<Confidence> + Send + Sync>;

/// A reader whose `sniff` runs a test's probe, to call host services from a callback.
struct ProbeReader(Probe);

struct NoState;

impl ReaderState for NoState {
    fn schema(&mut self, _: &Ctx<'_>) -> Result<SchemaRef> {
        unreachable!()
    }
    fn splits(&mut self, _: &Ctx<'_>) -> Result<u64> {
        unreachable!()
    }
    fn scan(
        &mut self,
        _: &Ctx<'_>,
        _: &ScanRequest,
    ) -> Result<Box<dyn arrow_array::RecordBatchReader + Send>> {
        unreachable!()
    }
}

impl Reader for ProbeReader {
    type State = NoState;

    fn sniff(&self, ctx: &Ctx<'_>, _: &str, _: &[u8]) -> Result<Confidence> {
        (self.0)(ctx)
    }

    fn open(&self, _: &Ctx<'_>, _: ExtFile, _: &str) -> Result<NoState> {
        Ok(NoState)
    }
}

fn probe_registry(
    probe: impl Fn(&Ctx<'_>) -> Result<Confidence> + Send + Sync + 'static,
) -> Registry {
    let mut builder = RegistryBuilder::new();
    builder
        .builtin("probe", "Host service probes", |r| {
            r.reader(
                ReaderInfo {
                    format: "probe",
                    description: "",
                    file_extensions: &[],
                    headerless: false,
                },
                ProbeReader(Box::new(probe)),
            )
        })
        .unwrap();
    builder.build()
}

fn probe(registry: &Registry, op: &Operation) -> Result<Confidence> {
    registry.reader("probe").unwrap().sniff(op, "x", b"")
}

/// Serves objects from memory under `mem://`.
struct MemFs {
    objects: Vec<(&'static str, &'static [u8])>,
}

impl Filesystem for MemFs {
    type Handle = &'static [u8];
    const CAN_LIST: bool = true;

    fn open(&self, _: &Ctx<'_>, url: &str) -> Result<&'static [u8]> {
        self.objects
            .iter()
            .find(|o| o.0 == url)
            .map(|o| o.1)
            .ok_or_else(|| Error::new(ErrorCode::InputNotFound, format!("{url} doesn't exist")))
    }

    fn stat(&self, ctx: &Ctx<'_>, url: &str) -> Result<FileInfo> {
        let bytes = self.open(ctx, url)?;
        Ok(FileInfo {
            size: bytes.len() as u64,
            mtime_us: Some(1_700_000_000_000_000),
            etag: Some(format!("\"{}\"", bytes.len())),
        })
    }

    fn list(
        &self,
        ctx: &Ctx<'_>,
        prefix: &str,
        each: &mut dyn FnMut(&str, &FileInfo) -> bool,
    ) -> Result<()> {
        // Reverse order: the host sorts.
        for (url, _) in self
            .objects
            .iter()
            .rev()
            .filter(|o| o.0.starts_with(prefix))
        {
            if !each(url, &self.stat(ctx, url)?) {
                break;
            }
        }
        Ok(())
    }

    fn read_range(
        &self,
        _: &Ctx<'_>,
        handle: &mut &'static [u8],
        offset: u64,
        buffer: &mut [u8],
    ) -> Result<usize> {
        // At most 5 bytes per call, so the host loops.
        let start = (offset as usize).min(handle.len());
        let n = buffer.len().min(handle.len() - start).min(5);
        buffer[..n].copy_from_slice(&handle[start..start + n]);
        Ok(n)
    }
}

// -------------------------------------------------------------------------------------------
// Layout.

#[cfg(hopgraph_layout_probe)]
#[repr(C)]
struct LayoutEntry {
    name: *const c_char,
    value: u64,
}

#[cfg(hopgraph_layout_probe)]
unsafe extern "C" {
    fn hopgraph_layout_probe(n_out: *mut usize) -> *const LayoutEntry;
}

#[cfg(hopgraph_layout_probe)]
macro_rules! rust_layout {
    ($($c:literal => $ty:ty { $($field:ident),* })+) => {
        vec![$(
            ($c.to_owned(), size_of::<$ty>() as u64),
            $((format!("{}.{}", $c, stringify!($field)), std::mem::offset_of!($ty, $field) as u64),)*
        )+]
    };
}

#[cfg(hopgraph_layout_probe)]
#[test]
fn the_rust_mirrors_match_the_c_header() {
    let mut n = 0;
    // SAFETY: the probe returns a static array of `n` entries with static names.
    let c: Vec<(String, u64)> = unsafe {
        let entries = std::slice::from_raw_parts(hopgraph_layout_probe(&mut n), n);
        entries
            .iter()
            .map(|e| (CStr::from_ptr(e.name).to_str().unwrap().to_owned(), e.value))
            .collect()
    };
    let rust = rust_layout! {
        "struct ArrowSchema" => ArrowSchema {}
        "struct ArrowArray" => ArrowArray {}
        "struct ArrowArrayStream" => ArrowArrayStream {}
        "hopgraph_ext_confidence" => hopgraph_ext_confidence {}
        "hopgraph_ext_compare_op" => hopgraph_ext_compare_op {}
        "hopgraph_ext_file_info" => hopgraph_ext_file_info { struct_size, size, mtime_us, etag }
        "hopgraph_filesystem" => hopgraph_filesystem {
            struct_size, scheme, description, user_data, open, stat, list, read_range, close
        }
        "hopgraph_ext_predicate" => hopgraph_ext_predicate { struct_size, column, op, value_type, values }
        "hopgraph_ext_scan_request" => hopgraph_ext_scan_request {
            struct_size, columns, n_columns, predicates, n_predicates, limit, split
        }
        "hopgraph_reader" => hopgraph_reader {
            struct_size, format, description, file_extensions, flags, user_data, sniff, open,
            schema, splits, scan, row_count, take, close
        }
        "hopgraph_ext_host" => hopgraph_ext_host {
            struct_size, abi_version, hopgraph_version, platform, register_scalar_function,
            register_aggregate_function, register_procedure, register_reader,
            register_filesystem, register_index_type, set_error, warn, alloc, free, reserve,
            release, create_temp_file, is_cancelled, report_progress, file_read, file_write,
            file_info, file_map, file_close, get_setting, query
        }
        "hopgraph_ext_info" => hopgraph_ext_info {
            struct_size, abi_version, name, version, description, license, min_hopgraph_version
        }
    };
    assert_eq!(rust, c);
}

// -------------------------------------------------------------------------------------------
// Lookup and listing.

#[test]
fn a_registered_reader_is_found_by_format_file_extension_and_content() {
    let dir = scratch("lookup");
    let op = operation(&dir);
    let mut builder = RegistryBuilder::new();
    builder
        .builtin("test_formats", "Formats for tests", |r| {
            r.reader(
                KV,
                KvReader {
                    seen: Arc::default(),
                },
            )
        })
        .unwrap();
    let registry = builder.build();

    let kv = registry.reader("kv").unwrap();
    assert_eq!(
        (
            kv.format(),
            kv.extension(),
            kv.random_access(),
            kv.headerless()
        ),
        ("kv", "test_formats", true, false)
    );
    assert_eq!(kv.file_extensions(), ["kv", "kvs"]);
    assert!(registry.reader("csv").is_none());

    for extension in ["kv", "KV", "kvs"] {
        let found: Vec<_> = registry
            .readers_for_extension(extension)
            .map(|r| r.format())
            .collect();
        assert_eq!(found, ["kv"], "{extension}");
    }
    assert_eq!(registry.readers_for_extension("csv").count(), 0);

    // By content, whatever the file is called.
    let answers = registry
        .sniff(&op, "data/edges.dat", b"#kv\n1\ta\n")
        .unwrap();
    let answers: Vec<_> = answers
        .iter()
        .map(|a| (a.reader.format(), a.confidence))
        .collect();
    assert_eq!(answers, [("kv", Confidence::High)]);
    assert!(
        registry
            .sniff(&op, "data/edges.kv", b"a,b\n")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn sniffing_asks_readers_of_the_file_extension_first() {
    let dir = scratch("sniff-order");
    let op = operation(&dir);
    let mut builder = RegistryBuilder::new();
    builder
        .builtin("formats", "", |r| {
            r.reader(
                ReaderInfo {
                    format: "a",
                    description: "",
                    file_extensions: &["a"],
                    headerless: false,
                },
                ProbeReader(Box::new(|_| Ok(Confidence::Low))),
            )?;
            r.reader(
                ReaderInfo {
                    format: "b",
                    description: "",
                    file_extensions: &["b"],
                    headerless: true,
                },
                ProbeReader(Box::new(|_| Ok(Confidence::High))),
            )
        })
        .unwrap();
    let registry = builder.build();
    let order = |path| -> Vec<_> {
        registry
            .sniff(&op, path, b"")
            .unwrap()
            .iter()
            .map(|a| a.reader.format().to_owned())
            .collect()
    };
    assert_eq!(order("x.a"), ["a", "b"]);
    assert_eq!(order("x.B"), ["b", "a"]);
    assert_eq!(order("dir.a/x"), ["a", "b"]);
}

#[test]
fn extensions_lists_built_ins_and_their_items() {
    let mut builder = RegistryBuilder::new();
    builder
        .builtin("test_formats", "Formats for tests", |r| {
            r.reader(
                KV,
                KvReader {
                    seen: Arc::default(),
                },
            )
        })
        .unwrap();
    builder
        .builtin("memory", "In-memory objects", |r| {
            r.filesystem(
                FilesystemInfo {
                    scheme: "mem",
                    description: "Objects in memory",
                },
                MemFs { objects: vec![] },
            )
        })
        .unwrap();
    let listing = builder.build().extensions();
    assert_eq!(
        listing,
        [
            ExtensionListing {
                name: "test_formats".into(),
                version: crate::VERSION.into(),
                description: "Formats for tests".into(),
                license: Some("Apache-2.0".into()),
                origin: Origin::Builtin,
                flagged: false,
                items: vec![ItemListing {
                    kind: ItemKind::Reader,
                    name: "kv".into(),
                    description: "Key-value test files".into()
                }],
            },
            ExtensionListing {
                name: "memory".into(),
                version: crate::VERSION.into(),
                description: "In-memory objects".into(),
                license: Some("Apache-2.0".into()),
                origin: Origin::Builtin,
                flagged: false,
                items: vec![ItemListing {
                    kind: ItemKind::Filesystem,
                    name: "mem".into(),
                    description: "Objects in memory".into()
                }],
            },
        ]
    );
    assert_eq!(
        (Origin::Builtin.as_str(), ItemKind::Filesystem.as_str()),
        ("built-in", "filesystem")
    );
}

// -------------------------------------------------------------------------------------------
// Calling readers and filesystems.

fn collect(stream: ScanStream<'_>) -> Vec<RecordBatch> {
    stream.map(|b| b.unwrap()).collect()
}

#[test]
fn a_reader_scans_and_takes_through_the_c_descriptor() {
    let dir = scratch("scan");
    let op = operation(&dir);
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut builder = RegistryBuilder::new();
    builder
        .builtin("test_formats", "", |r| {
            r.reader(
                KV,
                KvReader {
                    seen: Arc::clone(&seen),
                },
            )
        })
        .unwrap();
    let registry = builder.build();
    let path = kv_file(&dir, "a.kv", &[(1, "one"), (2, "two"), (3, "three")]);

    let mut reader = registry
        .reader("kv")
        .unwrap()
        .open(&op, HostFile::open(&path).unwrap(), r#"{"strict":true}"#)
        .unwrap();
    assert_eq!(reader.schema(&op).unwrap(), kv_schema());
    assert_eq!(reader.splits(&op).unwrap(), 2);

    // Every column of both splits.
    let mut keys = Vec::new();
    for split in 0..2 {
        for batch in collect(
            reader
                .scan(
                    &op,
                    &ScanRequest {
                        split,
                        ..ScanRequest::default()
                    },
                )
                .unwrap(),
        ) {
            assert_eq!(batch.schema(), kv_schema());
            keys.extend(
                batch
                    .column(0)
                    .as_any()
                    .downcast_ref::<UInt64Array>()
                    .unwrap()
                    .values()
                    .iter()
                    .copied(),
            );
        }
    }
    assert_eq!(keys, [1, 2, 3]);

    // A projection, a predicate, and a limit cross the boundary intact.
    let request = ScanRequest {
        columns: Some(vec![1]),
        predicates: vec![
            Predicate {
                column: 0,
                op: CompareOp::In,
                values: Some(Arc::new(UInt64Array::from(vec![1, 3]))),
            },
            Predicate {
                column: 1,
                op: CompareOp::IsNotNull,
                values: None,
            },
        ],
        limit: Some(1),
        split: 0,
    };
    let batches = collect(reader.scan(&op, &request).unwrap());
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].schema().field(0).name(), "value");
    assert_eq!(
        batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap()
            .value(0),
        "one"
    );
    let last = seen.lock().unwrap().requests.last().cloned().unwrap();
    assert_eq!(
        (last.columns, last.limit, last.split),
        (Some(vec![1]), Some(1), 0)
    );
    assert_eq!(last.predicates.len(), 2);
    assert_eq!(
        (last.predicates[0].column, last.predicates[0].op),
        (0, CompareOp::In)
    );
    assert_eq!(
        last.predicates[0]
            .values
            .as_ref()
            .unwrap()
            .as_any()
            .downcast_ref::<UInt64Array>()
            .unwrap()
            .values(),
        &[1, 3]
    );
    assert_eq!(
        (last.predicates[1].op, last.predicates[1].values.is_none()),
        (CompareOp::IsNotNull, true)
    );

    assert_eq!(reader.row_count(&op).unwrap(), 3);
    let taken = reader.take(&op, 1, &[2, 0]).unwrap();
    let taken = taken.as_any().downcast_ref::<StringArray>().unwrap();
    assert_eq!((taken.value(0), taken.value(1)), ("three", "one"));
}

#[test]
fn stream_errors_keep_their_code_and_cancellation_stops_a_scan() {
    let dir = scratch("stream");
    let token = CancellationToken::new();
    let op = operation(&dir).with_cancellation(token.clone());
    let mut builder = RegistryBuilder::new();
    builder
        .builtin("test_formats", "", |r| {
            r.reader(
                KV,
                KvReader {
                    seen: Arc::default(),
                },
            )
        })
        .unwrap();
    let registry = builder.build();
    let path = kv_file(
        &dir,
        "a.kv",
        &[(1, "one"), (2, "two"), (0, "zero"), (4, "four")],
    );
    let mut reader = registry
        .reader("kv")
        .unwrap()
        .open(&op, HostFile::open(&path).unwrap(), r#"{"strict":true}"#)
        .unwrap();

    // Split 1 is rows (0, zero) and (4, four): the first batch fails, and the stream ends.
    let mut stream = reader
        .scan(
            &op,
            &ScanRequest {
                split: 1,
                ..ScanRequest::default()
            },
        )
        .unwrap();
    assert_eq!(stream.schema(), kv_schema());
    let err = stream.next().unwrap().unwrap_err();
    assert_eq!(
        (err.code(), err.message()),
        (ErrorCode::ParseError, "key 0 is reserved (value zero)")
    );
    assert!(stream.next().is_none());

    // Cancelling between batches stops the stream with `cancelled`.
    let mut stream = reader.scan(&op, &ScanRequest::default()).unwrap();
    assert_eq!(stream.next().unwrap().unwrap().num_rows(), 1);
    token.cancel();
    assert_eq!(
        stream.next().unwrap().unwrap_err().code(),
        ErrorCode::Cancelled
    );
    assert!(stream.next().is_none());
}

#[test]
fn a_registered_filesystem_serves_reader_files_and_listings() {
    let dir = scratch("filesystem");
    let op = operation(&dir);
    const OBJECT: &[u8] = b"#kv\n7\tseven\n8\teight\n";
    let mut builder = RegistryBuilder::new();
    builder
        .builtin("test_formats", "", |r| {
            r.reader(
                KV,
                KvReader {
                    seen: Arc::default(),
                },
            )?;
            r.filesystem(
                FilesystemInfo {
                    scheme: "mem",
                    description: "",
                },
                MemFs {
                    objects: vec![
                        ("mem://b/x.kv", OBJECT),
                        ("mem://b/a.kv", &b"#kv\n"[..]),
                        ("mem://c/z.kv", &b""[..]),
                    ],
                },
            )
        })
        .unwrap();
    let registry = builder.build();
    let mem = registry.filesystem("MEM").unwrap();
    assert_eq!(mem.scheme(), "mem");

    let info = mem.stat(&op, "mem://b/x.kv").unwrap();
    assert_eq!(
        info,
        FileInfo {
            size: OBJECT.len() as u64,
            mtime_us: Some(1_700_000_000_000_000),
            etag: Some(format!("\"{}\"", OBJECT.len()))
        }
    );
    let listed: Vec<_> = mem
        .list(&op, "mem://b/")
        .unwrap()
        .unwrap()
        .into_iter()
        .map(|(url, _)| url)
        .collect();
    assert_eq!(listed, ["mem://b/a.kv", "mem://b/x.kv"]);

    // The reader reads the remote object through the host file, in 5-byte range reads.
    let file = mem.open(&op, "mem://b/x.kv").unwrap();
    assert_eq!(file.info().unwrap().etag.as_deref(), Some("\"20\""));
    let mut reader = registry
        .reader("kv")
        .unwrap()
        .open(&op, file, r#"{"strict":true}"#)
        .unwrap();
    assert_eq!(reader.row_count(&op).unwrap(), 2);

    let missing = mem.open(&op, "mem://b/nothing").err().unwrap();
    assert_eq!(missing.code(), ErrorCode::InputNotFound);
}

// -------------------------------------------------------------------------------------------
// Errors.

#[test]
fn built_in_errors_keep_their_code_message_and_details() {
    let dir = scratch("errors");
    let op = operation(&dir);
    let mut builder = RegistryBuilder::new();
    builder
        .builtin("test_formats", "", |r| {
            r.reader(
                KV,
                KvReader {
                    seen: Arc::default(),
                },
            )
        })
        .unwrap();
    let registry = builder.build();
    let path = dir.join("bad.kv");
    std::fs::write(&path, "no header\n").unwrap();
    let err = registry
        .reader("kv")
        .unwrap()
        .open(&op, HostFile::open(&path).unwrap(), r#"{"strict":true}"#)
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::ParseError);
    assert_eq!(err.message(), "no #kv header");
    assert_eq!(err.details(), [("line".into(), "1".to_owned())]);

    let missing = HostFile::open(&dir.join("missing.kv")).err().unwrap();
    assert_eq!(missing.code(), ErrorCode::InputNotFound);
}

#[test]
fn a_panicking_callback_reports_an_internal_error() {
    let op = operation(&scratch("panic"));
    let registry = probe_registry(|_| panic!("boom"));
    let err = probe(&registry, &op).unwrap_err();
    assert_eq!(err.code(), ErrorCode::InternalError);
    assert_eq!(err.message(), "sniff panicked: boom");
}

#[test]
fn the_first_error_a_callback_sets_is_the_one_reported() {
    let op = operation(&scratch("first-error"));
    // reserve fails inside the host, which records why; the callback then reports a generic
    // error of its own on the way out.
    struct Limited;
    impl MemoryBudget for Limited {
        fn reserve(&self, bytes: usize) -> Result<()> {
            Err(Error::new(
                ErrorCode::MemoryLimitExceeded,
                format!("{bytes} bytes is over the limit"),
            ))
        }
        fn release(&self, _: usize) {}
    }
    let op = op.with_memory(Arc::new(Limited));
    let registry = probe_registry(|ctx| ctx.reserve(100).map(|()| Confidence::None));
    let err = probe(&registry, &op).unwrap_err();
    assert_eq!(
        (err.code(), err.message()),
        (
            ErrorCode::MemoryLimitExceeded,
            "100 bytes is over the limit"
        )
    );
}

// -------------------------------------------------------------------------------------------
// Host services.

#[test]
fn settings_cancellation_progress_and_warnings_reach_callbacks() {
    type Report = (String, ProgressUnit, u64, Option<u64>);
    #[derive(Default)]
    struct Sink(Mutex<Vec<Report>>);
    impl ProgressSink for Sink {
        fn report(&self, p: &Progress<'_>) {
            self.0
                .lock()
                .unwrap()
                .push((p.phase.to_owned(), p.unit, p.done, p.total));
        }
    }
    let token = CancellationToken::new();
    let sink = Arc::new(Sink::default());
    let op = operation(&scratch("services"))
        .with_cancellation(token.clone())
        .with_progress(
            Arc::clone(&sink) as Arc<dyn ProgressSink>,
            "parse",
            ProgressUnit::Rows,
        );
    let registry = probe_registry(|ctx| {
        assert_eq!(ctx.setting("threads").as_deref(), Some("3"));
        assert_eq!(ctx.setting("no_such_setting"), None);
        ctx.report_progress(5, Some(10));
        ctx.report_progress(6, None);
        ctx.warn("threads_above_available", "an engine warning");
        ctx.warn("kv_odd", "a warning of its own");
        ctx.check_cancelled()?;
        Ok(Confidence::Low)
    });
    assert_eq!(probe(&registry, &op).unwrap(), Confidence::Low);
    assert_eq!(
        *sink.0.lock().unwrap(),
        [
            ("parse".to_owned(), ProgressUnit::Rows, 5, Some(10)),
            ("parse".to_owned(), ProgressUnit::Rows, 6, None)
        ]
    );
    let warnings = op.take_warnings();
    let warnings: Vec<_> = warnings
        .iter()
        .map(|w| (w.code(), w.message().to_owned()))
        .collect();
    assert_eq!(
        warnings,
        [
            (
                WarningCode::ThreadsAboveAvailable,
                "an engine warning".to_owned()
            ),
            (
                WarningCode::ExtensionWarning,
                "probe: kv_odd: a warning of its own".to_owned()
            ),
        ]
    );
    assert!(op.take_warnings().is_empty());

    token.cancel();
    assert_eq!(
        probe(&registry, &op).unwrap_err().code(),
        ErrorCode::Cancelled
    );
}

#[test]
fn alloc_and_free_charge_the_operation() {
    let counter = Arc::new(MemoryCounter::default());
    let op =
        operation(&scratch("alloc")).with_memory(Arc::clone(&counter) as Arc<dyn MemoryBudget>);
    let registry = probe_registry(|ctx| {
        let (alloc, free) = (HOST.alloc.unwrap(), HOST.free.unwrap());
        // SAFETY: a live context; blocks are freed with the size and alignment they got.
        unsafe {
            let a = alloc(ctx.raw, 1000, 64);
            assert_eq!(a as usize % 64, 0);
            a.cast::<u8>().write_bytes(0xAB, 1000);
            let b = alloc(ctx.raw, 0, 1);
            let c = alloc(ctx.raw, 0, 1);
            assert!(!b.is_null() && b != c, "size 0 returns unique pointers");
            free(a, 1000, 64);
            free(b, 0, 1);
            free(c, 0, 1);
            free(std::ptr::null_mut(), 0, 1);
            assert!(alloc(ctx.raw, 8, 3).is_null());
        }
        Ok(Confidence::None)
    });
    // The bad alignment set an error on the context, but the callback returned OK: it handled it.
    assert_eq!(probe(&registry, &op).unwrap(), Confidence::None);
    assert_eq!((counter.used(), counter.peak()), (0, 1000));
}

#[test]
fn temp_files_are_writable_and_deleted_when_closed() {
    let dir = scratch("temp");
    let op = operation(&dir);
    let registry = probe_registry(|ctx| {
        let file = ctx.temp_file()?;
        file.write_at(ctx, 3, b"spill")?;
        let mut back = [0; 8];
        assert_eq!(file.read_at(ctx, 0, &mut back)?, 8);
        assert_eq!(&back, b"\0\0\0spill");
        assert_eq!(file.info(ctx)?.size, 8);
        assert!(
            file.map(ctx, 0, 8).is_none(),
            "temp files read through file_read"
        );
        drop(file);
        Ok(Confidence::None)
    });
    probe(&registry, &op).unwrap();
    assert_eq!(std::fs::read_dir(dir.join("tmp")).unwrap().count(), 0);
}

#[test]
fn input_files_are_read_only() {
    let dir = scratch("read-only");
    let op = operation(&dir);
    let path = kv_file(&dir, "a.kv", &[]);
    let input = Mutex::new(Some(HostFile::open(&path).unwrap()));
    let registry = probe_registry(move |ctx| {
        let file = input.lock().unwrap().take().unwrap().into_raw();
        let (write, map) = (HOST.file_write.unwrap(), HOST.file_map.unwrap());
        // SAFETY: a live context and host file, closed below; a non-NULL map covers the range.
        let (status, mapped, past_end) = unsafe {
            let start = map(ctx.raw, file, 1, 3);
            (
                write(ctx.raw, file, 0, 1, b"x".as_ptr().cast()),
                (!start.is_null()).then(|| std::slice::from_raw_parts(start.cast::<u8>(), 3)),
                map(ctx.raw, file, 2, 3),
            )
        };
        assert_eq!(mapped, Some(&b"kv\n"[..]), "inputs map read-only");
        assert!(past_end.is_null(), "a range past the end doesn't map");
        // SAFETY: closes the file once.
        unsafe { HOST.file_close.unwrap()(file) };
        assert_eq!(status, HOPGRAPH_ERROR);
        Err(Error::new(
            ErrorCode::InternalError,
            "reported after the host's error",
        ))
    });
    let err = probe(&registry, &op).unwrap_err();
    assert_eq!(err.code(), ErrorCode::ExtensionInvalid);
    assert!(err.message().contains("read-only"), "{err}");
    assert_eq!(std::fs::read(&path).unwrap(), MAGIC);
}

// -------------------------------------------------------------------------------------------
// Registration rules.

#[test]
fn a_failed_built_in_registration_registers_nothing() {
    let mut builder = RegistryBuilder::new();
    let err = builder
        .builtin("formats", "", |r| {
            r.reader(
                KV,
                KvReader {
                    seen: Arc::default(),
                },
            )?;
            r.reader(
                KV,
                KvReader {
                    seen: Arc::default(),
                },
            )
        })
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::ExtensionConflict);
    assert_eq!(
        err.message(),
        "formats: the reader kv is already registered by HopGraph's built-in."
    );
    let bad_name = builder
        .builtin("formats", "", |r| {
            r.reader(
                ReaderInfo {
                    format: "Bad-Name",
                    ..KV
                },
                KvReader {
                    seen: Arc::default(),
                },
            )
        })
        .unwrap_err();
    assert_eq!(bad_name.code(), ErrorCode::ExtensionInvalid);
    let bad_extension = builder
        .builtin("formats", "", |r| {
            r.reader(
                ReaderInfo {
                    file_extensions: &[".kv"],
                    ..KV
                },
                KvReader {
                    seen: Arc::default(),
                },
            )
        })
        .unwrap_err();
    assert_eq!(bad_extension.code(), ErrorCode::ExtensionInvalid);
    let bad_scheme = builder
        .builtin("formats", "", |r| {
            r.filesystem(
                FilesystemInfo {
                    scheme: "s3://",
                    description: "",
                },
                MemFs { objects: vec![] },
            )
        })
        .unwrap_err();
    assert_eq!(bad_scheme.code(), ErrorCode::ExtensionInvalid);
    let registry = builder.build();
    assert!(registry.reader("kv").is_none());
    assert!(registry.extensions().is_empty());
}

#[test]
fn built_in_group_names_follow_extension_name_rules() {
    let mut builder = RegistryBuilder::new();
    builder.builtin("formats", "", |_| Ok(())).unwrap();
    for (name, code) in [
        ("formats", ErrorCode::ExtensionConflict),
        ("hopgraph", ErrorCode::ExtensionConflict),
        ("db", ErrorCode::ExtensionConflict),
        ("9lives", ErrorCode::ExtensionInvalid),
    ] {
        assert_eq!(
            builder.builtin(name, "", |_| Ok(())).unwrap_err().code(),
            code,
            "{name}"
        );
    }
}

// Extensions, through `hopgraph_extension_init_v1` functions linked into the test.

/// What test extensions' Rust registrars own; kept for the test process, as an extension
/// library's statics would be.
static EXTENSION_OWNED: Mutex<Vec<api::Owned>> = Mutex::new(Vec::new());

fn fill_info(info: *mut hopgraph_ext_info, name: &'static CStr, min_version: &'static CStr) {
    // SAFETY: the host passes a writable info.
    unsafe {
        info.write(hopgraph_ext_info {
            struct_size: size_of::<hopgraph_ext_info>() as u32,
            abi_version: HOPGRAPH_EXT_ABI_VERSION,
            name: name.as_ptr(),
            version: c"1.2.0".as_ptr(),
            description: c"Geographic formats".as_ptr(),
            license: c"MIT".as_ptr(),
            min_hopgraph_version: min_version.as_ptr(),
        });
    }
}

/// Registers through the safe registrar, as the post-1.0 wrapper crate will.
fn register_rust(
    host: *const hopgraph_ext_host,
    registrar: *mut hopgraph_ext_registrar,
    register: impl FnOnce(&mut Registrar<'_>) -> Result<()>,
) -> hopgraph_status {
    let mut owned = api::Owned::new();
    // SAFETY: a live registrar; `owned` is kept for the process below.
    let result = register(&mut unsafe { Registrar::new(&*host, registrar, &mut owned) });
    EXTENSION_OWNED.lock().unwrap().push(owned);
    if result.is_ok() {
        HOPGRAPH_OK
    } else {
        HOPGRAPH_ERROR
    }
}

unsafe extern "C" fn geo_init(
    host: *const hopgraph_ext_host,
    reg: *mut hopgraph_ext_registrar,
    info: *mut hopgraph_ext_info,
) -> hopgraph_status {
    fill_info(info, c"geo", c"0.0.0");
    register_rust(host, reg, |r| {
        r.reader(
            ReaderInfo {
                format: "geojson",
                description: "GeoJSON features",
                file_extensions: &["geojson"],
                headerless: true,
            },
            ProbeReader(Box::new(|ctx| {
                ctx.warn("geo_odd", "odd");
                Err(Error::new(ErrorCode::ParseError, "bad feature").with_detail("feature", "3"))
            })),
        )?;
        r.reader(
            ReaderInfo {
                format: "shapefile",
                description: "",
                file_extensions: &["shp"],
                headerless: true,
            },
            ProbeReader(Box::new(|ctx| {
                // An error code of the extension's own, as a C extension would set it.
                let set_error = HOST.set_error.unwrap();
                // SAFETY: a live context and static strings.
                unsafe {
                    set_error(
                        ctx.raw,
                        c"geo_invalid_ring".as_ptr(),
                        c"the ring isn't closed".as_ptr(),
                        c"{\"ring\": 2}".as_ptr(),
                    )
                };
                Err(Error::new(
                    ErrorCode::InternalError,
                    "ignored: the first error is reported",
                ))
            })),
        )
    })
}

unsafe extern "C" fn silent_sniff(
    _: *mut hopgraph_ext_context,
    _: *mut c_void,
    _: *const c_char,
    _: *const u8,
    _: usize,
    _: *mut hopgraph_ext_confidence,
) -> hopgraph_status {
    HOPGRAPH_ERROR
}
unsafe extern "C" fn dummy_open(
    _: *mut hopgraph_ext_context,
    _: *mut c_void,
    _: *mut hopgraph_ext_file,
    _: *const c_char,
    _: *mut *mut c_void,
) -> hopgraph_status {
    HOPGRAPH_ERROR
}
unsafe extern "C" fn dummy_schema(
    _: *mut hopgraph_ext_context,
    _: *mut c_void,
    _: *mut ArrowSchema,
) -> hopgraph_status {
    HOPGRAPH_ERROR
}
unsafe extern "C" fn dummy_splits(
    _: *mut hopgraph_ext_context,
    _: *mut c_void,
    _: *mut u64,
) -> hopgraph_status {
    HOPGRAPH_ERROR
}
unsafe extern "C" fn dummy_scan(
    _: *mut hopgraph_ext_context,
    _: *mut c_void,
    _: *const hopgraph_ext_scan_request,
    _: *mut ArrowArrayStream,
) -> hopgraph_status {
    HOPGRAPH_ERROR
}
unsafe extern "C" fn dummy_close(_: *mut c_void) {}

/// A C-style descriptor, as an extension written in C fills it in.
fn c_reader(format: &'static CStr, flags: u32) -> hopgraph_reader {
    hopgraph_reader {
        struct_size: size_of::<hopgraph_reader>() as u32,
        format: format.as_ptr(),
        description: std::ptr::null(),
        file_extensions: std::ptr::null(),
        flags,
        user_data: std::ptr::null_mut(),
        sniff: Some(silent_sniff),
        open: Some(dummy_open),
        schema: Some(dummy_schema),
        splits: Some(dummy_splits),
        scan: Some(dummy_scan),
        row_count: None,
        take: None,
        close: Some(dummy_close),
    }
}

unsafe extern "C" fn silent_init(
    host: *const hopgraph_ext_host,
    reg: *mut hopgraph_ext_registrar,
    info: *mut hopgraph_ext_info,
) -> hopgraph_status {
    fill_info(info, c"silent", c"0.0.0");
    // SAFETY: the host table and a live registrar.
    unsafe { (*host).register_reader.unwrap()(reg, &c_reader(c"silent", 0)) }
}

#[test]
fn extension_items_are_named_and_their_codes_kept() {
    let op = operation(&scratch("extension-errors"));
    let mut builder = RegistryBuilder::new();
    // SAFETY: test init functions follow the ABI.
    unsafe {
        builder.extension("geo", Origin::Local, geo_init).unwrap();
        builder
            .extension("silent", Origin::Official, silent_init)
            .unwrap();
    }
    let registry = builder.build();

    let err = registry
        .reader("geojson")
        .unwrap()
        .sniff(&op, "x", b"")
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::ParseError);
    assert_eq!(err.message(), "geo.geojson: parse_error: bad feature");
    assert_eq!(
        err.details(),
        [
            ("extension".into(), "geo".to_owned()),
            ("item".into(), "geojson".to_owned()),
            ("feature".into(), "3".to_owned())
        ]
    );
    let warnings = op.take_warnings();
    assert_eq!(
        (warnings[0].code(), warnings[0].message()),
        (WarningCode::ExtensionWarning, "geo.geojson: geo_odd: odd")
    );

    let err = registry
        .reader("shapefile")
        .unwrap()
        .sniff(&op, "x", b"")
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::ExtensionError);
    assert_eq!(
        err.message(),
        "geo.shapefile: geo_invalid_ring: the ring isn't closed"
    );
    assert!(
        err.details()
            .contains(&("code".into(), "geo_invalid_ring".to_owned()))
    );
    assert!(err.details().contains(&("ring".into(), "2".to_owned())));

    let err = registry
        .reader("silent")
        .unwrap()
        .sniff(&op, "x", b"")
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::ExtensionError);
    assert_eq!(
        err.message(),
        "silent.silent failed without saying why. Report this to the extension's authors."
    );

    let listing = registry.extensions();
    let summary: Vec<_> = listing
        .iter()
        .map(|e| {
            (
                e.name.as_str(),
                e.version.as_str(),
                e.origin,
                e.flagged,
                e.license.as_deref(),
                e.items.len(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("geo", "1.2.0", Origin::Local, false, Some("MIT"), 2),
            ("silent", "1.2.0", Origin::Official, true, Some("MIT"), 1)
        ]
    );
}

unsafe extern "C" fn shadowing_init(
    host: *const hopgraph_ext_host,
    reg: *mut hopgraph_ext_registrar,
    info: *mut hopgraph_ext_info,
) -> hopgraph_status {
    fill_info(info, c"shadow", c"0.0.0");
    // SAFETY: the host table and a live registrar.
    unsafe {
        (*host).register_reader.unwrap()(reg, &c_reader(c"fresh", 0));
        (*host).register_reader.unwrap()(reg, &c_reader(c"kv", 0))
    }
}

unsafe extern "C" fn unknown_flags_init(
    host: *const hopgraph_ext_host,
    reg: *mut hopgraph_ext_registrar,
    info: *mut hopgraph_ext_info,
) -> hopgraph_status {
    fill_info(info, c"flags", c"0.0.0");
    // SAFETY: the host table and a live registrar.
    unsafe { (*host).register_reader.unwrap()(reg, &c_reader(c"flagged", 1 << 7)) }
}

unsafe extern "C" fn random_access_without_take_init(
    host: *const hopgraph_ext_host,
    reg: *mut hopgraph_ext_registrar,
    info: *mut hopgraph_ext_info,
) -> hopgraph_status {
    fill_info(info, c"partial", c"0.0.0");
    // SAFETY: the host table and a live registrar.
    unsafe {
        (*host).register_reader.unwrap()(reg, &c_reader(c"partial", HOPGRAPH_READER_RANDOM_ACCESS))
    }
}

unsafe extern "C" fn function_init(
    host: *const hopgraph_ext_host,
    reg: *mut hopgraph_ext_registrar,
    info: *mut hopgraph_ext_info,
) -> hopgraph_status {
    fill_info(info, c"funcs", c"0.0.0");
    // SAFETY: the host table and a live registrar; the descriptor is never read.
    unsafe { (*host).register_scalar_function.unwrap()(reg, std::ptr::null()) }
}

unsafe extern "C" fn future_init(
    _: *const hopgraph_ext_host,
    _: *mut hopgraph_ext_registrar,
    info: *mut hopgraph_ext_info,
) -> hopgraph_status {
    fill_info(info, c"future", c"999.0.0");
    HOPGRAPH_OK
}

unsafe extern "C" fn other_abi_init(
    _: *const hopgraph_ext_host,
    _: *mut hopgraph_ext_registrar,
    info: *mut hopgraph_ext_info,
) -> hopgraph_status {
    fill_info(info, c"other", c"0.0.0");
    // SAFETY: the host passes a writable info.
    unsafe { (*info).abi_version = 2 };
    HOPGRAPH_OK
}

unsafe extern "C" fn refusing_init(
    _: *const hopgraph_ext_host,
    _: *mut hopgraph_ext_registrar,
    info: *mut hopgraph_ext_info,
) -> hopgraph_status {
    fill_info(info, c"refuses", c"0.0.0");
    // SAFETY: NULL context is allowed during init.
    unsafe {
        HOST.set_error.unwrap()(
            std::ptr::null_mut(),
            c"refuses_no_license".as_ptr(),
            c"no license key".as_ptr(),
            std::ptr::null(),
        )
    };
    HOPGRAPH_ERROR
}

#[test]
fn extension_loading_checks_versions_names_and_every_registration() {
    let mut builder = RegistryBuilder::new();
    builder
        .builtin("test_formats", "", |r| {
            r.reader(
                KV,
                KvReader {
                    seen: Arc::default(),
                },
            )
        })
        .unwrap();
    let cases: [(&str, hopgraph_extension_init_v1_fn, ErrorCode, &str); 8] = [
        (
            "shadow",
            shadowing_init,
            ErrorCode::ExtensionConflict,
            "shadow: the reader kv is already registered by HopGraph's built-in.",
        ),
        (
            "flags",
            unknown_flags_init,
            ErrorCode::ExtensionInvalid,
            "flags: the reader flagged sets flags 0x80 this HopGraph doesn't know. Upgrade HopGraph.",
        ),
        (
            "partial",
            random_access_without_take_init,
            ErrorCode::ExtensionInvalid,
            "partial: the reader partial has no row_count callback.",
        ),
        (
            "funcs",
            function_init,
            ErrorCode::ExtensionInvalid,
            "funcs: this HopGraph version can't register scalar functions yet. Use a HopGraph version that supports them.",
        ),
        (
            "future",
            future_init,
            ErrorCode::ExtensionIncompatible,
            "future needs HopGraph 999.0.0 or newer",
        ),
        (
            "other",
            other_abi_init,
            ErrorCode::ExtensionIncompatible,
            "other was built for extension ABI version 2",
        ),
        (
            "refuses",
            refusing_init,
            ErrorCode::ExtensionError,
            "refuses.init: refuses_no_license: no license key",
        ),
        (
            "renamed",
            future_init,
            ErrorCode::ExtensionIncompatible,
            "renamed needs HopGraph 999.0.0",
        ),
    ];
    for (name, init, code, message) in cases {
        // SAFETY: test init functions follow the ABI.
        let err = unsafe { builder.extension(name, Origin::Local, init) }.unwrap_err();
        assert_eq!(err.code(), code, "{name}: {err}");
        assert!(err.message().starts_with(message), "{name}: {err}");
    }
    // SAFETY: as above.
    unsafe {
        let err = builder
            .extension("geo2", Origin::Local, geo_init)
            .unwrap_err();
        assert_eq!(
            (err.code(), err.message()),
            (
                ErrorCode::ExtensionInvalid,
                "the extension loaded as geo2 calls itself \"geo\"."
            )
        );
        builder.extension("geo", Origin::Local, geo_init).unwrap();
        assert_eq!(
            builder
                .extension("geo", Origin::Local, geo_init)
                .unwrap_err()
                .code(),
            ErrorCode::ExtensionConflict
        );
        assert_eq!(
            builder
                .extension("hopgraph", Origin::Local, geo_init)
                .unwrap_err()
                .code(),
            ErrorCode::ExtensionInvalid
        );
    }
    // Only the built-in and geo registered; the failed shadow's "fresh" reader isn't visible.
    let registry = builder.build();
    assert!(registry.reader("fresh").is_none());
    let names: Vec<_> = registry.extensions().into_iter().map(|e| e.name).collect();
    assert_eq!(names, ["test_formats", "geo"]);
}
