//! M0-25 spike: remote reads through four client stacks. See README.md.
//!
//!     remote-spike check [--clients a,b] [--cases a,b]   # every available case, one JSON line each
//!     remote-spike case --client C --spec JSON           # one case (what `check` runs per child)
//!     remote-spike op --client C head|range|list URL [START END]
//!     remote-spike azure-sas [--account]                 # a read/list SAS for the Azurite container
//!                                                        # (--account: an account SAS, all permissions)
//!     remote-spike seed-azure DIR                        # upload DIR's files to Azurite (object_store)
//!
//! Cases come from the environment: `corpus/serve` (HOPGRAPH_TEST_HTTP*, HOPGRAPH_TEST_S3, AWS_*),
//! the `emulators` script (REMOTE_TEST_GCS, REMOTE_TEST_AZURE), and the public cases when
//! REMOTE_TEST_PUBLIC=1. Each case runs in a child process with its own environment; for local
//! endpoints the child puts a counting proxy in front, so bytes fetched are measured.

use remote_spike::proxy::Proxy;
use remote_spike::{Result, clients, env};
use serde_json::{Value, json};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

/// The fixture every local case reads, and the prefix it lists.
const OBJECT: &str = "columnar/parquet/people.parquet";
const PREFIX: &str = "files/glob-recursive/data/";
const LOCAL_FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../corpus/fixtures/columnar/parquet/people.parquet"
);
/// Objects under PREFIX in the fixtures.
const PREFIX_COUNT: usize = 2;
/// The Azurite development account's published key, not a secret.
pub const AZURITE_KEY: &str =
    "Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw==";

struct Case {
    name: &'static str,
    /// Object and list URLs; `{base}` is replaced with the (proxied) endpoint.
    object: String,
    list: String,
    /// The upstream `host:port` to proxy, and the variable naming the endpoint, if local.
    proxy: Option<(String, &'static str, String)>,
    set: Vec<(&'static str, String)>,
    unset: Vec<&'static str>,
    /// Local fixture to compare with, else checks only lengths (and `PAR1` for Parquet).
    local: bool,
    expect_list: Option<usize>,
}

const CREDS: [&str; 12] = [
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_PROFILE",
    "AWS_SHARED_CREDENTIALS_FILE",
    "AWS_ENDPOINT_URL",
    "REMOTE_HTTP_BEARER",
    "REMOTE_HTTP_USER",
    "REMOTE_HTTP_PASSWORD",
    "AZURE_STORAGE_ACCOUNT_KEY",
    "AZURE_STORAGE_SAS_TOKEN",
    "STORAGE_EMULATOR_HOST",
];

fn host_port(url: &str) -> String {
    url.split_once("://")
        .map_or(url, |(_, r)| r)
        .split('/')
        .next()
        .unwrap_or("")
        .to_string()
}

fn cases() -> Vec<Case> {
    let mut v = Vec::new();
    let all_unset = || CREDS.to_vec();
    if let Some(h) = env("HOPGRAPH_TEST_HTTP") {
        let hp = host_port(&h);
        let http = |name, path: &str, set: Vec<(&'static str, String)>| Case {
            name,
            object: format!("{{base}}{path}/{OBJECT}"),
            list: format!("{{base}}{path}/{PREFIX}"),
            proxy: Some((hp.clone(), "", "http://{proxy}".into())),
            set,
            unset: all_unset(),
            local: true,
            expect_list: None,
        };
        v.push(http("http-anonymous", "", vec![]));
        let tok = env("HOPGRAPH_TEST_HTTP_TOKEN").unwrap_or_default();
        v.push(http(
            "http-bearer",
            "/private",
            vec![("REMOTE_HTTP_BEARER", tok)],
        ));
        let (u, p) = (
            env("HOPGRAPH_TEST_HTTP_USER").unwrap_or_default(),
            env("HOPGRAPH_TEST_HTTP_PASSWORD").unwrap_or_default(),
        );
        v.push(http(
            "http-basic",
            "/private",
            vec![("REMOTE_HTTP_USER", u), ("REMOTE_HTTP_PASSWORD", p)],
        ));
        v.push(http(
            "http-private-without-credentials (must fail)",
            "/private",
            vec![],
        ));
    }
    if let (Some(e), Some(k), Some(s)) = (
        env("AWS_ENDPOINT_URL"),
        env("AWS_ACCESS_KEY_ID"),
        env("AWS_SECRET_ACCESS_KEY"),
    ) {
        let base = |name, set: Vec<(&'static str, String)>| Case {
            name,
            object: format!("s3://corpus/{OBJECT}"),
            list: format!("s3://corpus/{PREFIX}"),
            proxy: Some((host_port(&e), "AWS_ENDPOINT_URL", "http://{proxy}".into())),
            set,
            unset: all_unset(),
            local: true,
            expect_list: Some(PREFIX_COUNT),
        };
        let region = env("AWS_REGION").unwrap_or("us-east-1".into());
        v.push(base(
            "s3-env-keys",
            vec![
                ("AWS_ACCESS_KEY_ID", k.clone()),
                ("AWS_SECRET_ACCESS_KEY", s.clone()),
                ("AWS_REGION", region.clone()),
                ("AWS_ALLOW_HTTP", "true".into()),
                ("AWS_EC2_METADATA_DISABLED", "true".into()),
            ],
        ));
        let file = std::env::temp_dir().join("remote-spike-aws-credentials");
        let _ = std::fs::write(
            &file,
            format!("[hopgraph]\naws_access_key_id = {k}\naws_secret_access_key = {s}\n"),
        );
        v.push(base(
            "s3-profile-file",
            vec![
                ("AWS_SHARED_CREDENTIALS_FILE", file.display().to_string()),
                ("AWS_PROFILE", "hopgraph".into()),
                ("AWS_CONFIG_FILE", "/dev/null".into()),
                ("AWS_REGION", region),
                ("AWS_ALLOW_HTTP", "true".into()),
                ("AWS_EC2_METADATA_DISABLED", "true".into()),
            ],
        ));
    }
    if let Some(g) = env("REMOTE_TEST_GCS") {
        v.push(Case {
            name: "gcs-emulator",
            object: format!("gs://corpus/{OBJECT}"),
            list: format!("gs://corpus/{PREFIX}"),
            proxy: Some((
                host_port(&g),
                "STORAGE_EMULATOR_HOST",
                "http://{proxy}".into(),
            )),
            // object_store reads the emulator from a service-account file (`gcs_base_url`).
            set: vec![("GOOGLE_SERVICE_ACCOUNT", "{gcs_service_account}".into())],
            unset: all_unset(),
            local: true,
            expect_list: Some(PREFIX_COUNT),
        });
    }
    if let Some(a) = env("REMOTE_TEST_AZURE") {
        let az = |name, set: Vec<(&'static str, String)>| Case {
            name,
            object: format!("az://corpus/{OBJECT}"),
            list: format!("az://corpus/{PREFIX}"),
            proxy: Some((
                host_port(&a),
                "AZURE_STORAGE_ENDPOINT",
                "http://{proxy}/devstoreaccount1".into(),
            )),
            set,
            unset: all_unset(),
            local: true,
            expect_list: Some(PREFIX_COUNT),
        };
        v.push(az(
            "azure-account-key",
            vec![
                ("AZURE_STORAGE_ACCOUNT_NAME", "devstoreaccount1".into()),
                ("AZURE_STORAGE_ACCOUNT_KEY", AZURITE_KEY.into()),
            ],
        ));
        v.push(az(
            "azure-sas",
            vec![
                ("AZURE_STORAGE_ACCOUNT_NAME", "devstoreaccount1".into()),
                ("AZURE_STORAGE_SAS_TOKEN", azure_sas()),
            ],
        ));
    }
    if env("REMOTE_TEST_PUBLIC").is_some() {
        let public = |name, object: &str, list: &str, set: Vec<(&'static str, String)>| Case {
            name,
            object: object.into(),
            list: list.into(),
            proxy: None,
            set,
            unset: all_unset(),
            local: false,
            expect_list: None,
        };
        let anon = ("REMOTE_ANONYMOUS", "true".to_string());
        v.push(public(
            "public-https",
            "https://snap.stanford.edu/data/email-Eu-core.txt.gz",
            "https://snap.stanford.edu/data/",
            vec![],
        ));
        v.push(public(
            "public-s3-anonymous",
            "s3://noaa-ghcn-pds/csv/by_year/1763.csv",
            "s3://noaa-ghcn-pds/csv/by_year/",
            vec![
                anon.clone(),
                ("AWS_REGION", "us-east-1".into()),
                ("AWS_EC2_METADATA_DISABLED", "true".into()),
            ],
        ));
        // A key prefix that isn't a directory: what a glob such as `by_year/176*.csv` lists.
        v.push(public(
            "public-s3-key-prefix",
            "s3://noaa-ghcn-pds/csv/by_year/1763.csv",
            "s3://noaa-ghcn-pds/csv/by_year/176",
            vec![
                anon.clone(),
                ("AWS_REGION", "us-east-1".into()),
                ("AWS_EC2_METADATA_DISABLED", "true".into()),
            ],
        ));
        v.push(public("public-gcs-anonymous", "gs://gcp-public-data-landsat/index.csv.gz",
            "gs://gcp-public-data-landsat/LC08/01/044/034/LC08_L1GT_044034_20130330_20170310_01_T2/", vec![anon.clone()]));
        v.push(public(
            "public-azure-anonymous",
            "az://nyctlc/yellow/puYear=2019/puMonth=1/_committed_8898858832658823408",
            "az://nyctlc/yellow/puYear=2019/puMonth=1/",
            vec![
                anon.clone(),
                ("AZURE_STORAGE_ACCOUNT_NAME", "azureopendatastorage".into()),
            ],
        ));
        v.push(public(
            "public-hf-anonymous",
            "hf://datasets/stanfordnlp/imdb/plain_text/test-00000-of-00001.parquet",
            "hf://datasets/stanfordnlp/imdb/plain_text/",
            vec![anon],
        ));
    }
    v
}

/// A container SAS for Azurite (read, list), signed with the published development key.
fn azure_sas() -> String {
    use hmac::{Hmac, Mac};
    let (sv, sp, sr, se) = ("2021-08-06", "rl", "c", "2099-01-01T00:00:00Z");
    let resource = "/blob/devstoreaccount1/corpus";
    // Service SAS string-to-sign, version 2020-12-06 and later.
    let to_sign = format!("{sp}\n\n{se}\n{resource}\n\n\nhttps,http\n{sv}\n{sr}\n\n\n\n\n\n\n");
    let key = decode_b64(AZURITE_KEY);
    let mut m = Hmac::<sha2::Sha256>::new_from_slice(&key).expect("any key length");
    m.update(to_sign.as_bytes());
    let sig = remote_spike::base64_std(&m.finalize().into_bytes());
    let enc: String = sig
        .bytes()
        .map(|b| match b {
            b'+' => "%2B".into(),
            b'/' => "%2F".into(),
            b'=' => "%3D".into(),
            _ => (b as char).to_string(),
        })
        .collect();
    format!(
        "sv={sv}&spr=https,http&se={}&sr={sr}&sp={sp}&sig={enc}",
        se.replace(':', "%3A")
    )
}

/// An account SAS for Azurite with every permission: for creating the container.
fn azure_account_sas() -> String {
    use hmac::{Hmac, Mac};
    let (sv, sp, ss, srt, se) = ("2021-08-06", "rwdlac", "b", "sco", "2099-01-01T00:00:00Z");
    let to_sign = format!("devstoreaccount1\n{sp}\n{ss}\n{srt}\n\n{se}\n\nhttps,http\n{sv}\n\n");
    let mut m =
        Hmac::<sha2::Sha256>::new_from_slice(&decode_b64(AZURITE_KEY)).expect("any key length");
    m.update(to_sign.as_bytes());
    let sig = remote_spike::base64_std(&m.finalize().into_bytes());
    let enc: String = sig
        .bytes()
        .map(|b| match b {
            b'+' => "%2B".into(),
            b'/' => "%2F".into(),
            b'=' => "%3D".into(),
            _ => (b as char).to_string(),
        })
        .collect();
    format!(
        "sv={sv}&ss={ss}&srt={srt}&sp={sp}&se={}&spr=https,http&sig={enc}",
        se.replace(':', "%3A")
    )
}

fn decode_b64(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|&c| c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            _ => 63,
        };
        acc = acc << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

fn client(name: &str) -> Result<Box<dyn remote_spike::Remote>> {
    let (_, make) = clients()
        .into_iter()
        .find(|(n, _)| *n == name)
        .ok_or_else(|| format!("client {name}: not in this build"))?;
    make()
}

impl Case {
    /// What the child process needs: everything but the environment, which it inherits.
    fn spec(&self) -> Value {
        json!({
            "name": self.name, "object": self.object, "list": self.list, "proxy": self.proxy,
            "local": self.local, "expect_list": self.expect_list,
        })
    }
}

/// Runs one case in this process: its environment is already set by the parent.
fn run_case(client_name: &str, spec: &str) -> Result<Value> {
    let spec: Value = serde_json::from_str(spec)?;
    let case_name = spec["name"].as_str().unwrap_or("");
    let s = |k: &str| spec[k].as_str().unwrap_or("").to_string();
    let local_case = spec["local"].as_bool().unwrap_or(false);
    let expect_list = spec["expect_list"].as_u64().map(|n| n as usize);
    let proxy_spec = spec["proxy"].as_array().map(|a| {
        let g = |i: usize| a[i].as_str().unwrap_or("").to_string();
        (g(0), g(1), g(2))
    });
    let proxy = match &proxy_spec {
        Some((upstream, var, base)) => {
            let p = Proxy::start(upstream)?;
            let b = base.replace("{proxy}", &format!("127.0.0.1:{}", p.port));
            if !var.is_empty() {
                // SAFETY: only this thread runs that reads the environment; the proxy threads
                // never do, and no client exists yet.
                unsafe { std::env::set_var(var, &b) };
            }
            // object_store finds the GCS emulator through its service-account file: point that
            // at the proxy too.
            if var == "STORAGE_EMULATOR_HOST"
                && let Some(sa) = env("GOOGLE_SERVICE_ACCOUNT")
            {
                std::fs::write(&sa, json!({ "gcs_base_url": b, "disable_oauth": true, "client_email": "", "private_key": "", "private_key_id": "" }).to_string())?;
            }
            Some((p, b))
        }
        None => None,
    };
    let base = proxy.as_ref().map(|(_, b)| b.clone()).unwrap_or_default();
    let (object, list) = (
        s("object").replace("{base}", &base),
        s("list").replace("{base}", &base),
    );
    let c = client(client_name)?;
    let bytes = || proxy.as_ref().map(|(p, _)| p.bytes());
    let mut out = json!({ "client": client_name, "case": case_name, "object": object });
    let local = local_case.then(|| std::fs::read(LOCAL_FILE)).transpose()?;

    let t = Instant::now();
    let b0 = bytes();
    let size = c.head(&object);
    out["head"] = match &size {
        Ok(n) => json!({ "ok": local.as_ref().is_none_or(|l| l.len() as u64 == *n), "size": n }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    };
    out["head"]["ms"] = json!(t.elapsed().as_secs_f64() * 1e3);
    out["head"]["bytes_down"] = json!(bytes().zip(b0).map(|(a, b)| a - b));

    if let Ok(&n) = size.as_ref() {
        // The last 8 bytes: the Parquet footer length and magic.
        let r = n.saturating_sub(8)..n;
        let b0 = bytes();
        let t = Instant::now();
        let got = c.get_range(&object, r.clone());
        out["range"] = match &got {
            Ok(g) => {
                let ok = match &local {
                    Some(l) => g[..] == l[r.start as usize..r.end as usize],
                    None => g.len() == 8 && (!object.ends_with(".parquet") || g.ends_with(b"PAR1")),
                };
                json!({ "ok": ok, "len": g.len() })
            }
            Err(e) => json!({ "ok": false, "error": e.to_string() }),
        };
        out["range"]["ms"] = json!(t.elapsed().as_secs_f64() * 1e3);
        out["range"]["bytes_down"] = json!(bytes().zip(b0).map(|(a, b)| a - b));
        if local.is_some() {
            let b0 = bytes();
            let whole = c.get_range(&object, 0..n);
            out["whole"] = json!({ "ok": whole.ok() == local, "bytes_down": bytes().zip(b0).map(|(a, b)| a - b) });
            // A range past the end: the server clips it (206 with fewer bytes) or refuses it.
            let past = c.get_range(&object, n - 4..n + 100);
            out["past_end"] = match past {
                Ok(g) => json!({ "ok": true, "len": g.len() }),
                Err(e) => json!({ "ok": false, "error": e.to_string() }),
            };
        }
    }

    // A list that hangs (the GCS SDK lists over gRPC, which the emulator doesn't serve) must not
    // lose the rest: a watchdog prints what there is.
    let partial = std::sync::Arc::new(std::sync::Mutex::new(out.clone()));
    {
        let partial = partial.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(30));
            let mut v = partial.lock().unwrap().clone();
            v["list"] = json!({ "ok": false, "error": "no answer within 30 s" });
            println!("{v}");
            std::process::exit(0);
        });
    }
    let b0 = bytes();
    let t = Instant::now();
    out["list"] = match c.list(&list) {
        Ok(items) => json!({
            "ok": expect_list.is_none_or(|n| items.len() == n) && !items.is_empty(),
            "count": items.len(),
            "first": items.first().map(|(u, s)| json!([u, s])),
        }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    };
    out["list"]["ms"] = json!(t.elapsed().as_secs_f64() * 1e3);
    out["list"]["bytes_down"] = json!(bytes().zip(b0).map(|(a, b)| a - b));
    Ok(out)
}

fn check(only_clients: Option<&str>, only_cases: Option<&str>) -> Result<()> {
    let me = std::env::current_exe()?;
    let sa = std::env::temp_dir().join("remote-spike-gcs-service-account.json");
    for case in cases() {
        if only_cases.is_some_and(|o| !o.split(',').any(|c| case.name.starts_with(c))) {
            continue;
        }
        for (name, _) in clients() {
            if only_clients.is_some_and(|o| !o.split(',').any(|c| c == name)) {
                continue;
            }
            let mut cmd = Command::new(&me);
            cmd.args(["case", "--client", name, "--spec", &case.spec().to_string()]);
            for k in &case.unset {
                cmd.env_remove(k);
            }
            for (k, v) in &case.set {
                if v == "{gcs_service_account}" {
                    // object_store's emulator hook: a service-account file with `gcs_base_url`.
                    let g = env("REMOTE_TEST_GCS").unwrap_or_default();
                    std::fs::write(&sa, json!({ "gcs_base_url": g, "disable_oauth": true, "client_email": "", "private_key": "", "private_key_id": "" }).to_string())?;
                    cmd.env(k, &sa);
                } else {
                    cmd.env(k, v);
                }
            }
            let t = Instant::now();
            let mut child = cmd
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()?;
            let deadline = Duration::from_secs(120);
            let status = loop {
                if let Some(s) = child.try_wait()? {
                    break Some(s);
                }
                if t.elapsed() > deadline {
                    let _ = child.kill();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            let o = child.wait_with_output()?;
            let line = String::from_utf8_lossy(&o.stdout).trim().to_string();
            match (status, serde_json::from_str::<Value>(&line)) {
                (Some(_), Ok(v)) => println!("{v}"),
                _ => println!(
                    "{}",
                    json!({
                        "client": name, "case": case.name, "failed": true, "timeout": status.is_none(),
                        "stderr": String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or(""),
                    })
                ),
            }
        }
    }
    Ok(())
}

fn arg<'a>(a: &'a [String], k: &str) -> Option<&'a str> {
    a.iter()
        .position(|x| x == k)
        .and_then(|i| a.get(i + 1))
        .map(String::as_str)
}

#[cfg(feature = "objstore")]
fn seed_azure(dir: &str) -> Result<()> {
    use object_store::{ObjectStoreExt, azure::MicrosoftAzureBuilder, path::Path};
    let endpoint = env("REMOTE_TEST_AZURE").ok_or("REMOTE_TEST_AZURE is not set")?;
    let store = MicrosoftAzureBuilder::new()
        .with_account("devstoreaccount1")
        .with_access_key(AZURITE_KEY)
        .with_container_name("corpus")
        .with_endpoint(format!(
            "{}/devstoreaccount1",
            endpoint.trim_end_matches('/')
        ))
        .with_allow_http(true)
        .build()?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut n = 0;
    for path in walk(std::path::Path::new(dir))? {
        let rel = path.strip_prefix(dir)?.to_string_lossy().replace('\\', "/");
        rt.block_on(store.put(&Path::from(rel.as_str()), std::fs::read(&path)?.into()))?;
        n += 1;
    }
    println!("{n} blobs");
    Ok(())
}

#[cfg(feature = "objstore")]
fn walk(d: &std::path::Path) -> Result<Vec<std::path::PathBuf>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(d)? {
        let p = e?.path();
        if p.is_dir() {
            out.extend(walk(&p)?);
        } else {
            out.push(p);
        }
    }
    Ok(out)
}

#[cfg(not(feature = "objstore"))]
fn seed_azure(_: &str) -> Result<()> {
    Err("seed-azure needs --features objstore".into())
}

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let r = (|| -> Result<()> {
        match a.first().map(String::as_str) {
            Some("check") => check(arg(&a, "--clients"), arg(&a, "--cases")),
            Some("case") => {
                let v = run_case(
                    arg(&a, "--client").ok_or("--client")?,
                    arg(&a, "--spec").ok_or("--spec")?,
                )?;
                println!("{v}");
                Ok(())
            }
            Some("op") => {
                let c = client(arg(&a, "--client").ok_or("--client")?)?;
                let pos: Vec<&String> = a.iter().skip(3).collect();
                let (op, url) = (
                    pos.first().ok_or("op")?.as_str(),
                    pos.get(1).ok_or("URL")?.as_str(),
                );
                let v = match op {
                    "head" => json!(c.head(url)?),
                    "range" => {
                        let (s, e): (u64, u64) = (
                            pos.get(2).ok_or("START")?.parse()?,
                            pos.get(3).ok_or("END")?.parse()?,
                        );
                        json!(c.get_range(url, s..e)?.len())
                    }
                    "list" => json!(c.list(url)?),
                    x => return Err(format!("op {x}: expected head, range, or list").into()),
                };
                println!("{v}");
                Ok(())
            }
            Some("azure-sas") => {
                println!(
                    "{}",
                    if a.iter().any(|x| x == "--account") {
                        azure_account_sas()
                    } else {
                        azure_sas()
                    }
                );
                Ok(())
            }
            Some("seed-azure") => seed_azure(a.get(1).ok_or("DIR")?),
            _ => Err(
                "usage: remote-spike check|case|op|azure-sas|seed-azure; see src/main.rs".into(),
            ),
        }
    })();
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
