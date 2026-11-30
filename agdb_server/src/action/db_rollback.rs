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
pub(crate) struct DbRollback {
    pub(crate) owner: String,
    pub(crate) db: String,
}

impl Action for DbRollback {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        db_pool: DbPool<P>,
    ) -> ServerResult<ClusterActionResult> {
        let user = db.user_id(&self.owner).await?;
        let mut database = db.user_db(user, &self.owner, &self.db).await?;

        if let Some(backup) = db_pool
            .rollback_db(&self.owner, &self.db, database.db_type)
            .await?
        {
            database.backup = backup;
            db.save_db(&database).await?;
        }

        Ok(ClusterActionResult::None)
    }
}
