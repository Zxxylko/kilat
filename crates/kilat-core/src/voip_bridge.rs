//! Two-way WhatsApp VoIP Voice & Video Call bridge (`whatsapp-rust` `voip` feature).
//!
//! Uses bounded `async_channel` queues so audio (16 kHz mono PCM, 960 samples = 60 ms)
//! and hardware-accelerated H.264 Annex-B video frames cross the UniFFI boundary cleanly
//! between `AVAudioEngine` / Apple `VideoToolbox` (Swift) and `whatsapp-rust`'s UDP/DTLS/SCTP
//! relay transport (Rust).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use whatsapp_rust::async_channel::{self, Receiver, Sender};
use whatsapp_rust::prelude::*;
use whatsapp_rust::voip::{
    AudioSink, AudioSource, CallEvent, CallHandle, VideoFrame, VideoSink, VideoSource,
};
use whatsapp_rust::wacore::types::call::IncomingCall;

use crate::error::KilatError;

struct PcmSource(Receiver<Vec<i16>>);
impl AudioSource for PcmSource {
    fn frames(&self) -> Receiver<Vec<i16>> {
        self.0.clone()
    }
}

struct PcmSink(Sender<Vec<i16>>);
impl AudioSink for PcmSink {
    fn playout(&self) -> Sender<Vec<i16>> {
        self.0.clone()
    }
}

struct H264Source(Receiver<Vec<u8>>);
impl VideoSource for H264Source {
    fn frames(&self) -> Receiver<Vec<u8>> {
        self.0.clone()
    }
}

struct H264Sink(Sender<VideoFrame>);
impl VideoSink for H264Sink {
    fn playout(&self) -> Sender<VideoFrame> {
        self.0.clone()
    }
}

struct MediaQueues {
    mic_tx: Sender<Vec<i16>>,
    spk_rx: Receiver<Vec<i16>>,
    cam_tx: Sender<Vec<u8>>,
    peer_vid_rx: Receiver<VideoFrame>,
}

pub struct VoipBridge {
    incoming: StdMutex<Option<IncomingCall>>,
    active_handle: tokio::sync::Mutex<Option<CallHandle>>,
    queues: StdMutex<Option<MediaQueues>>,
    mic_accum: StdMutex<Vec<i16>>,
    phase: Arc<StdMutex<String>>,
    last_error: Arc<StdMutex<Option<String>>>,
    generation: Arc<AtomicU64>,
    has_had_video: AtomicBool,
}

impl VoipBridge {
    pub fn new() -> Self {
        Self {
            incoming: StdMutex::new(None),
            active_handle: tokio::sync::Mutex::new(None),
            queues: StdMutex::new(None),
            mic_accum: StdMutex::new(Vec::with_capacity(1920)),
            phase: Arc::new(StdMutex::new("idle".to_string())),
            last_error: Arc::new(StdMutex::new(None)),
            generation: Arc::new(AtomicU64::new(0)),
            has_had_video: AtomicBool::new(false),
        }
    }

    pub fn call_phase(&self) -> String {
        self.phase
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn call_last_error(&self) -> Option<String> {
        self.last_error
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn spawn_event_watcher(&self, handle: &CallHandle, my_gen: u64) {
        let phase = self.phase.clone();
        let last_error = self.last_error.clone();
        let generation = self.generation.clone();
        if let Some(mut events) = handle.take_events() {
            tokio::spawn(async move {
                while let Ok(ev) = events.recv().await {
                    if generation.load(Ordering::SeqCst) != my_gen {
                        return;
                    }
                    match ev {
                        CallEvent::MediaConnected => {
                            *phase.lock().unwrap_or_else(|p| p.into_inner()) =
                                "connected".to_string();
                        }
                        CallEvent::MediaSetupFailed(reason) => {
                            *last_error.lock().unwrap_or_else(|p| p.into_inner()) = Some(reason);
                            *phase.lock().unwrap_or_else(|p| p.into_inner()) = "ended".to_string();
                            break;
                        }
                        CallEvent::RelayAllocateFailed(code) => {
                            *last_error.lock().unwrap_or_else(|p| p.into_inner()) =
                                Some(format!("Relay menolak panggilan (kode {code})"));
                            *phase.lock().unwrap_or_else(|p| p.into_inner()) = "ended".to_string();
                            break;
                        }
                        CallEvent::RelayAllocateTimedOut => {
                            *last_error.lock().unwrap_or_else(|p| p.into_inner()) =
                                Some("Koneksi relay panggilan timeout.".to_string());
                            *phase.lock().unwrap_or_else(|p| p.into_inner()) = "ended".to_string();
                            break;
                        }
                        CallEvent::RelayReconnectTimedOut => {
                            *last_error.lock().unwrap_or_else(|p| p.into_inner()) =
                                Some("Sambungan ulang relay panggilan timeout.".to_string());
                            *phase.lock().unwrap_or_else(|p| p.into_inner()) = "ended".to_string();
                            break;
                        }
                        CallEvent::AudioFormatMismatch {
                            expected_rate,
                            received_rates,
                        } => {
                            *last_error.lock().unwrap_or_else(|p| p.into_inner()) = Some(format!(
                                "Format audio tidak cocok (butuh {expected_rate} Hz, diterima {received_rates:?})"
                            ));
                        }
                        _ => {}
                    }
                }
                // Channel closed = call ended/rejected/terminated cleanly on remote side.
                // Guarded by `my_gen` so a stale watcher can never kill a newer call!
                if generation.load(Ordering::SeqCst) == my_gen {
                    let mut ph = phase.lock().unwrap_or_else(|p| p.into_inner());
                    if *ph != "idle" {
                        *ph = "ended".to_string();
                    }
                }
            });
        }
    }

    pub fn set_incoming(&self, call: IncomingCall) {
        // Guard strictly: `whatsapp-rust` delivers Transport/RelayLatency/Terminate/etc.
        // via `Event::IncomingCall`. Only a live `CallAction::Offer` may be stored for `accept()`.
        if call.call_ended
            || !matches!(
                call.action,
                whatsapp_rust::wacore::types::call::CallAction::Offer { .. }
            )
        {
            return;
        }
        *self.incoming.lock().unwrap_or_else(|p| p.into_inner()) = Some(call);
    }

    pub fn clear_incoming(&self) {
        *self.incoming.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// Called on `MissedCall` / `CallEndedElsewhere` so active UI stops ringing immediately.
    pub fn mark_ended_remotely(&self) {
        *self.incoming.lock().unwrap_or_else(|p| p.into_inner()) = None;
        *self.queues.lock().unwrap_or_else(|p| p.into_inner()) = None;
        self.mic_accum.lock().unwrap_or_else(|p| p.into_inner()).clear();
        *self.phase.lock().unwrap_or_else(|p| p.into_inner()) = "ended".to_string();
    }

    pub fn push_mic_pcm(&self, samples: Vec<i16>) {
        if samples.is_empty() {
            return;
        }
        // `whatsapp-rust` expects exact 960-sample frames (60 ms @ 16 kHz mono).
        const FRAME_SAMPLES: usize = 960;
        let mut accum = self.mic_accum.lock().unwrap_or_else(|p| p.into_inner());
        accum.extend_from_slice(&samples);
        if accum.len() < FRAME_SAMPLES {
            return;
        }
        let q_guard = self.queues.lock().unwrap_or_else(|p| p.into_inner());
        let Some(q) = q_guard.as_ref() else {
            accum.clear();
            return;
        };
        while accum.len() >= FRAME_SAMPLES {
            let chunk: Vec<i16> = accum.drain(..FRAME_SAMPLES).collect();
            let _ = q.mic_tx.try_send(chunk);
        }
    }

    pub async fn pop_speaker_pcm(&self, timeout_ms: u64) -> Vec<i16> {
        let rx = self
            .queues
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|q| q.spk_rx.clone());
        let Some(rx) = rx else {
            return Vec::new();
        };
        match tokio::time::timeout(Duration::from_millis(timeout_ms.clamp(5, 250)), rx.recv()).await
        {
            Ok(Ok(pcm)) => pcm,
            _ => Vec::new(),
        }
    }

    pub fn push_camera_h264(&self, annex_b: Vec<u8>) {
        if annex_b.is_empty() {
            return;
        }
        if let Some(q) = self.queues.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            let _ = q.cam_tx.try_send(annex_b);
        }
    }

    pub async fn pop_peer_video_h264(&self, timeout_ms: u64) -> Vec<u8> {
        let rx = self
            .queues
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|q| q.peer_vid_rx.clone());
        let Some(rx) = rx else {
            return Vec::new();
        };
        match tokio::time::timeout(Duration::from_millis(timeout_ms.clamp(5, 250)), rx.recv()).await
        {
            Ok(Ok(frame)) => frame.data.to_vec(),
            _ => Vec::new(),
        }
    }

    fn allocate_queues(&self) -> (PcmSource, PcmSink, H264Source, H264Sink) {
        let (mic_tx, mic_rx) = async_channel::bounded::<Vec<i16>>(16);
        let (spk_tx, spk_rx) = async_channel::bounded::<Vec<i16>>(16);
        let (cam_tx, cam_rx) = async_channel::bounded::<Vec<u8>>(8);
        let (peer_vid_tx, peer_vid_rx) = async_channel::bounded::<VideoFrame>(8);
        *self.queues.lock().unwrap_or_else(|p| p.into_inner()) = Some(MediaQueues {
            mic_tx,
            spk_rx,
            cam_tx,
            peer_vid_rx,
        });
        (
            PcmSource(mic_rx),
            PcmSink(spk_tx),
            H264Source(cam_rx),
            H264Sink(peer_vid_tx),
        )
    }

    pub async fn start_outgoing(
        &self,
        client: &Arc<Client>,
        peer_jid: &Jid,
        is_video: bool,
    ) -> Result<String, KilatError> {
        let (asrc, asink, vsrc, vsink) = self.allocate_queues();
        let voip = client.voip();
        let mut builder = voip.call(peer_jid).audio(asrc, asink);
        if is_video {
            builder = builder.video(vsrc, vsink);
        }
        let handle = builder.start().await.map_err(|e| KilatError::NetworkError {
            detail: format!("Gagal memulai panggilan WhatsApp: {e}"),
        })?;
        let call_id = handle.call_id().to_string();
        let my_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.has_had_video.store(is_video, Ordering::SeqCst);
        *self.last_error.lock().unwrap_or_else(|p| p.into_inner()) = None;
        *self.phase.lock().unwrap_or_else(|p| p.into_inner()) = "ringing".to_string();
        self.spawn_event_watcher(&handle, my_gen);
        *self.active_handle.lock().await = Some(handle);
        Ok(call_id)
    }

    pub async fn accept_incoming(
        &self,
        client: &Arc<Client>,
        is_video: bool,
    ) -> Result<String, KilatError> {
        let incoming = self
            .incoming
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
            .ok_or_else(|| KilatError::ValidationError {
                detail: "Tidak ada panggilan masuk aktif.".into(),
            })?;
        let (asrc, asink, vsrc, vsink) = self.allocate_queues();
        let voip = client.voip();
        let mut builder = voip.accept(&incoming).audio(asrc, asink);
        if is_video {
            builder = builder.video(vsrc, vsink);
        }
        let handle = builder.start().await.map_err(|e| KilatError::NetworkError {
            detail: format!("Gagal menjawab panggilan WhatsApp: {e}"),
        })?;
        let call_id = handle.call_id().to_string();
        let my_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.has_had_video.store(is_video, Ordering::SeqCst);
        *self.last_error.lock().unwrap_or_else(|p| p.into_inner()) = None;
        *self.phase.lock().unwrap_or_else(|p| p.into_inner()) = "connecting".to_string();
        self.spawn_event_watcher(&handle, my_gen);
        *self.active_handle.lock().await = Some(handle);
        Ok(call_id)
    }

    pub async fn reject_incoming(&self, client: &Arc<Client>) -> Result<(), KilatError> {
        let incoming = self
            .incoming
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(call) = incoming {
            let _ = client.voip().reject(&call).await;
        }
        Ok(())
    }

    pub async fn set_muted(&self, muted: bool) -> Result<(), KilatError> {
        if let Some(h) = self.active_handle.lock().await.as_ref() {
            h.set_muted(muted).await.map_err(|e| KilatError::NetworkError {
                detail: format!("Gagal mengubah mute panggilan: {e}"),
            })?;
        }
        Ok(())
    }

    pub async fn set_video_enabled(&self, enabled: bool) -> Result<(), KilatError> {
        if let Some(h) = self.active_handle.lock().await.as_ref() {
            let res = if enabled {
                let make_video_channels = || {
                    let (cam_tx, cam_rx) = async_channel::bounded::<Vec<u8>>(8);
                    let (peer_vid_tx, peer_vid_rx) = async_channel::bounded::<VideoFrame>(8);
                    if let Some(q) = self.queues.lock().unwrap_or_else(|p| p.into_inner()).as_mut()
                    {
                        q.cam_tx = cam_tx;
                        q.peer_vid_rx = peer_vid_rx;
                    }
                    (H264Source(cam_rx), H264Sink(peer_vid_tx))
                };
                if self.has_had_video.load(Ordering::SeqCst) {
                    let (src, sink) = make_video_channels();
                    h.resume_video(src, sink).await
                } else {
                    let (src, sink) = make_video_channels();
                    match h.start_video(src, sink).await {
                        Ok(()) => {
                            self.has_had_video.store(true, Ordering::SeqCst);
                            Ok(())
                        }
                        Err(e) if e.to_string().contains("already has video") => {
                            self.has_had_video.store(true, Ordering::SeqCst);
                            let (src2, sink2) = make_video_channels();
                            h.resume_video(src2, sink2).await
                        }
                        Err(e) => Err(e),
                    }
                }
            } else {
                h.stop_video().await
            };
            res.map_err(|e| KilatError::NetworkError {
                detail: format!("Gagal mengubah kamera panggilan: {e}"),
            })?;
        }
        Ok(())
    }

    pub async fn hangup(&self) {
        self.has_had_video.store(false, Ordering::SeqCst);
        if let Some(h) = self.active_handle.lock().await.take() {
            let _ = h.terminate().await;
        }
        *self.queues.lock().unwrap_or_else(|p| p.into_inner()) = None;
        self.mic_accum.lock().unwrap_or_else(|p| p.into_inner()).clear();
        *self.phase.lock().unwrap_or_else(|p| p.into_inner()) = "ended".to_string();
        self.clear_incoming();
    }
}

impl Default for VoipBridge {
    fn default() -> Self {
        Self::new()
    }
}
