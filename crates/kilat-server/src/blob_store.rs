//! Encrypted ciphertext blob storage trait + local filesystem implementation.
//!
//! `kilat-server` never sees media keys or filenames — only raw AES-256-GCM ciphertext bytes.

use std::path::{Path, PathBuf};

use kilat_proto::MAX_MEDIA_BYTES;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum BlobStoreError {
    #[error("blob size {0} is outside allowed range 1..={MAX_MEDIA_BYTES}")]
    InvalidSize(usize),
    #[error("invalid storage path")]
    InvalidPath,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

pub struct LocalBlobStore {
    root_dir: PathBuf,
}

impl LocalBlobStore {
    pub fn new(root_dir: PathBuf) -> Result<Self, BlobStoreError> {
        std::fs::create_dir_all(&root_dir)?;
        Ok(Self { root_dir })
    }

    pub async fn put_ciphertext(
        &self,
        blob_id: &str,
        ciphertext: &[u8],
    ) -> Result<String, BlobStoreError> {
        if ciphertext.is_empty() || ciphertext.len() > MAX_MEDIA_BYTES {
            return Err(BlobStoreError::InvalidSize(ciphertext.len()));
        }
        // Strict UUID/hex filename check to prevent path traversal.
        if !blob_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(BlobStoreError::InvalidPath);
        }
        let rel_name = format!("{blob_id}.bin");
        let tmp_path = self.root_dir.join(format!("{blob_id}.tmp"));
        let final_path = self.root_dir.join(&rel_name);

        tokio::fs::write(&tmp_path, ciphertext).await?;
        tokio::fs::rename(&tmp_path, &final_path).await?;
        Ok(rel_name)
    }

    pub async fn get_ciphertext(&self, rel_path: &str) -> Result<Vec<u8>, BlobStoreError> {
        if rel_path.contains("..") || rel_path.contains('/') || rel_path.contains('\\') {
            return Err(BlobStoreError::InvalidPath);
        }
        let full_path = self.root_dir.join(rel_path);
        let bytes = tokio::fs::read(full_path).await?;
        Ok(bytes)
    }

    pub async fn delete_ciphertext(&self, rel_path: &str) {
        if rel_path.contains("..") || rel_path.contains('/') || rel_path.contains('\\') {
            return;
        }
        let full_path: PathBuf = Path::new(&self.root_dir).join(rel_path);
        let _ = tokio::fs::remove_file(full_path).await;
    }
}
