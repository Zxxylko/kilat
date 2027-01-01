//! Offline Cyber Shield: Caller Trust Scoring & Social-Engineering / Urgent-Call Radar.
//!
//! Runs 100% locally in Rust with zero external network calls, zero extra crates,
//! and zero background polling. Separates likely **genuine emergencies**
//! (requiring calm verification) from **high-risk scams** (urgency + money/OTP/APK/phishing).

/// Result of evaluating a caller or sender against the local encrypted SQLCipher mirror.
#[derive(Debug, Clone, uniffi::Record)]
pub struct CallerTrustReport {
    pub chat_jid: String,
    /// Trust score `0..=100`.
    pub score: u32,
    /// `"trusted"` | `"caution"` | `"danger"`
    pub level: String,
    pub is_inner_circle: bool,
    pub is_watchlisted: bool,
    pub has_safe_word: bool,
    pub safe_word_hint: String,
    pub backup_jid: String,
    pub watchlist_note: String,
    pub mutual_group_names: Vec<String>,
    pub reasons: Vec<String>,
    pub verification_prompt: String,
}

/// Result of analyzing a message body / attachment filename for scam vs genuine urgent signals.
#[derive(Debug, Clone, uniffi::Record)]
pub struct MessageRiskReport {
    /// `"none"` | `"urgent_verify"` | `"scam_high"`
    pub level: String,
    /// Risk score `0..=100`.
    pub score: u32,
    pub label: String,
    pub triggers: Vec<String>,
}

/// Trusted inner-circle contact configuration stored in SQLCipher.
#[derive(Debug, Clone, uniffi::Record)]
pub struct InnerCircleEntry {
    pub chat_jid: String,
    pub safe_word_hint: String,
    pub backup_jid: String,
    pub added_at: i64,
}

/// Locally flagged suspicious/watchlist number stored in SQLCipher.
#[derive(Debug, Clone, uniffi::Record)]
pub struct WatchlistEntry {
    pub chat_jid: String,
    pub note: String,
    pub flagged_at: i64,
}

/// Inputs gathered from SQLCipher for a single caller trust evaluation.
#[derive(Debug, Clone, Default)]
pub struct CallerSignals {
    pub chat_jid: String,
    pub has_saved_name: bool,
    pub message_count: i64,
    pub oldest_message_age_days: i64,
    pub mutual_group_names: Vec<String>,
    pub inner_circle: Option<InnerCircleEntry>,
    pub watchlist: Option<WatchlistEntry>,
}

const URGENCY_TERMS: &[&str] = &[
    "kecelakaan",
    "tabrakan",
    "rumah sakit",
    "igd",
    "ugd",
    "opname",
    "darurat",
    "urgent",
    "emergency",
    "tolong segera",
    "kritis",
    "pingsan",
    "ditangkap",
    "kantor polisi",
    "hilang kontak",
    "musibah",
];

const FINANCIAL_TERMS: &[&str] = &[
    "transfer",
    "tf dulu",
    "pinjam uang",
    "pinjam dulu",
    "talangin",
    "qris",
    "no rek",
    "nomor rekening",
    "rekening",
    "e-wallet",
    "m-banking",
    "mbanking",
    "kirim uang",
    "biaya admin",
    "tebusan",
    "jaminan",
];

const OTP_TERMS: &[&str] = &[
    "kode otp",
    "otp",
    "kode verifikasi",
    "kode 6 digit",
    "6 digit",
    "jangan kasih siapa",
    "pin atm",
    "cvv",
    "password",
    "kata sandi",
    "login link",
];

const DANGEROUS_EXTENSIONS: &[&str] = &[
    ".apk", ".xapk", ".apks", ".dmg", ".pkg", ".exe", ".msi", ".bat", ".cmd", ".scr", ".vbs",
];

const SHORTENER_HOSTS: &[&str] = &[
    "bit.ly/",
    "tinyurl.com/",
    "s.id/",
    "cutt.ly/",
    "rb.gy/",
    "is.gd/",
    "t.co/",
    "shorturl.at/",
];

const PHISHING_URL_KEYWORDS: &[&str] = &[
    "verifikasi",
    "undian",
    "hadiah",
    "resi",
    "undangan",
    "blokir",
    "rekening",
    "bantuan",
    "subsidi",
    "tilang",
    "surat-panggilan",
    "cek-paket",
];

fn contains_any(haystack_lower: &str, terms: &[&str]) -> bool {
    terms.iter().any(|t| haystack_lower.contains(t))
}

fn has_suspicious_url(lower: &str) -> (bool, Option<&'static str>) {
    if lower.contains("xn--") {
        return (true, Some("Tautan memakai karakter punycode/IDN mirip"));
    }
    if lower.contains("http://") {
        return (true, Some("Tautan tidak terenkripsi (HTTP)"));
    }
    let has_https = lower.contains("https://");
    if has_https || lower.contains("www.") {
        if contains_any(lower, SHORTENER_HOSTS) {
            return (true, Some("Tautan dipendekkan (shortlink)"));
        }
        if contains_any(lower, PHISHING_URL_KEYWORDS) {
            return (true, Some("Tautan mengandung kata rawan phishing"));
        }
    }
    (false, None)
}

fn has_dangerous_filename(lower_name: &str) -> bool {
    let trimmed = lower_name.trim();
    DANGEROUS_EXTENSIONS.iter().any(|ext| trimmed.ends_with(ext))
}

/// Fast single-pass offline check that distinguishes genuine emergencies from scams.
pub fn analyze_message_risk(body: &str, file_name: Option<&str>) -> MessageRiskReport {
    let lower = body.to_ascii_lowercase();
    let has_urgency = contains_any(&lower, URGENCY_TERMS);
    let has_financial = contains_any(&lower, FINANCIAL_TERMS);
    let has_otp = contains_any(&lower, OTP_TERMS);
    let (has_bad_url, url_reason) = has_suspicious_url(&lower);
    let has_bad_file = file_name
        .map(|f| has_dangerous_filename(&f.to_ascii_lowercase()))
        .unwrap_or(false)
        || has_dangerous_filename(&lower)
        || lower.contains(".apk ");

    let mut triggers: Vec<String> = Vec::new();
    let mut score: u32 = 0;

    if has_bad_file {
        score = score.saturating_add(75);
        triggers.push("File berisiko (.apk/eksekutabel)".to_string());
    }
    if has_otp {
        score = score.saturating_add(70);
        triggers.push("Permintaan OTP / kredensial sensitif".to_string());
    }
    if has_bad_url {
        score = score.saturating_add(45);
        if let Some(reason) = url_reason {
            triggers.push(reason.to_string());
        }
    }
    if has_financial {
        score = score.saturating_add(30);
        triggers.push("Permintaan transfer / uang".to_string());
    }
    if has_urgency {
        score = score.saturating_add(25);
        triggers.push("Nada darurat / mendesak".to_string());
    }

    // High-confidence scam combinations:
    // - Dangerous file or OTP theft attempt
    // - Urgency + Financial manipulation
    // - Financial + Suspicious link
    // - Suspicious link + Urgency
    let is_scam_high = has_bad_file
        || has_otp
        || (has_urgency && has_financial)
        || (has_financial && has_bad_url)
        || (has_urgency && has_bad_url);

    if is_scam_high {
        let clamped = score.clamp(75, 98);
        return MessageRiskReport {
            level: "scam_high".to_string(),
            score: clamped,
            label: "Indikasi Penipuan Tinggi".to_string(),
            triggers,
        };
    }

    // Pure emergency signal WITHOUT money/OTP/APK/phishing:
    // Do NOT flag as scam — guide the user to verify calmly!
    if has_urgency {
        return MessageRiskReport {
            level: "urgent_verify".to_string(),
            score: 45,
            label: "Perlu Verifikasi (Mungkin Urgent Asli)".to_string(),
            triggers,
        };
    }

    MessageRiskReport {
        level: "none".to_string(),
        score: 0,
        label: String::new(),
        triggers: Vec::new(),
    }
}

/// Computes an explainable caller trust score (`0..=100`) from local SQLCipher signals.
pub fn compute_caller_trust(signals: CallerSignals) -> CallerTrustReport {
    let mut score: i32 = 30; // neutral baseline for any unknown contact
    let mut reasons: Vec<String> = Vec::new();

    let is_watchlisted = signals.watchlist.is_some();
    let watchlist_note = signals
        .watchlist
        .as_ref()
        .map(|w| w.note.clone())
        .unwrap_or_default();

    let is_inner_circle = signals.inner_circle.is_some();
    let safe_word_hint = signals
        .inner_circle
        .as_ref()
        .map(|c| c.safe_word_hint.clone())
        .unwrap_or_default();
    let backup_jid = signals
        .inner_circle
        .as_ref()
        .map(|c| c.backup_jid.clone())
        .unwrap_or_default();
    let has_safe_word = !safe_word_hint.trim().is_empty();

    if is_watchlisted {
        reasons.push("Nomor ini ditandai di daftar Waspada lokal".to_string());
        if !watchlist_note.trim().is_empty() {
            reasons.push(format!("Catatan: {}", watchlist_note.trim()));
        }
    }

    if is_inner_circle {
        score += 55;
        reasons.push("Termasuk Lingkaran Dalam".to_string());
    }

    if signals.has_saved_name {
        score += 20;
        reasons.push("Tersimpan di kontak lokal".to_string());
    } else {
        reasons.push("Belum tersimpan di kontak lokal".to_string());
    }

    if signals.message_count >= 10 {
        score += 20;
        reasons.push(format!("Riwayat {} pesan", signals.message_count));
    } else if signals.message_count > 0 {
        score += 10;
        reasons.push(format!("Riwayat singkat ({} pesan)", signals.message_count));
    } else {
        score -= 15;
        reasons.push("Belum pernah ada riwayat chat".to_string());
    }

    if signals.oldest_message_age_days >= 30 {
        score += 15;
        reasons.push(format!("Aktif sejak {} hari lalu", signals.oldest_message_age_days));
    }

    if !signals.mutual_group_names.is_empty() {
        let count = signals.mutual_group_names.len();
        score += if count >= 2 { 35 } else { 28 };
        let preview: Vec<&str> = signals
            .mutual_group_names
            .iter()
            .take(2)
            .map(String::as_str)
            .collect();
        reasons.push(format!("{} grup bersama ({})", count, preview.join(", ")));
    }

    if is_watchlisted {
        score = score.min(10);
    } else if is_inner_circle {
        score = score.max(85);
    }

    let final_score = score.clamp(0, 100) as u32;
    let level = if is_watchlisted || final_score < 35 {
        "danger"
    } else if final_score < 70 {
        "caution"
    } else {
        "trusted"
    };

    let verification_prompt = if is_watchlisted {
        "Jangan transfer, jangan sebut OTP, dan hubungi nomor asli yang tersimpan.".to_string()
    } else if has_safe_word {
        format!("Tanyakan kata sandi / petunjuk: {}", safe_word_hint.trim())
    } else if level != "trusted" {
        "Minta penelpon menyebut nama lengkap, hubungan, dan lokasi sebelum percaya.".to_string()
    } else {
        "Jika ada permintaan uang/OTP mendadak, tetap konfirmasi lewat jalur lain.".to_string()
    };

    CallerTrustReport {
        chat_jid: signals.chat_jid,
        score: final_score,
        level: level.to_string(),
        is_inner_circle,
        is_watchlisted,
        has_safe_word,
        safe_word_hint,
        backup_jid,
        watchlist_note,
        mutual_group_names: signals.mutual_group_names,
        reasons,
        verification_prompt,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genuine_emergency_without_money_is_urgent_verify_not_scam() {
        let r = analyze_message_risk(
            "Tolong segera, teman kamu kecelakaan dan sekarang di IGD rumah sakit.",
            None,
        );
        assert_eq!(r.level, "urgent_verify");
    }

    #[test]
    fn urgency_plus_transfer_is_scam_high() {
        let r = analyze_message_risk(
            "Darurat banget, sahabat kamu kecelakaan, tolong transfer dulu ke rekening ini.",
            None,
        );
        assert_eq!(r.level, "scam_high");
        assert!(r.score >= 75);
    }

    #[test]
    fn apk_file_is_scam_high() {
        let r = analyze_message_risk("Ini undangan pernikahan ya", Some("Undangan_Resmi.apk"));
        assert_eq!(r.level, "scam_high");
    }

    #[test]
    fn otp_request_is_scam_high() {
        let r = analyze_message_risk("Boleh minta kode OTP 6 digit yang baru masuk?", None);
        assert_eq!(r.level, "scam_high");
    }

    #[test]
    fn ordinary_message_has_no_risk() {
        let r = analyze_message_risk("Nanti sore ketemu di kafe biasa jam 5 ya", None);
        assert_eq!(r.level, "none");
    }

    #[test]
    fn unknown_caller_in_mutual_group_gets_caution_with_context() {
        let report = compute_caller_trust(CallerSignals {
            chat_jid: "628123456789@s.whatsapp.net".into(),
            has_saved_name: false,
            message_count: 0,
            oldest_message_age_days: 0,
            mutual_group_names: vec!["Tim Kampus".into()],
            inner_circle: None,
            watchlist: None,
        });
        assert_eq!(report.level, "caution");
        assert!(report.reasons.iter().any(|r| r.contains("Tim Kampus")));
    }

    #[test]
    fn watchlisted_caller_is_always_danger() {
        let report = compute_caller_trust(CallerSignals {
            chat_jid: "628999999@s.whatsapp.net".into(),
            has_saved_name: true,
            message_count: 50,
            oldest_message_age_days: 200,
            mutual_group_names: vec![],
            inner_circle: None,
            watchlist: Some(WatchlistEntry {
                chat_jid: "628999999@s.whatsapp.net".into(),
                note: "Modus transfer palsu".into(),
                flagged_at: 1000,
            }),
        });
        assert_eq!(report.level, "danger");
        assert!(report.score <= 10);
    }
}
