//! In-memory WebSocket connection hub and shared server state.
//!
//! Coordinates atomic backlog flush + live push ordering (`min_live_envelope_id`)
//! and enforces bounded per-socket queues to prevent slow-consumer memory exhaustion.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use kilat_proto::ServerWsFrame;
use tokio::sync::mpsc::Sender;
use zeroize::Zeroizing;

use crate::blob_store::LocalBlobStore;
use crate::db::{sha256_bytes, ServerDb, StoredEnvelope};

pub const WS_CHANNEL_CAPACITY: usize = 256;
pub const MAX_SOCKETS_PER_DEVICE: usize = 4;

struct ActiveWsSocket {
    conn_id: u64,
    min_live_envelope_id: i64,
    tx: Sender<ServerWsFrame>,
}

type DeviceWsHub = HashMap<String, Vec<ActiveWsSocket>>;

fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

pub struct AppState {
    pub db: ServerDb,
    pub blobs: LocalBlobStore,
    invite_code_hash: Option<[u8; 32]>,
    next_conn_id: AtomicU64,
    ws_hub: RwLock<DeviceWsHub>,
}

impl AppState {
    pub fn new(data_dir: &Path) -> Result<Arc<Self>, String> {
        Self::new_with_invite(data_dir, None)
    }

    pub fn new_with_invite(
        data_dir: &Path,
        invite_code: Option<Zeroizing<String>>,
    ) -> Result<Arc<Self>, String> {
        std::fs::create_dir_all(data_dir)
            .map_err(|e| format!("failed to create server data dir: {e}"))?;
        let db = ServerDb::open(&data_dir.join("server.db"))
            .map_err(|e| format!("failed to open server SQLite DB: {e}"))?;
        let blobs = LocalBlobStore::new(data_dir.join("blobs"))
            .map_err(|e| format!("failed to initialize blob store: {e}"))?;

        let invite_code_hash = invite_code
            .as_ref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| sha256_bytes(s.as_bytes()));

        Ok(Arc::new(Self {
            db,
            blobs,
            invite_code_hash,
            next_conn_id: AtomicU64::new(1),
            ws_hub: RwLock::new(HashMap::new()),
        }))
    }

    /// Verifies optional registration invite code in constant time.
    pub fn verify_invite_code(&self, provided: Option<&str>) -> bool {
        let Some(expected_hash) = &self.invite_code_hash else {
            return true;
        };
        let Some(raw) = provided.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        let provided_hash = sha256_bytes(raw.as_bytes());
        ct_eq_32(&provided_hash, expected_hash)
    }

    /// Atomically reads pending offline envelopes, enqueues them onto `tx` in `id ASC` order,
    /// and registers `tx` with `min_live_envelope_id = max_flushed_id` so concurrent senders
    /// cannot deliver live frames out-of-order or twice during connect.
    pub fn register_ws_with_backlog<F>(
        &self,
        device_id: &str,
        tx: Sender<ServerWsFrame>,
        mut map_envelope: F,
    ) -> u64
    where
        F: FnMut(StoredEnvelope) -> ServerWsFrame,
    {
        let conn_id = self.next_conn_id.fetch_add(1, Ordering::Relaxed);
        let mut hub = self.ws_hub.write().expect("ws_hub poisoned");

        let mut max_flushed_id = 0i64;
        if let Ok(pending) = self.db.list_pending_envelopes(device_id) {
            for env in pending {
                if env.id > max_flushed_id {
                    max_flushed_id = env.id;
                }
                if tx.try_send(map_envelope(env)).is_err() {
                    // Backlog exceeds WS_CHANNEL_CAPACITY; remaining items stay un-ACKed in SQLite
                    // and will flush on the client's next reconnect/drain cycle.
                    break;
                }
            }
        }

        let list = hub.entry(device_id.to_string()).or_default();
        while list.len() >= MAX_SOCKETS_PER_DEVICE {
            list.remove(0);
        }
        list.push(ActiveWsSocket {
            conn_id,
            min_live_envelope_id: max_flushed_id,
            tx,
        });
        conn_id
    }

    pub fn unregister_ws(&self, device_id: &str, conn_id: u64) {
        let mut hub = self.ws_hub.write().expect("ws_hub poisoned");
        if let Some(list) = hub.get_mut(device_id) {
            list.retain(|sock| sock.conn_id != conn_id);
            if list.is_empty() {
                hub.remove(device_id);
            }
        }
    }

    /// Pushes a newly persisted live envelope (`envelope_id > min_live_envelope_id`) to active sockets.
    /// Drops slow/stalled sockets whose bounded buffer is full rather than growing RAM unboundedly.
    pub fn push_to_device(
        &self,
        device_id: &str,
        envelope_id: i64,
        frame: &ServerWsFrame,
    ) -> usize {
        let mut hub = self.ws_hub.write().expect("ws_hub poisoned");
        let Some(conns) = hub.get_mut(device_id) else {
            return 0;
        };
        let mut delivered = 0;
        conns.retain(|sock| {
            if envelope_id <= sock.min_live_envelope_id {
                return true;
            }
            match sock.tx.try_send(frame.clone()) {
                Ok(()) => {
                    delivered += 1;
                    true
                }
                Err(_) => false,
            }
        });
        if conns.is_empty() {
            hub.remove(device_id);
        }
        delivered
    }
}
