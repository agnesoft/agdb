//! agdb HTTP server binary.
//!
//! This binary starts the embedded database server, exposes the `/api/v1` HTTP
//! surface, supports optional TLS, and can embed the Studio UI when the
//! `studio` feature is enabled.

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

mod action;
mod api;
mod app;
mod archive;
mod cluster;
mod config;
mod db_pool;
mod error_code;
mod forward;
mod logger;
mod password;
mod routes;
mod server_db;
mod server_error;
mod server_machine;
mod server_state;
mod stamp;
mod user_id;
mod utilities;
mod wire;

use agplatform::Env;
use agplatform::Platform;
use server_error::ServerResult;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::broadcast;

const CONFIG_FILE: &str = "agdb_server.yaml";

#[tokio::main]
async fn main() -> ServerResult {
    let result = run().await;
    logger::flush();
    result
}

async fn run() -> ServerResult {
    let platform = Arc::new(agplatform::platform());
    let config = config::new(&platform, CONFIG_FILE)?;
    logger::init(config.log_level);

    password::init(config.pepper);

    let (shutdown_sender, mut shutdown_receiver) = broadcast::channel::<()>(1);
    let server_db = server_db::new(platform.clone(), &config, shutdown_sender.subscribe()).await?;
    let db_pool = db_pool::new(platform.clone(), config.clone(), &server_db).await?;
    let cluster = cluster::new(&config, &server_db, &db_pool).await?;
    let app = app::app(
        cluster.clone(),
        config.clone(),
        db_pool,
        server_db,
        shutdown_sender.clone(),
        platform.clone(),
    )?;
    // WHY: the node stops before the server, so no write is applied after the databases close.
    let cluster_handle = async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = shutdown_receiver.recv() => {},
        }
        cluster.shutdown().await;
    };

    crate::info!("Process id: {}", platform.env().process_id());
    crate::info!("Log level: {}", config.log_level);
    crate::info!(
        "Data directory: {}",
        platform
            .env()
            .current_dir()
            .join(&config.data_dir)
            .display()
    );
    crate::info!("Server sync_mode: {}", config.storage.sync_mode);
    crate::info!("Server overlay_limit: {}", config.storage.overlay_limit);

    #[cfg(feature = "tls")]
    if !config.tls_certificate.is_empty() && !config.tls_key.is_empty() {
        rustls::crypto::aws_lc_rs::default_provider()
            .install_default()
            .expect("Default Crypto Provider failed to install");

        use agplatform::Fs;

        let tls_config = axum_server::tls_rustls::RustlsConfig::from_pem(
            platform.fs().read(&config.tls_certificate)?,
            platform.fs().read(&config.tls_key)?,
        )
        .await?;
        let handle = axum_server::Handle::new();
        let shutdown_handle = handle.clone();

        crate::info!("TLS enabled");
        crate::debug!("TLS certificate: {}", config.tls_certificate);
        crate::debug!("TLS key: {}", config.tls_key);

        tokio::spawn(async move {
            cluster_handle.await;
            shutdown_handle.graceful_shutdown(Some(std::time::Duration::from_secs(5)));
        });

        crate::info!("Address: {}", config.server_url());
        crate::info!("Listening at {}", config.bind);
        let address = std::net::ToSocketAddrs::to_socket_addrs(&config.bind)?
            .next()
            .expect("failed to parse the config.bind to SocketAddr");
        return Ok(axum_server::bind_rustls(address, tls_config)
            .handle(handle)
            .serve(app.into_make_service())
            .await?);
    }

    crate::info!("Address: {}", config.server_url());
    crate::info!("Listening at {}", config.bind);
    let listener = TcpListener::bind(&config.bind).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(cluster_handle)
        .await?;

    Ok(())
}
