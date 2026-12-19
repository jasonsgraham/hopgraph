//! A minimal client on ureq 3 (blocking, rustls), the approach of DuckDB's httpfs: every
//! provider's REST API and request signing written here.
//!
//! - **S3**: Signature V4 with `hmac` and `sha2`; credentials from `AWS_ACCESS_KEY_ID` /
//!   `AWS_SECRET_ACCESS_KEY` / `AWS_SESSION_TOKEN`, else the shared credentials file
//!   (`AWS_SHARED_CREDENTIALS_FILE`, `AWS_PROFILE`); region from `AWS_REGION`,
//!   `AWS_DEFAULT_REGION`, or the config file; `AWS_ENDPOINT_URL` for path-style endpoints.
//! - **GCS**: the JSON API; a bearer token from `GOOGLE_OAUTH_ACCESS_TOKEN`, else an
//!   `authorized_user` application-default credential (what `gcloud auth application-default
//!   login` writes) exchanged for an access token. Service-account keys need RS256 signing and
//!   are not supported. `STORAGE_EMULATOR_HOST` for an emulator.
//! - **Azure**: the Blob REST API; Shared Key signing with `AZURE_STORAGE_ACCOUNT_KEY`, or a
//!   SAS token from `AZURE_STORAGE_SAS_TOKEN`.
//! - **Hugging Face**: `resolve` URLs with `HF_TOKEN`; listing through the Hub's tree API.
//!
//! Not supported: instance metadata, SSO, web identity, assume-role, managed identity, and
//! every other credential source the SDKs know.

use crate::{Remote, Result, Target, anonymous, env, hf_endpoint, hf_token, http_auth};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::ops::Range;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Client {
    agent: ureq::Agent,
}

impl Client {
    pub fn new() -> Result<Self> {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build();
        Ok(Client {
            agent: config.into(),
        })
    }
}

type Headers = Vec<(String, String)>;
/// Status, headers, body.
type Response = (u16, Headers, Vec<u8>);

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("any key length");
    m.update(data.as_bytes());
    m.finalize().into_bytes().to_vec()
}

/// RFC 3986 percent-encoding of everything but unreserved characters (and `/` if `path`).
fn enc(s: &str, path: bool) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b'/' if path => "/".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// UTC now as (`YYYYMMDD`, `YYYYMMDDTHHMMSSZ`, RFC 1123).
fn now() -> (String, String, String) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after 1970")
        .as_secs();
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let (hh, mm, ss) = (rem / 3600, rem % 3600 / 60, rem % 60);
    let wd = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][(days % 7) as usize];
    let mon = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][m as usize - 1];
    (
        format!("{y:04}{m:02}{d:02}"),
        format!("{y:04}{m:02}{d:02}T{hh:02}{mm:02}{ss:02}Z"),
        format!("{wd}, {d:02} {mon} {y:04} {hh:02}:{mm:02}:{ss:02} GMT"),
    )
}

/// Sections of an INI file, as in `~/.aws/credentials` and `~/.aws/config`.
fn ini(path: &str, section: &str) -> Option<Vec<(String, String)>> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut inside = false;
    let mut out = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            inside = name.trim() == section;
        } else if inside && let Some((k, v)) = line.split_once('=') {
            out.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    Some(out)
}

struct AwsCreds {
    key: String,
    secret: String,
    token: Option<String>,
}

fn aws_creds() -> Option<AwsCreds> {
    if let (Some(key), Some(secret)) = (env("AWS_ACCESS_KEY_ID"), env("AWS_SECRET_ACCESS_KEY")) {
        return Some(AwsCreds {
            key,
            secret,
            token: env("AWS_SESSION_TOKEN"),
        });
    }
    let home = env("HOME")?;
    let file = env("AWS_SHARED_CREDENTIALS_FILE").unwrap_or(format!("{home}/.aws/credentials"));
    let profile = env("AWS_PROFILE").unwrap_or("default".into());
    let kv = ini(&file, &profile)?;
    let get = |k: &str| kv.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
    Some(AwsCreds {
        key: get("aws_access_key_id")?,
        secret: get("aws_secret_access_key")?,
        token: get("aws_session_token"),
    })
}

fn aws_region() -> String {
    env("AWS_REGION")
        .or_else(|| env("AWS_DEFAULT_REGION"))
        .or_else(|| {
            let file = env("AWS_CONFIG_FILE").unwrap_or(format!("{}/.aws/config", env("HOME")?));
            let profile = env("AWS_PROFILE").unwrap_or("default".into());
            let section = if profile == "default" {
                profile
            } else {
                format!("profile {profile}")
            };
            ini(&file, &section)?
                .into_iter()
                .find(|(k, _)| k == "region")
                .map(|(_, v)| v)
        })
        .unwrap_or("us-east-1".into())
}

/// The URL and signed headers of an S3 GET or HEAD: path-style on `AWS_ENDPOINT_URL`, else
/// virtual-hosted on AWS.
fn s3_request(
    method: &str,
    bucket: &str,
    key: &str,
    query: &[(&str, String)],
) -> (String, Headers) {
    let region = aws_region();
    let (base, host, path) = match env("AWS_ENDPOINT_URL") {
        Some(e) => {
            let e = e.trim_end_matches('/').to_string();
            let host = e
                .split_once("://")
                .map_or(e.as_str(), |(_, h)| h)
                .to_string();
            (e, host, format!("/{bucket}/{}", enc(key, true)))
        }
        None => {
            let host = format!("{bucket}.s3.{region}.amazonaws.com");
            (
                format!("https://{host}"),
                host,
                format!("/{}", enc(key, true)),
            )
        }
    };
    let mut q: Vec<(String, String)> = query
        .iter()
        .map(|(k, v)| (enc(k, false), enc(v, false)))
        .collect();
    q.sort();
    let qs = q
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let url = if qs.is_empty() {
        format!("{base}{path}")
    } else {
        format!("{base}{path}?{qs}")
    };
    let Some(c) = aws_creds().filter(|_| !anonymous()) else {
        return (url, vec![]);
    };
    let (date, stamp, _) = now();
    let payload = hex(&Sha256::digest(b""));
    let mut h: Vec<(String, String)> = vec![
        ("host".into(), host),
        ("x-amz-content-sha256".into(), payload.clone()),
        ("x-amz-date".into(), stamp.clone()),
    ];
    if let Some(t) = &c.token {
        h.push(("x-amz-security-token".into(), t.clone()));
    }
    let signed = h
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let canon_h: String = h.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let canonical = format!("{method}\n{path}\n{qs}\n{canon_h}\n{signed}\n{payload}");
    let scope = format!("{date}/{region}/s3/aws4_request");
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}",
        hex(&Sha256::digest(canonical.as_bytes()))
    );
    let k = hmac(format!("AWS4{}", c.secret).as_bytes(), &date);
    let k = hmac(&hmac(&hmac(&k, &region), "s3"), "aws4_request");
    let sig = hex(&hmac(&k, &to_sign));
    h.retain(|(k, _)| k != "host");
    h.push((
        "authorization".into(),
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={sig}",
            c.key
        ),
    ));
    (url, h)
}

fn gcs_base() -> String {
    env("STORAGE_EMULATOR_HOST").map_or("https://storage.googleapis.com".into(), |h| {
        h.trim_end_matches('/').into()
    })
}

impl Client {
    fn gcs_token(&self) -> Result<Option<String>> {
        if anonymous() || env("STORAGE_EMULATOR_HOST").is_some() {
            return Ok(None);
        }
        if let Some(t) = env("GOOGLE_OAUTH_ACCESS_TOKEN") {
            return Ok(Some(t));
        }
        let path = env("GOOGLE_APPLICATION_CREDENTIALS").or_else(|| {
            env("HOME").map(|h| format!("{h}/.config/gcloud/application_default_credentials.json"))
        });
        let Some(json) = path.and_then(|p| std::fs::read_to_string(p).ok()) else {
            return Ok(None);
        };
        let v: serde_json::Value = serde_json::from_str(&json)?;
        if v["type"] != "authorized_user" {
            return Err(format!(
                "minimal: GCS credential type {} needs RS256 signing, unsupported",
                v["type"]
            )
            .into());
        }
        let form = [
            ("client_id", v["client_id"].as_str().unwrap_or("")),
            ("client_secret", v["client_secret"].as_str().unwrap_or("")),
            ("refresh_token", v["refresh_token"].as_str().unwrap_or("")),
            ("grant_type", "refresh_token"),
        ];
        let mut r = self
            .agent
            .post("https://oauth2.googleapis.com/token")
            .send_form(form)?;
        let t: serde_json::Value = serde_json::from_slice(&r.body_mut().read_to_vec()?)?;
        Ok(t["access_token"].as_str().map(String::from))
    }

    /// The Azure blob URL and its headers, Shared Key–signed when a key is set.
    fn azure_request(
        &self,
        method: &str,
        container: &str,
        blob: &str,
        query: &[(&str, String)],
        extra: &[(&str, String)],
    ) -> Result<(String, Headers)> {
        let account = env("AZURE_STORAGE_ACCOUNT_NAME")
            .ok_or("minimal: AZURE_STORAGE_ACCOUNT_NAME is not set")?;
        let base = env("AZURE_STORAGE_ENDPOINT")
            .unwrap_or(format!("https://{account}.blob.core.windows.net"));
        let base = base.trim_end_matches('/');
        let path = if blob.is_empty() {
            format!("/{container}")
        } else {
            format!("/{container}/{}", enc(blob, true))
        };
        let mut q: Vec<(String, String)> = query
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        q.sort();
        let mut qs = q
            .iter()
            .map(|(k, v)| format!("{k}={}", enc(v, false)))
            .collect::<Vec<_>>()
            .join("&");
        let mut h: Headers = extra
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        if anonymous() {
            return Ok((
                format!("{base}{path}{}{qs}", if qs.is_empty() { "" } else { "?" }),
                h,
            ));
        }
        if let Some(sas) = env("AZURE_STORAGE_SAS_TOKEN") {
            let sas = sas.trim_start_matches('?');
            qs = if qs.is_empty() {
                sas.to_string()
            } else {
                format!("{qs}&{sas}")
            };
            return Ok((format!("{base}{path}?{qs}"), h));
        }
        let key = env("AZURE_STORAGE_ACCOUNT_KEY").ok_or("minimal: no Azure key or SAS token")?;
        let (_, _, date) = now();
        h.push(("x-ms-date".into(), date));
        h.push(("x-ms-version".into(), "2021-08-06".into()));
        let mut xms: Vec<_> = h.iter().filter(|(k, _)| k.starts_with("x-ms-")).collect();
        xms.sort();
        let canon_h: String = xms.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
        // Path-style (emulator) URLs carry the account in the path as well.
        let path_style = env("AZURE_STORAGE_ENDPOINT").is_some();
        let mut resource = if path_style {
            format!("/{account}/{account}{path}")
        } else {
            format!("/{account}{path}")
        };
        for (k, v) in &q {
            resource += &format!("\n{}:{v}", k.to_lowercase());
        }
        let to_sign = format!("{method}\n\n\n\n\n\n\n\n\n\n\n\n{canon_h}{resource}");
        let key = base64_decode(&key)?;
        let sig = crate::base64_std(&hmac(&key, &to_sign));
        h.push(("authorization".into(), format!("SharedKey {account}:{sig}")));
        Ok((
            format!("{base}{path}{}{qs}", if qs.is_empty() { "" } else { "?" }),
            h,
        ))
    }

    fn send(&self, method: &str, url: &str, headers: &Headers) -> Result<Response> {
        let mut req = ureq::http::Request::builder().method(method).uri(url);
        for (k, v) in headers {
            req = req.header(k, v);
        }
        let mut resp = self.agent.run(req.body(())?)?;
        let status = resp.status().as_u16();
        let hs = resp
            .headers()
            .iter()
            .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or("").to_string()))
            .collect();
        let body = if method == "HEAD" {
            vec![]
        } else {
            resp.body_mut()
                .with_config()
                .limit(u64::MAX)
                .read_to_vec()?
        };
        if status >= 300 {
            return Err(format!(
                "minimal: {method} {url}: HTTP {status}: {}",
                String::from_utf8_lossy(&body[..body.len().min(300)])
            )
            .into());
        }
        Ok((status, hs, body))
    }

    /// The request for `t` (GET or HEAD), with any extra headers.
    fn request(
        &self,
        method: &str,
        t: &Target,
        extra: &[(&str, String)],
    ) -> Result<(String, Headers)> {
        let extra_h = || {
            extra
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect::<Headers>()
        };
        Ok(match t {
            Target::Http(u) => {
                let mut h = extra_h();
                if let Some(a) = http_auth() {
                    h.push(("authorization".into(), a));
                }
                (u.clone(), h)
            }
            Target::S3 { bucket, key } => {
                let (url, mut h) = s3_request(method, bucket, key, &[]);
                h.extend(extra_h());
                (url, h)
            }
            Target::Gcs { bucket, key } => {
                let url = format!(
                    "{}/storage/v1/b/{bucket}/o/{}{}",
                    gcs_base(),
                    enc(key, false),
                    if method == "GET" { "?alt=media" } else { "" }
                );
                let mut h = extra_h();
                if let Some(t) = self.gcs_token()? {
                    h.push(("authorization".into(), format!("Bearer {t}")));
                }
                (url, h)
            }
            Target::Azure { container, key } => {
                let extra: Vec<(&str, String)> = extra
                    .iter()
                    .map(|(k, v)| (if *k == "range" { "x-ms-range" } else { k }, v.clone()))
                    .collect();
                self.azure_request(method, container, key, &[], &extra)?
            }
            Target::Hf { .. } => {
                let mut h = extra_h();
                if let Some(tok) = hf_token().filter(|_| !anonymous()) {
                    h.push(("authorization".into(), format!("Bearer {tok}")));
                }
                (t.hf_resolve_url().unwrap(), h)
            }
        })
    }
}

fn header<'a>(hs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    hs.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn base64_decode(s: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|&c| c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return Err("minimal: invalid base64 key".into()),
        };
        acc = acc << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(out)
}

/// The text of each `<tag>…</tag>` in `xml`, entities decoded.
fn xml_all(xml: &str, tag: &str) -> Vec<String> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    xml.split(&open)
        .skip(1)
        .filter_map(|s| s.split_once(&close).map(|(v, _)| v))
        .map(|v| {
            v.replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&amp;", "&")
        })
        .collect()
}

impl Remote for Client {
    fn head(&self, url: &str) -> Result<u64> {
        let t = Target::parse(url)?;
        if let Target::Gcs { .. } = t {
            let (u, h) = self.request("HEAD", &t, &[])?;
            let (_, _, body) = self.send("GET", &u, &h)?;
            let v: serde_json::Value = serde_json::from_slice(&body)?;
            return Ok(v["size"].as_str().ok_or("minimal: no size")?.parse()?);
        }
        let (u, h) = self.request("HEAD", &t, &[])?;
        let (_, hs, _) = self.send("HEAD", &u, &h)?;
        Ok(header(&hs, "content-length")
            .ok_or("minimal: no Content-Length")?
            .parse()?)
    }

    fn get_range(&self, url: &str, r: Range<u64>) -> Result<Vec<u8>> {
        let t = Target::parse(url)?;
        let (u, h) = self.request(
            "GET",
            &t,
            &[("range", format!("bytes={}-{}", r.start, r.end - 1))],
        )?;
        let (status, _, body) = self.send("GET", &u, &h)?;
        if status != 206 {
            // A server that ignores Range sends everything: cut it, but it was all fetched.
            return Ok(body
                .get(r.start as usize..(r.end as usize).min(body.len()))
                .unwrap_or_default()
                .to_vec());
        }
        Ok(body)
    }

    fn list(&self, url: &str) -> Result<Vec<(String, u64)>> {
        let t = Target::parse(url)?;
        let mut out = Vec::new();
        match &t {
            Target::Http(_) => return Err("minimal: HTTP has no listing".into()),
            Target::S3 { bucket, key } => {
                let mut token: Option<String> = None;
                loop {
                    let mut q = vec![("list-type", "2".to_string()), ("prefix", key.clone())];
                    if let Some(c) = &token {
                        q.push(("continuation-token", c.clone()));
                    }
                    let (u, h) = s3_request("GET", bucket, "", &q);
                    let (_, _, body) = self.send("GET", &u, &h)?;
                    let xml = String::from_utf8_lossy(&body);
                    for (k, s) in xml_all(&xml, "Key").into_iter().zip(xml_all(&xml, "Size")) {
                        out.push((t.sibling(&k), s.parse()?));
                    }
                    token = xml_all(&xml, "NextContinuationToken").into_iter().next();
                    if token.is_none() {
                        break;
                    }
                }
            }
            Target::Gcs { bucket, key } => {
                let mut page: Option<String> = None;
                let auth = self
                    .gcs_token()?
                    .map(|t| ("authorization".to_string(), format!("Bearer {t}")));
                loop {
                    let mut u = format!(
                        "{}/storage/v1/b/{bucket}/o?prefix={}",
                        gcs_base(),
                        enc(key, false)
                    );
                    if let Some(p) = &page {
                        u += &format!("&pageToken={}", enc(p, false));
                    }
                    let (_, _, body) = self.send("GET", &u, &auth.clone().into_iter().collect())?;
                    let v: serde_json::Value = serde_json::from_slice(&body)?;
                    for item in v["items"].as_array().into_iter().flatten() {
                        out.push((
                            t.sibling(item["name"].as_str().unwrap_or("")),
                            item["size"].as_str().unwrap_or("0").parse()?,
                        ));
                    }
                    page = v["nextPageToken"].as_str().map(String::from);
                    if page.is_none() {
                        break;
                    }
                }
            }
            Target::Azure { container, key } => {
                let mut marker: Option<String> = None;
                loop {
                    let mut q = vec![
                        ("restype", "container".to_string()),
                        ("comp", "list".to_string()),
                        ("prefix", key.clone()),
                    ];
                    if let Some(m) = &marker {
                        q.push(("marker", m.clone()));
                    }
                    let (u, h) = self.azure_request("GET", container, "", &q, &[])?;
                    let (_, _, body) = self.send("GET", &u, &h)?;
                    let xml = String::from_utf8_lossy(&body);
                    for (k, s) in xml_all(&xml, "Name")
                        .into_iter()
                        .zip(xml_all(&xml, "Content-Length"))
                    {
                        out.push((t.sibling(&k), s.parse()?));
                    }
                    marker = xml_all(&xml, "NextMarker")
                        .into_iter()
                        .next()
                        .filter(|m| !m.is_empty());
                    if marker.is_none() {
                        break;
                    }
                }
            }
            Target::Hf {
                kind,
                repo,
                revision,
                path,
            } => {
                let mut u = Some(format!(
                    "{}/api/{kind}/{repo}/tree/{revision}/{}?recursive=true",
                    hf_endpoint(),
                    enc(path.trim_end_matches('/'), true)
                ));
                let auth: Headers = hf_token()
                    .filter(|_| !anonymous())
                    .map(|t| ("authorization".into(), format!("Bearer {t}")))
                    .into_iter()
                    .collect();
                while let Some(next) = u.take() {
                    let (_, hs, body) = self.send("GET", &next, &auth)?;
                    let v: serde_json::Value = serde_json::from_slice(&body)?;
                    for e in v
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|e| e["type"] == "file")
                    {
                        out.push((
                            t.sibling(e["path"].as_str().unwrap_or("")),
                            e["size"].as_u64().unwrap_or(0),
                        ));
                    }
                    // Pagination: `Link: <url>; rel="next"`.
                    u = header(&hs, "link")
                        .and_then(|l| l.split(',').find(|p| p.contains("rel=\"next\"")))
                        .and_then(|p| {
                            p.split_once('<')
                                .and_then(|(_, r)| r.split_once('>'))
                                .map(|(u, _)| u.to_string())
                        });
                }
            }
        }
        out.sort();
        Ok(out)
    }
}
