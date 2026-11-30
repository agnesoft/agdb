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
pub(crate) struct DbRestore {
    pub(crate) owner: String,
    pub(crate) db: String,
}

impl Action for DbRestore {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        db_pool: DbPool<P>,
    ) -> ServerResult<ClusterActionResult> {
        let user = db.user_id(&self.owner).await?;
        let database = db.user_db(user, &self.owner, &self.db).await?;

        db_pool
            .restore_db(&self.owner, &self.db, database.db_type)
            .await?;

        Ok(ClusterActionResult::None)
    }
}
