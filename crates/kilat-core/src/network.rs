//! HTTP + WebSocket relay transport client with strict TLS 1.3 enforcement (`B-04`),
//! reverse-proxy subpath preservation (`B-14`), bounded WS frame limits (`B-10`),
//! and low-latency realtime WebSocket event listener (`K-09`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use kilat_proto::{
    ApiErrorResponse, ClaimKeyPackagesResponse, ClientWsFrame, KeyPackageStatusResponse,
    LoginRequest, LoginResponse, MediaUploadResponse, PublicProfileResponse, RegisterRequest,
    RegisterResponse, ServerWsFrame, UploadKeyPackagesRequest, UploadKeyPackagesResponse,
};
use reqwest::header::{HeaderValue, AUTHORIZATION};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::Connector;
use url::Url;

use crate::error::KilatError;
use crate::storage::now_ms;

/// Maximum WebSocket frame/message size accepted by client (512 KiB).
const MAX_WS_FRAME_BYTES: usize = 512 * 1024;

/// Validates `server_url` against `rust-e2ee-security` Rule 8:
/// Plaintext `http://` or `ws://` is strictly forbidden outside `127.0.0.1` / `localhost` / `::1`.
pub fn validate_and_normalize_server_url(raw_url: &str) -> Result<Url, KilatError> {
    let mut parsed = Url::parse(raw_url.trim()).map_err(|e| KilatError::ValidationError {
        detail: format!("invalid server URL '{raw_url}': {e}"),
    })?;

    let host = parsed.host_str().unwrap_or_default();
    let is_loopback = matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]");

    match parsed.scheme() {
        "https" => {}
        "http" if is_loopback => {}
        "http" => {
            return Err(KilatError::InsecureTransport {
                detail: format!(
                    "plaintext http:// is forbidden for non-loopback host '{host}'; use https:// (TLS 1.3)"
                ),
            });
        }
        other => {
            return Err(KilatError::ValidationError {
                detail: format!("unsupported URL scheme '{other}' (expected https://)"),
            });
        }
    }

    if parsed.path() == "/" {
        parsed.set_path("");
    }
    Ok(parsed)
}

/// Derives `/v1/ws` WebSocket URL while preserving any reverse-proxy base subpath (`B-14`).
pub fn to_websocket_url(base_http_url: &Url) -> Result<String, KilatError> {
    let mut ws_url = base_http_url.clone();
    let ws_scheme = match base_http_url.scheme() {
        "https" => "wss",
        "http" => "ws",
        other => {
            return Err(KilatError::InsecureTransport {
                detail: format!("cannot derive WebSocket URL from scheme '{other}'"),
            })
        }
    };
    ws_url
        .set_scheme(ws_scheme)
        .map_err(|_| KilatError::ValidationError {
            detail: "failed to set WebSocket URL scheme".into(),
        })?;
    let base_path = base_http_url.path().trim_end_matches('/');
    let full_ws_path = if base_path.is_empty() {
        "/v1/ws".to_string()
    } else {
        format!("{base_path}/v1/ws")
    };
    ws_url.set_path(&full_ws_path);
    Ok(ws_url.to_string())
}

/// Builds a strict TLS 1.3-only `rustls::ClientConfig` (`B-04`) so TLS 1.2 downgrade is impossible.
#[allow(deprecated)]
fn build_tls13_ws_connector() -> Result<Connector, KilatError> {
    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| KilatError::InsecureTransport {
            detail: format!("failed to enforce TLS 1.3 on WebSocket client: {e}"),
        })?
        .with_root_certificates(root_store)
        .with_no_client_auth();
    Ok(Connector::Rustls(Arc::new(cfg)))
}

fn bounded_ws_config() -> WebSocketConfig {
    WebSocketConfig {
        max_message_size: Some(MAX_WS_FRAME_BYTES),
        max_frame_size: Some(MAX_WS_FRAME_BYTES),
        ..Default::default()
    }
}

#[derive(Clone)]
pub struct RelayHttpClient {
    base_url: Url,
    http: reqwest::Client,
}

impl RelayHttpClient {
    pub fn new(server_url: &str) -> Result<Self, KilatError> {
        let base_url = validate_and_normalize_server_url(server_url)?;
        let host = base_url.host_str().unwrap_or_default();
        let is_loopback = matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]");
        let mut builder = reqwest::Client::builder()
            .use_rustls_tls()
            .min_tls_version(reqwest::tls::Version::TLS_1_3)
            .pool_max_idle_per_host(1)
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(10));
        if is_loopback {
            builder = builder.no_proxy();
        }
        let http = builder.build().map_err(|e| KilatError::NetworkError {
            detail: format!("failed to build TLS 1.3 HTTP client: {e}"),
        })?;
        Ok(Self { base_url, http })
    }

    pub fn base_url(&self) -> &Url {
        &self.base_url
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}{}", self.base_url.as_str().trim_end_matches('/'), path)
    }

    async fn parse_error(resp: reqwest::Response) -> KilatError {
        let status = resp.status();
        if let Ok(err_body) = resp.json::<ApiErrorResponse>().await {
            KilatError::NetworkError {
                detail: format!("HTTP {status} [{}]: {}", err_body.code, err_body.message),
            }
        } else {
            KilatError::NetworkError {
                detail: format!("HTTP {status} from relay server"),
            }
        }
    }

    pub async fn register(&self, req: &RegisterRequest) -> Result<RegisterResponse, KilatError> {
        let resp = self
            .http
            .post(self.endpoint("/v1/auth/register"))
            .json(req)
            .send()
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("register request failed: {e}"),
            })?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        resp.json().await.map_err(|e| KilatError::NetworkError {
            detail: format!("invalid register response JSON: {e}"),
        })
    }

    pub async fn login(&self, req: &LoginRequest) -> Result<LoginResponse, KilatError> {
        let resp = self
            .http
            .post(self.endpoint("/v1/auth/login"))
            .json(req)
            .send()
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("login request failed: {e}"),
            })?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        resp.json().await.map_err(|e| KilatError::NetworkError {
            detail: format!("invalid login response JSON: {e}"),
        })
    }

    pub async fn upload_key_packages(
        &self,
        token: &str,
        packages_b64: Vec<String>,
    ) -> Result<UploadKeyPackagesResponse, KilatError> {
        let resp = self
            .http
            .post(self.endpoint("/v1/keys/packages"))
            .bearer_auth(token)
            .json(&UploadKeyPackagesRequest {
                packages: packages_b64,
            })
            .send()
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("key package upload failed: {e}"),
            })?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        resp.json().await.map_err(|e| KilatError::NetworkError {
            detail: format!("invalid key package upload response: {e}"),
        })
    }

    pub async fn key_package_status(
        &self,
        token: &str,
    ) -> Result<KeyPackageStatusResponse, KilatError> {
        let resp = self
            .http
            .get(self.endpoint("/v1/keys/status"))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("key status check failed: {e}"),
            })?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        resp.json().await.map_err(|e| KilatError::NetworkError {
            detail: format!("invalid key status response: {e}"),
        })
    }

    pub async fn claim_key_packages(
        &self,
        token: &str,
        handle: &str,
    ) -> Result<ClaimKeyPackagesResponse, KilatError> {
        let resp = self
            .http
            .get(self.endpoint(&format!("/v1/keys/claim/{handle}")))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("claim KeyPackage request failed: {e}"),
            })?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        resp.json().await.map_err(|e| KilatError::NetworkError {
            detail: format!("invalid claim KeyPackage response: {e}"),
        })
    }

    pub async fn get_public_profile(
        &self,
        token: &str,
        handle: &str,
    ) -> Result<PublicProfileResponse, KilatError> {
        let resp = self
            .http
            .get(self.endpoint(&format!("/v1/users/{handle}")))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("profile request failed: {e}"),
            })?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        resp.json().await.map_err(|e| KilatError::NetworkError {
            detail: format!("invalid public profile response: {e}"),
        })
    }

    pub async fn upload_encrypted_media(
        &self,
        token: &str,
        ciphertext: Vec<u8>,
    ) -> Result<MediaUploadResponse, KilatError> {
        let resp = self
            .http
            .post(self.endpoint("/v1/media"))
            .bearer_auth(token)
            .body(ciphertext)
            .send()
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("encrypted media upload failed: {e}"),
            })?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        resp.json().await.map_err(|e| KilatError::NetworkError {
            detail: format!("invalid media upload response: {e}"),
        })
    }

    pub async fn download_encrypted_media(
        &self,
        token: &str,
        blob_id: &str,
    ) -> Result<Vec<u8>, KilatError> {
        let resp = self
            .http
            .get(self.endpoint(&format!("/v1/media/{blob_id}")))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("encrypted media download failed: {e}"),
            })?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        let bytes = resp.bytes().await.map_err(|e| KilatError::NetworkError {
            detail: format!("failed reading encrypted media stream: {e}"),
        })?;
        Ok(bytes.to_vec())
    }
}

async fn open_authenticated_websocket(
    base_url: &Url,
    bearer_token: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    KilatError,
> {
    let ws_url = to_websocket_url(base_url)?;
    let mut request = ws_url
        .into_client_request()
        .map_err(|e| KilatError::NetworkError {
            detail: format!("failed to build WebSocket request: {e}"),
        })?;
    let auth_header = HeaderValue::from_str(&format!("Bearer {bearer_token}")).map_err(|_| {
        KilatError::NetworkError {
            detail: "invalid characters in bearer token".into(),
        }
    })?;
    request.headers_mut().insert(AUTHORIZATION, auth_header);

    let connector = if base_url.scheme() == "https" {
        Some(build_tls13_ws_connector()?)
    } else {
        Some(Connector::Plain)
    };

    let (ws_stream, _) = tokio_tungstenite::connect_async_tls_with_config(
        request,
        Some(bounded_ws_config()),
        false,
        connector,
    )
    .await
    .map_err(|e| KilatError::NetworkError {
        detail: format!("WebSocket connection failed: {e}"),
    })?;
    Ok(ws_stream)
}

/// Connects to `/v1/ws` (TLS 1.3 enforced for non-loopback), flushes `outbound` frames,
/// drains all pending incoming `ServerWsFrame`s until idle (`idle_wait`), and invokes
/// `on_frame` before sending `ClientWsFrame::Ack` back to the server.
pub async fn run_ws_sync_round<F, Fut>(
    base_url: &Url,
    bearer_token: &str,
    outbound: Vec<ClientWsFrame>,
    idle_wait: Duration,
    mut on_frame: F,
) -> Result<(), KilatError>
where
    F: FnMut(ServerWsFrame) -> Fut,
    Fut: std::future::Future<Output = Result<(Option<i64>, Vec<ClientWsFrame>), KilatError>>,
{
    let ws_stream = open_authenticated_websocket(base_url, bearer_token).await?;
    let (mut sink, mut stream) = ws_stream.split();

    let mut pending_sent_acks = 0usize;
    for frame in outbound {
        if matches!(frame, ClientWsFrame::Send { .. }) {
            pending_sent_acks += 1;
        }
        let json = serde_json::to_string(&frame).map_err(|e| KilatError::NetworkError {
            detail: format!("failed to encode WS frame: {e}"),
        })?;
        sink.send(WsMessage::Text(json))
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("failed to send WS frame: {e}"),
            })?;
    }

    loop {
        let wait_dur = if pending_sent_acks > 0 {
            Duration::from_secs(5)
        } else {
            idle_wait
        };
        let next_item = match timeout(wait_dur, stream.next()).await {
            Ok(Some(Ok(msg))) => msg,
            Ok(Some(Err(e))) => {
                return Err(KilatError::NetworkError {
                    detail: format!("WebSocket stream error: {e}"),
                })
            }
            Ok(None) | Err(_) => break,
        };

        if let WsMessage::Text(text) = next_item {
            let server_frame: ServerWsFrame =
                serde_json::from_str(&text).map_err(|e| KilatError::NetworkError {
                    detail: format!("malformed server WS frame: {e}"),
                })?;
            if matches!(
                server_frame,
                ServerWsFrame::SentAck { .. } | ServerWsFrame::Error { .. }
            ) && pending_sent_acks > 0
            {
                pending_sent_acks -= 1;
            }

            let (ack_envelope_id, follow_up_sends) = on_frame(server_frame).await?;
            if let Some(envelope_id) = ack_envelope_id {
                let ack_json =
                    serde_json::to_string(&ClientWsFrame::Ack { envelope_id }).map_err(|e| {
                        KilatError::NetworkError {
                            detail: format!("failed to encode ACK frame: {e}"),
                        }
                    })?;
                sink.send(WsMessage::Text(ack_json))
                    .await
                    .map_err(|e| KilatError::NetworkError {
                        detail: format!("failed to transmit ACK frame: {e}"),
                    })?;
            }
            for follow_up in follow_up_sends {
                if matches!(follow_up, ClientWsFrame::Send { .. }) {
                    pending_sent_acks += 1;
                }
                let json =
                    serde_json::to_string(&follow_up).map_err(|e| KilatError::NetworkError {
                        detail: format!("failed to encode follow-up WS frame: {e}"),
                    })?;
                sink.send(WsMessage::Text(json))
                    .await
                    .map_err(|e| KilatError::NetworkError {
                        detail: format!("failed to send follow-up WS frame: {e}"),
                    })?;
            }
        }
    }

    let _ = sink.close().await;
    Ok(())
}

/// Persistent realtime WebSocket push listener (`K-09`) with 20-second Ping/Pong heartbeat.
/// Parks at 0% CPU without holding `mls_lock`; the instant any `Deliver` frame arrives,
/// invokes `on_deliver_async`, ACKs + flushes follow-up receipts, drains a 40ms burst, and returns.
pub async fn run_ws_realtime_listen<F, Fut>(
    base_url: &Url,
    bearer_token: &str,
    max_listen: Duration,
    mut on_deliver_async: F,
) -> Result<(), KilatError>
where
    F: FnMut(ServerWsFrame) -> Fut,
    Fut: std::future::Future<Output = Result<(Option<i64>, Vec<ClientWsFrame>), KilatError>>,
{
    let ws_stream = open_authenticated_websocket(base_url, bearer_token).await?;
    let (mut sink, mut stream) = ws_stream.split();

    let deadline = Instant::now() + max_listen;
    let heartbeat = Duration::from_secs(20);
    let mut received_any_delivery = false;
    let mut pending_sent_acks = 0usize;

    loop {
        let now = Instant::now();
        let wait_dur = if pending_sent_acks > 0 {
            Duration::from_secs(4)
        } else if received_any_delivery {
            // Drain any immediate multi-frame burst (e.g. Welcome + App), then return to UI!
            Duration::from_millis(45)
        } else {
            if now >= deadline {
                break;
            }
            (deadline - now).min(heartbeat)
        };

        match timeout(wait_dur, stream.next()).await {
            Ok(Some(Ok(WsMessage::Text(text)))) => {
                let server_frame: ServerWsFrame =
                    serde_json::from_str(&text).map_err(|e| KilatError::NetworkError {
                        detail: format!("malformed server WS frame: {e}"),
                    })?;
                if matches!(server_frame, ServerWsFrame::Deliver { .. }) {
                    received_any_delivery = true;
                }
                if matches!(
                    server_frame,
                    ServerWsFrame::SentAck { .. } | ServerWsFrame::Error { .. }
                ) && pending_sent_acks > 0
                {
                    pending_sent_acks -= 1;
                }

                let (ack_id, follow_ups) = on_deliver_async(server_frame).await?;
                if let Some(envelope_id) = ack_id {
                    let ack_json =
                        serde_json::to_string(&ClientWsFrame::Ack { envelope_id }).map_err(|e| {
                            KilatError::NetworkError {
                                detail: format!("failed to encode ACK frame: {e}"),
                            }
                        })?;
                    sink.send(WsMessage::Text(ack_json))
                        .await
                        .map_err(|e| KilatError::NetworkError {
                            detail: format!("failed to send ACK frame: {e}"),
                        })?;
                }
                for follow_up in follow_ups {
                    if matches!(follow_up, ClientWsFrame::Send { .. }) {
                        pending_sent_acks += 1;
                    }
                    let json =
                        serde_json::to_string(&follow_up).map_err(|e| KilatError::NetworkError {
                            detail: format!("failed to encode follow-up WS frame: {e}"),
                        })?;
                    sink.send(WsMessage::Text(json))
                        .await
                        .map_err(|e| KilatError::NetworkError {
                            detail: format!("failed to send follow-up WS frame: {e}"),
                        })?;
                }
            }
            Ok(Some(Ok(WsMessage::Close(_)))) | Ok(None) => break,
            Ok(Some(Ok(_))) => {}
            Ok(Some(Err(e))) => {
                return Err(KilatError::NetworkError {
                    detail: format!("WebSocket realtime stream error: {e}"),
                })
            }
            Err(_) => {
                if received_any_delivery || Instant::now() >= deadline {
                    break;
                }
                // Heartbeat interval elapsed while idle: send application Ping (`architecture.md` §6.5).
                let ping_json =
                    serde_json::to_string(&ClientWsFrame::Ping { ts: now_ms() }).map_err(|e| {
                        KilatError::NetworkError {
                            detail: format!("failed to encode heartbeat ping: {e}"),
                        }
                    })?;
                if sink.send(WsMessage::Text(ping_json)).await.is_err() {
                    break;
                }
            }
        }
    }

    let _ = sink.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_security_rejects_non_loopback_plaintext_http() {
        assert!(validate_and_normalize_server_url("https://relay.kilat.example").is_ok());
        assert!(validate_and_normalize_server_url("http://127.0.0.1:8443").is_ok());
        assert!(validate_and_normalize_server_url("http://localhost:8443").is_ok());
        assert!(validate_and_normalize_server_url("http://[::1]:8443").is_ok());

        let err = validate_and_normalize_server_url("http://relay.kilat.example:8443").unwrap_err();
        assert!(matches!(err, KilatError::InsecureTransport { .. }));
    }

    #[test]
    fn websocket_url_preserves_reverse_proxy_subpath() {
        let root = validate_and_normalize_server_url("https://relay.kilat.example").unwrap();
        assert_eq!(
            to_websocket_url(&root).unwrap(),
            "wss://relay.kilat.example/v1/ws"
        );

        let subpath =
            validate_and_normalize_server_url("https://example.com/kilat-relay/").unwrap();
        assert_eq!(
            to_websocket_url(&subpath).unwrap(),
            "wss://example.com/kilat-relay/v1/ws"
        );
    }
}
