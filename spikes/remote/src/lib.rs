//! M0-25 spike: one remote-read interface over four client stacks. See README.md.
//!
//! URLs (architecture §2.2):
//! - `http(s)://host/path`
//! - `s3://bucket/key`, `gs://bucket/key`
//! - `az://container/path`, the account from `AZURE_STORAGE_ACCOUNT_NAME`
//! - `hf://datasets/<owner>/<name>/<path>` (also `models`, `spaces`; `@<revision>` after the
//!   name, `main` by default)
//!
//! Each client builds its stores the way its library intends, from the provider's standard
//! environment and config chain. The spike adds only what no provider standard covers:
//! - `REMOTE_ANONYMOUS=true`: unsigned requests, for public data.
//! - `REMOTE_HTTP_BEARER`, or `REMOTE_HTTP_USER` and `REMOTE_HTTP_PASSWORD`: HTTP auth.
//! - `AZURE_STORAGE_ENDPOINT`: the blob endpoint, for an emulator.
//! - `STORAGE_EMULATOR_HOST` (Google's variable) and `HF_ENDPOINT` (Hugging Face's) are used
//!   where the client supports them.

#[cfg(feature = "minimal")]
mod c_minimal;
#[cfg(feature = "objstore")]
mod c_objstore;
#[cfg(feature = "opendal")]
mod c_opendal;
#[cfg(feature = "sdk")]
mod c_sdk;
pub mod proxy;
#[cfg(test)]
mod tests;

use std::ops::Range;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// What every client can do: size, ranged read, recursive listing.
pub trait Remote {
    fn head(&self, url: &str) -> Result<u64>;
    fn get_range(&self, url: &str, range: Range<u64>) -> Result<Vec<u8>>;
    /// Objects under `url` (a prefix), recursively: their full URLs and sizes, sorted.
    fn list(&self, url: &str) -> Result<Vec<(String, u64)>>;
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum Target {
    Http(String),
    S3 {
        bucket: String,
        key: String,
    },
    Gcs {
        bucket: String,
        key: String,
    },
    Azure {
        container: String,
        key: String,
    },
    Hf {
        kind: String,
        repo: String,
        revision: String,
        path: String,
    },
}

impl Target {
    pub fn parse(url: &str) -> Result<Target> {
        let (scheme, rest) = url
            .split_once("://")
            .ok_or_else(|| format!("{url}: no scheme"))?;
        let split = |r: &str| -> (String, String) {
            let (a, b) = r.split_once('/').unwrap_or((r, ""));
            (a.to_string(), b.to_string())
        };
        Ok(match scheme {
            "http" | "https" => Target::Http(url.to_string()),
            "s3" => {
                let (bucket, key) = split(rest);
                Target::S3 { bucket, key }
            }
            "gs" => {
                let (bucket, key) = split(rest);
                Target::Gcs { bucket, key }
            }
            "az" => {
                let (container, key) = split(rest);
                Target::Azure { container, key }
            }
            "hf" => {
                let mut parts = rest.splitn(4, '/');
                let (Some(kind), Some(owner), Some(name)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    return Err(format!(
                        "{url}: expected hf://<datasets|models|spaces>/<owner>/<name>/<path>"
                    )
                    .into());
                };
                let (name, revision) = name.split_once('@').unwrap_or((name, "main"));
                Target::Hf {
                    kind: kind.to_string(),
                    repo: format!("{owner}/{name}"),
                    revision: revision.to_string(),
                    path: parts.next().unwrap_or("").to_string(),
                }
            }
            s => return Err(format!("{url}: unsupported scheme {s}").into()),
        })
    }

    /// The URL of `key` in the same bucket, container, or repository.
    pub fn sibling(&self, key: &str) -> String {
        match self {
            Target::Http(u) => {
                let base = u.split_once("://").map_or(0, |(s, _)| s.len() + 3);
                let host_end = u[base..].find('/').map_or(u.len(), |i| base + i);
                format!("{}/{key}", &u[..host_end])
            }
            Target::S3 { bucket, .. } => format!("s3://{bucket}/{key}"),
            Target::Gcs { bucket, .. } => format!("gs://{bucket}/{key}"),
            Target::Azure { container, .. } => format!("az://{container}/{key}"),
            Target::Hf {
                kind,
                repo,
                revision,
                ..
            } => {
                let rev = if revision == "main" {
                    String::new()
                } else {
                    format!("@{revision}")
                };
                format!("hf://{kind}/{repo}{rev}/{key}")
            }
        }
    }

    /// `https://…/resolve/<revision>/<path>`: the file download URL of a Hugging Face target.
    pub fn hf_resolve_url(&self) -> Option<String> {
        let Target::Hf {
            kind,
            repo,
            revision,
            path,
        } = self
        else {
            return None;
        };
        let prefix = if kind == "models" {
            String::new()
        } else {
            format!("{kind}/")
        };
        Some(format!(
            "{}/{prefix}{repo}/resolve/{revision}/{path}",
            hf_endpoint()
        ))
    }
}

pub fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

pub fn anonymous() -> bool {
    env("REMOTE_ANONYMOUS").is_some_and(|v| v == "true" || v == "1")
}

pub fn hf_endpoint() -> String {
    env("HF_ENDPOINT").unwrap_or_else(|| "https://huggingface.co".into())
}

/// HTTP auth from the spike's variables: the `Authorization` header value, if any.
pub fn http_auth() -> Option<String> {
    if let Some(t) = env("REMOTE_HTTP_BEARER") {
        return Some(format!("Bearer {t}"));
    }
    let (u, p) = (env("REMOTE_HTTP_USER")?, env("REMOTE_HTTP_PASSWORD")?);
    Some(format!(
        "Basic {}",
        base64_std(format!("{u}:{p}").as_bytes())
    ))
}

pub fn base64_std(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = c
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &x)| n | u32::from(x) << (16 - 8 * i));
        for i in 0..4 {
            s.push(if i <= c.len() {
                A[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    s
}

/// The Hugging Face token: `HF_TOKEN`, else the file `huggingface-cli login` writes.
pub fn hf_token() -> Option<String> {
    env("HF_TOKEN").or_else(|| {
        let home = env("HF_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| env("HOME").map(|h| std::path::Path::new(&h).join(".cache/huggingface")))?;
        std::fs::read_to_string(home.join("token"))
            .ok()
            .map(|t| t.trim().to_string())
    })
}

/// Builds a client.
pub type Make = fn() -> Result<Box<dyn Remote>>;

/// The clients compiled into this build.
pub fn clients() -> Vec<(&'static str, Make)> {
    [
        #[cfg(feature = "objstore")]
        (
            "object_store",
            (|| Ok(Box::new(c_objstore::Client::new()?) as Box<dyn Remote>)) as Make,
        ),
        #[cfg(feature = "opendal")]
        (
            "opendal",
            (|| Ok(Box::new(c_opendal::Client::new()?) as Box<dyn Remote>)) as Make,
        ),
        #[cfg(feature = "sdk")]
        (
            "sdk",
            (|| Ok(Box::new(c_sdk::Client::new()?) as Box<dyn Remote>)) as Make,
        ),
        #[cfg(feature = "minimal")]
        (
            "minimal",
            (|| Ok(Box::new(c_minimal::Client::new()?) as Box<dyn Remote>)) as Make,
        ),
    ]
    .into_iter()
    .collect()
}
