//! The host side of the ABI: the [`HOST`] table, the [`Operation`] a callback's context reports
//! to, host files, and memory charging.

use std::alloc::{self, Layout};
use std::borrow::Cow;
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use super::FileInfo;
use super::abi::*;
use super::registry::{self, Item};
use crate::error::{Error, ErrorCode, Result, Warning};
use crate::io::{Advice, Map, ReadOnlyFile};
use crate::progress::{CancellationToken, NoProgress, Progress, ProgressSink, ProgressUnit};
use crate::settings::Effective;

/// Where an operation's memory is charged. M1-34's accountant implements it over the session's
/// `memory_limit`; [`MemoryCounter`] counts without a limit.
pub trait MemoryBudget: Send + Sync {
    /// Charges `bytes`, or fails with `memory_limit_exceeded`.
    fn reserve(&self, bytes: usize) -> Result<()>;
    /// Credits `bytes` reserved earlier.
    fn release(&self, bytes: usize);
}

/// Counts charged memory and its peak, without a limit.
#[derive(Debug, Default)]
pub struct MemoryCounter {
    used: AtomicUsize,
    peak: AtomicUsize,
}

impl MemoryCounter {
    /// Bytes charged now.
    pub fn used(&self) -> usize {
        self.used.load(Ordering::Relaxed)
    }

    /// The most bytes charged at once.
    pub fn peak(&self) -> usize {
        self.peak.load(Ordering::Relaxed)
    }
}

impl MemoryBudget for MemoryCounter {
    fn reserve(&self, bytes: usize) -> Result<()> {
        let used = self.used.fetch_add(bytes, Ordering::Relaxed) + bytes;
        self.peak.fetch_max(used, Ordering::Relaxed);
        Ok(())
    }

    fn release(&self, bytes: usize) {
        self.used.fetch_sub(bytes, Ordering::Relaxed);
    }
}

/// What extension callbacks report to: one operation's settings, cancellation, progress,
/// memory budget, and the warnings its callbacks raise. Shared by every worker thread of the
/// operation; each callback gets its own context pointing at it.
pub struct Operation {
    settings: Effective,
    cancellation: CancellationToken,
    progress: Arc<dyn ProgressSink>,
    phase: Cow<'static, str>,
    unit: ProgressUnit,
    memory: Arc<dyn MemoryBudget>,
    warnings: Mutex<Vec<Warning>>,
}

impl Operation {
    /// An operation with these settings, never cancelled, reporting no progress, counting its
    /// memory with a [`MemoryCounter`].
    pub fn new(settings: Effective) -> Operation {
        Operation {
            settings,
            cancellation: CancellationToken::new(),
            progress: Arc::new(NoProgress),
            phase: Cow::Borrowed("read"),
            unit: ProgressUnit::Bytes,
            memory: Arc::new(MemoryCounter::default()),
            warnings: Mutex::new(Vec::new()),
        }
    }

    /// Cancels the operation's callbacks when `token` is cancelled.
    #[must_use]
    pub fn with_cancellation(mut self, token: CancellationToken) -> Operation {
        self.cancellation = token;
        self
    }

    /// Reports callbacks' `report_progress` calls to `sink` as `phase`, counted in `unit`.
    #[must_use]
    pub fn with_progress(
        mut self,
        sink: Arc<dyn ProgressSink>,
        phase: impl Into<Cow<'static, str>>,
        unit: ProgressUnit,
    ) -> Operation {
        self.progress = sink;
        self.phase = phase.into();
        self.unit = unit;
        self
    }

    /// Charges callbacks' `alloc` and `reserve` to `budget`.
    #[must_use]
    pub fn with_memory(mut self, budget: Arc<dyn MemoryBudget>) -> Operation {
        self.memory = budget;
        self
    }

    /// The settings callbacks see.
    pub fn settings(&self) -> &Effective {
        &self.settings
    }

    /// The operation's cancellation token.
    pub fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    /// The warnings callbacks raised so far, in order; clears them.
    pub fn take_warnings(&self) -> Vec<Warning> {
        std::mem::take(&mut *self.warnings.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Runs one callback of `item` with a fresh context, and turns `HOPGRAPH_ERROR` into the
    /// error the callback set.
    pub(crate) fn call(
        &self,
        item: &Item,
        callback: impl FnOnce(*mut hopgraph_ext_context) -> hopgraph_status,
    ) -> Result<()> {
        let mut context = Context {
            op: self,
            item,
            error: None,
            scratch: Vec::new(),
        };
        let status = callback(ptr::from_mut(&mut context).cast());
        if status == HOPGRAPH_OK {
            Ok(())
        } else {
            Err(context
                .error
                .take()
                .unwrap_or_else(|| item.silent_failure()))
        }
    }
}

/// The host object behind a `hopgraph_ext_context` pointer: valid for one callback.
struct Context<'op> {
    op: &'op Operation,
    item: &'op Item,
    error: Option<Error>,
    /// Strings handed to the callback (settings), freed when it returns.
    scratch: Vec<CString>,
}

impl Context<'_> {
    /// Records `error` unless the callback already set one: the first error is the cause.
    fn fail(&mut self, error: Error) {
        self.error.get_or_insert(error);
    }
}

/// # Safety
///
/// `ctx` is NULL or a pointer the host passed to the running callback.
unsafe fn context<'a>(ctx: *mut hopgraph_ext_context) -> Option<&'a mut Context<'a>> {
    // SAFETY: the host passes `Operation::call`'s `Context` as `ctx`, alive for the callback.
    unsafe { ctx.cast::<Context<'a>>().as_mut() }
}

/// # Safety
///
/// `text` is NULL or a NUL-terminated string.
pub(crate) unsafe fn text<'a>(text: *const c_char) -> Option<Cow<'a, str>> {
    // SAFETY: the caller guarantees a NUL-terminated string when non-NULL.
    (!text.is_null()).then(|| unsafe { CStr::from_ptr(text) }.to_string_lossy())
}

// -------------------------------------------------------------------------------------------
// Errors raised while no callback context exists: during `hopgraph_extension_init_v1`.

thread_local! {
    static INIT: RefCell<Option<(Item, Option<Error>)>> = const { RefCell::new(None) };
}

/// Runs `init` with `set_error(NULL, …)` recording against `item`; returns its result and the
/// first error it set.
pub(crate) fn with_init_scope<T>(item: Item, init: impl FnOnce() -> T) -> (T, Option<Error>) {
    INIT.with(|slot| *slot.borrow_mut() = Some((item, None)));
    let result = init();
    let error = INIT.with(|slot| slot.borrow_mut().take().and_then(|(_, e)| e));
    (result, error)
}

// -------------------------------------------------------------------------------------------
// The host table.

const VERSION: &CStr =
    match CStr::from_bytes_with_nul(concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes()) {
        Ok(version) => version,
        Err(_) => panic!("the crate version has no NUL"),
    };

const PLATFORM: &CStr = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    c"linux-x86_64"
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    c"linux-arm64"
} else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
    c"macos-x86_64"
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    c"macos-arm64"
} else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
    c"windows-x86_64"
} else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
    c"windows-arm64"
} else {
    c"unsupported"
};

/// The host table every built-in and extension calls (specs/extension-abi.md, Host API).
pub static HOST: hopgraph_ext_host = hopgraph_ext_host {
    struct_size: size_of::<hopgraph_ext_host>() as u32,
    abi_version: HOPGRAPH_EXT_ABI_VERSION,
    hopgraph_version: VERSION.as_ptr(),
    platform: PLATFORM.as_ptr(),
    register_scalar_function: Some(registry::register_scalar_function),
    register_aggregate_function: Some(registry::register_aggregate_function),
    register_procedure: Some(registry::register_procedure),
    register_reader: Some(registry::register_reader),
    register_filesystem: Some(registry::register_filesystem),
    register_index_type: Some(registry::register_index_type),
    set_error: Some(host_set_error),
    warn: Some(host_warn),
    alloc: Some(host_alloc),
    free: Some(host_free),
    reserve: Some(host_reserve),
    release: Some(host_release),
    create_temp_file: Some(host_create_temp_file),
    is_cancelled: Some(host_is_cancelled),
    report_progress: Some(host_report_progress),
    file_read: Some(host_file_read),
    file_write: Some(host_file_write),
    file_info: Some(host_file_info),
    file_map: Some(host_file_map),
    file_close: Some(host_file_close),
    get_setting: Some(host_get_setting),
    query: Some(host_query),
};

unsafe extern "C" fn host_set_error(
    ctx: *mut hopgraph_ext_context,
    code: *const c_char,
    message: *const c_char,
    details_json: *const c_char,
) {
    // SAFETY: the ABI requires NUL-terminated strings or NULL.
    let (code, message, details) = unsafe { (text(code), text(message), text(details_json)) };
    let code = code.unwrap_or(Cow::Borrowed("extension_error"));
    let message = message.unwrap_or_default();
    // SAFETY: `ctx` is NULL or the running callback's context.
    match unsafe { context(ctx) } {
        Some(ctx) => {
            let error = ctx.item.error(&code, &message, details.as_deref());
            ctx.fail(error);
        }
        None => INIT.with(|slot| {
            if let Some((item, error)) = slot.borrow_mut().as_mut() {
                let new = item.error(&code, &message, details.as_deref());
                error.get_or_insert(new);
            }
        }),
    }
}

unsafe extern "C" fn host_warn(
    ctx: *mut hopgraph_ext_context,
    code: *const c_char,
    message: *const c_char,
) {
    // SAFETY: `ctx` is the running callback's context; strings are NUL-terminated or NULL.
    let (Some(ctx), code, message) = (unsafe { context(ctx) }, unsafe { text(code) }, unsafe {
        text(message)
    }) else {
        return;
    };
    let warning = ctx.item.warning(
        code.as_deref().unwrap_or("extension_warning"),
        message.as_deref().unwrap_or_default(),
    );
    ctx.op
        .warnings
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(warning);
}

/// Bytes before every `alloc` block holding its budget, so `free` (which has no context) can
/// credit it. Blocks are aligned to at least this.
const ALLOC_HEADER: usize = 16;

fn alloc_layout(size: usize, align: usize) -> Option<(Layout, usize)> {
    let header = align.max(ALLOC_HEADER);
    let layout = Layout::from_size_align(header.checked_add(size)?, header).ok()?;
    Some((layout, header))
}

unsafe extern "C" fn host_alloc(
    ctx: *mut hopgraph_ext_context,
    size: usize,
    align: usize,
) -> *mut c_void {
    // SAFETY: `ctx` is the running callback's context.
    let Some(ctx) = (unsafe { context(ctx) }) else {
        return ptr::null_mut();
    };
    let layout = if align.is_power_of_two() {
        alloc_layout(size, align)
    } else {
        None
    };
    let Some((layout, header)) = layout else {
        ctx.fail(Error::new(
            ErrorCode::ExtensionInvalid,
            format!("alloc({size}, {align}): the alignment must be a power of two and the size must fit in memory."),
        ));
        return ptr::null_mut();
    };
    if let Err(error) = ctx.op.memory.reserve(size) {
        ctx.fail(error);
        return ptr::null_mut();
    }
    // SAFETY: `layout` has a nonzero size (the header).
    let base = unsafe { alloc::alloc(layout) };
    if base.is_null() {
        ctx.op.memory.release(size);
        ctx.fail(Error::new(
            ErrorCode::MemoryLimitExceeded,
            format!(
                "The system couldn't allocate {size} bytes. Lower memory_limit or free memory."
            ),
        ));
        return ptr::null_mut();
    }
    let budget: *const dyn MemoryBudget = Arc::into_raw(Arc::clone(&ctx.op.memory));
    // SAFETY: `header >= ALLOC_HEADER` bytes precede the block inside the allocation, and the
    // slot is 16-aligned because the block is aligned to `header`, a multiple of 16.
    unsafe {
        let block = base.add(header);
        block
            .sub(ALLOC_HEADER)
            .cast::<*const dyn MemoryBudget>()
            .write(budget);
        block.cast()
    }
}

unsafe extern "C" fn host_free(block: *mut c_void, size: usize, align: usize) {
    if block.is_null() {
        return;
    }
    let (layout, header) =
        alloc_layout(size, align).expect("free gets the size and alignment alloc got");
    let block = block.cast::<u8>();
    // SAFETY: `block` came from `host_alloc` with this size and alignment, which wrote the
    // budget it charged into the header and allocated `layout` starting `header` bytes before.
    unsafe {
        let budget = Arc::from_raw(
            block
                .sub(ALLOC_HEADER)
                .cast::<*const dyn MemoryBudget>()
                .read(),
        );
        budget.release(size);
        alloc::dealloc(block.sub(header), layout);
    }
}

unsafe extern "C" fn host_reserve(ctx: *mut hopgraph_ext_context, bytes: usize) -> hopgraph_status {
    // SAFETY: `ctx` is the running callback's context.
    let Some(ctx) = (unsafe { context(ctx) }) else {
        return HOPGRAPH_ERROR;
    };
    match ctx.op.memory.reserve(bytes) {
        Ok(()) => HOPGRAPH_OK,
        Err(error) => {
            ctx.fail(error);
            HOPGRAPH_ERROR
        }
    }
}

unsafe extern "C" fn host_release(ctx: *mut hopgraph_ext_context, bytes: usize) {
    // SAFETY: `ctx` is the running callback's context.
    if let Some(ctx) = unsafe { context(ctx) } {
        ctx.op.memory.release(bytes);
    }
}

unsafe extern "C" fn host_create_temp_file(
    ctx: *mut hopgraph_ext_context,
    file_out: *mut *mut hopgraph_ext_file,
) -> hopgraph_status {
    // SAFETY: `ctx` is the running callback's context.
    let Some(ctx) = (unsafe { context(ctx) }) else {
        return HOPGRAPH_ERROR;
    };
    match HostFile::temp(&ctx.op.settings.temp_directory) {
        Ok(file) => {
            // SAFETY: `file_out` is a valid out-pointer.
            unsafe { file_out.write(file.into_raw()) };
            HOPGRAPH_OK
        }
        Err(error) => {
            ctx.fail(error);
            HOPGRAPH_ERROR
        }
    }
}

unsafe extern "C" fn host_is_cancelled(ctx: *mut hopgraph_ext_context) -> i32 {
    // SAFETY: `ctx` is the running callback's context.
    unsafe { context(ctx) }.is_some_and(|ctx| ctx.op.cancellation.is_cancelled()) as i32
}

unsafe extern "C" fn host_report_progress(ctx: *mut hopgraph_ext_context, done: u64, total: u64) {
    // SAFETY: `ctx` is the running callback's context.
    if let Some(ctx) = unsafe { context(ctx) } {
        ctx.op.progress.report(&Progress {
            phase: &ctx.op.phase,
            unit: ctx.op.unit,
            done,
            total: (total > 0).then_some(total),
        });
    }
}

unsafe extern "C" fn host_file_read(
    ctx: *mut hopgraph_ext_context,
    file: *mut hopgraph_ext_file,
    offset: u64,
    length: u64,
    buffer: *mut c_void,
    bytes_read_out: *mut u64,
) -> hopgraph_status {
    // SAFETY: `ctx` is the running callback's context and `file` a host file it owns.
    let (Some(ctx), Some(file)) = (unsafe { context(ctx) }, unsafe { HostFile::from_raw(file) })
    else {
        return HOPGRAPH_ERROR;
    };
    let Ok(length) = usize::try_from(length) else {
        ctx.fail(Error::new(
            ErrorCode::ExtensionInvalid,
            "file_read: the length doesn't fit in memory.",
        ));
        return HOPGRAPH_ERROR;
    };
    // SAFETY: the caller provides `length` writable bytes at `buffer`.
    let buffer = unsafe { std::slice::from_raw_parts_mut(buffer.cast::<u8>(), length) };
    match file.read_at(ctx.op, offset, buffer) {
        Ok(n) => {
            // SAFETY: `bytes_read_out` is a valid out-pointer.
            unsafe { bytes_read_out.write(n as u64) };
            HOPGRAPH_OK
        }
        Err(error) => {
            ctx.fail(error);
            HOPGRAPH_ERROR
        }
    }
}

unsafe extern "C" fn host_file_write(
    ctx: *mut hopgraph_ext_context,
    file: *mut hopgraph_ext_file,
    offset: u64,
    length: u64,
    buffer: *const c_void,
) -> hopgraph_status {
    // SAFETY: `ctx` is the running callback's context and `file` a host file it owns.
    let (Some(ctx), Some(file)) = (unsafe { context(ctx) }, unsafe { HostFile::from_raw(file) })
    else {
        return HOPGRAPH_ERROR;
    };
    let Ok(length) = usize::try_from(length) else {
        ctx.fail(Error::new(
            ErrorCode::ExtensionInvalid,
            "file_write: the length doesn't fit in memory.",
        ));
        return HOPGRAPH_ERROR;
    };
    // SAFETY: the caller provides `length` readable bytes at `buffer`.
    let buffer = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), length) };
    match file.write_at(offset, buffer) {
        Ok(()) => HOPGRAPH_OK,
        Err(error) => {
            ctx.fail(error);
            HOPGRAPH_ERROR
        }
    }
}

unsafe extern "C" fn host_file_info(
    ctx: *mut hopgraph_ext_context,
    file: *mut hopgraph_ext_file,
    info_out: *mut hopgraph_ext_file_info,
) -> hopgraph_status {
    // SAFETY: `ctx` is the running callback's context and `file` a host file it owns.
    let (Some(ctx), Some(file)) = (unsafe { context(ctx) }, unsafe { HostFile::from_raw(file) })
    else {
        return HOPGRAPH_ERROR;
    };
    match file.info() {
        Ok(info) => {
            let etag = file.keep_etag(info.etag);
            // SAFETY: `info_out` is a valid out-pointer; the ETag lives in the file.
            unsafe {
                info_out.write(hopgraph_ext_file_info {
                    struct_size: size_of::<hopgraph_ext_file_info>() as u32,
                    size: info.size,
                    mtime_us: info.mtime_us.unwrap_or(i64::MIN),
                    etag,
                });
            }
            HOPGRAPH_OK
        }
        Err(error) => {
            ctx.fail(error);
            HOPGRAPH_ERROR
        }
    }
}

/// Reader inputs on local disk map read-only, once per file, for the file's life; temp files
/// and files from a registered filesystem return NULL, and the reader uses `file_read`.
unsafe extern "C" fn host_file_map(
    ctx: *mut hopgraph_ext_context,
    file: *mut hopgraph_ext_file,
    offset: u64,
    length: u64,
) -> *const c_void {
    // SAFETY: `ctx` is the running callback's context; `file` is open.
    let (Some(ctx), Some(file)) = (unsafe { context(ctx) }, unsafe { HostFile::from_raw(file) })
    else {
        return ptr::null();
    };
    match file.map() {
        Ok(Some(bytes)) => match offset.checked_add(length) {
            Some(end) if end <= bytes.len() as u64 => bytes[offset as usize..].as_ptr().cast(),
            _ => ptr::null(),
        },
        Ok(None) => ptr::null(),
        Err(error) => {
            ctx.fail(error);
            ptr::null()
        }
    }
}

unsafe extern "C" fn host_file_close(file: *mut hopgraph_ext_file) {
    if !file.is_null() {
        // SAFETY: `file` came from `HostFile::into_raw` and is closed once.
        drop(unsafe { Box::from_raw(file.cast::<HostFile>()) });
    }
}

unsafe extern "C" fn host_get_setting(
    ctx: *mut hopgraph_ext_context,
    name: *const c_char,
) -> *const c_char {
    // SAFETY: `ctx` is the running callback's context; `name` is NUL-terminated or NULL.
    let (Some(ctx), Some(name)) = (unsafe { context(ctx) }, unsafe { text(name) }) else {
        return ptr::null();
    };
    let Some(value) = ctx.op.settings.canonical(&name) else {
        return ptr::null();
    };
    let value = CString::new(value).expect("canonical setting values have no NUL");
    let pointer = value.as_ptr();
    ctx.scratch.push(value);
    pointer
}

unsafe extern "C" fn host_query(
    ctx: *mut hopgraph_ext_context,
    _cypher: *const c_char,
    _params_type: *const ArrowSchema,
    _params: *const ArrowArray,
    _out: *mut ArrowArrayStream,
) -> hopgraph_status {
    // SAFETY: `ctx` is the running callback's context.
    if let Some(ctx) = unsafe { context(ctx) } {
        ctx.fail(Error::new(
            ErrorCode::ExtensionInvalid,
            "query: only procedures flagged HOPGRAPH_PROCEDURE_READS_GRAPH may query the graph.",
        ));
    }
    HOPGRAPH_ERROR
}

// -------------------------------------------------------------------------------------------
// Host files.

/// A file the host opened for a reader, or a temp file: what a `hopgraph_ext_file` points at.
/// Readers own the files they are given and close them with `file_close`.
pub struct HostFile {
    source: Source,
    /// The ETag `file_info` last returned, kept until the next call on the file.
    etag: Mutex<Option<CString>>,
}

enum Source {
    /// A reader's input on local disk, opened read-only.
    Input {
        file: ReadOnlyFile,
        path: PathBuf,
        /// The whole file, mapped on the first `file_map`.
        map: OnceLock<Map>,
    },
    /// A temp file for spilling.
    Temp { file: File, path: PathBuf },
    Remote {
        item: Item,
        descriptor: hopgraph_filesystem,
        handle: Mutex<*mut c_void>,
        url: String,
        info: FileInfo,
    },
}

// SAFETY: a remote handle is used under its mutex, one thread at a time, as the ABI requires;
// filesystem descriptors must be callable from any thread.
unsafe impl Send for HostFile {}
// SAFETY: as above.
unsafe impl Sync for HostFile {}

impl HostFile {
    /// Opens a local file for reading.
    pub fn open(path: &Path) -> Result<HostFile> {
        let file = ReadOnlyFile::open(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Error::new(
                    ErrorCode::InputNotFound,
                    format!("{} doesn't exist.", path.display()),
                )
                .with_detail("path", path.display().to_string())
            } else {
                Error::io("open", path, &e)
            }
        })?;
        Ok(HostFile::new(Source::Input {
            file,
            path: path.to_owned(),
            map: OnceLock::new(),
        }))
    }

    /// A file in `directory` for spilling, deleted when it is closed.
    pub fn temp(directory: &Path) -> Result<HostFile> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        std::fs::create_dir_all(directory).map_err(|e| Error::io("create", directory, &e))?;
        let path = directory.join(format!(
            "ext-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options
                .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE);
        }
        let file = options
            .open(&path)
            .map_err(|e| Error::io("create", &path, &e))?;
        #[cfg(unix)]
        std::fs::remove_file(&path).map_err(|e| Error::io("unlink", &path, &e))?;
        Ok(HostFile::new(Source::Temp { file, path }))
    }

    fn new(source: Source) -> HostFile {
        HostFile {
            source,
            etag: Mutex::new(None),
        }
    }

    /// The whole file mapped read-only, for a reader's input on local disk; `None` for other
    /// files.
    fn map(&self) -> Result<Option<&[u8]>> {
        let Source::Input { file, path, map } = &self.source else {
            return Ok(None);
        };
        if let Some(map) = map.get() {
            return Ok(Some(map.bytes()));
        }
        // Readers scan their inputs; a racing second map is dropped.
        let mapped = file
            .map(Advice::Sequential)
            .map_err(|e| Error::io("map", path, &e))?;
        Ok(Some(map.get_or_init(|| mapped).bytes()))
    }

    /// A file opened through a registered filesystem.
    pub(crate) fn remote(
        item: Item,
        descriptor: hopgraph_filesystem,
        handle: *mut c_void,
        url: String,
        info: FileInfo,
    ) -> HostFile {
        HostFile {
            source: Source::Remote {
                item,
                descriptor,
                handle: Mutex::new(handle),
                url,
                info,
            },
            etag: Mutex::new(None),
        }
    }

    /// Hands the file to a callback; it comes back through `file_close`.
    pub(crate) fn into_raw(self) -> *mut hopgraph_ext_file {
        Box::into_raw(Box::new(self)).cast()
    }

    /// # Safety
    ///
    /// `file` is NULL or came from [`HostFile::into_raw`] and isn't closed.
    unsafe fn from_raw<'a>(file: *mut hopgraph_ext_file) -> Option<&'a HostFile> {
        // SAFETY: per the contract above.
        unsafe { file.cast::<HostFile>().as_ref() }
    }

    /// The file's size, modification time, and ETag.
    pub fn info(&self) -> Result<FileInfo> {
        let (file, path) = match &self.source {
            Source::Input { file, path, .. } => (file.file(), path),
            Source::Temp { file, path } => (file, path),
            Source::Remote { info, .. } => return Ok(info.clone()),
        };
        let metadata = file.metadata().map_err(|e| Error::io("stat", path, &e))?;
        let mtime_us = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_micros()).ok());
        Ok(FileInfo {
            size: metadata.len(),
            mtime_us,
            etag: None,
        })
    }

    fn keep_etag(&self, etag: Option<String>) -> *const c_char {
        let mut slot = self.etag.lock().unwrap_or_else(|e| e.into_inner());
        *slot = etag.and_then(|e| CString::new(e).ok());
        slot.as_ref().map_or(ptr::null(), |e| e.as_ptr())
    }

    /// Reads up to `buffer.len()` bytes at `offset`; fewer only at the end of the file.
    pub fn read_at(&self, op: &Operation, offset: u64, buffer: &mut [u8]) -> Result<usize> {
        match &self.source {
            Source::Input { file, path, .. } => file
                .read_at(offset, buffer)
                .map_err(|e| Error::io("read", path, &e)),
            Source::Temp { file, path } => {
                let mut done = 0;
                while done < buffer.len() {
                    match positioned_read(file, &mut buffer[done..], offset + done as u64) {
                        Ok(0) => break,
                        Ok(n) => done += n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(e) => return Err(Error::io("read", path, &e)),
                    }
                }
                Ok(done)
            }
            Source::Remote {
                item,
                descriptor,
                handle,
                url,
                ..
            } => {
                let handle = handle.lock().unwrap_or_else(|e| e.into_inner());
                let read_range = descriptor.read_range.expect("validated at registration");
                let mut done = 0;
                while done < buffer.len() {
                    let mut n = 0u64;
                    let rest = &mut buffer[done..];
                    op.call(item, |ctx| {
                        // SAFETY: the handle is open and used by this thread only (mutex);
                        // `rest` is writable for its length.
                        unsafe {
                            read_range(
                                ctx,
                                *handle,
                                offset + done as u64,
                                rest.len() as u64,
                                rest.as_mut_ptr().cast(),
                                &mut n,
                            )
                        }
                    })?;
                    if n == 0 {
                        break;
                    }
                    if n > rest.len() as u64 {
                        return Err(item.error(
                            "extension_invalid",
                            &format!("read_range on {url} reported {n} bytes read into a {}-byte buffer.", rest.len()),
                            None,
                        ));
                    }
                    done += n as usize;
                }
                Ok(done)
            }
        }
    }

    fn write_at(&self, offset: u64, buffer: &[u8]) -> Result<()> {
        match &self.source {
            Source::Temp { file, path } => {
                positioned_write(file, buffer, offset).map_err(|e| Error::io("write", path, &e))
            }
            Source::Input { path, .. } => Err(read_only(&path.display().to_string())),
            Source::Remote { url, .. } => Err(read_only(url)),
        }
    }
}

impl Drop for HostFile {
    fn drop(&mut self) {
        if let Source::Remote {
            descriptor, handle, ..
        } = &mut self.source
        {
            let handle = *handle.get_mut().unwrap_or_else(|e| e.into_inner());
            if let Some(close) = descriptor.close {
                // SAFETY: the handle came from this filesystem's `open` and is closed once.
                unsafe { close(handle) };
            }
        }
    }
}

fn read_only(name: &str) -> Error {
    Error::new(
        ErrorCode::ExtensionInvalid,
        format!(
            "file_write: {name} is a reader's input, which is read-only. Only temp files are writable."
        ),
    )
}

#[cfg(unix)]
fn positioned_read(file: &File, buffer: &mut [u8], offset: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buffer, offset)
}

#[cfg(windows)]
fn positioned_read(file: &File, buffer: &mut [u8], offset: u64) -> std::io::Result<usize> {
    // Moves the file pointer as a side effect; reads never use the pointer, so concurrent
    // positioned reads of one handle stay correct.
    std::os::windows::fs::FileExt::seek_read(file, buffer, offset)
}

#[cfg(unix)]
fn positioned_write(file: &File, buffer: &[u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, buffer, offset)
}

#[cfg(windows)]
fn positioned_write(file: &File, mut buffer: &[u8], mut offset: u64) -> std::io::Result<()> {
    while !buffer.is_empty() {
        let n = std::os::windows::fs::FileExt::seek_write(file, buffer, offset)?;
        if n == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        buffer = &buffer[n..];
        offset += n as u64;
    }
    Ok(())
}
