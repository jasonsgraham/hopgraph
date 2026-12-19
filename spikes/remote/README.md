# Spike: remote I/O client (M0-25)

[#21](https://github.com/jasonsgraham/hopgraph/issues/21). This spike picks the client stack for remote inputs: `http(s)://`, `s3://`, `gs://`, `az://`, and `hf://` URLs (PLAN M0 decision "Remote I/O client"; architecture §2.2, M2). The criteria are binary size, provider coverage, credential chains, and range requests, tested against the M0-17 servers. It feeds M0-41. Per [spikes/README.md](../README.md), none of this code is carried into `crates/` unless a decision record says so.

## Candidates

Every candidate implements the same three operations ([`src/lib.rs`](src/lib.rs)):
- **`head`**: an object's size;
- **`get_range`**: bytes `a..b`, which is how a Parquet footer and its row groups are fetched;
- **`list`**: the objects under a prefix, recursively, which is how globs and directories expand.

Each builds its clients the way its library intends: from the provider's standard environment and config files. The spike adds only an anonymous switch and the HTTP auth that no standard covers.

| Client | Code | Lines | Libraries |
| :--- | :--- | ---: | :--- |
| **object_store** | [`src/c_objstore.rs`](src/c_objstore.rs) | 112 | object_store 0.14 (Apache Arrow) with its `aws`, `gcp`, `azure`, and `http` stores. Hugging Face goes through the HTTP store on `resolve` URLs, with `HF_TOKEN` |
| **OpenDAL** | [`src/c_opendal.rs`](src/c_opendal.rs) | 119 | OpenDAL 0.60 (Apache), with its `s3`, `gcs`, `azblob`, `http`, and `huggingface` services and default features |
| **SDKs** | [`src/c_sdk.rs`](src/c_sdk.rs) | 314 | aws-sdk-s3 1 with aws-config; google-cloud-storage 1 with google-cloud-auth; azure_storage_blob 1 with azure_identity; hf-hub 1; reqwest for HTTP and Hugging Face reads |
| **minimal** | [`src/c_minimal.rs`](src/c_minimal.rs) | 590 | ureq 3 (blocking, rustls) and hand-written provider code: S3 Signature V4, Azure Shared Key, the GCS JSON API, the Hugging Face tree API, and profile-file and ADC readers. This is the DuckDB httpfs approach |

Line counts are after `rustfmt`, excluding blank lines and comments.

## Method

- **Local runs**, against M0-17's servers plus two emulators started by [`emulators`](emulators):
  - `corpus/serve`: HTTP, anonymous and authenticated, and S3 (versitygw);
  - fake-gcs-server 1.56.1 for GCS, a release binary pinned by SHA-256;
  - Azurite 3.38.0 for Azure, through npx, version pinned.

  All four serve `corpus/fixtures/`.
- **Public runs**, anonymous, against real endpoints:
  - a SNAP file over HTTPS;
  - NOAA's `noaa-ghcn-pds` S3 bucket;
  - Google's `gcp-public-data-landsat` bucket;
  - Azure Open Datasets (`azureopendatastorage/nyctlc`);
  - the `stanfordnlp/imdb` dataset on Hugging Face.
- **Each case** ([`src/main.rs`](src/main.rs), `remote-spike check`) runs in a child process with the case's environment:
  - It reads the object's size, its last 8 bytes, the whole object, and a range running past the end.
  - It then lists a prefix.
  - For local endpoints, the child routes traffic through a counting TCP proxy ([`src/proxy.rs`](src/proxy.rs)), which records the bytes each operation fetched.
  - Local results are compared byte for byte with the fixture.
- **Credential sources** tested:
  - environment keys;
  - an AWS shared-credentials profile file (with the keys removed from the environment);
  - Azure account key and SAS token;
  - HTTP Bearer and Basic auth;
  - anonymous access.
- **Build** ([`measure-build`](measure-build)): each client alone, against a baseline without any client, with the M0-24 profile:
  - **Size**: the stripped release binary.
  - **Crates**: unique crates in `cargo tree`.
  - **Build time**: from clean, and after touching the spike's source.
- **Machine and results**: ref-mac (M2, macOS 26.7, Rust 1.100.1), 2026-12-19. Raw results are in [`results/`](results/).

## Results

### Build cost (ref-mac)

| | baseline | minimal | object_store | OpenDAL | SDKs |
| :--- | ---: | ---: | ---: | ---: | ---: |
| Stripped binary | 0.51 MB | 3.90 MB | 6.93 MB | 16.94 MB | 20.22 MB |
| **Added by the client** | | **+3.4 MB** | **+6.4 MB** | +16.4 MB | +19.7 MB |
| Crates linked (all, incl. build and proc-macro) | 16 (17) | 39 (47) | 116 (140) | 236 (269) | 302 (348) |
| C code built | none | aws-lc (cmake) | aws-lc (cmake) | aws-lc (cmake) | aws-lc (cmake) |
| Clean build | 5.6 s | 31.6 s | 64.4 s | 106.5 s | 196.4 s |
| Rebuild after an edit | 3.3 s | 7.3 s | 16.2 s | 41.7 s | 101.1 s |

**Notes on the build figures**:
- Most of minimal's 3.4 MB is TLS: rustls with the aws-lc crypto provider, which every candidate links in its default configuration.
- On macOS, all three library candidates also link system bindings: security-framework for certificates, plus system-configuration for proxies in OpenDAL and the SDKs.
- I tried turning off OpenDAL's default features. That saved 2.5 MB, but every request then failed, so the table keeps the defaults.

### Local servers and emulators

Columns: head / range / whole read / list. ✓ passes, ✗ fails, — no listing on that protocol.

| Case | object_store | OpenDAL | SDKs | minimal |
| :--- | :---: | :---: | :---: | :---: |
| HTTP, anonymous | ✓ ✓ ✓ — | ✓ ✓ ✓ — | ✓ ✓ ✓ — | ✓ ✓ ✓ — |
| HTTP, Bearer token | ✓ ✓ ✓ — | ✓ ✓ ✓ — | ✓ ✓ ✓ — | ✓ ✓ ✓ — |
| HTTP, Basic auth | ✓ ✓ ✓ — | ✓ ✓ ✓ — | ✓ ✓ ✓ — | ✓ ✓ ✓ — |
| HTTP, private without credentials: must be refused | refused (401) | refused | refused | refused |
| S3, keys in the environment | ✓ ✓ ✓ ✓ | ✓ ✓ ✓ ✓ | ✓ ✓ ✓ ✓ | ✓ ✓ ✓ ✓ |
| **S3, profile file** (`AWS_PROFILE`, shared credentials file) | **✗**: no profile support. It fell through to EC2 instance metadata: 10 retries, 3.1 s, then failed | ✓ ✓ ✓ ✓ | ✓ ✓ ✓ ✓ | ✓ ✓ ✓ ✓ |
| GCS emulator | ✗: object paths sent with `/` as `%2F`, which fake-gcs-server doesn't decode. Real GCS accepts them; see the public run | ✓ ✓ ✓ ✓ | ✓ ✓ ✓ ✗: listing goes through `StorageControl` over gRPC, which the emulator doesn't serve. Works on real GCS | ✓ ✓ ✓ ✓ |
| **Azure, account key** | ✓ ✓ ✓ ✓ | ✓ ✓ ✓ ✓ | **✗**: azure_storage_blob has no Shared Key support, and it refuses a token credential over plain HTTP | ✓ ✓ ✓ ✓ |
| Azure, SAS token | ✓ ✓ ✓ ✓ | ✓ ✓ ✓ ✓ | ✓ ✓ ✓ ✓ | ✓ ✓ ✓ ✓ |
| Range past the end of the object | returns the 4 bytes there | **error**: "reader got too little data" | returns the 4 bytes | returns the 4 bytes |

**Every client sends real range requests.** Reading the last 8 bytes of the 1,192-byte fixture fetched 313–818 bytes, headers included. Reading the whole object fetched 1,497–2,002 bytes. On every client and protocol the difference is exactly the 1,184 bytes not requested.

### Public data, anonymous

| Case | object_store | OpenDAL | SDKs | minimal |
| :--- | :---: | :---: | :---: | :---: |
| HTTPS (SNAP), head and range | ✓ | ✓ | ✓ | ✓ |
| S3 (NOAA): head, range, list of a directory (265 objects) | ✓ | ✓ | ✓ | ✓ |
| **S3, list a key prefix that isn't a directory** (`csv/by_year/176`, 7 objects) | **0 objects**: object_store lists by path segment, so `176` matches nothing | 7 | 7 | 7 |
| GCS (Landsat): head, range, list (14 objects) | ✓ | ✓ | ✓ | ✓ |
| Azure (Open Datasets): head, range, list (25 objects) | ✓ | ✓ (with `skip_signature`, finding 5) | ✓ | ✓ |
| Hugging Face (`stanfordnlp/imdb`): head and range, through the redirect to Hugging Face's Xet CDN | ✓ | ✓ | ✓ | ✓ |
| Hugging Face, list (3 files) | **✗**: no Hugging Face store | ✓ | ✓ | ✓ |

### Credential sources

T: tested here and works. ✗: tested here and fails. D: documented by the library, not tested here. ?: couldn't confirm from the documentation. –: not supported. Minimal covers only what [`c_minimal.rs`](src/c_minimal.rs) implements.

| Provider | Source | object_store | OpenDAL | SDKs | minimal |
| :--- | :--- | :---: | :---: | :---: | :---: |
| S3 | Keys in the environment | T | T | T | T |
| | Profile files (`~/.aws/credentials`, `AWS_PROFILE`) | ✗ | T | T | T |
| | SSO (`aws sso login`), `credential_process` | – | D | D | – |
| | Web identity (EKS IRSA), ECS container, EC2 instance metadata | D | D | D | – |
| | Assume role from a profile | – | D | D | – |
| | Anonymous | T | T | T | T |
| GCS | Service-account key file | D (`GOOGLE_SERVICE_ACCOUNT`; not `GOOGLE_APPLICATION_CREDENTIALS`) | D | D | – (needs RS256 signing) |
| | `gcloud auth application-default login` | D (well-known file) | D | D | code, untested |
| | Metadata server (GCE, GKE) | D | D | D | – |
| | Workload identity federation | – | ? | D | – |
| | Anonymous | T | T | T | T |
| Azure | Account key | T | T | ✗ | T |
| | SAS token | T | T | T | T |
| | Service principal (client secret) | D | D | D | – |
| | Managed identity, workload identity | D | ? | D | – |
| | Azure CLI | D (opt-in) | ? | D (`DeveloperToolsCredential`) | – |
| | Anonymous | T | T | T | T |
| Hugging Face | `HF_TOKEN` | our header | D | D | our header |
| | Anonymous | T | T | T | T |
| HTTP | Bearer, Basic | T | T | T | T |

## Findings

1. **The three libraries cost 6.4 MB (object_store), 16.4 MB (OpenDAL), and 19.7 MB (SDKs).**
   - **Crates**: 100, 220, and 286 more crates.
   - **Build times**: 64 s, 107 s, and 196 s from clean, and 16 s, 42 s, and 101 s per edit.
   - **The hand-written client**: 3.4 MB, mostly TLS that every option needs.
   - **For scale**: M0-24 measured the whole explorer server at 0.4–0.9 MB, so remote I/O is the heaviest dependency the project has considered. That is the case for making it a loadable extension (architecture §6.6), as already planned.
2. **Every candidate reads every provider with real range requests.**
   - **Correctness**: they all passed head, range, and whole-object reads against the local servers and the public endpoints.
   - **Ranges**: the byte counts show none of them fetches whole objects.
   - **Hugging Face's redirect** to its CDN is followed with the `Range` header kept, by all four.
   - **One edge case differs**: OpenDAL fails a read that runs past the end of the object, where the others return the bytes that exist. A Parquet reader asks for exact ranges, so this matters only for callers that guess lengths.
3. **The credential chains are where the candidates really differ.**
   - **object_store skips the AWS profile and SSO sources.** It reads keys, web identity, container, and instance credentials, but not `~/.aws` profiles, SSO, or `credential_process`. Those are the common setups on a laptop. A profile-only user gets a failure after 3 s of retrying instance metadata.
   - **OpenDAL and aws-config cover the whole AWS chain.**
   - **The Azure SDK has no Shared Key.** Account-key auth, the usual way to reach Azurite and many existing setups, isn't possible with it at all.
   - **The minimal client** reads keys and profile files. Every other source (SSO, instance metadata, web identity, managed identity, service-account JWTs) would be a separate implementation to write and keep secure.
4. **Listing semantics differ, and globs depend on them.**
   - **object_store lists by path segment**: a key prefix that isn't a directory (`by_year/176`) lists nothing.
   - **The others list by string prefix**, as S3 does.
   - **For object_store, glob expansion** (architecture §2.2) must list the directory and filter the names itself. That is a few lines, but they must be written knowing this.
   - **HTTP has no listing anywhere**: object_store tries WebDAV and fails. HTTP globs need an explicit list of files, as in DuckDB.
5. **Each library has gaps that need code around it.**
   - **object_store**:
     - no Hugging Face store; listing needs the Hub's tree API, which minimal implements in about 40 lines;
     - no AWS profiles, as above;
     - a GCS path encoding that fake-gcs-server rejects, though real GCS accepts it.
   - **OpenDAL**: anonymous Azure needs `skip_signature`. Without it, the signer looked for credentials for 77 s before failing.
   - **SDKs**:
     - four different APIs;
     - GCS listing needs a second client over gRPC;
     - hf-hub downloads whole files into its cache, so ranges go through reqwest;
     - the Azure SDK refuses account keys.
6. **object_store fits the rest of the stack.**
   - **Parquet**: the `parquet` crate's async reader reads through object_store directly. That is the path for `LOAD FROM` on remote Parquet, which fetches only the referenced columns and row groups (PLAN M2 acceptance).
   - **Async runtime**: object_store brings tokio and hyper, which M0-24's recommended server already uses. With both, the server adds 0.4 MB and one crate on top (M0-24 finding 1).

## Recommendation for M0-41

| Decision | Recommendation | Evidence |
| :--- | :--- | :--- |
| Remote I/O client | **object_store** (`aws`, `gcp`, `azure`, `http`), plus a thin layer of HopGraph code. Ship it in the remote extension when extensions load from disk (architecture §6.6); until then, built in | Smallest library that reads all three clouds and HTTP with real ranges (findings 1–2). It is the Parquet crate's I/O path and shares tokio and hyper with the M0-24 server (finding 6). It costs 2.6× less than OpenDAL and 3× less than the SDKs |
| The layer on top (all small, all needed) | **AWS profiles and SSO**: a `CredentialProvider` that reads profile files, the SSO token cache, and `credential_process`, or aws-config behind it if its size is acceptable inside the extension. **Hugging Face**: `resolve` URLs through the HTTP store, plus the Hub tree API for listing. **Globs**: list the directory, then filter by pattern (finding 4) | Findings 3–5 |
| TLS | Keep rustls. Decide aws-lc vs. ring in M1: aws-lc needs cmake and a C compiler on every build machine, Windows included | Build table |
| Not chosen | **OpenDAL**: the broadest coverage with no extra code (AWS chain, native Hugging Face), but 16.4 MB and 236 crates, and its past-the-end range error and anonymous-Azure delay. **SDKs**: largest, with four APIs and their own gaps. **Minimal**: smallest and passes every read test, but the credential chains it lacks are the most security-sensitive code in the area | Findings 1, 3, 5 |

## Use

```console
$ cargo build --release
$ corpus/serve -- spikes/remote/emulators -- spikes/remote/target/release/remote-spike check      # local
$ REMOTE_TEST_PUBLIC=1 spikes/remote/target/release/remote-spike check --cases public            # network
$ spikes/remote/target/release/remote-spike op --client opendal range hf://datasets/stanfordnlp/imdb/plain_text/test-00000-of-00001.parquet 0 4
$ spikes/remote/measure-build > results/build-$(hostname -s).jsonl     # about 10 minutes
```

`cargo test` covers URL parsing, the Hugging Face URL mapping, and the counting proxy offline. The comparison itself is the `check` runs above, whose results are in `results/`.
