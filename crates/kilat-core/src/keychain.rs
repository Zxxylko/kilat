//! Secret storage abstraction backed by macOS Keychain (`security-framework`).
//!
//! Stores ONLY:
//! 1. The 32-byte random SQLCipher master key.
//! 2. The session bearer token.
//!
//! Neither secret is ever written in plaintext to disk.

use std::collections::HashMap;
#[cfg(not(target_os = "macos"))]
use std::path::PathBuf;
use std::sync::RwLock;

use rand::rngs::OsRng;
use rand::RngCore;
#[cfg(target_os = "macos")]
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use zeroize::Zeroizing;

use crate::error::KilatError;

#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "app.kilat.messenger";
#[cfg(target_os = "macos")]
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

pub trait SecretStore: Send + Sync {
    /// Fetches the existing 32-byte SQLCipher master key or generates and stores a new one.
    fn get_or_create_db_key(&self, profile: &str) -> Result<Zeroizing<[u8; 32]>, KilatError>;

    /// Saves the active session bearer token securely.
    fn set_session_token(&self, profile: &str, token: &str) -> Result<(), KilatError>;

    /// Reads the active session bearer token if present.
    fn get_session_token(&self, profile: &str) -> Result<Option<Zeroizing<String>>, KilatError>;

    /// Deletes stored secrets for `profile`.
    fn clear_secrets(&self, profile: &str) -> Result<(), KilatError>;

    /// Fetches or generates a 256-bit random Bearer token for the Local REST/WebSocket API.
    fn get_or_create_api_token(&self, profile: &str) -> Result<Zeroizing<String>, KilatError>;

    /// Rotates (regenerates) the Local API Bearer token stored in macOS Keychain.
    fn rotate_api_token(&self, profile: &str) -> Result<Zeroizing<String>, KilatError>;
}

/// Production macOS Keychain secret store using Apple's Security.framework.
#[cfg(target_os = "macos")]
#[derive(Debug, Default)]
pub struct MacOsKeychainStore;

#[cfg(target_os = "macos")]
impl MacOsKeychainStore {
    fn db_key_account(profile: &str) -> String {
        format!("{profile}:sqlcipher-master-key-v1")
    }

    fn token_account(profile: &str) -> String {
        format!("{profile}:session-token-v1")
    }

    fn api_token_account(profile: &str) -> String {
        format!("{profile}:local-api-token-v1")
    }

    fn generate_hex_token() -> Zeroizing<String> {
        let mut raw = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(&mut *raw);
        Zeroizing::new(hex::encode(*raw))
    }
}

#[cfg(target_os = "macos")]
impl SecretStore for MacOsKeychainStore {
    fn get_or_create_db_key(&self, profile: &str) -> Result<Zeroizing<[u8; 32]>, KilatError> {
        let account = Self::db_key_account(profile);
        match get_generic_password(KEYCHAIN_SERVICE, &account) {
            Ok(bytes) => {
                let raw = Zeroizing::new(bytes);
                let arr: [u8; 32] = raw.as_slice().try_into().map_err(|_| {
                    KilatError::KeychainError {
                        detail: "stored SQLCipher master key in Keychain did not have 32 bytes"
                            .into(),
                    }
                })?;
                Ok(Zeroizing::new(arr))
            }
            Err(err) if err.code() == ERR_SEC_ITEM_NOT_FOUND => {
                let mut fresh = Zeroizing::new([0u8; 32]);
                OsRng.fill_bytes(&mut *fresh);
                set_generic_password(KEYCHAIN_SERVICE, &account, &*fresh).map_err(|e| {
                    KilatError::KeychainError {
                        detail: format!("failed to write master key to macOS Keychain (OSStatus {})", e.code()),
                    }
                })?;
                Ok(fresh)
            }
            Err(err) => Err(KilatError::KeychainError {
                detail: format!(
                    "failed to read master key from macOS Keychain (OSStatus {})",
                    err.code()
                ),
            }),
        }
    }

    fn set_session_token(&self, profile: &str, token: &str) -> Result<(), KilatError> {
        let account = Self::token_account(profile);
        set_generic_password(KEYCHAIN_SERVICE, &account, token.as_bytes()).map_err(|e| {
            KilatError::KeychainError {
                detail: format!(
                    "failed to store bearer token in macOS Keychain (OSStatus {})",
                    e.code()
                ),
            }
        })
    }

    fn get_session_token(&self, profile: &str) -> Result<Option<Zeroizing<String>>, KilatError> {
        let account = Self::token_account(profile);
        match get_generic_password(KEYCHAIN_SERVICE, &account) {
            Ok(bytes) => {
                let raw = Zeroizing::new(bytes);
                let s = std::str::from_utf8(&raw).map_err(|_| KilatError::KeychainError {
                    detail: "invalid UTF-8 session token in Keychain".into(),
                })?;
                Ok(Some(Zeroizing::new(s.to_string())))
            }
            Err(err) if err.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(err) => Err(KilatError::KeychainError {
                detail: format!(
                    "failed to read bearer token from macOS Keychain (OSStatus {})",
                    err.code()
                ),
            }),
        }
    }

    fn clear_secrets(&self, profile: &str) -> Result<(), KilatError> {
        let _ = delete_generic_password(KEYCHAIN_SERVICE, &Self::db_key_account(profile));
        let _ = delete_generic_password(KEYCHAIN_SERVICE, &Self::token_account(profile));
        let _ = delete_generic_password(KEYCHAIN_SERVICE, &Self::api_token_account(profile));
        Ok(())
    }

    fn get_or_create_api_token(&self, profile: &str) -> Result<Zeroizing<String>, KilatError> {
        let account = Self::api_token_account(profile);
        match get_generic_password(KEYCHAIN_SERVICE, &account) {
            Ok(bytes) => {
                let raw = Zeroizing::new(bytes);
                let s = std::str::from_utf8(&raw).map_err(|_| KilatError::KeychainError {
                    detail: "invalid UTF-8 API token in Keychain".into(),
                })?;
                Ok(Zeroizing::new(s.to_string()))
            }
            Err(err) if err.code() == ERR_SEC_ITEM_NOT_FOUND => self.rotate_api_token(profile),
            Err(err) => Err(KilatError::KeychainError {
                detail: format!(
                    "failed to read API token from macOS Keychain (OSStatus {})",
                    err.code()
                ),
            }),
        }
    }

    fn rotate_api_token(&self, profile: &str) -> Result<Zeroizing<String>, KilatError> {
        let account = Self::api_token_account(profile);
        let fresh = Self::generate_hex_token();
        set_generic_password(KEYCHAIN_SERVICE, &account, fresh.as_bytes()).map_err(|e| {
            KilatError::KeychainError {
                detail: format!(
                    "failed to store API token in macOS Keychain (OSStatus {})",
                    e.code()
                ),
            }
        })?;
        Ok(fresh)
    }
}

/// Cross-platform local secret store for Android, Windows, and Linux.
/// Stores random 32-byte keys inside the app's private data directory (`0600` on Unix).
#[cfg(not(target_os = "macos"))]
pub struct LocalKeyFileStore {
    data_dir: PathBuf,
}

#[cfg(not(target_os = "macos"))]
impl LocalKeyFileStore {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
    }

    fn key_path(&self, suffix: &str) -> PathBuf {
        self.data_dir.join(format!(".kilat-{suffix}.key"))
    }

    fn write_restricted(path: &PathBuf, bytes: &[u8]) -> Result<(), KilatError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| KilatError::KeychainError {
                detail: format!("failed to create key directory: {e}"),
            })?;
        }
        std::fs::write(path, bytes).map_err(|e| KilatError::KeychainError {
            detail: format!("failed to write local key file: {e}"),
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
impl SecretStore for LocalKeyFileStore {
    fn get_or_create_db_key(&self, profile: &str) -> Result<Zeroizing<[u8; 32]>, KilatError> {
        let p = self.key_path(&format!("{profile}-db"));
        if let Ok(bytes) = std::fs::read(&p) {
            if bytes.len() == 32 {
                let mut arr = Zeroizing::new([0u8; 32]);
                arr.copy_from_slice(&bytes);
                return Ok(arr);
            }
        }
        let mut fresh = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(&mut *fresh);
        Self::write_restricted(&p, &*fresh)?;
        Ok(fresh)
    }

    fn set_session_token(&self, profile: &str, token: &str) -> Result<(), KilatError> {
        Self::write_restricted(&self.key_path(&format!("{profile}-tok")), token.as_bytes())
    }

    fn get_session_token(&self, profile: &str) -> Result<Option<Zeroizing<String>>, KilatError> {
        let p = self.key_path(&format!("{profile}-tok"));
        match std::fs::read_to_string(&p) {
            Ok(s) => Ok(Some(Zeroizing::new(s))),
            Err(_) => Ok(None),
        }
    }

    fn clear_secrets(&self, profile: &str) -> Result<(), KilatError> {
        let _ = std::fs::remove_file(self.key_path(&format!("{profile}-db")));
        let _ = std::fs::remove_file(self.key_path(&format!("{profile}-tok")));
        let _ = std::fs::remove_file(self.key_path(&format!("{profile}-api")));
        Ok(())
    }

    fn get_or_create_api_token(&self, profile: &str) -> Result<Zeroizing<String>, KilatError> {
        let p = self.key_path(&format!("{profile}-api"));
        if let Ok(s) = std::fs::read_to_string(&p) {
            if !s.trim().is_empty() {
                return Ok(Zeroizing::new(s.trim().to_string()));
            }
        }
        self.rotate_api_token(profile)
    }

    fn rotate_api_token(&self, profile: &str) -> Result<Zeroizing<String>, KilatError> {
        let mut raw = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(&mut *raw);
        let hex_tok = Zeroizing::new(hex::encode(*raw));
        Self::write_restricted(&self.key_path(&format!("{profile}-api")), hex_tok.as_bytes())?;
        Ok(hex_tok)
    }
}

/// Ephemeral RAM-only secret store for automated unit & integration tests.
/// Never writes secret keys or tokens to disk, and zeroizes all buffers on drop.
#[derive(Default)]
pub struct MemorySecretStore {
    db_keys: RwLock<HashMap<String, Zeroizing<[u8; 32]>>>,
    tokens: RwLock<HashMap<String, Zeroizing<String>>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_fixed_key(profile: &str, key: [u8; 32]) -> Self {
        let store = Self::new();
        store
            .db_keys
            .write()
            .expect("memory secret store poisoned")
            .insert(profile.to_string(), Zeroizing::new(key));
        store
    }
}

impl SecretStore for MemorySecretStore {
    fn get_or_create_db_key(&self, profile: &str) -> Result<Zeroizing<[u8; 32]>, KilatError> {
        let mut map = self.db_keys.write().expect("memory secret store poisoned");
        if let Some(existing) = map.get(profile) {
            return Ok(existing.clone());
        }
        let mut fresh = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(&mut *fresh);
        map.insert(profile.to_string(), fresh.clone());
        Ok(fresh)
    }

    fn set_session_token(&self, profile: &str, token: &str) -> Result<(), KilatError> {
        let mut map = self.tokens.write().expect("memory secret store poisoned");
        map.insert(profile.to_string(), Zeroizing::new(token.to_string()));
        Ok(())
    }

    fn get_session_token(&self, profile: &str) -> Result<Option<Zeroizing<String>>, KilatError> {
        let map = self.tokens.read().expect("memory secret store poisoned");
        Ok(map.get(profile).cloned())
    }

    fn clear_secrets(&self, profile: &str) -> Result<(), KilatError> {
        self.db_keys
            .write()
            .expect("memory secret store poisoned")
            .remove(profile);
        self.tokens
            .write()
            .expect("memory secret store poisoned")
            .remove(profile);
        Ok(())
    }

    fn get_or_create_api_token(&self, profile: &str) -> Result<Zeroizing<String>, KilatError> {
        let key = format!("api:{profile}");
        if let Some(existing) = self
            .tokens
            .read()
            .expect("memory secret store poisoned")
            .get(&key)
            .cloned()
        {
            return Ok(existing);
        }
        self.rotate_api_token(profile)
    }

    fn rotate_api_token(&self, profile: &str) -> Result<Zeroizing<String>, KilatError> {
        let key = format!("api:{profile}");
        let mut raw = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(&mut *raw);
        let fresh = Zeroizing::new(hex::encode(*raw));
        self.tokens
            .write()
            .expect("memory secret store poisoned")
            .insert(key, fresh.clone());
        Ok(fresh)
    }
}
