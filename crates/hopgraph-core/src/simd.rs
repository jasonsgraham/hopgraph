//! SIMD kernel tiers and CPU detection (specs/settings.md, `simd_tier`; architecture §3.3C).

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

    #[test]
    fn available_tiers_end_with_fallback_and_stay_on_one_architecture() {
        let tiers = SimdTier::available();
        assert_eq!(tiers.last(), Some(&SimdTier::Fallback));
        let neon = tiers.contains(&SimdTier::Neon);
        assert!(!neon || tiers.len() == 2, "{tiers:?}");
    }
}
