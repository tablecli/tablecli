# 0016 — Folders and S3 buckets as sources: listed in the plugin, read by DuckDB

- **Status:** Accepted (2026-11-17)

## Context
Milestone 18 makes a local folder or an S3 bucket (or prefix) a catalog
root whose data files open like tables. DuckDB, in the `tablecli-duckdb`
plugin (ADR 0009), already reads CSV, TSV, Parquet and JSON locally and
over S3, including Hive partitions and Parquet metadata. Three questions
were open: how to list a folder one level at a time (the catalog is
lazy), how to authenticate to S3, and how DuckDB's S3 support ships.

A spike against an S3-compatible server in a container, with DuckDB 2.0
as the plugin ships it, found:

- `glob('s3://bucket/*')` returns the files at that level but **not the
  sub-folders**; `glob('s3://bucket/**')` lists every key below. Deriving
  folders from `**` costs one request per 1,000 keys: fine for 5,000 keys
  (about 0.2 s locally), unusable on a bucket with millions. Asking S3 for
  a one-level listing through DuckDB needs a deprecated setting.
- An S3 listing with a `/` delimiter (ListObjectsV2) returns folders and
  files of one level in milliseconds and pages with a continuation token.
- DuckDB fetches its signed `httpfs` extension (about 20 MB) on the first
  S3 query and caches it; `INSTALL httpfs` ahead takes about 1.4 s once,
  after which S3 works offline. Offline with nothing cached, the query
  fails with a technical "Extension Autoloading Error".
- DuckDB S3 secrets take a key, secret and session token, a region, an
  endpoint and a URL style, which covers S3-compatible stores. A wrong key
  surfaces as a bare "HTTP 403 Forbidden".

## Decision
- **Listing happens in the plugin**, not through DuckDB: local folders with
  the standard library; S3 with the AWS SDK's ListObjectsV2 and a `/`
  delimiter, a page at a time, the catalog showing "N more" while there is
  a continuation token.
- **One credential chain**, the AWS SDK's (`aws-config`): environment,
  shared profiles, SSO, `credential_process`, container and instance
  roles; or an access key whose secret is in the OS keychain
  (`SecretStore`). The plugin resolves the credentials and gives them to
  DuckDB as an explicit S3 secret (key, secret, session token, region,
  endpoint, URL style), renewed before temporary credentials expire.
  Listing and reading therefore always use the same identity, and
  DuckDB's separate `aws` extension isn't needed. The secret is created
  inside the plugin, never written as SQL into the editor or history.
- **DuckDB's `httpfs` is fetched, not bundled:** the plugin runs
  `INSTALL httpfs` when an S3 source connects, so later use works offline.
  Its failures, and S3's 403/404 replies, are turned into messages that
  say what to do (connect once to fetch the extension; check the
  credentials, region or endpoint; the bucket doesn't exist).
- **Tests** use the SeaweedFS S3 gateway (Apache-2.0) in a container
  through `tablecli-testdb`, skipped without Docker as other servers, or
  an external endpoint from `TABLECLI_TEST_S3_ENDPOINT`. Tests create
  their buckets.

## Alternatives
- **Derive folders from `glob('**')`:** nothing to add, but listing cost
  grows with every key under the prefix; rejected for real buckets.
- **The `object_store` crate:** about 2.4 MB instead of 4.5 MB, and it
  also lists Google Cloud Storage and Azure, but it reads neither shared
  AWS profiles nor SSO, which most S3 users rely on. Worth revisiting when
  those clouds come (milestone 18 leaves them in the backlog).
- **DuckDB's `credential_chain` secret:** needs the `aws` extension (one
  more download) and the plugin still needs a client to list folders,
  with a second, possibly different, credential resolution.
- **Bundle `httpfs` into the plugin:** works offline from the first query,
  but every plugin user pays about 20 MB, and the extension's own
  dependencies (TLS, an HTTP stack) would be compiled in.

## Consequences
- The plugin grows by about 4.5 MB (the AWS SDK with rustls and `ring`,
  measured in a release build; no second TLS stack), from 43 MB to about
  47.5 MB. The main binary is unchanged.
- The first S3 source on a machine downloads the extension once (signed by
  DuckDB, cached under `~/.duckdb/extensions/`); offline machines need it
  copied there.
- MinIO's public container images are no longer pullable without an
  account, hence SeaweedFS for tests.
