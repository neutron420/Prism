//! Jenkins CI provider for Prism.
//!
//! Job browsing, build listing, triggering and log streaming go through the Jenkins REST API,
//! reusing [`prism_provider_http`] for Basic authentication, the shared rustls client and error
//! mapping. The crate is split into small, independently tested pieces:
//!
//! - [`factory`] implements [`prism_core::ProviderFactory`] for
//!   [`prism_core::ServiceKind::Jenkins`] (API token authentication).
//! - [`model`] deserializes API records and maps Jenkins colors/results to Prism statuses.
//! - [`path`] builds `/job/<folder>/job/<job>` URLs with per-segment encoding.
//! - [`provider`] implements the connection, CI/CD and thin resource capabilities.
//! - [`logs`] implements [`prism_core::LogStreamProvider`] over `progressiveText`.
//!
//! Triggering a build is the only mutating operation and is blocked on read-only connections
//! before any network I/O.

pub mod factory;
pub mod logs;
pub mod model;
pub mod path;
pub mod provider;

pub use factory::JenkinsProviderFactory;
pub use logs::{LOG_CHANNEL_CAPACITY, POLL_INTERVAL};
pub use model::{
    BuildListResponse, BuildRecord, BuildRef, CrumbResponse, JobListResponse, JobRecord,
    is_folder_class, map_color, map_result,
};
pub use provider::JenkinsProvider;
