/* The size of every struct in specs/extension-abi.h and the offset of every field, as this
 * platform's C compiler lays them out. src/ext/tests.rs compares them with the Rust mirrors in
 * src/ext/abi.rs. Built by build.rs; linked only into binaries that reference it (the tests). */
#include <stddef.h>
#include <stdint.h>

#include "extension-abi.h"

typedef struct hopgraph_layout_entry {
  const char* name;
  uint64_t value;
} hopgraph_layout_entry;

#define SIZE(T) {#T, sizeof(T)}
#define FIELD(T, f) {#T "." #f, offsetof(T, f)}

static const hopgraph_layout_entry ENTRIES[] = {
    {"struct ArrowSchema", sizeof(struct ArrowSchema)},
    {"struct ArrowArray", sizeof(struct ArrowArray)},
    {"struct ArrowArrayStream", sizeof(struct ArrowArrayStream)},
    {"hopgraph_ext_confidence", sizeof(hopgraph_ext_confidence)},
    {"hopgraph_ext_compare_op", sizeof(hopgraph_ext_compare_op)},

    SIZE(hopgraph_ext_file_info),
    FIELD(hopgraph_ext_file_info, struct_size),
    FIELD(hopgraph_ext_file_info, size),
    FIELD(hopgraph_ext_file_info, mtime_us),
    FIELD(hopgraph_ext_file_info, etag),

    SIZE(hopgraph_filesystem),
    FIELD(hopgraph_filesystem, struct_size),
    FIELD(hopgraph_filesystem, scheme),
    FIELD(hopgraph_filesystem, description),
    FIELD(hopgraph_filesystem, user_data),
    FIELD(hopgraph_filesystem, open),
    FIELD(hopgraph_filesystem, stat),
    FIELD(hopgraph_filesystem, list),
    FIELD(hopgraph_filesystem, read_range),
    FIELD(hopgraph_filesystem, close),

    SIZE(hopgraph_ext_predicate),
    FIELD(hopgraph_ext_predicate, struct_size),
    FIELD(hopgraph_ext_predicate, column),
    FIELD(hopgraph_ext_predicate, op),
    FIELD(hopgraph_ext_predicate, value_type),
    FIELD(hopgraph_ext_predicate, values),

    SIZE(hopgraph_ext_scan_request),
    FIELD(hopgraph_ext_scan_request, struct_size),
    FIELD(hopgraph_ext_scan_request, columns),
    FIELD(hopgraph_ext_scan_request, n_columns),
    FIELD(hopgraph_ext_scan_request, predicates),
    FIELD(hopgraph_ext_scan_request, n_predicates),
    FIELD(hopgraph_ext_scan_request, limit),
    FIELD(hopgraph_ext_scan_request, split),

    SIZE(hopgraph_reader),
    FIELD(hopgraph_reader, struct_size),
    FIELD(hopgraph_reader, format),
    FIELD(hopgraph_reader, description),
    FIELD(hopgraph_reader, file_extensions),
    FIELD(hopgraph_reader, flags),
    FIELD(hopgraph_reader, user_data),
    FIELD(hopgraph_reader, sniff),
    FIELD(hopgraph_reader, open),
    FIELD(hopgraph_reader, schema),
    FIELD(hopgraph_reader, splits),
    FIELD(hopgraph_reader, scan),
    FIELD(hopgraph_reader, row_count),
    FIELD(hopgraph_reader, take),
    FIELD(hopgraph_reader, close),

    SIZE(hopgraph_ext_host),
    FIELD(hopgraph_ext_host, struct_size),
    FIELD(hopgraph_ext_host, abi_version),
    FIELD(hopgraph_ext_host, hopgraph_version),
    FIELD(hopgraph_ext_host, platform),
    FIELD(hopgraph_ext_host, register_scalar_function),
    FIELD(hopgraph_ext_host, register_aggregate_function),
    FIELD(hopgraph_ext_host, register_procedure),
    FIELD(hopgraph_ext_host, register_reader),
    FIELD(hopgraph_ext_host, register_filesystem),
    FIELD(hopgraph_ext_host, register_index_type),
    FIELD(hopgraph_ext_host, set_error),
    FIELD(hopgraph_ext_host, warn),
    FIELD(hopgraph_ext_host, alloc),
    FIELD(hopgraph_ext_host, free),
    FIELD(hopgraph_ext_host, reserve),
    FIELD(hopgraph_ext_host, release),
    FIELD(hopgraph_ext_host, create_temp_file),
    FIELD(hopgraph_ext_host, is_cancelled),
    FIELD(hopgraph_ext_host, report_progress),
    FIELD(hopgraph_ext_host, file_read),
    FIELD(hopgraph_ext_host, file_write),
    FIELD(hopgraph_ext_host, file_info),
    FIELD(hopgraph_ext_host, file_map),
    FIELD(hopgraph_ext_host, file_close),
    FIELD(hopgraph_ext_host, get_setting),
    FIELD(hopgraph_ext_host, query),

    SIZE(hopgraph_ext_info),
    FIELD(hopgraph_ext_info, struct_size),
    FIELD(hopgraph_ext_info, abi_version),
    FIELD(hopgraph_ext_info, name),
    FIELD(hopgraph_ext_info, version),
    FIELD(hopgraph_ext_info, description),
    FIELD(hopgraph_ext_info, license),
    FIELD(hopgraph_ext_info, min_hopgraph_version),
};

const hopgraph_layout_entry* hopgraph_layout_probe(size_t* n_out) {
  *n_out = sizeof(ENTRIES) / sizeof(ENTRIES[0]);
  return ENTRIES;
}
