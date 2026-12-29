//! SQLite `SqlProvider` for Prism.
//!
//! All blocking SQLite operations run on `tokio::task::spawn_blocking` behind a serialized
//! connection handle. Read-only connections open with `SQLITE_OPEN_READ_ONLY` (never creating a
//! missing file) and set `PRAGMA query_only = ON` in addition to running `prism_core::sql_guard`.

pub mod provider;

pub use provider::{
    DEFAULT_MAX_ROWS, MAX_ROWS_LIMIT, SqliteProvider, SqliteProviderFactory, SqliteTarget,
    resolve_target,
};
