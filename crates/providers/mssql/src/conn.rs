//! TCP/TDS connection setup and driver error mapping.
//!
//! tiberius is runtime independent and expects a `futures` `AsyncRead`/`AsyncWrite`. A Tokio
//! `TcpStream` wrapped with `compat_write()` provides both. Named instances are resolved through
//! the SQL Browser service by `TcpStream::connect_named`.

use std::time::Duration;

use prism_core::{CoreError, CoreResult};
use tiberius::error::Error as TiberiusError;
use tiberius::{Client, Config, SqlBrowser};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

/// Client type used throughout the provider.
pub type MssqlClient = Client<Compat<TcpStream>>;

/// Deadline for TCP and TDS connection setup.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Opens a TDS connection, following a single server routing redirect.
pub async fn connect(config: &Config) -> CoreResult<MssqlClient> {
    connect_with_target(config, None).await
}

/// Opens a TDS connection using an optional override TCP address (for SSH tunnels) while keeping
/// `config`'s host for `rustls` TLS SNI and certificate hostname verification.
///
/// # Routing Redirects Over SSH Tunnels
///
/// If SQL Server responds with a `Routing` token (for example on Azure SQL or Availability Group
/// listeners) on the first attempt, `current_tcp_addr` is cleared so Prism never reuses a stale
/// tunnel address, and `current.host`/`current.port` are updated to the routed target so TLS
/// hostname verification checks the server-supplied host. The retried connection dials the routed
/// `host:port` **directly** and therefore leaves the SSH tunnel (`prism-provider-mssql` has no
/// handle to `prism-tunnel`). On bastion-only private networks where the routed address is not
/// directly reachable, the redirected retry will fail.
pub async fn connect_with_target(
    config: &Config,
    tcp_addr: Option<&str>,
) -> CoreResult<MssqlClient> {
    let mut current = config.clone();
    let mut current_tcp_addr = tcp_addr.map(str::to_string);
    let mut direct = false;

    for attempt in 0..2 {
        let stream = connect_tcp(&current, current_tcp_addr.as_deref(), direct).await?;
        let result = tokio::time::timeout(
            CONNECT_TIMEOUT,
            Client::connect(current.clone(), stream.compat_write()),
        )
        .await
        .map_err(|_| CoreError::Timeout)?;

        match result {
            Ok(client) => return Ok(client),
            Err(TiberiusError::Routing { host, port }) if attempt == 0 => {
                let was_tunneled = current_tcp_addr.take().is_some();
                if was_tunneled {
                    tracing::warn!(
                        %host,
                        port,
                        "SQL Server redirected a tunneled connection; cleared the stale SSH \
                         tunnel address and retrying directly to the routed host:port"
                    );
                } else {
                    tracing::info!(%host, port, "SQL Server redirected the connection");
                }
                current.host(host);
                current.port(port);
                // `Config` has no public way to clear `instance_name`; connect directly to the
                // routed address instead of asking the SQL Browser again.
                direct = true;
            }
            Err(err) => return Err(map_tiberius_error(err)),
        }
    }

    Err(CoreError::Connection(
        "SQL Server requested more than one routing redirect".to_string(),
    ))
}

/// Opens the raw TCP stream for the first connection, a tunnel override, or a routed retry.
async fn connect_tcp(
    config: &Config,
    tcp_addr: Option<&str>,
    direct: bool,
) -> CoreResult<TcpStream> {
    let address = config.get_addr();
    let stream = if let Some(tunnel_addr) = tcp_addr {
        tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(tunnel_addr))
            .await
            .map_err(|_| CoreError::Timeout)?
            .map_err(|err| {
                CoreError::Connection(format!("could not connect to {tunnel_addr}: {err}"))
            })?
    } else if direct {
        tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(address.as_str()))
            .await
            .map_err(|_| CoreError::Timeout)?
            .map_err(|err| {
                CoreError::Connection(format!("could not connect to {address}: {err}"))
            })?
    } else {
        // `connect_named` is also the plain path when no instance name is configured; it resolves
        // the host, skips the SQL Browser lookup and disables Nagle's algorithm.
        tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect_named(config))
            .await
            .map_err(|_| CoreError::Timeout)?
            .map_err(map_tiberius_error)?
    };

    stream
        .set_nodelay(true)
        .map_err(|err| CoreError::Connection(format!("could not configure the socket: {err}")))?;
    Ok(stream)
}

/// Maps a tiberius error to a [`CoreError`] without leaking credentials.
pub fn map_tiberius_error(err: TiberiusError) -> CoreError {
    match err {
        TiberiusError::Server(token) => {
            let message = token.message().to_string();
            match token.code() {
                18456 | 18452 | 4060 => {
                    CoreError::Auth(format!("SQL Server authentication failed: {message}"))
                }
                229 | 230 | 916 => {
                    CoreError::Auth(format!("SQL Server permission denied: {message}"))
                }
                code => CoreError::Query(format!("{message} (SQL Server error {code})")),
            }
        }
        TiberiusError::Tls(message) => CoreError::Connection(format!("TLS error: {message}")),
        TiberiusError::Routing { host, port } => CoreError::Connection(format!(
            "SQL Server requested a connection to {host}:{port}"
        )),
        other => CoreError::Connection(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_and_protocol_errors_are_connection_failures() {
        assert!(matches!(
            map_tiberius_error(TiberiusError::Routing {
                host: "other".to_string(),
                port: 1433,
            }),
            CoreError::Connection(_)
        ));
        assert!(matches!(
            map_tiberius_error(TiberiusError::Protocol("bad packet".into())),
            CoreError::Connection(_)
        ));
    }

    #[test]
    fn tls_errors_are_connection_failures() {
        assert!(matches!(
            map_tiberius_error(TiberiusError::Tls("handshake failed".to_string())),
            CoreError::Connection(_)
        ));
    }
}
