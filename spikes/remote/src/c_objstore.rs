//! object_store 0.14: one store per bucket, container, or host, built with each builder's
//! `from_env`, which reads the provider's environment variables. Requests run on a small tokio
//! runtime owned by the client.
//!
//! Hugging Face has no store: an `hf://` URL becomes an HTTP store on the `resolve` URL, with
//! `HF_TOKEN` as a bearer header. Listing a Hugging Face repository isn't possible that way.

use crate::{Remote, Result, Target, anonymous, env, hf_token, http_auth};
use object_store::aws::AmazonS3Builder;
use object_store::azure::MicrosoftAzureBuilder;
use object_store::gcp::GoogleCloudStorageBuilder;
use object_store::http::HttpBuilder;
use object_store::path::Path;
use object_store::{ClientOptions, ObjectStore, ObjectStoreExt};
use std::ops::Range;
use std::sync::Arc;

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

fn headers(auth: Option<String>) -> Result<ClientOptions> {
    let mut h = http::HeaderMap::new();
    if let Some(a) = auth {
        h.insert("authorization", a.parse()?);
    }
    Ok(ClientOptions::new()
        .with_default_headers(h)
        .with_allow_http(true))
}

/// The store for `t` and the path of `t` in it.
fn store(t: &Target) -> Result<(Arc<dyn ObjectStore>, Path)> {
    let anon = anonymous();
    Ok(match t {
        Target::Http(u) => {
            let url = url::Url::parse(u)?;
            let base = format!("{}://{}", url.scheme(), url.host_str().unwrap_or(""))
                + &url.port().map(|p| format!(":{p}")).unwrap_or_default();
            let s = HttpBuilder::new()
                .with_url(base)
                .with_client_options(headers(http_auth())?)
                .build()?;
            (Arc::new(s), Path::from_url_path(url.path())?)
        }
        Target::S3 { bucket, key } => {
            let s = AmazonS3Builder::from_env()
                .with_bucket_name(bucket)
                .with_skip_signature(anon)
                .build()?;
            (Arc::new(s), Path::from(key.as_str()))
        }
        Target::Gcs { bucket, key } => {
            let s = GoogleCloudStorageBuilder::from_env()
                .with_bucket_name(bucket)
                .with_skip_signature(anon)
                .build()?;
            (Arc::new(s), Path::from(key.as_str()))
        }
        Target::Azure { container, key } => {
            let mut b = MicrosoftAzureBuilder::from_env()
                .with_container_name(container)
                .with_skip_signature(anon);
            if let Some(e) = env("AZURE_STORAGE_ENDPOINT") {
                b = b.with_endpoint(e).with_allow_http(true);
            }
            (Arc::new(b.build()?), Path::from(key.as_str()))
        }
        Target::Hf { .. } => {
            let url = url::Url::parse(&t.hf_resolve_url().unwrap())?;
            let base = format!("{}://{}", url.scheme(), url.host_str().unwrap_or(""))
                + &url.port().map(|p| format!(":{p}")).unwrap_or_default();
            let auth = if anon {
                None
            } else {
                hf_token().map(|t| format!("Bearer {t}"))
            };
            let s = HttpBuilder::new()
                .with_url(base)
                .with_client_options(headers(auth)?)
                .build()?;
            (Arc::new(s), Path::from_url_path(url.path())?)
        }
    })
}

impl Remote for Client {
    fn head(&self, url: &str) -> Result<u64> {
        let (s, p) = store(&Target::parse(url)?)?;
        Ok(self.rt.block_on(s.head(&p))?.size)
    }

    fn get_range(&self, url: &str, range: Range<u64>) -> Result<Vec<u8>> {
        let (s, p) = store(&Target::parse(url)?)?;
        Ok(self.rt.block_on(s.get_range(&p, range))?.to_vec())
    }

    fn list(&self, url: &str) -> Result<Vec<(String, u64)>> {
        let t = Target::parse(url)?;
        if matches!(t, Target::Hf { .. }) {
            return Err("object_store: no Hugging Face listing (HTTP store)".into());
        }
        let (s, p) = store(&t)?;
        let prefix = (!p.as_ref().is_empty()).then_some(&p);
        let items = self.rt.block_on(async {
            use futures_util::TryStreamExt;
            s.list(prefix).try_collect::<Vec<_>>().await
        })?;
        let mut out: Vec<(String, u64)> = items
            .into_iter()
            .map(|m| (t.sibling(m.location.as_ref()), m.size))
            .collect();
        out.sort();
        Ok(out)
    }
}
