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
pub(crate) struct DbRename {
    pub(crate) owner: String,
    pub(crate) db: String,
    pub(crate) new_owner: String,
    pub(crate) new_db: String,
}

impl Action for DbRename {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        db_files: Held<P>,
    ) -> ServerResult<ClusterActionResult> {
        let owner_id = db.user_id(&self.owner).await?;
        let mut database = db.user_db(owner_id, &self.owner, &self.db).await?;
        let new_owner = if self.owner == self.new_owner {
            None
        } else {
            Some(db.user_id(&self.new_owner).await?)
        };
        let from = DbName::new(&self.owner, &self.db);
        database.owner = self.new_owner.clone();
        database.db = self.new_db.to_string();
        db_files
            .rename_db(
                &from,
                &DbName::new(&self.new_owner, &self.new_db),
                async || db.rename_db(&from, &database, new_owner).await,
            )
            .await?;

        Ok(ClusterActionResult::None)
    }
}
