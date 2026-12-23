/*
 * HopGraph extension ABI, version 1 (draft). Normative prose: specs/extension-abi.md.
 *
 * An extension is a dynamic library that exports `hopgraph_extension_init_v1`. The host calls it
 * once per process with a host API table; the extension registers its items through that table.
 * Built-in features use the same descriptors, registered statically (spec §Built-ins).
 *
 * Rules that apply to every struct here (spec §Compatibility):
 *   - every struct starts with `uint32_t struct_size`, set by whoever fills it in;
 *   - fields are only ever appended; readers ignore bytes past the size they know and treat
 *     fields past the size the other side reported as absent (NULL / 0);
 *   - strings are NUL-terminated UTF-8; the caller owns them unless stated otherwise.
 *
 * Licensed under the Apache License, Version 2.0.
 */
#ifndef HOPGRAPH_EXTENSION_ABI_H
#define HOPGRAPH_EXTENSION_ABI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ---------------------------------------------------------------------------------------------
 * Arrow C Data Interface and C Stream Interface, verbatim from the Arrow specification
 * (https://arrow.apache.org/docs/format/CDataInterface.html, .../CStreamInterface.html).
 */
#ifndef ARROW_C_DATA_INTERFACE
#define ARROW_C_DATA_INTERFACE

#define ARROW_FLAG_DICTIONARY_ORDERED 1
#define ARROW_FLAG_NULLABLE 2
#define ARROW_FLAG_MAP_KEYS_SORTED 4

struct ArrowSchema {
  const char* format;
  const char* name;
  const char* metadata;
  int64_t flags;
  int64_t n_children;
  struct ArrowSchema** children;
  struct ArrowSchema* dictionary;
  void (*release)(struct ArrowSchema*);
  void* private_data;
};

struct ArrowArray {
  int64_t length;
  int64_t null_count;
  int64_t offset;
  int64_t n_buffers;
  int64_t n_children;
  const void** buffers;
  struct ArrowArray** children;
  struct ArrowArray* dictionary;
  void (*release)(struct ArrowArray*);
  void* private_data;
};

#endif /* ARROW_C_DATA_INTERFACE */

#ifndef ARROW_C_STREAM_INTERFACE
#define ARROW_C_STREAM_INTERFACE

struct ArrowArrayStream {
  int (*get_schema)(struct ArrowArrayStream*, struct ArrowSchema* out);
  int (*get_next)(struct ArrowArrayStream*, struct ArrowArray* out);
  const char* (*get_last_error)(struct ArrowArrayStream*);
  void (*release)(struct ArrowArrayStream*);
  void* private_data;
};

#endif /* ARROW_C_STREAM_INTERFACE */

/* ---------------------------------------------------------------------------------------------
 * Basics (spec §Errors, §Contexts)
 */

#define HOPGRAPH_EXT_ABI_VERSION 1u

#if defined(_WIN32)
#define HOPGRAPH_EXT_EXPORT __declspec(dllexport)
#else
#define HOPGRAPH_EXT_EXPORT __attribute__((visibility("default")))
#endif

/* Every callback returns a status. On HOPGRAPH_ERROR it must first call host->set_error. */
typedef int32_t hopgraph_status;
#define HOPGRAPH_OK 0
#define HOPGRAPH_ERROR 1

/* Opaque, host-owned. Valid only for the duration of the callback it is passed to. */
typedef struct hopgraph_ext_context hopgraph_ext_context;
/* Opaque, host-owned registration handle; valid only during hopgraph_extension_init_v1. */
typedef struct hopgraph_ext_registrar hopgraph_ext_registrar;

/* Sniff confidence (ingest-spec.md §Sniffer). */
typedef enum hopgraph_ext_confidence {
  HOPGRAPH_CONFIDENCE_NONE = 0,
  HOPGRAPH_CONFIDENCE_LOW = 1,
  HOPGRAPH_CONFIDENCE_HIGH = 2
} hopgraph_ext_confidence;

/* ---------------------------------------------------------------------------------------------
 * Files and filesystems (spec §URL schemes)
 */

typedef struct hopgraph_ext_file_info {
  uint32_t struct_size;
  uint64_t size;
  int64_t mtime_us;   /* Unix time in microseconds; INT64_MIN if unknown */
  const char* etag;   /* NULL if none; owned by the filesystem until the next call on the file */
} hopgraph_ext_file_info;

/* A file opened by the host (local, or through a registered filesystem) for a reader. */
typedef struct hopgraph_ext_file hopgraph_ext_file;

/* Called by `list` once per entry; return 0 to continue, nonzero to stop. */
typedef int32_t (*hopgraph_ext_list_fn)(void* list_state, const char* url,
                                        const hopgraph_ext_file_info* info);

typedef struct hopgraph_filesystem {
  uint32_t struct_size;
  const char* scheme;        /* "s3", "gs", ...; lowercase, without "://" */
  const char* description;
  void* user_data;
  hopgraph_status (*open)(hopgraph_ext_context* ctx, void* user_data, const char* url,
                          void** handle_out);
  hopgraph_status (*stat)(hopgraph_ext_context* ctx, void* user_data, const char* url,
                          hopgraph_ext_file_info* info_out);
  /* Lists objects under a prefix URL, in any order (the host sorts). NULL if unsupported. */
  hopgraph_status (*list)(hopgraph_ext_context* ctx, void* user_data, const char* prefix_url,
                          hopgraph_ext_list_fn fn, void* list_state);
  hopgraph_status (*read_range)(hopgraph_ext_context* ctx, void* handle, uint64_t offset,
                                uint64_t length, void* buffer, uint64_t* bytes_read_out);
  void (*close)(void* handle);
} hopgraph_filesystem;

/* ---------------------------------------------------------------------------------------------
 * Readers (spec §Readers)
 */

typedef enum hopgraph_ext_compare_op {
  HOPGRAPH_OP_EQ = 0,
  HOPGRAPH_OP_NE = 1,
  HOPGRAPH_OP_LT = 2,
  HOPGRAPH_OP_LE = 3,
  HOPGRAPH_OP_GT = 4,
  HOPGRAPH_OP_GE = 5,
  HOPGRAPH_OP_IS_NULL = 6,
  HOPGRAPH_OP_IS_NOT_NULL = 7,
  HOPGRAPH_OP_IN = 8
} hopgraph_ext_compare_op;

/* One conjunct of a pushed-down filter. Readers may ignore any of them: the host re-applies the
 * whole filter to what the reader returns. */
typedef struct hopgraph_ext_predicate {
  uint32_t struct_size;
  int32_t column;                       /* index into the reader's schema */
  hopgraph_ext_compare_op op;
  const struct ArrowSchema* value_type; /* NULL for IS_NULL / IS_NOT_NULL */
  const struct ArrowArray* values;      /* one value, or the IN list */
} hopgraph_ext_predicate;

typedef struct hopgraph_ext_scan_request {
  uint32_t struct_size;
  const int32_t* columns;               /* projection, in output order; NULL: every column */
  size_t n_columns;
  const hopgraph_ext_predicate* predicates;
  size_t n_predicates;
  int64_t limit;                        /* -1: none */
  uint64_t split;                       /* which of the reader's splits to scan */
} hopgraph_ext_scan_request;

typedef struct hopgraph_reader {
  uint32_t struct_size;
  const char* format;                   /* ingest-spec `format` value, e.g. "geojson" */
  const char* description;
  const char* const* file_extensions;   /* NULL-terminated, without the dot; may be NULL */
  uint32_t flags;                       /* HOPGRAPH_READER_* */
  void* user_data;
  /* Inspect the first bytes of a file; report how sure it is the file is in this format. */
  hopgraph_status (*sniff)(hopgraph_ext_context* ctx, void* user_data, const char* path,
                           const uint8_t* head, size_t head_len,
                           hopgraph_ext_confidence* confidence_out);
  /* options_json: the input's format-specific options object from the ingest spec, or "{}".
   * The reader owns `file` from here on and closes it with host->file_close, even on failure. */
  hopgraph_status (*open)(hopgraph_ext_context* ctx, void* user_data, hopgraph_ext_file* file,
                          const char* options_json, void** state_out);
  hopgraph_status (*schema)(hopgraph_ext_context* ctx, void* state, struct ArrowSchema* out);
  /* Number of independent splits the file can be scanned in parallel as (>= 1). */
  hopgraph_status (*splits)(hopgraph_ext_context* ctx, void* state, uint64_t* n_splits_out);
  hopgraph_status (*scan)(hopgraph_ext_context* ctx, void* state,
                          const hopgraph_ext_scan_request* request,
                          struct ArrowArrayStream* out);
  /* Attachable formats only (HOPGRAPH_READER_RANDOM_ACCESS); NULL otherwise. */
  hopgraph_status (*row_count)(hopgraph_ext_context* ctx, void* state, uint64_t* rows_out);
  hopgraph_status (*take)(hopgraph_ext_context* ctx, void* state, int32_t column,
                          const uint64_t* rows, size_t n_rows, struct ArrowArray* out);
  void (*close)(void* state);
} hopgraph_reader;

#define HOPGRAPH_READER_RANDOM_ACCESS 1u   /* row_count and take are implemented: attachable */
#define HOPGRAPH_READER_HEADERLESS 2u      /* typed source: the sniffer infers no types */

/* ---------------------------------------------------------------------------------------------
 * Scalar functions (spec §Scalar functions)
 */

typedef struct hopgraph_scalar_function {
  uint32_t struct_size;
  const char* name;                     /* local name; callable as <extension>.<name> */
  const char* signature;                /* for help and completion, e.g. "(a STRING, b STRING) -> INT64" */
  const char* description;
  int32_t min_args;
  int32_t max_args;                     /* -1: variadic */
  uint32_t flags;                       /* HOPGRAPH_FUNCTION_* */
  void* user_data;
  /* Resolve the result type for these argument types, or fail with a typed error. */
  hopgraph_status (*bind)(hopgraph_ext_context* ctx, void* user_data,
                          const struct ArrowSchema* const* arg_types, size_t n_args,
                          struct ArrowSchema* result_type_out, void** bind_state_out);
  /* Evaluate `length` rows. An argument with arg_is_constant[i] != 0 has length 1. */
  hopgraph_status (*execute)(hopgraph_ext_context* ctx, const void* bind_state,
                             const struct ArrowArray* const* args, const uint8_t* arg_is_constant,
                             size_t n_args, int64_t length, struct ArrowArray* result_out);
  void (*destroy_bind_state)(void* bind_state);   /* may be NULL */
} hopgraph_scalar_function;

#define HOPGRAPH_FUNCTION_DETERMINISTIC 1u   /* same inputs, same output: constant-foldable, cacheable */
#define HOPGRAPH_FUNCTION_NULL_IN_NULL_OUT 2u /* a null argument makes the row null without a call */

/* ---------------------------------------------------------------------------------------------
 * Aggregate functions (spec §Aggregate functions)
 */

typedef struct hopgraph_aggregate_function {
  uint32_t struct_size;
  const char* name;
  const char* signature;
  const char* description;
  int32_t min_args;
  int32_t max_args;
  uint32_t flags;                       /* HOPGRAPH_FUNCTION_DETERMINISTIC, HOPGRAPH_AGGREGATE_* */
  void* user_data;
  /* Resolves the result type and the fixed size and alignment of one group's state. */
  hopgraph_status (*bind)(hopgraph_ext_context* ctx, void* user_data,
                          const struct ArrowSchema* const* arg_types, size_t n_args,
                          struct ArrowSchema* result_type_out, size_t* state_size_out,
                          size_t* state_align_out, void** bind_state_out);
  /* Initializes `n` states in host-allocated memory. */
  hopgraph_status (*init)(hopgraph_ext_context* ctx, const void* bind_state, void* const* states,
                          size_t n);
  /* Row r of the arguments updates states[r]; several rows may share a state. */
  hopgraph_status (*update)(hopgraph_ext_context* ctx, const void* bind_state,
                            void* const* states, const struct ArrowArray* const* args,
                            size_t n_args, int64_t length);
  /* Merges partial states from parallel morsels: dst[i] absorbs src[i]. */
  hopgraph_status (*combine)(hopgraph_ext_context* ctx, const void* bind_state, void* const* dst,
                             void* const* src, size_t n);
  hopgraph_status (*finalize)(hopgraph_ext_context* ctx, const void* bind_state,
                              void* const* states, size_t n, struct ArrowArray* result_out);
  /* Frees anything a state owns; NULL if states own nothing. */
  void (*destroy_states)(const void* bind_state, void* const* states, size_t n);
  /* Spilling states that own memory (HOPGRAPH_AGGREGATE_TRIVIAL_STATE unset); NULL disables
   * spilling for this aggregate, and it fails with memory_limit_exceeded instead. */
  hopgraph_status (*serialize)(hopgraph_ext_context* ctx, const void* bind_state,
                               const void* state, struct ArrowArray* out_binary);
  hopgraph_status (*deserialize)(hopgraph_ext_context* ctx, const void* bind_state,
                                 const struct ArrowArray* in_binary, int64_t row, void* state);
  void (*destroy_bind_state)(void* bind_state);
} hopgraph_aggregate_function;

#define HOPGRAPH_AGGREGATE_TRIVIAL_STATE 4u /* states are plain bytes: copied and spilled with memcpy */

/* ---------------------------------------------------------------------------------------------
 * Procedures (spec §Procedures)
 */

typedef struct hopgraph_procedure {
  uint32_t struct_size;
  const char* name;                     /* CALL <extension>.<name>(...) */
  const char* signature;
  const char* description;
  uint32_t flags;                       /* HOPGRAPH_PROCEDURE_* */
  void* user_data;
  /* args: a struct-typed schema and a one-row struct array of the call's arguments, by name. */
  hopgraph_status (*bind)(hopgraph_ext_context* ctx, void* user_data,
                          const struct ArrowSchema* args_type, const struct ArrowArray* args,
                          struct ArrowSchema* output_type_out, void** bind_state_out);
  hopgraph_status (*execute)(hopgraph_ext_context* ctx, const void* bind_state,
                             struct ArrowArrayStream* out);
  void (*destroy_bind_state)(void* bind_state);
} hopgraph_procedure;

#define HOPGRAPH_PROCEDURE_READS_GRAPH 1u   /* uses host->query; runs on the caller's snapshot */

/* ---------------------------------------------------------------------------------------------
 * Index types (spec §Index types; provisional until M7)
 */

typedef struct hopgraph_index_type {
  uint32_t struct_size;
  const char* name;                     /* CREATE INDEX ... USING <extension>.<name> */
  const char* description;
  void* user_data;
  /* Builds from a stream of (physical_id UInt64, value) batches; writes files under dir. */
  hopgraph_status (*build)(hopgraph_ext_context* ctx, void* user_data, const char* dir,
                           struct ArrowArrayStream* rows, void** index_out);
  hopgraph_status (*open)(hopgraph_ext_context* ctx, void* user_data, const char* dir,
                          void** index_out);
  /* Returns matching physical IDs as one UInt64 array; the host filters by snapshot. */
  hopgraph_status (*lookup)(hopgraph_ext_context* ctx, void* index, const struct ArrowSchema* type,
                            const struct ArrowArray* values, struct ArrowArray* ids_out);
  void (*close)(void* index);
} hopgraph_index_type;

/* ---------------------------------------------------------------------------------------------
 * Host API (spec §Host API)
 */

typedef struct hopgraph_ext_host {
  uint32_t struct_size;
  uint32_t abi_version;                 /* HOPGRAPH_EXT_ABI_VERSION of the host */
  const char* hopgraph_version;         /* e.g. "0.1.0" */
  const char* platform;                 /* e.g. "macos-arm64" */

  /* Registration: only during hopgraph_extension_init_v1. */
  hopgraph_status (*register_scalar_function)(hopgraph_ext_registrar* reg,
                                              const hopgraph_scalar_function* fn);
  hopgraph_status (*register_aggregate_function)(hopgraph_ext_registrar* reg,
                                                 const hopgraph_aggregate_function* fn);
  hopgraph_status (*register_procedure)(hopgraph_ext_registrar* reg, const hopgraph_procedure* p);
  hopgraph_status (*register_reader)(hopgraph_ext_registrar* reg, const hopgraph_reader* r);
  hopgraph_status (*register_filesystem)(hopgraph_ext_registrar* reg,
                                         const hopgraph_filesystem* fs);
  hopgraph_status (*register_index_type)(hopgraph_ext_registrar* reg,
                                         const hopgraph_index_type* it);

  /* Errors: record the error for the current callback before returning HOPGRAPH_ERROR.
   * details_json may be NULL. */
  void (*set_error)(hopgraph_ext_context* ctx, const char* code, const char* message,
                    const char* details_json);
  /* Warnings surface like engine warnings (settings.md §Validation). */
  void (*warn)(hopgraph_ext_context* ctx, const char* code, const char* message);

  /* Memory charged to the session's memory_limit. alloc returns NULL after setting
   * memory_limit_exceeded on ctx; size 0 returns a unique non-NULL pointer. */
  void* (*alloc)(hopgraph_ext_context* ctx, size_t size, size_t align);
  void (*free)(void* ptr, size_t size, size_t align);
  /* Reserve memory allocated elsewhere (e.g. by a third-party library), and release it. */
  hopgraph_status (*reserve)(hopgraph_ext_context* ctx, size_t bytes);
  void (*release)(hopgraph_ext_context* ctx, size_t bytes);
  /* Creates a file in the session's temp_directory, deleted when closed: for spilling. */
  hopgraph_status (*create_temp_file)(hopgraph_ext_context* ctx, hopgraph_ext_file** file_out);

  /* Cancellation and progress (architecture §3.3D). Long loops poll is_cancelled at least
   * every 10 ms of work and return HOPGRAPH_ERROR with code "cancelled" when it is set. */
  int32_t (*is_cancelled)(hopgraph_ext_context* ctx);
  void (*report_progress)(hopgraph_ext_context* ctx, uint64_t done, uint64_t total);

  /* Files handed to readers. */
  hopgraph_status (*file_read)(hopgraph_ext_context* ctx, hopgraph_ext_file* file,
                               uint64_t offset, uint64_t length, void* buffer,
                               uint64_t* bytes_read_out);
  hopgraph_status (*file_write)(hopgraph_ext_context* ctx, hopgraph_ext_file* file,
                                uint64_t offset, uint64_t length, const void* buffer);
  hopgraph_status (*file_info)(hopgraph_ext_context* ctx, hopgraph_ext_file* file,
                               hopgraph_ext_file_info* info_out);
  /* Memory-maps a range read-only when the file is local and io_mode allows; returns NULL
   * otherwise (then use file_read). The mapping lives until the file is closed. */
  const void* (*file_map)(hopgraph_ext_context* ctx, hopgraph_ext_file* file, uint64_t offset,
                          uint64_t length);
  void (*file_close)(hopgraph_ext_file* file);

  /* Settings (settings.md): the effective value in canonical text form, or NULL if unknown.
   * The string is valid until the callback returns. */
  const char* (*get_setting)(hopgraph_ext_context* ctx, const char* name);

  /* Runs a read-only Cypher query on the caller's snapshot (HOPGRAPH_PROCEDURE_READS_GRAPH).
   * params: a one-row struct array of named parameters, or NULL. */
  hopgraph_status (*query)(hopgraph_ext_context* ctx, const char* cypher,
                           const struct ArrowSchema* params_type, const struct ArrowArray* params,
                           struct ArrowArrayStream* out);
} hopgraph_ext_host;

/* ---------------------------------------------------------------------------------------------
 * Extension entry point (spec §Loading)
 */

typedef struct hopgraph_ext_info {
  uint32_t struct_size;
  uint32_t abi_version;                 /* HOPGRAPH_EXT_ABI_VERSION the extension was built for */
  const char* name;                     /* [a-z][a-z0-9_]{0,31}; the namespace of its items */
  const char* version;                  /* the extension's own version, e.g. "1.2.0" */
  const char* description;
  const char* license;                  /* SPDX expression */
  const char* min_hopgraph_version;     /* oldest host it supports */
} hopgraph_ext_info;

/* Exported by every extension. Fills *info_out (strings must outlive the process), then
 * registers its items. Returns HOPGRAPH_ERROR (after host->set_error with a NULL context, which
 * is allowed only here) to refuse loading. */
typedef hopgraph_status (*hopgraph_extension_init_v1_fn)(const hopgraph_ext_host* host,
                                                         hopgraph_ext_registrar* registrar,
                                                         hopgraph_ext_info* info_out);

#define HOPGRAPH_EXTENSION_INIT_SYMBOL "hopgraph_extension_init_v1"

#ifdef __cplusplus
}
#endif

#endif /* HOPGRAPH_EXTENSION_ABI_H */
