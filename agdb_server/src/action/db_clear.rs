use super::Held;
use super::ServerDb;
use crate::action::Action;
use crate::action::ClusterActionResult;
use crate::db_files::DbName;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use agdb::DbSerialize;
use agdb_api::DbResource;
use serde::Deserialize;
use serde::Serialize;

#[derive(Clone, Serialize, Deserialize, DbSerialize)]
pub(crate) struct DbClear {
    pub(crate) owner: String,
    pub(crate) db: String,
    pub(crate) resource: DbResource,
}

impl Action for DbClear {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        db_files: Held<P>,
    ) -> ServerResult<ClusterActionResult> {
        let user = db.user_id(&self.owner).await?;
        let mut database = db.user_db(user, &self.owner, &self.db).await?;
        db_files
            .clear_db(
                &DbName::new(&self.owner, &self.db),
                &mut database,
                self.resource,
            )
            .await?;
        db.save_db(&database).await?;
        Ok(ClusterActionResult::None)
    }
}
