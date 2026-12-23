//! `#[repr(C)]` mirrors of [specs/extension-abi.h](../../../../specs/extension-abi.h), named as in
//! the header. A test compares every size and field offset here with the header compiled by
//! the platform's C compiler (`build.rs`, `layout_probe.c`).
//!
//! The Arrow C Data and C Stream structs are arrow-rs' own `FFI_*` types, which have the
//! Arrow specification's layout. The scalar function, aggregate, procedure, and index type
//! descriptors are opaque here: the host table only passes pointers to them, and their
//! mirrors arrive with the milestones that register them (M3, M7).

#![allow(non_camel_case_types, missing_docs)]

use std::ffi::{c_char, c_void};

pub use arrow_array::ffi_stream::FFI_ArrowArrayStream as ArrowArrayStream;
pub use arrow_data::ffi::FFI_ArrowArray as ArrowArray;
pub use arrow_schema::ffi::FFI_ArrowSchema as ArrowSchema;

pub const HOPGRAPH_EXT_ABI_VERSION: u32 = 1;
pub const HOPGRAPH_EXTENSION_INIT_SYMBOL: &str = "hopgraph_extension_init_v1";

pub type hopgraph_status = i32;
pub const HOPGRAPH_OK: hopgraph_status = 0;
pub const HOPGRAPH_ERROR: hopgraph_status = 1;

/// Host-owned; points at the host's context of one callback.
#[repr(C)]
pub struct hopgraph_ext_context {
    _opaque: [u8; 0],
}

/// Host-owned; points at a host registrar during `init` or a built-in registration.
#[repr(C)]
pub struct hopgraph_ext_registrar {
    _opaque: [u8; 0],
}

/// Host-owned; points at a host file.
#[repr(C)]
pub struct hopgraph_ext_file {
    _opaque: [u8; 0],
}

pub type hopgraph_ext_confidence = u32;
pub const HOPGRAPH_CONFIDENCE_NONE: hopgraph_ext_confidence = 0;
pub const HOPGRAPH_CONFIDENCE_LOW: hopgraph_ext_confidence = 1;
pub const HOPGRAPH_CONFIDENCE_HIGH: hopgraph_ext_confidence = 2;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct hopgraph_ext_file_info {
    pub struct_size: u32,
    pub size: u64,
    pub mtime_us: i64,
    pub etag: *const c_char,
}

pub type hopgraph_ext_list_fn = Option<
    unsafe extern "C" fn(
        list_state: *mut c_void,
        url: *const c_char,
        info: *const hopgraph_ext_file_info,
    ) -> i32,
>;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct hopgraph_filesystem {
    pub struct_size: u32,
    pub scheme: *const c_char,
    pub description: *const c_char,
    pub user_data: *mut c_void,
    pub open: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            user_data: *mut c_void,
            url: *const c_char,
            handle_out: *mut *mut c_void,
        ) -> hopgraph_status,
    >,
    pub stat: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            user_data: *mut c_void,
            url: *const c_char,
            info_out: *mut hopgraph_ext_file_info,
        ) -> hopgraph_status,
    >,
    pub list: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            user_data: *mut c_void,
            prefix_url: *const c_char,
            func: hopgraph_ext_list_fn,
            list_state: *mut c_void,
        ) -> hopgraph_status,
    >,
    pub read_range: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            handle: *mut c_void,
            offset: u64,
            length: u64,
            buffer: *mut c_void,
            bytes_read_out: *mut u64,
        ) -> hopgraph_status,
    >,
    pub close: Option<unsafe extern "C" fn(handle: *mut c_void)>,
}

pub type hopgraph_ext_compare_op = u32;
pub const HOPGRAPH_OP_EQ: hopgraph_ext_compare_op = 0;
pub const HOPGRAPH_OP_NE: hopgraph_ext_compare_op = 1;
pub const HOPGRAPH_OP_LT: hopgraph_ext_compare_op = 2;
pub const HOPGRAPH_OP_LE: hopgraph_ext_compare_op = 3;
pub const HOPGRAPH_OP_GT: hopgraph_ext_compare_op = 4;
pub const HOPGRAPH_OP_GE: hopgraph_ext_compare_op = 5;
pub const HOPGRAPH_OP_IS_NULL: hopgraph_ext_compare_op = 6;
pub const HOPGRAPH_OP_IS_NOT_NULL: hopgraph_ext_compare_op = 7;
pub const HOPGRAPH_OP_IN: hopgraph_ext_compare_op = 8;

#[repr(C)]
pub struct hopgraph_ext_predicate {
    pub struct_size: u32,
    pub column: i32,
    pub op: hopgraph_ext_compare_op,
    pub value_type: *const ArrowSchema,
    pub values: *const ArrowArray,
}

#[repr(C)]
pub struct hopgraph_ext_scan_request {
    pub struct_size: u32,
    pub columns: *const i32,
    pub n_columns: usize,
    pub predicates: *const hopgraph_ext_predicate,
    pub n_predicates: usize,
    pub limit: i64,
    pub split: u64,
}

pub const HOPGRAPH_READER_RANDOM_ACCESS: u32 = 1;
pub const HOPGRAPH_READER_HEADERLESS: u32 = 2;
/// Every reader flag this host knows; others make a registration fail.
pub const HOPGRAPH_READER_KNOWN_FLAGS: u32 =
    HOPGRAPH_READER_RANDOM_ACCESS | HOPGRAPH_READER_HEADERLESS;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct hopgraph_reader {
    pub struct_size: u32,
    pub format: *const c_char,
    pub description: *const c_char,
    pub file_extensions: *const *const c_char,
    pub flags: u32,
    pub user_data: *mut c_void,
    pub sniff: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            user_data: *mut c_void,
            path: *const c_char,
            head: *const u8,
            head_len: usize,
            confidence_out: *mut hopgraph_ext_confidence,
        ) -> hopgraph_status,
    >,
    pub open: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            user_data: *mut c_void,
            file: *mut hopgraph_ext_file,
            options_json: *const c_char,
            state_out: *mut *mut c_void,
        ) -> hopgraph_status,
    >,
    pub schema: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            state: *mut c_void,
            out: *mut ArrowSchema,
        ) -> hopgraph_status,
    >,
    pub splits: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            state: *mut c_void,
            n_splits_out: *mut u64,
        ) -> hopgraph_status,
    >,
    pub scan: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            state: *mut c_void,
            request: *const hopgraph_ext_scan_request,
            out: *mut ArrowArrayStream,
        ) -> hopgraph_status,
    >,
    pub row_count: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            state: *mut c_void,
            rows_out: *mut u64,
        ) -> hopgraph_status,
    >,
    pub take: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            state: *mut c_void,
            column: i32,
            rows: *const u64,
            n_rows: usize,
            out: *mut ArrowArray,
        ) -> hopgraph_status,
    >,
    pub close: Option<unsafe extern "C" fn(state: *mut c_void)>,
}

/// Opaque until functions register (M3).
#[repr(C)]
pub struct hopgraph_scalar_function {
    _opaque: [u8; 0],
}

/// Opaque until aggregates register (M3).
#[repr(C)]
pub struct hopgraph_aggregate_function {
    _opaque: [u8; 0],
}

/// Opaque until procedures register (M3).
#[repr(C)]
pub struct hopgraph_procedure {
    _opaque: [u8; 0],
}

/// Opaque until index types register (M7).
#[repr(C)]
pub struct hopgraph_index_type {
    _opaque: [u8; 0],
}

type Register<T> = Option<
    unsafe extern "C" fn(reg: *mut hopgraph_ext_registrar, item: *const T) -> hopgraph_status,
>;

#[repr(C)]
pub struct hopgraph_ext_host {
    pub struct_size: u32,
    pub abi_version: u32,
    pub hopgraph_version: *const c_char,
    pub platform: *const c_char,

    pub register_scalar_function: Register<hopgraph_scalar_function>,
    pub register_aggregate_function: Register<hopgraph_aggregate_function>,
    pub register_procedure: Register<hopgraph_procedure>,
    pub register_reader: Register<hopgraph_reader>,
    pub register_filesystem: Register<hopgraph_filesystem>,
    pub register_index_type: Register<hopgraph_index_type>,

    pub set_error: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            code: *const c_char,
            message: *const c_char,
            details_json: *const c_char,
        ),
    >,
    pub warn: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            code: *const c_char,
            message: *const c_char,
        ),
    >,

    pub alloc: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            size: usize,
            align: usize,
        ) -> *mut c_void,
    >,
    pub free: Option<unsafe extern "C" fn(ptr: *mut c_void, size: usize, align: usize)>,
    pub reserve: Option<
        unsafe extern "C" fn(ctx: *mut hopgraph_ext_context, bytes: usize) -> hopgraph_status,
    >,
    pub release: Option<unsafe extern "C" fn(ctx: *mut hopgraph_ext_context, bytes: usize)>,
    pub create_temp_file: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            file_out: *mut *mut hopgraph_ext_file,
        ) -> hopgraph_status,
    >,

    pub is_cancelled: Option<unsafe extern "C" fn(ctx: *mut hopgraph_ext_context) -> i32>,
    pub report_progress:
        Option<unsafe extern "C" fn(ctx: *mut hopgraph_ext_context, done: u64, total: u64)>,

    pub file_read: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            file: *mut hopgraph_ext_file,
            offset: u64,
            length: u64,
            buffer: *mut c_void,
            bytes_read_out: *mut u64,
        ) -> hopgraph_status,
    >,
    pub file_write: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            file: *mut hopgraph_ext_file,
            offset: u64,
            length: u64,
            buffer: *const c_void,
        ) -> hopgraph_status,
    >,
    pub file_info: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            file: *mut hopgraph_ext_file,
            info_out: *mut hopgraph_ext_file_info,
        ) -> hopgraph_status,
    >,
    pub file_map: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            file: *mut hopgraph_ext_file,
            offset: u64,
            length: u64,
        ) -> *const c_void,
    >,
    pub file_close: Option<unsafe extern "C" fn(file: *mut hopgraph_ext_file)>,

    pub get_setting: Option<
        unsafe extern "C" fn(ctx: *mut hopgraph_ext_context, name: *const c_char) -> *const c_char,
    >,

    pub query: Option<
        unsafe extern "C" fn(
            ctx: *mut hopgraph_ext_context,
            cypher: *const c_char,
            params_type: *const ArrowSchema,
            params: *const ArrowArray,
            out: *mut ArrowArrayStream,
        ) -> hopgraph_status,
    >,
}

// SAFETY: the host table holds only function pointers and pointers to static strings.
unsafe impl Sync for hopgraph_ext_host {}

#[repr(C)]
pub struct hopgraph_ext_info {
    pub struct_size: u32,
    pub abi_version: u32,
    pub name: *const c_char,
    pub version: *const c_char,
    pub description: *const c_char,
    pub license: *const c_char,
    pub min_hopgraph_version: *const c_char,
}

pub type hopgraph_extension_init_v1_fn = unsafe extern "C" fn(
    host: *const hopgraph_ext_host,
    registrar: *mut hopgraph_ext_registrar,
    info_out: *mut hopgraph_ext_info,
) -> hopgraph_status;
