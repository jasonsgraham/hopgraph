//! OpenDAL 0.60: one operator per bucket, container, repository, or host. Each service loads
//! its provider's credential chain itself (reqsign); the spike sets only the bucket, the
//! endpoints of emulators, and anonymous access. Requests run on a small tokio runtime owned by
//! the client.

use crate::{Remote, Result, Target, anonymous, env, hf_endpoint, hf_token};
use opendal::Operator;
use opendal::services::{Azblob, Gcs, Http, Huggingface, S3};
use std::ops::Range;

pub struct Client {
    rt: tokio::runtime::Runtime,
}

impl Client {
    pub fn new() -> Result<Self> {
        Ok(Client {
            rt: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()?,
        })
    }
}

/// The operator for `t` and the path of `t` in it.
fn operator(t: &Target) -> Result<(Operator, String)> {
    let anon = anonymous();
    Ok(match t {
        Target::Http(u) => {
            let url = url::Url::parse(u)?;
            let base = format!("{}://{}", url.scheme(), url.host_str().unwrap_or(""))
                + &url.port().map(|p| format!(":{p}")).unwrap_or_default();
            let mut b = Http::default().endpoint(&base);
            if let Some(tok) = env("REMOTE_HTTP_BEARER") {
                b = b.token(&tok);
            } else if let (Some(u), Some(p)) =
                (env("REMOTE_HTTP_USER"), env("REMOTE_HTTP_PASSWORD"))
            {
                b = b.username(&u).password(&p);
            }
            (Operator::new(b)?, url.path().to_string())
        }
        Target::S3 { bucket, key } => {
            let mut b = S3::default().bucket(bucket);
            if anon {
                b = b.skip_signature();
            }
            (Operator::new(b)?, key.clone())
        }
        Target::Gcs { bucket, key } => {
            let mut b = Gcs::default().bucket(bucket);
            if let Some(e) = env("STORAGE_EMULATOR_HOST") {
                b = b.endpoint(&e).skip_signature().disable_vm_metadata();
            }
            if anon {
                b = b.skip_signature().disable_vm_metadata();
            }
            (Operator::new(b)?, key.clone())
        }
        Target::Azure { container, key } => {
            let mut b = Azblob::default().container(container);
            if let Some(a) = env("AZURE_STORAGE_ACCOUNT_NAME") {
                b = b.account_name(&a);
                let e = env("AZURE_STORAGE_ENDPOINT")
                    .unwrap_or(format!("https://{a}.blob.core.windows.net"));
                b = b.endpoint(&e);
            }
            if let Some(k) = env("AZURE_STORAGE_ACCOUNT_KEY").filter(|_| !anon) {
                b = b.account_key(&k);
            }
            if let Some(s) = env("AZURE_STORAGE_SAS_TOKEN").filter(|_| !anon) {
                b = b.sas_token(&s);
            }
            if anon {
                b = b.skip_signature();
            }
            (Operator::new(b)?, key.clone())
        }
        Target::Hf {
            kind,
            repo,
            revision,
            path,
        } => {
            let kind = kind.trim_end_matches('s');
            let mut b = Huggingface::default()
                .repo_type(kind)
                .repo_id(repo)
                .revision(revision)
                .endpoint(&hf_endpoint());
            if let Some(tok) = hf_token().filter(|_| !anon) {
                b = b.token(&tok);
            }
            (Operator::new(b)?, path.clone())
        }
    })
}

impl Remote for Client {
    fn head(&self, url: &str) -> Result<u64> {
        let (op, p) = operator(&Target::parse(url)?)?;
        Ok(self.rt.block_on(op.stat(&p))?.content_length())
    }

    fn get_range(&self, url: &str, range: Range<u64>) -> Result<Vec<u8>> {
        let (op, p) = operator(&Target::parse(url)?)?;
        Ok(self
            .rt
            .block_on(async { op.read_with(&p).range(range).await })?
            .to_vec())
    }

    fn list(&self, url: &str) -> Result<Vec<(String, u64)>> {
        let t = Target::parse(url)?;
        let (op, p) = operator(&t)?;
        let entries = self
            .rt
            .block_on(async { op.list_with(&p).recursive(true).await })?;
        let mut out = Vec::new();
        for e in entries.into_iter().filter(|e| e.metadata().is_file()) {
            let key = match &t {
                Target::Hf { .. } | Target::Http(_) => e.path().to_string(),
                _ => e.path().trim_start_matches('/').to_string(),
            };
            out.push((t.sibling(&key), e.metadata().content_length()));
        }
        out.sort();
        Ok(out)
    }
}
