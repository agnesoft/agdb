use super::DbPool;
use super::ServerDb;
use crate::action::Action;
use crate::action::ClusterActionResult;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use agdb::DbSerialize;
use serde::Deserialize;
use serde::Serialize;

#[derive(Clone, Serialize, Deserialize, DbSerialize)]
pub(crate) struct DbOptimize {
    pub(crate) owner: String,
    pub(crate) db: String,
}

impl Action for DbOptimize {
    async fn exec<P: ServerPlatform>(
        self,
        _db: ServerDb<P>,
        db_pool: DbPool<P>,
    ) -> ServerResult<ClusterActionResult> {
        db_pool.optimize_db(&self.owner, &self.db).await?;
        Ok(ClusterActionResult::None)
    }
}
