//! SSH bastion client and loopback port forwarder using `russh` (`ring` backend only).

use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use prism_core::{CoreError, SshAuthMethod, SshTunnelConfig};
use russh::client::{self, AuthResult, Handle};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate, load_secret_key};
use tokio::io::copy_bidirectional;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::known_hosts::{HostKeyChallenge, HostKeyCheck, KnownHostsStore};

/// Timeout for SSH bastion handshake, auth, and `direct-tcpip` channel open.
pub const SSH_TIMEOUT: Duration = Duration::from_secs(15);

/// Secret credential material passed into [`open_tunnel`]. Redacted in `Debug` output.
#[derive(Clone)]
pub enum SshCredentials {
    /// SSH login password.
    Password(String),
    /// Optional passphrase for a private key file.
    KeyPassphrase(Option<String>),
}

impl fmt::Debug for SshCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password(_) => f.write_str("SshCredentials::Password(<redacted>)"),
            Self::KeyPassphrase(Some(_)) => {
                f.write_str("SshCredentials::KeyPassphrase(Some(<redacted>))")
            }
            Self::KeyPassphrase(None) => f.write_str("SshCredentials::KeyPassphrase(None)"),
        }
    }
}

/// Errors produced when establishing an SSH tunnel.
#[derive(Debug)]
pub enum TunnelError {
    /// The bastion presented a host key not yet stored in `known_hosts`.
    HostKeyUnknown(HostKeyChallenge),
    /// The bastion presented a different host key than stored in `known_hosts` (possible MitM).
    HostKeyMismatch {
        /// Bastion hostname or IP address.
        host: String,
        /// Bastion SSH port.
        port: u16,
        /// SHA-256 fingerprint of the newly presented key.
        presented_fingerprint: String,
    },
    /// Any other validation, I/O, authentication, or SSH protocol error.
    Core(CoreError),
}

impl fmt::Display for TunnelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HostKeyUnknown(challenge) => write!(
                f,
                "Unknown SSH host key for {}:{} ({} {}). Trust it explicitly before connecting.",
                challenge.host, challenge.port, challenge.algorithm, challenge.fingerprint
            ),
            Self::HostKeyMismatch {
                host,
                port,
                presented_fingerprint,
            } => write!(
                f,
                "SSH HOST KEY MISMATCH for {host}:{port}! Presented fingerprint \
                 {presented_fingerprint} does not match known_hosts. Connection blocked."
            ),
            Self::Core(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for TunnelError {}

impl From<CoreError> for TunnelError {
    fn from(err: CoreError) -> Self {
        Self::Core(err)
    }
}

struct TunnelHandler {
    host: String,
    port: u16,
    known_hosts: Arc<KnownHostsStore>,
    host_key_outcome: Arc<Mutex<Option<HostKeyCheck>>>,
}

impl client::Handler for TunnelHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = match server_public_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(cert) => {
                russh::keys::PublicKey::from(cert.public_key().clone())
            }
        };
        let algorithm = key.algorithm().to_string();
        let Ok(public_key) = key.to_openssh() else {
            return Ok(false);
        };
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        let outcome = self
            .known_hosts
            .verify(&self.host, self.port, &algorithm, &public_key, &fingerprint)
            .unwrap_or_else(|_| HostKeyCheck::Mismatch {
                host: self.host.clone(),
                port: self.port,
                expected_key: String::new(),
                presented_key: public_key,
                presented_fingerprint: fingerprint,
            });
        let trusted = matches!(outcome, HostKeyCheck::Trusted);
        if let Ok(mut slot) = self.host_key_outcome.lock() {
            *slot = Some(outcome);
        }
        Ok(trusted)
    }
}

/// Active SSH tunnel forwarding a loopback port (`127.0.0.1:<port>`) to a remote `(host, port)`.
///
/// Dropping or calling [`close`](Self::close) cancels the accept loop and disconnects the SSH
/// session so no background listener leaks.
pub struct SshTunnel {
    local_addr: SocketAddr,
    cancel: CancellationToken,
}

impl SshTunnel {
    /// Local loopback address (`127.0.0.1:<ephemeral_port>`) the provider should connect to.
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Cancels the forwarding loop and closes the SSH session.
    pub fn close(&self) {
        self.cancel.cancel();
    }
}

impl Drop for SshTunnel {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return Path::new(&home).join(rest);
    }
    PathBuf::from(trimmed)
}

/// Opens an authenticated SSH tunnel and binds a local loopback forwarder to `(target_host, target_port)`.
///
/// Host keys are verified strictly against `known_hosts`; unknown keys return
/// [`TunnelError::HostKeyUnknown`] (never accepted silently), and mismatched keys return
/// [`TunnelError::HostKeyMismatch`].
pub async fn open_tunnel(
    config: &SshTunnelConfig,
    credentials: SshCredentials,
    target_host: &str,
    target_port: u16,
    known_hosts: Arc<KnownHostsStore>,
) -> Result<SshTunnel, TunnelError> {
    config.validate()?;
    let target_host = target_host.trim().to_string();
    if target_host.is_empty() || target_port == 0 {
        return Err(CoreError::InvalidProfile(
            "SSH tunnel target host and port must be valid".to_string(),
        )
        .into());
    }

    let mut ssh_config = client::Config::default();
    ssh_config.inactivity_timeout = Some(Duration::from_secs(120));
    ssh_config.keepalive_interval = Some(Duration::from_secs(30));
    ssh_config.keepalive_max = 3;
    let ssh_config = Arc::new(ssh_config);

    let outcome_slot = Arc::new(Mutex::new(None));
    let handler = TunnelHandler {
        host: config.host.trim().to_string(),
        port: config.port,
        known_hosts,
        host_key_outcome: Arc::clone(&outcome_slot),
    };

    let bastion_addr = (config.host.trim(), config.port);
    let mut session = match tokio::time::timeout(
        SSH_TIMEOUT,
        client::connect(ssh_config, bastion_addr, handler),
    )
    .await
    {
        Ok(Ok(handle)) => handle,
        Ok(Err(err)) => {
            if let Ok(mut slot) = outcome_slot.lock()
                && let Some(check) = slot.take()
            {
                match check {
                    HostKeyCheck::Unknown(challenge) => {
                        return Err(TunnelError::HostKeyUnknown(challenge));
                    }
                    HostKeyCheck::Mismatch {
                        host,
                        port,
                        presented_fingerprint,
                        ..
                    } => {
                        return Err(TunnelError::HostKeyMismatch {
                            host,
                            port,
                            presented_fingerprint,
                        });
                    }
                    HostKeyCheck::Trusted => {}
                }
            }
            return Err(CoreError::Connection(format!("SSH connect failed: {err}")).into());
        }
        Err(_) => return Err(CoreError::Timeout.into()),
    };

    authenticate(&mut session, config, credentials).await?;

    // Bind strictly to loopback with an OS-assigned ephemeral port (never 0.0.0.0).
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|err| CoreError::Connection(format!("local tunnel bind failed: {err}")))?;
    let local_addr = listener
        .local_addr()
        .map_err(|err| CoreError::Connection(format!("local tunnel addr failed: {err}")))?;

    let cancel = CancellationToken::new();
    let loop_cancel = cancel.clone();
    let session = Arc::new(session);
    tokio::spawn(async move {
        forward_loop(
            listener,
            session,
            target_host,
            u32::from(target_port),
            loop_cancel,
        )
        .await;
    });

    Ok(SshTunnel { local_addr, cancel })
}

async fn authenticate(
    session: &mut Handle<TunnelHandler>,
    config: &SshTunnelConfig,
    credentials: SshCredentials,
) -> Result<(), TunnelError> {
    let username = config.username.trim();
    let auth_result = match (&config.auth, credentials) {
        (SshAuthMethod::Password { .. }, SshCredentials::Password(password)) => {
            tokio::time::timeout(
                SSH_TIMEOUT,
                session.authenticate_password(username, password),
            )
            .await
            .map_err(|_| CoreError::Timeout)?
            .map_err(|err| CoreError::Auth(format!("SSH password auth failed: {err}")))?
        }
        (SshAuthMethod::PrivateKey { path, .. }, SshCredentials::KeyPassphrase(passphrase)) => {
            let key_path = expand_tilde(path);
            let key = tokio::task::spawn_blocking(move || {
                load_secret_key(&key_path, passphrase.as_deref())
            })
            .await
            .map_err(|err| CoreError::Internal(format!("SSH key loader failed: {err}")))?
            .map_err(|err| CoreError::Auth(format!("Could not load SSH private key: {err}")))?;
            let hash_alg = if key.algorithm().is_rsa() {
                session
                    .best_supported_rsa_hash()
                    .await
                    .ok()
                    .flatten()
                    .flatten()
            } else {
                None
            };
            let key_with_alg = PrivateKeyWithHashAlg::new(Arc::new(key), hash_alg);
            tokio::time::timeout(
                SSH_TIMEOUT,
                session.authenticate_publickey(username, key_with_alg),
            )
            .await
            .map_err(|_| CoreError::Timeout)?
            .map_err(|err| CoreError::Auth(format!("SSH public-key auth failed: {err}")))?
        }
        _ => {
            return Err(CoreError::InvalidProfile(
                "SSH authentication method does not match supplied credentials".to_string(),
            )
            .into());
        }
    };

    if matches!(auth_result, AuthResult::Success) {
        Ok(())
    } else {
        Err(CoreError::Auth("SSH authentication rejected by bastion".to_string()).into())
    }
}

async fn forward_loop(
    listener: TcpListener,
    session: Arc<Handle<TunnelHandler>>,
    target_host: String,
    target_port: u32,
    cancel: CancellationToken,
) {
    loop {
        let accepted = tokio::select! {
            _ = cancel.cancelled() => break,
            res = listener.accept() => match res {
                Ok(pair) => pair,
                Err(err) => {
                    tracing::debug!(error = %err, "SSH tunnel listener stopped");
                    break;
                }
            }
        };
        let (mut local_stream, peer_addr) = accepted;
        let session = Arc::clone(&session);
        let host = target_host.clone();
        let conn_cancel = cancel.clone();
        tokio::spawn(async move {
            let channel_res = tokio::select! {
                _ = conn_cancel.cancelled() => return,
                res = tokio::time::timeout(
                    SSH_TIMEOUT,
                    session.channel_open_direct_tcpip(
                        host,
                        target_port,
                        peer_addr.ip().to_string(),
                        u32::from(peer_addr.port()),
                    ),
                ) => res,
            };
            let Ok(Ok(channel)) = channel_res else {
                tracing::debug!("SSH direct-tcpip channel failed to open");
                return;
            };
            let mut remote_stream = channel.into_stream();
            tokio::select! {
                _ = conn_cancel.cancelled() => {}
                res = copy_bidirectional(&mut local_stream, &mut remote_stream) => {
                    if let Err(err) = res {
                        tracing::debug!(error = %err, "SSH forwarded stream closed");
                    }
                }
            }
        });
    }

    let _ = session
        .disconnect(russh::Disconnect::ByApplication, "", "en")
        .await;
}

#[cfg(test)]
mod tests {
    use prism_core::SecretKey;
    use russh::Channel;
    use russh::keys::{Algorithm, PrivateKey, PublicKey};
    use russh::server::{
        self, Auth, ChannelOpenHandle, Msg, Server as _, Session, VerifiedPublicKey,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use uuid::Uuid;

    use super::*;

    struct MockServer {
        expected_password: String,
        expected_pubkey: PublicKey,
    }

    impl server::Server for MockServer {
        type Handler = MockHandler;

        fn new_client(&mut self, _: Option<SocketAddr>) -> Self::Handler {
            MockHandler {
                expected_password: self.expected_password.clone(),
                expected_pubkey: self.expected_pubkey.clone(),
            }
        }
    }

    struct MockHandler {
        expected_password: String,
        expected_pubkey: PublicKey,
    }

    impl server::Handler for MockHandler {
        type Error = russh::Error;

        async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
            if user == "ops" && password == self.expected_password {
                Ok(Auth::Accept)
            } else {
                Ok(Auth::reject())
            }
        }

        async fn auth_publickey(
            &mut self,
            user: &str,
            public_key: VerifiedPublicKey<'_>,
        ) -> Result<Auth, Self::Error> {
            if user == "ops" && public_key.public_key == &self.expected_pubkey {
                Ok(Auth::Accept)
            } else {
                Ok(Auth::reject())
            }
        }

        async fn channel_open_direct_tcpip(
            &mut self,
            channel: Channel<Msg>,
            host_to_connect: &str,
            port_to_connect: u32,
            _originator_address: &str,
            _originator_port: u32,
            reply: ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            let addr = format!("{host_to_connect}:{port_to_connect}");
            let Ok(mut upstream) = tokio::net::TcpStream::connect(&addr).await else {
                return Ok(());
            };
            let _ = reply.accept().await;
            tokio::spawn(async move {
                let mut stream = channel.into_stream();
                let _ = copy_bidirectional(&mut stream, &mut upstream).await;
            });
            Ok(())
        }
    }

    async fn spawn_echo_server() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 256];
                    if let Ok(n) = stream.read(&mut buf).await
                        && n > 0
                    {
                        let _ = stream.write_all(&buf[..n]).await;
                    }
                });
            }
        });
        port
    }

    async fn spawn_mock_ssh(
        host_key: PrivateKey,
        expected_password: &str,
        client_pubkey: PublicKey,
    ) -> u16 {
        let mut server_config = server::Config::default();
        server_config.auth_rejection_time = Duration::from_millis(20);
        server_config.auth_rejection_time_initial = Some(Duration::from_millis(0));
        server_config.keys = vec![host_key];
        let config = Arc::new(server_config);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut server = MockServer {
            expected_password: expected_password.to_string(),
            expected_pubkey: client_pubkey,
        };
        tokio::spawn(async move {
            let _ = server.run_on_socket(config, &listener).await;
        });
        port
    }

    #[test]
    fn ssh_credentials_debug_redacts_secrets() {
        let pw = format!("{:?}", SshCredentials::Password("hunter2".to_string()));
        assert!(!pw.contains("hunter2"));
        assert!(pw.contains("<redacted>"));

        let pp = format!(
            "{:?}",
            SshCredentials::KeyPassphrase(Some("topsecret".to_string()))
        );
        assert!(!pp.contains("topsecret"));
        assert!(pp.contains("<redacted>"));
    }

    #[tokio::test]
    async fn tofu_reject_trust_forward_key_auth_and_mismatch_hard_fail() {
        let echo_port = spawn_echo_server().await;
        let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let client_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let ssh_port = spawn_mock_ssh(host_key, "s3cr3t", client_key.public_key().clone()).await;

        let dir = tempfile::tempdir().unwrap();
        let known_hosts = Arc::new(KnownHostsStore::with_path(dir.path().join("known_hosts")));

        let key_path = dir.path().join("id_ed25519");
        std::fs::write(
            &key_path,
            client_key
                .to_openssh(russh::keys::ssh_key::LineEnding::LF)
                .unwrap(),
        )
        .unwrap();

        let pw_cfg = SshTunnelConfig {
            host: "127.0.0.1".to_string(),
            port: ssh_port,
            username: "ops".to_string(),
            auth: SshAuthMethod::Password {
                secret_key: SecretKey::for_ssh_password(Uuid::new_v4()),
            },
        };

        // 1. Unknown host key must return HostKeyUnknown (TOFU).
        let err = open_tunnel(
            &pw_cfg,
            SshCredentials::Password("s3cr3t".to_string()),
            "127.0.0.1",
            echo_port,
            Arc::clone(&known_hosts),
        )
        .await
        .err()
        .expect("unknown key must fail");
        let TunnelError::HostKeyUnknown(challenge) = err else {
            panic!("expected HostKeyUnknown, got {err:?}");
        };
        assert!(challenge.fingerprint.starts_with("SHA256:"));

        // 2. After trusting, password auth forwards bytes over 127.0.0.1:<ephemeral>.
        known_hosts.trust(&challenge).unwrap();
        let tunnel = open_tunnel(
            &pw_cfg,
            SshCredentials::Password("s3cr3t".to_string()),
            "127.0.0.1",
            echo_port,
            Arc::clone(&known_hosts),
        )
        .await
        .unwrap();
        assert!(tunnel.local_addr().ip().is_loopback());

        let mut client = tokio::net::TcpStream::connect(tunnel.local_addr())
            .await
            .unwrap();
        client.write_all(b"ping-over-ssh").await.unwrap();
        let mut buf = [0u8; 32];
        let n = client.read(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"ping-over-ssh");
        tunnel.close();

        // 3. Ed25519 private key auth works too.
        let key_cfg = SshTunnelConfig {
            host: "127.0.0.1".to_string(),
            port: ssh_port,
            username: "ops".to_string(),
            auth: SshAuthMethod::PrivateKey {
                path: key_path.to_string_lossy().into_owned(),
                passphrase_key: None,
            },
        };
        let key_tunnel = open_tunnel(
            &key_cfg,
            SshCredentials::KeyPassphrase(None),
            "127.0.0.1",
            echo_port,
            Arc::clone(&known_hosts),
        )
        .await
        .unwrap();
        key_tunnel.close();

        // 4. Changed host key on same host:port must hard-fail as HostKeyMismatch.
        let rotated_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let rotated_port =
            spawn_mock_ssh(rotated_key, "s3cr3t", client_key.public_key().clone()).await;
        let rogue_store = Arc::new(KnownHostsStore::with_path(dir.path().join("known_rogue")));
        let fake_existing = HostKeyChallenge {
            host: "127.0.0.1".to_string(),
            port: rotated_port,
            algorithm: challenge.algorithm,
            public_key: challenge.public_key,
            fingerprint: challenge.fingerprint,
        };
        rogue_store.trust(&fake_existing).unwrap();
        let rogue_cfg = SshTunnelConfig {
            port: rotated_port,
            ..pw_cfg
        };
        let mismatch = open_tunnel(
            &rogue_cfg,
            SshCredentials::Password("s3cr3t".to_string()),
            "127.0.0.1",
            echo_port,
            rogue_store,
        )
        .await
        .err()
        .expect("mismatched key must hard-fail");
        assert!(matches!(mismatch, TunnelError::HostKeyMismatch { .. }));
    }
}
