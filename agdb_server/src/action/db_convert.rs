use super::Held;
use super::ServerDb;
use crate::action::Action;
use crate::action::ClusterActionResult;
use crate::db_files::DbName;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use agdb::DbSerialize;
use agdb_api::DbKind;
use serde::Deserialize;
use serde::Serialize;

#[derive(Clone, Serialize, Deserialize, DbSerialize)]
pub(crate) struct DbConvert {
    pub(crate) owner: String,
    pub(crate) db: String,
    pub(crate) db_type: DbKind,
}

impl Action for DbConvert {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        db_files: Held<P>,
    ) -> ServerResult<ClusterActionResult> {
        let user = db.user_id(&self.owner).await?;
        let mut database = db.user_db(user, &self.owner, &self.db).await?;
        let from = database.db_type;
        database.db_type = self.db_type;
        db_files
            .convert_db(
                &DbName::new(&self.owner, &self.db),
                from,
                self.db_type,
                async || db.save_db(&database).await,
            )
            .await?;
        Ok(ClusterActionResult::None)
    }
}
