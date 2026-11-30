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
pub(crate) struct DbUserRemove {
    pub(crate) owner: String,
    pub(crate) db: String,
    pub(crate) user: String,
}

impl Action for DbUserRemove {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        _db_pool: DbPool<P>,
    ) -> ServerResult<ClusterActionResult> {
        let owner_id = db.user_id(&self.owner).await?;
        let db_id = db.user_db_id(owner_id, &self.owner, &self.db).await?;
        let user_id = db.user_id(&self.user).await?;
        db.remove_db_user(db_id, user_id).await?;

        Ok(ClusterActionResult::None)
    }
}
