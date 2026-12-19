//! Per-provider SDKs, each with its own credential chain:
//! - **S3**: aws-sdk-s3 with aws-config's default chain (environment, profile files, SSO, web
//!   identity, process credentials, ECS, instance metadata).
//! - **GCS**: google-cloud-storage with Application Default Credentials. Reads use `Storage`
//!   (JSON API); listing needs `StorageControl`, a second client.
//! - **Azure**: azure_storage_blob with an azure_identity credential (developer tools: the
//!   Azure CLI or azd), or a SAS token in the URL. The SDK has no Shared Key support.
//! - **Hugging Face**: hf-hub lists a repository's files; it downloads whole files into its cache,
//!   so heads and ranged reads go through reqwest on the `resolve` URL.
//! - **HTTP**: reqwest.
//!
//! All async, on a small tokio runtime owned by the client.

use crate::{Remote, Result, Target, anonymous, env, hf_endpoint, hf_token, http_auth};
use std::ops::Range;
use std::sync::Arc;

pub struct Client {
    rt: tokio::runtime::Runtime,
    http: reqwest::Client,
}

impl Client {
    pub fn new() -> Result<Self> {
        Ok(Client {
            rt: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()?,
            http: reqwest::Client::builder().build()?,
        })
    }

    fn s3(&self) -> aws_sdk_s3::Client {
        self.rt.block_on(async {
            let mut loader = aws_config::defaults(aws_config::BehaviorVersion::latest());
            if anonymous() {
                loader = loader.no_credentials();
            }
            let shared = loader.load().await;
            // An S3-compatible endpoint usually needs path-style addressing; the SDK takes no
            // environment variable for it.
            let conf = aws_sdk_s3::config::Builder::from(&shared)
                .force_path_style(env("AWS_ENDPOINT_URL").is_some())
                .build();
            aws_sdk_s3::Client::from_conf(conf)
        })
    }

    fn gcs(&self) -> Result<google_cloud_storage::client::Storage> {
        self.rt.block_on(async {
            let mut b = google_cloud_storage::client::Storage::builder();
            if let Some(e) = env("STORAGE_EMULATOR_HOST") {
                b = b.with_endpoint(e);
            }
            if anonymous() || env("STORAGE_EMULATOR_HOST").is_some() {
                b = b.with_credentials(
                    google_cloud_auth::credentials::anonymous::Builder::new().build(),
                );
            }
            Ok(b.build().await?)
        })
    }

    fn gcs_control(&self) -> Result<google_cloud_storage::client::StorageControl> {
        self.rt.block_on(async {
            let mut b = google_cloud_storage::client::StorageControl::builder();
            if let Some(e) = env("STORAGE_EMULATOR_HOST") {
                b = b.with_endpoint(e);
            }
            if anonymous() || env("STORAGE_EMULATOR_HOST").is_some() {
                b = b.with_credentials(
                    google_cloud_auth::credentials::anonymous::Builder::new().build(),
                );
            }
            Ok(b.build().await?)
        })
    }

    fn azure_container(&self, container: &str) -> Result<azure_storage_blob::BlobContainerClient> {
        let account = env("AZURE_STORAGE_ACCOUNT_NAME")
            .ok_or("sdk: AZURE_STORAGE_ACCOUNT_NAME is not set")?;
        let base = env("AZURE_STORAGE_ENDPOINT")
            .unwrap_or(format!("https://{account}.blob.core.windows.net"));
        let mut url =
            azure_core::http::Url::parse(&format!("{}/{container}", base.trim_end_matches('/')))?;
        let sas = env("AZURE_STORAGE_SAS_TOKEN");
        if let Some(s) = &sas {
            url.set_query(Some(s.trim_start_matches('?')));
        }
        let cred: Option<Arc<dyn azure_core::credentials::TokenCredential>> =
            if anonymous() || sas.is_some() {
                None
            } else {
                Some(azure_identity::DeveloperToolsCredential::new(None)?)
            };
        Ok(azure_storage_blob::BlobContainerClient::new(
            url, cred, None,
        )?)
    }

    fn get(
        &self,
        url: &str,
        auth: Option<String>,
        range: Option<Range<u64>>,
        head: bool,
    ) -> Result<(u16, reqwest::header::HeaderMap, Vec<u8>)> {
        self.rt.block_on(async {
            let mut r = if head {
                self.http.head(url)
            } else {
                self.http.get(url)
            };
            if let Some(a) = auth {
                r = r.header("authorization", a);
            }
            if let Some(rg) = range {
                r = r.header("range", format!("bytes={}-{}", rg.start, rg.end - 1));
            }
            let resp = r.send().await?.error_for_status()?;
            let (status, headers) = (resp.status().as_u16(), resp.headers().clone());
            Ok((status, headers, resp.bytes().await?.to_vec()))
        })
    }
}

/// Every file in a Hugging Face repository at `revision`, with its size.
async fn tree<T: hf_hub::RepoType>(
    repo: hf_hub::HFRepository<T>,
    revision: &str,
) -> Result<Vec<(String, u64)>> {
    use futures_util::StreamExt;
    let entries = repo.list_tree().recursive(true).revision(revision).send()?;
    futures_util::pin_mut!(entries);
    let mut out = Vec::new();
    while let Some(e) = entries.next().await {
        if let hf_hub::repository::RepoTreeEntry::File { path, size, .. } = e? {
            out.push((path, size));
        }
    }
    Ok(out)
}

fn hf_auth() -> Option<String> {
    hf_token()
        .filter(|_| !anonymous())
        .map(|t| format!("Bearer {t}"))
}

impl Remote for Client {
    fn head(&self, url: &str) -> Result<u64> {
        let t = Target::parse(url)?;
        match &t {
            Target::Http(u) => {
                let (_, h, _) = self.get(u, http_auth(), None, true)?;
                Ok(h.get("content-length")
                    .ok_or("sdk: no Content-Length")?
                    .to_str()?
                    .parse()?)
            }
            Target::Hf { .. } => {
                let (_, h, _) = self.get(&t.hf_resolve_url().unwrap(), hf_auth(), None, true)?;
                Ok(h.get("content-length")
                    .ok_or("sdk: no Content-Length")?
                    .to_str()?
                    .parse()?)
            }
            Target::S3 { bucket, key } => {
                let s3 = self.s3();
                let o = self
                    .rt
                    .block_on(s3.head_object().bucket(bucket).key(key).send())?;
                Ok(o.content_length().unwrap_or(0) as u64)
            }
            Target::Gcs { bucket, key } => {
                let gcs = self.gcs()?;
                let r = self.rt.block_on(
                    gcs.read_object(format!("projects/_/buckets/{bucket}"), key)
                        .set_read_range(google_cloud_storage::model_ext::ReadRange::head(1))
                        .send(),
                )?;
                Ok(r.object().size as u64)
            }
            Target::Azure { container, key } => {
                let c = self.azure_container(container)?;
                let p = self.rt.block_on(c.blob_client(key).get_properties(None))?;
                use azure_storage_blob::models::BlobClientGetPropertiesResultHeaders;
                Ok(p.content_length()?.unwrap_or(0))
            }
        }
    }

    fn get_range(&self, url: &str, r: Range<u64>) -> Result<Vec<u8>> {
        let t = Target::parse(url)?;
        match &t {
            Target::Http(u) => Ok(self.get(u, http_auth(), Some(r), false)?.2),
            Target::Hf { .. } => Ok(self
                .get(&t.hf_resolve_url().unwrap(), hf_auth(), Some(r), false)?
                .2),
            Target::S3 { bucket, key } => {
                let s3 = self.s3();
                self.rt.block_on(async {
                    let o = s3
                        .get_object()
                        .bucket(bucket)
                        .key(key)
                        .range(format!("bytes={}-{}", r.start, r.end - 1))
                        .send()
                        .await?;
                    Ok(o.body.collect().await?.into_bytes().to_vec())
                })
            }
            Target::Gcs { bucket, key } => {
                let gcs = self.gcs()?;
                self.rt.block_on(async {
                    let mut resp = gcs
                        .read_object(format!("projects/_/buckets/{bucket}"), key)
                        .set_read_range(google_cloud_storage::model_ext::ReadRange::segment(
                            r.start,
                            r.end - r.start,
                        ))
                        .send()
                        .await?;
                    let mut out = Vec::new();
                    while let Some(c) = resp.next().await.transpose()? {
                        out.extend_from_slice(&c);
                    }
                    Ok(out)
                })
            }
            Target::Azure { container, key } => {
                let c = self.azure_container(container)?;
                self.rt.block_on(async {
                    let opts = azure_storage_blob::models::BlobClientDownloadOptions {
                        range: Some((r.start..r.end).into()),
                        ..Default::default()
                    };
                    let resp = c.blob_client(key).download(Some(opts)).await?;
                    Ok(resp.body.collect().await?.to_vec())
                })
            }
        }
    }

    fn list(&self, url: &str) -> Result<Vec<(String, u64)>> {
        let t = Target::parse(url)?;
        let mut out = Vec::new();
        match &t {
            Target::Http(_) => return Err("sdk: HTTP has no listing".into()),
            Target::S3 { bucket, key } => {
                let s3 = self.s3();
                self.rt.block_on(async {
                    let mut pages = s3
                        .list_objects_v2()
                        .bucket(bucket)
                        .prefix(key)
                        .into_paginator()
                        .send();
                    while let Some(page) = pages.next().await {
                        for o in page?.contents() {
                            out.push((
                                t.sibling(o.key().unwrap_or("")),
                                o.size().unwrap_or(0) as u64,
                            ));
                        }
                    }
                    Ok::<_, crate::Error>(())
                })?;
            }
            Target::Gcs { bucket, key } => {
                let control = self.gcs_control()?;
                self.rt.block_on(async {
                    let mut token = String::new();
                    loop {
                        let page = control
                            .list_objects()
                            .set_parent(format!("projects/_/buckets/{bucket}"))
                            .set_prefix(key)
                            .set_page_token(token.clone())
                            .send()
                            .await?;
                        for o in &page.objects {
                            out.push((t.sibling(&o.name), o.size as u64));
                        }
                        if page.next_page_token.is_empty() {
                            break;
                        }
                        token = page.next_page_token;
                    }
                    Ok::<_, crate::Error>(())
                })?;
            }
            Target::Azure { container, key } => {
                let c = self.azure_container(container)?;
                self.rt.block_on(async {
                    use futures_util::TryStreamExt;
                    let opts = azure_storage_blob::models::BlobContainerClientListBlobsOptions {
                        prefix: Some(key.clone()),
                        ..Default::default()
                    };
                    let mut items = c.list_blobs(Some(opts))?;
                    while let Some(b) = items.try_next().await? {
                        let name = b.name.unwrap_or_default();
                        let size = b.properties.and_then(|p| p.content_length).unwrap_or(0);
                        out.push((t.sibling(&name), size));
                    }
                    Ok::<_, crate::Error>(())
                })?;
            }
            Target::Hf {
                kind,
                repo,
                revision,
                path,
            } => {
                self.rt.block_on(async {
                    let mut b = hf_hub::HFClient::builder().endpoint(hf_endpoint());
                    if let Some(tok) = hf_token().filter(|_| !anonymous()) {
                        b = b.token(tok);
                    }
                    let client = b.build()?;
                    let (owner, name) = hf_hub::split_id(repo);
                    let files = match kind.as_str() {
                        "models" => tree(client.model(owner, name), revision).await?,
                        "spaces" => tree(client.space(owner, name), revision).await?,
                        _ => tree(client.dataset(owner, name), revision).await?,
                    };
                    for (p, size) in files
                        .into_iter()
                        .filter(|(p, _)| p.starts_with(path.as_str()))
                    {
                        out.push((t.sibling(&p), size));
                    }
                    Ok::<_, crate::Error>(())
                })?;
            }
        }
        out.sort();
        Ok(out)
    }
}
