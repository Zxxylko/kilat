//! User-safe error types for `kilat-core` and UniFFI bindings.
//!
//! Never includes raw keys, tokens, nonces, or decrypted message bodies.

use thiserror::Error;

#[derive(Debug, Error, uniffi::Error)]
pub enum KilatError {
    #[error("insecure transport rejected: {detail}")]
    InsecureTransport { detail: String },

    #[error("encrypted local storage error: {detail}")]
    StorageError { detail: String },

    #[error("keychain error: {detail}")]
    KeychainError { detail: String },

    #[error("cryptography error: {detail}")]
    CryptoError { detail: String },

    #[error("network relay error: {detail}")]
    NetworkError { detail: String },

    #[error("local account is not registered yet")]
    AccountNotInitialized,

    #[error("contact '{handle}' not found")]
    ContactNotFound { handle: String },

    #[error("identity key changed for '{handle}'; verify safety number before sending")]
    KeyChangedWarning { handle: String },

    #[error("validation error: {detail}")]
    ValidationError { detail: String },
}
