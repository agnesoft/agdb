use crate::db_files::DbFiles;
use crate::db_files::DbName;
use crate::db_files::write_all;
use crate::server_state::ServerPlatform;
use crate::utilities::now_secs;
use agplatform::Platform;

use super::Held;
use super::ServerDb;
use crate::action::Action;
use crate::action::ClusterActionResult;
use crate::error_code::ErrorCode;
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
    /// The hash of the files the leader adds the db over, see [`DbFiles::files_hash`].
    pub(crate) files: Option<u64>,
}

impl DbAdd {
    /// Adds the db over the files the leader has for it.
    pub(crate) async fn new<P: ServerPlatform>(
        owner: String,
        db: String,
        db_type: DbKind,
        db_files: &DbFiles<P>,
    ) -> ServerResult<Self> {
        let name = DbName::new(&owner, &db);
        let files = db_files
            .acquire(write_all(std::slice::from_ref(&name)))
            .await
            .settled_files_hash(&name, db_type)
            .await?;
        Ok(Self {
            owner,
            db,
            db_type,
            files,
        })
    }
}

impl Action for DbAdd {
    async fn exec<P: ServerPlatform>(
        self,
        db: ServerDb<P>,
        db_files: Held<P>,
    ) -> ServerResult<ClusterActionResult> {
        let owner = db.user_id(&self.owner).await?;

        if db
            .find_user_db_id(owner, &self.owner, &self.db)
            .await?
            .is_some()
        {
            return if db.user_db(owner, &self.owner, &self.db).await?.db_type == self.db_type {
                Ok(ClusterActionResult::None)
            } else {
                Err(ErrorCode::DbExists.into())
            };
        }

        let name = DbName::new(&self.owner, &self.db);
        let created = now_secs(db_files.platform.clock());
        db_files
            .add_db(&name, self.db_type, self.files, async |backup| {
                db.insert_db(
                    owner,
                    Database {
                        db_id: None,
                        db: self.db.clone(),
                        owner: self.owner.clone(),
                        db_type: self.db_type,
                        backup,
                        created,
                    },
                )
                .await
                .map(|_| ())
            })
            .await?;

        Ok(ClusterActionResult::None)
    }
}
