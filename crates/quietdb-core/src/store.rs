//! Persistent state: saved connections (JSON, no secrets) and passwords
//! (macOS Keychain).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::error::{Error, Result};
use crate::model::ConnectionConfig;

/// Writes `data` to `path` atomically (temp file + rename) so a crash never
/// leaves a truncated file behind.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub struct ConnectionStore {
    path: PathBuf,
}

impl ConnectionStore {
    pub fn new(dir: &Path) -> Self {
        ConnectionStore {
            path: dir.join("connections.json"),
        }
    }

    pub fn load(&self) -> Result<Vec<ConnectionConfig>> {
        match std::fs::read(&self.path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, all: &[ConnectionConfig]) -> Result<()> {
        write_atomic(&self.path, &serde_json::to_vec_pretty(all)?)
    }
}

pub trait SecretStore: Send + Sync {
    fn get(&self, id: &str) -> Result<Option<String>>;
    fn set(&self, id: &str, secret: &str) -> Result<()>;
    fn delete(&self, id: &str) -> Result<()>;
}

/// Passwords as generic-password items in the login keychain, one per
/// connection id.
pub struct Keychain {
    service: String,
}

impl Keychain {
    pub fn new(service: impl Into<String>) -> Self {
        Keychain {
            service: service.into(),
        }
    }
}

#[cfg(target_os = "macos")]
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

#[cfg(target_os = "macos")]
impl SecretStore for Keychain {
    fn get(&self, id: &str) -> Result<Option<String>> {
        match security_framework::passwords::get_generic_password(&self.service, id) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|e| Error::Keychain(e.to_string())),
            Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(e) => Err(Error::Keychain(e.to_string())),
        }
    }

    fn set(&self, id: &str, secret: &str) -> Result<()> {
        security_framework::passwords::set_generic_password(&self.service, id, secret.as_bytes())
            .map_err(|e| Error::Keychain(e.to_string()))
    }

    fn delete(&self, id: &str) -> Result<()> {
        match security_framework::passwords::delete_generic_password(&self.service, id) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
            Err(e) => Err(Error::Keychain(e.to_string())),
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl SecretStore for Keychain {
    fn get(&self, _id: &str) -> Result<Option<String>> {
        Err(Error::Keychain("only supported on macOS".into()))
    }
    fn set(&self, _id: &str, _secret: &str) -> Result<()> {
        Err(Error::Keychain("only supported on macOS".into()))
    }
    fn delete(&self, _id: &str) -> Result<()> {
        Ok(())
    }
}

/// In-memory secrets for tests.
#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<String, String>>);

impl SecretStore for MemorySecrets {
    fn get(&self, id: &str) -> Result<Option<String>> {
        Ok(self.0.lock().unwrap().get(id).cloned())
    }
    fn set(&self, id: &str, secret: &str) -> Result<()> {
        self.0.lock().unwrap().insert(id.into(), secret.into());
        Ok(())
    }
    fn delete(&self, id: &str) -> Result<()> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Engine, SslMode};

    #[test]
    fn connections_round_trip_without_passwords() {
        let dir = std::env::temp_dir().join(format!("quietdb-store-{}", uuid::Uuid::new_v4()));
        let store = ConnectionStore::new(&dir);
        assert!(store.load().unwrap().is_empty());
        let c = ConnectionConfig {
            id: "a".into(),
            name: "local".into(),
            engine: Engine::Postgres,
            host: "localhost".into(),
            port: 5432,
            user: "u".into(),
            database: "db".into(),
            ssl_mode: SslMode::Disable,
            read_only: true,
            color: Some("red".into()),
            show_system_schemas: false,
            show_all_databases: true,
        };
        store.save(std::slice::from_ref(&c)).unwrap();
        assert_eq!(store.load().unwrap(), vec![c]);
        let raw = std::fs::read_to_string(dir.join("connections.json")).unwrap();
        assert!(!raw.to_lowercase().contains("password"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
