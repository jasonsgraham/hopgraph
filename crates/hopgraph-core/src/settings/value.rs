//! Setting value types: parsing text from any source and the canonical form
//! (specs/settings.md, Values).

use std::path::{Path, PathBuf};

use crate::simd::SimdTier;

/// The type and legal values of a setting.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Kind {
    /// Bytes, with units; `percent` also accepts a percentage of available memory.
    Size { min: u64, percent: bool },
    /// A decimal integer in `min..=max`.
    Integer { min: i64, max: i64 },
    /// One of the listed lowercase values.
    Enum(&'static [&'static str]),
    /// `true`/`false`, `on`/`off`, `1`/`0`.
    Boolean,
    /// A directory, created if missing, that must be writable.
    Directory,
    /// A SIMD tier at or below the detected one.
    SimdTier,
}

/// A parsed setting value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Value {
    Size(u64),
    Integer(i64),
    Enum(&'static str),
    Boolean(bool),
    Path(PathBuf),
    Tier(SimdTier),
}

impl Value {
    /// The canonical text form used by listings and errors.
    pub(crate) fn canonical(&self) -> String {
        match self {
            Value::Size(bytes) => canonical_size(*bytes),
            Value::Integer(v) => v.to_string(),
            Value::Enum(v) => (*v).to_owned(),
            Value::Boolean(v) => v.to_string(),
            Value::Path(p) => p.display().to_string(),
            Value::Tier(t) => t.as_str().to_owned(),
        }
    }
}

/// Why a text value was rejected.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Rejection {
    /// Doesn't parse as the type; the error says what was expected.
    Invalid,
    /// Doesn't parse, with a specific reason (a directory that can't be created).
    InvalidBecause(String),
    /// Parses, but is below the minimum.
    BelowMinimum(Value, Value),
    /// Parses, but is above the maximum.
    AboveMaximum(Value, Value),
    /// A legal tier this CPU can't run.
    NotAvailable(SimdTier),
}

/// What a source's value is resolved against.
pub(crate) struct Context<'a> {
    pub(crate) available_memory: u64,
    pub(crate) cwd: &'a Path,
    pub(crate) home: Option<&'a Path>,
}

impl Kind {
    /// What the error message says was expected.
    pub(crate) fn expectation(self) -> String {
        match self {
            Kind::Size { percent: true, .. } => "a size such as 8GB, 512 MiB, or 50%".to_owned(),
            Kind::Size { percent: false, .. } => "a size such as 8GB or 512 MiB".to_owned(),
            Kind::Integer { min, max } => format!("an integer from {min} to {max}"),
            Kind::Enum(values) => format!("one of {}", values.join(", ")),
            Kind::Boolean => "true or false".to_owned(),
            Kind::Directory => "a writable directory".to_owned(),
            Kind::SimdTier => format!(
                "one of {}",
                SimdTier::ALL
                    .iter()
                    .map(|t| t.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    /// Parses `text` and checks it against the legal values.
    pub(crate) fn parse(self, text: &str, cx: &Context<'_>) -> Result<Value, Rejection> {
        let text = text.trim();
        match self {
            Kind::Size { min, percent } => {
                let bytes = parse_size(text, percent.then_some(cx.available_memory))
                    .ok_or(Rejection::Invalid)?;
                if bytes < min {
                    return Err(Rejection::BelowMinimum(
                        Value::Size(bytes),
                        Value::Size(min),
                    ));
                }
                Ok(Value::Size(bytes))
            }
            Kind::Integer { min, max } => {
                let digits = text.strip_prefix('-').unwrap_or(text);
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(Rejection::Invalid);
                }
                // More digits than an i64 holds is out of range, not malformed.
                let v = text.parse::<i64>().unwrap_or(if text.starts_with('-') {
                    i64::MIN
                } else {
                    i64::MAX
                });
                if v < min {
                    Err(Rejection::BelowMinimum(
                        Value::Integer(v),
                        Value::Integer(min),
                    ))
                } else if v > max {
                    Err(Rejection::AboveMaximum(
                        Value::Integer(v),
                        Value::Integer(max),
                    ))
                } else {
                    Ok(Value::Integer(v))
                }
            }
            Kind::Enum(values) => values
                .iter()
                .find(|v| v.eq_ignore_ascii_case(text))
                .map(|v| Value::Enum(v))
                .ok_or(Rejection::Invalid),
            Kind::Boolean => match text.to_ascii_lowercase().as_str() {
                "true" | "on" | "1" => Ok(Value::Boolean(true)),
                "false" | "off" | "0" => Ok(Value::Boolean(false)),
                _ => Err(Rejection::Invalid),
            },
            Kind::Directory => writable_directory(text, cx).map(Value::Path),
            Kind::SimdTier => {
                let tier = SimdTier::parse(text).ok_or(Rejection::Invalid)?;
                if SimdTier::available().contains(&tier) {
                    Ok(Value::Tier(tier))
                } else {
                    Err(Rejection::NotAvailable(tier))
                }
            }
        }
    }
}

/// Units, largest first; at equal powers the binary unit comes first.
const UNITS: [(&str, u64); 9] = [
    ("TiB", 1 << 40),
    ("TB", 1_000_000_000_000),
    ("GiB", 1 << 30),
    ("GB", 1_000_000_000),
    ("MiB", 1 << 20),
    ("MB", 1_000_000),
    ("KiB", 1 << 10),
    ("KB", 1_000),
    ("B", 1),
];

/// Parses bytes (`123`), a number and a unit (`1.5 GiB`), or, with `available` given, a
/// percentage of it (`50%`). Fractional bytes round down. `None` if malformed or too large.
pub(crate) fn parse_size(text: &str, available: Option<u64>) -> Option<u64> {
    let (number, unit) = match text.find(|c: char| !(c.is_ascii_digit() || c == '.')) {
        Some(i) => (&text[..i], text[i..].trim_start()),
        None => (text, ""),
    };
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if whole.is_empty() && fraction.is_empty() || fraction.contains('.') || fraction.len() > 18 {
        return None;
    }
    let (multiplier, divisor): (u128, u128) = if unit == "%" {
        (u128::from(available?), 100)
    } else if unit.is_empty() {
        if !fraction.is_empty() {
            return None;
        }
        (1, 1)
    } else {
        let (_, size) = UNITS
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(unit))?;
        (u128::from(*size), 1)
    };
    let whole: u128 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let scale = 10u128.pow(fraction.len() as u32);
    let fraction: u128 = if fraction.is_empty() {
        0
    } else {
        fraction.parse().ok()?
    };
    let bytes = (whole.checked_mul(scale)? + fraction).checked_mul(multiplier)? / scale / divisor;
    u64::try_from(bytes).ok()
}

/// The value in the largest unit that represents it exactly: `12 GiB`, `500 MB`, `123457 B`.
pub(crate) fn canonical_size(bytes: u64) -> String {
    let (name, size) = UNITS
        .iter()
        .find(|&&(_, size)| bytes != 0 && bytes.is_multiple_of(size))
        .copied()
        .unwrap_or(("B", 1));
    format!("{} {name}", bytes / size)
}

/// Expands `~`, makes the path absolute against `cwd`, creates the directory if missing, and
/// checks that a file can be created in it.
fn writable_directory(text: &str, cx: &Context<'_>) -> Result<PathBuf, Rejection> {
    if text.is_empty() {
        return Err(Rejection::Invalid);
    }
    let expanded = match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            let home = cx.home.ok_or_else(|| {
                Rejection::InvalidBecause(
                    "the home directory is unknown, so '~' can't be expanded".into(),
                )
            })?;
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(text),
    };
    let path = if expanded.is_absolute() {
        expanded
    } else {
        cx.cwd.join(expanded)
    };
    std::fs::create_dir_all(&path)
        .map_err(|e| Rejection::InvalidBecause(format!("the directory can't be created ({e})")))?;
    let probe = path.join(format!(".hopgraph-write-test-{}", std::process::id()));
    std::fs::write(&probe, b"")
        .map_err(|e| Rejection::InvalidBecause(format!("the directory isn't writable ({e})")))?;
    let _ = std::fs::remove_file(&probe);
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_parse_with_every_unit_form() {
        let gib = 1u64 << 30;
        assert_eq!(parse_size("8GB", None), Some(8_000_000_000));
        assert_eq!(parse_size("8 gb", None), Some(8_000_000_000));
        assert_eq!(parse_size("512 MiB", None), Some(512 << 20));
        assert_eq!(parse_size("1.5GiB", None), Some(gib + gib / 2));
        assert_eq!(parse_size("123457", None), Some(123_457));
        assert_eq!(parse_size("0.3 KB", None), Some(300));
        assert_eq!(
            parse_size("1.0005 KB", None),
            Some(1000),
            "fractional bytes round down"
        );
        assert_eq!(parse_size("50%", Some(16 * gib)), Some(8 * gib));
        assert_eq!(
            parse_size("50%", None),
            None,
            "percentages only where allowed"
        );
        for bad in [
            "",
            "GB",
            "1.5",
            "8 GiBs",
            "1..2 GB",
            "-1 GB",
            "99999999999 TiB",
        ] {
            assert_eq!(parse_size(bad, None), None, "{bad:?}");
        }
    }

    #[test]
    fn canonical_sizes_use_the_largest_exact_unit() {
        assert_eq!(canonical_size(12 << 30), "12 GiB");
        assert_eq!(canonical_size(500_000_000), "500 MB");
        assert_eq!(canonical_size(8_000_000_000), "8 GB");
        assert_eq!(canonical_size(123_457), "123457 B");
        assert_eq!(canonical_size(0), "0 B");
    }
}
