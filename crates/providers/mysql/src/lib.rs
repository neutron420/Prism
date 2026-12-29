//! MySQL / MariaDB `SqlProvider` for Prism.
//!
//! Uses `mysql_async` backed strictly by `rustls` with the `ring` crypto provider (zero OpenSSL,
//! zero `native-tls`, zero `aws-lc-rs`).

pub mod config;
pub mod provider;

pub use config::{MySqlEndpoint, build_opts, ensure_ring_provider};
pub use provider::{DEFAULT_MAX_ROWS, MAX_ROWS_LIMIT, MySqlProvider, MySqlProviderFactory};
