# Daml-LF protobuf definitions

Copied verbatim from
[digital-asset/canton](https://github.com/digital-asset/canton) at commit
`4eab7a047040bb61798b66abde794c8cb27f7746` (2026-11-06), directory
`community/daml-lf/archive/src/main/protobuf/com/digitalasset/daml/lf/archive/`.

| file | package | content |
|---|---|---|
| `daml_lf.proto`  | `daml_lf`   | the envelope: `Archive` and `ArchivePayload` |
| `daml_lf2.proto` | `daml_lf_2` | the Daml-LF 2.x language (Daml SDK 3.x, Canton 3.x) |
| `daml_lf1.proto` | `daml_lf_1` | the Daml-LF 1.x language (Daml SDK 2.x); kept for reference, not compiled |

The protos used to live in the `digital-asset/daml` repo under
`sdk/daml-lf/archive/...`. They moved to the canton repo; the daml repo now
extracts them from the Maven artifact `com.daml:daml-lf-archive_2.13`
(see `sdk/compiler/daml-lf-proto/BUILD.bazel` there).

License: Apache-2.0, Copyright (c) Digital Asset (Switzerland) GmbH and/or its affiliates.
