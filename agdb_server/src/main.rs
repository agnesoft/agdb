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
mod db_files;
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
mod startup;
mod user_id;
mod utilities;
mod wire;

use agplatform::Env;
use agplatform::Platform;
use agplatform::PlatformImpl;
use server_error::ServerResult;
use startup::Command;
use std::process::ExitCode;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::broadcast;

const CONFIG_FILE: &str = "agdb_server.yaml";

#[tokio::main]
async fn main() -> ExitCode {
    let platform = Arc::new(agplatform::platform());

    match startup::command(platform.env().args()) {
        Ok(Command::Serve) => {}
        Ok(Command::Help) => {
            print!("{}", startup::USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(Command::Version) => {
            println!("agdb_server {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("agdb_server: {error}\n\n{}", startup::USAGE);
            return ExitCode::from(2);
        }
    }

    let result = run(platform).await;
    logger::flush();

    if let Err(error) = result {
        eprintln!("agdb_server: {}", error.description);
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

async fn run(platform: Arc<PlatformImpl>) -> ServerResult {
    let config = config::new(&platform, CONFIG_FILE)?;
    logger::init(config.log_level);
    // WHY: the lock is held until the process exits, after every file of the data directory is closed.
    std::mem::forget(startup::lock_data_dir(platform.fs(), &config.data_dir)?);
    let listener = TcpListener::bind(&config.bind).await?;

    tokio::time::sleep(startup::rejoin(&platform, &config)?).await;

    password::init(config.pepper);

    let (shutdown_sender, mut shutdown_receiver) = broadcast::channel::<()>(1);
    let server_db = server_db::new(platform.clone(), &config, shutdown_sender.subscribe()).await?;
    let db_files = db_files::new(platform.clone(), config.clone(), &server_db).await?;
    let cluster = cluster::new(&config, &server_db, &db_files).await?;
    let app = app::app(
        cluster.clone(),
        config.clone(),
        db_files,
        server_db,
        shutdown_sender.clone(),
        platform.clone(),
    )?;
    let shutdown_signal = shutdown_signal()?;
    let cluster_handle = async move {
        tokio::select! {
            _ = shutdown_signal => {},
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
        let handle = axum_server::Handle::<std::net::SocketAddr>::new();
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
        return axum_server::Server::from_listener(listener)
            .acceptor(axum_server::tls_rustls::RustlsAcceptor::new(tls_config))
            .handle(handle)
            .serve(app.into_make_service())
            .await
            .map_err(Into::into);
    }

    crate::info!("Address: {}", config.server_url());
    crate::info!("Listening at {}", config.bind);
    axum::serve(listener, app)
        .with_graceful_shutdown(cluster_handle)
        .await
        .map_err(Into::into)
}

/// Resolves on Ctrl-C, or on SIGTERM on unix, the signal a service manager or Kubernetes stops
/// the server with.
#[cfg(unix)]
fn shutdown_signal() -> std::io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::SignalKind;

    let mut terminate = tokio::signal::unix::signal(SignalKind::terminate())?;

    Ok(async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = terminate.recv() => {},
        }
    })
}

#[cfg(not(unix))]
fn shutdown_signal() -> std::io::Result<impl Future<Output = ()>> {
    Ok(async {
        let _ = tokio::signal::ctrl_c().await;
    })
}
