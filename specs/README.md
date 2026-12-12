# Specifications

Reference specifications written in M0. Each one is normative for implementation and must stay consistent with [architecture.md](../architecture.md); M0-43 ([#33](https://github.com/jasonsgraham/hopgraph/issues/33)) reviews all of them. Start a new spec from [_template.md](_template.md).

| Spec | Task | Owner | Status |
| :--- | :--- | :--- | :--- |
| [`settings.md`](settings.md) | M0-10 [#8](https://github.com/jasonsgraham/hopgraph/issues/8) | PY | draft |
| [`ingest-spec.md`](ingest-spec.md), with [`ingest-spec.schema.json`](ingest-spec.schema.json) | M0-11 [#9](https://github.com/jasonsgraham/hopgraph/issues/9) | ING | draft |
| [`bundle-format.md`](bundle-format.md) | M0-12 [#10](https://github.com/jasonsgraham/hopgraph/issues/10), finalized in M0-40 [#30](https://github.com/jasonsgraham/hopgraph/issues/30) | STOR | draft |
| [`extension-abi.md`](extension-abi.md), with [`extension-abi.h`](extension-abi.h) | M0-13 [#11](https://github.com/jasonsgraham/hopgraph/issues/11) | ARCH | draft |
| [`web-api.md`](web-api.md), with [`web-api.openapi.yaml`](web-api.openapi.yaml) and the mock server in [`web/mock/`](../web/mock/) | M0-14 [#12](https://github.com/jasonsgraham/hopgraph/issues/12) | FE | draft |
| [`python-runtime.md`](python-runtime.md), enforced by [`.github/scripts/check-python`](../.github/scripts/check-python) | [#44](https://github.com/jasonsgraham/hopgraph/issues/44) | PY | v0 |
