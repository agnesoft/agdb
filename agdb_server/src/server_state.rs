use crate::cluster::Cluster;
use crate::config::Config;
use crate::db_pool::DbPool;
use crate::server_db::ServerDb;
use agplatform::Platform;
use agplatform::PlatformImpl;
use axum::extract::FromRef;
use std::sync::Arc;
use tokio::sync::broadcast::Sender;

// WHY: the agdb storages require `Default` to construct a platform in `StorageData::new`.
pub(crate) trait ServerPlatform: Platform + Default + 'static {}

impl<P: Platform + Default + 'static> ServerPlatform for P {}

pub(crate) struct ServerState<P: ServerPlatform = PlatformImpl> {
    pub(crate) db_pool: DbPool<P>,
    pub(crate) config: Config,
    pub(crate) cluster: Cluster<P>,
    pub(crate) server_db: ServerDb<P>,
    pub(crate) shutdown_sender: Sender<()>,
    pub(crate) platform: Arc<P>,
}

// WHY: a derive would require `P: Clone`, the platform is shared through the `Arc`.
impl<P: ServerPlatform> Clone for ServerState<P> {
    fn clone(&self) -> Self {
        Self {
            db_pool: self.db_pool.clone(),
            config: self.config.clone(),
            cluster: self.cluster.clone(),
            server_db: self.server_db.clone(),
            shutdown_sender: self.shutdown_sender.clone(),
            platform: self.platform.clone(),
        }
    }
}

impl<P: ServerPlatform> FromRef<ServerState<P>> for DbPool<P> {
    fn from_ref(input: &ServerState<P>) -> Self {
        input.db_pool.clone()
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
    let cluster_log = crate::cluster_log::new(platform.clone(), &config)
        .await
        .unwrap();
    let db_pool = crate::db_pool::new(platform.clone(), config.clone(), &server_db)
        .await
        .unwrap();
    let cluster = crate::cluster::new(&config, &server_db, &cluster_log, &db_pool)
        .await
        .unwrap();

    ServerState {
        db_pool,
        config,
        cluster,
        server_db,
        shutdown_sender,
        platform,
    }
}
