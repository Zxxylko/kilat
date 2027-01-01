//! Audited cryptography engine for Kilat:
//! - OpenMLS (RFC 9420) 1-on-1 & Group E2EE (`MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519`)
//! - Ed25519 device identity & challenge signatures
//! - AES-256-GCM per-attachment client-side media encryption with fresh 96-bit `OsRng` nonces
//! - 60-digit local Safety Number fingerprint (MITM protection)
//! - `zeroize` memory scrubbing for secret key buffers

use std::collections::HashMap;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use ed25519_dalek::{Signer as DalekSigner, SigningKey};
use kilat_proto::{b64_encode, login_challenge_bytes, MlsAppPayload, MAX_MEDIA_BYTES};
use openmls::prelude::*;
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;
use openmls_traits::types::SignatureScheme;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use tls_codec::{Deserialize as TlsDeserialize, Serialize as TlsSerialize};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::error::KilatError;

pub const KILAT_MLS_CIPHERSUITE: Ciphersuite =
    Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;

/// Identity bytes serialized inside each member's OpenMLS `BasicCredential`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MlsMemberIdentity {
    pub user_id: String,
    pub handle: String,
    pub display_name: String,
    pub device_id: String,
}

/// Device Ed25519 secret/public keypair stored encrypted inside SQLCipher `mls_kv_store`
/// and scrubbed from RAM on drop.
#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct StoredDeviceIdentityKey {
    pub secret_bytes: [u8; 32],
    pub public_bytes: [u8; 32],
}

pub struct EncryptedMediaOutput {
    pub ciphertext: Vec<u8>,
    pub sha256_hex: String,
    pub file_key: Zeroizing<[u8; 32]>,
    pub nonce: [u8; 12],
}

pub struct CreatedMlsGroupInvite {
    pub group_id_hex: String,
    pub group_id_hash: String,
    pub welcome_bytes: Vec<u8>,
    pub commit_bytes: Vec<u8>,
}

pub struct JoinedMlsWelcome {
    pub group_id_hex: String,
    pub group_id_hash: String,
    pub peer_members: Vec<(MlsMemberIdentity, [u8; 32])>,
    pub total_members: usize,
}

pub type MlsKvEntries = Vec<(Vec<u8>, Zeroizing<Vec<u8>>)>;

pub enum DecryptedMlsOutcome {
    Application {
        sender_identity: Option<MlsMemberIdentity>,
        sender_signature_pub: Option<[u8; 32]>,
        payload: Box<MlsAppPayload>,
    },
    CommitMerged {
        new_epoch: u64,
        active_members: Vec<(MlsMemberIdentity, [u8; 32])>,
    },
    ProposalQueued,
}

pub struct MlsCryptoEngine {
    provider: OpenMlsRustCrypto,
}

impl Default for MlsCryptoEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for MlsCryptoEngine {
    fn drop(&mut self) {
        if let Ok(mut map) = self.provider.storage().values.write() {
            for (_, mut val) in map.drain() {
                val.zeroize();
            }
        }
    }
}

impl MlsCryptoEngine {
    pub fn new() -> Self {
        Self {
            provider: OpenMlsRustCrypto::default(),
        }
    }

    /// Loads encrypted KV rows from SQLCipher into the OpenMLS in-memory provider.
    pub fn import_kv_snapshot(&self, rows: HashMap<Vec<u8>, Vec<u8>>) -> Result<(), KilatError> {
        let mut map = self
            .provider
            .storage()
            .values
            .write()
            .map_err(|_| KilatError::CryptoError {
                detail: "OpenMLS storage lock poisoned".into(),
            })?;
        for (_, mut old_val) in map.drain() {
            old_val.zeroize();
        }
        *map = rows;
        Ok(())
    }

    /// Exports a snapshot of the OpenMLS provider store with secret value buffers wrapped in `Zeroizing`.
    pub fn export_kv_snapshot(&self) -> Result<MlsKvEntries, KilatError> {
        let map = self
            .provider
            .storage()
            .values
            .read()
            .map_err(|_| KilatError::CryptoError {
                detail: "OpenMLS storage lock poisoned".into(),
            })?;
        Ok(map
            .iter()
            .map(|(k, v)| (k.clone(), Zeroizing::new(v.clone())))
            .collect())
    }

    /// Generates a fresh Ed25519 device identity keypair using `OsRng`.
    pub fn generate_device_identity_key() -> StoredDeviceIdentityKey {
        let signing_key = SigningKey::generate(&mut OsRng);
        let secret_bytes = signing_key.to_bytes();
        let public_bytes = signing_key.verifying_key().to_bytes();
        StoredDeviceIdentityKey {
            secret_bytes,
            public_bytes,
        }
    }

    /// Signs a canonical `/v1/auth/login` challenge using the device's Ed25519 key.
    pub fn sign_login_challenge(
        identity_key: &StoredDeviceIdentityKey,
        device_id: &str,
        timestamp_ms: i64,
    ) -> String {
        let signing_key = SigningKey::from_bytes(&identity_key.secret_bytes);
        let msg = login_challenge_bytes(device_id, timestamp_ms);
        let sig = signing_key.sign(&msg);
        b64_encode(&sig.to_bytes())
    }

    fn build_signer_and_credential(
        &self,
        identity_key: &StoredDeviceIdentityKey,
        member: &MlsMemberIdentity,
    ) -> Result<(SignatureKeyPair, CredentialWithKey), KilatError> {
        let signer = SignatureKeyPair::from_raw(
            SignatureScheme::ED25519,
            identity_key.secret_bytes.to_vec(),
            identity_key.public_bytes.to_vec(),
        );
        signer
            .store(self.provider.storage())
            .map_err(|e| KilatError::CryptoError {
                detail: format!("failed to persist MLS signer: {e}"),
            })?;

        let cred_bytes = serde_json::to_vec(member).map_err(|e| KilatError::CryptoError {
            detail: format!("failed to encode MLS credential: {e}"),
        })?;
        let credential = BasicCredential::new(cred_bytes);
        let cred_with_key = CredentialWithKey {
            credential: credential.into(),
            signature_key: identity_key.public_bytes.to_vec().into(),
        };
        Ok((signer, cred_with_key))
    }

    /// Generates `count` signed OpenMLS KeyPackages and serializes them via TLS codec.
    pub fn generate_key_packages(
        &self,
        identity_key: &StoredDeviceIdentityKey,
        member: &MlsMemberIdentity,
        count: usize,
    ) -> Result<Vec<Vec<u8>>, KilatError> {
        let (signer, cred_with_key) = self.build_signer_and_credential(identity_key, member)?;
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let bundle = KeyPackage::builder()
                .build(
                    KILAT_MLS_CIPHERSUITE,
                    &self.provider,
                    &signer,
                    cred_with_key.clone(),
                )
                .map_err(|e| KilatError::CryptoError {
                    detail: format!("failed to build OpenMLS KeyPackage: {e}"),
                })?;
            let bytes = bundle
                .key_package()
                .tls_serialize_detached()
                .map_err(|e| KilatError::CryptoError {
                    detail: format!("failed to serialize KeyPackage: {e}"),
                })?;
            out.push(bytes);
        }
        Ok(out)
    }

    fn create_group_config() -> MlsGroupCreateConfig {
        MlsGroupCreateConfig::builder()
            .ciphersuite(KILAT_MLS_CIPHERSUITE)
            .padding_size(32)
            .sender_ratchet_configuration(SenderRatchetConfiguration::new(10, 2000))
            .use_ratchet_tree_extension(true)
            .build()
    }

    fn join_group_config() -> MlsGroupJoinConfig {
        MlsGroupJoinConfig::builder()
            .padding_size(32)
            .sender_ratchet_configuration(SenderRatchetConfiguration::new(10, 2000))
            .use_ratchet_tree_extension(true)
            .build()
    }

    /// Validates peer `KeyPackage`s, verifies their Ed25519 signature keys match expected identity keys,
    /// creates a new OpenMLS group, adds all peers, merges the initial commit, and returns the Welcome bytes.
    pub fn create_group_with_peers(
        &self,
        identity_key: &StoredDeviceIdentityKey,
        self_member: &MlsMemberIdentity,
        peer_packages: &[(&[u8], &[u8; 32])],
    ) -> Result<CreatedMlsGroupInvite, KilatError> {
        if peer_packages.is_empty() {
            return Err(KilatError::ValidationError {
                detail: "at least one peer KeyPackage is required".into(),
            });
        }
        let (signer, cred_with_key) = self.build_signer_and_credential(identity_key, self_member)?;

        let mut verified_kps = Vec::with_capacity(peer_packages.len());
        for (raw_kp, expected_identity_pub) in peer_packages {
            let kp_in = KeyPackageIn::tls_deserialize_exact(*raw_kp).map_err(|e| {
                KilatError::CryptoError {
                    detail: format!("invalid TLS KeyPackage encoding: {e}"),
                }
            })?;
            let kp = kp_in
                .validate(self.provider.crypto(), ProtocolVersion::Mls10)
                .map_err(|e| KilatError::CryptoError {
                    detail: format!("KeyPackage signature/lifetime validation failed: {e}"),
                })?;

            // Cross-verify OpenMLS leaf signature key against pinned/server Ed25519 identity key!
            let kp_sig_key = kp.leaf_node().signature_key().as_slice();
            if kp_sig_key != expected_identity_pub.as_slice() {
                return Err(KilatError::CryptoError {
                    detail: "KeyPackage leaf signature key does not match device Ed25519 identity key".into(),
                });
            }
            verified_kps.push(kp);
        }

        let cfg = Self::create_group_config();
        let mut group = MlsGroup::new(&self.provider, &signer, &cfg, cred_with_key).map_err(|e| {
            KilatError::CryptoError {
                detail: format!("failed to create OpenMLS group: {e}"),
            }
        })?;

        let (commit_out, welcome_out, _group_info) = group
            .add_members(&self.provider, &signer, &verified_kps)
            .map_err(|e| KilatError::CryptoError {
                detail: format!("failed to add peer members to OpenMLS group: {e}"),
            })?;

        group
            .merge_pending_commit(&self.provider)
            .map_err(|e| KilatError::CryptoError {
                detail: format!("failed to merge initial OpenMLS commit: {e}"),
            })?;

        let group_id_bytes = group.group_id().as_slice();
        let group_id_hex = hex::encode(group_id_bytes);
        let group_id_hash = compute_group_id_hash(group_id_bytes);

        let welcome_bytes = welcome_out.to_bytes().map_err(|e| KilatError::CryptoError {
            detail: format!("failed to serialize MLS Welcome: {e}"),
        })?;
        let commit_bytes = commit_out.to_bytes().map_err(|e| KilatError::CryptoError {
            detail: format!("failed to serialize MLS Commit: {e}"),
        })?;

        Ok(CreatedMlsGroupInvite {
            group_id_hex,
            group_id_hash,
            welcome_bytes,
            commit_bytes,
        })
    }

    /// Joins an OpenMLS group from a serialized `Welcome` envelope and extracts verified peer identities.
    pub fn join_group_from_welcome(
        &self,
        self_user_id: &str,
        welcome_bytes: &[u8],
    ) -> Result<JoinedMlsWelcome, KilatError> {
        let mls_in = MlsMessageIn::tls_deserialize_exact(welcome_bytes).map_err(|e| {
            KilatError::CryptoError {
                detail: format!("failed to deserialize MLS Welcome envelope: {e}"),
            }
        })?;
        let welcome = match mls_in.extract() {
            MlsMessageBodyIn::Welcome(w) => w,
            _ => {
                return Err(KilatError::CryptoError {
                    detail: "envelope kind was 'welcome' but MLS message is not a Welcome".into(),
                })
            }
        };

        let join_cfg = Self::join_group_config();
        let staged = StagedWelcome::new_from_welcome(&self.provider, &join_cfg, welcome, None)
            .map_err(|e| KilatError::CryptoError {
                detail: format!("failed to stage MLS Welcome: {e}"),
            })?;
        let group = staged
            .into_group(&self.provider)
            .map_err(|e| KilatError::CryptoError {
                detail: format!("failed to join MLS group from Welcome: {e}"),
            })?;

        let group_id_bytes = group.group_id().as_slice();
        let group_id_hex = hex::encode(group_id_bytes);
        let group_id_hash = compute_group_id_hash(group_id_bytes);

        let mut peer_members = Vec::new();
        let mut total_members = 0usize;
        for member in group.members() {
            total_members += 1;
            let Ok(parsed_id) =
                serde_json::from_slice::<MlsMemberIdentity>(member.credential.serialized_content())
            else {
                continue;
            };
            if parsed_id.user_id != self_user_id {
                if let Ok(pub_arr) = <[u8; 32]>::try_from(member.signature_key.as_slice()) {
                    peer_members.push((parsed_id, pub_arr));
                }
            }
        }

        Ok(JoinedMlsWelcome {
            group_id_hex,
            group_id_hash,
            peer_members,
            total_members,
        })
    }

    /// Encrypts an inner `MlsAppPayload` as an OpenMLS application message (`PrivateMessage`).
    pub fn encrypt_application_payload(
        &self,
        identity_key: &StoredDeviceIdentityKey,
        group_id_hex: &str,
        payload: &MlsAppPayload,
    ) -> Result<Vec<u8>, KilatError> {
        let group_id_bytes = hex::decode(group_id_hex).map_err(|_| KilatError::ValidationError {
            detail: "invalid hex group_id".into(),
        })?;
        let group_id = GroupId::from_slice(&group_id_bytes);
        let mut group = MlsGroup::load(self.provider.storage(), &group_id)
            .map_err(|e| KilatError::CryptoError {
                detail: format!("failed to read MLS group from storage: {e}"),
            })?
            .ok_or_else(|| KilatError::CryptoError {
                detail: "MLS group state not found in storage".into(),
            })?;

        let signer = SignatureKeyPair::from_raw(
            SignatureScheme::ED25519,
            identity_key.secret_bytes.to_vec(),
            identity_key.public_bytes.to_vec(),
        );
        let plaintext = Zeroizing::new(serde_json::to_vec(payload).map_err(|e| {
            KilatError::CryptoError {
                detail: format!("failed to serialize inner MLS payload: {e}"),
            }
        })?);

        let mls_out = group
            .create_message(&self.provider, &signer, &plaintext)
            .map_err(|e| KilatError::CryptoError {
                detail: format!("OpenMLS application encryption failed: {e}"),
            })?;

        mls_out.to_bytes().map_err(|e| KilatError::CryptoError {
            detail: format!("OpenMLS message serialization failed: {e}"),
        })
    }

    /// Decrypts and authenticates an incoming OpenMLS `ProtocolMessage` (application message or commit).
    pub fn decrypt_group_envelope(
        &self,
        group_id_hex: &str,
        ciphertext: &[u8],
    ) -> Result<DecryptedMlsOutcome, KilatError> {
        let group_id_bytes = hex::decode(group_id_hex).map_err(|_| KilatError::ValidationError {
            detail: "invalid hex group_id".into(),
        })?;
        let group_id = GroupId::from_slice(&group_id_bytes);
        let mut group = MlsGroup::load(self.provider.storage(), &group_id)
            .map_err(|e| KilatError::CryptoError {
                detail: format!("failed to load MLS group: {e}"),
            })?
            .ok_or_else(|| KilatError::CryptoError {
                detail: "unknown MLS group for incoming envelope".into(),
            })?;

        let mls_in = MlsMessageIn::tls_deserialize_exact(ciphertext).map_err(|e| {
            KilatError::CryptoError {
                detail: format!("malformed MLS ciphertext: {e}"),
            }
        })?;
        let proto_msg = mls_in.try_into_protocol_message().map_err(|_| {
            KilatError::CryptoError {
                detail: "expected MLS ProtocolMessage (PrivateMessage/PublicMessage)".into(),
            }
        })?;

        let processed = group
            .process_message(&self.provider, proto_msg)
            .map_err(|e| KilatError::CryptoError {
                detail: format!("OpenMLS authentication/decryption rejected envelope: {e}"),
            })?;

        // Extract authenticated sender leaf key & credential from current group ratchet tree if Member.
        let mut sender_identity = None;
        let mut sender_signature_pub = None;
        if let Sender::Member(leaf_idx) = processed.sender() {
            if let Some(member) = group.members().find(|m| m.index == *leaf_idx) {
                sender_identity = serde_json::from_slice::<MlsMemberIdentity>(
                    member.credential.serialized_content(),
                )
                .ok();
                sender_signature_pub = <[u8; 32]>::try_from(member.signature_key.as_slice()).ok();
            }
        }

        match processed.into_content() {
            ProcessedMessageContent::ApplicationMessage(app_msg) => {
                let raw = Zeroizing::new(app_msg.into_bytes());
                let payload: MlsAppPayload =
                    serde_json::from_slice(&raw).map_err(|e| KilatError::CryptoError {
                        detail: format!("invalid decrypted inner payload format: {e}"),
                    })?;
                Ok(DecryptedMlsOutcome::Application {
                    sender_identity,
                    sender_signature_pub,
                    payload: Box::new(payload),
                })
            }
            ProcessedMessageContent::StagedCommitMessage(staged_commit) => {
                group
                    .merge_staged_commit(&self.provider, *staged_commit)
                    .map_err(|e| KilatError::CryptoError {
                        detail: format!("failed to merge OpenMLS commit: {e}"),
                    })?;
                let mut active_members = Vec::new();
                for member in group.members() {
                    if let (Ok(parsed_id), Ok(pub_arr)) = (
                        serde_json::from_slice::<MlsMemberIdentity>(
                            member.credential.serialized_content(),
                        ),
                        <[u8; 32]>::try_from(member.signature_key.as_slice()),
                    ) {
                        active_members.push((parsed_id, pub_arr));
                    }
                }
                Ok(DecryptedMlsOutcome::CommitMerged {
                    new_epoch: group.epoch().as_u64(),
                    active_members,
                })
            }
            ProcessedMessageContent::ProposalMessage(queued_proposal) => {
                group
                    .store_pending_proposal(self.provider.storage(), *queued_proposal)
                    .map_err(|e| KilatError::CryptoError {
                        detail: format!("failed to store MLS proposal: {e}"),
                    })?;
                Ok(DecryptedMlsOutcome::ProposalQueued)
            }
            ProcessedMessageContent::ExternalJoinProposalMessage(queued_proposal) => {
                group
                    .store_pending_proposal(self.provider.storage(), *queued_proposal)
                    .map_err(|e| KilatError::CryptoError {
                        detail: format!("failed to store MLS external join proposal: {e}"),
                    })?;
                Ok(DecryptedMlsOutcome::ProposalQueued)
            }
        }
    }
}

/// Computes opaque hex SHA-256 of an OpenMLS `group_id` for zero-knowledge server routing.
pub fn compute_group_id_hash(group_id_bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"kilat-group-id-v1:");
    hasher.update(group_id_bytes);
    hex::encode(hasher.finalize())
}

// ============================================================================
// Flow F03: AES-256-GCM Per-File Client-Side Media Encryption
// ============================================================================

/// Encrypts attachment bytes client-side using a fresh random 256-bit key and 96-bit nonce (`OsRng`).
pub fn encrypt_media_attachment(plaintext: &[u8]) -> Result<EncryptedMediaOutput, KilatError> {
    if plaintext.is_empty() || plaintext.len() > MAX_MEDIA_BYTES {
        return Err(KilatError::ValidationError {
            detail: format!("attachment size must be 1..={MAX_MEDIA_BYTES} bytes"),
        });
    }

    let mut file_key = Zeroizing::new([0u8; 32]);
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut *file_key);
    OsRng.fill_bytes(&mut nonce);

    let cipher = Aes256Gcm::new_from_slice(&*file_key).map_err(|_| KilatError::CryptoError {
        detail: "failed to initialize AES-256-GCM".into(),
    })?;
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce), plaintext)
        .map_err(|_| KilatError::CryptoError {
            detail: "AES-256-GCM attachment encryption failed".into(),
        })?;

    if ciphertext.len() > MAX_MEDIA_BYTES {
        return Err(KilatError::ValidationError {
            detail: "encrypted attachment exceeds 50 MiB limit".into(),
        });
    }

    let mut hasher = Sha256::new();
    hasher.update(&ciphertext);
    let sha256_hex = hex::encode(hasher.finalize());

    Ok(EncryptedMediaOutput {
        ciphertext,
        sha256_hex,
        file_key,
        nonce,
    })
}

/// Verifies ciphertext SHA-256 and decrypts an attachment with AES-256-GCM.
/// Rejects tampered ciphertext or wrong file key/nonce.
pub fn decrypt_media_attachment(
    ciphertext: &[u8],
    expected_sha256_hex: &str,
    file_key: &[u8; 32],
    nonce: &[u8; 12],
) -> Result<Vec<u8>, KilatError> {
    let mut hasher = Sha256::new();
    hasher.update(ciphertext);
    let actual_hex = hex::encode(hasher.finalize());
    if !actual_hex.eq_ignore_ascii_case(expected_sha256_hex) {
        return Err(KilatError::CryptoError {
            detail: "encrypted media SHA-256 integrity check failed".into(),
        });
    }

    let cipher = Aes256Gcm::new_from_slice(file_key).map_err(|_| KilatError::CryptoError {
        detail: "failed to initialize AES-256-GCM".into(),
    })?;
    cipher
        .decrypt(Nonce::from_slice(nonce), ciphertext)
        .map_err(|_| KilatError::CryptoError {
            detail: "AES-256-GCM authentication tag verification failed (tampered blob or wrong key)"
                .into(),
        })
}

// ============================================================================
// Flow F04: 60-Digit Safety Number & QR Payload
// ============================================================================

fn half_fingerprint_30_digits_multi(user_id: &str, identity_pubs: &[[u8; 32]]) -> String {
    let mut sorted_pubs = identity_pubs.to_vec();
    sorted_pubs.sort_unstable();
    sorted_pubs.dedup();

    // Iterative SHA-512 (5,200 rounds) domain-separated across all sorted device keys for `user_id`.
    let mut digest = {
        let mut h = Sha512::new();
        h.update(b"kilat-safety-number-v1:");
        h.update(user_id.as_bytes());
        for pk in &sorted_pubs {
            h.update(b":");
            h.update(pk);
        }
        h.finalize()
    };
    for _ in 1..5_200 {
        let mut h = Sha512::new();
        h.update(digest);
        for pk in &sorted_pubs {
            h.update(pk);
        }
        digest = h.finalize();
    }

    // 6 chunks of 5 bytes -> 6 blocks of 5 decimal digits = 30 digits per party.
    let mut digits = String::with_capacity(30);
    for chunk_idx in 0..6 {
        let offset = chunk_idx * 5;
        let val = ((digest[offset] as u64) << 32)
            | ((digest[offset + 1] as u64) << 24)
            | ((digest[offset + 2] as u64) << 16)
            | ((digest[offset + 3] as u64) << 8)
            | (digest[offset + 4] as u64);
        digits.push_str(&format!("{:05}", val % 100_000));
    }
    digits
}

/// Computes an order-independent 60-digit Safety Number across single- or multi-device identities.
pub fn compute_safety_number_multi(
    our_user_id: &str,
    our_pubs: &[[u8; 32]],
    peer_user_id: &str,
    peer_pubs: &[[u8; 32]],
) -> String {
    let mut our_sorted = our_pubs.to_vec();
    our_sorted.sort_unstable();
    let mut peer_sorted = peer_pubs.to_vec();
    peer_sorted.sort_unstable();

    let mut halves = [
        (
            our_user_id,
            our_sorted,
            half_fingerprint_30_digits_multi(our_user_id, our_pubs),
        ),
        (
            peer_user_id,
            peer_sorted,
            half_fingerprint_30_digits_multi(peer_user_id, peer_pubs),
        ),
    ];
    halves.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));

    let combined = format!("{}{}", halves[0].2, halves[1].2);
    combined
        .as_bytes()
        .chunks(5)
        .map(|c| std::str::from_utf8(c).unwrap_or("00000"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Computes an order-independent 60-digit Safety Number formatted as 12 groups of 5 digits.
pub fn compute_safety_number(
    our_user_id: &str,
    our_pub: &[u8; 32],
    peer_user_id: &str,
    peer_pub: &[u8; 32],
) -> String {
    compute_safety_number_multi(
        our_user_id,
        std::slice::from_ref(our_pub),
        peer_user_id,
        std::slice::from_ref(peer_pub),
    )
}

/// Derives a 256-bit key from a user passphrase and 128-bit random salt using Argon2id
/// (for encrypted local chat backup export/import).
pub fn derive_backup_key_argon2id(
    passphrase: &[u8],
    salt: &[u8; 16],
) -> Result<Zeroizing<[u8; 32]>, KilatError> {
    let mut derived = Zeroizing::new([0u8; 32]);
    argon2::Argon2::default()
        .hash_password_into(passphrase, salt, &mut *derived)
        .map_err(|e| KilatError::CryptoError {
            detail: format!("Argon2id key derivation failed: {e}"),
        })?;
    Ok(derived)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_aes256_gcm_roundtrip_and_tamper_rejection() {
        let original = b"Confidential architectural PDF content for Kilat E2EE";
        let encrypted = encrypt_media_attachment(original).unwrap();
        assert_ne!(encrypted.ciphertext, original);

        // Happy path decryption
        let decrypted = decrypt_media_attachment(
            &encrypted.ciphertext,
            &encrypted.sha256_hex,
            &encrypted.file_key,
            &encrypted.nonce,
        )
        .unwrap();
        assert_eq!(decrypted, original);

        // Wrong key must fail
        let wrong_key = [7u8; 32];
        assert!(decrypt_media_attachment(
            &encrypted.ciphertext,
            &encrypted.sha256_hex,
            &wrong_key,
            &encrypted.nonce
        )
        .is_err());

        // Tampered ciphertext (even with recomputed SHA-256) must fail GCM authentication tag!
        let mut tampered = encrypted.ciphertext.clone();
        tampered[0] ^= 0xFF;
        let mut h = Sha256::new();
        h.update(&tampered);
        let forged_sha = hex::encode(h.finalize());
        assert!(decrypt_media_attachment(
            &tampered,
            &forged_sha,
            &encrypted.file_key,
            &encrypted.nonce
        )
        .is_err());
    }

    #[test]
    fn safety_number_is_60_digits_symmetric_and_key_sensitive() {
        let alice_key = MlsCryptoEngine::generate_device_identity_key();
        let bob_key = MlsCryptoEngine::generate_device_identity_key();
        let mallory_key = MlsCryptoEngine::generate_device_identity_key();

        let sn_ab = compute_safety_number("u-alice", &alice_key.public_bytes, "u-bob", &bob_key.public_bytes);
        let sn_ba = compute_safety_number("u-bob", &bob_key.public_bytes, "u-alice", &alice_key.public_bytes);
        assert_eq!(sn_ab, sn_ba);

        let digit_count = sn_ab.chars().filter(|c| c.is_ascii_digit()).count();
        assert_eq!(digit_count, 60);

        let sn_mitm = compute_safety_number(
            "u-alice",
            &alice_key.public_bytes,
            "u-bob",
            &mallory_key.public_bytes,
        );
        assert_ne!(sn_ab, sn_mitm);
    }
}
