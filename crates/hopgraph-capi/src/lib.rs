//! The HopGraph C ABI (`libhopgraph_c`): the one engine facade that Python, the CLI, and the
//! web server all use (architecture §6.1).
//!
//! M0-02 exports a single symbol, [`hopgraph_version`], so the shared library has a stable
//! entry point that the Python skeleton (M0-04) and CI can load. The real ABI arrives in M1–M4.

use std::ffi::c_char;

/// NUL-terminated copy of [`hopgraph_core::VERSION`], embedded in the library image.
const VERSION_C: &str = concat!(env!("CARGO_PKG_VERSION"), "\0");

/// Returns the HopGraph version as a NUL-terminated UTF-8 string.
///
/// The pointer refers to static data: it is valid for the lifetime of the loaded library and
/// must not be freed by the caller.
#[unsafe(no_mangle)]
pub extern "C" fn hopgraph_version() -> *const c_char {
    VERSION_C.as_ptr().cast()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    #[test]
    fn version_is_a_valid_c_string_matching_core() {
        // SAFETY: `hopgraph_version` returns a pointer to a static, NUL-terminated string.
        let version = unsafe { CStr::from_ptr(hopgraph_version()) };
        assert_eq!(version.to_str().unwrap(), hopgraph_core::VERSION);
    }
}
