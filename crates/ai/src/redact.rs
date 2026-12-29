//! Re-exports Prism's shared secret/PII redaction helpers from [`prism_core::redact`].

pub(crate) use prism_core::redact::{is_sensitive_name, redact_secrets};
