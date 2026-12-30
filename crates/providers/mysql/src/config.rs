//! Translation of a Prism [`ConnectionProfile`] into `mysql_async` connection options.

use std::fmt;
use std::time::Duration;

use mysql_async::{Opts, OptsBuilder, SslOpts};
use prism_core::{
    AuthMethod, ConnectionProfile, CoreError, CoreResult, SecretStore, ServiceKind, TlsMode,
};

/// Default TCP port for MySQL / MariaDB.
pub const DEFAULT_PORT: u16 = 3306;

/// Default connection timeout.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Ensures `rustls` has the `ring` crypto provider installed before opening a TLS connection.
pub fn ensure_ring_provider() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Validated MySQL / MariaDB connection parameters with redacted `Debug` output.
#[derive(Clone)]
pub struct MySqlEndpoint {
    /// Target host name or IP address.
    pub host: String,
    /// TCP port.
    pub port: u16,
    /// Database user name.
    pub username: String,
    /// Password resolved from `SecretStore`.
    password: String,
    /// Optional default database.
    pub database: Option<String>,
    /// TLS policy.
    pub tls: TlsMode,
    /// Optional hostname override used for TLS certificate verification over SSH tunnels.
    pub tls_server_name: Option<String>,
}

impl fmt::Debug for MySqlEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MySqlEndpoint")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field(
                "password",
                &if self.password.is_empty() {
                    "<empty>"
                } else {
                    "<redacted>"
                },
            )
            .field("database", &self.database)
            .field("tls", &self.tls)
            .field("tls_server_name", &self.tls_server_name)
            .finish()
    }
}

impl MySqlEndpoint {
    /// Builds a validated endpoint from `profile` and `secrets`.
    pub fn from_profile(
        profile: &ConnectionProfile,
        secrets: &dyn SecretStore,
    ) -> CoreResult<Self> {
        if profile.kind != ServiceKind::MySql {
            return Err(CoreError::InvalidProfile(format!(
                "expected MySQL profile, got {}",
                profile.kind.label()
            )));
        }
        let host = profile.host.trim().to_string();
        if host.is_empty() {
            return Err(CoreError::InvalidProfile(
                "host must not be empty".to_string(),
            ));
        }
        let port = profile.port.unwrap_or(DEFAULT_PORT);
        let (username, secret_key) = match &profile.auth {
            AuthMethod::Credentials {
                username,
                secret_key,
            } => (username.trim().to_string(), secret_key),
            other => {
                return Err(CoreError::InvalidProfile(format!(
                    "MySQL does not support {} authentication",
                    other.kind().label()
                )));
            }
        };
        if username.is_empty() {
            return Err(CoreError::InvalidProfile(
                "username must not be empty".to_string(),
            ));
        }
        let password = secrets.get(secret_key)?.unwrap_or_default();
        let database = profile
            .database
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string);

        let tls_server_name = match profile
            .tls_server_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            Some(name) => {
                if name.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
                    return Err(CoreError::InvalidProfile(
                        "invalid TLS server name override".to_string(),
                    ));
                }
                Some(name.to_string())
            }
            None => None,
        };

        Ok(Self {
            host,
            port,
            username,
            password,
            database,
            tls: profile.tls,
            tls_server_name,
        })
    }

    /// Builds `mysql_async::Opts` honoring `use_tls` and certificate verification policy.
    pub fn opts(&self, use_tls: bool, verify_cert: bool) -> CoreResult<Opts> {
        let mut builder = OptsBuilder::default()
            .ip_or_hostname(self.host.clone())
            .tcp_port(self.port)
            .user(Some(self.username.clone()))
            .pass(Some(self.password.clone()))
            .prefer_socket(false);

        if let Some(db) = &self.database {
            builder = builder.db_name(Some(db.clone()));
        }

        if use_tls {
            let ssl_opts = if verify_cert {
                SslOpts::default().with_danger_tls_hostname_override(self.tls_server_name.clone())
            } else {
                SslOpts::default()
                    .with_danger_accept_invalid_certs(true)
                    .with_danger_skip_domain_validation(true)
            };
            builder = builder.ssl_opts(ssl_opts);
        } else {
            builder = builder.ssl_opts(None::<SslOpts>);
        }

        Ok(Opts::from(builder))
    }
}

/// Convenience helper returning `mysql_async::Opts` matching [`ConnectionProfile::tls`].
pub fn build_opts(profile: &ConnectionProfile, secrets: &dyn SecretStore) -> CoreResult<Opts> {
    let endpoint = MySqlEndpoint::from_profile(profile, secrets)?;
    match endpoint.tls {
        TlsMode::Disable => endpoint.opts(false, false),
        TlsMode::Prefer | TlsMode::Require => endpoint.opts(true, false),
        TlsMode::VerifyFull => endpoint.opts(true, true),
    }
}

#[cfg(test)]
mod tests {
    use prism_core::{Environment, InMemorySecretStore, SecretKey};
    use uuid::Uuid;

    use super::*;

    fn mysql_profile(tls: TlsMode) -> ConnectionProfile {
        let id = Uuid::new_v4();
        let mut profile = ConnectionProfile::new(
            "dev mysql",
            ServiceKind::MySql,
            Environment::Dev,
            "db.internal",
            AuthMethod::Credentials {
                username: "app".to_string(),
                secret_key: SecretKey::for_profile(id),
            },
        );
        profile.id = id;
        profile.tls = tls;
        profile.database = Some("shop".to_string());
        profile
    }

    #[test]
    fn endpoint_redacts_password_in_debug() {
        let profile = mysql_profile(TlsMode::VerifyFull);
        let secrets = InMemorySecretStore::new();
        secrets
            .set(profile.auth.secret_key().unwrap(), "super-secret-pw")
            .unwrap();
        let endpoint = MySqlEndpoint::from_profile(&profile, &secrets).unwrap();
        let debug = format!("{endpoint:?}");
        assert!(!debug.contains("super-secret-pw"));
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn opts_respect_tls_modes() {
        let secrets = InMemorySecretStore::new();
        let verify = MySqlEndpoint::from_profile(&mysql_profile(TlsMode::VerifyFull), &secrets)
            .unwrap()
            .opts(true, true)
            .unwrap();
        assert!(verify.ssl_opts().is_some());
        assert!(!verify.ssl_opts().unwrap().accept_invalid_certs());

        let require = MySqlEndpoint::from_profile(&mysql_profile(TlsMode::Require), &secrets)
            .unwrap()
            .opts(true, false)
            .unwrap();
        assert!(require.ssl_opts().is_some());
        assert!(require.ssl_opts().unwrap().accept_invalid_certs());

        let disable = MySqlEndpoint::from_profile(&mysql_profile(TlsMode::Disable), &secrets)
            .unwrap()
            .opts(false, false)
            .unwrap();
        assert!(disable.ssl_opts().is_none());
    }

    #[test]
    fn verify_full_applies_tls_server_name_override_without_weakening_checks() {
        let secrets = InMemorySecretStore::new();
        let mut profile = mysql_profile(TlsMode::VerifyFull);
        profile.host = "127.0.0.1".to_string();
        profile.port = Some(43306);
        profile.tls_server_name = Some("db.prod.internal".to_string());

        let opts = MySqlEndpoint::from_profile(&profile, &secrets)
            .unwrap()
            .opts(true, true)
            .unwrap();
        let ssl = opts.ssl_opts().expect("TLS options enabled");
        assert!(!ssl.accept_invalid_certs());
        assert!(!ssl.skip_domain_validation());
        assert_eq!(ssl.tls_hostname_override(), Some("db.prod.internal"));

        let mut invalid = profile;
        invalid.tls_server_name = Some("bad host\nname".to_string());
        assert!(matches!(
            MySqlEndpoint::from_profile(&invalid, &secrets),
            Err(CoreError::InvalidProfile(_))
        ));
    }
}
