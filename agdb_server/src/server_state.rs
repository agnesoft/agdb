use crate::cluster::Cluster;
use crate::config::Config;
use crate::db_files::DbFiles;
use crate::server_db::ServerDb;
use agplatform::Platform;
use agplatform::PlatformImpl;
use axum::extract::FromRef;
use std::sync::Arc;
use tokio::sync::broadcast::Sender;

pub(crate) trait ServerPlatform: Platform + Default + 'static {}

impl<P: Platform + Default + 'static> ServerPlatform for P {}

pub(crate) struct ServerState<P: ServerPlatform = PlatformImpl> {
    pub(crate) db_files: DbFiles<P>,
    pub(crate) config: Config,
    pub(crate) cluster: Cluster<P>,
    pub(crate) server_db: ServerDb<P>,
    pub(crate) shutdown_sender: Sender<()>,
    pub(crate) platform: Arc<P>,
}

impl<P: ServerPlatform> Clone for ServerState<P> {
    fn clone(&self) -> Self {
        Self {
            db_files: self.db_files.clone(),
            config: self.config.clone(),
            cluster: self.cluster.clone(),
            server_db: self.server_db.clone(),
            shutdown_sender: self.shutdown_sender.clone(),
            platform: self.platform.clone(),
        }
    }
}

impl<P: ServerPlatform> FromRef<ServerState<P>> for DbFiles<P> {
    fn from_ref(input: &ServerState<P>) -> Self {
        input.db_files.clone()
    }
}

impl<P: ServerPlatform> FromRef<ServerState<P>> for Cluster<P> {
    fn from_ref(input: &ServerState<P>) -> Self {
        input.cluster.clone()
    }
}

impl<P: ServerPlatform> FromRef<ServerState<P>> for Config {
    fn from_ref(input: &ServerState<P>) -> Self {
        input.config.clone()
    }
}

impl<P: ServerPlatform> FromRef<ServerState<P>> for Sender<()> {
    fn from_ref(input: &ServerState<P>) -> Self {
        input.shutdown_sender.clone()
    }
}

impl<P: ServerPlatform> FromRef<ServerState<P>> for ServerDb<P> {
    fn from_ref(input: &ServerState<P>) -> Self {
        input.server_db.clone()
    }
}

#[cfg(test)]
pub(crate) async fn test_state() -> ServerState<agplatform::test_platform::TestPlatform> {
    test_state_with(agdb_api::config_impl::ConfigImpl {
        data_dir: "/data".to_string(),
        ..crate::config::default_config()
    })
    .await
}

#[cfg(test)]
pub(crate) async fn test_state_with(
    config: agdb_api::config_impl::ConfigImpl,
) -> ServerState<agplatform::test_platform::TestPlatform> {
    test_state_on(
        Arc::new(agplatform::test_platform::test_platform()),
        Arc::new(config),
    )
    .await
}

#[cfg(test)]
pub(crate) async fn test_state_on(
    platform: Arc<agplatform::test_platform::TestPlatform>,
    config: Config,
) -> ServerState<agplatform::test_platform::TestPlatform> {
    crate::password::init(None);
    let (shutdown_sender, shutdown_receiver) = tokio::sync::broadcast::channel(1);
    let server_db = crate::server_db::new(platform.clone(), &config, shutdown_receiver)
        .await
        .unwrap();
    let db_files = crate::db_files::new(platform.clone(), config.clone(), &server_db)
        .await
        .unwrap();
    let cluster = crate::cluster::new(&config, &server_db, &db_files)
        .await
        .unwrap();

    ServerState {
        db_files,
        config,
        cluster,
        server_db,
        shutdown_sender,
        platform,
    }
}
