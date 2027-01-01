use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use axum_server::tls_rustls::RustlsConfig;
use clap::Parser;
use kilat_server::{
    build_tls13_server_config, routes::build_router, spawn_ttl_cleanup_worker, state::AppState,
    validate_bind_security,
};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "kilat-server", about = "Kilat zero-knowledge E2EE relay server")]
struct Cli {
    /// Socket address to listen on (non-loopback requires --tls-cert and --tls-key).
    #[arg(long, default_value = "127.0.0.1:8443")]
    bind: SocketAddr,

    /// Directory for SQLite WAL database (`server.db`) and encrypted media blobs (`blobs/`).
    #[arg(long, default_value = "./data/server")]
    data_dir: PathBuf,

    /// PEM certificate chain for native TLS 1.3 (`rustls`).
    #[arg(long)]
    tls_cert: Option<PathBuf>,

    /// PEM private key for native TLS 1.3 (`rustls`).
    #[arg(long)]
    tls_key: Option<PathBuf>,

    /// Explicitly permit binding without direct TLS when behind a local TLS 1.3 reverse proxy (Caddy/Cloudflared).
    #[arg(long, default_value_t = false)]
    behind_tls_proxy: bool,

    /// Optional invite code required on `POST /v1/auth/register` (or `KILAT_INVITE_CODE` env var).
    #[arg(long)]
    invite_code: Option<String>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Default log level INFO; never enable raw frame/body dumps.
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let cli = Cli::parse();
    let has_tls = cli.tls_cert.is_some() && cli.tls_key.is_some();
    if cli.tls_cert.is_some() != cli.tls_key.is_some() {
        return Err("both --tls-cert and --tls-key must be provided together".into());
    }
    validate_bind_security(cli.bind, has_tls, cli.behind_tls_proxy)?;

    let invite = cli
        .invite_code
        .or_else(|| std::env::var("KILAT_INVITE_CODE").ok())
        .map(zeroize::Zeroizing::new);
    let state = AppState::new_with_invite(&cli.data_dir, invite)?;
    let _cleanup = spawn_ttl_cleanup_worker(state.clone(), Duration::from_secs(300));
    let app = build_router(state);

    if let (Some(cert), Some(key)) = (cli.tls_cert, cli.tls_key) {
        let rustls_cfg = build_tls13_server_config(&cert, &key)?;
        let axum_tls = RustlsConfig::from_config((*rustls_cfg).clone().into());
        tracing::info!(bind = %cli.bind, tls = "TLS1.3", "kilat-server listening");
        axum_server::bind_rustls(cli.bind, axum_tls)
            .serve(app.into_make_service())
            .await?;
    } else {
        tracing::info!(bind = %cli.bind, tls = "loopback/proxy", "kilat-server listening");
        let listener = tokio::net::TcpListener::bind(cli.bind).await?;
        axum::serve(listener, app).await?;
    }

    Ok(())
}
