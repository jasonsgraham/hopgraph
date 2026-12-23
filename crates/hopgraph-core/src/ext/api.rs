//! The implementer side: safe traits for readers and filesystems, the context and file handles
//! their callbacks get, and the registrar that turns implementations into descriptors with
//! `extern "C"` trampolines (specs/extension-abi.md, Rust ergonomics). Built-ins use it now;
//! the post-1.0 `hopgraph-extension` crate wraps the same code for extensions.

use std::any::Any;
use std::cell::RefCell;
use std::ffi::{CString, c_char, c_int, c_void};
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use arrow_array::ffi::from_ffi;
use arrow_array::{Array, ArrayRef, RecordBatchReader, StructArray, make_array};
use arrow_data::transform::MutableArrayData;
use arrow_schema::{ArrowError, SchemaRef};

use super::abi::*;
use super::host::text;
use super::{CompareOp, Confidence, FileInfo, Predicate, ScanRequest};
use crate::error::{Error, ErrorCode, Result};

/// The context of one callback: host services for errors, warnings, cancellation, progress,
/// settings, memory, and temp files. Valid only during the callback.
pub struct Ctx<'a> {
    host: &'static hopgraph_ext_host,
    pub(super) raw: *mut hopgraph_ext_context,
    _callback: PhantomData<&'a ()>,
}

/// A host call failed; the host recorded why on the context, and keeps that first error.
fn host_failed(what: &str) -> Error {
    Error::new(ErrorCode::ExtensionError, format!("{what} failed."))
}

fn c_text(text: &str) -> CString {
    CString::new(text.replace('\0', "\u{FFFD}")).expect("NULs were replaced")
}

impl Ctx<'_> {
    /// Whether the operation was cancelled. Poll at least every 10 ms of work.
    pub fn is_cancelled(&self) -> bool {
        let call = self.host.is_cancelled.expect("the host table is complete");
        // SAFETY: a live context.
        unsafe { call(self.raw) != 0 }
    }

    /// `Err(cancelled)` once the operation is cancelled.
    pub fn check_cancelled(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::new(
                ErrorCode::Cancelled,
                "The operation was cancelled.",
            ))
        } else {
            Ok(())
        }
    }

    /// Reports `done` of `total` units of work, when the total is known.
    pub fn report_progress(&self, done: u64, total: Option<u64>) {
        let call = self
            .host
            .report_progress
            .expect("the host table is complete");
        // SAFETY: a live context.
        unsafe { call(self.raw, done, total.unwrap_or(0)) }
    }

    /// Raises a warning with an engine warning code, or the extension's own.
    pub fn warn(&self, code: &str, message: &str) {
        let call = self.host.warn.expect("the host table is complete");
        let (code, message) = (c_text(code), c_text(message));
        // SAFETY: a live context and NUL-terminated strings.
        unsafe { call(self.raw, code.as_ptr(), message.as_ptr()) }
    }

    /// The effective value of a setting in canonical text form; `None` if there is no such
    /// setting.
    pub fn setting(&self, name: &str) -> Option<String> {
        let call = self.host.get_setting.expect("the host table is complete");
        let name = c_text(name);
        // SAFETY: a live context; the returned string is valid until the callback returns,
        // and is copied now.
        unsafe { text(call(self.raw, name.as_ptr())) }.map(|t| t.into_owned())
    }

    /// Charges `bytes` allocated outside the host to the operation's memory budget.
    pub fn reserve(&self, bytes: usize) -> Result<()> {
        let call = self.host.reserve.expect("the host table is complete");
        // SAFETY: a live context.
        match unsafe { call(self.raw, bytes) } {
            HOPGRAPH_OK => Ok(()),
            _ => Err(host_failed("reserve")),
        }
    }

    /// Credits `bytes` reserved earlier.
    pub fn release(&self, bytes: usize) {
        let call = self.host.release.expect("the host table is complete");
        // SAFETY: a live context.
        unsafe { call(self.raw, bytes) }
    }

    /// A file in the session's `temp_directory`, deleted when dropped.
    pub fn temp_file(&self) -> Result<ExtFile> {
        let call = self
            .host
            .create_temp_file
            .expect("the host table is complete");
        let mut file = ptr::null_mut();
        // SAFETY: a live context and an out-pointer.
        match unsafe { call(self.raw, &mut file) } {
            HOPGRAPH_OK => Ok(ExtFile {
                host: self.host,
                raw: file,
            }),
            _ => Err(host_failed("create_temp_file")),
        }
    }

    fn set_error(&self, error: &Error) {
        let call = self.host.set_error.expect("the host table is complete");
        let details = (!error.details().is_empty()).then(|| {
            let map: serde_json::Map<String, serde_json::Value> = error
                .details()
                .iter()
                .map(|(k, v)| (k.to_string(), serde_json::Value::String(v.clone())))
                .collect();
            c_text(&serde_json::Value::Object(map).to_string())
        });
        let (code, message) = (c_text(error.code().as_str()), c_text(&error.to_string()));
        // SAFETY: a live context (or NULL during init) and NUL-terminated strings.
        unsafe {
            call(
                self.raw,
                code.as_ptr(),
                message.as_ptr(),
                details.as_ref().map_or(ptr::null(), |d| d.as_ptr()),
            );
        }
    }
}

/// A file the host opened for a reader, or a temp file. Closed when dropped.
pub struct ExtFile {
    host: &'static hopgraph_ext_host,
    raw: *mut hopgraph_ext_file,
}

// SAFETY: host files may be used from any thread (specs/extension-abi.md, Threading).
unsafe impl Send for ExtFile {}

impl ExtFile {
    /// Reads up to `buffer.len()` bytes at `offset`; fewer only at the end of the file.
    pub fn read_at(&self, ctx: &Ctx<'_>, offset: u64, buffer: &mut [u8]) -> Result<usize> {
        let call = self.host.file_read.expect("the host table is complete");
        let mut n = 0;
        // SAFETY: a live context and file, and a writable buffer of this length.
        match unsafe {
            call(
                ctx.raw,
                self.raw,
                offset,
                buffer.len() as u64,
                buffer.as_mut_ptr().cast(),
                &mut n,
            )
        } {
            HOPGRAPH_OK => Ok(n as usize),
            _ => Err(host_failed("file_read")),
        }
    }

    /// Writes `buffer` at `offset`; temp files only.
    pub fn write_at(&self, ctx: &Ctx<'_>, offset: u64, buffer: &[u8]) -> Result<()> {
        let call = self.host.file_write.expect("the host table is complete");
        // SAFETY: a live context and file, and a readable buffer of this length.
        match unsafe {
            call(
                ctx.raw,
                self.raw,
                offset,
                buffer.len() as u64,
                buffer.as_ptr().cast(),
            )
        } {
            HOPGRAPH_OK => Ok(()),
            _ => Err(host_failed("file_write")),
        }
    }

    /// The file's size, modification time, and ETag.
    pub fn info(&self, ctx: &Ctx<'_>) -> Result<FileInfo> {
        let call = self.host.file_info.expect("the host table is complete");
        // SAFETY: all-zero is a valid info for the host to overwrite.
        let mut info: hopgraph_ext_file_info = unsafe { std::mem::zeroed() };
        // SAFETY: a live context and file, and an info to fill.
        if unsafe { call(ctx.raw, self.raw, &mut info) } != HOPGRAPH_OK {
            return Err(host_failed("file_info"));
        }
        Ok(FileInfo {
            size: info.size,
            mtime_us: (info.mtime_us != i64::MIN).then_some(info.mtime_us),
            // SAFETY: the ETag is NUL-terminated or NULL, valid until the next call on the file.
            etag: unsafe { text(info.etag) }.map(|t| t.into_owned()),
        })
    }

    /// The bytes at `offset..offset + length` mapped read-only, or `None` when the host can't
    /// map this file; then read it with [`ExtFile::read_at`].
    pub fn map(&self, ctx: &Ctx<'_>, offset: u64, length: usize) -> Option<&[u8]> {
        let call = self.host.file_map.expect("the host table is complete");
        // SAFETY: a live context and file.
        let start = unsafe { call(ctx.raw, self.raw, offset, length as u64) };
        // SAFETY: a non-NULL mapping covers `length` bytes until the file is closed.
        (!start.is_null())
            .then(|| unsafe { std::slice::from_raw_parts(start.cast::<u8>(), length) })
    }
}

impl Drop for ExtFile {
    fn drop(&mut self) {
        let call = self.host.file_close.expect("the host table is complete");
        // SAFETY: the file is open and closed once.
        unsafe { call(self.raw) }
    }
}

/// A container format (specs/extension-abi.md, Readers).
pub trait Reader: Send + Sync + 'static {
    /// An open file.
    type State: ReaderState;

    /// How sure the reader is that `head`, the start of `path`, is in its format.
    fn sniff(&self, ctx: &Ctx<'_>, path: &str, head: &[u8]) -> Result<Confidence>;

    /// Opens `file` with the input's options object (`"{}"` when none).
    fn open(&self, ctx: &Ctx<'_>, file: ExtFile, options_json: &str) -> Result<Self::State>;
}

/// An open reader file. The host calls it from one thread at a time.
pub trait ReaderState: Send + 'static {
    /// Whether [`ReaderState::row_count`] and [`ReaderState::take`] are implemented, which
    /// makes files attachable.
    const RANDOM_ACCESS: bool = false;

    /// The Arrow schema of the rows.
    fn schema(&mut self, ctx: &Ctx<'_>) -> Result<SchemaRef>;

    /// How many independent splits the file can be scanned in parallel as; at least 1.
    fn splits(&mut self, ctx: &Ctx<'_>) -> Result<u64>;

    /// One split as a stream of batches with exactly the requested columns. Predicates and the
    /// limit are hints. Errors the stream yields keep their code when made with
    /// [`stream_error`].
    fn scan(
        &mut self,
        ctx: &Ctx<'_>,
        request: &ScanRequest,
    ) -> Result<Box<dyn RecordBatchReader + Send>>;

    /// The number of rows (attachable readers).
    fn row_count(&mut self, ctx: &Ctx<'_>) -> Result<u64> {
        let _ = ctx;
        Err(Error::new(
            ErrorCode::InternalError,
            "row_count: this reader isn't attachable.",
        ))
    }

    /// The values of `column` at `rows` (attachable readers).
    fn take(&mut self, ctx: &Ctx<'_>, column: usize, rows: &[u64]) -> Result<ArrayRef> {
        let _ = (ctx, column, rows);
        Err(Error::new(
            ErrorCode::InternalError,
            "take: this reader isn't attachable.",
        ))
    }
}

/// A URL scheme (specs/extension-abi.md, URL schemes). Implementations make single attempts:
/// the host retries.
pub trait Filesystem: Send + Sync + 'static {
    /// An open object.
    type Handle: Send + 'static;

    /// Whether [`Filesystem::list`] is implemented, for globs.
    const CAN_LIST: bool = false;

    /// Opens `url` for range reads.
    fn open(&self, ctx: &Ctx<'_>, url: &str) -> Result<Self::Handle>;

    /// The size, modification time, and ETag of `url`.
    fn stat(&self, ctx: &Ctx<'_>, url: &str) -> Result<FileInfo>;

    /// Calls `each` with every object under `prefix`, in any order, until it returns `false`.
    fn list(
        &self,
        ctx: &Ctx<'_>,
        prefix: &str,
        each: &mut dyn FnMut(&str, &FileInfo) -> bool,
    ) -> Result<()> {
        let _ = (ctx, prefix, each);
        Err(Error::new(
            ErrorCode::InternalError,
            "list: this URL scheme can't list.",
        ))
    }

    /// Reads up to `buffer.len()` bytes at `offset`; fewer only at the end of the object.
    fn read_range(
        &self,
        ctx: &Ctx<'_>,
        handle: &mut Self::Handle,
        offset: u64,
        buffer: &mut [u8],
    ) -> Result<usize>;
}

/// An error for a scan's stream to yield. It crosses the Arrow C Stream Interface as
/// `<code>: <message>`, which the host reports with its code.
pub fn stream_error(error: Error) -> ArrowError {
    ArrowError::ExternalError(Box::new(error))
}

/// The text `get_last_error` returns for an error a stream yielded.
fn stream_error_text(error: &ArrowError) -> String {
    match error {
        ArrowError::ExternalError(source) => match source.downcast_ref::<Error>() {
            Some(error) => format!("{}: {error}", error.code()),
            None => format!("internal_error: {source}"),
        },
        other => format!("internal_error: {other}"),
    }
}

/// What a reader registers as.
#[derive(Clone, Copy, Debug)]
pub struct ReaderInfo {
    /// The ingest spec `format` value.
    pub format: &'static str,
    /// One line.
    pub description: &'static str,
    /// File extensions without the dot.
    pub file_extensions: &'static [&'static str],
    /// Whether it reports native types, so the sniffer infers none.
    pub headerless: bool,
}

/// What a filesystem registers as.
#[derive(Clone, Copy, Debug)]
pub struct FilesystemInfo {
    /// The URL scheme, lowercase, without `://`.
    pub scheme: &'static str,
    /// One line.
    pub description: &'static str,
}

/// What a registration owns: the adapters and strings its descriptors point at. The host
/// keeps it alive as long as anything can call through those descriptors.
pub(crate) type Owned = Vec<Box<dyn Any + Send + Sync>>;

/// A NULL-terminated array of strings a descriptor points at.
struct Strings(#[allow(dead_code, reason = "owned only to be dropped last")] Box<[*const c_char]>);

// SAFETY: the pointers are to `CString`s owned by the same registration, never written.
unsafe impl Send for Strings {}
// SAFETY: as above.
unsafe impl Sync for Strings {}

/// Registers readers and filesystems through the host table, during a built-in registration.
pub struct Registrar<'a> {
    host: &'static hopgraph_ext_host,
    raw: *mut hopgraph_ext_registrar,
    owned: &'a mut Owned,
}

impl<'a> Registrar<'a> {
    /// A registrar for `raw`, whose descriptors' adapters and strings go to `owned`.
    ///
    /// # Safety
    ///
    /// `raw` is the registrar of a running registration with this host, which outlives the
    /// returned value, and keeps `owned` alive while the descriptors can be called.
    pub(crate) unsafe fn new(
        host: &'static hopgraph_ext_host,
        raw: *mut hopgraph_ext_registrar,
        owned: &'a mut Owned,
    ) -> Self {
        Registrar { host, raw, owned }
    }

    /// A string the registration owns, for a descriptor to point at.
    fn text(&mut self, text: &str) -> *const c_char {
        let text = c_text(text);
        let pointer = text.as_ptr();
        self.owned.push(Box::new(text));
        pointer
    }

    /// Registers a reader.
    pub fn reader<R: Reader>(&mut self, info: ReaderInfo, reader: R) -> Result<()> {
        let adapter = Box::new(ReaderAdapter {
            host: self.host,
            reader,
        });
        let user_data = ptr::from_ref::<ReaderAdapter<R>>(&adapter)
            .cast_mut()
            .cast();
        self.owned.push(adapter);
        let extensions: Box<[*const c_char]> = info
            .file_extensions
            .iter()
            .map(|e| self.text(e))
            .chain([ptr::null()])
            .collect();
        let file_extensions = extensions.as_ptr();
        self.owned.push(Box::new(Strings(extensions)));
        let random_access = <R::State as ReaderState>::RANDOM_ACCESS;
        let descriptor = hopgraph_reader {
            struct_size: size_of::<hopgraph_reader>() as u32,
            format: self.text(info.format),
            description: self.text(info.description),
            file_extensions,
            flags: if random_access {
                HOPGRAPH_READER_RANDOM_ACCESS
            } else {
                0
            } | if info.headerless {
                HOPGRAPH_READER_HEADERLESS
            } else {
                0
            },
            user_data,
            sniff: Some(reader_sniff::<R>),
            open: Some(reader_open::<R>),
            schema: Some(state_schema::<R::State>),
            splits: Some(state_splits::<R::State>),
            scan: Some(state_scan::<R::State>),
            row_count: random_access.then_some(state_row_count::<R::State> as _),
            take: random_access.then_some(state_take::<R::State> as _),
            close: Some(state_close::<R::State>),
        };
        let register = self
            .host
            .register_reader
            .expect("the host table is complete");
        // SAFETY: a live registrar and a complete descriptor, copied by the host.
        match unsafe { register(self.raw, &descriptor) } {
            HOPGRAPH_OK => Ok(()),
            _ => Err(host_failed("register_reader")),
        }
    }

    /// Registers a URL scheme.
    pub fn filesystem<F: Filesystem>(&mut self, info: FilesystemInfo, filesystem: F) -> Result<()> {
        let adapter = Box::new(FilesystemAdapter {
            host: self.host,
            filesystem,
        });
        let user_data = ptr::from_ref::<FilesystemAdapter<F>>(&adapter)
            .cast_mut()
            .cast();
        self.owned.push(adapter);
        let descriptor = hopgraph_filesystem {
            struct_size: size_of::<hopgraph_filesystem>() as u32,
            scheme: self.text(info.scheme),
            description: self.text(info.description),
            user_data,
            open: Some(fs_open::<F>),
            stat: Some(fs_stat::<F>),
            list: F::CAN_LIST.then_some(fs_list::<F> as _),
            read_range: Some(fs_read_range::<F>),
            close: Some(fs_close::<F>),
        };
        let register = self
            .host
            .register_filesystem
            .expect("the host table is complete");
        // SAFETY: a live registrar and a complete descriptor, copied by the host.
        match unsafe { register(self.raw, &descriptor) } {
            HOPGRAPH_OK => Ok(()),
            _ => Err(host_failed("register_filesystem")),
        }
    }
}

// -------------------------------------------------------------------------------------------
// Trampolines: every entry point catches panics and reports errors through set_error.

struct ReaderAdapter<R> {
    host: &'static hopgraph_ext_host,
    reader: R,
}

struct StateBox<S> {
    host: &'static hopgraph_ext_host,
    state: S,
}

struct FilesystemAdapter<F> {
    host: &'static hopgraph_ext_host,
    filesystem: F,
}

struct HandleBox<F: Filesystem> {
    /// Valid while the registration's owner lives, which outlives every open handle.
    adapter: *const FilesystemAdapter<F>,
    handle: F::Handle,
}

fn panic_message(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("a non-string panic")
}

/// Runs a callback body: `Ok` is `HOPGRAPH_OK`; an error or a panic is reported through
/// `set_error` and is `HOPGRAPH_ERROR`.
fn guard(
    host: &'static hopgraph_ext_host,
    raw: *mut hopgraph_ext_context,
    entry: &str,
    body: impl FnOnce(&Ctx<'_>) -> Result<()>,
) -> hopgraph_status {
    let ctx = Ctx {
        host,
        raw,
        _callback: PhantomData,
    };
    match catch_unwind(AssertUnwindSafe(|| body(&ctx))) {
        Ok(Ok(())) => HOPGRAPH_OK,
        Ok(Err(error)) => {
            ctx.set_error(&error);
            HOPGRAPH_ERROR
        }
        Err(payload) => {
            let message = format!("{entry} panicked: {}", panic_message(payload.as_ref()));
            ctx.set_error(&Error::new(ErrorCode::InternalError, message));
            HOPGRAPH_ERROR
        }
    }
}

fn arrow_error(entry: &str, error: &arrow_schema::ArrowError) -> Error {
    Error::new(ErrorCode::InternalError, format!("{entry}: {error}"))
}

/// # Safety
///
/// `user_data` is the `ReaderAdapter<R>` of a descriptor `Registrar::reader` built.
unsafe fn reader_adapter<'a, R>(user_data: *mut c_void) -> &'a ReaderAdapter<R> {
    // SAFETY: per the contract above; the registration's owner keeps it alive while the
    // descriptor can be called.
    unsafe { &*user_data.cast::<ReaderAdapter<R>>() }
}

/// # Safety
///
/// `state` is a `StateBox<S>` from `reader_open` that isn't closed, used by one thread.
unsafe fn state_box<'a, S>(state: *mut c_void) -> &'a mut StateBox<S> {
    // SAFETY: per the contract above.
    unsafe { &mut *state.cast::<StateBox<S>>() }
}

unsafe extern "C" fn reader_sniff<R: Reader>(
    ctx: *mut hopgraph_ext_context,
    user_data: *mut c_void,
    path: *const c_char,
    head: *const u8,
    head_len: usize,
    confidence_out: *mut hopgraph_ext_confidence,
) -> hopgraph_status {
    // SAFETY: the host passes this descriptor's user_data.
    let adapter = unsafe { reader_adapter::<R>(user_data) };
    guard(adapter.host, ctx, "sniff", |c| {
        // SAFETY: the host passes a NUL-terminated path and `head_len` readable bytes.
        let (path, head) = unsafe {
            (
                text(path).unwrap_or_default(),
                if head_len == 0 {
                    &[][..]
                } else {
                    std::slice::from_raw_parts(head, head_len)
                },
            )
        };
        let confidence = adapter.reader.sniff(c, &path, head)?;
        // SAFETY: a valid out-pointer.
        unsafe { confidence_out.write(confidence.to_abi()) };
        Ok(())
    })
}

unsafe extern "C" fn reader_open<R: Reader>(
    ctx: *mut hopgraph_ext_context,
    user_data: *mut c_void,
    file: *mut hopgraph_ext_file,
    options_json: *const c_char,
    state_out: *mut *mut c_void,
) -> hopgraph_status {
    // SAFETY: the host passes this descriptor's user_data.
    let adapter = unsafe { reader_adapter::<R>(user_data) };
    // Owned from here on, so it closes on every path out.
    let file = ExtFile {
        host: adapter.host,
        raw: file,
    };
    guard(adapter.host, ctx, "open", move |c| {
        // SAFETY: a NUL-terminated options object or NULL.
        let options = unsafe { text(options_json) }.unwrap_or("{}".into());
        let state = adapter.reader.open(c, file, &options)?;
        let state = Box::new(StateBox {
            host: adapter.host,
            state,
        });
        // SAFETY: a valid out-pointer.
        unsafe { state_out.write(Box::into_raw(state).cast()) };
        Ok(())
    })
}

unsafe extern "C" fn state_schema<S: ReaderState>(
    ctx: *mut hopgraph_ext_context,
    state: *mut c_void,
    out: *mut ArrowSchema,
) -> hopgraph_status {
    // SAFETY: the host passes an open state.
    let state = unsafe { state_box::<S>(state) };
    guard(state.host, ctx, "schema", |c| {
        let schema = state.state.schema(c)?;
        let ffi = ArrowSchema::try_from(schema.as_ref()).map_err(|e| arrow_error("schema", &e))?;
        // SAFETY: a writable schema the host hasn't initialized.
        unsafe { out.write(ffi) };
        Ok(())
    })
}

unsafe extern "C" fn state_splits<S: ReaderState>(
    ctx: *mut hopgraph_ext_context,
    state: *mut c_void,
    n_splits_out: *mut u64,
) -> hopgraph_status {
    // SAFETY: the host passes an open state.
    let state = unsafe { state_box::<S>(state) };
    guard(state.host, ctx, "splits", |c| {
        let n = state.state.splits(c)?;
        // SAFETY: a valid out-pointer.
        unsafe { n_splits_out.write(n) };
        Ok(())
    })
}

unsafe extern "C" fn release_nothing(array: *mut ArrowArray) {
    // SAFETY: called on our own bitwise copy, which owns nothing.
    unsafe { (*array).set_release(None) };
}

/// Copies an array the caller only lends for the call.
///
/// # Safety
///
/// `array` and `schema` are valid Arrow C Data structs for the duration of the call.
unsafe fn copy_borrowed(array: *const ArrowArray, schema: *const ArrowSchema) -> Result<ArrayRef> {
    // SAFETY: a bitwise copy that releases nothing, so the lender's buffers stay its own; the
    // data is copied before the copy is dropped.
    let data = unsafe {
        let mut view = ptr::read(array);
        view.set_release(Some(release_nothing));
        from_ffi(view, &*schema)
    }
    .map_err(|e| arrow_error("predicate", &e))?;
    let mut copy = MutableArrayData::new(vec![&data], false, data.len());
    copy.try_extend(0, 0, data.len())
        .map_err(|e| arrow_error("predicate", &e))?;
    Ok(make_array(copy.freeze()))
}

/// # Safety
///
/// `request` is a valid scan request for the call.
unsafe fn request_from_abi(request: *const hopgraph_ext_scan_request) -> Result<ScanRequest> {
    // SAFETY: per the contract above.
    let r = unsafe { &*request };
    let invalid = |what: String| Error::new(ErrorCode::InternalError, format!("scan: {what}"));
    let columns = if r.columns.is_null() {
        None
    } else {
        // SAFETY: `n_columns` readable indexes.
        let raw = unsafe { std::slice::from_raw_parts(r.columns, r.n_columns) };
        Some(
            raw.iter()
                .map(|&c| usize::try_from(c).map_err(|_| invalid(format!("negative column {c}"))))
                .collect::<Result<Vec<_>>>()?,
        )
    };
    let raw = if r.predicates.is_null() {
        &[][..]
    } else {
        // SAFETY: `n_predicates` readable predicates.
        unsafe { std::slice::from_raw_parts(r.predicates, r.n_predicates) }
    };
    let mut predicates = Vec::with_capacity(raw.len());
    for p in raw {
        let op = CompareOp::from_abi(p.op)
            .ok_or_else(|| invalid(format!("unknown comparison {}", p.op)))?;
        let column = usize::try_from(p.column)
            .map_err(|_| invalid(format!("negative column {}", p.column)))?;
        let values = if p.values.is_null() || p.value_type.is_null() {
            None
        } else {
            // SAFETY: the host lends valid arrays for the call.
            Some(unsafe { copy_borrowed(p.values, p.value_type) }?)
        };
        predicates.push(Predicate { column, op, values });
    }
    Ok(ScanRequest {
        columns,
        predicates,
        limit: u64::try_from(r.limit).ok(),
        split: r.split,
    })
}

unsafe extern "C" fn state_scan<S: ReaderState>(
    ctx: *mut hopgraph_ext_context,
    state: *mut c_void,
    request: *const hopgraph_ext_scan_request,
    out: *mut ArrowArrayStream,
) -> hopgraph_status {
    // SAFETY: the host passes an open state.
    let state = unsafe { state_box::<S>(state) };
    guard(state.host, ctx, "scan", |c| {
        // SAFETY: the host passes a valid request.
        let request = unsafe { request_from_abi(request) }?;
        let stream = export_stream(state.state.scan(c, &request)?);
        // SAFETY: a writable stream the host hasn't initialized.
        unsafe { out.write(stream) };
        Ok(())
    })
}

/// A scan's stream as the host sees it: Arrow C Stream callbacks over the reader's batches, with
/// errors as `<code>: <message>` and panics caught.
struct ExportedStream {
    reader: Box<dyn RecordBatchReader + Send>,
    last_error: Option<CString>,
}

/// errno's EIO: the C Stream Interface returns errno codes.
const STREAM_FAILED: c_int = 5;

fn export_stream(reader: Box<dyn RecordBatchReader + Send>) -> ArrowArrayStream {
    let private = Box::new(ExportedStream {
        reader,
        last_error: None,
    });
    // SAFETY: the callbacks below implement the C Stream Interface over `private`, which
    // `stream_release` frees.
    unsafe {
        ArrowArrayStream::new_unchecked(
            Some(stream_get_schema),
            Some(stream_get_next),
            Some(stream_get_last_error),
            Some(stream_release),
            Box::into_raw(private).cast(),
        )
    }
}

/// # Safety
///
/// `stream` is a live stream from `export_stream`, used by one thread.
unsafe fn exported<'a>(stream: *mut ArrowArrayStream) -> &'a mut ExportedStream {
    // SAFETY: per the contract above.
    unsafe { &mut *(*stream).private_data().cast::<ExportedStream>() }
}

unsafe extern "C" fn stream_get_schema(
    stream: *mut ArrowArrayStream,
    out: *mut ArrowSchema,
) -> c_int {
    // SAFETY: the consumer passes the live stream.
    let private = unsafe { exported(stream) };
    match ArrowSchema::try_from(private.reader.schema().as_ref()) {
        Ok(schema) => {
            // SAFETY: a writable schema the consumer hasn't initialized.
            unsafe { out.write(schema) };
            0
        }
        Err(e) => {
            private.last_error = Some(c_text(&format!("internal_error: {e}")));
            STREAM_FAILED
        }
    }
}

unsafe extern "C" fn stream_get_next(stream: *mut ArrowArrayStream, out: *mut ArrowArray) -> c_int {
    // SAFETY: the consumer passes the live stream.
    let private = unsafe { exported(stream) };
    let next = catch_unwind(AssertUnwindSafe(|| private.reader.next()));
    let array = match next {
        Ok(None) => ArrowArray::empty(),
        Ok(Some(Ok(batch))) => ArrowArray::new(&StructArray::from(batch).into_data()),
        Ok(Some(Err(error))) => {
            private.last_error = Some(c_text(&stream_error_text(&error)));
            return STREAM_FAILED;
        }
        Err(payload) => {
            let message = format!(
                "internal_error: scan stream panicked: {}",
                panic_message(payload.as_ref())
            );
            private.last_error = Some(c_text(&message));
            return STREAM_FAILED;
        }
    };
    // SAFETY: a writable array the consumer hasn't initialized; an empty one ends the stream.
    unsafe { out.write(array) };
    0
}

unsafe extern "C" fn stream_get_last_error(stream: *mut ArrowArrayStream) -> *const c_char {
    // SAFETY: the consumer passes the live stream.
    let private = unsafe { exported(stream) };
    private
        .last_error
        .as_ref()
        .map_or(ptr::null(), |e| e.as_ptr())
}

unsafe extern "C" fn stream_release(stream: *mut ArrowArrayStream) {
    // SAFETY: the consumer releases the live stream once; marking it released per the spec.
    unsafe {
        drop(Box::from_raw(
            (*stream).private_data().cast::<ExportedStream>(),
        ));
        (*stream).set_private_data(ptr::null_mut());
        (*stream).set_release(None);
    }
}

unsafe extern "C" fn state_row_count<S: ReaderState>(
    ctx: *mut hopgraph_ext_context,
    state: *mut c_void,
    rows_out: *mut u64,
) -> hopgraph_status {
    // SAFETY: the host passes an open state.
    let state = unsafe { state_box::<S>(state) };
    guard(state.host, ctx, "row_count", |c| {
        let rows = state.state.row_count(c)?;
        // SAFETY: a valid out-pointer.
        unsafe { rows_out.write(rows) };
        Ok(())
    })
}

unsafe extern "C" fn state_take<S: ReaderState>(
    ctx: *mut hopgraph_ext_context,
    state: *mut c_void,
    column: i32,
    rows: *const u64,
    n_rows: usize,
    out: *mut ArrowArray,
) -> hopgraph_status {
    // SAFETY: the host passes an open state.
    let state = unsafe { state_box::<S>(state) };
    guard(state.host, ctx, "take", |c| {
        let column = usize::try_from(column).map_err(|_| {
            Error::new(
                ErrorCode::InternalError,
                format!("take: negative column {column}"),
            )
        })?;
        let rows = if n_rows == 0 {
            &[][..]
        } else {
            // SAFETY: `n_rows` readable row numbers.
            unsafe { std::slice::from_raw_parts(rows, n_rows) }
        };
        let array = state.state.take(c, column, rows)?;
        // SAFETY: a writable array the host hasn't initialized.
        unsafe { out.write(ArrowArray::new(&array.to_data())) };
        Ok(())
    })
}

unsafe extern "C" fn state_close<S: ReaderState>(state: *mut c_void) {
    if !state.is_null() {
        // SAFETY: the state came from `reader_open` and is closed once.
        drop(unsafe { Box::from_raw(state.cast::<StateBox<S>>()) });
    }
}

/// # Safety
///
/// `user_data` is the `FilesystemAdapter<F>` of a descriptor `Registrar::filesystem` built.
unsafe fn fs_adapter<'a, F>(user_data: *mut c_void) -> &'a FilesystemAdapter<F> {
    // SAFETY: per the contract above; the registration's owner keeps it alive while the
    // descriptor can be called.
    unsafe { &*user_data.cast::<FilesystemAdapter<F>>() }
}

fn info_to_abi(info: &FileInfo, etag: *const c_char) -> hopgraph_ext_file_info {
    hopgraph_ext_file_info {
        struct_size: size_of::<hopgraph_ext_file_info>() as u32,
        size: info.size,
        mtime_us: info.mtime_us.unwrap_or(i64::MIN),
        etag,
    }
}

thread_local! {
    /// The ETag `stat` last returned on this thread, valid until its next call.
    static ETAG: RefCell<Option<CString>> = const { RefCell::new(None) };
}

unsafe extern "C" fn fs_open<F: Filesystem>(
    ctx: *mut hopgraph_ext_context,
    user_data: *mut c_void,
    url: *const c_char,
    handle_out: *mut *mut c_void,
) -> hopgraph_status {
    // SAFETY: the host passes this descriptor's user_data.
    let adapter = unsafe { fs_adapter::<F>(user_data) };
    guard(adapter.host, ctx, "open", |c| {
        // SAFETY: a NUL-terminated URL.
        let url = unsafe { text(url) }.unwrap_or_default();
        let handle = adapter.filesystem.open(c, &url)?;
        let boxed = Box::new(HandleBox {
            adapter: ptr::from_ref(adapter),
            handle,
        });
        // SAFETY: a valid out-pointer.
        unsafe { handle_out.write(Box::into_raw(boxed).cast()) };
        Ok(())
    })
}

unsafe extern "C" fn fs_stat<F: Filesystem>(
    ctx: *mut hopgraph_ext_context,
    user_data: *mut c_void,
    url: *const c_char,
    info_out: *mut hopgraph_ext_file_info,
) -> hopgraph_status {
    // SAFETY: the host passes this descriptor's user_data.
    let adapter = unsafe { fs_adapter::<F>(user_data) };
    guard(adapter.host, ctx, "stat", |c| {
        // SAFETY: a NUL-terminated URL.
        let url = unsafe { text(url) }.unwrap_or_default();
        let info = adapter.filesystem.stat(c, &url)?;
        let etag = ETAG.with(|slot| {
            let mut slot = slot.borrow_mut();
            *slot = info.etag.as_deref().map(c_text);
            slot.as_ref().map_or(ptr::null(), |e| e.as_ptr())
        });
        // SAFETY: a valid out-pointer.
        unsafe { info_out.write(info_to_abi(&info, etag)) };
        Ok(())
    })
}

unsafe extern "C" fn fs_list<F: Filesystem>(
    ctx: *mut hopgraph_ext_context,
    user_data: *mut c_void,
    prefix_url: *const c_char,
    each: hopgraph_ext_list_fn,
    list_state: *mut c_void,
) -> hopgraph_status {
    // SAFETY: the host passes this descriptor's user_data.
    let adapter = unsafe { fs_adapter::<F>(user_data) };
    guard(adapter.host, ctx, "list", |c| {
        let each = each.ok_or_else(|| Error::new(ErrorCode::InternalError, "list: no callback"))?;
        // SAFETY: a NUL-terminated URL.
        let prefix = unsafe { text(prefix_url) }.unwrap_or_default();
        adapter.filesystem.list(c, &prefix, &mut |url, info| {
            let (url, etag) = (c_text(url), info.etag.as_deref().map(c_text));
            let info = info_to_abi(info, etag.as_ref().map_or(ptr::null(), |e| e.as_ptr()));
            // SAFETY: the host's callback and state, with strings valid for the call.
            unsafe { each(list_state, url.as_ptr(), &info) == 0 }
        })
    })
}

unsafe extern "C" fn fs_read_range<F: Filesystem>(
    ctx: *mut hopgraph_ext_context,
    handle: *mut c_void,
    offset: u64,
    length: u64,
    buffer: *mut c_void,
    bytes_read_out: *mut u64,
) -> hopgraph_status {
    // SAFETY: the host passes an open handle from `fs_open`, used by one thread at a time.
    let handle = unsafe { &mut *handle.cast::<HandleBox<F>>() };
    // SAFETY: the registration's owner outlives the handles opened through it.
    let adapter = unsafe { &*handle.adapter };
    guard(adapter.host, ctx, "read_range", |c| {
        let length = usize::try_from(length).map_err(|_| {
            Error::new(
                ErrorCode::InternalError,
                "read_range: the length doesn't fit in memory",
            )
        })?;
        let buffer = if length == 0 {
            &mut [][..]
        } else {
            // SAFETY: `length` writable bytes.
            unsafe { std::slice::from_raw_parts_mut(buffer.cast::<u8>(), length) }
        };
        let n = adapter
            .filesystem
            .read_range(c, &mut handle.handle, offset, buffer)?;
        // SAFETY: a valid out-pointer.
        unsafe { bytes_read_out.write(n as u64) };
        Ok(())
    })
}

unsafe extern "C" fn fs_close<F: Filesystem>(handle: *mut c_void) {
    if !handle.is_null() {
        // SAFETY: the handle came from `fs_open` and is closed once.
        drop(unsafe { Box::from_raw(handle.cast::<HandleBox<F>>()) });
    }
}
