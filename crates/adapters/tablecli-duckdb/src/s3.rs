//! S3 for the Files adapter (ADR 0016): the bucket is listed one level at a
//! time with the AWS SDK, whose credential chain (environment, profiles,
//! SSO, roles, or a key from the keychain) also feeds DuckDB: the resolved
//! credentials become a DuckDB S3 secret, renewed before they expire.

use std::time::{Duration, SystemTime};

use aws_sdk_s3::config::ProvideCredentials;
use aws_sdk_s3::error::{DisplayErrorContext, ProvideErrorMetadata, SdkError};
use tablecli_core::{ConnectConfig, Error, Result};

use crate::files::Item;

pub(crate) const REGION: &str = "region";
pub(crate) const PROFILE: &str = "profile";
pub(crate) const ENDPOINT: &str = "endpoint";
pub(crate) const ACCESS_KEY: &str = "access_key_id";
pub(crate) const SECRET_KEY: &str = "secret_access_key";

/// Region used when none is configured anywhere (S3-compatible stores
/// usually ignore it).
const DEFAULT_REGION: &str = "us-east-1";

/// Temporary credentials are renewed this long before they expire.
const RENEW_BEFORE: Duration = Duration::from_secs(5 * 60);

/// `s3://bucket/some/prefix`: the bucket, and the prefix with a trailing
/// slash (empty for the whole bucket).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct S3Url {
    pub(crate) bucket: String,
    pub(crate) prefix: String,
}

impl S3Url {
    pub(crate) fn parse(url: &str) -> Option<Self> {
        let rest = url
            .strip_prefix("s3://")
            .or_else(|| url.strip_prefix("S3://"))?;
        let rest = rest.split(['?', '#']).next().unwrap_or(rest);
        let (bucket, prefix) = rest.split_once('/').unwrap_or((rest, ""));
        if bucket.is_empty() {
            return None;
        }
        let prefix = prefix.trim_matches('/');
        Some(Self {
            bucket: bucket.to_owned(),
            prefix: if prefix.is_empty() {
                String::new()
            } else {
                format!("{prefix}/")
            },
        })
    }

    /// `s3://bucket/prefix/rel`.
    pub(crate) fn location(&self, rel: &str) -> String {
        format!("s3://{}/{}{rel}", self.bucket, self.prefix)
    }
}

/// A connected bucket.
pub(crate) struct S3 {
    pub(crate) url: S3Url,
    client: aws_sdk_s3::Client,
    credentials: aws_sdk_s3::config::SharedCredentialsProvider,
    region: String,
    /// DuckDB's endpoint (`host:port`) and whether it uses TLS, for an
    /// S3-compatible store; `None` for AWS.
    endpoint: Option<(String, bool)>,
    runtime: tokio::runtime::Runtime,
}

impl std::fmt::Debug for S3 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

impl S3 {
    /// Loads the AWS configuration and checks the bucket can be listed.
    pub(crate) fn connect(url: S3Url, config: &ConnectConfig) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| Error::Connect(format!("cannot start the S3 client: {e}")))?;
        // rustls + ring, as the other adapters (no second TLS stack).
        let http = aws_smithy_http_client::Builder::new()
            .tls_provider(aws_smithy_http_client::tls::Provider::Rustls(
                aws_smithy_http_client::tls::rustls_provider::CryptoMode::Ring,
            ))
            .build_https();
        let mut loader =
            aws_config::defaults(aws_config::BehaviorVersion::latest()).http_client(http);
        if let Some(region) = config.get(REGION) {
            loader = loader.region(aws_config::Region::new(region.to_owned()));
        }
        if let Some(profile) = config.get(PROFILE) {
            loader = loader.profile_name(profile);
        }
        let endpoint_url = config.get(ENDPOINT).map(str::to_owned);
        if let Some(endpoint) = &endpoint_url {
            loader = loader.endpoint_url(endpoint);
        }
        if let (Some(id), Some(secret)) = (config.get(ACCESS_KEY), config.secret_str(SECRET_KEY)) {
            loader = loader.credentials_provider(aws_sdk_s3::config::Credentials::new(
                id, secret, None, None, "tablecli",
            ));
        }
        let sdk = runtime.block_on(loader.load());
        let region = sdk
            .region()
            .map_or_else(|| DEFAULT_REGION.to_owned(), ToString::to_string);
        let credentials = sdk.credentials_provider().ok_or_else(|| {
            Error::Connect(
                "No AWS credentials: set an AWS profile, an access key, or AWS_ACCESS_KEY_ID"
                    .into(),
            )
        })?;
        let mut s3 =
            aws_sdk_s3::config::Builder::from(&sdk).region(aws_config::Region::new(region.clone()));
        // S3-compatible stores are addressed by path (`host/bucket/key`).
        if endpoint_url.is_some() {
            s3 = s3.force_path_style(true);
        }
        let client = aws_sdk_s3::Client::from_conf(s3.build());
        let endpoint = endpoint_url.as_deref().map(duckdb_endpoint);
        let this = Self {
            url,
            client,
            credentials,
            region,
            endpoint,
            runtime,
        };
        // Fail now, clearly, rather than at the first expand.
        this.list_page("", None, 1)?;
        Ok(this)
    }

    /// One page of the listing under `rel` (relative to the connection's
    /// prefix, ending in `/` or empty): folders and data files, and the
    /// token for the next page.
    fn list_page(
        &self,
        rel: &str,
        token: Option<String>,
        max: i32,
    ) -> Result<(Vec<Item>, Option<String>)> {
        let prefix = format!("{}{rel}", self.url.prefix);
        let out = self
            .runtime
            .block_on(
                self.client
                    .list_objects_v2()
                    .bucket(&self.url.bucket)
                    .prefix(&prefix)
                    .delimiter("/")
                    .max_keys(max)
                    .set_continuation_token(token)
                    .send(),
            )
            .map_err(|e| list_error(&self.url, &e))?;
        let mut items = Vec::new();
        for p in out.common_prefixes() {
            if let Some(name) = p
                .prefix()
                .and_then(|p| p.strip_prefix(&prefix))
                .map(|n| n.trim_end_matches('/'))
                .filter(|n| !n.is_empty())
            {
                items.push(Item::Folder(name.to_owned()));
            }
        }
        for o in out.contents() {
            if let Some(name) = o
                .key()
                .and_then(|k| k.strip_prefix(&prefix))
                .filter(|n| !n.is_empty() && !n.contains('/'))
                .filter(|n| crate::files::data_extension(n).is_some())
            {
                let size = o.size().and_then(|s| u64::try_from(s).ok()).unwrap_or(0);
                items.push(Item::File(name.to_owned(), size));
            }
        }
        let next = out
            .is_truncated()
            .unwrap_or(false)
            .then(|| out.next_continuation_token().map(str::to_owned))
            .flatten();
        Ok((items, next))
    }

    /// Folders and data files directly under `rel`, at most `max` (then
    /// `true`: there are more).
    pub(crate) fn list(&self, rel: &str, max: usize) -> Result<(Vec<Item>, bool)> {
        let mut items = Vec::new();
        let mut token = None;
        loop {
            let (page, next) = self.list_page(rel, token, 1000)?;
            items.extend(page);
            match next {
                Some(t) if items.len() <= max => token = Some(t),
                Some(_) => return Ok((items, true)),
                None => return Ok((items, false)),
            }
        }
    }

    /// The `CREATE SECRET` giving DuckDB the credentials resolved now, and
    /// when they expire (temporary credentials).
    pub(crate) fn secret_sql(&self) -> Result<(String, Option<SystemTime>)> {
        let creds = self
            .runtime
            .block_on(self.credentials.provide_credentials())
            .map_err(|e| {
                Error::Connect(format!(
                    "No AWS credentials: {}. Set an AWS profile, an access key, or AWS_ACCESS_KEY_ID",
                    DisplayErrorContext(&e)
                ))
            })?;
        let q = |s: &str| format!("'{}'", s.replace('\'', "''"));
        let mut sql = format!(
            "CREATE OR REPLACE SECRET tablecli_s3 (TYPE s3, KEY_ID {}, SECRET {}, REGION {}, SCOPE {}",
            q(creds.access_key_id()),
            q(creds.secret_access_key()),
            q(&self.region),
            q(&format!("s3://{}", self.url.bucket)),
        );
        if let Some(token) = creds.session_token() {
            sql.push_str(&format!(", SESSION_TOKEN {}", q(token)));
        }
        if let Some((host, tls)) = &self.endpoint {
            sql.push_str(&format!(
                ", ENDPOINT {}, URL_STYLE 'path', USE_SSL {tls}",
                q(host)
            ));
        }
        sql.push(')');
        Ok((sql, creds.expiry()))
    }

    /// Whether credentials expiring at `expiry` should be renewed now.
    pub(crate) fn needs_renewal(expiry: Option<SystemTime>) -> bool {
        expiry.is_some_and(|e| e <= SystemTime::now() + RENEW_BEFORE)
    }
}

/// `http://localhost:9000/` → (`localhost:9000`, no TLS).
fn duckdb_endpoint(url: &str) -> (String, bool) {
    let (tls, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (!scheme.eq_ignore_ascii_case("http"), rest),
        None => (true, url),
    };
    (rest.trim_end_matches('/').to_owned(), tls)
}

/// A listing error, said in words.
fn list_error<E: ProvideErrorMetadata + std::error::Error + 'static, R: std::fmt::Debug>(
    url: &S3Url,
    e: &SdkError<E, R>,
) -> Error {
    let bucket = &url.bucket;
    let message = match e {
        SdkError::DispatchFailure(_) | SdkError::TimeoutError(_) => format!(
            "Couldn't reach S3 for bucket {bucket}: check the network and the Endpoint URL ({})",
            DisplayErrorContext(e)
        ),
        _ => match e.code() {
            Some("NoSuchBucket") => {
                format!("No bucket named {bucket} (check the Region and Endpoint URL)")
            }
            Some("AccessDenied" | "AllAccessDisabled") => format!(
                "Access denied to s3://{bucket}/{}: these credentials can't list it",
                url.prefix
            ),
            Some(
                "InvalidAccessKeyId" | "SignatureDoesNotMatch" | "ExpiredToken" | "InvalidToken",
            ) => {
                format!(
                    "S3 refused the credentials ({}): check the access key, secret or AWS profile",
                    e.code().unwrap_or_default()
                )
            }
            Some("PermanentRedirect" | "AuthorizationHeaderMalformed") => {
                format!("Bucket {bucket} is in another region: set Region on this connection")
            }
            _ => format!("S3: {}", DisplayErrorContext(e)),
        },
    };
    Error::Connect(message)
}

/// A DuckDB error on S3 data, with what to do about it.
pub(crate) fn explain_duckdb_error(message: &str) -> String {
    let hint = if message.contains("Failed to download extension")
        || message.contains("Extension Autoloading Error")
    {
        Some(
            "S3 needs DuckDB's httpfs extension, downloaded once (about 20 MB) from DuckDB's \
             extension repository: connect to the internet once, or copy it into \
             ~/.duckdb/extensions.",
        )
    } else if message.contains("HTTP 403") {
        Some("Access denied: check this connection's credentials, Region and Endpoint URL.")
    } else if message.contains("HTTP 404") {
        Some("Not found: the file may have been moved or deleted (r refreshes the catalog).")
    } else {
        None
    };
    match hint {
        Some(h) => format!("{message}\n\n{h}"),
        None => message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let u = S3Url::parse("s3://data/sales/2026/").expect("url");
        assert_eq!(
            (u.bucket.as_str(), u.prefix.as_str()),
            ("data", "sales/2026/")
        );
        assert_eq!(u.location("jan.csv"), "s3://data/sales/2026/jan.csv");
        let whole = S3Url::parse("s3://data").expect("bucket");
        assert_eq!(whole.prefix, "");
        assert_eq!(whole.location("x.csv"), "s3://data/x.csv");
        assert_eq!(
            S3Url::parse("s3://data/a?region=x").map(|u| u.prefix),
            Some("a/".into())
        );
        assert_eq!(S3Url::parse("s3://"), None);
        assert_eq!(S3Url::parse("/local/path"), None);
    }

    #[test]
    fn endpoints_for_duckdb() {
        assert_eq!(
            duckdb_endpoint("http://localhost:9000/"),
            ("localhost:9000".into(), false)
        );
        assert_eq!(
            duckdb_endpoint("https://s3.example.com"),
            ("s3.example.com".into(), true)
        );
        assert_eq!(duckdb_endpoint("minio:9000"), ("minio:9000".into(), true));
    }

    #[test]
    fn errors_say_what_to_do() {
        assert!(explain_duckdb_error("Extension Autoloading Error: …").contains("httpfs"));
        assert!(
            explain_duckdb_error("HTTP GET error (HTTP 403 Forbidden)").contains("credentials")
        );
        assert_eq!(explain_duckdb_error("Binder Error: x"), "Binder Error: x");
        let soon = SystemTime::now() + Duration::from_secs(60);
        let later = SystemTime::now() + Duration::from_secs(3600);
        assert!(S3::needs_renewal(Some(soon)));
        assert!(!S3::needs_renewal(Some(later)));
        assert!(!S3::needs_renewal(None));
    }
}
