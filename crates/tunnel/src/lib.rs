//! SSH bastion tunneling crate for Prism (`russh` with `ring` only — no `aws-lc-rs` or OpenSSL).

pub mod known_hosts;
pub mod tunnel;

pub use known_hosts::{HostKeyChallenge, HostKeyCheck, KnownHostsStore};
pub use tunnel::{SSH_TIMEOUT, SshCredentials, SshTunnel, TunnelError, open_tunnel};
