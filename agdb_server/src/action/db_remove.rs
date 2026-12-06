use super::Held;
use super::ServerDb;
use crate::action::Action;
use crate::action::ClusterActionResult;
use crate::db_files::DbName;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use agdb::DbSerialize;
use serde::Deserialize;
use serde::Serialize;

#[derive(Clone, Serialize, Deserialize, DbSerialize)]
pub(crate) struct DbRemove {
    pub(crate) owner: String,
    pub(crate) db: String,
}

impl Action for DbRemove {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        db_files: Held<P>,
    ) -> ServerResult<ClusterActionResult> {
        let user_id = db.user_id(&self.owner).await?;
        db.remove_db(user_id, &self.owner, &self.db).await?;
        db_files
            .remove_db(&DbName::new(&self.owner, &self.db))
            .await?;
        Ok(ClusterActionResult::None)
    }
}
