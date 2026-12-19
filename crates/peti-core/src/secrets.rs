use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use thiserror::Error;

pub const KEYRING_SERVICE: &str = "Peti";

#[derive(Debug, Error)]
pub enum SecretError {
    #[error("credential store error: {0}")]
    Backend(String),
}

pub fn space_secret_key(space_id: &str) -> String {
    format!("space:{space_id}:secret_key")
}

pub trait SecretStore: Send + Sync {
    fn set_secret(&self, key: &str, value: &str) -> Result<(), SecretError>;
    fn get_secret(&self, key: &str) -> Result<Option<String>, SecretError>;
    fn delete_secret(&self, key: &str) -> Result<(), SecretError>;
}

#[derive(Debug, Default, Clone)]
pub struct WindowsCredentialStore;

impl WindowsCredentialStore {
    pub fn new() -> Self {
        Self
    }
}

impl SecretStore for WindowsCredentialStore {
    fn set_secret(&self, key: &str, value: &str) -> Result<(), SecretError> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, key)
            .map_err(|e| SecretError::Backend(e.to_string()))?;
        entry
            .set_password(value)
            .map_err(|e| SecretError::Backend(e.to_string()))
    }

    fn get_secret(&self, key: &str) -> Result<Option<String>, SecretError> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, key)
            .map_err(|e| SecretError::Backend(e.to_string()))?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(SecretError::Backend(e.to_string())),
        }
    }

    fn delete_secret(&self, key: &str) -> Result<(), SecretError> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, key)
            .map_err(|e| SecretError::Backend(e.to_string()))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(SecretError::Backend(e.to_string())),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct MemorySecretStore {
    inner: Arc<Mutex<HashMap<String, String>>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl SecretStore for MemorySecretStore {
    fn set_secret(&self, key: &str, value: &str) -> Result<(), SecretError> {
        self.inner
            .lock()
            .unwrap()
            .insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn get_secret(&self, key: &str) -> Result<Option<String>, SecretError> {
        Ok(self.inner.lock().unwrap().get(key).cloned())
    }

    fn delete_secret(&self, key: &str) -> Result<(), SecretError> {
        self.inner.lock().unwrap().remove(key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_secret_store_crud_and_key_format() {
        let store = MemorySecretStore::new();
        let key = space_secret_key("abc-123");
        assert_eq!(key, "space:abc-123:secret_key");
        assert_eq!(store.get_secret(&key).unwrap(), None);

        store.set_secret(&key, "super-secret").unwrap();
        assert_eq!(
            store.get_secret(&key).unwrap().as_deref(),
            Some("super-secret")
        );
        assert_eq!(store.len(), 1);

        store.set_secret(&key, "rotated-secret").unwrap();
        assert_eq!(
            store.get_secret(&key).unwrap().as_deref(),
            Some("rotated-secret")
        );

        store.delete_secret(&key).unwrap();
        assert_eq!(store.get_secret(&key).unwrap(), None);
        assert!(store.is_empty());
        // Deleting missing key is a no-op
        store.delete_secret(&key).unwrap();
    }
}
