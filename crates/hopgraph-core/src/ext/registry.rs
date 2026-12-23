//! The registry: validates and stores reader and filesystem descriptors, lists extensions, and
//! calls registered items through their descriptors.

use std::ffi::{CString, c_char, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use arrow_array::ffi::from_ffi_and_data_type;
use arrow_array::{ArrayRef, RecordBatch, RecordBatchOptions, StructArray, make_array};
use arrow_schema::{DataType, Schema, SchemaRef};

use super::abi::*;
use super::api::{Owned, Registrar};
use super::host::{self, HOST, HostFile, Operation, text};
use super::{Confidence, FileInfo, ScanRequest};
use crate::error::{Error, ErrorCode, Result, Warning, WarningCode};
use crate::progress::CancellationToken;

/// Where an extension came from, as `hopgraph.extensions` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Compiled into HopGraph.
    Builtin,
    /// Installed from the official repository.
    Official,
    /// Installed from a local `.hopext` file.
    Local,
}

impl Origin {
    /// `built-in`, `official`, or `local`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Origin::Builtin => "built-in",
            Origin::Official => "official",
            Origin::Local => "local",
        }
    }
}

/// A registered extension, or a group of built-ins.
#[derive(Debug)]
pub(crate) struct Extension {
    name: String,
    origin: Origin,
    /// The adapters and strings its built-in descriptors point at; freed when the last item
    /// (or file opened through one) is gone.
    owned: OnceLock<Keep>,
    /// Known once `init` has filled its info; immediately for built-ins.
    details: OnceLock<Details>,
    /// Set when one of its callbacks failed without setting an error.
    flagged: AtomicBool,
}

#[derive(Debug, Default)]
struct Details {
    version: String,
    description: String,
    license: Option<String>,
}

impl Extension {
    fn new(name: &str, origin: Origin) -> Extension {
        Extension {
            name: name.to_owned(),
            origin,
            owned: OnceLock::new(),
            details: OnceLock::new(),
            flagged: AtomicBool::new(false),
        }
    }
}

/// Owns what a built-in registration's descriptors point at.
struct Keep(#[allow(dead_code, reason = "owned only to be dropped last")] Owned);

impl std::fmt::Debug for Keep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} owned allocations", self.0.len())
    }
}

/// A registered item and its extension: what errors and warnings name.
#[derive(Clone, Debug)]
pub(crate) struct Item {
    extension: Arc<Extension>,
    name: Arc<str>,
}

impl Item {
    /// The error a callback set. Built-ins report engine errors as they are; extensions'
    /// errors name the extension and item, and their own codes become `extension_error`.
    pub(crate) fn error(&self, code: &str, message: &str, details_json: Option<&str>) -> Error {
        let known = ErrorCode::from_code(code);
        let mut error = if self.extension.origin == Origin::Builtin {
            match known {
                Some(code) => Error::new(code, message),
                None => Error::new(
                    ErrorCode::InternalError,
                    format!(
                        "{}: the built-in reported the unknown code {code}: {message}",
                        self.name
                    ),
                ),
            }
        } else {
            let text = format!("{}.{}: {code}: {message}", self.extension.name, self.name);
            let mut error = Error::new(known.unwrap_or(ErrorCode::ExtensionError), text)
                .with_detail("extension", self.extension.name.clone())
                .with_detail("item", self.name.to_string());
            if known.is_none() {
                error = error.with_detail("code", code);
            }
            error
        };
        if let Some(details) = details_json {
            match serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(details) {
                Ok(map) => {
                    for (key, value) in map {
                        let value = match value {
                            serde_json::Value::String(s) => s,
                            other => other.to_string(),
                        };
                        error = error.with_detail(key, value);
                    }
                }
                Err(_) => error = error.with_detail("details", details),
            }
        }
        error
    }

    /// A warning a callback raised, named like [`Item::error`].
    pub(crate) fn warning(&self, code: &str, message: &str) -> Warning {
        let known = WarningCode::from_code(code);
        match (self.extension.origin, known) {
            (Origin::Builtin, Some(code)) => Warning::new(code, message),
            (Origin::Builtin, None) => Warning::new(
                WarningCode::ExtensionWarning,
                format!("{}: {code}: {message}", self.name),
            ),
            (_, known) => Warning::new(
                known.unwrap_or(WarningCode::ExtensionWarning),
                format!("{}.{}: {code}: {message}", self.extension.name, self.name),
            ),
        }
    }

    /// The error a stream's `get_last_error` described: `<code>: <message>`, or a message
    /// alone.
    fn stream_error(&self, text: &str) -> Error {
        match text.split_once(": ") {
            Some((code, message)) if valid_name(code, 64) => self.error(code, message, None),
            _ => self.error("extension_error", text, None),
        }
    }

    /// A callback returned `HOPGRAPH_ERROR` without an error: flags the extension.
    pub(crate) fn silent_failure(&self) -> Error {
        self.extension.flagged.store(true, Ordering::Relaxed);
        Error::new(
            ErrorCode::ExtensionError,
            format!(
                "{}.{} failed without saying why. Report this to the extension's authors.",
                self.extension.name, self.name
            ),
        )
        .with_detail("extension", self.extension.name.clone())
        .with_detail("item", self.name.to_string())
    }
}

// -------------------------------------------------------------------------------------------
// Registration: what a `hopgraph_ext_registrar` points at.

/// Items registered by one `init` or built-in group, visible only once all succeed.
struct Pending<'r> {
    registry: &'r Registry,
    extension: Arc<Extension>,
    readers: Vec<RegisteredReader>,
    filesystems: Vec<RegisteredFilesystem>,
    error: Option<Error>,
}

impl Pending<'_> {
    fn fail(&mut self, error: Error) -> hopgraph_status {
        self.error.get_or_insert(error);
        HOPGRAPH_ERROR
    }

    fn item(&self, name: &str) -> Item {
        Item {
            extension: Arc::clone(&self.extension),
            name: name.into(),
        }
    }

    fn invalid(&self, what: &str) -> Error {
        Error::new(
            ErrorCode::ExtensionInvalid,
            format!("{}: {what}", self.extension.name),
        )
        .with_detail("extension", self.extension.name.clone())
    }

    fn conflict(&self, kind: &str, name: &str, owner: &Extension) -> Error {
        let by = if owner.origin == Origin::Builtin {
            "HopGraph's built-in".to_owned()
        } else {
            format!("the extension {}", owner.name)
        };
        Error::new(
            ErrorCode::ExtensionConflict,
            format!(
                "{}: the {kind} {name} is already registered by {by}.",
                self.extension.name
            ),
        )
        .with_detail("extension", self.extension.name.clone())
    }
}

/// # Safety
///
/// `reg` is NULL or the registrar of a running registration.
unsafe fn pending<'a>(reg: *mut hopgraph_ext_registrar) -> Option<&'a mut Pending<'a>> {
    // SAFETY: registrations pass a `Pending` as the registrar.
    unsafe { reg.cast::<Pending<'a>>().as_mut() }
}

/// Copies a descriptor the extension filled in: at most as many bytes as it says it has, the
/// rest absent. Fails if it is older than the fields this ABI major requires.
///
/// # Safety
///
/// `source` points at a descriptor whose first field is its `uint32_t struct_size`.
unsafe fn copy_descriptor<T: Copy>(source: *const T) -> Option<T> {
    // SAFETY: every descriptor starts with its size.
    let size = unsafe { source.cast::<u32>().read() } as usize;
    if size < size_of::<T>() {
        return None;
    }
    // SAFETY: the extension's struct has at least `size_of::<T>()` bytes.
    Some(unsafe { source.read_unaligned() })
}

fn valid_name(name: &str, max: usize) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= max
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn valid_scheme(scheme: &str) -> bool {
    let bytes = scheme.as_bytes();
    !bytes.is_empty()
        && bytes[0].is_ascii_lowercase()
        && bytes.iter().all(|&b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.')
        })
}

pub(crate) unsafe extern "C" fn register_reader(
    reg: *mut hopgraph_ext_registrar,
    descriptor: *const hopgraph_reader,
) -> hopgraph_status {
    // SAFETY: `reg` is the running registration's registrar.
    let Some(pending) = (unsafe { pending(reg) }) else {
        return HOPGRAPH_ERROR;
    };
    if descriptor.is_null() {
        return pending.fail(pending.invalid("register_reader got a NULL descriptor."));
    }
    // SAFETY: a non-NULL descriptor starts with its size.
    let Some(d) = (unsafe { copy_descriptor(descriptor) }) else {
        return pending
            .fail(pending.invalid("a reader descriptor is smaller than ABI version 1's."));
    };
    // SAFETY: descriptor strings are NUL-terminated or NULL.
    let Some(format) = (unsafe { text(d.format) }).map(|f| f.into_owned()) else {
        return pending.fail(pending.invalid("a reader has no format name."));
    };
    if !valid_name(&format, 32) {
        return pending.fail(pending.invalid(&format!(
            "the reader format {format:?} isn't a valid name: lowercase letters, digits, and _, starting with a letter, at most 32 characters."
        )));
    }
    if d.flags & !HOPGRAPH_READER_KNOWN_FLAGS != 0 {
        return pending.fail(pending.invalid(&format!(
            "the reader {format} sets flags {:#x} this HopGraph doesn't know. Upgrade HopGraph.",
            d.flags & !HOPGRAPH_READER_KNOWN_FLAGS
        )));
    }
    let required = [
        ("sniff", d.sniff.is_some()),
        ("open", d.open.is_some()),
        ("schema", d.schema.is_some()),
        ("splits", d.splits.is_some()),
        ("scan", d.scan.is_some()),
        ("close", d.close.is_some()),
        (
            "row_count",
            d.row_count.is_some() || d.flags & HOPGRAPH_READER_RANDOM_ACCESS == 0,
        ),
        (
            "take",
            d.take.is_some() || d.flags & HOPGRAPH_READER_RANDOM_ACCESS == 0,
        ),
    ];
    if let Some((name, _)) = required.iter().find(|(_, present)| !present) {
        return pending
            .fail(pending.invalid(&format!("the reader {format} has no {name} callback.")));
    }
    let mut file_extensions = Vec::new();
    if !d.file_extensions.is_null() {
        for i in 0.. {
            // SAFETY: a NULL-terminated array of strings.
            let entry = unsafe { d.file_extensions.add(i).read() };
            // SAFETY: as above.
            let Some(extension) = (unsafe { text(entry) }) else {
                break;
            };
            if extension.is_empty() || extension.starts_with('.') {
                return pending.fail(pending.invalid(&format!(
                    "the reader {format} lists the file extension {extension:?}; give extensions without the dot."
                )));
            }
            file_extensions.push(extension.to_ascii_lowercase());
        }
    }
    let taken = pending
        .registry
        .readers
        .iter()
        .chain(&pending.readers)
        .find(|r| r.format == format)
        .map(|r| Arc::clone(&r.item.extension));
    if let Some(owner) = taken {
        return pending.fail(pending.conflict("reader", &format, &owner));
    }
    let item = pending.item(&format);
    pending.readers.push(RegisteredReader {
        // SAFETY: as above.
        description: unsafe { text(d.description) }
            .map(|t| t.into_owned())
            .unwrap_or_default(),
        format,
        file_extensions,
        descriptor: d,
        item,
    });
    HOPGRAPH_OK
}

pub(crate) unsafe extern "C" fn register_filesystem(
    reg: *mut hopgraph_ext_registrar,
    descriptor: *const hopgraph_filesystem,
) -> hopgraph_status {
    // SAFETY: `reg` is the running registration's registrar.
    let Some(pending) = (unsafe { pending(reg) }) else {
        return HOPGRAPH_ERROR;
    };
    if descriptor.is_null() {
        return pending.fail(pending.invalid("register_filesystem got a NULL descriptor."));
    }
    // SAFETY: a non-NULL descriptor starts with its size.
    let Some(d) = (unsafe { copy_descriptor(descriptor) }) else {
        return pending
            .fail(pending.invalid("a filesystem descriptor is smaller than ABI version 1's."));
    };
    // SAFETY: descriptor strings are NUL-terminated or NULL.
    let Some(scheme) = (unsafe { text(d.scheme) }).map(|s| s.into_owned()) else {
        return pending.fail(pending.invalid("a filesystem has no URL scheme."));
    };
    if !valid_scheme(&scheme) {
        return pending.fail(pending.invalid(&format!(
            "the URL scheme {scheme:?} isn't valid: lowercase, starting with a letter, without \"://\"."
        )));
    }
    let required = [
        ("open", d.open.is_some()),
        ("stat", d.stat.is_some()),
        ("read_range", d.read_range.is_some()),
        ("close", d.close.is_some()),
    ];
    if let Some((name, _)) = required.iter().find(|(_, present)| !present) {
        return pending
            .fail(pending.invalid(&format!("the filesystem {scheme} has no {name} callback.")));
    }
    let taken = pending
        .registry
        .filesystems
        .iter()
        .chain(&pending.filesystems)
        .find(|f| f.scheme == scheme)
        .map(|f| Arc::clone(&f.item.extension));
    if let Some(owner) = taken {
        return pending.fail(pending.conflict("URL scheme", &scheme, &owner));
    }
    let item = pending.item(&scheme);
    pending.filesystems.push(RegisteredFilesystem {
        // SAFETY: as above.
        description: unsafe { text(d.description) }
            .map(|t| t.into_owned())
            .unwrap_or_default(),
        scheme,
        descriptor: d,
        item,
    });
    HOPGRAPH_OK
}

/// Registration points this version doesn't support yet.
fn unsupported(reg: *mut hopgraph_ext_registrar, kind: &str) -> hopgraph_status {
    // SAFETY: `reg` is the running registration's registrar.
    let Some(pending) = (unsafe { pending(reg) }) else {
        return HOPGRAPH_ERROR;
    };
    pending.fail(pending.invalid(&format!(
        "this HopGraph version can't register {kind} yet. Use a HopGraph version that supports them."
    )))
}

pub(crate) unsafe extern "C" fn register_scalar_function(
    reg: *mut hopgraph_ext_registrar,
    _: *const hopgraph_scalar_function,
) -> hopgraph_status {
    unsupported(reg, "scalar functions")
}

pub(crate) unsafe extern "C" fn register_aggregate_function(
    reg: *mut hopgraph_ext_registrar,
    _: *const hopgraph_aggregate_function,
) -> hopgraph_status {
    unsupported(reg, "aggregate functions")
}

pub(crate) unsafe extern "C" fn register_procedure(
    reg: *mut hopgraph_ext_registrar,
    _: *const hopgraph_procedure,
) -> hopgraph_status {
    unsupported(reg, "procedures")
}

pub(crate) unsafe extern "C" fn register_index_type(
    reg: *mut hopgraph_ext_registrar,
    _: *const hopgraph_index_type,
) -> hopgraph_status {
    unsupported(reg, "index types")
}

// -------------------------------------------------------------------------------------------
// The registry.

/// Every registered reader and filesystem, and the extensions they came from. Built once at
/// startup with a [`RegistryBuilder`]; read-only afterwards.
#[derive(Debug, Default)]
pub struct Registry {
    extensions: Vec<Arc<Extension>>,
    readers: Vec<RegisteredReader>,
    filesystems: Vec<RegisteredFilesystem>,
}

/// Registers built-ins and extensions, each all-or-nothing.
#[derive(Debug, Default)]
pub struct RegistryBuilder {
    registry: Registry,
}

/// The names no extension may take (specs/extension-abi.md, Loading).
const RESERVED: &[&str] = &["hopgraph", "db"];

impl RegistryBuilder {
    /// An empty registry.
    pub fn new() -> RegistryBuilder {
        RegistryBuilder::default()
    }

    /// Registers a group of built-ins under `name`, as `hopgraph.extensions` lists them. Their
    /// items are unprefixed and can't be shadowed. Nothing registers if `register` fails.
    pub fn builtin(
        &mut self,
        name: &str,
        description: &str,
        register: impl FnOnce(&mut Registrar<'_>) -> Result<()>,
    ) -> Result<()> {
        self.check_name(name)?;
        let extension = Extension::new(name, Origin::Builtin);
        extension.details.get_or_init(|| Details {
            version: crate::VERSION.to_owned(),
            description: description.to_owned(),
            license: Some("Apache-2.0".to_owned()),
        });
        let mut pending = self.pending(extension);
        let mut owned = Owned::new();
        let result = {
            // SAFETY: `pending` outlives the registrar, which is used only in this call, and
            // `owned` moves into the extension, which outlives every item.
            let mut registrar =
                unsafe { Registrar::new(&HOST, ptr::from_mut(&mut pending).cast(), &mut owned) };
            register(&mut registrar)
        };
        match (pending.error.take(), result) {
            (Some(error), _) | (None, Err(error)) => Err(error),
            (None, Ok(())) => {
                let (readers, filesystems, extension) =
                    (pending.readers, pending.filesystems, pending.extension);
                extension
                    .owned
                    .set(Keep(owned))
                    .expect("a new extension owns nothing yet");
                self.commit(extension, readers, filesystems);
                Ok(())
            }
        }
    }

    /// Runs an extension's `hopgraph_extension_init_v1`, with every check of
    /// specs/extension-abi.md, Loading: versions, the name, and each registration. Nothing
    /// registers unless all succeed. `name` is the name the user asked to load.
    ///
    /// # Safety
    ///
    /// `init` follows the extension ABI.
    pub unsafe fn extension(
        &mut self,
        name: &str,
        origin: Origin,
        init: hopgraph_extension_init_v1_fn,
    ) -> Result<()> {
        let invalid = |message: String| {
            Error::new(ErrorCode::ExtensionInvalid, message)
                .with_detail("extension", name.to_owned())
        };
        if origin == Origin::Builtin {
            return Err(invalid(format!(
                "{name}: extensions can't register as built-ins."
            )));
        }
        let mut pending = self.pending(Extension::new(name, origin));
        // SAFETY: an all-NULL info is the ABI's "absent" for every field.
        let mut info: hopgraph_ext_info = unsafe { std::mem::zeroed() };
        let item = pending.item("init");
        let registrar = ptr::from_mut(&mut pending).cast::<hopgraph_ext_registrar>();
        // SAFETY: the host table, a live registrar, and a writable info, per the ABI.
        let (status, init_error) =
            host::with_init_scope(item, || unsafe { init(&HOST, registrar, &mut info) });

        // SAFETY: the extension filled `info` with NUL-terminated static strings or NULL.
        let field = |p: *const c_char| unsafe { text(p) }.map(|t| t.into_owned());
        if info.abi_version != HOPGRAPH_EXT_ABI_VERSION {
            return Err(Error::new(
                ErrorCode::ExtensionIncompatible,
                format!(
                    "{name} was built for extension ABI version {}, and this HopGraph supports version {HOPGRAPH_EXT_ABI_VERSION}. Install the build of {name} for HopGraph {}.",
                    info.abi_version,
                    crate::VERSION
                ),
            )
            .with_detail("extension", name.to_owned()));
        }
        let min = field(info.min_hopgraph_version).unwrap_or_default();
        match (parse_version(&min), parse_version(crate::VERSION)) {
            (Some(min_version), Some(ours)) if min_version > ours => {
                return Err(Error::new(
                    ErrorCode::ExtensionIncompatible,
                    format!("{name} needs HopGraph {min} or newer, and this is HopGraph {}. Upgrade HopGraph.", crate::VERSION),
                )
                .with_detail("extension", name.to_owned()));
            }
            (Some(_), Some(_)) => {}
            _ => {
                return Err(invalid(format!(
                    "{name}: min_hopgraph_version {min:?} isn't a version."
                )));
            }
        }
        let declared = field(info.name).unwrap_or_default();
        if declared != name {
            return Err(invalid(format!(
                "the extension loaded as {name} calls itself {declared:?}."
            )));
        }
        self.check_name(name)?;
        if status != HOPGRAPH_OK || init_error.is_some() || pending.error.is_some() {
            return Err(init_error.or(pending.error.take()).unwrap_or_else(|| {
                Item {
                    extension: Arc::clone(&pending.extension),
                    name: "init".into(),
                }
                .silent_failure()
            }));
        }
        let (readers, filesystems, extension) =
            (pending.readers, pending.filesystems, pending.extension);
        extension.details.get_or_init(|| Details {
            version: field(info.version).unwrap_or_default(),
            description: field(info.description).unwrap_or_default(),
            license: field(info.license),
        });
        self.commit(extension, readers, filesystems);
        Ok(())
    }

    /// The registry.
    pub fn build(self) -> Registry {
        self.registry
    }

    fn check_name(&self, name: &str) -> Result<()> {
        if !valid_name(name, 32) {
            return Err(Error::new(
                ErrorCode::ExtensionInvalid,
                format!(
                    "{name:?} isn't a valid extension name: lowercase letters, digits, and _, starting with a letter, at most 32 characters."
                ),
            ));
        }
        if RESERVED.contains(&name) || self.registry.extensions.iter().any(|e| e.name == name) {
            return Err(Error::new(
                ErrorCode::ExtensionConflict,
                format!("The extension name {name} is already taken. Each extension loads once per process."),
            )
            .with_detail("extension", name.to_owned()));
        }
        Ok(())
    }

    fn pending(&self, extension: Extension) -> Pending<'_> {
        Pending {
            registry: &self.registry,
            extension: Arc::new(extension),
            readers: Vec::new(),
            filesystems: Vec::new(),
            error: None,
        }
    }

    fn commit(
        &mut self,
        extension: Arc<Extension>,
        readers: Vec<RegisteredReader>,
        filesystems: Vec<RegisteredFilesystem>,
    ) {
        self.registry.extensions.push(extension);
        self.registry.readers.extend(readers);
        self.registry.filesystems.extend(filesystems);
    }
}

/// `MAJOR.MINOR.PATCH`, ignoring a pre-release or build suffix.
fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let core = text.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

/// One reader's answer to [`Registry::sniff`].
#[derive(Clone, Copy, Debug)]
pub struct SniffAnswer<'r> {
    /// The reader.
    pub reader: &'r RegisteredReader,
    /// How sure it is.
    pub confidence: Confidence,
}

/// One row of `hopgraph.extensions`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionListing {
    /// The extension, or the built-in group.
    pub name: String,
    /// Its version; HopGraph's for built-ins.
    pub version: String,
    /// One line.
    pub description: String,
    /// An SPDX expression, when declared.
    pub license: Option<String>,
    /// Where it came from.
    pub origin: Origin,
    /// Whether a callback failed without saying why (specs/extension-abi.md, Errors).
    pub flagged: bool,
    /// What it registered, in registration order.
    pub items: Vec<ItemListing>,
}

/// One registered item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemListing {
    /// What kind of item.
    pub kind: ItemKind,
    /// The reader format or URL scheme.
    pub name: String,
    /// One line.
    pub description: String,
}

/// The kinds of registered items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    /// A container format.
    Reader,
    /// A URL scheme.
    Filesystem,
}

impl ItemKind {
    /// `reader` or `filesystem`.
    pub const fn as_str(self) -> &'static str {
        match self {
            ItemKind::Reader => "reader",
            ItemKind::Filesystem => "filesystem",
        }
    }
}

impl Registry {
    /// The reader of an ingest spec's `format` value.
    pub fn reader(&self, format: &str) -> Option<&RegisteredReader> {
        self.readers.iter().find(|r| r.format == format)
    }

    /// The readers listing `extension` (without the dot, any case) among their file extensions,
    /// in registration order.
    pub fn readers_for_extension<'a>(
        &'a self,
        extension: &'a str,
    ) -> impl Iterator<Item = &'a RegisteredReader> + 'a {
        self.readers.iter().filter(move |r| {
            r.file_extensions
                .iter()
                .any(|e| e.eq_ignore_ascii_case(extension))
        })
    }

    /// The filesystem of a URL scheme (any case).
    pub fn filesystem(&self, scheme: &str) -> Option<&RegisteredFilesystem> {
        self.filesystems
            .iter()
            .find(|f| f.scheme.eq_ignore_ascii_case(scheme))
    }

    /// Asks every reader whether `head`, the start of `path`, is in its format: first the
    /// readers of the path's file extension, then the rest. Returns the readers that didn't
    /// answer `None`, in that order; the sniffer decides between them.
    pub fn sniff<'r>(
        &'r self,
        op: &Operation,
        path: &str,
        head: &[u8],
    ) -> Result<Vec<SniffAnswer<'r>>> {
        let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let extension = file_name.rsplit_once('.').map(|(_, e)| e);
        let matches = |r: &RegisteredReader| {
            extension.is_some_and(|e| r.file_extensions.iter().any(|x| x.eq_ignore_ascii_case(e)))
        };
        let ordered = self
            .readers
            .iter()
            .filter(|r| matches(r))
            .chain(self.readers.iter().filter(|r| !matches(r)));
        let mut answers = Vec::new();
        for reader in ordered {
            let confidence = reader.sniff(op, path, head)?;
            if confidence != Confidence::None {
                answers.push(SniffAnswer { reader, confidence });
            }
        }
        Ok(answers)
    }

    /// The rows of `hopgraph.extensions`: built-in groups and extensions, in registration
    /// order.
    pub fn extensions(&self) -> Vec<ExtensionListing> {
        self.extensions
            .iter()
            .map(|e| {
                let details = e.details.get().expect("committed extensions have details");
                let readers = self
                    .readers
                    .iter()
                    .filter(|r| Arc::ptr_eq(&r.item.extension, e))
                    .map(|r| ItemListing {
                        kind: ItemKind::Reader,
                        name: r.format.clone(),
                        description: r.description.clone(),
                    });
                let filesystems = self
                    .filesystems
                    .iter()
                    .filter(|f| Arc::ptr_eq(&f.item.extension, e))
                    .map(|f| ItemListing {
                        kind: ItemKind::Filesystem,
                        name: f.scheme.clone(),
                        description: f.description.clone(),
                    });
                ExtensionListing {
                    name: e.name.clone(),
                    version: details.version.clone(),
                    description: details.description.clone(),
                    license: details.license.clone(),
                    origin: e.origin,
                    flagged: e.flagged.load(Ordering::Relaxed),
                    items: readers.chain(filesystems).collect(),
                }
            })
            .collect()
    }
}

// -------------------------------------------------------------------------------------------
// Calling registered readers.

/// A registered reader, called through its descriptor.
#[derive(Debug)]
pub struct RegisteredReader {
    format: String,
    description: String,
    file_extensions: Vec<String>,
    descriptor: hopgraph_reader,
    item: Item,
}

// SAFETY: the ABI requires reader descriptors and their `user_data` to be callable from any
// thread and to outlive the process.
unsafe impl Send for RegisteredReader {}
// SAFETY: as above.
unsafe impl Sync for RegisteredReader {}

impl std::fmt::Debug for hopgraph_reader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("hopgraph_reader")
            .field("flags", &self.flags)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for hopgraph_filesystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("hopgraph_filesystem")
            .finish_non_exhaustive()
    }
}

impl RegisteredReader {
    /// The `format` value.
    pub fn format(&self) -> &str {
        &self.format
    }

    /// One line.
    pub fn description(&self) -> &str {
        &self.description
    }

    /// File extensions, lowercase, without the dot.
    pub fn file_extensions(&self) -> &[String] {
        &self.file_extensions
    }

    /// Whether its files are attachable (`row_count` and `take`).
    pub fn random_access(&self) -> bool {
        self.descriptor.flags & HOPGRAPH_READER_RANDOM_ACCESS != 0
    }

    /// Whether it reports native types, so the sniffer infers none.
    pub fn headerless(&self) -> bool {
        self.descriptor.flags & HOPGRAPH_READER_HEADERLESS != 0
    }

    /// The extension or built-in group that registered it.
    pub fn extension(&self) -> &str {
        &self.item.extension.name
    }

    /// How sure the reader is that `head`, the start of `path`, is in its format.
    pub fn sniff(&self, op: &Operation, path: &str, head: &[u8]) -> Result<Confidence> {
        let path_c = c_string(path, "path")?;
        let mut answer = HOPGRAPH_CONFIDENCE_NONE;
        let sniff = self.descriptor.sniff.expect("validated at registration");
        op.call(&self.item, |ctx| {
            // SAFETY: valid strings and buffers for the call, per the ABI.
            unsafe {
                sniff(
                    ctx,
                    self.descriptor.user_data,
                    path_c.as_ptr(),
                    head.as_ptr(),
                    head.len(),
                    &mut answer,
                )
            }
        })?;
        Confidence::from_abi(answer).ok_or_else(|| {
            self.item.error(
                "extension_invalid",
                &format!("sniff answered {answer}, which isn't a confidence."),
                None,
            )
        })
    }

    /// Opens `file` with the input's options object (`"{}"` when none). The reader owns the
    /// file from here on.
    pub fn open(
        &self,
        op: &Operation,
        file: HostFile,
        options_json: &str,
    ) -> Result<OpenReader<'_>> {
        let options = c_string(options_json, "options")?;
        let open = self.descriptor.open.expect("validated at registration");
        let raw_file = file.into_raw();
        let mut state = ptr::null_mut();
        op.call(&self.item, |ctx| {
            // SAFETY: the reader takes ownership of `raw_file`, per the ABI.
            unsafe {
                open(
                    ctx,
                    self.descriptor.user_data,
                    raw_file,
                    options.as_ptr(),
                    &mut state,
                )
            }
        })?;
        Ok(OpenReader {
            reader: self,
            state,
            schema: None,
        })
    }
}

fn c_string(text: &str, what: &str) -> Result<CString> {
    CString::new(text).map_err(|_| {
        Error::new(
            ErrorCode::InternalError,
            format!("The {what} contains a NUL byte."),
        )
    })
}

/// An open reader state. Used by one thread at a time; closed when dropped.
#[derive(Debug)]
pub struct OpenReader<'r> {
    reader: &'r RegisteredReader,
    state: *mut c_void,
    schema: Option<SchemaRef>,
}

// SAFETY: the ABI allows a reader state to move between threads; `&mut self` keeps it to one
// thread at a time.
unsafe impl Send for OpenReader<'_> {}

impl OpenReader<'_> {
    /// The Arrow schema of the rows.
    pub fn schema(&mut self, op: &Operation) -> Result<SchemaRef> {
        if let Some(schema) = &self.schema {
            return Ok(Arc::clone(schema));
        }
        let call = self
            .reader
            .descriptor
            .schema
            .expect("validated at registration");
        let mut out = ArrowSchema::empty();
        op.call(&self.reader.item, |ctx| {
            // SAFETY: a live state and an empty schema to fill.
            unsafe { call(ctx, self.state, &mut out) }
        })?;
        let schema = Arc::new(Schema::try_from(&out).map_err(|e| self.arrow_error("schema", &e))?);
        self.schema = Some(Arc::clone(&schema));
        Ok(schema)
    }

    /// How many splits the file can be scanned in parallel as; at least 1.
    pub fn splits(&mut self, op: &Operation) -> Result<u64> {
        let call = self
            .reader
            .descriptor
            .splits
            .expect("validated at registration");
        let mut n = 0;
        op.call(&self.reader.item, |ctx| {
            // SAFETY: a live state and a writable count.
            unsafe { call(ctx, self.state, &mut n) }
        })?;
        if n == 0 {
            return Err(self.reader.item.error(
                "extension_invalid",
                "splits returned 0; every file has at least one split.",
                None,
            ));
        }
        Ok(n)
    }

    /// Scans one split. Predicates and the limit are hints: the caller re-applies them.
    pub fn scan(&mut self, op: &Operation, request: &ScanRequest) -> Result<ScanStream<'_>> {
        let call = self
            .reader
            .descriptor
            .scan
            .expect("validated at registration");
        let columns: Option<Vec<i32>> = request.columns.as_ref().map(|c| {
            c.iter()
                .map(|&i| i32::try_from(i).expect("column indexes fit in i32"))
                .collect()
        });
        let mut values = Vec::with_capacity(request.predicates.len());
        for p in &request.predicates {
            values.push(match &p.values {
                Some(v) => Some((
                    ArrowSchema::try_from(v.data_type())
                        .map_err(|e| self.arrow_error("predicate", &e))?,
                    ArrowArray::new(&v.to_data()),
                )),
                None => None,
            });
        }
        let predicates: Vec<hopgraph_ext_predicate> = request
            .predicates
            .iter()
            .zip(&values)
            .map(|(p, v)| hopgraph_ext_predicate {
                struct_size: size_of::<hopgraph_ext_predicate>() as u32,
                column: i32::try_from(p.column).expect("column indexes fit in i32"),
                op: p.op.to_abi(),
                value_type: v.as_ref().map_or(ptr::null(), |(t, _)| t),
                values: v.as_ref().map_or(ptr::null(), |(_, a)| a),
            })
            .collect();
        let c_request = hopgraph_ext_scan_request {
            struct_size: size_of::<hopgraph_ext_scan_request>() as u32,
            columns: columns.as_ref().map_or(ptr::null(), |c| c.as_ptr()),
            n_columns: columns.as_ref().map_or(0, Vec::len),
            predicates: if predicates.is_empty() {
                ptr::null()
            } else {
                predicates.as_ptr()
            },
            n_predicates: predicates.len(),
            limit: request
                .limit
                .map_or(-1, |l| i64::try_from(l).unwrap_or(i64::MAX)),
            split: request.split,
        };
        let mut out = ArrowArrayStream::empty();
        op.call(&self.reader.item, |ctx| {
            // SAFETY: a live state, a request whose arrays live until the call returns, and an
            // empty stream to fill.
            unsafe { call(ctx, self.state, &c_request, &mut out) }
        })?;
        let get_schema = out.get_schema().ok_or_else(|| {
            self.reader.item.error(
                "extension_invalid",
                "scan returned a stream without get_schema.",
                None,
            )
        })?;
        let mut schema = ArrowSchema::empty();
        // SAFETY: a live stream and an empty schema to fill.
        if unsafe { get_schema(&mut out, &mut schema) } != 0 {
            // SAFETY: get_schema failed, so get_last_error may be called.
            let text = unsafe { last_error(&mut out) };
            return Err(self.reader.item.stream_error(&text));
        }
        let schema = Arc::new(Schema::try_from(&schema).map_err(|e| self.arrow_error("scan", &e))?);
        Ok(ScanStream {
            stream: out,
            schema,
            item: &self.reader.item,
            cancellation: op.cancellation().clone(),
            done: false,
        })
    }

    /// The number of rows (attachable readers only).
    pub fn row_count(&mut self, op: &Operation) -> Result<u64> {
        let call = self
            .random_access("row_count")?
            .row_count
            .expect("validated at registration");
        let mut rows = 0;
        op.call(&self.reader.item, |ctx| {
            // SAFETY: a live state and a writable count.
            unsafe { call(ctx, self.state, &mut rows) }
        })?;
        Ok(rows)
    }

    /// The values of `column` at `rows` (attachable readers only).
    pub fn take(&mut self, op: &Operation, column: usize, rows: &[u64]) -> Result<ArrayRef> {
        let call = self
            .random_access("take")?
            .take
            .expect("validated at registration");
        let schema = self.schema(op)?;
        let Some(field) = schema.fields().get(column) else {
            return Err(Error::new(
                ErrorCode::InternalError,
                format!(
                    "take: column {column} is outside the {} reader's {} columns.",
                    self.reader.format,
                    schema.fields().len()
                ),
            ));
        };
        let mut out = ArrowArray::empty();
        op.call(&self.reader.item, |ctx| {
            // SAFETY: a live state, `rows` readable for its length, an empty array to fill.
            unsafe {
                call(
                    ctx,
                    self.state,
                    column as i32,
                    rows.as_ptr(),
                    rows.len(),
                    &mut out,
                )
            }
        })?;
        // SAFETY: the reader filled `out` with an array of the column's type, per the ABI.
        let data = unsafe { from_ffi_and_data_type(out, field.data_type().clone()) }
            .map_err(|e| self.arrow_error("take", &e))?;
        if data.len() != rows.len() {
            return Err(self.reader.item.error(
                "extension_invalid",
                &format!(
                    "take returned {} rows for {} requested.",
                    data.len(),
                    rows.len()
                ),
                None,
            ));
        }
        Ok(make_array(data))
    }

    fn random_access(&self, what: &str) -> Result<&hopgraph_reader> {
        if self.reader.random_access() {
            Ok(&self.reader.descriptor)
        } else {
            Err(Error::new(
                ErrorCode::InternalError,
                format!(
                    "{what}: the {} reader isn't attachable.",
                    self.reader.format
                ),
            ))
        }
    }

    fn arrow_error(&self, what: &str, error: &arrow_schema::ArrowError) -> Error {
        self.reader.item.error(
            "extension_invalid",
            &format!("{what} returned invalid Arrow data: {error}"),
            None,
        )
    }
}

impl Drop for OpenReader<'_> {
    fn drop(&mut self) {
        let close = self
            .reader
            .descriptor
            .close
            .expect("validated at registration");
        // SAFETY: the state came from this reader's `open` and is closed once.
        unsafe { close(self.state) };
    }
}

/// The text a stream's `get_last_error` returns.
///
/// # Safety
///
/// The stream's last call failed.
unsafe fn last_error(stream: &mut ArrowArrayStream) -> String {
    let Some(get_last_error) = stream.get_last_error() else {
        return "the stream failed without get_last_error".to_owned();
    };
    // SAFETY: a live stream whose last call failed; the text is copied before the next call.
    unsafe { text(get_last_error(stream)) }.map_or_else(
        || "the stream failed without saying why".to_owned(),
        |t| t.into_owned(),
    )
}

/// The batches of one split. Checks cancellation between batches, and reports the reader's
/// errors with their codes.
#[derive(Debug)]
pub struct ScanStream<'r> {
    stream: ArrowArrayStream,
    schema: SchemaRef,
    item: &'r Item,
    cancellation: CancellationToken,
    done: bool,
}

impl ScanStream<'_> {
    /// The schema of every batch.
    pub fn schema(&self) -> SchemaRef {
        Arc::clone(&self.schema)
    }

    fn batch(&mut self) -> Result<Option<RecordBatch>> {
        self.cancellation.check("The scan")?;
        let Some(get_next) = self.stream.get_next() else {
            return Err(self.item.error(
                "extension_invalid",
                "scan returned a stream without get_next.",
                None,
            ));
        };
        let mut array = ArrowArray::empty();
        // SAFETY: a live stream and an empty array to fill.
        if unsafe { get_next(&mut self.stream, &mut array) } != 0 {
            // SAFETY: get_next failed, so get_last_error may be called.
            let text = unsafe { last_error(&mut self.stream) };
            return Err(self.item.stream_error(&text));
        }
        if array.is_released() {
            return Ok(None);
        }
        let item = self.item;
        let invalid = |e: arrow_schema::ArrowError| {
            item.error(
                "extension_invalid",
                &format!("scan returned invalid Arrow data: {e}"),
                None,
            )
        };
        // SAFETY: the reader filled `array` with a struct array of the stream's schema.
        let data = unsafe {
            from_ffi_and_data_type(array, DataType::Struct(self.schema.fields().clone()))
        }
        .map_err(invalid)?;
        let rows = data.len();
        let columns = StructArray::from(data).into_parts().1;
        let options = RecordBatchOptions::new().with_row_count(Some(rows));
        RecordBatch::try_new_with_options(Arc::clone(&self.schema), columns, &options)
            .map(Some)
            .map_err(invalid)
    }
}

impl Iterator for ScanStream<'_> {
    type Item = Result<RecordBatch>;

    fn next(&mut self) -> Option<Result<RecordBatch>> {
        if self.done {
            return None;
        }
        let batch = self.batch().transpose();
        self.done = !matches!(batch, Some(Ok(_)));
        batch
    }
}

// SAFETY: a stream is consumed by one thread at a time (specs/extension-abi.md, Threading).
unsafe impl Send for ScanStream<'_> {}

// -------------------------------------------------------------------------------------------
// Calling registered filesystems.

/// A registered URL scheme, called through its descriptor.
#[derive(Debug)]
pub struct RegisteredFilesystem {
    scheme: String,
    description: String,
    descriptor: hopgraph_filesystem,
    item: Item,
}

// SAFETY: the ABI requires filesystem descriptors and their `user_data` to be callable from
// any thread and to outlive the process.
unsafe impl Send for RegisteredFilesystem {}
// SAFETY: as above.
unsafe impl Sync for RegisteredFilesystem {}

impl RegisteredFilesystem {
    /// The URL scheme, without `://`.
    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    /// One line.
    pub fn description(&self) -> &str {
        &self.description
    }

    /// The extension or built-in group that registered it.
    pub fn extension(&self) -> &str {
        &self.item.extension.name
    }

    /// The size, modification time, and ETag of `url`.
    pub fn stat(&self, op: &Operation, url: &str) -> Result<FileInfo> {
        let url_c = c_string(url, "URL")?;
        let stat = self.descriptor.stat.expect("validated at registration");
        // SAFETY: an all-zero info is valid; the filesystem fills it.
        let mut info: hopgraph_ext_file_info = unsafe { std::mem::zeroed() };
        let mut etag = None;
        op.call(&self.item, |ctx| {
            // SAFETY: a valid URL and info to fill.
            let status = unsafe { stat(ctx, self.descriptor.user_data, url_c.as_ptr(), &mut info) };
            // SAFETY: the ETag is NUL-terminated or NULL, valid until the next call; copy it now.
            etag = unsafe { text(info.etag) }.map(|t| t.into_owned());
            status
        })?;
        Ok(FileInfo {
            size: info.size,
            mtime_us: (info.mtime_us != i64::MIN).then_some(info.mtime_us),
            etag,
        })
    }

    /// The objects under `prefix`, sorted by URL; `None` if the scheme can't list.
    pub fn list(&self, op: &Operation, prefix: &str) -> Result<Option<Vec<(String, FileInfo)>>> {
        let Some(list) = self.descriptor.list else {
            return Ok(None);
        };
        let prefix_c = c_string(prefix, "URL")?;
        let mut entries: Vec<(String, FileInfo)> = Vec::new();
        unsafe extern "C" fn each(
            state: *mut c_void,
            url: *const c_char,
            info: *const hopgraph_ext_file_info,
        ) -> i32 {
            // SAFETY: `state` is `entries`; `url` and `info` are valid for this call.
            unsafe {
                let entries = &mut *state.cast::<Vec<(String, FileInfo)>>();
                let (Some(url), Some(info)) = (text(url), info.as_ref()) else {
                    return 1;
                };
                entries.push((
                    url.into_owned(),
                    FileInfo {
                        size: info.size,
                        mtime_us: (info.mtime_us != i64::MIN).then_some(info.mtime_us),
                        etag: text(info.etag).map(|t| t.into_owned()),
                    },
                ));
            }
            0
        }
        op.call(&self.item, |ctx| {
            // SAFETY: a valid prefix and a callback whose state lives for the call.
            unsafe {
                list(
                    ctx,
                    self.descriptor.user_data,
                    prefix_c.as_ptr(),
                    Some(each),
                    ptr::from_mut(&mut entries).cast(),
                )
            }
        })?;
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(Some(entries))
    }

    /// Opens `url` for a reader.
    pub fn open(&self, op: &Operation, url: &str) -> Result<HostFile> {
        let info = self.stat(op, url)?;
        let url_c = c_string(url, "URL")?;
        let open = self.descriptor.open.expect("validated at registration");
        let mut handle = ptr::null_mut();
        op.call(&self.item, |ctx| {
            // SAFETY: a valid URL and a handle to fill.
            unsafe { open(ctx, self.descriptor.user_data, url_c.as_ptr(), &mut handle) }
        })?;
        Ok(HostFile::remote(
            self.item.clone(),
            self.descriptor,
            handle,
            url.to_owned(),
            info,
        ))
    }
}
