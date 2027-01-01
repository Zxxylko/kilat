//! Defensive Cyber Transparency Dossier & Safe Vault models + offline analyzers.
//!
//! 100% local, legal, and lightweight (reuses existing `sha2` and `ureq` crates):
//! - Offline URL X-Ray (punycode, homoglyphs, subdomain deception, shorteners, HTTP check)
//! - Opt-in 1-click redirect resolver (HEAD only, no JS, no cookies, never called automatically)
//! - Offline Attachment X-Ray (SHA-256 fingerprint, double-extension check, magic bytes mismatch)

use sha2::{Digest, Sha256};
use ureq::ResponseExt;

#[derive(Debug, Clone, uniffi::Record)]
pub struct NameHistoryEntry {
    pub name: String,
    pub source: String,
    pub recorded_at: i64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SenderDossier {
    pub chat_jid: String,
    pub country_hint: String,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub total_messages: i64,
    pub incoming_messages: i64,
    pub outgoing_messages: i64,
    pub deleted_count: i64,
    pub edited_count: i64,
    pub link_count: i64,
    pub mutual_group_names: Vec<String>,
    pub name_history: Vec<NameHistoryEntry>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MessageRevision {
    pub message_id: String,
    pub chat_jid: String,
    pub old_body: String,
    pub edited_at: i64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct VaultItem {
    /// `"deleted"` | `"edited"` | `"evidence"`
    pub kind: String,
    pub chat_jid: String,
    pub chat_title: String,
    pub sender_name: String,
    pub message_id: String,
    pub original_text: String,
    pub current_text: String,
    pub media_kind: Option<String>,
    pub media_file_name: Option<String>,
    pub tag: String,
    pub note: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LinkXRayReport {
    pub raw_url: String,
    pub scheme: String,
    pub host: String,
    pub is_https: bool,
    pub is_suspicious: bool,
    pub flags: Vec<String>,
    pub final_url: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AttachmentXRayReport {
    pub file_name: String,
    pub sha256_hex: String,
    pub detected_type: String,
    pub size_bytes: u64,
    pub is_risky: bool,
    pub warnings: Vec<String>,
}

const SHORTENERS: &[&str] = &[
    "bit.ly",
    "tinyurl.com",
    "s.id",
    "cutt.ly",
    "rb.gy",
    "is.gd",
    "t.co",
    "shorturl.at",
    "ow.ly",
];

const PHISHING_KEYWORDS: &[&str] = &[
    "verifikasi",
    "undian",
    "hadiah",
    "resi",
    "undangan",
    "blokir",
    "subsidi",
    "tilang",
    "login",
    "secure",
    "account-update",
    "promo",
];

const DANGEROUS_EXTS: &[&str] = &[
    "apk", "xapk", "exe", "msi", "dmg", "pkg", "bat", "cmd", "scr", "vbs", "sh", "ps1",
];

/// Best-effort country hint strictly from standard E.164 phone prefixes (100% offline).
pub fn phone_country_hint(jid: &str) -> String {
    let digits: String = jid
        .split('@')
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        return "Tidak diketahui".into();
    }
    if digits.starts_with("62") {
        "Indonesia (+62)".into()
    } else if digits.starts_with("60") {
        "Malaysia (+60)".into()
    } else if digits.starts_with("65") {
        "Singapura (+65)".into()
    } else if digits.starts_with("1") {
        "Amerika/Kanada (+1)".into()
    } else if digits.starts_with("44") {
        "Inggris (+44)".into()
    } else if digits.starts_with("91") {
        "India (+91)".into()
    } else if digits.starts_with("81") {
        "Jepang (+81)".into()
    } else if digits.starts_with("61") {
        "Australia (+61)".into()
    } else if digits.starts_with("49") {
        "Jerman (+49)".into()
    } else if digits.starts_with("63") {
        "Filipina (+63)".into()
    } else if digits.starts_with("66") {
        "Thailand (+66)".into()
    } else {
        format!("Kode internasional (+{})", &digits[..digits.len().min(3)])
    }
}

/// Extracts the first HTTP(S) URL found in a message body.
pub fn extract_first_url(text: &str) -> Option<String> {
    for token in text.split_whitespace() {
        let trimmed = token
            .trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '"' | '\''));
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("https://") || lower.starts_with("http://") {
            return Some(trimmed.trim_end_matches('.').to_string());
        }
    }
    None
}

/// Purely offline URL structural inspection (zero network calls).
pub fn inspect_url_offline(raw_url: &str) -> LinkXRayReport {
    let trimmed = raw_url.trim();
    let lower = trimmed.to_ascii_lowercase();
    let (scheme, rest) = if let Some(r) = lower.strip_prefix("https://") {
        ("https".to_string(), r)
    } else if let Some(r) = lower.strip_prefix("http://") {
        ("http".to_string(), r)
    } else {
        ("unknown".to_string(), lower.as_str())
    };
    let authority = rest.split('/').next().unwrap_or("").split('?').next().unwrap_or("");
    let host_only = authority.split(':').next().unwrap_or(authority);
    let is_https = scheme == "https";
    let mut flags: Vec<String> = Vec::new();

    if !is_https {
        flags.push("Tidak memakai HTTPS (rawan penyadapan)".into());
    }
    if host_only.contains("xn--") {
        flags.push("Domain punycode/IDN (rawan huruf palsu mirip)".into());
    }
    if trimmed.chars().any(|c| !c.is_ascii()) {
        flags.push("Mengandung karakter non-ASCII (potensi homoglyph)".into());
    }
    if SHORTENERS.iter().any(|s| host_only == *s || host_only.ends_with(&format!(".{s}"))) {
        flags.push("Shortlink menyembunyikan domain tujuan asli".into());
    }
    if host_only
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.')
        && host_only.contains('.')
    {
        flags.push("Tautan langsung ke alamat IP (tidak lazim)".into());
    }
    if host_only.matches('.').count() >= 3 {
        flags.push("Subdomain berlapis (waspada penyamaran merek)".into());
    }
    if authority.contains(':') {
        flags.push("Memakai port non-standar".into());
    }
    if PHISHING_KEYWORDS.iter().any(|kw| lower.contains(kw)) {
        flags.push("Mengandung kata kunci rawan phishing".into());
    }

    LinkXRayReport {
        raw_url: trimmed.to_string(),
        scheme,
        host: host_only.to_string(),
        is_https,
        is_suspicious: !flags.is_empty(),
        flags,
        final_url: None,
    }
}

/// Opt-in 1-click redirect resolver using `HEAD` only (no JavaScript, no cookies, no body download).
pub fn resolve_url_redirect_opt_in(raw_url: &str) -> LinkXRayReport {
    let mut report = inspect_url_offline(raw_url);
    if report.scheme != "http" && report.scheme != "https" {
        return report;
    }
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(5)))
        .max_redirects(5)
        .build()
        .new_agent();
    match agent
        .head(&report.raw_url)
        .header("User-Agent", "Kilat-LinkXRay/1.0")
        .call()
    {
        Ok(resp) => {
            let final_url = resp.get_uri().to_string();
            if final_url != report.raw_url {
                report
                    .flags
                    .push("Mengalihkan (redirect) ke URL berbeda".into());
                report.is_suspicious = true;
            }
            report.final_url = Some(final_url);
        }
        Err(_) => {
            report
                .flags
                .push("Gagal memeriksa redirect (server menolak HEAD atau timeout)".into());
        }
    }
    report
}

fn detect_magic_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"%PDF-") {
        "PDF"
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        "PNG"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "JPEG"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "WEBP"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "GIF"
    } else if bytes.starts_with(&[0x50, 0x4B, 0x03, 0x04]) {
        "ZIP/APK/DOCX"
    } else if bytes.starts_with(b"MZ") {
        "Windows EXE"
    } else if bytes.starts_with(&[0xCF, 0xFA, 0xED, 0xFE])
        || bytes.starts_with(&[0xCA, 0xFE, 0xBA, 0xBE])
    {
        "macOS Binary (Mach-O)"
    } else if bytes.starts_with(&[0x7F, b'E', b'L', b'F']) {
        "Linux ELF Binary"
    } else if bytes.starts_with(b"#!/") {
        "Shell Script"
    } else {
        "Umum / Tidak dikenal"
    }
}

/// Purely offline file inspection: SHA-256 hash, double-extension check, and magic bytes check.
pub fn inspect_attachment_offline(file_name: &str, bytes: &[u8]) -> AttachmentXRayReport {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let sha256_hex = hex::encode(hasher.finalize());

    let detected = detect_magic_type(bytes);
    let lower = file_name.trim().to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('.').collect();
    let ext = if parts.len() >= 2 {
        parts.last().copied().unwrap_or("")
    } else {
        ""
    };

    let mut warnings: Vec<String> = Vec::new();
    if DANGEROUS_EXTS.contains(&ext) {
        warnings.push(format!("Ekstensi berisiko tinggi (.{ext})"));
    }
    if parts.len() >= 3 {
        let prev = parts[parts.len() - 2];
        if matches!(prev, "pdf" | "jpg" | "jpeg" | "png" | "doc" | "docx" | "xls" | "xlsx") {
            warnings.push(format!("Terindikasi ekstensi ganda menyamar (.{prev}.{ext})"));
        }
    }

    let is_exec_magic = matches!(
        detected,
        "Windows EXE" | "macOS Binary (Mach-O)" | "Linux ELF Binary" | "Shell Script"
    );
    if is_exec_magic {
        warnings.push(format!("Header file asli adalah program/script ({detected})"));
    }

    let claims_image = matches!(ext, "jpg" | "jpeg" | "png" | "webp" | "gif");
    if claims_image && !matches!(detected, "PNG" | "JPEG" | "WEBP" | "GIF" | "Umum / Tidak dikenal") {
        warnings.push(format!(
            "Ekstensi gambar (.{ext}) tidak cocok dengan isi asli ({detected})"
        ));
    }
    if ext == "pdf" && detected != "PDF" && !bytes.is_empty() {
        warnings.push(format!(
            "Ekstensi .pdf tidak cocok dengan isi asli ({detected})"
        ));
    }

    AttachmentXRayReport {
        file_name: file_name.to_string(),
        sha256_hex,
        detected_type: detected.to_string(),
        size_bytes: bytes.len() as u64,
        is_risky: !warnings.is_empty(),
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_xray_flags_http_shortener_and_phishing() {
        let r = inspect_url_offline("http://bit.ly/verifikasi-rekening");
        assert!(r.is_suspicious);
        assert!(!r.is_https);
        assert!(r.flags.iter().any(|f| f.contains("Shortlink")));
        assert!(r.flags.iter().any(|f| f.contains("phishing")));
    }

    #[test]
    fn attachment_xray_detects_disguised_executable() {
        let fake_pdf = b"MZ\x90\x00\x03\x00\x00\x00fake";
        let r = inspect_attachment_offline("Resi_JNE.pdf.exe", fake_pdf);
        assert!(r.is_risky);
        assert_eq!(r.detected_type, "Windows EXE");
        assert!(r.warnings.iter().any(|w| w.contains("ganda")));
        assert_eq!(r.sha256_hex.len(), 64);
    }

    #[test]
    fn attachment_xray_accepts_valid_pdf() {
        let pdf = b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n";
        let r = inspect_attachment_offline("kontrak.pdf", pdf);
        assert!(!r.is_risky);
        assert_eq!(r.detected_type, "PDF");
    }

    #[test]
    fn country_hint_parses_common_codes() {
        assert_eq!(phone_country_hint("628123456789@s.whatsapp.net"), "Indonesia (+62)");
        assert_eq!(phone_country_hint("6591234567@s.whatsapp.net"), "Singapura (+65)");
    }
}
