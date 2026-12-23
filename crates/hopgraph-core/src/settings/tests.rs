//! The examples and rules of specs/settings.md, as tests.

use super::*;

const GIB: u64 = 1 << 30;

/// A 16 GiB, 8-CPU session on `/work/graph.hop`, as in the spec's listing example.
fn context(scratch: &Path) -> SessionContext {
    SessionContext {
        system: SystemInfo {
            available_memory: 16 * GIB,
            available_cpus: 8,
            os_temp_dir: scratch.into(),
        },
        default_temp_directory: PathBuf::from("/work/graph.hop/tmp"),
        cwd: scratch.into(),
        home: Some(scratch.join("home")),
    }
}

fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hopgraph-settings-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn open(args: &[(&str, &str)], environment: &[(&str, &str)]) -> Result<(Settings, Vec<Warning>)> {
    let dir = scratch("open");
    Settings::open(
        context(&dir),
        args.iter().map(|&(n, v)| (n, v, Origin::Argument)),
        env(environment),
    )
}

#[test]
fn python_example_resolves_each_source_by_precedence() {
    // os.environ["HOPGRAPH_THREADS"] = "6"; connect(path, memory_limit="8GB")
    let (mut s, warnings) = open(&[("memory_limit", "8GB")], &[("HOPGRAPH_THREADS", "6")]).unwrap();
    assert!(warnings.is_empty());
    assert_eq!(s.effective().memory_limit, 8_000_000_000);
    s.set("threads", "4").unwrap();
    let (call, _) = s.effective_with([("threads", "2")]).unwrap();
    assert_eq!(call.threads, 2, "per-call override");
    assert_eq!(
        s.effective().threads,
        4,
        "the override doesn't change the session value"
    );
    s.reset("threads").unwrap();
    assert_eq!(s.effective().threads, 6, "environment again");
    let err = s.set("io_mode", "mmap").unwrap_err();
    assert_eq!(err.code(), ErrorCode::SettingNotChangeable);
    assert_eq!(
        err.message(),
        "io_mode can only be set when the session opens. Reopen with hopgraph.connect(path, io_mode='mmap') or set HOPGRAPH_IO_MODE."
    );

    // The listing after the reset.
    let rows: Vec<(&str, String, String, &str, &str)> = s
        .list()
        .into_iter()
        .map(|r| {
            (
                r.name,
                r.value,
                r.default,
                r.source.as_str(),
                r.changeable.as_str(),
            )
        })
        .collect();
    let tier = SimdTier::detected().as_str().to_owned();
    let row = |n, v: &str, d: &str, s, c| (n, v.to_owned(), d.to_owned(), s, c);
    assert_eq!(
        rows,
        vec![
            row("memory_limit", "8 GB", "12 GiB", "open", "session"),
            row("threads", "6", "8", "environment", "call"),
            row(
                "temp_directory",
                "/work/graph.hop/tmp",
                "/work/graph.hop/tmp",
                "default",
                "session"
            ),
            row("io_mode", "mmap", "mmap", "default", "open"),
            row("progress", "auto", "auto", "default", "call"),
            row("sniff_strict", "true", "true", "default", "call"),
            row("simd_tier", &tier, &tier, "default", "session"),
        ]
    );
    assert_eq!(s.list()[1].environment_variable, "HOPGRAPH_THREADS");
}

#[test]
fn cli_example_reports_every_invalid_value_in_one_error() {
    // HOPGRAPH_THREADS=0 hopgraph graph.hop --io-mode fast
    let dir = scratch("cli");
    let err = Settings::open(
        context(&dir),
        [("io-mode", "fast", Origin::Flag("--io-mode"))],
        env(&[("HOPGRAPH_THREADS", "0")]),
    )
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        "2 invalid settings\n  threads 0 (from HOPGRAPH_THREADS) is below the minimum of 1.\n  invalid value 'fast' for setting 'io_mode' (from --io-mode): expected one of mmap."
    );
    assert_eq!(
        err.code(),
        ErrorCode::SettingOutOfRange,
        "the first invalid value's code"
    );
    assert_eq!(err.causes()[1].code(), ErrorCode::SettingInvalidValue);
}

#[test]
fn error_messages_follow_the_spec_templates() {
    let (mut s, _) = open(&[], &[]).unwrap();
    let message = |r: Result<Vec<Warning>>| r.unwrap_err().message().to_owned();
    assert_eq!(
        message(s.set("thread", "2")),
        "unknown setting 'thread'. Did you mean 'threads'? List settings with hopgraph.settings()."
    );
    assert_eq!(
        message(s.set("colour", "2")),
        "unknown setting 'colour'. List settings with hopgraph.settings()."
    );
    assert_eq!(
        message(s.set("memory_limit", "16 MiB")),
        "memory_limit 16 MiB is below the minimum of 64 MiB."
    );
    assert_eq!(
        message(s.set("threads", "eight")),
        "invalid value 'eight' for setting 'threads': expected an integer from 1 to 4096."
    );
    let err = open(&[], &[("HOPGRAPH_THREADS", "eight")]).unwrap_err();
    assert_eq!(
        err.message(),
        "invalid value 'eight' for setting 'threads' (from HOPGRAPH_THREADS): expected an integer from 1 to 4096."
    );
    assert_eq!(err.details(), [("setting".into(), "threads".to_owned())]);
    assert_eq!(
        message(s.set("threads", "4097")),
        "threads 4097 is above the maximum of 4096."
    );
    assert!(message(s.set("threads", "2.5")).contains("expected an integer"));
}

#[test]
fn unavailable_simd_tiers_name_the_detected_tier_and_the_choices() {
    let (mut s, _) = open(&[], &[]).unwrap();
    let missing = SimdTier::ALL
        .into_iter()
        .find(|t| !SimdTier::available().contains(t))
        .unwrap();
    let err = s.set("simd_tier", missing.as_str()).unwrap_err();
    assert_eq!(err.code(), ErrorCode::SettingNotAvailable);
    let choices = SimdTier::available()
        .iter()
        .map(|t| t.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        err.message(),
        format!(
            "simd_tier '{}' is not supported by this CPU (detected: {}). Choose {}.",
            missing.as_str(),
            SimdTier::detected().as_str(),
            or_list(&choices)
        )
    );
    s.set("simd_tier", "FALLBACK").unwrap();
    assert_eq!(s.effective().simd_tier, SimdTier::Fallback);
}

#[test]
fn values_parse_to_their_canonical_forms() {
    let (mut s, _) = open(&[], &[]).unwrap();
    s.set("memory-limit", "50%").unwrap();
    s.set("SNIFF_STRICT", "off").unwrap();
    s.set("progress", "On").unwrap();
    let e = s.effective();
    assert_eq!(
        e.memory_limit,
        8 * GIB,
        "a percentage resolves when it is set"
    );
    assert!(!e.sniff_strict);
    assert_eq!(e.progress, ProgressMode::On);
    let listed: Vec<String> = s.list().into_iter().map(|r| r.value).collect();
    assert_eq!(listed[0], "8 GiB");
    assert_eq!(listed[4], "on");
    assert_eq!(listed[5], "false");
}

#[test]
fn values_above_the_machine_warn_but_apply() {
    let (mut s, _) = open(&[], &[]).unwrap();
    let warnings = s.set("memory_limit", "32GiB").unwrap();
    assert_eq!(warnings[0].code(), WarningCode::MemoryLimitAboveAvailable);
    assert_eq!(s.effective().memory_limit, 32 * GIB);
    let warnings = s.set("threads", "16").unwrap();
    assert_eq!(warnings[0].code(), WarningCode::ThreadsAboveAvailable);
    assert_eq!(s.effective().threads, 16);
}

#[test]
fn a_rejected_value_keeps_the_previous_one() {
    let (mut s, _) = open(&[], &[]).unwrap();
    s.set("threads", "3").unwrap();
    assert!(s.set("threads", "0").is_err());
    assert_eq!(s.effective().threads, 3);
}

#[test]
fn per_call_overrides_are_for_call_settings_only() {
    let (s, _) = open(&[], &[]).unwrap();
    let err = s.effective_with([("memory_limit", "1GB")]).unwrap_err();
    assert_eq!(err.code(), ErrorCode::SettingNotChangeable);
    let (e, _) = s
        .effective_with([("sniff_strict", "false"), ("progress", "off")])
        .unwrap();
    assert!(!e.sniff_strict);
    assert_eq!(e.progress, ProgressMode::Off);
}

#[test]
fn environment_rules() {
    // Empty counts as unset; other HOPGRAPH_ variables are ignored, and a near miss warns once.
    let environment = [
        ("HOPGRAPH_THREADS", ""),
        ("HOPGRAPH_LIBRARY", "/x.so"),
        ("HOPGRAPH_THREDS", "4"),
    ];
    let (s, warnings) = open(&[], &environment).unwrap();
    assert_eq!(s.effective().threads, 8);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].code(), WarningCode::EnvironmentVariableUnknown);
    assert_eq!(
        warnings[0].message(),
        "environment variable HOPGRAPH_THREDS isn't a HopGraph setting and is ignored. Did you mean HOPGRAPH_THREADS?"
    );
    let (_, again) = open(&[], &environment).unwrap();
    assert!(again.is_empty(), "once per process");
    assert_eq!(s.list()[1].source, Source::Default);
}

#[test]
fn open_settings_can_only_be_reset_at_open() {
    let (mut s, _) = open(&[("io_mode", "MMAP")], &[]).unwrap();
    assert_eq!(s.effective().io_mode, IoMode::Mmap);
    assert_eq!(
        s.reset("io_mode").unwrap_err().code(),
        ErrorCode::SettingNotChangeable
    );
}

#[test]
fn temp_directory_expands_home_resolves_relative_paths_and_creates_the_directory() {
    let dir = scratch("temp");
    let (mut s, _) = Settings::open(context(&dir), [], []).unwrap();
    s.set("temp_directory", "~/spill").unwrap();
    assert_eq!(s.effective().temp_directory, dir.join("home").join("spill"));
    assert!(dir.join("home/spill").is_dir());
    s.set("temp_directory", "relative/spill").unwrap();
    assert_eq!(s.effective().temp_directory, dir.join("relative/spill"));
    std::fs::write(dir.join("a-file"), b"").unwrap();
    let err = s
        .set("temp_directory", dir.join("a-file").to_str().unwrap())
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::SettingInvalidValue);
    assert!(
        err.message().contains("the directory can't be created"),
        "{}",
        err.message()
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
