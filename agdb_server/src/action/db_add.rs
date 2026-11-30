use crate::server_state::ServerPlatform;
use std::time::SystemTime;

use super::DbPool;
use super::ServerDb;
use crate::action::Action;
use crate::action::ClusterActionResult;
use crate::server_db::Database;
use crate::server_error::ServerResult;
use agdb::DbSerialize;
use agdb_api::DbKind;
use serde::Deserialize;
use serde::Serialize;

#[derive(Clone, Serialize, Deserialize, DbSerialize)]
pub(crate) struct DbAdd {
    pub(crate) owner: String,
    pub(crate) db: String,
    pub(crate) db_type: DbKind,
}

impl Action for DbAdd {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        db_pool: DbPool<P>,
    ) -> ServerResult<ClusterActionResult> {
        let backup = db_pool.add_db(&self.owner, &self.db, self.db_type).await?;
        let owner = db.user_id(&self.owner).await?;

        db.insert_db(
            owner,
            Database {
                db_id: None,
                db: self.db,
                owner: self.owner,
                db_type: self.db_type,
                backup,
                created: SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
            },
        )
        .await?;

        Ok(ClusterActionResult::None)
    }
}
