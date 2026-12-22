# 0006: Remote I/O client

- **Status**: accepted
- **Date**: 2026-12-21 (choice made by the user on 2026-12-19, recorded on #31)
- **Owner**: INFRA; sign-off: ARCH (Jason Graham)
- **Issue**: #31 (M0-41); evidence from #21 (M0-25)

## Context

Ingest and `LOAD FROM` read `http(s)://`, `s3://`, `gs://`, `az://`, and `hf://` URLs, with credentials from each provider's standard chain and Parquet footers and row groups fetched by range (architecture §2.2, §2.8). The client is the largest dependency the project has considered, and it is the first candidate for a loadable extension (§6.6). PLAN's criterion: binary size, provider coverage, credential chains.

## Options

| Option | Summary | Pros | Cons |
| :--- | :--- | :--- | :--- |
| **object_store** (`aws`, `gcp`, `azure`, `http`) | Apache Arrow's object-store crate | Smallest library covering three clouds and HTTP; the `parquet` crate's async I/O path; shares tokio and hyper with decision 0005 | No AWS profiles, SSO, or `credential_process`; no Hugging Face store; lists by path segment |
| OpenDAL | Apache data-access layer | Whole AWS chain; native Hugging Face | 2.6× the size; errors on a range past the end; anonymous Azure needs `skip_signature` |
| Provider SDKs | aws-sdk-s3, google-cloud-storage, azure_storage_blob, hf-hub | Each provider's own chain | Largest; four APIs; the Azure SDK has no Shared Key; GCS listing over gRPC; hf-hub has no ranges |
| Minimal client | ureq plus hand-written SigV4, Shared Key, GCS and Hub APIs | Smallest; passes every read test | The missing credential sources are the most security-sensitive code in the area |

## Measurements

[`spikes/remote`](../spikes/remote/README.md), spike measurements on `ref-mac` (M2), commit `2a002b8`, against the M0-17 servers and emulators (`corpus/serve`, `spikes/remote/emulators`) and anonymous public data. Raw results: `spikes/remote/results/build-ref-mac.jsonl`, `local-ref-mac.jsonl`, `public-ref-mac.jsonl`.

| Metric | object_store | OpenDAL | SDKs | minimal |
| :--- | ---: | ---: | ---: | ---: |
| Stripped binary added | 6.4 MB | 16.4 MB | 19.7 MB | **3.4 MB** |
| Crates linked | 116 | 236 | 302 | **39** |
| Clean build / rebuild after an edit | 64 s / 16 s | 107 s / 42 s | 196 s / 101 s | **32 s / 7 s** |
| Head, range, whole read on all local cases | all but GCS emulator path encoding (real GCS works) | all | all but Azure account key | all |
| Range reads fetch only the requested bytes | yes | yes | yes | yes |
| S3 profile file | **fails** after 3.1 s of instance-metadata retries | works | works | works |
| List a key prefix that isn't a directory (7 objects) | **0** | 7 | 7 | 7 |
| Hugging Face listing | **no store** | works | works | works |

## Decision

**object_store** with features `aws`, `gcp`, `azure`, and `http`, plus a thin HopGraph layer:

- **AWS profiles and SSO**: a `CredentialProvider` that reads profile files, the SSO token cache, and `credential_process`, or aws-config behind it if its size is acceptable inside the extension.
- **Hugging Face**: `resolve` URLs through the HTTP store with an `HF_TOKEN` bearer header, plus the Hub's tree API for listing.
- **Globs**: list the directory, then filter names by pattern, because object_store lists by path segment.

It ships in the remote extension once extensions load from disk (§6.6); until then it is built in. Keep rustls; choose its crypto provider (aws-lc, which needs cmake and a C compiler on every build machine including Windows, or ring) in M1.

## Consequences and doc changes

- [x] architecture.md §2.2 (Remote row) and §6.6: name the client and its layer
- [x] PLAN.md M0 decisions table: links this record
- [ ] M2: the credential layer gets tests for each source against `corpus/serve`, including a profile-only setup that must not wait on instance metadata
- [ ] M1: aws-lc or ring for rustls
