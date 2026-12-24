//! Prints this CPU's `simd_tier` values below the detected one, space-separated, for CI to
//! rerun the tests at each lower tier (specs/settings.md, `simd_tier`).

use hopgraph_core::simd::SimdTier;

fn main() {
    let lower: Vec<&str> = SimdTier::available()[1..]
        .iter()
        .map(|t| t.as_str())
        .collect();
    println!("{}", lower.join(" "));
}
