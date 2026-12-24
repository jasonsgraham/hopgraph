//! SIMD kernel tiers and CPU detection (specs/settings.md, `simd_tier`; architecture §3.3C).
//!
//! Kernels take the session's tier explicitly and dispatch on it once per call; a tier from
//! [`SimdTier::available`] (or a validated `simd_tier` setting) is always safe to run.
//!
//! Testing every tier: [`simd_tier_test!`](crate::simd_tier_test) turns one test body into a
//! test per tier, and `HOPGRAPH_SIMD_TIER` forces a lower ceiling, both for those tests
//! ([`test_tiers`]) and, through the `simd_tier` setting, for every session. CI reruns the
//! test suite at each lower tier of its runner.

use std::sync::LazyLock;

/// The tiers this CPU can run, highest first, probed once per process.
static AVAILABLE: LazyLock<Vec<SimdTier>> = LazyLock::new(|| {
    let detected = detect();
    let order: &[SimdTier] = match detected {
        SimdTier::Neon => &[SimdTier::Neon, SimdTier::Fallback],
        _ => &[
            SimdTier::Avx512,
            SimdTier::Avx2,
            SimdTier::Sse42,
            SimdTier::Fallback,
        ],
    };
    order
        .iter()
        .copied()
        .skip_while(|&t| t != detected)
        .collect()
});

/// A kernel tier. Each architecture's tiers are ordered; a session may use any tier at or
/// below the detected one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SimdTier {
    /// Portable code; every CPU.
    Fallback,
    /// x86-64: SSE4.2, POPCNT, PCLMULQDQ.
    Sse42,
    /// x86-64: AVX2, BMI1, BMI2, LZCNT, POPCNT, PCLMULQDQ.
    Avx2,
    /// x86-64: AVX-512 F, BW, VL, VBMI, VBMI2, VPOPCNTDQ, and VPCLMULQDQ.
    Avx512,
    /// arm64: Advanced SIMD (NEON) and PMULL.
    Neon,
}

impl SimdTier {
    /// Every tier, in the order of the settings table.
    pub const ALL: [SimdTier; 5] = [
        SimdTier::Avx512,
        SimdTier::Avx2,
        SimdTier::Sse42,
        SimdTier::Neon,
        SimdTier::Fallback,
    ];

    /// The setting value: `avx512`, `avx2`, `sse42`, `neon`, or `fallback`.
    pub const fn as_str(self) -> &'static str {
        match self {
            SimdTier::Fallback => "fallback",
            SimdTier::Sse42 => "sse42",
            SimdTier::Avx2 => "avx2",
            SimdTier::Avx512 => "avx512",
            SimdTier::Neon => "neon",
        }
    }

    /// The tier with this setting value, case-insensitively.
    pub fn parse(text: &str) -> Option<SimdTier> {
        SimdTier::ALL
            .into_iter()
            .find(|t| t.as_str().eq_ignore_ascii_case(text))
    }

    /// The tiers this CPU can run, highest first, ending with `fallback`.
    pub fn available() -> &'static [SimdTier] {
        &AVAILABLE
    }

    /// The highest tier this CPU supports, probed once per process.
    pub fn detected() -> SimdTier {
        SimdTier::available()[0]
    }
}

/// The tiers tier tests run, highest first: the available tiers at or below
/// `HOPGRAPH_SIMD_TIER` when it is set, else all of them.
///
/// # Panics
///
/// If `HOPGRAPH_SIMD_TIER` names no tier, or one this CPU can't run: a test run asked for a
/// tier it can't test.
pub fn test_tiers() -> &'static [SimdTier] {
    static TIERS: LazyLock<&'static [SimdTier]> = LazyLock::new(|| {
        let available = SimdTier::available();
        let Ok(text) = std::env::var("HOPGRAPH_SIMD_TIER") else {
            return available;
        };
        let tier = SimdTier::parse(&text)
            .unwrap_or_else(|| panic!("HOPGRAPH_SIMD_TIER={text} names no simd_tier"));
        let at = available
            .iter()
            .position(|&t| t == tier)
            .unwrap_or_else(|| {
                panic!("HOPGRAPH_SIMD_TIER={text}, but this CPU runs only {available:?}")
            });
        &available[at..]
    });
    &TIERS
}

#[doc(hidden)]
pub fn __run_tier_test(tier: SimdTier, test: impl FnOnce(SimdTier)) {
    if test_tiers().contains(&tier) {
        test(tier);
    } else {
        eprintln!(
            "skipped: simd_tier {} is not tested on this runner",
            tier.as_str()
        );
    }
}

/// Defines one test per tier of the target architecture, named after the tier, each running
/// `body` with that tier when it is in [`test_tiers`] and skipping otherwise.
///
/// ```
/// hopgraph_core::simd_tier_test! {
///     fn parses_the_same(tier) {
///         assert!(hopgraph_core::simd::SimdTier::available().contains(&tier));
///     }
/// }
/// ```
///
/// expands to a module `parses_the_same` with tests `fallback` and, on x86-64, `sse42`,
/// `avx2`, `avx512`, or, on arm64, `neon`.
#[macro_export]
macro_rules! simd_tier_test {
    ($(#[$meta:meta])* fn $name:ident($tier:ident) $body:block) => {
        $(#[$meta])*
        mod $name {
            #[allow(unused_imports)]
            use super::*;

            fn body($tier: $crate::simd::SimdTier) $body

            #[test]
            fn fallback() {
                $crate::simd::__run_tier_test($crate::simd::SimdTier::Fallback, body);
            }
            #[cfg(target_arch = "x86_64")]
            #[test]
            fn sse42() {
                $crate::simd::__run_tier_test($crate::simd::SimdTier::Sse42, body);
            }
            #[cfg(target_arch = "x86_64")]
            #[test]
            fn avx2() {
                $crate::simd::__run_tier_test($crate::simd::SimdTier::Avx2, body);
            }
            #[cfg(target_arch = "x86_64")]
            #[test]
            fn avx512() {
                $crate::simd::__run_tier_test($crate::simd::SimdTier::Avx512, body);
            }
            #[cfg(target_arch = "aarch64")]
            #[test]
            fn neon() {
                $crate::simd::__run_tier_test($crate::simd::SimdTier::Neon, body);
            }
        }
    };
}

#[cfg(target_arch = "x86_64")]
fn detect() -> SimdTier {
    use std::arch::is_x86_feature_detected as has;
    if has!("avx512f")
        && has!("avx512bw")
        && has!("avx512vl")
        && has!("avx512vbmi")
        && has!("avx512vbmi2")
        && has!("avx512vpopcntdq")
        && has!("vpclmulqdq")
        && has!("avx2")
        && has!("bmi1")
        && has!("bmi2")
        && has!("lzcnt")
        && has!("popcnt")
        && has!("pclmulqdq")
    {
        SimdTier::Avx512
    } else if has!("avx2")
        && has!("bmi1")
        && has!("bmi2")
        && has!("lzcnt")
        && has!("popcnt")
        && has!("pclmulqdq")
    {
        SimdTier::Avx2
    } else if has!("sse4.2") && has!("popcnt") && has!("pclmulqdq") {
        SimdTier::Sse42
    } else {
        SimdTier::Fallback
    }
}

#[cfg(target_arch = "aarch64")]
fn detect() -> SimdTier {
    use std::arch::is_aarch64_feature_detected as has;
    if has!("neon") && has!("aes") {
        SimdTier::Neon
    } else {
        SimdTier::Fallback
    }
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
fn detect() -> SimdTier {
    SimdTier::Fallback
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The XOR popcount of two bitsets, compiled with each tier's features: running a tier's
    /// copy proves detection is truthful, since a missing feature would fault.
    fn xor_popcount(tier: SimdTier, a: &[u64], b: &[u64]) -> u64 {
        fn portable(a: &[u64], b: &[u64]) -> u64 {
            a.iter()
                .zip(b)
                .map(|(x, y)| u64::from((x ^ y).count_ones()))
                .sum()
        }
        #[cfg(target_arch = "x86_64")]
        #[target_feature(enable = "sse4.2,popcnt,pclmulqdq")]
        fn sse42(a: &[u64], b: &[u64]) -> u64 {
            portable(a, b)
        }
        #[cfg(target_arch = "x86_64")]
        #[target_feature(enable = "avx2,bmi1,bmi2,lzcnt,popcnt,pclmulqdq")]
        fn avx2(a: &[u64], b: &[u64]) -> u64 {
            portable(a, b)
        }
        #[cfg(target_arch = "x86_64")]
        #[target_feature(
            enable = "avx512f,avx512bw,avx512vl,avx512vbmi,avx512vbmi2,avx512vpopcntdq,vpclmulqdq,avx2,bmi1,bmi2,lzcnt,popcnt,pclmulqdq"
        )]
        fn avx512(a: &[u64], b: &[u64]) -> u64 {
            portable(a, b)
        }
        #[cfg(target_arch = "aarch64")]
        #[target_feature(enable = "neon,aes")]
        fn neon(a: &[u64], b: &[u64]) -> u64 {
            portable(a, b)
        }
        assert!(SimdTier::available().contains(&tier));
        match tier {
            SimdTier::Fallback => portable(a, b),
            // SAFETY: the tier is available, so the CPU has its features.
            #[cfg(target_arch = "x86_64")]
            SimdTier::Sse42 => unsafe { sse42(a, b) },
            // SAFETY: the tier is available, so the CPU has its features.
            #[cfg(target_arch = "x86_64")]
            SimdTier::Avx2 => unsafe { avx2(a, b) },
            // SAFETY: the tier is available, so the CPU has its features.
            #[cfg(target_arch = "x86_64")]
            SimdTier::Avx512 => unsafe { avx512(a, b) },
            // SAFETY: the tier is available, so the CPU has its features.
            #[cfg(target_arch = "aarch64")]
            SimdTier::Neon => unsafe { neon(a, b) },
            #[allow(unreachable_patterns)]
            other => unreachable!("{other:?} is not a tier of this architecture"),
        }
    }

    crate::simd_tier_test! {
        fn each_tier_runs_its_own_code(tier) {
            let a: Vec<u64> = (0..1000u64).map(|i| i.wrapping_mul(0x9E37_79B9_7F4A_7C15)).collect();
            let b: Vec<u64> = (0..1000u64).map(|i| i.rotate_left(17) ^ 0xDEAD_BEEF).collect();
            let expected: u64 = a.iter().zip(&b).map(|(x, y)| u64::from((x ^ y).count_ones())).sum();
            assert_eq!(xor_popcount(tier, &a, &b), expected);
        }
    }

    #[test]
    fn test_tiers_start_at_the_forced_ceiling() {
        let tiers = test_tiers();
        let available = SimdTier::available();
        assert!(available.ends_with(tiers), "{tiers:?} within {available:?}");
        match std::env::var("HOPGRAPH_SIMD_TIER") {
            Ok(forced) => assert_eq!(tiers[0].as_str(), forced.to_ascii_lowercase()),
            Err(_) => assert_eq!(tiers, available),
        }
    }

    #[test]
    fn available_tiers_end_with_fallback_and_stay_on_one_architecture() {
        let tiers = SimdTier::available();
        assert_eq!(tiers.last(), Some(&SimdTier::Fallback));
        let neon = tiers.contains(&SimdTier::Neon);
        assert!(!neon || tiers.len() == 2, "{tiers:?}");
    }
}
