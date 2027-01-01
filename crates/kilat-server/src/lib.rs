//! `kilat-server` library entrypoint: zero-knowledge E2EE relay server, TLS 1.3 builder,
//! background TTL sweeper, and test server harness.

pub mod blob_store;
pub mod db;
pub mod routes;
pub mod state;

use std::fs::File;
use std::io::BufReader;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rustls::ServerConfig;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use crate::routes::build_router;
use crate::state::AppState;

/// Enforces non-loopback TLS 1.3 requirement (`rust-e2ee-security` Rule 8).
pub fn validate_bind_security(
    bind_addr: SocketAddr,
    has_tls: bool,
    allow_behind_proxy: bool,
) -> Result<(), String> {
    if !bind_addr.ip().is_loopback() && !has_tls && !allow_behind_proxy {
        return Err(format!(
            "refusing to bind plaintext HTTP on non-loopback address {bind_addr}; \
             provide --tls-cert and --tls-key (TLS 1.3) or bind to 127.0.0.1 behind a local TLS 1.3 proxy"
        ));
    }
    Ok(())
}

/// Builds a strict TLS 1.3-only `rustls::ServerConfig` from PEM certificate & private key files.
#[allow(deprecated)]
pub fn build_tls13_server_config(cert_path: &Path, key_path: &Path) -> Result<Arc<ServerConfig>, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());

    let cert_file = File::open(cert_path).map_err(|e| format!("failed to open TLS cert: {e}"))?;
    let mut cert_reader = BufReader::new(cert_file);
    let certs = rustls_pemfile::certs(&mut cert_reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("invalid TLS cert PEM: {e}"))?;

    let key_file = File::open(key_path).map_err(|e| format!("failed to open TLS key: {e}"))?;
    let mut key_reader = BufReader::new(key_file);
    let key = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|e| format!("invalid TLS private key PEM: {e}"))?
        .ok_or_else(|| "no private key found in PEM file".to_string())?;

    let mut cfg = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| format!("TLS 1.3 protocol error: {e}"))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("TLS 1.3 config error: {e}"))?;
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

/// Spawns periodic TTL cleanup for expired un-ACKed envelopes and encrypted media blobs.
pub fn spawn_ttl_cleanup_worker(state: Arc<AppState>, interval: Duration) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        loop {
            ticker.tick().await;
            if let Ok((purged_env, expired_blobs)) = state.db.purge_expired() {
                for rel_path in &expired_blobs {
                    state.blobs.delete_ciphertext(rel_path).await;
                }
                if purged_env > 0 || !expired_blobs.is_empty() {
                    tracing::info!(
                        purged_envelopes = purged_env,
                        purged_blobs = expired_blobs.len(),
                        "TTL cleanup completed"
                    );
                }
            }
        }
    })
}

pub struct TestServerHandle {
    pub addr: SocketAddr,
    pub base_url: String,
    pub state: Arc<AppState>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    cleanup_handle: tokio::task::JoinHandle<()>,
}

impl TestServerHandle {
    pub fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.cleanup_handle.abort();
    }
}

impl Drop for TestServerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Spawns an ephemeral local loopback relay server (`127.0.0.1:0`) for integration tests.
pub async fn spawn_loopback_server(data_dir: &Path) -> Result<TestServerHandle, String> {
    let state = AppState::new(data_dir)?;
    let cleanup_handle = spawn_ttl_cleanup_worker(state.clone(), Duration::from_secs(60));
    let app = build_router(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("failed to bind test listener: {e}"))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("failed to query local addr: {e}"))?;

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    Ok(TestServerHandle {
        addr,
        base_url: format!("http://{addr}"),
        state,
        shutdown_tx: Some(shutdown_tx),
        cleanup_handle,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_loopback_plaintext_bind_is_rejected() {
        let public_addr: SocketAddr = "0.0.0.0:8443".parse().unwrap();
        assert!(validate_bind_security(public_addr, false, false).is_err());
        assert!(validate_bind_security(public_addr, true, false).is_ok());

        let loopback_addr: SocketAddr = "127.0.0.1:8443".parse().unwrap();
        assert!(validate_bind_security(loopback_addr, false, false).is_ok());
    }
}
