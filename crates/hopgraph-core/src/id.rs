//! Physical ID widths (architecture §1.1, Integer width).
//!
//! Each bundle stores node IDs and edge IDs as u32 when the counts fit and u64 otherwise,
//! chosen at its first ingest. Kernels are generic over [`PhysicalId`], so one binary serves
//! both widths; [`with_id_width!`](crate::with_id_width) picks the instance at run time.

use std::fmt::Debug;
use std::hash::Hash;

/// The width of a bundle's node or edge physical IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IdWidth {
    /// 32-bit IDs: up to 2³² − 1 nodes or edges.
    U32,
    /// 64-bit IDs.
    U64,
}

impl IdWidth {
    /// The narrowest width that numbers `count` items as `0..count`.
    pub const fn for_count(count: u64) -> IdWidth {
        if count <= u32::MAX as u64 {
            IdWidth::U32
        } else {
            IdWidth::U64
        }
    }

    /// Bytes per ID.
    pub const fn bytes(self) -> usize {
        match self {
            IdWidth::U32 => 4,
            IdWidth::U64 => 8,
        }
    }

    /// The name used in specs and manifests: `u32` or `u64`.
    pub const fn as_str(self) -> &'static str {
        match self {
            IdWidth::U32 => "u32",
            IdWidth::U64 => "u64",
        }
    }
}

/// The node-ID and edge-ID widths of one bundle. They are chosen independently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IdWidths {
    /// Width of node physical IDs.
    pub node: IdWidth,
    /// Width of edge physical IDs.
    pub edge: IdWidth,
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for u32 {}
    impl Sealed for u64 {}
}

/// A physical ID of one width: `u32` or `u64`. Physical IDs are dense array indexes.
pub trait PhysicalId:
    sealed::Sealed + Copy + Ord + Hash + Debug + Default + Send + Sync + 'static
{
    /// The width this type implements.
    const WIDTH: IdWidth;
    /// The largest ID.
    const MAX: Self;

    /// The ID as `u64`; never loses information.
    fn to_u64(self) -> u64;

    /// The ID as an array index.
    fn to_usize(self) -> usize;

    /// The ID with this value, or `None` if it doesn't fit the width.
    fn from_u64(value: u64) -> Option<Self>;

    /// The ID with this value.
    ///
    /// # Panics
    ///
    /// In debug builds, if the value doesn't fit; release builds truncate. Callers guarantee
    /// the value fits, which holds for any index below the bundle's count of that ID kind.
    fn from_u64_unchecked(value: u64) -> Self;
}

impl PhysicalId for u32 {
    const WIDTH: IdWidth = IdWidth::U32;
    const MAX: u32 = u32::MAX;

    #[inline]
    fn to_u64(self) -> u64 {
        u64::from(self)
    }

    #[inline]
    fn to_usize(self) -> usize {
        self as usize
    }

    #[inline]
    fn from_u64(value: u64) -> Option<u32> {
        u32::try_from(value).ok()
    }

    #[inline]
    fn from_u64_unchecked(value: u64) -> u32 {
        debug_assert!(value <= u64::from(u32::MAX), "ID {value} exceeds u32");
        value as u32
    }
}

impl PhysicalId for u64 {
    const WIDTH: IdWidth = IdWidth::U64;
    const MAX: u64 = u64::MAX;

    #[inline]
    fn to_u64(self) -> u64 {
        self
    }

    #[inline]
    fn to_usize(self) -> usize {
        // lib.rs requires a 64-bit target.
        self as usize
    }

    #[inline]
    fn from_u64(value: u64) -> Option<u64> {
        Some(value)
    }

    #[inline]
    fn from_u64_unchecked(value: u64) -> u64 {
        value
    }
}

/// Runs `$body` with `$t` bound to the [`PhysicalId`] type of `$width`, compiling the body
/// once per width:
///
/// ```
/// use hopgraph_core::id::{IdWidth, PhysicalId};
/// use hopgraph_core::with_id_width;
///
/// fn bytes_for(width: IdWidth, count: usize) -> usize {
///     with_id_width!(width, T => count * std::mem::size_of::<T>())
/// }
/// assert_eq!(bytes_for(IdWidth::U32, 10), 40);
/// ```
#[macro_export]
macro_rules! with_id_width {
    ($width:expr, $t:ident => $body:expr) => {
        match $width {
            $crate::id::IdWidth::U32 => {
                type $t = u32;
                $body
            }
            $crate::id::IdWidth::U64 => {
                type $t = u64;
                $body
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_for_count_switches_after_u32_max() {
        assert_eq!(IdWidth::for_count(u64::from(u32::MAX)), IdWidth::U32);
        assert_eq!(IdWidth::for_count(u64::from(u32::MAX) + 1), IdWidth::U64);
    }

    fn largest<T: PhysicalId>(values: &[u64]) -> Option<T> {
        values
            .iter()
            .map(|&v| T::from_u64(v))
            .collect::<Option<Vec<T>>>()?
            .into_iter()
            .max()
    }

    #[test]
    fn generic_code_serves_both_widths() {
        let big = [1, u64::from(u32::MAX) + 1];
        assert_eq!(
            with_id_width!(IdWidth::U32, T => largest::<T>(&big).map(T::to_u64)),
            None
        );
        assert_eq!(
            with_id_width!(IdWidth::U64, T => largest::<T>(&big).map(T::to_u64)),
            Some(u64::from(u32::MAX) + 1)
        );
    }
}
