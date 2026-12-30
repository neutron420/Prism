//! Universal, zero-network, secret-redacting connection URI parser.
//!
//! Parses pasted URIs for PostgreSQL, MySQL/MariaDB, MSSQL/SQL Server, Redis/`rediss`,
//! MongoDB/`mongodb+srv` (delegating to [`crate::mongo_uri`]), and SQLite/`file` so
//! `ConnectionDialogView` can pre-fill forms without storing raw connection strings or
//! logging credentials.
//!
//! Note: `s3://` and `minio://` URIs are intentionally omitted because Prism's existing
//! `ServiceKind::Minio` profile model expects an HTTP(S) endpoint URL plus access/secret keys
//! rather than a bucket URI.

use std::fmt;

use crate::mongo_uri;
use crate::profile::{Environment, ServiceKind, TlsMode};

/// Parsed connection details extracted from a pasted URI.
///
/// The custom [`fmt::Debug`] implementation redacts `password` unconditionally.
#[derive(Clone, PartialEq, Eq)]
pub struct ParsedConnectionUri {
    /// Target service kind.
    pub kind: ServiceKind,
    /// Suggested display name derived from the host or database path.
    pub suggested_name: String,
    /// Best-effort environment classification (`Prod` when host looks like production).
    pub suggested_environment: Option<Environment>,
    /// Host name, IPv4 literal, bracketed IPv6 literal, or sanitized MongoDB URI.
    pub host: String,
    /// Explicit or default network port (`None` for SQLite, `mongodb+srv`, or multi-host URIs).
    pub port: Option<u16>,
    /// Optional database, catalog, or Redis logical DB index.
    pub database: Option<String>,
    /// Optional MongoDB authentication database (`authSource`).
    pub auth_source: Option<String>,
    /// Percent-decoded username, when present.
    pub username: Option<String>,
    /// Percent-decoded password, when present. Never formatted by [`fmt::Debug`].
    pub password: Option<String>,
    /// Local filesystem path or `:memory:` for SQLite connections.
    pub local_file_path: Option<String>,
    /// Mapped TLS enforcement mode.
    pub tls_mode: TlsMode,
    /// Whether the URI requested Windows integrated authentication (MSSQL).
    pub windows_auth: bool,
    /// Whether the URI hinted at read-only access (or matched production naming).
    pub read_only_hint: bool,
    /// Safe, non-secret driver notices to display in the UI.
    pub notices: Vec<String>,
}

impl fmt::Debug for ParsedConnectionUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParsedConnectionUri")
            .field("kind", &self.kind)
            .field("suggested_name", &self.suggested_name)
            .field("suggested_environment", &self.suggested_environment)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("auth_source", &self.auth_source)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("local_file_path", &self.local_file_path)
            .field("tls_mode", &self.tls_mode)
            .field("windows_auth", &self.windows_auth)
            .field("read_only_hint", &self.read_only_hint)
            .field("notices", &self.notices)
            .finish()
    }
}

/// Safe parse error guaranteed never to echo password or raw URI contents.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UriParseError {
    /// Input was empty or whitespace-only.
    #[error("Connection URI must not be empty.")]
    Empty,
    /// Input contained ASCII control characters.
    #[error("Connection URI contains invalid control characters.")]
    ControlCharacters,
    /// Scheme is missing or unsupported.
    #[error(
        "Unsupported URI scheme `{0}`. Supported: postgres, postgresql, mysql, mariadb, mssql, \
         sqlserver, redis, rediss, mongodb, mongodb+srv, sqlite, file."
    )]
    UnsupportedScheme(String),
    /// Network URI lacked a host name.
    #[error("Connection URI is missing a host name.")]
    MissingHost,
    /// Authority or IPv6 host syntax was malformed.
    #[error("Connection URI has a malformed host or authority.")]
    MalformedHost,
    /// Raw `@` appeared in the path where it could confuse host vs credentials.
    #[error(
        "Connection URI contains an unescaped `@` in the path; percent-encode special characters \
         (for example `@` as `%40`)."
    )]
    UnescapedAtInPath,
    /// Raw `#` appeared in the authority (or SQLite file path) where it would truncate a password or path.
    #[error(
        "Connection URI contains an unescaped `#`; percent-encode special characters in \
         usernames, passwords, and file paths (for example `#` as `%23`)."
    )]
    UnescapedHash,
    /// Port was empty, non-numeric, `0`, or above `65535`.
    #[error("Connection URI has an invalid port (expected 1..=65535).")]
    InvalidPort,
    /// Percent-encoding or UTF-8 decoding failed.
    #[error("Connection URI contains invalid percent-encoding or UTF-8.")]
    InvalidEncoding,
    /// SQLite URI carried a non-local remote authority.
    #[error("SQLite URIs must point to a local file path or `:memory:`.")]
    RemoteSqliteHost,
    /// MongoDB URI failed validation via [`crate::mongo_uri`].
    #[error("{0}")]
    InvalidMongoUri(String),
}

/// Parses a pasted connection URI without performing any network I/O.
pub fn parse_connection_uri(raw: &str) -> Result<ParsedConnectionUri, UriParseError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(UriParseError::Empty);
    }
    if trimmed.chars().any(|ch| ch.is_control()) {
        return Err(UriParseError::ControlCharacters);
    }

    if let Some((scheme, rest)) = trimmed.split_once("://") {
        let lower = scheme.to_ascii_lowercase();
        return match lower.as_str() {
            "postgres" | "postgresql" => parse_postgres(rest),
            "mysql" | "mariadb" => parse_mysql(rest),
            "mssql" | "sqlserver" => parse_mssql(rest),
            "redis" => parse_redis(rest, false),
            "rediss" => parse_redis(rest, true),
            "mongodb" | "mongodb+srv" => parse_mongo(trimmed),
            "sqlite" => parse_sqlite(rest, true),
            "file" => parse_sqlite(rest, true),
            other => Err(UriParseError::UnsupportedScheme(sanitize_scheme_label(
                other,
            ))),
        };
    }

    if let Some(rest) = strip_prefix_ignore_ascii_case(trimmed, "file:") {
        return parse_sqlite(rest, false);
    }
    if let Some(rest) = strip_prefix_ignore_ascii_case(trimmed, "sqlite:") {
        return parse_sqlite(rest, false);
    }

    Err(UriParseError::UnsupportedScheme("(none)".to_string()))
}

fn sanitize_scheme_label(scheme: &str) -> String {
    let safe: String = scheme
        .chars()
        .take(24)
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
        .collect();
    if safe.is_empty() {
        "(invalid)".to_string()
    } else {
        safe
    }
}

fn strip_prefix_ignore_ascii_case<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    if input.len() >= prefix.len() && input[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&input[prefix.len()..])
    } else {
        None
    }
}

struct ParsedParts {
    username: Option<String>,
    password: Option<String>,
    host: String,
    port: Option<u16>,
    path: String,
    query: Vec<(String, String)>,
}

fn has_unescaped_hash_in_authority(rest: &str) -> bool {
    let before_slash_or_query = rest
        .find(['/', '?'])
        .map(|idx| &rest[..idx])
        .unwrap_or(rest);
    before_slash_or_query.contains('#')
}

fn split_standard_uri(rest: &str) -> Result<ParsedParts, UriParseError> {
    if has_unescaped_hash_in_authority(rest) {
        return Err(UriParseError::UnescapedHash);
    }
    let (before_query, raw_query) = rest.split_once('?').unwrap_or((rest, ""));
    let (authority, raw_path) = match before_query.find('/') {
        Some(idx) => (&before_query[..idx], &before_query[idx + 1..]),
        None => (before_query, ""),
    };
    let (path, _) = raw_path.split_once('#').unwrap_or((raw_path, ""));
    let (raw_query, _) = raw_query.split_once('#').unwrap_or((raw_query, ""));
    if authority.is_empty() {
        return Err(UriParseError::MissingHost);
    }
    if path.contains('@') {
        return Err(UriParseError::UnescapedAtInPath);
    }

    // Split at the LAST `@` so raw unencoded `@` characters inside passwords still parse cleanly.
    let (raw_userinfo, raw_hostport) = match authority.rsplit_once('@') {
        Some((userinfo, hostport)) => (Some(userinfo), hostport),
        None => (None, authority),
    };
    if raw_hostport.is_empty() {
        return Err(UriParseError::MissingHost);
    }

    let (username, password) = match raw_userinfo {
        Some(userinfo) => {
            let (raw_user, raw_pass) = match userinfo.split_once(':') {
                Some((u, p)) => (u, Some(p)),
                None => (userinfo, None),
            };
            let user = percent_decode_strict(raw_user)?;
            let pass = match raw_pass {
                Some(p) => Some(percent_decode_strict(p)?),
                None => None,
            };
            (Some(user), pass)
        }
        None => (None, None),
    };

    let (host, port) = parse_host_port(raw_hostport)?;
    let decoded_path = if path.is_empty() {
        String::new()
    } else {
        percent_decode_strict(path)?
    };
    let query = parse_query_pairs(raw_query)?;

    Ok(ParsedParts {
        username,
        password,
        host,
        port,
        path: decoded_path,
        query,
    })
}

fn parse_host_port(raw: &str) -> Result<(String, Option<u16>), UriParseError> {
    if raw.is_empty() {
        return Err(UriParseError::MissingHost);
    }
    if let Some(after_bracket) = raw.strip_prefix('[') {
        let (addr, tail) = after_bracket
            .split_once(']')
            .ok_or(UriParseError::MalformedHost)?;
        if addr.is_empty() || addr.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(UriParseError::MalformedHost);
        }
        let host = format!("[{addr}]");
        if tail.is_empty() {
            return Ok((host, None));
        }
        let port_str = tail.strip_prefix(':').ok_or(UriParseError::MalformedHost)?;
        return Ok((host, Some(parse_port(port_str)?)));
    }

    if raw.contains('[') || raw.contains(']') {
        return Err(UriParseError::MalformedHost);
    }
    let colons = raw.matches(':').count();
    match colons {
        0 => {
            if raw.chars().any(char::is_whitespace) {
                return Err(UriParseError::MalformedHost);
            }
            Ok((raw.to_string(), None))
        }
        1 => {
            let (host, port_str) = raw.split_once(':').ok_or(UriParseError::MalformedHost)?;
            if host.is_empty() || host.chars().any(char::is_whitespace) {
                return Err(UriParseError::MissingHost);
            }
            Ok((host.to_string(), Some(parse_port(port_str)?)))
        }
        _ => Err(UriParseError::MalformedHost),
    }
}

fn parse_port(raw: &str) -> Result<u16, UriParseError> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(UriParseError::InvalidPort);
    }
    match raw.parse::<u16>() {
        Ok(port) if port > 0 => Ok(port),
        _ => Err(UriParseError::InvalidPort),
    }
}

fn parse_query_pairs(raw_query: &str) -> Result<Vec<(String, String)>, UriParseError> {
    let mut pairs = Vec::new();
    for pair in raw_query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        pairs.push((percent_decode_strict(k)?, percent_decode_strict(v)?));
    }
    Ok(pairs)
}

fn find_param<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

fn percent_decode_strict(input: &str) -> Result<String, UriParseError> {
    let raw = input.as_bytes();
    let mut bytes = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' {
            if i + 2 >= raw.len() {
                return Err(UriParseError::InvalidEncoding);
            }
            let (Some(hi), Some(lo)) = (hex_nibble(raw[i + 1]), hex_nibble(raw[i + 2])) else {
                return Err(UriParseError::InvalidEncoding);
            };
            bytes.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        bytes.push(raw[i]);
        i += 1;
    }
    String::from_utf8(bytes).map_err(|_| UriParseError::InvalidEncoding)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn split_label_tokens<'a>(slice: &[&'a str]) -> Vec<&'a str> {
    slice
        .iter()
        .flat_map(|label| label.split(['-', '_', ':']))
        .filter(|t| !t.is_empty())
        .collect()
}

fn suggest_environment(host: &str) -> Option<Environment> {
    let lower = host.to_ascii_lowercase();
    let trimmed = lower.trim_matches(['[', ']']);
    let labels: Vec<&str> = trimmed.split('.').filter(|l| !l.is_empty()).collect();

    let all_tokens = split_label_tokens(&labels);
    if all_tokens
        .iter()
        .any(|t| matches!(*t, "prod" | "production" | "prd"))
    {
        return Some(Environment::Prod);
    }

    let non_tld_labels = if labels.len() >= 2 {
        &labels[..labels.len() - 1]
    } else {
        &labels[..]
    };
    let non_tld_tokens = split_label_tokens(non_tld_labels);
    if non_tld_tokens
        .iter()
        .any(|t| matches!(*t, "staging" | "stage"))
    {
        return Some(Environment::Test);
    }

    // Require at least one subdomain level (`db.qa.example.com`, `db.test.internal`) so
    // registrable names like `test.com` or `.test` TLDs are not misclassified.
    if labels.len() >= 3
        && non_tld_tokens
            .iter()
            .any(|t| matches!(*t, "qa" | "uat" | "test"))
    {
        return Some(Environment::Test);
    }
    None
}

fn suggest_name(host: &str, database: Option<&str>) -> String {
    if let Some(db) = database.map(str::trim).filter(|d| !d.is_empty()) {
        return db.to_string();
    }
    let clean = host.trim_matches(['[', ']']);
    clean
        .split('.')
        .next()
        .filter(|part| !part.is_empty())
        .unwrap_or(clean)
        .to_string()
}

fn first_non_empty_segment(path: &str) -> Option<String> {
    let seg = path.split('/').next().unwrap_or("").trim();
    (!seg.is_empty()).then(|| seg.to_string())
}

fn parse_postgres(rest: &str) -> Result<ParsedConnectionUri, UriParseError> {
    let parts = split_standard_uri(rest)?;
    let mut notices = Vec::new();
    let mut tls_mode = TlsMode::Prefer;

    if let Some(mode) = find_param(&parts.query, "sslmode") {
        tls_mode = match mode.trim().to_ascii_lowercase().as_str() {
            "disable" | "allow" => TlsMode::Disable,
            "prefer" => TlsMode::Prefer,
            "require" => {
                notices.push(
                    "TLS Require selected (switch to Verify Full to validate server certificates)."
                        .to_string(),
                );
                TlsMode::Require
            }
            "verify-ca" | "verify-full" => TlsMode::VerifyFull,
            _ => {
                notices.push(format!(
                    "Unrecognized sslmode `{mode}`; defaulted to Prefer."
                ));
                TlsMode::Prefer
            }
        };
    }

    if let Some(cb) = find_param(&parts.query, "channel_binding") {
        notices.push(format!(
            "channel_binding={cb} noted; Prism connects over rustls TLS + SCRAM."
        ));
    }

    let database = first_non_empty_segment(&parts.path).or_else(|| {
        find_param(&parts.query, "dbname")
            .or_else(|| find_param(&parts.query, "database"))
            .map(str::to_string)
    });
    let suggested_environment = suggest_environment(&parts.host);
    let read_only_hint = suggested_environment == Some(Environment::Prod)
        || find_param(&parts.query, "read_only")
            .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");

    Ok(ParsedConnectionUri {
        kind: ServiceKind::Postgres,
        suggested_name: suggest_name(&parts.host, database.as_deref()),
        suggested_environment,
        port: Some(parts.port.unwrap_or(5432)),
        host: parts.host,
        database,
        auth_source: None,
        username: parts.username.filter(|u| !u.is_empty()),
        password: parts.password,
        local_file_path: None,
        tls_mode,
        windows_auth: false,
        read_only_hint,
        notices,
    })
}

fn parse_mysql(rest: &str) -> Result<ParsedConnectionUri, UriParseError> {
    let parts = split_standard_uri(rest)?;
    let mut notices = Vec::new();
    let mut tls_mode = TlsMode::Prefer;

    if let Some(mode) = find_param(&parts.query, "ssl-mode") {
        tls_mode = match mode.trim().to_ascii_uppercase().as_str() {
            "DISABLED" => TlsMode::Disable,
            "PREFERRED" => TlsMode::Prefer,
            "REQUIRED" => TlsMode::Require,
            "VERIFY_CA" | "VERIFY_IDENTITY" => TlsMode::VerifyFull,
            _ => {
                notices.push(format!(
                    "Unrecognized ssl-mode `{mode}`; defaulted to Prefer."
                ));
                TlsMode::Prefer
            }
        };
    } else if let Some(tls) = find_param(&parts.query, "tls") {
        tls_mode = match tls.trim().to_ascii_lowercase().as_str() {
            "false" | "0" => TlsMode::Disable,
            "preferred" => TlsMode::Prefer,
            "skip-verify" => TlsMode::Require,
            "true" | "1" => TlsMode::VerifyFull,
            _ => TlsMode::Prefer,
        };
    } else if let Some(ssl) = find_param(&parts.query, "ssl") {
        tls_mode = if ssl.eq_ignore_ascii_case("true") || ssl == "1" {
            TlsMode::Require
        } else if ssl.eq_ignore_ascii_case("false") || ssl == "0" {
            TlsMode::Disable
        } else {
            TlsMode::Prefer
        };
    }

    let database = first_non_empty_segment(&parts.path);
    let suggested_environment = suggest_environment(&parts.host);
    let read_only_hint = suggested_environment == Some(Environment::Prod);

    Ok(ParsedConnectionUri {
        kind: ServiceKind::MySql,
        suggested_name: suggest_name(&parts.host, database.as_deref()),
        suggested_environment,
        port: Some(parts.port.unwrap_or(3306)),
        host: parts.host,
        database,
        auth_source: None,
        username: parts.username.filter(|u| !u.is_empty()),
        password: parts.password,
        local_file_path: None,
        tls_mode,
        windows_auth: false,
        read_only_hint,
        notices,
    })
}

fn parse_mssql(rest: &str) -> Result<ParsedConnectionUri, UriParseError> {
    let parts = split_standard_uri(rest)?;
    let mut tls_mode = TlsMode::Prefer;

    let encrypt = find_param(&parts.query, "encrypt").map(|v| v.to_ascii_lowercase());
    let trust = find_param(&parts.query, "trustServerCertificate").map(|v| v.to_ascii_lowercase());
    if encrypt.as_deref() == Some("false") {
        tls_mode = TlsMode::Disable;
    } else if encrypt.as_deref() == Some("true") {
        tls_mode = if trust.as_deref() == Some("true") {
            TlsMode::Require
        } else {
            TlsMode::VerifyFull
        };
    }

    let windows_auth = find_param(&parts.query, "integratedSecurity")
        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");
    let database = first_non_empty_segment(&parts.path)
        .or_else(|| find_param(&parts.query, "database").map(str::to_string));
    let suggested_environment = suggest_environment(&parts.host);
    let read_only_hint = suggested_environment == Some(Environment::Prod);

    Ok(ParsedConnectionUri {
        kind: ServiceKind::Mssql,
        suggested_name: suggest_name(&parts.host, database.as_deref()),
        suggested_environment,
        port: Some(parts.port.unwrap_or(1433)),
        host: parts.host,
        database,
        auth_source: None,
        username: if windows_auth {
            None
        } else {
            parts.username.filter(|u| !u.is_empty())
        },
        password: if windows_auth { None } else { parts.password },
        local_file_path: None,
        tls_mode,
        windows_auth,
        read_only_hint,
        notices: Vec::new(),
    })
}

fn parse_redis(rest: &str, secure: bool) -> Result<ParsedConnectionUri, UriParseError> {
    let parts = split_standard_uri(rest)?;
    let mut notices = Vec::new();
    let mut tls_mode = if secure {
        TlsMode::VerifyFull
    } else {
        TlsMode::Disable
    };

    if secure {
        let insecure = find_param(&parts.query, "insecure")
            .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1")
            || find_param(&parts.query, "ssl_cert_reqs")
                .is_some_and(|v| v.eq_ignore_ascii_case("none"));
        if insecure {
            tls_mode = TlsMode::Require;
            notices.push(
                "TLS mode set to Require (encrypted without hostname verification) because the \
                 URI requested insecure TLS; switch to Verify Full to validate the server \
                 certificate and hostname."
                    .to_string(),
            );
        }
    }

    let database = first_non_empty_segment(&parts.path);
    if let Some(db) = &database
        && db.parse::<u32>().is_err()
    {
        notices.push(format!("Redis DB path `{db}` is not a numeric index."));
    }

    let suggested_environment = suggest_environment(&parts.host);
    let read_only_hint = suggested_environment == Some(Environment::Prod);

    Ok(ParsedConnectionUri {
        kind: ServiceKind::Redis,
        suggested_name: suggest_name(&parts.host, None),
        suggested_environment,
        port: Some(parts.port.unwrap_or(6379)),
        host: parts.host,
        database,
        auth_source: None,
        // Redis ACL passwords frequently omit the username (`redis://:secret@host:6379/0`).
        username: parts.username.filter(|u| !u.is_empty()),
        password: parts.password,
        local_file_path: None,
        tls_mode,
        windows_auth: false,
        read_only_hint,
        notices,
    })
}

fn sanitize_mongo_error(message: String) -> String {
    match message.as_str() {
        "not a MongoDB URI"
        | "MongoDB URI is missing a host"
        | "mongodb+srv:// URIs must contain exactly one host"
        | "mongodb+srv:// URIs must not specify a port"
        | "MongoDB URI contains an unescaped `@`; percent-encode special characters in usernames and passwords (for example `@` as `%40`)"
        | "MongoDB URI contains an empty host"
        | "invalid IPv6 host in MongoDB URI"
        | "invalid host in MongoDB URI"
        | "IPv6 hosts in MongoDB URI must be enclosed in brackets"
        | "MongoDB URI has an empty port"
        | "MongoDB URI has an invalid port"
        | "MongoDB URI contains invalid percent-encoded UTF-8" => message,
        _ => "Invalid MongoDB connection URI.".to_string(),
    }
}

fn parse_mongo(uri: &str) -> Result<ParsedConnectionUri, UriParseError> {
    if let Some((_, rest)) = uri.split_once("://")
        && has_unescaped_hash_in_authority(rest)
    {
        return Err(UriParseError::UnescapedHash);
    }
    let (sanitized, user, password) = mongo_uri::split_userinfo(uri)
        .map_err(|err| UriParseError::InvalidMongoUri(sanitize_mongo_error(err)))?;
    let parsed_hosts = mongo_uri::hosts(&sanitized)
        .map_err(|err| UriParseError::InvalidMongoUri(sanitize_mongo_error(err)))?;
    let is_srv = mongo_uri::is_srv_uri(&sanitized);
    let database = mongo_uri::database(&sanitized);
    let auth_source = mongo_uri::query_param(&sanitized, "authSource");

    let tls_param = mongo_uri::query_param(&sanitized, "tls")
        .or_else(|| mongo_uri::query_param(&sanitized, "ssl"))
        .map(|v| v.to_ascii_lowercase());
    let tls_mode = match tls_param.as_deref() {
        Some("false") | Some("0") => TlsMode::Disable,
        Some("true") | Some("1") => TlsMode::VerifyFull,
        _ if is_srv => TlsMode::VerifyFull,
        _ => TlsMode::Prefer,
    };

    let first_host = parsed_hosts
        .first()
        .map(|h| h.split(':').next().unwrap_or(h))
        .unwrap_or("mongodb");
    let suggested_environment = suggest_environment(first_host);
    let read_only_hint = suggested_environment == Some(Environment::Prod);

    Ok(ParsedConnectionUri {
        kind: ServiceKind::MongoDb,
        suggested_name: suggest_name(first_host, database.as_deref()),
        suggested_environment,
        // Store the credential-free sanitized MongoDB URI so existing provider handling works unchanged.
        host: sanitized,
        port: None,
        database,
        auth_source,
        username: user.filter(|u| !u.is_empty()),
        password,
        local_file_path: None,
        tls_mode,
        windows_auth: false,
        read_only_hint,
        notices: Vec::new(),
    })
}

fn parse_sqlite(rest: &str, had_slashes: bool) -> Result<ParsedConnectionUri, UriParseError> {
    let (before_query, raw_query_and_fragment) = rest.split_once('?').unwrap_or((rest, ""));
    if before_query.contains('#') {
        return Err(UriParseError::UnescapedHash);
    }
    let raw_path_section = before_query;
    let (raw_query, _) = raw_query_and_fragment
        .split_once('#')
        .unwrap_or((raw_query_and_fragment, ""));
    let query = parse_query_pairs(raw_query)?;
    let read_only_hint = find_param(&query, "mode").is_some_and(|v| v.eq_ignore_ascii_case("ro"));

    let path_str = if had_slashes {
        if raw_path_section.eq_ignore_ascii_case(":memory:") {
            ":memory:".to_string()
        } else if let Some(after_slash) = raw_path_section.strip_prefix('/') {
            // `sqlite:///path` or `sqlite:///C:/dir/db.sqlite`
            normalize_sqlite_path(&percent_decode_strict(after_slash)?)
        } else if let Some(after_local) =
            strip_prefix_ignore_ascii_case(raw_path_section, "localhost/")
        {
            normalize_sqlite_path(&percent_decode_strict(after_local)?)
        } else {
            return Err(UriParseError::RemoteSqliteHost);
        }
    } else if raw_path_section.eq_ignore_ascii_case(":memory:") {
        ":memory:".to_string()
    } else {
        normalize_sqlite_path(&percent_decode_strict(raw_path_section)?)
    };

    if path_str.is_empty() {
        return Err(UriParseError::MissingHost);
    }

    let name = if path_str == ":memory:" {
        "sqlite-memory".to_string()
    } else {
        path_str
            .rsplit(['/', '\\'])
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("sqlite")
            .to_string()
    };

    Ok(ParsedConnectionUri {
        kind: ServiceKind::Sqlite,
        suggested_name: name,
        suggested_environment: None,
        host: path_str.clone(),
        port: None,
        database: None,
        auth_source: None,
        username: None,
        password: None,
        local_file_path: Some(path_str),
        tls_mode: TlsMode::Disable,
        windows_auth: false,
        read_only_hint,
        notices: Vec::new(),
    })
}

/// Normalizes Unix paths (`tmp/app.db` -> `/tmp/app.db`) and Windows drive paths
/// (`C:/data/app.db` -> `C:\data\app.db`).
fn normalize_sqlite_path(decoded: &str) -> String {
    if decoded.eq_ignore_ascii_case(":memory:") {
        return ":memory:".to_string();
    }
    let bytes = decoded.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
    {
        return decoded.replace('/', "\\");
    }
    if decoded.starts_with('/') || decoded.starts_with('\\') {
        decoded.to_string()
    } else {
        format!("/{decoded}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_postgres_neon_uri_and_redacts_debug() {
        let secret = "s3cr3t!Password#1";
        let uri = "postgresql://app_user:s3cr3t!Password%231@ep-example-pooler.us-east-2.aws.neon.tech/appdb?sslmode=require&channel_binding=require";
        let parsed = parse_connection_uri(uri).expect("postgres URI parses");
        assert_eq!(parsed.kind, ServiceKind::Postgres);
        assert_eq!(parsed.host, "ep-example-pooler.us-east-2.aws.neon.tech");
        assert_eq!(parsed.port, Some(5432));
        assert_eq!(parsed.database.as_deref(), Some("appdb"));
        assert_eq!(parsed.username.as_deref(), Some("app_user"));
        assert_eq!(parsed.password.as_deref(), Some(secret));
        assert_eq!(parsed.tls_mode, TlsMode::Require);
        assert!(
            parsed
                .notices
                .iter()
                .any(|n| n.contains("channel_binding=require"))
        );

        let dbg = format!("{parsed:?}");
        assert!(dbg.contains("<redacted>"));
        assert!(!dbg.contains(secret));
        assert!(!dbg.contains("s3cr3t"));

        // Raw unencoded `#` in authority is explicitly rejected (never silently truncated).
        let raw_hash_err =
            parse_connection_uri("postgresql://app_user:topSecret#1@db.example/app").unwrap_err();
        assert_eq!(raw_hash_err, UriParseError::UnescapedHash);
        assert!(!raw_hash_err.to_string().contains("topSecret"));
        assert!(!raw_hash_err.to_string().contains("app_user"));

        // Numeric password before `#` must NOT be misparsed as `host=user, port=1234`.
        let numeric_hash_err =
            parse_connection_uri("postgresql://app_user:1234#56@db.example/app").unwrap_err();
        assert_eq!(numeric_hash_err, UriParseError::UnescapedHash);
        assert!(!numeric_hash_err.to_string().contains("1234"));
    }

    #[test]
    fn environment_heuristic_avoids_false_positives_and_prefers_prod() {
        assert_eq!(suggest_environment("database.company.com"), None);
        assert_eq!(suggest_environment("aqua.company.com"), None);
        assert_eq!(suggest_environment("app.test"), None);
        assert_eq!(suggest_environment("test.com"), None);
        assert_eq!(
            suggest_environment("sql.staging.internal"),
            Some(Environment::Test)
        );
        assert_eq!(
            suggest_environment("db.qa.company.com"),
            Some(Environment::Test)
        );
        assert_eq!(
            suggest_environment("db.prod-test.example.com"),
            Some(Environment::Prod)
        );
    }

    #[test]
    fn mongo_errors_are_whitelisted_and_never_leak_secrets() {
        assert_eq!(
            sanitize_mongo_error("unexpected leaked secret=hunter2".to_string()),
            "Invalid MongoDB connection URI."
        );
        let err = parse_connection_uri("mongodb://app:s3cr3t#1@cluster.example/db").unwrap_err();
        assert_eq!(err, UriParseError::UnescapedHash);
        assert!(!err.to_string().contains("s3cr3t"));

        let srv_err =
            parse_connection_uri("mongodb+srv://app:s3cr3t@cluster.example:27017/db").unwrap_err();
        assert!(matches!(srv_err, UriParseError::InvalidMongoUri(_)));
        assert!(!srv_err.to_string().contains("s3cr3t"));
    }

    #[test]
    fn rediss_insecure_query_downgrades_only_to_require_with_clear_warning() {
        let parsed =
            parse_connection_uri("rediss://default:tok@cache.example:6380/0?insecure=true")
                .unwrap();
        assert_eq!(parsed.tls_mode, TlsMode::Require);
        assert!(parsed.notices.iter().any(|n| n.contains("Require")
            && n.contains("hostname verification")
            && n.contains("Verify Full")));
    }

    #[test]
    fn handles_percent_encoded_and_raw_at_passwords_without_leaking() {
        let encoded = "postgres://admin%40corp:p%40ss%3A%2F%3F%23word@db.prod.example.com:6432/orders?sslmode=verify-full";
        let parsed = parse_connection_uri(encoded).unwrap();
        assert_eq!(parsed.username.as_deref(), Some("admin@corp"));
        assert_eq!(parsed.password.as_deref(), Some("p@ss:/?#word"));
        assert_eq!(parsed.port, Some(6432));
        assert_eq!(parsed.tls_mode, TlsMode::VerifyFull);
        assert_eq!(parsed.suggested_environment, Some(Environment::Prod));
        assert!(parsed.read_only_hint);

        // Raw unencoded `@` inside password splits on the LAST `@`.
        let raw_at = "postgres://reader:my@raw@pass@127.0.0.1:5432/dev";
        let parsed = parse_connection_uri(raw_at).unwrap();
        assert_eq!(parsed.username.as_deref(), Some("reader"));
        assert_eq!(parsed.password.as_deref(), Some("my@raw@pass"));
        assert_eq!(parsed.host, "127.0.0.1");

        // Raw `@` in path is rejected so host/credentials stay unambiguous.
        let err = parse_connection_uri("postgres://user:secret123/ab@evil.host").unwrap_err();
        assert_eq!(err, UriParseError::UnescapedAtInPath);
        assert!(!err.to_string().contains("secret123"));
    }

    #[test]
    fn parses_ipv4_and_ipv6_hosts_and_rejects_bad_ports() {
        let v4 =
            parse_connection_uri("mysql://root:pw@192.168.1.10:3307/shop?ssl-mode=VERIFY_IDENTITY")
                .unwrap();
        assert_eq!(v4.kind, ServiceKind::MySql);
        assert_eq!(v4.host, "192.168.1.10");
        assert_eq!(v4.port, Some(3307));
        assert_eq!(v4.tls_mode, TlsMode::VerifyFull);

        let v6 = parse_connection_uri("mariadb://u:p@[::1]:3308/analytics").unwrap();
        assert_eq!(v6.kind, ServiceKind::MySql);
        assert_eq!(v6.host, "[::1]");
        assert_eq!(v6.port, Some(3308));

        let v6_default = parse_connection_uri("postgres://u:p@[2001:db8::1]/db").unwrap();
        assert_eq!(v6_default.host, "[2001:db8::1]");
        assert_eq!(v6_default.port, Some(5432));

        assert!(matches!(
            parse_connection_uri("postgres://u:secret@2001:db8::1/db"),
            Err(UriParseError::MalformedHost)
        ));
        assert!(matches!(
            parse_connection_uri("postgres://u:secret@host:0/db"),
            Err(UriParseError::InvalidPort)
        ));
        assert!(matches!(
            parse_connection_uri("postgres://u:secret@host:70000/db"),
            Err(UriParseError::InvalidPort)
        ));
        assert!(matches!(
            parse_connection_uri("postgres://u:secret@host:/db"),
            Err(UriParseError::InvalidPort)
        ));
    }

    #[test]
    fn parses_mssql_redis_rediss_and_empty_redis_username() {
        let mssql = parse_connection_uri(
            "sqlserver://sa:p@db.staging.internal:14330/erp?encrypt=true&trustServerCertificate=false",
        )
        .unwrap();
        assert_eq!(mssql.kind, ServiceKind::Mssql);
        assert_eq!(mssql.port, Some(14330));
        assert_eq!(mssql.tls_mode, TlsMode::VerifyFull);
        assert_eq!(mssql.suggested_environment, Some(Environment::Test));

        let win =
            parse_connection_uri("mssql://sql.internal/master?integratedSecurity=true").unwrap();
        assert!(win.windows_auth);
        assert_eq!(win.username, None);
        assert_eq!(win.password, None);

        let redis = parse_connection_uri("redis://:acl-secret@127.0.0.1:6379/2").unwrap();
        assert_eq!(redis.kind, ServiceKind::Redis);
        assert_eq!(redis.username, None);
        assert_eq!(redis.password.as_deref(), Some("acl-secret"));
        assert_eq!(redis.database.as_deref(), Some("2"));
        assert_eq!(redis.tls_mode, TlsMode::Disable);

        let rediss = parse_connection_uri("rediss://default:tok@cache.upstash.io:6380/0").unwrap();
        assert_eq!(rediss.tls_mode, TlsMode::VerifyFull);
        assert_eq!(rediss.username.as_deref(), Some("default"));
    }

    #[test]
    fn delegates_mongodb_and_srv_uris_without_persisting_credentials() {
        let srv = parse_connection_uri(
            "mongodb+srv://admin:s3cr3t@cluster0.example.net/shop?authSource=admin&retryWrites=true",
        )
        .unwrap();
        assert_eq!(srv.kind, ServiceKind::MongoDb);
        assert!(!srv.host.contains("s3cr3t"));
        assert!(!mongo_uri::has_userinfo(&srv.host));
        assert_eq!(srv.username.as_deref(), Some("admin"));
        assert_eq!(srv.password.as_deref(), Some("s3cr3t"));
        assert_eq!(srv.database.as_deref(), Some("shop"));
        assert_eq!(srv.auth_source.as_deref(), Some("admin"));
        assert_eq!(srv.tls_mode, TlsMode::VerifyFull);
        assert_eq!(srv.port, None);
    }

    #[test]
    fn parses_sqlite_memory_unix_and_windows_paths() {
        let mem = parse_connection_uri("sqlite:///:memory:").unwrap();
        assert_eq!(mem.kind, ServiceKind::Sqlite);
        assert_eq!(mem.local_file_path.as_deref(), Some(":memory:"));

        let unix = parse_connection_uri("sqlite:///tmp/my%20app.db?mode=ro").unwrap();
        assert_eq!(unix.local_file_path.as_deref(), Some("/tmp/my app.db"));
        assert!(unix.read_only_hint);

        let win = parse_connection_uri("sqlite:///C:/Users/dev/app.sqlite").unwrap();
        assert_eq!(
            win.local_file_path.as_deref(),
            Some(r"C:\Users\dev\app.sqlite")
        );

        let file = parse_connection_uri("file::memory:").unwrap();
        assert_eq!(file.local_file_path.as_deref(), Some(":memory:"));

        assert_eq!(
            parse_connection_uri("sqlite://remote-host/db.sqlite").unwrap_err(),
            UriParseError::RemoteSqliteHost
        );
    }

    #[test]
    fn rejects_invalid_schemes_control_chars_and_bad_encoding_safely() {
        assert_eq!(
            parse_connection_uri("   ").unwrap_err(),
            UriParseError::Empty
        );
        assert_eq!(
            parse_connection_uri("postgres://u:p\n@host/db").unwrap_err(),
            UriParseError::ControlCharacters
        );
        assert!(matches!(
            parse_connection_uri("ftp://u:secret@host/file"),
            Err(UriParseError::UnsupportedScheme(_))
        ));
        assert!(matches!(
            parse_connection_uri("s3://my-bucket/prefix"),
            Err(UriParseError::UnsupportedScheme(_))
        ));
        for bad in [
            "postgres://u:bad%ZZpass@host/db",
            "postgres://u:bad%A@host/db",
            "postgres://u:%FF@host/db",
        ] {
            let err = parse_connection_uri(bad).unwrap_err();
            assert_eq!(err, UriParseError::InvalidEncoding, "{bad}");
            assert!(!err.to_string().contains("bad"), "{err}");
        }
    }
}
