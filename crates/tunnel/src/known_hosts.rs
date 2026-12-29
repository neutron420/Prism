//! Persisted SSH `known_hosts` verification with Trust-On-First-Use (TOFU) and hard-fail on
//! changed host keys.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use directories::ProjectDirs;
use prism_core::{CoreError, CoreResult};

/// Details of an unknown SSH bastion host key presented during connection setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyChallenge {
    /// Bastion hostname or IP address.
    pub host: String,
    /// Bastion SSH port.
    pub port: u16,
    /// Public key algorithm label (e.g. `ssh-ed25519`).
    pub algorithm: String,
    /// OpenSSH public key string (`"<alg> <base64>"`).
    pub public_key: String,
    /// SHA-256 fingerprint formatted for user inspection (e.g. `SHA256:...`).
    pub fingerprint: String,
}

/// Outcome of verifying a bastion's presented SSH host key against `known_hosts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyCheck {
    /// Key matches the previously trusted entry.
    Trusted,
    /// No entry exists yet for this `host:port`; caller must prompt the user before trusting.
    Unknown(HostKeyChallenge),
    /// A different key is stored for this `host:port`; connection must hard-fail.
    Mismatch {
        /// Bastion hostname or IP address.
        host: String,
        /// Bastion SSH port.
        port: u16,
        /// Previously trusted public key string.
        expected_key: String,
        /// Newly presented public key string.
        presented_key: String,
        /// SHA-256 fingerprint of the presented key.
        presented_fingerprint: String,
    },
}

/// Thread-safe file-backed `known_hosts` store.
pub struct KnownHostsStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl KnownHostsStore {
    /// Opens the default `<config_dir>/known_hosts` file for Prism.
    pub fn open_default() -> CoreResult<Self> {
        let project_dirs = ProjectDirs::from("com", "neutron420", "prism")
            .ok_or(CoreError::ConfigDirUnavailable)?;
        Ok(Self::with_path(
            project_dirs.config_dir().join("known_hosts"),
        ))
    }

    /// Creates a store backed by an explicit path (useful for tests).
    pub fn with_path(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            lock: Mutex::new(()),
        }
    }

    /// Path of the underlying `known_hosts` file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn key_for(host: &str, port: u16) -> String {
        format!("{}:{}", host.trim().to_ascii_lowercase(), port)
    }

    fn load_entries(&self) -> CoreResult<BTreeMap<String, String>> {
        if !self.path.exists() {
            return Ok(BTreeMap::new());
        }
        let text = fs::read_to_string(&self.path)?;
        let mut entries = BTreeMap::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some((host_port, rest)) = trimmed.split_once(char::is_whitespace) {
                let pubkey = rest.trim();
                if !host_port.is_empty() && !pubkey.is_empty() {
                    entries.insert(host_port.to_ascii_lowercase(), pubkey.to_string());
                }
            }
        }
        Ok(entries)
    }

    fn save_entries(&self, entries: &BTreeMap<String, String>) -> CoreResult<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file_name = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("known_hosts");
        let tmp_path = self.path.with_file_name(format!("{file_name}.tmp"));

        let mut content = String::new();
        for (host_port, pubkey) in entries {
            content.push_str(host_port);
            content.push(' ');
            content.push_str(pubkey);
            content.push('\n');
        }

        let mut file = File::create(&tmp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, &self.path)?;
        Ok(())
    }

    /// Checks a presented SSH host key without modifying `known_hosts`.
    pub fn verify(
        &self,
        host: &str,
        port: u16,
        algorithm: &str,
        public_key: &str,
        fingerprint: &str,
    ) -> CoreResult<HostKeyCheck> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entries = self.load_entries()?;
        let id = Self::key_for(host, port);
        let normalized_key = public_key.trim();
        match entries.get(&id) {
            None => Ok(HostKeyCheck::Unknown(HostKeyChallenge {
                host: host.trim().to_string(),
                port,
                algorithm: algorithm.to_string(),
                public_key: normalized_key.to_string(),
                fingerprint: fingerprint.to_string(),
            })),
            Some(existing) if existing == normalized_key => Ok(HostKeyCheck::Trusted),
            Some(existing) => Ok(HostKeyCheck::Mismatch {
                host: host.trim().to_string(),
                port,
                expected_key: existing.clone(),
                presented_key: normalized_key.to_string(),
                presented_fingerprint: fingerprint.to_string(),
            }),
        }
    }

    /// Persists a user-approved host key challenge atomically.
    ///
    /// Refuses to overwrite a mismatched existing entry so a MitM key cannot silently replace a
    /// previously trusted key.
    pub fn trust(&self, challenge: &HostKeyChallenge) -> CoreResult<()> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut entries = self.load_entries()?;
        let id = Self::key_for(&challenge.host, challenge.port);
        if let Some(existing) = entries.get(&id)
            && existing != challenge.public_key.trim()
        {
            return Err(CoreError::Connection(format!(
                "Refusing to overwrite mismatched SSH host key for {}:{}",
                challenge.host, challenge.port
            )));
        }
        entries.insert(id, challenge.public_key.trim().to_string());
        self.save_entries(&entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tofu_trust_match_and_mismatch_hard_fail() {
        let dir = tempfile::tempdir().unwrap();
        let store = KnownHostsStore::with_path(dir.path().join("known_hosts"));

        let first = store
            .verify(
                "bastion.internal",
                22,
                "ssh-ed25519",
                "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIone",
                "SHA256:one",
            )
            .unwrap();
        let HostKeyCheck::Unknown(challenge) = first else {
            panic!("expected unknown host key, got {first:?}");
        };

        store.trust(&challenge).unwrap();

        let second = store
            .verify(
                "BASTION.INTERNAL",
                22,
                "ssh-ed25519",
                "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIone",
                "SHA256:one",
            )
            .unwrap();
        assert_eq!(second, HostKeyCheck::Trusted);

        let changed = store
            .verify(
                "bastion.internal",
                22,
                "ssh-ed25519",
                "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAItwo",
                "SHA256:two",
            )
            .unwrap();
        assert!(matches!(changed, HostKeyCheck::Mismatch { .. }));

        let evil = HostKeyChallenge {
            public_key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAItwo".to_string(),
            fingerprint: "SHA256:two".to_string(),
            ..challenge
        };
        assert!(store.trust(&evil).is_err());
    }
}
