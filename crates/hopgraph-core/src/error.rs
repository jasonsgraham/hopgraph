//! Errors and warnings with the stable codes of the specs (specs/README.md, Error codes).
//!
//! [`ErrorCode`] and [`WarningCode`] hold exactly the codes of the specs' `Code` and
//! `Warning code` tables; `tests/spec_codes.rs` fails when they differ.

use std::borrow::Cow;
use std::fmt;

/// Defines a code enum whose variants map one-to-one to snake_case strings.
macro_rules! codes {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $text:literal : $doc:literal,)+ }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[non_exhaustive]
        pub enum $name {
            $(#[doc = $doc] $variant,)+
        }

        impl $name {
            /// Every code, in declaration order.
            pub const ALL: &'static [$name] = &[$($name::$variant,)+];

            /// The stable snake_case code that bindings expose and tests assert on.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $text,)+
                }
            }

            /// The code with this snake_case string, if any.
            pub fn from_code(code: &str) -> Option<$name> {
                match code {
                    $($text => Some($name::$variant),)+
                    _ => None,
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

codes! {
    /// The code of an [`Error`].
    ErrorCode {
        // specs/README.md
        Cancelled = "cancelled": "The caller cancelled the operation.",
        IoError = "io_error": "The operating system failed a read, write, or create.",
        // specs/bundle-format.md
        BundleNotFound = "bundle_not_found": "Read-only open of a missing path.",
        NotABundle = "not_a_bundle": "A non-empty directory without `MANIFEST`, or a file.",
        BundleLocked = "bundle_locked": "The writer lock is held by another process.",
        BundleCorrupt = "bundle_corrupt": "No valid root slot, or a manifest checksum or size mismatch.",
        BundleFormatUnsupported = "bundle_format_unsupported": "Format version or required feature not supported.",
        BundleReadOnly = "bundle_read_only": "A generation write in a read-only session.",
        FileMissing = "file_missing": "A bundle file is missing or has the wrong size.",
        FileChecksumMismatch = "file_checksum_mismatch": "A bundle file's checksum differs from its manifest.",
        AttachedFileChanged = "attached_file_changed": "An attached file's size, mtime, or fingerprint differs.",
        FilesystemUnsupported = "filesystem_unsupported": "Read-write open on a network filesystem.",
        FileTooLarge = "file_too_large": "A file exceeds the filesystem's size limit.",
        // specs/extension-abi.md
        ExtensionNotInstalled = "extension_not_installed": "Load or autoload of an extension that isn't installed.",
        ExtensionInvalid = "extension_invalid": "Missing entry symbol, bad name, unknown flags, or malformed descriptor.",
        ExtensionIncompatible = "extension_incompatible": "ABI major or minimum HopGraph version mismatch.",
        ExtensionConflict = "extension_conflict": "Name clash with a built-in or loaded extension, or a duplicate item.",
        ExtensionSignatureInvalid = "extension_signature_invalid": "Signature missing or not from a trusted key.",
        ExtensionError = "extension_error": "An extension callback failed without setting an error, or with a code of its own.",
        // specs/ingest-spec.md
        SpecInvalid = "spec_invalid": "An ingest spec violates the schema.",
        SpecUnknownField = "spec_unknown_field": "An ingest spec field isn't in this spec version.",
        SpecVersionUnsupported = "spec_version_unsupported": "The ingest spec is newer than this release supports.",
        InputNotFound = "input_not_found": "A path, glob, or URL matches nothing.",
        ColumnNotFound = "column_not_found": "A column reference doesn't exist.",
        AttachNotPossible = "attach_not_possible": "`attach` on an input that can only be imported.",
        NoEdges = "no_edges": "No edge-defining input and `allow_node_only` is false.",
        NamespaceConflict = "namespace_conflict": "Inputs or the existing bundle disagree on a namespace's `id_type`.",
        RelationshipTypeConflict = "relationship_type_conflict": "An append ingest changes a type's `directed` or `duplicates`.",
        IdWidthExceeded = "id_width_exceeded": "`id_width: u32` but the counts need u64.",
        SchemaMismatch = "schema_mismatch": "Files of one input differ in format or schema.",
        UnsupportedType = "unsupported_type": "A source type HopGraph can't store.",
        UnsupportedDtype = "unsupported_dtype": "An array dtype HopGraph can't store.",
        IngestAmbiguous = "ingest_ambiguous": "A low-confidence sniffer guess under `sniff_strict`.",
        ParseError = "parse_error": "A row doesn't match the dialect, or a value doesn't parse as its type.",
        DuplicateNodeId = "duplicate_node_id": "A logical ID repeats within a namespace's node inputs.",
        MissingEndpoint = "missing_endpoint": "An edge names an unknown node under `on_missing_endpoint: fail`.",
        MissingKey = "missing_key": "A feature row matches no node or edge under `on_missing_key: fail`.",
        FeatureAlignment = "feature_alignment": "A positional feature input's row count doesn't match.",
        EdgeIdNotUnique = "edge_id_not_unique": "A feature's edge ID matches more than one edge.",
        EndpointsNotUnique = "endpoints_not_unique": "A feature's endpoint pair matches more than one edge.",
        PropertyTypeConflict = "property_type_conflict": "Incompatible types for one property across inputs.",
        // specs/settings.md
        SettingUnknown = "setting_unknown": "The name isn't a setting in this version.",
        SettingInvalidValue = "setting_invalid_value": "A setting value failed parsing or its type check.",
        SettingOutOfRange = "setting_out_of_range": "A setting value is outside its legal range.",
        SettingNotChangeable = "setting_not_changeable": "Setting or resetting an open-only setting after open.",
        SettingNotAvailable = "setting_not_available": "A legal setting value this machine can't honour.",
        MemoryLimitExceeded = "memory_limit_exceeded": "An operation that can't spill reached `memory_limit`.",
        // specs/web-api.md
        RequestInvalid = "request_invalid": "Malformed request JSON, an unknown or missing field, or a bad enum.",
        Unauthorized = "unauthorized": "The request lacks the session token.",
        HostNotAllowed = "host_not_allowed": "The request's Host header isn't allowed.",
        OriginNotAllowed = "origin_not_allowed": "The request's Origin header isn't allowed.",
        WritesNotAllowed = "writes_not_allowed": "A write without the server's write opt-in.",
        NotFound = "not_found": "Unknown path, algorithm, label, or property.",
        JobNotFound = "job_not_found": "Unknown job.",
        MethodNotAllowed = "method_not_allowed": "The HTTP method isn't allowed on this path.",
        JobNotFinished = "job_not_finished": "The job hasn't finished.",
        ResultNotAvailable = "result_not_available": "The job has no result of the requested kind.",
        PayloadTooLarge = "payload_too_large": "The request body exceeds its limit.",
        CypherSyntaxError = "cypher_syntax_error": "A Cypher query doesn't parse.",
        InternalError = "internal_error": "A bug in HopGraph.",
    }
}

codes! {
    /// The code of a [`Warning`].
    WarningCode {
        // specs/settings.md
        MemoryLimitAboveAvailable = "memory_limit_above_available": "`memory_limit` exceeds available memory.",
        ThreadsAboveAvailable = "threads_above_available": "`threads` exceeds available CPUs.",
        EnvironmentVariableUnknown = "environment_variable_unknown": "A `HOPGRAPH_` variable is a near miss of a setting's variable.",
        // specs/extension-abi.md
        ExtensionWarning = "extension_warning": "An extension warned with a code of its own.",
    }
}

/// A HopGraph error: a stable code, a message (*what is wrong; why; how to fix it*), optional
/// string details for the bindings, and the errors it groups (an open with several invalid
/// settings reports each one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    code: ErrorCode,
    message: String,
    details: Vec<(Cow<'static, str>, String)>,
    causes: Vec<Error>,
}

/// The result type of HopGraph operations.
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// An error with this code and message.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Error {
        Error {
            code,
            message: message.into(),
            details: Vec::new(),
            causes: Vec::new(),
        }
    }

    /// Adds a detail, such as `("setting", "threads")`, which the web API reports in `details`.
    #[must_use]
    pub fn with_detail(
        mut self,
        key: impl Into<Cow<'static, str>>,
        value: impl Into<String>,
    ) -> Error {
        self.details.push((key.into(), value.into()));
        self
    }

    /// A failed file operation: `not_found` when the path doesn't exist, else `io_error`. The
    /// message names the action, the path, and the OS error; `path` is a detail.
    pub fn io(action: &str, path: &std::path::Path, error: &std::io::Error) -> Error {
        let code = match error.kind() {
            std::io::ErrorKind::NotFound => ErrorCode::NotFound,
            _ => ErrorCode::IoError,
        };
        Error::new(
            code,
            format!("Couldn't {action} {}: {error}.", path.display()),
        )
        .with_detail("path", path.display().to_string())
    }

    /// Groups several errors under one. The group's code is its first error's.
    ///
    /// # Panics
    ///
    /// If `causes` is empty.
    pub fn group(message: impl Into<String>, causes: Vec<Error>) -> Error {
        let code = causes
            .first()
            .expect("an error group has at least one error")
            .code;
        Error {
            code,
            message: message.into(),
            details: Vec::new(),
            causes,
        }
    }

    /// The stable code.
    pub fn code(&self) -> ErrorCode {
        self.code
    }

    /// The message, without the code.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The details, in the order they were added.
    pub fn details(&self) -> &[(Cow<'static, str>, String)] {
        &self.details
    }

    /// The grouped errors; empty unless the error was made by [`Error::group`].
    pub fn causes(&self) -> &[Error] {
        &self.causes
    }
}

impl fmt::Display for Error {
    /// The message, then each grouped error's message on its own indented line.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;
        for cause in &self.causes {
            write!(f, "\n  {cause}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

/// A warning: reported, never blocking (specs/settings.md, Validation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    code: WarningCode,
    message: String,
}

impl Warning {
    /// A warning with this code and message.
    pub fn new(code: WarningCode, message: impl Into<String>) -> Warning {
        Warning {
            code,
            message: message.into(),
        }
    }

    /// The stable code.
    pub fn code(&self) -> WarningCode {
        self.code
    }

    /// The message.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
