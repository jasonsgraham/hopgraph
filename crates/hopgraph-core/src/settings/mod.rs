//! The settings registry (specs/settings.md).
//!
//! One table, [`DEFINITIONS`], drives parsing, validation, listing, environment variable and
//! CLI flag names, and near-miss hints. A session's [`Settings`] keeps each source in its own
//! layer and resolves the effective value by precedence: per-call override, session value,
//! open argument, environment, default. Operations take an [`Effective`] snapshot when they
//! start, so a later change doesn't affect them.

mod value;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use crate::error::{Error, ErrorCode, Result, Warning, WarningCode};
use crate::simd::SimdTier;
use crate::system::SystemInfo;
use crate::text::nearest;
use value::{Context, Kind, Rejection, Value};

/// When a setting can be set (specs/settings.md, Settings).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Changeable {
    /// Only when the session opens.
    Open,
    /// At open, or at any time for the session.
    Session,
    /// As `Session`, and also overridden for a single call.
    Call,
}

impl Changeable {
    /// `open`, `session`, or `call`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Changeable::Open => "open",
            Changeable::Session => "session",
            Changeable::Call => "call",
        }
    }
}

/// How `io_mode` reads bundle and attached files ([decision 0008](../../../decisions/0008-io-mode.md)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IoMode {
    /// Map files, with access hints and positioned-read scans.
    Mmap,
}

/// Whether long operations render progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressMode {
    /// Render when the session is interactive.
    Auto,
    /// Always render.
    On,
    /// Never render.
    Off,
}

/// Converts a validated [`Value`] to a field of [`Effective`].
trait FromValue {
    fn from_value(value: &Value) -> Self;
}

impl FromValue for u64 {
    fn from_value(value: &Value) -> u64 {
        match value {
            Value::Size(v) => *v,
            _ => unreachable!("validated as a size"),
        }
    }
}

impl FromValue for usize {
    fn from_value(value: &Value) -> usize {
        match value {
            Value::Integer(v) => usize::try_from(*v).expect("validated as positive"),
            _ => unreachable!("validated as an integer"),
        }
    }
}

impl FromValue for bool {
    fn from_value(value: &Value) -> bool {
        match value {
            Value::Boolean(v) => *v,
            _ => unreachable!("validated as a boolean"),
        }
    }
}

impl FromValue for PathBuf {
    fn from_value(value: &Value) -> PathBuf {
        match value {
            Value::Path(v) => v.clone(),
            _ => unreachable!("validated as a path"),
        }
    }
}

impl FromValue for SimdTier {
    fn from_value(value: &Value) -> SimdTier {
        match value {
            Value::Tier(v) => *v,
            _ => unreachable!("validated as a tier"),
        }
    }
}

impl FromValue for IoMode {
    fn from_value(value: &Value) -> IoMode {
        match value {
            Value::Enum("mmap") => IoMode::Mmap,
            _ => unreachable!("validated as an io_mode"),
        }
    }
}

impl FromValue for ProgressMode {
    fn from_value(value: &Value) -> ProgressMode {
        match value {
            Value::Enum("auto") => ProgressMode::Auto,
            Value::Enum("on") => ProgressMode::On,
            Value::Enum("off") => ProgressMode::Off,
            _ => unreachable!("validated as a progress mode"),
        }
    }
}

/// One row of the settings table.
#[derive(Debug)]
pub struct Definition {
    /// Canonical lowercase snake_case name.
    pub name: &'static str,
    /// When it can be set.
    pub changeable: Changeable,
    /// One line, shown by listings.
    pub description: &'static str,
    kind: Kind,
}

/// Declares the settings table, the typed [`Effective`] snapshot, and the conversion between
/// them, from one list. A setting is added in the milestone it ships in (specs/settings.md).
macro_rules! settings_table {
    ($($field:ident: $ty:ty = $kind:expr, $changeable:ident, $description:literal;)+) => {
        /// Every setting of this version, in the order of the settings table.
        pub static DEFINITIONS: &[Definition] = &[
            $(Definition {
                name: stringify!($field),
                changeable: Changeable::$changeable,
                description: $description,
                kind: $kind,
            },)+
        ];

        /// The effective value of every setting at one moment, typed.
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub struct Effective {
            $(#[doc = $description] pub $field: $ty,)+
            /// The canonical text of every value, in table order, for name-based lookups.
            canonical: Box<[String]>,
        }

        impl Effective {
            fn from_values(values: &[Value]) -> Effective {
                let canonical = values.iter().map(Value::canonical).collect();
                let mut values = values.iter();
                Effective {
                    $($field: <$ty as FromValue>::from_value(values.next().expect("one value per setting")),)+
                    canonical,
                }
            }
        }
    };
}

settings_table! {
    memory_limit: u64 = Kind::Size { min: 64 << 20, percent: true }, Session,
        "Caps engine allocations; operations that can spill do so at the limit";
    threads: usize = Kind::Integer { min: 1, max: 4096 }, Call,
        "The most worker threads an operation runs at once";
    temp_directory: PathBuf = Kind::Directory, Session,
        "Where spill files and temporary databases go";
    io_mode: IoMode = Kind::Enum(&["mmap"]), Open,
        "How bundle and attached files are read";
    progress: ProgressMode = Kind::Enum(&["auto", "on", "off"]), Call,
        "Whether long operations render progress";
    sniff_strict: bool = Kind::Boolean, Call,
        "Whether a low-confidence sniffer guess fails the call";
    simd_tier: SimdTier = Kind::SimdTier, Session,
        "The SIMD kernel tier for plans and parsing";
}

/// Where an open argument came from, as errors name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin<'a> {
    /// An API argument (`connect(path, threads=4)`); errors don't name it.
    Argument,
    /// A CLI flag, such as `--io-mode`; errors name it.
    Flag(&'a str),
}

/// The source of an effective value, as listings report it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A session value.
    Session,
    /// An open argument or CLI flag.
    Open,
    /// A `HOPGRAPH_` environment variable.
    Environment,
    /// The default.
    Default,
}

impl Source {
    /// `session`, `open`, `environment`, or `default`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Source::Session => "session",
            Source::Open => "open",
            Source::Environment => "environment",
            Source::Default => "default",
        }
    }
}

/// One row of a settings listing (specs/settings.md, Listing).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Canonical name.
    pub name: &'static str,
    /// Effective value, in canonical form.
    pub value: String,
    /// The default, resolved for this session.
    pub default: String,
    /// Where the effective value came from.
    pub source: Source,
    /// When the setting can be set.
    pub changeable: Changeable,
    /// `HOPGRAPH_<NAME>`.
    pub environment_variable: String,
    /// One line.
    pub description: &'static str,
}

/// What a session's defaults and relative values are resolved against.
#[derive(Clone, Debug)]
pub struct SessionContext {
    /// Available memory and CPUs, measured when the session opens.
    pub system: SystemInfo,
    /// The default `temp_directory`: `<bundle>/tmp` for a read-write bundle, else
    /// `<os temp>/hopgraph`.
    pub default_temp_directory: PathBuf,
    /// The current directory, for relative paths.
    pub cwd: PathBuf,
    /// The home directory, for `~`.
    pub home: Option<PathBuf>,
}

impl SessionContext {
    /// The context of the running process. `read_write_bundle` is the bundle of a read-write
    /// session; read-only sessions and temporary databases pass `None`.
    pub fn probe(read_write_bundle: Option<&Path>) -> SessionContext {
        let system = SystemInfo::probe();
        let default_temp_directory = match read_write_bundle {
            Some(bundle) => bundle.join("tmp"),
            None => system.os_temp_dir.join("hopgraph"),
        };
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .filter(|h| !h.is_empty())
            .map(PathBuf::from);
        SessionContext {
            system,
            default_temp_directory,
            cwd: std::env::current_dir().unwrap_or_default(),
            home,
        }
    }

    fn value_context(&self) -> Context<'_> {
        Context {
            available_memory: self.system.available_memory,
            cwd: &self.cwd,
            home: self.home.as_deref(),
        }
    }
}

/// The settings of one session.
#[derive(Clone, Debug)]
pub struct Settings {
    context: SessionContext,
    defaults: Vec<Value>,
    environment: Vec<Option<Value>>,
    open: Vec<Option<Value>>,
    session: Vec<Option<Value>>,
}

impl Effective {
    /// The value of the setting `name` in canonical text form, as listings show it; `None` for
    /// a name that isn't a setting. Extensions read settings this way (specs/extension-abi.md,
    /// Host API).
    pub fn canonical(&self, name: &str) -> Option<&str> {
        let i = DEFINITIONS.iter().position(|d| d.name == name)?;
        Some(&self.canonical[i])
    }
}

/// The `HOPGRAPH_` variable of a setting.
pub fn environment_variable(name: &str) -> String {
    format!("HOPGRAPH_{}", name.to_ascii_uppercase())
}

/// Near-miss environment variables already warned about; the warning is once per process.
static WARNED_VARIABLES: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

impl Settings {
    /// Opens a session's settings from its open arguments (`(name, value, origin)`, from
    /// `connect` arguments or CLI flags) and the environment, read now. Every value is
    /// validated first; if any is invalid, the open fails with every invalid value in one
    /// error and nothing is applied.
    pub fn open<'a>(
        context: SessionContext,
        arguments: impl IntoIterator<Item = (&'a str, &'a str, Origin<'a>)>,
        environment: impl IntoIterator<Item = (String, String)>,
    ) -> Result<(Settings, Vec<Warning>)> {
        let n = DEFINITIONS.len();
        let defaults = DEFINITIONS
            .iter()
            .map(|d| default_value(d, &context))
            .collect();
        let mut settings = Settings {
            context,
            defaults,
            environment: vec![None; n],
            open: vec![None; n],
            session: vec![None; n],
        };
        let mut warnings = Vec::new();
        let mut errors = Vec::new();

        let mut environment: Vec<(String, String)> = environment
            .into_iter()
            .filter(|(k, _)| k.starts_with("HOPGRAPH_"))
            .collect();
        environment.sort();
        let variables: Vec<String> = DEFINITIONS
            .iter()
            .map(|d| environment_variable(d.name))
            .collect();
        for (variable, text) in &environment {
            match variables.iter().position(|v| v == variable) {
                // An empty variable counts as unset.
                Some(_) if text.is_empty() => {}
                Some(i) => match settings.parse(i, text, OriginName::Environment(variable)) {
                    Ok((value, warning)) => {
                        settings.environment[i] = Some(value);
                        warnings.extend(warning);
                    }
                    Err(e) => errors.push(e),
                },
                None => {
                    if let Some(suggestion) =
                        nearest(variable, variables.iter().map(String::as_str), 2)
                    {
                        let first = WARNED_VARIABLES
                            .lock()
                            .expect("not poisoned")
                            .insert(variable.clone());
                        if first {
                            warnings.push(Warning::new(
                                WarningCode::EnvironmentVariableUnknown,
                                format!(
                                    "environment variable {variable} isn't a HopGraph setting and is ignored. Did you mean {suggestion}?"
                                ),
                            ));
                        }
                    }
                }
            }
        }

        for (name, text, origin) in arguments {
            let i = match index_of(name) {
                Ok(i) => i,
                Err(e) => {
                    errors.push(e);
                    continue;
                }
            };
            let origin = match origin {
                Origin::Flag(flag) => OriginName::Flag(flag),
                Origin::Argument => OriginName::Unnamed,
            };
            match settings.parse(i, text, origin) {
                Ok((value, warning)) => {
                    settings.open[i] = Some(value);
                    warnings.extend(warning);
                }
                Err(e) => errors.push(e),
            }
        }

        match errors.len() {
            0 => Ok((settings, warnings)),
            1 => Err(errors.pop().expect("one error")),
            n => Err(Error::group(format!("{n} invalid settings"), errors)),
        }
    }

    /// Sets a session value. A rejected value leaves the previous one in place.
    pub fn set(&mut self, name: &str, text: &str) -> Result<Vec<Warning>> {
        let i = index_of(name)?;
        let definition = &DEFINITIONS[i];
        if definition.changeable == Changeable::Open {
            return Err(not_changeable(definition, text));
        }
        let (value, warning) = self.parse(i, text, OriginName::Unnamed)?;
        self.session[i] = Some(value);
        Ok(warning.into_iter().collect())
    }

    /// Drops a session value, so the open argument, environment, or default applies again.
    pub fn reset(&mut self, name: &str) -> Result<()> {
        let i = index_of(name)?;
        let definition = &DEFINITIONS[i];
        if definition.changeable == Changeable::Open {
            return Err(not_changeable(definition, &self.value(i).0.canonical()));
        }
        self.session[i] = None;
        Ok(())
    }

    /// The effective values now.
    pub fn effective(&self) -> Effective {
        let values: Vec<Value> = (0..DEFINITIONS.len())
            .map(|i| self.value(i).0.clone())
            .collect();
        Effective::from_values(&values)
    }

    /// The effective values for one call with per-call overrides, which must name **call**
    /// settings. The session's own values don't change.
    pub fn effective_with<'a>(
        &self,
        overrides: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<(Effective, Vec<Warning>)> {
        let mut values: Vec<Value> = (0..DEFINITIONS.len())
            .map(|i| self.value(i).0.clone())
            .collect();
        let mut warnings = Vec::new();
        for (name, text) in overrides {
            let i = index_of(name)?;
            let definition = &DEFINITIONS[i];
            if definition.changeable != Changeable::Call {
                return Err(Error::new(
                    ErrorCode::SettingNotChangeable,
                    format!(
                        "{} can't be overridden for one call. Set it for the session with db.set('{}', …) instead.",
                        definition.name, definition.name
                    ),
                )
                .with_detail("setting", definition.name));
            }
            let (value, warning) = self.parse(i, text, OriginName::Unnamed)?;
            values[i] = value;
            warnings.extend(warning);
        }
        Ok((Effective::from_values(&values), warnings))
    }

    /// One row per setting, in table order.
    pub fn list(&self) -> Vec<Row> {
        DEFINITIONS
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let (value, source) = self.value(i);
                Row {
                    name: d.name,
                    value: value.canonical(),
                    default: self.defaults[i].canonical(),
                    source,
                    changeable: d.changeable,
                    environment_variable: environment_variable(d.name),
                    description: d.description,
                }
            })
            .collect()
    }

    /// The context the session was opened with.
    pub fn context(&self) -> &SessionContext {
        &self.context
    }

    fn value(&self, i: usize) -> (&Value, Source) {
        if let Some(v) = &self.session[i] {
            (v, Source::Session)
        } else if let Some(v) = &self.open[i] {
            (v, Source::Open)
        } else if let Some(v) = &self.environment[i] {
            (v, Source::Environment)
        } else {
            (&self.defaults[i], Source::Default)
        }
    }

    /// Parses and validates one value, with its warning if any.
    fn parse(
        &self,
        i: usize,
        text: &str,
        origin: OriginName<'_>,
    ) -> Result<(Value, Option<Warning>)> {
        let definition = &DEFINITIONS[i];
        let name = definition.name;
        let from = origin.suffix();
        let value = definition
            .kind
            .parse(text, &self.context.value_context())
            .map_err(|rejection| {
                let code = match rejection {
                    Rejection::Invalid | Rejection::InvalidBecause(_) => {
                        ErrorCode::SettingInvalidValue
                    }
                    Rejection::BelowMinimum(..) | Rejection::AboveMaximum(..) => {
                        ErrorCode::SettingOutOfRange
                    }
                    Rejection::NotAvailable(_) => ErrorCode::SettingNotAvailable,
                };
                let message = match rejection {
                    Rejection::Invalid => format!(
                        "invalid value '{text}' for setting '{name}'{from}: expected {}.",
                        definition.kind.expectation()
                    ),
                    Rejection::InvalidBecause(reason) => {
                        format!("invalid value '{text}' for setting '{name}'{from}: {reason}.")
                    }
                    Rejection::BelowMinimum(value, min) => format!(
                        "{name} {}{from} is below the minimum of {}.",
                        value.canonical(),
                        min.canonical()
                    ),
                    Rejection::AboveMaximum(value, max) => format!(
                        "{name} {}{from} is above the maximum of {}.",
                        value.canonical(),
                        max.canonical()
                    ),
                    Rejection::NotAvailable(tier) => format!(
                        "{name} '{}' is not supported by this CPU (detected: {}). Choose {}.",
                        tier.as_str(),
                        SimdTier::detected().as_str(),
                        or_list(
                            &SimdTier::available()
                                .iter()
                                .map(|t| t.as_str())
                                .collect::<Vec<_>>()
                        )
                    ),
                };
                Error::new(code, message).with_detail("setting", name)
            })?;
        let system = &self.context.system;
        let warning = match &value {
            Value::Size(bytes) if name == "memory_limit" && *bytes > system.available_memory => {
                Some(Warning::new(
                    WarningCode::MemoryLimitAboveAvailable,
                    format!(
                        "memory_limit {} is above the {} of available memory; the operating system may swap or stop the process.",
                        value.canonical(),
                        Value::Size(system.available_memory).canonical()
                    ),
                ))
            }
            Value::Integer(n) if name == "threads" && *n as usize > system.available_cpus => {
                Some(Warning::new(
                    WarningCode::ThreadsAboveAvailable,
                    format!(
                        "threads {n} is above the {} available CPUs; extra threads share them.",
                        system.available_cpus
                    ),
                ))
            }
            _ => None,
        };
        Ok((value, warning))
    }
}

/// The source an error names: the environment variable or CLI flag, and nothing otherwise.
#[derive(Clone, Copy)]
enum OriginName<'a> {
    Environment(&'a str),
    Flag(&'a str),
    Unnamed,
}

impl OriginName<'_> {
    fn suffix(self) -> String {
        match self {
            OriginName::Environment(name) | OriginName::Flag(name) => format!(" (from {name})"),
            OriginName::Unnamed => String::new(),
        }
    }
}

/// The table index of a setting name, matched case-insensitively with `-` as `_`.
fn index_of(name: &str) -> Result<usize> {
    let normalized = name.trim().to_ascii_lowercase().replace('-', "_");
    DEFINITIONS
        .iter()
        .position(|d| d.name == normalized)
        .ok_or_else(|| {
            let hint = nearest(&normalized, DEFINITIONS.iter().map(|d| d.name), 3)
                .map(|s| format!(" Did you mean '{s}'?"))
                .unwrap_or_default();
            Error::new(
                ErrorCode::SettingUnknown,
                format!("unknown setting '{name}'.{hint} List settings with hopgraph.settings()."),
            )
            .with_detail("setting", name)
        })
}

fn not_changeable(definition: &Definition, text: &str) -> Error {
    let name = definition.name;
    Error::new(
        ErrorCode::SettingNotChangeable,
        format!(
            "{name} can only be set when the session opens. Reopen with hopgraph.connect(path, {name}='{text}') or set {}.",
            environment_variable(name)
        ),
    )
    .with_detail("setting", name)
}

fn default_value(definition: &Definition, context: &SessionContext) -> Value {
    match definition.name {
        "memory_limit" => Value::Size(context.system.available_memory / 4 * 3),
        "threads" => Value::Integer(context.system.available_cpus.clamp(1, 4096) as i64),
        "temp_directory" => Value::Path(context.default_temp_directory.clone()),
        "io_mode" => Value::Enum("mmap"),
        "progress" => Value::Enum("auto"),
        "sniff_strict" => Value::Boolean(true),
        "simd_tier" => Value::Tier(SimdTier::detected()),
        other => unreachable!("no default for {other}"),
    }
}

/// `a`, `a or b`, `a, b, or c`.
fn or_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [a, b] => format!("{a} or {b}"),
        [rest @ .., last] => format!("{}, or {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests;
