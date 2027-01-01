use std::path::PathBuf;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use kilat_core::keychain::{MacOsKeychainStore, MemorySecretStore, SecretStore};
use kilat_core::KilatClient;
use tracing_subscriber::EnvFilter;
use zeroize::Zeroizing;

#[derive(Debug, Parser)]
#[command(
    name = "kilat-cli",
    about = "Kilat E2EE terminal client (OpenMLS RFC 9420 + SQLCipher + FTS5)"
)]
struct Cli {
    /// Local profile identifier (maps to Keychain service account).
    #[arg(long, default_value = "default")]
    profile: String,

    /// Directory storing the SQLCipher encrypted `kilat.db`.
    #[arg(long, default_value = "./data/client")]
    data_dir: PathBuf,

    /// Optional 64-char hex SQLCipher key for non-interactive CI/test processes (or `KILAT_EPHEMERAL_KEY_HEX`).
    /// When omitted, uses macOS Keychain (`security-framework`).
    #[arg(long)]
    ephemeral_key_hex: Option<String>,

    /// Optional session token override for stateless multi-invocation CI tests (or `KILAT_EPHEMERAL_TOKEN`).
    #[arg(long)]
    ephemeral_token: Option<String>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Register a new account & device and upload initial OpenMLS KeyPackages.
    Register {
        #[arg(long)]
        server: String,
        #[arg(long)]
        handle: String,
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "MacBook Pro (CLI)")]
        device: String,
    },
    /// Refresh session token using Ed25519 challenge-response login.
    Login,
    /// Show registered local account summary.
    Whoami,
    /// Send an E2EE 1-on-1 text message (queues offline if disconnected).
    Send {
        #[arg(long)]
        to: String,
        #[arg(long)]
        text: String,
        #[arg(long)]
        disappear_secs: Option<u64>,
    },
    /// Encrypt a file with AES-256-GCM and send it inside an OpenMLS message.
    SendFile {
        #[arg(long)]
        to: String,
        #[arg(long)]
        file: PathBuf,
        #[arg(long, default_value = "application/octet-stream")]
        mime: String,
        #[arg(long, default_value = "")]
        caption: String,
    },
    /// Download and decrypt an AES-256-GCM attachment to a local path.
    DownloadFile {
        #[arg(long)]
        message_id: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// Create an E2EE OpenMLS group conversation with multiple handles.
    CreateGroup {
        #[arg(long)]
        title: String,
        #[arg(long, value_delimiter = ',')]
        members: Vec<String>,
    },
    /// Send an E2EE text message to an existing conversation ID (DM or Group).
    SendConversation {
        #[arg(long)]
        conversation: String,
        #[arg(long)]
        text: String,
    },
    /// Flush offline outbox and receive/decrypt queued messages over WebSocket.
    Sync,
    /// List local encrypted conversations.
    Conversations,
    /// List decrypted messages in a conversation (or latest conversation).
    Messages {
        #[arg(long)]
        conversation: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: u32,
        #[arg(long, default_value_t = false)]
        mark_read: bool,
    },
    /// Instant offline full-text search via SQLite FTS5 inside SQLCipher.
    Search {
        #[arg(long)]
        query: String,
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// Compute local 60-digit Safety Number & QR verification payload for a contact.
    SafetyNumber {
        #[arg(long)]
        peer: String,
        #[arg(long, default_value_t = false)]
        verify: bool,
    },
}

fn resolve_ephemeral_key(cli: &Cli) -> Option<String> {
    cli.ephemeral_key_hex
        .clone()
        .or_else(|| std::env::var("KILAT_EPHEMERAL_KEY_HEX").ok())
}

fn resolve_ephemeral_token(cli: &Cli) -> Option<String> {
    cli.ephemeral_token
        .clone()
        .or_else(|| std::env::var("KILAT_EPHEMERAL_TOKEN").ok())
}

fn build_client(cli: &Cli) -> Result<Arc<KilatClient>, Box<dyn std::error::Error>> {
    let store: Arc<dyn SecretStore> = if let Some(hex_key) = resolve_ephemeral_key(cli) {
        let zero_hex = Zeroizing::new(hex_key);
        let decoded = Zeroizing::new(
            hex::decode(zero_hex.trim())
                .map_err(|_| "ephemeral_key_hex must be 64 valid hex characters")?,
        );
        if decoded.len() != 32 {
            return Err("ephemeral_key_hex must decode to exactly 32 bytes".into());
        }
        let mut key_arr = Zeroizing::new([0u8; 32]);
        key_arr.copy_from_slice(&decoded);
        let mem = MemorySecretStore::with_fixed_key(&cli.profile, *key_arr);
        if let Some(tok) = resolve_ephemeral_token(cli).map(Zeroizing::new) {
            mem.set_session_token(&cli.profile, &tok)?;
        }
        Arc::new(mem)
    } else {
        Arc::new(MacOsKeychainStore)
    };

    let client = KilatClient::open_with_secret_store(&cli.profile, cli.data_dir.clone(), store)?;
    Ok(client)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let cli = Cli::parse();
    let client = build_client(&cli)?;

    // In ephemeral test mode (no Keychain persistence across invocations), auto-refresh session token
    // via Ed25519 `/v1/auth/login` when an account already exists in SQLCipher!
    if resolve_ephemeral_key(&cli).is_some()
        && resolve_ephemeral_token(&cli).is_none()
        && !matches!(cli.command, Commands::Register { .. })
        && client.account_summary()?.is_some()
    {
        let _ = client.refresh_session();
    }

    match cli.command {
        Commands::Register {
            server,
            handle,
            name,
            device,
        } => {
            let summary = client.register_account(server, handle, name, device)?;
            println!(
                "Registered @{} (user_id={}, device_id={}) on {}",
                summary.handle, summary.user_id, summary.device_id, summary.server_url
            );
        }
        Commands::Login => {
            client.refresh_session()?;
            println!("Session token refreshed via Ed25519 signed challenge.");
        }
        Commands::Whoami => match client.account_summary()? {
            Some(acct) => {
                println!("Handle:       @{}", acct.handle);
                println!("Display Name: {}", acct.display_name);
                println!("User ID:      {}", acct.user_id);
                println!("Device ID:    {}", acct.device_id);
                println!("Server URL:   {}", acct.server_url);
            }
            None => println!("No local account registered in this profile."),
        },
        Commands::Send {
            to,
            text,
            disappear_secs,
        } => {
            let msg = client.send_text_message(to.clone(), text, disappear_secs)?;
            println!(
                "Message {} -> @{} [status: {}]",
                msg.id, to, msg.status
            );
        }
        Commands::SendFile {
            to,
            file,
            mime,
            caption,
        } => {
            let bytes = std::fs::read(&file)?;
            let file_name = file
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("attachment.bin")
                .to_string();
            let msg = client.send_media_message(to.clone(), file_name, mime, bytes, caption)?;
            println!(
                "Encrypted attachment message {} -> @{} [status: {}]",
                msg.id, to, msg.status
            );
        }
        Commands::DownloadFile { message_id, out } => {
            let plaintext = client.download_and_decrypt_media(message_id.clone())?;
            if let Some(parent) = out.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            std::fs::write(&out, &plaintext)?;
            println!(
                "Verified SHA-256 + AES-256-GCM tag and wrote {} bytes to {}",
                plaintext.len(),
                out.display()
            );
        }
        Commands::CreateGroup { title, members } => {
            let group_id = client.create_group(title.clone(), members)?;
            println!("Created OpenMLS group '{}' (conversation_id={})", title, group_id);
        }
        Commands::SendConversation { conversation, text } => {
            let msg = client.send_to_conversation(conversation, text)?;
            println!("Group/Conversation message {} [status: {}]", msg.id, msg.status);
        }
        Commands::Sync => {
            let rep = client.sync_once()?;
            println!(
                "Sync complete: sent_frames={}, received_messages={}, merged_commits={}, receipts={}, expired_purged={}",
                rep.sent_frames,
                rep.received_messages,
                rep.merged_commits,
                rep.receipts_processed,
                rep.expired_purged
            );
        }
        Commands::Conversations => {
            let convs = client.list_conversations()?;
            if convs.is_empty() {
                println!("No conversations yet.");
            } else {
                for c in convs {
                    let warn = if c.key_changed_warning {
                        " [KEY CHANGED WARNING]"
                    } else {
                        ""
                    };
                    println!(
                        "[{}] {} ({}) unread={}{} | {}",
                        c.kind,
                        c.title,
                        c.id,
                        c.unread_count,
                        warn,
                        c.last_preview.unwrap_or_default()
                    );
                }
            }
        }
        Commands::Messages {
            conversation,
            limit,
            mark_read,
        } => {
            let target_conv = match conversation {
                Some(id) => id,
                None => client
                    .list_conversations()?
                    .into_iter()
                    .next()
                    .map(|c| c.id)
                    .ok_or("no conversations found")?,
            };
            if mark_read {
                let count = client.mark_conversation_read(target_conv.clone())?;
                if count > 0 {
                    let _ = client.sync_once();
                }
            }
            let msgs = client.list_messages(target_conv, limit)?;
            for m in msgs {
                let dir = if m.is_outgoing { "OUT" } else { "IN " };
                let att_note = m
                    .attachment
                    .as_ref()
                    .map(|a| format!(" [attachment: {} ({} B)]", a.file_name, a.byte_size))
                    .unwrap_or_default();
                println!(
                    "[{} | {:9} | {}] {}{}",
                    dir, m.status, m.id, m.body_text, att_note
                );
            }
        }
        Commands::Search { query, limit } => {
            let hits = client.search_messages(query, limit)?;
            println!("Found {} match(es):", hits.len());
            for h in hits {
                println!("- [{}] (conv {}): {}", h.message_id, h.conversation_id, h.body_text);
            }
        }
        Commands::SafetyNumber { peer, verify } => {
            if verify {
                client.mark_contact_verified(peer.clone())?;
            }
            let info = client.verify_safety_number(peer)?;
            println!("Peer:          @{}", info.peer_handle);
            println!("Safety Number: {}", info.safety_number);
            println!("QR Payload:    {}", info.qr_payload);
            println!("Verified:      {}", info.verified);
            if info.key_changed_warning {
                println!("WARNING:       Contact identity key changed unexpectedly!");
            }
        }
    }

    Ok(())
}
