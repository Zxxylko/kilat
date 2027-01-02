//! Local Encrypted Media Cache (AES-256-GCM) + Google Drive OAuth2 PKCE E2EE Backup (`drive.appdata`).
//!
//! Security properties:
//! - Cached media in `<data_dir>/media_cache/*.enc` is encrypted with AES-256-GCM using a key
//!   derived from the SQLCipher master key (`HMAC-SHA256`), never stored in plaintext.
//! - Google Drive backups are encrypted client-side with PBKDF2-HMAC-SHA256 (120,000 rounds) +
//!   AES-256-GCM using the user's backup password before upload; Google never sees plaintext data.
//! - OAuth2 uses Installed App Loopback PKCE (S256) + constant-time `state` verification +
//!   least-privilege `drive.appdata` scope (cannot access the user's personal Drive files).

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use hmac::{Hmac, Mac};
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::error::KilatError;

type HmacSha256 = Hmac<Sha256>;

const DEFAULT_MEDIA_CACHE_MAX_BYTES: u64 = 1024 * 1024 * 1024; // 1 GiB
const BACKUP_MAGIC: &[u8; 8] = b"KLTBKP2\0";
const PBKDF2_ROUNDS: u32 = 120_000;
const DRIVE_BACKUP_NAME: &str = "kilat-backup.kilatbackup";

#[derive(Debug, Clone, uniffi::Record)]
pub struct MediaCacheStats {
    pub file_count: u64,
    pub total_bytes: u64,
    pub max_bytes: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct GDriveBackupStatus {
    pub configured: bool,
    pub connected: bool,
    pub client_id: String,
    pub account_email: String,
    pub last_backup_at_ms: i64,
    pub last_backup_size: u64,
}

// ============================================================================
// 1. Local Encrypted Media Cache (AES-256-GCM)
// ============================================================================

fn derive_media_cache_key(master_key: &[u8; 32]) -> Zeroizing<[u8; 32]> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(master_key).expect("hmac key");
    mac.update(b"kilat-media-cache-v1");
    let tag = mac.finalize().into_bytes();
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&tag[..32]);
    out
}

fn media_cache_file(data_dir: &Path, chat_jid: &str, message_id: &str) -> PathBuf {
    let mut h = Sha256::new();
    h.update(chat_jid.as_bytes());
    h.update(b"|");
    h.update(message_id.as_bytes());
    let name = hex::encode(h.finalize());
    data_dir.join("media_cache").join(format!("{name}.enc"))
}

pub fn load_cached_media(
    data_dir: &Path,
    master_key: &[u8; 32],
    chat_jid: &str,
    message_id: &str,
) -> Option<Vec<u8>> {
    let path = media_cache_file(data_dir, chat_jid, message_id);
    let raw = std::fs::read(&path).ok()?;
    if raw.len() <= 12 + 16 {
        return None;
    }
    let key = derive_media_cache_key(master_key);
    let cipher = Aes256Gcm::new_from_slice(&*key).ok()?;
    let nonce = Nonce::from_slice(&raw[..12]);
    cipher.decrypt(nonce, &raw[12..]).ok()
}

pub fn save_cached_media(
    data_dir: &Path,
    master_key: &[u8; 32],
    chat_jid: &str,
    message_id: &str,
    plaintext: &[u8],
) {
    if plaintext.is_empty() || plaintext.len() > 64 * 1024 * 1024 {
        return;
    }
    let dir = data_dir.join("media_cache");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let key = derive_media_cache_key(master_key);
    let Ok(cipher) = Aes256Gcm::new_from_slice(&*key) else {
        return;
    };
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let Ok(ct) = cipher.encrypt(Nonce::from_slice(&nonce_bytes), plaintext) else {
        return;
    };
    let mut blob = Vec::with_capacity(12 + ct.len());
    blob.extend_from_slice(&nonce_bytes);
    blob.extend_from_slice(&ct);

    let dest = media_cache_file(data_dir, chat_jid, message_id);
    let tmp = dest.with_extension("enc.tmp");
    if std::fs::write(&tmp, &blob).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        let _ = std::fs::rename(&tmp, &dest);
    }
    prune_media_cache_if_needed(&dir, DEFAULT_MEDIA_CACHE_MAX_BYTES);
}

fn prune_media_cache_if_needed(dir: &Path, max_bytes: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("enc") {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            let len = meta.len();
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            total = total.saturating_add(len);
            files.push((path, len, modified));
        }
    }
    if total <= max_bytes {
        return;
    }
    files.sort_by_key(|(_, _, m)| *m);
    for (path, len, _) in files {
        if total <= max_bytes {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

pub fn media_cache_stats(data_dir: &Path) -> MediaCacheStats {
    let dir = data_dir.join("media_cache");
    let mut file_count = 0u64;
    let mut total_bytes = 0u64;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("enc") {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                file_count += 1;
                total_bytes = total_bytes.saturating_add(meta.len());
            }
        }
    }
    MediaCacheStats {
        file_count,
        total_bytes,
        max_bytes: DEFAULT_MEDIA_CACHE_MAX_BYTES,
    }
}

pub fn clear_media_cache(data_dir: &Path) -> Result<(), KilatError> {
    let dir = data_dir.join("media_cache");
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| KilatError::StorageError {
            detail: format!("gagal membersihkan media cache: {e}"),
        })?;
    }
    Ok(())
}

// ============================================================================
// 2. Portable Password-Encrypted Backup Archive (PBKDF2-HMAC-SHA256 + AES-256-GCM)
// ============================================================================

fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], rounds: u32) -> Zeroizing<[u8; 32]> {
    let mut u = {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(password).expect("hmac");
        mac.update(salt);
        mac.update(&1u32.to_be_bytes());
        let res = mac.finalize().into_bytes();
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&res);
        arr
    };
    let mut out = Zeroizing::new(u);
    for _ in 1..rounds {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(password).expect("hmac");
        mac.update(&u);
        let res = mac.finalize().into_bytes();
        u.copy_from_slice(&res);
        for (o, b) in out.iter_mut().zip(u.iter()) {
            *o ^= *b;
        }
    }
    out
}

pub fn pack_and_encrypt_backup(
    files: &BTreeMap<String, Vec<u8>>,
    password: &str,
) -> Result<Vec<u8>, KilatError> {
    if password.len() < 6 {
        return Err(KilatError::ValidationError {
            detail: "Password backup minimal 6 karakter.".into(),
        });
    }
    let mut plain = Vec::new();
    plain.extend_from_slice(&(files.len() as u32).to_be_bytes());
    for (name, data) in files {
        let nb = name.as_bytes();
        plain.extend_from_slice(&(nb.len() as u32).to_be_bytes());
        plain.extend_from_slice(nb);
        plain.extend_from_slice(&(data.len() as u64).to_be_bytes());
        plain.extend_from_slice(data);
    }

    let mut salt = [0u8; 16];
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce_bytes);

    let key = pbkdf2_hmac_sha256(password.as_bytes(), &salt, PBKDF2_ROUNDS);
    let cipher = Aes256Gcm::new_from_slice(&*key).map_err(|_| KilatError::CryptoError {
        detail: "gagal inisialisasi AES-256-GCM".into(),
    })?;
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plain.as_slice())
        .map_err(|_| KilatError::CryptoError {
            detail: "enkripsi backup gagal".into(),
        })?;

    let mut out = Vec::with_capacity(8 + 16 + 12 + ct.len());
    out.extend_from_slice(BACKUP_MAGIC);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);
    Ok(out)
}

pub fn decrypt_and_unpack_backup(
    archive: &[u8],
    password: &str,
) -> Result<BTreeMap<String, Vec<u8>>, KilatError> {
    if archive.len() < 8 + 16 + 12 + 16 || &archive[..8] != BACKUP_MAGIC {
        return Err(KilatError::ValidationError {
            detail: "Format file backup tidak valid atau rusak.".into(),
        });
    }
    let salt = &archive[8..24];
    let nonce_bytes = &archive[24..36];
    let ct = &archive[36..];
    let key = pbkdf2_hmac_sha256(password.as_bytes(), salt, PBKDF2_ROUNDS);
    let cipher = Aes256Gcm::new_from_slice(&*key).map_err(|_| KilatError::CryptoError {
        detail: "gagal inisialisasi AES-256-GCM".into(),
    })?;
    let plain = cipher
        .decrypt(Nonce::from_slice(nonce_bytes), ct)
        .map_err(|_| KilatError::CryptoError {
            detail: "Password backup salah atau file telah dimodifikasi.".into(),
        })?;

    let mut cur = 0usize;
    let read_u32 = |buf: &[u8], c: &mut usize| -> Result<u32, KilatError> {
        if *c + 4 > buf.len() {
            return Err(KilatError::ValidationError {
                detail: "archive truncated".into(),
            });
        }
        let v = u32::from_be_bytes([buf[*c], buf[*c + 1], buf[*c + 2], buf[*c + 3]]);
        *c += 4;
        Ok(v)
    };
    let read_u64 = |buf: &[u8], c: &mut usize| -> Result<u64, KilatError> {
        if *c + 8 > buf.len() {
            return Err(KilatError::ValidationError {
                detail: "archive truncated".into(),
            });
        }
        let v = u64::from_be_bytes([
            buf[*c],
            buf[*c + 1],
            buf[*c + 2],
            buf[*c + 3],
            buf[*c + 4],
            buf[*c + 5],
            buf[*c + 6],
            buf[*c + 7],
        ]);
        *c += 8;
        Ok(v)
    };

    let count = read_u32(&plain, &mut cur)?;
    if count > 10_000 {
        return Err(KilatError::ValidationError {
            detail: "jumlah file backup tidak wajar".into(),
        });
    }
    let mut out = BTreeMap::new();
    for _ in 0..count {
        let nlen = read_u32(&plain, &mut cur)? as usize;
        if cur + nlen > plain.len() {
            return Err(KilatError::ValidationError {
                detail: "nama file backup korup".into(),
            });
        }
        let name = String::from_utf8(plain[cur..cur + nlen].to_vec()).map_err(|_| {
            KilatError::ValidationError {
                detail: "nama file bukan UTF-8".into(),
            }
        })?;
        cur += nlen;
        let dlen = read_u64(&plain, &mut cur)? as usize;
        if cur + dlen > plain.len() {
            return Err(KilatError::ValidationError {
                detail: "isi file backup korup".into(),
            });
        }
        let data = plain[cur..cur + dlen].to_vec();
        cur += dlen;
        out.insert(name, data);
    }
    Ok(out)
}

// ============================================================================
// 3. Google Drive OAuth2 Loopback PKCE + `drive.appdata` Upload / Download
// ============================================================================

fn b64url_nopad(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((input.len() * 4).div_ceil(3));
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        }
    }
    out
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn pct_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex_str, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn open_system_browser(url: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

pub struct OAuthTokenResult {
    pub refresh_token: String,
    pub account_email: String,
}

pub fn run_gdrive_oauth_loopback(
    client_id: &str,
    client_secret: &str,
) -> Result<OAuthTokenResult, KilatError> {
    let cid = client_id.trim();
    if cid.is_empty() {
        return Err(KilatError::ValidationError {
            detail: "Masukkan Google OAuth Client ID terlebih dahulu.".into(),
        });
    }

    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| KilatError::NetworkError {
        detail: format!("gagal membuka loopback OAuth: {e}"),
    })?;
    let port = listener
        .local_addr()
        .map_err(|e| KilatError::NetworkError {
            detail: e.to_string(),
        })?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/oauth2callback");

    let mut verifier_raw = [0u8; 32];
    let mut state_raw = [0u8; 16];
    OsRng.fill_bytes(&mut verifier_raw);
    OsRng.fill_bytes(&mut state_raw);
    let code_verifier = b64url_nopad(&verifier_raw);
    let code_challenge = b64url_nopad(&Sha256::digest(code_verifier.as_bytes()));
    let state = b64url_nopad(&state_raw);

    let auth_url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=consent&code_challenge={}&code_challenge_method=S256&state={}",
        pct_encode(cid),
        pct_encode(&redirect_uri),
        pct_encode("https://www.googleapis.com/auth/drive.appdata email"),
        pct_encode(&code_challenge),
        pct_encode(&state),
    );
    open_system_browser(&auth_url);

    listener
        .set_nonblocking(true)
        .map_err(|e| KilatError::NetworkError {
            detail: e.to_string(),
        })?;
    let deadline = std::time::Instant::now() + Duration::from_secs(180);
    let mut stream = loop {
        match listener.accept() {
            Ok((s, _)) => break s,
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if std::time::Instant::now() >= deadline {
                    return Err(KilatError::NetworkError {
                        detail: "Waktu login Google habis (180 detik). Silakan coba lagi.".into(),
                    });
                }
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(e) => {
                return Err(KilatError::NetworkError {
                    detail: format!("OAuth callback gagal: {e}"),
                });
            }
        }
    };

    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut req_buf = [0u8; 4096];
    let n = stream.read(&mut req_buf).unwrap_or(0);
    let req_str = String::from_utf8_lossy(&req_buf[..n]);
    let first_line = req_str.lines().next().unwrap_or("");
    let path_q = first_line.split_whitespace().nth(1).unwrap_or("");
    let query = path_q.split_once('?').map(|(_, q)| q).unwrap_or("");

    let mut code = String::new();
    let mut got_state = String::new();
    let mut got_err = String::new();
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "code" => code = pct_decode(v),
                "state" => got_state = pct_decode(v),
                "error" => got_err = pct_decode(v),
                _ => {}
            }
        }
    }

    let ok_html = "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<!doctype html><html><body style='font-family:-apple-system,Segoe UI,sans-serif;background:#1e1e1e;color:#f1f2f5;display:flex;align-items:center;justify-content:center;height:100vh;margin:0'><div style='text-align:center'><h2>Google Drive Terhubung ke Kilat</h2><p style='color:#989ca6'>Anda dapat menutup tab ini dan kembali ke aplikasi Kilat.</p></div></body></html>";
    let _ = stream.write_all(ok_html.as_bytes());
    let _ = stream.flush();

    if !got_err.is_empty() {
        return Err(KilatError::NetworkError {
            detail: format!("Login Google dibatalkan: {got_err}"),
        });
    }
    if code.is_empty()
        || got_state.len() != state.len()
        || !bool::from(got_state.as_bytes().ct_eq(state.as_bytes()))
    {
        return Err(KilatError::CryptoError {
            detail: "Verifikasi state OAuth tidak cocok.".into(),
        });
    }

    let mut form = format!(
        "client_id={}&code={}&code_verifier={}&grant_type=authorization_code&redirect_uri={}",
        pct_encode(cid),
        pct_encode(&code),
        pct_encode(&code_verifier),
        pct_encode(&redirect_uri),
    );
    let csec = client_secret.trim();
    if !csec.is_empty() {
        form.push_str("&client_secret=");
        form.push_str(&pct_encode(csec));
    }

    let mut resp = ureq::post("https://oauth2.googleapis.com/token")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(form.as_bytes())
        .map_err(|e| KilatError::NetworkError {
            detail: format!("Penukaran token Google gagal: {e}"),
        })?;
    let body_str = resp.body_mut().read_to_string().map_err(|e| {
        KilatError::NetworkError {
            detail: format!("Gagal membaca respons token Google: {e}"),
        }
    })?;
    let json: serde_json::Value = serde_json::from_str(&body_str).map_err(|e| {
        KilatError::NetworkError {
            detail: format!("Respons token Google tidak valid: {e}"),
        }
    })?;

    let refresh_token = json["refresh_token"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let access_token = json["access_token"].as_str().unwrap_or("").to_string();
    if refresh_token.is_empty() {
        return Err(KilatError::NetworkError {
            detail: "Google tidak mengembalikan refresh_token. Coba cabut akses Kilat di myaccount.google.com/permissions lalu hubungkan ulang.".into(),
        });
    }

    let mut account_email = String::new();
    if !access_token.is_empty() {
        if let Ok(mut uresp) = ureq::get("https://www.googleapis.com/oauth2/v2/userinfo")
            .header("Authorization", &format!("Bearer {access_token}"))
            .call()
        {
            if let Ok(ustr) = uresp.body_mut().read_to_string() {
                if let Ok(uj) = serde_json::from_str::<serde_json::Value>(&ustr) {
                    account_email = uj["email"].as_str().unwrap_or("").to_string();
                }
            }
        }
    }

    Ok(OAuthTokenResult {
        refresh_token,
        account_email,
    })
}

fn refresh_access_token(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
) -> Result<String, KilatError> {
    if client_id.trim().is_empty() || refresh_token.trim().is_empty() {
        return Err(KilatError::ValidationError {
            detail: "Google Drive belum terhubung.".into(),
        });
    }
    let mut form = format!(
        "client_id={}&refresh_token={}&grant_type=refresh_token",
        pct_encode(client_id.trim()),
        pct_encode(refresh_token.trim()),
    );
    if !client_secret.trim().is_empty() {
        form.push_str("&client_secret=");
        form.push_str(&pct_encode(client_secret.trim()));
    }
    let mut resp = ureq::post("https://oauth2.googleapis.com/token")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(form.as_bytes())
        .map_err(|e| KilatError::NetworkError {
            detail: format!("Gagal memperbarui token Google Drive: {e}"),
        })?;
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| KilatError::NetworkError {
            detail: e.to_string(),
        })?;
    let json: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| KilatError::NetworkError {
            detail: e.to_string(),
        })?;
    json["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from)
        .ok_or_else(|| KilatError::NetworkError {
            detail: "Sesi Google Drive kedaluwarsa, silakan hubungkan ulang.".into(),
        })
}

fn find_remote_backup_id(access_token: &str) -> Result<Option<String>, KilatError> {
    let url = format!(
        "https://www.googleapis.com/drive/v3/files?spaces=appDataFolder&q={}&fields=files(id,name,size,modifiedTime)",
        pct_encode(&format!("name='{DRIVE_BACKUP_NAME}' and trashed=false"))
    );
    let mut resp = ureq::get(&url)
        .header("Authorization", &format!("Bearer {access_token}"))
        .call()
        .map_err(|e| KilatError::NetworkError {
            detail: format!("Gagal memeriksa Google Drive: {e}"),
        })?;
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| KilatError::NetworkError {
            detail: e.to_string(),
        })?;
    let json: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| KilatError::NetworkError {
            detail: e.to_string(),
        })?;
    Ok(json["files"]
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|f| f["id"].as_str())
        .map(String::from))
}

pub fn upload_backup_to_gdrive(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
    archive_bytes: &[u8],
) -> Result<(), KilatError> {
    let access_token = refresh_access_token(client_id, client_secret, refresh_token)?;
    if let Some(existing_id) = find_remote_backup_id(&access_token)? {
        let url = format!(
            "https://www.googleapis.com/upload/drive/v3/files/{}?uploadType=media",
            pct_encode(&existing_id)
        );
        ureq::patch(&url)
            .header("Authorization", &format!("Bearer {access_token}"))
            .header("Content-Type", "application/octet-stream")
            .send(archive_bytes)
            .map_err(|e| KilatError::NetworkError {
                detail: format!("Gagal mengunggah pembaruan backup ke Google Drive: {e}"),
            })?;
    } else {
        let boundary = "kilat_backup_boundary_7f3a9c";
        let meta = serde_json::json!({
            "name": DRIVE_BACKUP_NAME,
            "parents": ["appDataFolder"]
        })
        .to_string();
        let mut body = Vec::with_capacity(meta.len() + archive_bytes.len() + 256);
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(archive_bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        ureq::post("https://www.googleapis.com/upload/drive/v3/files?uploadType=multipart")
            .header("Authorization", &format!("Bearer {access_token}"))
            .header(
                "Content-Type",
                &format!("multipart/related; boundary={boundary}"),
            )
            .send(body.as_slice())
            .map_err(|e| KilatError::NetworkError {
                detail: format!("Gagal membuat backup baru di Google Drive: {e}"),
            })?;
    }
    Ok(())
}

pub fn download_backup_from_gdrive(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
) -> Result<Vec<u8>, KilatError> {
    let access_token = refresh_access_token(client_id, client_secret, refresh_token)?;
    let file_id = find_remote_backup_id(&access_token)?.ok_or_else(|| {
        KilatError::ValidationError {
            detail: "Belum ada file backup Kilat di Google Drive akun ini.".into(),
        }
    })?;
    let url = format!(
        "https://www.googleapis.com/drive/v3/files/{}?alt=media",
        pct_encode(&file_id)
    );
    let mut resp = ureq::get(&url)
        .header("Authorization", &format!("Bearer {access_token}"))
        .call()
        .map_err(|e| KilatError::NetworkError {
            detail: format!("Gagal mengunduh backup dari Google Drive: {e}"),
        })?;
    resp.body_mut()
        .with_config()
        .limit(200 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| KilatError::NetworkError {
            detail: format!("Gagal membaca data backup Google Drive: {e}"),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_media_cache_roundtrip_and_no_plaintext() {
        let dir = std::env::temp_dir().join(format!("kilat-mc-test-{}", uuid::Uuid::new_v4()));
        let key = [0x42u8; 32];
        let payload = b"super-secret-photo-bytes-1234567890";
        save_cached_media(&dir, &key, "62812@s.whatsapp.net", "MSG1", payload);
        let raw = std::fs::read(media_cache_file(&dir, "62812@s.whatsapp.net", "MSG1")).unwrap();
        assert!(!raw.windows(payload.len()).any(|w| w == payload));
        let dec = load_cached_media(&dir, &key, "62812@s.whatsapp.net", "MSG1").unwrap();
        assert_eq!(dec, payload);
        let stats = media_cache_stats(&dir);
        assert_eq!(stats.file_count, 1);
        clear_media_cache(&dir).unwrap();
        assert_eq!(media_cache_stats(&dir).file_count, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_archive_encrypt_decrypt_and_wrong_password_rejected() {
        let mut files = BTreeMap::new();
        files.insert("wa_messages.db".into(), b"encrypted-db-bytes".to_vec());
        files.insert("wa_signal.db".into(), b"signal-bytes".to_vec());
        let arc = pack_and_encrypt_backup(&files, "rahasia123").unwrap();
        assert!(decrypt_and_unpack_backup(&arc, "salah999").is_err());
        let out = decrypt_and_unpack_backup(&arc, "rahasia123").unwrap();
        assert_eq!(out, files);
    }
}
