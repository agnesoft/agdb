//! The databases of the users, each stamped with the index of the last log applied to it. A memory
//! database is durable only in its backup, so a backup stamps it before writing and restores its
//! stamp if writing fails, while a file database is stamped after its backup.

pub(crate) mod audit;
pub(crate) mod snapshot;
pub(crate) mod user_db;

use crate::config::Config;
use crate::error_code::ErrorCode;
use crate::password::RESERVED_USERNAMES;
use crate::server_db::Database;
use crate::server_db::ServerDb;
use crate::server_error::ServerError;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use crate::utilities::copy_durable;
use crate::utilities::finish_swap_entries;
use crate::utilities::is_own_file_name;
use crate::utilities::now_secs;
use crate::utilities::remove_file_durable;
use crate::utilities::remove_file_if_exists;
use crate::utilities::swap_entries;
use crate::utilities::swap_marker;
use crate::utilities::unix_secs;
use agdb::QueryResult;
use agdb_api::DbAudit;
use agdb_api::DbKind;
use agdb_api::DbResource;
use agdb_api::Queries;
use agplatform::Fs;
use agplatform::Platform;
use agplatform::PlatformImpl;
use axum::http::StatusCode;
use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;
use user_db::UserDb;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, agdb::DbSerialize)]
pub(crate) struct DbName {
    pub(crate) owner: String,
    pub(crate) db: String,
}

impl DbName {
    pub(crate) fn new(owner: &str, db: &str) -> Self {
        Self {
            owner: owner.to_string(),
            db: db.to_string(),
        }
    }
}

pub(crate) struct DbPool<P: ServerPlatform = PlatformImpl> {
    pub(crate) pool: Arc<RwLock<HashMap<DbName, UserDb<P>>>>,
    pub(crate) config: Config,
    pub(crate) platform: Arc<P>,
    index: u64,
}

impl<P: ServerPlatform> Clone for DbPool<P> {
    fn clone(&self) -> Self {
        Self {
            pool: self.pool.clone(),
            config: self.config.clone(),
            platform: self.platform.clone(),
            index: self.index,
        }
    }
}

pub(crate) async fn new<P: ServerPlatform>(
    platform: Arc<P>,
    config: Config,
    server_db: &ServerDb<P>,
) -> ServerResult<DbPool<P>> {
    platform.fs().create_dir_all(&config.data_dir)?;

    let db_pool = DbPool {
        pool: Arc::new(RwLock::new(HashMap::new())),
        config,
        platform,
        index: 0,
    };

    db_pool.reload(server_db).await?;

    Ok(db_pool)
}

impl<P: ServerPlatform> DbPool<P> {
    fn fs(&self) -> &P::Fs {
        self.platform.fs()
    }

    /// The handle that stamps its writes with the log `index`.
    pub(crate) fn at(&self, index: u64) -> Self {
        Self {
            index,
            ..self.clone()
        }
    }

    /// The stamp of the database, `None` if the pool does not hold it.
    pub(crate) async fn db_stamp(&self, name: &DbName) -> ServerResult<Option<u64>> {
        let user_db = self.pool.read().await.get(name).cloned();
        user_db.map(|user_db| user_db.stamp()).transpose()
    }

    pub(super) async fn stamp(&self, owner: &str, db: &str) -> ServerResult {
        if self.index != 0 {
            self.db(owner, db).await?.set_stamp(self.index)?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) async fn clear(&self) {
        self.pool.write().await.clear();
    }

    pub(crate) async fn reload(&self, server_db: &ServerDb<P>) -> ServerResult<()> {
        let mut pool = self.pool.write().await;
        pool.clear();

        for db in server_db.dbs().await? {
            let db_path = db_file(&db.owner, &db.db, &self.config);
            self.fs()
                .create_dir_all(Path::new(&self.config.data_dir).join(&db.owner))?;
            self.finish_db_swap(&db.owner, &db.db)?;
            self.migrate_audit(&db.owner, &db.db)?;
            if let Err(e) = self.finish_audit_swap(&db.owner, &db.db) {
                crate::warn!("{}", e.description);
            }
            if db.db_type == DbKind::Memory && !self.fs().exists(&db_path)? {
                let backup = db_backup_file(&db.owner, &db.db, &self.config);
                if self.fs().exists(&backup)? {
                    self.fs().copy(&backup, &db_path)?;
                }
            }
            let user_db = UserDb::new(
                &self.platform,
                db_path.to_string_lossy().as_ref(),
                db.db_type,
                self.config.storage,
            )?;
            if db.db_type == DbKind::Memory {
                remove_file_if_exists(self.fs(), &db_path)?;
            }
            pool.insert(db.name(), user_db);
        }

        Ok(())
    }

    async fn db(&self, owner: &str, db: &str) -> ServerResult<UserDb<P>> {
        self.pool
            .read()
            .await
            .get(&DbName::new(owner, db))
            .cloned()
            .ok_or_else(|| ServerError::new(StatusCode::NOT_FOUND, "db not found"))
    }

    pub(crate) async fn add_db(&self, owner: &str, db: &str, db_type: DbKind) -> ServerResult<u64> {
        validate_db_name(owner, db)?;
        let db_path = Path::new(&self.config.data_dir).join(owner).join(db);
        let path = db_path.to_string_lossy().to_string();

        self.fs()
            .create_dir_all(Path::new(&self.config.data_dir).join(owner))?;
        self.migrate_audit(owner, db)?;

        let user_db =
            UserDb::new(&self.platform, &path, db_type, self.config.storage).map_err(|mut e| {
                e.status = ErrorCode::DbInvalid.into();
                e.description = format!("{}: {}", ErrorCode::DbInvalid.as_str(), e.description);
                e
            })?;

        let backup = if self.fs().exists(db_backup_file(owner, db, &self.config))? {
            unix_secs(self.platform.clock())?
        } else {
            0
        };

        self.pool
            .write()
            .await
            .insert(DbName::new(owner, db), user_db);
        self.stamp(owner, db).await?;

        Ok(backup)
    }

    pub(crate) async fn audit(&self, owner: &str, db: &str) -> ServerResult<DbAudit> {
        let dir = db_audit_dir(owner, db, &self.config);
        let platform = self.platform.clone();
        tokio::task::spawn_blocking(move || audit::read(platform.fs(), &dir))
            .await
            .map_err(ServerError::from)
            .flatten()
            .map(DbAudit)
    }

    pub(crate) async fn audit_trim(&self, owner: &str, db: &str, first_day: u64) -> ServerResult {
        self.db(owner, db).await?;
        audit::trim(self.fs(), &db_audit_dir(owner, db, &self.config), first_day)?;
        audit::trim(
            self.fs(),
            &db_backup_audit_dir(owner, db, &self.config),
            first_day,
        )?;
        self.stamp(owner, db).await
    }

    fn migrate_audit(&self, owner: &str, db: &str) -> ServerResult {
        audit::migrate(
            self.fs(),
            &db_audit_legacy_file(owner, db, &self.config),
            &db_audit_dir(owner, db, &self.config),
        )?;
        audit::migrate(
            self.fs(),
            &db_backup_audit_legacy_file(owner, db, &self.config),
            &db_backup_audit_dir(owner, db, &self.config),
        )
    }

    pub(crate) async fn backup_db(&self, owner: &str, db: &str) -> ServerResult<u64> {
        let user_db = self.db(owner, db).await?;
        self.finish_db_swap(owner, db)?;

        let backup_path = db_backup_file(owner, db, &self.config);

        remove_file_if_exists(self.fs(), &backup_path)?;
        self.fs()
            .create_dir_all(db_backup_dir(owner, &self.config))?;

        let sync_audit = || {
            audit::sync(
                self.fs(),
                &db_audit_dir(owner, db, &self.config),
                &db_backup_audit_dir(owner, db, &self.config),
            )
        };
        let backup = || {
            user_db
                .0
                .backup(backup_path.to_string_lossy().as_ref())
                .map_err(ServerError::from)
        };

        if user_db.1 == DbKind::Memory {
            let stamp = sync_audit().and_then(|()| user_db.stamp())?;
            self.stamp(owner, db).await.and_then(|()| {
                backup().or_else(|error| user_db.set_stamp(stamp).and(Err(error)))
            })?;
        } else {
            backup()?;
            sync_audit()?;
            self.stamp(owner, db).await?;
        }

        unix_secs(self.platform.clock())
    }

    pub(crate) async fn clear_db(
        &self,
        owner: &str,
        db: &str,
        database: &mut Database,
        resource: DbResource,
    ) -> ServerResult {
        match resource {
            DbResource::All => {
                self.do_clear_db(owner, db, database).await?;
                audit::remove(self.fs(), &db_audit_dir(owner, db, &self.config))?;
                self.do_clear_db_backup(owner, db, database).await?;
            }
            DbResource::Db => {
                self.do_clear_db(owner, db, database).await?;
            }
            DbResource::Audit => {
                audit::remove(self.fs(), &db_audit_dir(owner, db, &self.config))?;
            }
            DbResource::Backup => {
                self.do_clear_db_backup(owner, db, database).await?;
            }
        }

        self.stamp(owner, db).await
    }

    pub(crate) async fn db_size(&self, owner: &str, db: &str) -> ServerResult<u64> {
        Ok(self.db(owner, db).await?.size())
    }

    async fn do_clear_db_backup(
        &self,
        owner: &str,
        db: &str,
        database: &mut Database,
    ) -> Result<(), ServerError> {
        let backup_file = db_backup_file(owner, db, &self.config);
        remove_file_if_exists(self.fs(), &backup_file)?;
        audit::remove(self.fs(), &db_backup_audit_dir(owner, db, &self.config))?;
        database.backup = 0;
        Ok(())
    }

    async fn do_clear_db(
        &self,
        owner: &str,
        db: &str,
        database: &Database,
    ) -> Result<(), ServerError> {
        let name = database.name();
        let db_path = Path::new(&self.config.data_dir)
            .join(owner)
            .join(db)
            .to_string_lossy()
            .to_string();
        let cleared = {
            let mut pool = self.pool.write().await;
            pool.get_mut(&name)
                .ok_or_else(|| db_not_found(owner, db))
                .and_then(|entry| {
                    UserDb::empty(&self.platform, &db_path, self.config.storage)
                        .map(|empty| std::mem::replace(entry, empty))
                })?
        };
        drop(cleared);

        if database.db_type != DbKind::Memory {
            remove_file_if_exists(self.fs(), &db_file(owner, db, &self.config))?;
            remove_file_if_exists(self.fs(), &db_file(owner, &format!(".{db}"), &self.config))?;
            let user_db = UserDb::new(
                &self.platform,
                &db_path,
                database.db_type,
                self.config.storage,
            )?;
            *self
                .pool
                .write()
                .await
                .get_mut(&name)
                .ok_or(db_not_found(owner, db))? = user_db;
        }

        Ok(())
    }

    pub(crate) async fn convert_db(
        &self,
        owner: &str,
        db: &str,
        db_type: DbKind,
        target_type: DbKind,
    ) -> ServerResult {
        let db_name = DbName::new(owner, db);
        let user_db = self.remove_db(owner, db).await?;
        let current_path = db_file(owner, db, &self.config);
        let path = current_path.to_string_lossy();

        if db_type == DbKind::Memory
            && let Err(e) = user_db.0.backup(&path)
        {
            self.pool.write().await.insert(db_name, user_db);
            return Err(e.into());
        }

        drop(user_db);

        let (user_db, result) =
            match UserDb::new(&self.platform, &path, target_type, self.config.storage) {
                Ok(user_db) if target_type == DbKind::Memory => {
                    (user_db, remove_file_if_exists(self.fs(), &current_path))
                }
                Ok(user_db) => (user_db, Ok(())),
                Err(e) => (
                    UserDb::new(&self.platform, &path, db_type, self.config.storage)?,
                    Err(e),
                ),
            };
        self.pool.write().await.insert(db_name, user_db);
        result?;
        self.stamp(owner, db).await
    }

    pub(crate) async fn copy_db(
        &self,
        owner: &str,
        db: &str,
        new_owner: &str,
        new_db: &str,
    ) -> ServerResult {
        validate_db_name(new_owner, new_db)?;
        let target_file = db_file(new_owner, new_db, &self.config);

        if self
            .fs()
            .exists(&target_file)
            .map_err(|e| ServerError::new(ErrorCode::DbInvalid.into(), &e.to_string()))?
        {
            return Err(ErrorCode::DbExists.into());
        }

        self.fs()
            .create_dir_all(Path::new(&self.config.data_dir).join(new_owner))?;

        let target_db = DbName::new(new_owner, new_db);
        let user_db = self.db(owner, db).await?;
        let cloned_db = user_db.0.copy(target_file.to_string_lossy().as_ref())?;

        audit::sync(
            self.fs(),
            &db_audit_dir(owner, db, &self.config),
            &db_audit_dir(new_owner, new_db, &self.config),
        )?;

        self.pool
            .write()
            .await
            .insert(target_db, UserDb(Arc::new(cloned_db), user_db.1));

        self.stamp(new_owner, new_db).await
    }

    pub(crate) async fn delete_db(&self, owner: &str, db: &str) -> ServerResult {
        self.remove_db(owner, db).await?;
        let fs = self.fs();
        remove_file_if_exists(fs, &db_file(owner, db, &self.config))?;
        remove_file_if_exists(fs, &db_file(owner, &format!(".{db}"), &self.config))?;
        remove_file_if_exists(fs, &db_backup_file(owner, db, &self.config))?;
        remove_file_if_exists(fs, &db_swap_file(owner, db, &self.config))?;
        remove_file_if_exists(fs, &swap_marker(&db_swap_file(owner, db, &self.config)))?;
        audit::remove(fs, &db_backup_audit_dir(owner, db, &self.config))?;
        audit::remove_legacy(fs, &db_backup_audit_legacy_file(owner, db, &self.config))?;
        audit::remove(fs, &db_audit_dir(owner, db, &self.config))?;
        audit::remove_legacy(fs, &db_audit_legacy_file(owner, db, &self.config))
    }

    pub(crate) async fn exec(
        &self,
        owner: &str,
        db: &str,
        queries: Queries,
    ) -> ServerResult<Vec<QueryResult>> {
        self.db(owner, db).await?.exec(queries)
    }

    pub(crate) async fn exec_mut(
        &self,
        owner: &str,
        db: &str,
        username: &str,
        queries: Queries,
    ) -> ServerResult<Vec<QueryResult>> {
        let (r, audit) = self.db(owner, db).await?.exec_mut(
            queries,
            username,
            now_secs(self.platform.clock()),
            self.index,
        )?;

        if !audit.is_empty()
            && let Err(e) = audit::append(self.fs(), &db_audit_dir(owner, db, &self.config), &audit)
        {
            crate::warn!(
                "Failed to write the audit of '{owner}/{db}', {} entries lost: {}",
                audit.len(),
                e.description
            );
        }

        Ok(r)
    }

    pub(crate) async fn optimize_db(&self, owner: &str, db: &str) -> ServerResult {
        let user_db = self.db(owner, db).await?;
        user_db.optimize_storage()?;
        self.stamp(owner, db).await
    }

    pub(crate) async fn remove_db(&self, owner: &str, db: &str) -> ServerResult<UserDb<P>> {
        self.pool
            .write()
            .await
            .remove(&DbName::new(owner, db))
            .ok_or(ServerError::new(
                StatusCode::NOT_FOUND,
                &format!("db not found - cannot remove '{owner}/{db}'"),
            ))
    }

    pub(crate) async fn remove_user_dbs(&self, username: &str, dbs: &[DbName]) -> ServerResult {
        for db in dbs {
            self.pool.write().await.remove(db);
        }

        let user_dir = Path::new(&self.config.data_dir).join(username);
        if self.fs().exists(&user_dir)? {
            self.fs().remove_dir_all(&user_dir)?;
        }

        Ok(())
    }

    pub(crate) async fn rename_db(
        &self,
        owner: &str,
        db: &str,
        new_owner: &str,
        new_db: &str,
    ) -> ServerResult {
        validate_db_name(new_owner, new_db)?;
        let target_name = db_file(new_owner, new_db, &self.config);

        if self
            .fs()
            .exists(&target_name)
            .map_err(|e| ServerError::new(ErrorCode::DbInvalid.into(), &e.to_string()))?
        {
            return Err(ErrorCode::DbExists.into());
        }

        if new_owner != owner {
            self.fs()
                .create_dir_all(Path::new(&self.config.data_dir).join(new_owner))
                .map_err(|error| {
                    if error.source_as::<std::io::Error>().is_some_and(|source| {
                        matches!(
                            source.kind(),
                            std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::NotADirectory
                        )
                    }) {
                        ServerError::new(ErrorCode::DbInvalid.into(), &error.to_string())
                    } else {
                        error.into()
                    }
                })?;
        }

        let source_db = DbName::new(owner, db);
        let target_db = DbName::new(new_owner, new_db);

        let user_db = self.remove_db(owner, db).await?;

        match self
            .do_rename(target_name, &user_db, owner, db, new_owner, new_db)
            .await
        {
            Ok(_) => {
                self.pool.write().await.insert(target_db, user_db);
                self.stamp(new_owner, new_db).await
            }
            Err(e) => {
                self.pool.write().await.insert(source_db, user_db);
                Err(e)
            }
        }
    }

    async fn do_rename(
        &self,
        target_name: PathBuf,
        user_db: &UserDb<P>,
        owner: &str,
        db: &str,
        new_owner: &str,
        new_db: &str,
    ) -> Result<(), ServerError> {
        user_db
            .rename(target_name.to_string_lossy().as_ref())
            .map_err(|mut e| {
                e.status = ErrorCode::DbInvalid.into();
                e
            })?;
        let backup_path = db_backup_file(owner, db, &self.config);
        if self.fs().exists(&backup_path)? {
            let new_backup_path = db_backup_file(new_owner, new_db, &self.config);
            let backups_dir = db_backup_dir(new_owner, &self.config);
            self.fs().create_dir_all(backups_dir)?;
            self.fs().rename(backup_path, new_backup_path)?;
        }
        audit::rename(
            self.fs(),
            &db_backup_audit_dir(owner, db, &self.config),
            &db_backup_audit_dir(new_owner, new_db, &self.config),
        )?;
        audit::rename(
            self.fs(),
            &db_audit_dir(owner, db, &self.config),
            &db_audit_dir(new_owner, new_db, &self.config),
        )
    }

    pub(crate) async fn restore_db(&self, owner: &str, db: &str, db_type: DbKind) -> ServerResult {
        self.finish_db_swap(owner, db)?;
        let backup_path = db_backup_file(owner, db, &self.config);

        if !self.fs().exists(&backup_path)? {
            return Err(ServerError::new(StatusCode::NOT_FOUND, "backup not found"));
        }

        self.migrate_audit(owner, db)?;
        self.remove_db(owner, db).await?;

        let db_name = DbName::new(owner, db);
        let current_path = db_file(owner, db, &self.config);
        self.fs().copy(&backup_path, &current_path)?;
        let user_db = UserDb::new(
            &self.platform,
            current_path.to_string_lossy().as_ref(),
            db_type,
            self.config.storage,
        )?;
        if db_type == DbKind::Memory {
            remove_file_if_exists(self.fs(), &current_path)?;
        }
        self.pool.write().await.insert(db_name, user_db);
        self.restore_audit_from_backup(owner, db)?;
        self.stamp(owner, db).await
    }

    pub(crate) async fn resync_db(
        &self,
        owner: &str,
        db: &str,
        db_type: DbKind,
        install_dir: &Path,
        config: &Config,
    ) -> ServerResult {
        let fs = self.fs();
        let data_dir = Path::new(&config.data_dir);
        let installed = |path: &Path| install_dir.join(path.strip_prefix(data_dir).unwrap_or(path));
        let db_dst = db_file(owner, db, config);
        let db_src = installed(&db_dst);
        let has_main = fs.exists(&db_src)?;

        if !has_main && db_type != DbKind::Memory {
            return Err(ServerError::from(format!(
                "resync_db: snapshot missing main DB file for {owner}/{db}"
            )));
        }

        self.pool.write().await.remove(&DbName::new(owner, db));
        self.finish_db_swap(owner, db)?;
        let temp = db_swap_dir(owner, config).join(format!("{db}.resync"));
        fs.create_dir_all(db_swap_dir(owner, config))?;

        let backup = db_backup_file(owner, db, config);
        let backup_src = installed(&backup);
        if fs
            .metadata(&backup_src)
            .is_ok_and(|m| m.file_type.is_file())
        {
            copy_durable(fs, &backup_src, &backup, &temp)?;
        } else {
            remove_file_durable(fs, &backup)?;
        }

        for dst_path in [
            db_audit_legacy_file(owner, db, config),
            db_backup_audit_legacy_file(owner, db, config),
        ] {
            let src_path = installed(&dst_path);
            if fs.metadata(&src_path).is_ok_and(|m| m.file_type.is_file()) {
                dst_path
                    .parent()
                    .map(|parent| fs.create_dir_all(parent))
                    .transpose()?;
                fs.copy(&src_path, &dst_path)?;
            } else {
                remove_file_if_exists(fs, &dst_path)?;
            }
        }

        for dst_path in [
            db_audit_dir(owner, db, config),
            db_backup_audit_dir(owner, db, config),
        ] {
            audit::sync(fs, &installed(&dst_path), &dst_path)?;
        }

        remove_file_durable(fs, &db_file(owner, &format!(".{db}"), config))?;
        if has_main {
            copy_durable(fs, &db_src, &db_dst, &temp)?;
        } else {
            remove_file_durable(fs, &db_dst)?;
        }

        self.migrate_audit(owner, db)?;

        let db_name = DbName::new(owner, db);
        let user_db = UserDb::new(
            &self.platform,
            db_dst.to_string_lossy().as_ref(),
            db_type,
            self.config.storage,
        )?;
        if db_type == DbKind::Memory {
            remove_file_if_exists(fs, &db_dst)?;
        }
        self.pool.write().await.insert(db_name, user_db);
        Ok(())
    }

    pub(crate) async fn rollback_db(
        &self,
        owner: &str,
        db: &str,
        db_type: DbKind,
    ) -> ServerResult<u64> {
        self.finish_db_swap(owner, db)?;
        let backup_path = db_backup_file(owner, db, &self.config);

        if !self.fs().exists(&backup_path)? {
            return Err(ServerError::new(StatusCode::NOT_FOUND, "backup not found"));
        }

        self.migrate_audit(owner, db)?;
        let db_name = DbName::new(owner, db);
        self.remove_db(owner, db).await?;

        let current_path = db_file(owner, db, &self.config);

        if db_type == DbKind::Memory {
            // For memory DBs: copy backup to main file, load it, then consume the main file.
            // The backup (.bak) is preserved so the DB can be rolled back again.
            self.fs().copy(&backup_path, &current_path)?;
            let user_db = UserDb::new(
                &self.platform,
                current_path.to_string_lossy().as_ref(),
                db_type,
                self.config.storage,
            )?;
            remove_file_if_exists(self.fs(), &current_path)?;
            self.pool.write().await.insert(db_name, user_db);
            self.restore_audit_from_backup(owner, db)?;
        } else {
            let swapped = self.swap_db_with_backup(owner, db);

            if let Err(e) = &swapped {
                crate::warn!("Rollback of '{owner}/{db}' failed: {}", e.description);

                if let Err(e) = self.finish_db_swap(owner, db) {
                    crate::warn!(
                        "Rollback of '{owner}/{db}' could not be recovered: {}",
                        e.description
                    );
                }
            }

            if self.fs().exists(&current_path)? {
                let user_db = UserDb::new(
                    &self.platform,
                    current_path.to_string_lossy().as_ref(),
                    db_type,
                    self.config.storage,
                )?;
                self.pool.write().await.insert(db_name, user_db);
            }
            swapped?;
            self.swap_audit_with_backup(owner, db)?;
        }

        self.stamp(owner, db).await?;
        unix_secs(self.platform.clock())
    }

    fn restore_audit_from_backup(&self, owner: &str, db: &str) -> ServerResult {
        audit::sync(
            self.fs(),
            &db_backup_audit_dir(owner, db, &self.config),
            &db_audit_dir(owner, db, &self.config),
        )
    }

    /// Exchanges the database file and its backup, see [`swap_entries`].
    fn swap_db_with_backup(&self, owner: &str, db: &str) -> ServerResult {
        swap_entries(
            self.fs(),
            &db_file(owner, db, &self.config),
            &db_backup_file(owner, db, &self.config),
            &db_swap_file(owner, db, &self.config),
        )
    }

    /// Completes or undoes a [`Self::swap_db_with_backup`] that stopped midway.
    fn finish_db_swap(&self, owner: &str, db: &str) -> ServerResult {
        finish_swap_entries(
            self.fs(),
            &db_file(owner, db, &self.config),
            &db_backup_file(owner, db, &self.config),
            &db_swap_file(owner, db, &self.config),
        )
    }

    fn swap_audit_with_backup(&self, owner: &str, db: &str) -> ServerResult {
        audit::swap(
            self.fs(),
            &db_audit_dir(owner, db, &self.config),
            &db_backup_audit_dir(owner, db, &self.config),
            &db_audit_swap_dir(owner, db, &self.config),
        )
    }

    fn finish_audit_swap(&self, owner: &str, db: &str) -> ServerResult {
        audit::finish_swap(
            self.fs(),
            &db_audit_dir(owner, db, &self.config),
            &db_backup_audit_dir(owner, db, &self.config),
            &db_audit_swap_dir(owner, db, &self.config),
        )
    }
}

fn db_not_found(owner: &str, db: &str) -> ServerError {
    ServerError::new(
        StatusCode::NOT_FOUND,
        &format!("db not found: {owner}/{db}"),
    )
}

const AUDIT_DIR: &str = "audit";
const BACKUP_DIR: &str = "backups";

pub(crate) fn db_backup_file(owner: &str, db: &str, config: &Config) -> PathBuf {
    db_backup_dir(owner, config).join(format!("{db}.bak"))
}

fn db_backup_dir(owner: &str, config: &Config) -> PathBuf {
    Path::new(&config.data_dir).join(owner).join(BACKUP_DIR)
}

/// Holds the files of a rollback in progress, never a name derived from a db name.
fn db_swap_dir(owner: &str, config: &Config) -> PathBuf {
    db_backup_dir(owner, config).join(".swap")
}

fn db_swap_file(owner: &str, db: &str, config: &Config) -> PathBuf {
    db_swap_dir(owner, config).join(format!("{db}.bak"))
}

fn db_audit_swap_dir(owner: &str, db: &str, config: &Config) -> PathBuf {
    db_swap_dir(owner, config).join(format!("{db}.audit"))
}

pub(crate) fn db_backup_audit_dir(owner: &str, db: &str, config: &Config) -> PathBuf {
    db_backup_dir(owner, config).join(format!("{db}.audit"))
}

fn db_backup_audit_legacy_file(owner: &str, db: &str, config: &Config) -> PathBuf {
    db_backup_dir(owner, config).join(format!("{db}.log"))
}

pub(crate) fn db_audit_dir(owner: &str, db: &str, config: &Config) -> PathBuf {
    Path::new(&config.data_dir)
        .join(owner)
        .join(AUDIT_DIR)
        .join(db)
}

fn db_audit_legacy_file(owner: &str, db: &str, config: &Config) -> PathBuf {
    Path::new(&config.data_dir)
        .join(owner)
        .join(AUDIT_DIR)
        .join(format!("{db}.log"))
}

fn validate_db_name(owner: &str, db: &str) -> ServerResult {
    if is_own_file_name(owner, &RESERVED_USERNAMES)
        && is_own_file_name(db, &[AUDIT_DIR, BACKUP_DIR])
    {
        Ok(())
    } else {
        Err(ServerError::new(
            ErrorCode::DbInvalid.into(),
            &format!(
                "{}: '{}/{}' must not start with '.', contain '/', '\\', ':' or NUL, or be a server file name",
                ErrorCode::DbInvalid.as_str(),
                owner.escape_default(),
                db.escape_default()
            ),
        ))
    }
}

pub(crate) fn db_file(owner: &str, db: &str, config: &Config) -> PathBuf {
    Path::new(&config.data_dir).join(owner).join(db)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_config;
    use crate::utilities::swap_marker;
    use agdb::QueryBuilder;
    use agdb_api::config_impl::ConfigImpl;
    use agplatform::TestFs;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use agplatform::test_platform::test_platform;
    use std::io::ErrorKind as Kind;
    use std::time::Duration;
    use std::time::UNIX_EPOCH;

    fn data_dir() -> &'static Path {
        Path::new("/data")
    }

    fn config(data_dir: &Path) -> Config {
        Arc::new(ConfigImpl {
            data_dir: data_dir.to_string_lossy().to_string(),
            ..default_config()
        })
    }

    fn fake() -> DbPool<TestPlatform> {
        DbPool {
            pool: Arc::new(RwLock::new(HashMap::new())),
            config: config(data_dir()),
            platform: Arc::new(test_platform()),
            index: 0,
        }
    }

    fn fs(pool: &DbPool<TestPlatform>) -> &TestFs {
        &pool.platform.fs
    }

    fn put(fs: &TestFs, path: &Path, data: &str) {
        fs.create_dir_all(path.parent().unwrap()).unwrap();
        fs.write(path, data).unwrap();
    }

    /// The bytes of a database file with `nodes` nodes.
    fn db_bytes(nodes: u64) -> Vec<u8> {
        let platform = Arc::new(test_platform());
        let db = UserDb::new(
            &platform,
            "/db",
            DbKind::Memory,
            agdb::StorageConfig::default(),
        )
        .unwrap();
        db.0.exec_mut(QueryBuilder::insert().nodes().count(nodes).query())
            .unwrap();
        db.0.backup("/db").unwrap();
        platform.fs.read("/db").unwrap()
    }

    fn put_db(fs: &TestFs, path: &Path, nodes: u64) -> Vec<u8> {
        let bytes = db_bytes(nodes);
        fs.create_dir_all(path.parent().unwrap()).unwrap();
        fs.write(path, &bytes).unwrap();
        bytes
    }

    fn insert_node() -> Queries {
        Queries(vec![QueryBuilder::insert().nodes().count(1).query().into()])
    }

    fn count_nodes() -> Queries {
        Queries(vec![QueryBuilder::select().node_count().query().into()])
    }

    async fn server_db() -> ServerDb<TestPlatform> {
        crate::password::init(None);
        let server_config = config(data_dir());
        crate::server_db::new(
            Arc::new(test_platform()),
            &server_config,
            tokio::sync::broadcast::channel(1).0.subscribe(),
        )
        .await
        .unwrap()
    }

    async fn add_record(server_db: &ServerDb<TestPlatform>, db: &str, db_type: DbKind) {
        let owner = server_db.find_user_id("admin").await.unwrap().unwrap();
        server_db
            .insert_db(
                owner,
                Database {
                    db_id: None,
                    db: db.to_string(),
                    owner: "admin".to_string(),
                    db_type,
                    backup: 0,
                    created: 0,
                },
            )
            .await
            .unwrap();
    }

    fn test_pool() -> DbPool<TestPlatform> {
        DbPool {
            pool: Arc::new(RwLock::new(HashMap::new())),
            config: config(data_dir()),
            platform: Arc::new(test_platform()),
            index: 0,
        }
    }

    async fn count(pool: &DbPool<TestPlatform>, owner: &str, db: &str) -> i64 {
        pool.exec(owner, db, count_nodes()).await.unwrap()[0].result as i64
    }

    const ALL_OPS: [FsOp; 20] = [
        FsOp::Open,
        FsOp::Read,
        FsOp::Write,
        FsOp::Flush,
        FsOp::Seek,
        FsOp::SetLen,
        FsOp::SyncAll,
        FsOp::Lock,
        FsOp::Metadata,
        FsOp::ReadDir,
        FsOp::ReadDirEntry,
        FsOp::CreateDir,
        FsOp::Remove,
        FsOp::Rename,
        FsOp::SyncDir,
        FsOp::SetTimes,
        FsOp::SyncData,
        FsOp::CreateLink,
        FsOp::SetPermissions,
        FsOp::ReadLink,
    ];

    /// Runs `$body` on a fresh seeded pool with every file system operation
    /// failing from its n-th call on, asserts that it passes without faults
    /// and returns the number of runs that failed.
    macro_rules! sweep {
        (at $at:expr; with $setup:block, |$pool:ident, $extra:ident| $body:expr) => {{
            let ($pool, $extra) = $setup;
            assert!($body.is_ok());

            let mut failed = 0;
            for op in ALL_OPS {
                for before in 0..30 {
                    let ($pool, $extra) = $setup;
                    fs(&$pool).set_io_errors(
                        op,
                        $at,
                        (0..before).map(|_| None).chain([Some(Kind::Other)]),
                    );
                    if $body.is_err() {
                        failed += 1;
                    }
                }
            }
            failed
        }};
        (at $at:expr; $setup:expr, |$pool:ident, $extra:ident| $body:expr) => {
            sweep!(at $at; with { $setup().await }, |$pool, $extra| $body)
        };
        (with $setup:block, |$pool:ident, $extra:ident| $body:expr) => {
            sweep!(at ""; with $setup, |$pool, $extra| $body)
        };
        ($setup:expr, |$pool:ident, $extra:ident| $body:expr) => {
            sweep!(at ""; with { $setup().await }, |$pool, $extra| $body)
        };
    }

    /// A pool with the db `alice/db` of the given kind, its audit, a backup
    /// with an audit, and a backup of `alice/db2`.
    async fn seeded(kind: DbKind) -> (DbPool<TestPlatform>, ()) {
        let pool = test_pool();
        fs(&pool)
            .create_dir_all(data_dir().join("alice").join("backups"))
            .unwrap();
        fs(&pool).create_dir_all(data_dir().join("bob")).unwrap();
        pool.add_db("alice", "db", kind).await.unwrap();
        pool.exec_mut("alice", "db", "alice", insert_node())
            .await
            .unwrap();
        put_db(fs(&pool), &db_backup_file("alice", "db", &pool.config), 2);
        put_db(fs(&pool), &db_backup_file("alice", "db2", &pool.config), 2);
        audit::sync(
            fs(&pool),
            &db_audit_dir("alice", "db", &pool.config),
            &db_backup_audit_dir("alice", "db", &pool.config),
        )
        .unwrap();
        (pool, ())
    }

    async fn seeded_file() -> (DbPool<TestPlatform>, ()) {
        seeded(DbKind::File).await
    }

    async fn seeded_installed() -> (DbPool<TestPlatform>, ()) {
        let seeded = seeded(DbKind::File).await;
        let pool = &seeded.0;
        let install = Path::new("/install");
        let relative =
            |path: PathBuf| install.join(path.strip_prefix(&pool.config.data_dir).unwrap());
        put_db(fs(pool), &relative(db_file("alice", "db", &pool.config)), 1);
        put_db(
            fs(pool),
            &relative(db_backup_file("alice", "db", &pool.config)),
            2,
        );
        put(
            fs(pool),
            &relative(db_audit_legacy_file("alice", "db", &pool.config)),
            "[]",
        );
        put(
            fs(pool),
            &relative(db_backup_audit_legacy_file("alice", "db", &pool.config)),
            "[]",
        );
        seeded
    }

    /// A pool for the db record `admin/db` with a backup, the records
    /// are shared as the creation of the server db is slow.
    fn records_pool() -> DbPool<TestPlatform> {
        let pool = test_pool();
        fs(&pool).create_dir_all(data_dir().join("admin")).unwrap();
        put_db(fs(&pool), &db_backup_file("admin", "db", &pool.config), 2);
        put(
            fs(&pool),
            &db_audit_legacy_file("admin", "db", &pool.config),
            "[]",
        );
        put(
            fs(&pool),
            &db_backup_audit_legacy_file("admin", "db", &pool.config),
            "[]",
        );
        pool
    }

    async fn seeded_memory() -> (DbPool<TestPlatform>, ()) {
        seeded(DbKind::Memory).await
    }

    mod db_name {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_should_set_owner_and_db() {
                let name = DbName::new("alice", "db");

                assert_eq!(name.owner, "alice");
                assert_eq!(name.db, "db");
            }
        }
    }

    mod new {
        use super::*;

        #[tokio::test]
        async fn new_should_create_the_data_dir() {
            let server_db = server_db().await;
            let platform = Arc::new(test_platform());

            new(platform.clone(), config(Path::new("/data")), &server_db)
                .await
                .unwrap();

            assert!(platform.fs.exists("/data").unwrap());
        }

        #[tokio::test]
        async fn new_create_dir_failure_should_fail() {
            let server_db = server_db().await;
            let platform = Arc::new(test_platform());
            platform
                .fs
                .set_io_error(FsOp::CreateDir, "/data", Kind::PermissionDenied);

            let result = new(platform, config(Path::new("/data")), &server_db).await;

            assert!(result.is_err());
        }

        #[tokio::test]
        async fn new_reload_failure_should_fail() {
            let server_db = server_db().await;
            add_record(&server_db, "db", DbKind::File).await;
            let platform = Arc::new(test_platform());
            platform
                .fs
                .set_io_error(FsOp::Metadata, "/data/admin", Kind::PermissionDenied);

            let result = new(platform, config(Path::new("/data")), &server_db).await;

            assert!(result.is_err());
        }
    }

    mod db_pool {
        use super::*;

        mod stamp {
            use super::*;

            #[tokio::test]
            async fn stamp_for_a_missing_database_should_fail_only_with_a_commit_index() {
                // GIVEN
                let pool = test_pool();

                // WHEN
                let unstamped = pool.stamp("alice", "missing").await;
                let stamped = pool.at(7).stamp("alice", "missing").await;

                // THEN
                assert!(unstamped.is_ok());
                assert_eq!(stamped.unwrap_err().status, StatusCode::NOT_FOUND);
            }
        }

        mod reload {
            use super::*;

            #[tokio::test]
            async fn reload_should_open_the_dbs_of_the_server_db() {
                let server_db = server_db().await;
                let owner = server_db.find_user_id("admin").await.unwrap().unwrap();
                server_db
                    .insert_db(
                        owner,
                        Database {
                            db_id: None,
                            db: "db".to_string(),
                            owner: "admin".to_string(),
                            db_type: DbKind::File,
                            backup: 0,
                            created: 0,
                        },
                    )
                    .await
                    .unwrap();
                let pool = test_pool();

                pool.reload(&server_db).await.unwrap();

                assert_eq!(count(&pool, "admin", "db").await, 0);
                assert!(
                    fs(&pool)
                        .exists(data_dir().join("admin").join("db"))
                        .unwrap()
                );
            }

            #[tokio::test]
            async fn reload_memory_db_should_load_the_backup_and_consume_the_file() {
                let server_db = server_db().await;
                let owner = server_db.find_user_id("admin").await.unwrap().unwrap();
                server_db
                    .insert_db(
                        owner,
                        Database {
                            db_id: None,
                            db: "db".to_string(),
                            owner: "admin".to_string(),
                            db_type: DbKind::Memory,
                            backup: 0,
                            created: 0,
                        },
                    )
                    .await
                    .unwrap();
                let pool = test_pool();
                pool.add_db("admin", "db", DbKind::Memory).await.unwrap();
                pool.exec_mut("admin", "db", "admin", insert_node())
                    .await
                    .unwrap();
                pool.backup_db("admin", "db").await.unwrap();

                pool.reload(&server_db).await.unwrap();

                assert_eq!(count(&pool, "admin", "db").await, 1);
                assert!(
                    !fs(&pool)
                        .exists(data_dir().join("admin").join("db"))
                        .unwrap()
                );
            }

            #[tokio::test]
            async fn reload_memory_db_should_keep_the_stamp_of_its_backup() {
                // GIVEN
                let server_db = server_db().await;
                let owner = server_db.find_user_id("admin").await.unwrap().unwrap();
                server_db
                    .insert_db(
                        owner,
                        Database {
                            db_id: None,
                            db: "db".to_string(),
                            owner: "admin".to_string(),
                            db_type: DbKind::Memory,
                            backup: 0,
                            created: 0,
                        },
                    )
                    .await
                    .unwrap();
                let pool = test_pool();
                pool.at(1)
                    .add_db("admin", "db", DbKind::Memory)
                    .await
                    .unwrap();
                pool.at(2)
                    .exec_mut("admin", "db", "admin", insert_node())
                    .await
                    .unwrap();
                pool.at(3).backup_db("admin", "db").await.unwrap();

                // WHEN
                pool.reload(&server_db).await.unwrap();

                // THEN
                let stamp = pool.db_stamp(&DbName::new("admin", "db")).await.unwrap();
                assert_eq!(stamp, Some(3));
            }

            #[tokio::test]
            async fn reload_should_finish_an_interrupted_audit_swap() {
                let server_db = server_db().await;
                let owner = server_db.find_user_id("admin").await.unwrap().unwrap();
                server_db
                    .insert_db(
                        owner,
                        Database {
                            db_id: None,
                            db: "db".to_string(),
                            owner: "admin".to_string(),
                            db_type: DbKind::Memory,
                            backup: 0,
                            created: 0,
                        },
                    )
                    .await
                    .unwrap();
                let pool = test_pool();
                let swap = db_audit_swap_dir("admin", "db", &pool.config);
                let backup_audit = db_backup_audit_dir("admin", "db", &pool.config);
                fs(&pool).create_dir_all(&swap).unwrap();
                fs(&pool).create_dir_all(&backup_audit).unwrap();
                fs(&pool).write(swap.join("2020-01-01.log"), "").unwrap();

                pool.reload(&server_db).await.unwrap();

                assert!(!fs(&pool).exists(swap).unwrap());
                assert!(
                    fs(&pool)
                        .exists(db_audit_dir("admin", "db", &pool.config))
                        .unwrap()
                );
            }

            #[tokio::test]
            async fn reload_should_keep_going_when_the_audit_swap_cannot_be_finished() {
                // GIVEN: a database whose audit swap leftover cannot be inspected
                let server_db = server_db().await;
                add_record(&server_db, "db", DbKind::Memory).await;
                let pool = fake();
                fs(&pool).set_io_error(
                    FsOp::Metadata,
                    swap_marker(&db_audit_swap_dir("admin", "db", &pool.config)),
                    Kind::PermissionDenied,
                );

                // WHEN
                pool.reload(&server_db).await.unwrap();

                // THEN: the database is still opened
                assert!(
                    pool.pool
                        .read()
                        .await
                        .contains_key(&DbName::new("admin", "db"))
                );
            }

            #[tokio::test]
            async fn reload_should_finish_an_interrupted_rollback_before_opening_the_db() {
                // GIVEN: a database and its backup, the rollback stopped after the first move
                let server_db = server_db().await;
                add_record(&server_db, "db", DbKind::File).await;
                let pool = test_pool();
                pool.add_db("admin", "db", DbKind::File).await.unwrap();
                pool.exec_mut("admin", "db", "bob", insert_node())
                    .await
                    .unwrap();
                pool.backup_db("admin", "db").await.unwrap();
                pool.exec_mut("admin", "db", "bob", insert_node())
                    .await
                    .unwrap();
                pool.clear().await;
                let current = db_file("admin", "db", &pool.config);
                let temp = db_swap_file("admin", "db", &pool.config);
                fs(&pool).create_dir_all(temp.parent().unwrap()).unwrap();
                fs(&pool).rename(&current, &temp).unwrap();
                fs(&pool).write(swap_marker(&temp), "").unwrap();

                // WHEN: the server starts
                pool.reload(&server_db).await.unwrap();

                // THEN: the database is the backup and the backup the database before
                assert_eq!(count(&pool, "admin", "db").await, 1);
                pool.rollback_db("admin", "db", DbKind::File).await.unwrap();
                assert_eq!(count(&pool, "admin", "db").await, 2);
            }

            #[tokio::test]
            async fn reload_unfinishable_db_swap_should_fail() {
                let server_db = server_db().await;
                add_record(&server_db, "db", DbKind::Memory).await;
                let pool = fake();
                fs(&pool).set_io_error(
                    FsOp::Metadata,
                    swap_marker(&db_swap_file("admin", "db", &pool.config)),
                    Kind::PermissionDenied,
                );

                let error = pool.reload(&server_db).await.unwrap_err();

                assert!(error.description.contains(".swapping"));
                assert!(pool.pool.read().await.is_empty());
            }

            #[tokio::test]
            async fn reload_file_failing_fs_should_fail_at_every_call() {
                let server_db = server_db().await;
                add_record(&server_db, "db", DbKind::File).await;

                let failed = sweep!(with { (records_pool(), server_db.clone()) }, |pool, server_db| pool.reload(&server_db).await);

                assert!(failed > 0);
            }

            #[tokio::test]
            async fn reload_memory_failing_fs_should_fail_at_every_call() {
                let server_db = server_db().await;
                add_record(&server_db, "db", DbKind::Memory).await;

                let failed = sweep!(with { (records_pool(), server_db.clone()) }, |pool, server_db| pool.reload(&server_db).await);

                assert!(failed > 0);
            }

            #[tokio::test]
            async fn reload_unreadable_records_should_fail() {
                let server_db = server_db().await;
                server_db
                    .db
                    .transaction_mut(|t| {
                        let junk = t
                            .exec_mut(
                                QueryBuilder::insert()
                                    .nodes()
                                    .values([[("junk", 1).into()]])
                                    .query(),
                            )
                            .unwrap()
                            .elements[0]
                            .id;
                        t.exec_mut(QueryBuilder::insert().edges().from("dbs").to(junk).query())
                    })
                    .unwrap();
                let pool = records_pool();

                pool.reload(&server_db).await.unwrap_err();
            }

            #[tokio::test]
            async fn reload_unopenable_file_should_fail() {
                let server_db = server_db().await;
                add_record(&server_db, "db", DbKind::File).await;
                let pool = records_pool();
                fs(&pool)
                    .create_dir_all(data_dir().join("admin").join("db"))
                    .unwrap();

                pool.reload(&server_db).await.unwrap_err();
            }
        }

        mod db {
            use super::*;

            #[tokio::test]
            async fn db_missing_should_be_not_found() {
                let pool = fake();

                let error = pool.db("alice", "db").await.err().unwrap();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
            }
        }

        mod add_db {
            use super::*;

            #[tokio::test]
            async fn add_db_should_create_the_owner_dir_and_register_the_db() {
                let pool = fake();

                let backup = pool.add_db("alice", "db", DbKind::Memory).await.unwrap();

                assert_eq!(backup, 0);
                assert!(fs(&pool).exists("/data/alice").unwrap());
                assert!(pool.db("alice", "db").await.is_ok());
            }

            #[tokio::test]
            async fn add_db_with_an_existing_backup_should_return_its_timestamp() {
                let pool = fake();
                pool.platform.clock.advance(Duration::from_secs(7));
                put(
                    fs(&pool),
                    &db_backup_file("alice", "db", &pool.config),
                    "backup",
                );

                let backup = pool.add_db("alice", "db", DbKind::Memory).await.unwrap();

                assert_eq!(backup, 7);
            }

            #[tokio::test]
            async fn add_db_create_dir_failure_should_fail() {
                let pool = fake();
                fs(&pool).set_io_error(FsOp::CreateDir, "/data/alice", Kind::PermissionDenied);

                let error = pool
                    .add_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap_err();

                assert_eq!(error.status, StatusCode::from(ErrorCode::StorageError));
                assert!(pool.db("alice", "db").await.is_err());
            }

            #[tokio::test]
            async fn add_db_with_a_nul_in_the_name_should_fail_as_invalid_on_every_node() {
                // GIVEN
                let pool = test_pool();

                // WHEN
                let db = pool
                    .add_db("alice", "a\0a", DbKind::File)
                    .await
                    .unwrap_err();
                let owner = pool.add_db("a\0a", "db", DbKind::File).await.unwrap_err();

                // THEN
                for error in [db, owner] {
                    assert_eq!(error.status, StatusCode::from(ErrorCode::DbInvalid));
                    assert!(error.is_deterministic());
                }
                assert!(pool.db("alice", "a\0a").await.is_err());
            }

            #[tokio::test]
            async fn add_db_with_a_name_outside_its_own_file_should_fail_as_invalid() {
                // GIVEN
                let pool = test_pool();
                let names = [
                    "",
                    ".",
                    "..",
                    "../x",
                    "../../agdb_server.agdb",
                    "/tmp/x",
                    "a/b",
                    "a\\b",
                    "C:x",
                    ".agcluster",
                ];

                for name in names {
                    // WHEN
                    let db = pool.add_db("alice", name, DbKind::File).await.unwrap_err();
                    let owner = pool.add_db(name, "db", DbKind::File).await.unwrap_err();

                    // THEN
                    for error in [db, owner] {
                        assert_eq!(
                            error.status,
                            StatusCode::from(ErrorCode::DbInvalid),
                            "{name}"
                        );
                        assert!(error.is_deterministic(), "{name}");
                    }
                }
                for (owner, db) in [
                    ("alice", "backups"),
                    ("alice", "Audit"),
                    ("agdb_server.agdb", "db"),
                    ("AGDB_SERVER.LOG", "db"),
                ] {
                    let error = pool.add_db(owner, db, DbKind::File).await.unwrap_err();
                    assert_eq!(
                        error.status,
                        StatusCode::from(ErrorCode::DbInvalid),
                        "{owner}/{db}"
                    );
                }
                assert!(
                    pool.add_db("alice", "a.b-c_d e", DbKind::File)
                        .await
                        .is_ok()
                );
            }

            #[tokio::test]
            async fn add_db_invalid_db_should_report_db_invalid() {
                let pool = test_pool();
                fs(&pool)
                    .create_dir_all(data_dir().join("alice").join("db"))
                    .unwrap();

                let error = pool.add_db("alice", "db", DbKind::File).await.unwrap_err();

                assert_eq!(error.status, StatusCode::from(ErrorCode::DbInvalid));
                assert!(error.description.starts_with(ErrorCode::DbInvalid.as_str()));
            }

            #[tokio::test]
            async fn add_db_backup_lookup_failure_should_fail() {
                let pool = fake();
                fs(&pool).set_io_error(
                    FsOp::Metadata,
                    "/data/alice/backups",
                    Kind::PermissionDenied,
                );

                pool.add_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap_err();
            }

            #[tokio::test]
            async fn add_db_unmigratable_audit_should_fail() {
                let pool = fake();
                put(
                    fs(&pool),
                    &db_audit_legacy_file("alice", "db", &pool.config),
                    "[]",
                );
                fs(&pool).set_io_error(FsOp::Rename, "", Kind::PermissionDenied);

                pool.add_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap_err();
            }

            #[tokio::test]
            async fn add_db_file_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_file, |pool, _e| pool
                        .at(7)
                        .add_db("alice", "db2", DbKind::File)
                        .await)
                        > 0
                );
            }

            #[tokio::test]
            async fn add_db_memory_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_memory, |pool, _e| pool
                        .add_db("alice", "db2", DbKind::Memory)
                        .await)
                        > 0
                );
            }

            #[tokio::test]
            async fn add_db_clock_before_the_epoch_should_fail() {
                let (pool, _) = seeded_file().await;
                pool.platform
                    .clock
                    .set_now(UNIX_EPOCH - Duration::from_secs(1));
                let r = pool.add_db("alice", "db2", DbKind::Memory).await;
                r.unwrap_err();
            }
        }

        mod audit {
            use super::*;

            #[tokio::test]
            async fn audit_should_return_the_entries_of_the_executed_queries() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();

                let audit = pool.audit("alice", "db").await.unwrap();

                assert_eq!(audit.0.len(), 1);
                assert_eq!(audit.0[0].username, "bob");
            }

            #[tokio::test]
            async fn audit_without_entries_should_be_empty() {
                let pool = fake();

                let audit = pool.audit("alice", "db").await.unwrap();

                assert!(audit.0.is_empty());
            }

            #[tokio::test]
            async fn audit_read_failure_should_fail() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();
                fs(&pool).set_io_error(FsOp::Open, "/data/alice/audit", Kind::PermissionDenied);

                pool.audit("alice", "db").await.unwrap_err();
            }

            #[tokio::test]
            async fn audit_failing_fs_should_fail_at_every_call() {
                assert!(sweep!(seeded_file, |pool, _e| pool.audit("alice", "db").await) > 0);
            }
        }

        mod audit_trim {
            use super::*;

            #[tokio::test]
            async fn audit_trim_should_trim_the_audit_and_its_backup() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                for dir in [
                    db_audit_dir("alice", "db", &pool.config),
                    db_backup_audit_dir("alice", "db", &pool.config),
                ] {
                    put(fs(&pool), &dir.join("2020-01-01.log"), "");
                    put(fs(&pool), &dir.join("2020-01-03.log"), "");
                }

                pool.audit_trim("alice", "db", 18_264).await.unwrap();

                for dir in [
                    db_audit_dir("alice", "db", &pool.config),
                    db_backup_audit_dir("alice", "db", &pool.config),
                ] {
                    assert!(!fs(&pool).exists(dir.join("2020-01-01.log")).unwrap());
                    assert!(fs(&pool).exists(dir.join("2020-01-03.log")).unwrap());
                }
            }

            #[tokio::test]
            async fn audit_trim_missing_db_should_be_not_found() {
                let pool = fake();

                let error = pool.audit_trim("alice", "db", 0).await.unwrap_err();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
            }

            #[tokio::test]
            async fn audit_trim_backup_failure_should_fail() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                let backup = db_backup_audit_dir("alice", "db", &pool.config);
                put(fs(&pool), &backup.join("2020-01-01.log"), "");
                fs(&pool).set_io_error(FsOp::Remove, &backup, Kind::PermissionDenied);

                pool.audit_trim("alice", "db", 18_264).await.unwrap_err();
            }

            #[tokio::test]
            async fn audit_trim_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_file, |pool, _e| pool
                        .audit_trim("alice", "db", 0)
                        .await)
                        > 0
                );
            }
        }

        mod backup_db {
            use super::*;

            #[tokio::test]
            async fn backup_db_should_write_the_backup_and_sync_the_audit() {
                let pool = test_pool();
                pool.platform.clock.advance(Duration::from_secs(7));
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();

                let backup = pool.backup_db("alice", "db").await.unwrap();

                assert_eq!(backup, 7);
                assert!(
                    fs(&pool)
                        .exists(db_backup_file("alice", "db", &pool.config))
                        .unwrap()
                );
                assert_eq!(
                    fs(&pool)
                        .read_dir(db_backup_audit_dir("alice", "db", &pool.config))
                        .unwrap()
                        .count(),
                    1
                );
            }

            #[tokio::test]
            async fn backup_db_twice_should_replace_the_backup() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                pool.backup_db("alice", "db").await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();

                pool.backup_db("alice", "db").await.unwrap();
                pool.restore_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap();

                assert_eq!(count(&pool, "alice", "db").await, 1);
            }

            #[tokio::test]
            async fn backup_db_missing_db_should_be_not_found() {
                let pool = fake();

                let error = pool.backup_db("alice", "db").await.unwrap_err();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
            }

            #[tokio::test]
            async fn backup_db_failing_to_remove_the_old_backup_should_fail_and_keep_it() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                let backup = db_backup_file("alice", "db", &pool.config);
                put(fs(&pool), &backup, "old");
                fs(&pool).set_io_error(FsOp::Remove, &backup, Kind::PermissionDenied);

                pool.backup_db("alice", "db").await.unwrap_err();

                assert_eq!(fs(&pool).read_to_string(&backup).unwrap(), "old");
            }

            #[tokio::test]
            async fn backup_db_create_dir_failure_should_fail() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                fs(&pool).set_io_error(FsOp::CreateDir, "/data/alice/backups", Kind::StorageFull);

                pool.backup_db("alice", "db").await.unwrap_err();
            }

            #[tokio::test]
            async fn backup_db_unwritable_backup_should_fail() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                fs(&pool)
                    .write(data_dir().join("alice").join("backups"), "")
                    .unwrap();

                pool.backup_db("alice", "db").await.unwrap_err();
            }

            #[tokio::test]
            async fn backup_db_failure_of_a_memory_db_should_keep_its_stamp() {
                // GIVEN
                let pool = test_pool();
                pool.at(1)
                    .add_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap();
                pool.at(2)
                    .exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();
                let backup = db_backup_file("alice", "db", &pool.config);
                fs(&pool).set_io_error(FsOp::Open, &backup, Kind::PermissionDenied);

                // WHEN
                let error = pool.at(3).backup_db("alice", "db").await.unwrap_err();

                // THEN
                assert!(
                    error.description.contains("simulated Open failure"),
                    "{error:?}"
                );
                let name = DbName::new("alice", "db");
                assert_eq!(pool.db_stamp(&name).await.unwrap(), Some(2));
                fs(&pool).clear_faults();
                pool.at(3).backup_db("alice", "db").await.unwrap();
                assert_eq!(pool.db_stamp(&name).await.unwrap(), Some(3));
            }

            #[tokio::test]
            async fn backup_db_audit_sync_failure_should_fail() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();
                let backup_audit = db_backup_audit_dir("alice", "db", &pool.config);
                fs(&pool)
                    .create_dir_all(backup_audit.parent().unwrap())
                    .unwrap();
                fs(&pool).write(&backup_audit, "").unwrap();

                pool.backup_db("alice", "db").await.unwrap_err();
            }

            #[tokio::test]
            async fn backup_db_unfinishable_leftover_should_fail() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                fs(&pool).set_io_error(
                    FsOp::Metadata,
                    swap_marker(&db_swap_file("alice", "db", &pool.config)),
                    Kind::PermissionDenied,
                );

                pool.backup_db("alice", "db").await.unwrap_err();
            }

            #[tokio::test]
            async fn backup_db_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_file, |pool, _e| pool
                        .at(7)
                        .backup_db("alice", "db")
                        .await)
                        > 0
                );
            }

            #[tokio::test]
            async fn backup_db_clock_before_the_epoch_should_fail() {
                let (pool, _) = seeded_file().await;
                pool.platform
                    .clock
                    .set_now(UNIX_EPOCH - Duration::from_secs(1));
                let r = pool.backup_db("alice", "db").await;
                r.unwrap_err();
            }

            #[tokio::test]
            async fn backup_db_unwritable_backup_should_fail_after_removing_the_old_backup() {
                let (pool, _) = seeded_file().await;
                let backup = db_backup_file("alice", "db", &pool.config);
                fs(&pool).set_io_error(FsOp::Open, &backup, Kind::PermissionDenied);

                pool.backup_db("alice", "db").await.unwrap_err();

                fs(&pool).clear_faults();
                assert!(!fs(&pool).exists(&backup).unwrap());
            }
        }

        mod do_clear_db {
            use super::*;

            #[tokio::test]
            async fn do_clear_db_when_the_pool_entry_is_removed_should_not_reinsert_it() {
                // GIVEN
                let pool = fake();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                let database = Database {
                    owner: "alice".into(),
                    db: "db".into(),
                    db_type: DbKind::File,
                    ..Database::default()
                };
                let name = database.name();
                let guard = pool.pool.write().await;
                let mut clear = std::pin::pin!(pool.do_clear_db("alice", "db", &database));
                let mut remove = std::pin::pin!(pool.pool.write());
                assert!(
                    std::future::poll_fn(|cx| std::task::Poll::Ready(clear.as_mut().poll(cx)))
                        .await
                        .is_pending()
                );
                assert!(
                    std::future::poll_fn(|cx| std::task::Poll::Ready(remove.as_mut().poll(cx)))
                        .await
                        .is_pending()
                );

                // WHEN
                drop(guard);
                assert!(
                    std::future::poll_fn(|cx| std::task::Poll::Ready(clear.as_mut().poll(cx)))
                        .await
                        .is_pending()
                );
                assert!(remove.await.remove(&name).is_some());

                // THEN
                let error = clear.await.unwrap_err();
                assert_eq!(error.status, db_not_found("alice", "db").status);
                assert!(pool.db("alice", "db").await.is_err());
            }
        }

        mod clear_db {
            use super::*;

            fn database(db_type: DbKind) -> Database {
                Database {
                    db_id: None,
                    db: "db".to_string(),
                    owner: "alice".to_string(),
                    db_type,
                    backup: 5,
                    created: 0,
                }
            }

            #[tokio::test]
            async fn clear_db_all_should_clear_db_audit_and_backup() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();
                pool.backup_db("alice", "db").await.unwrap();
                let mut database = database(DbKind::File);

                pool.clear_db("alice", "db", &mut database, DbResource::All)
                    .await
                    .unwrap();

                assert_eq!(count(&pool, "alice", "db").await, 0);
                assert!(pool.audit("alice", "db").await.unwrap().0.is_empty());
                assert!(
                    !fs(&pool)
                        .exists(db_backup_file("alice", "db", &pool.config))
                        .unwrap()
                );
                assert_eq!(database.backup, 0);
            }

            #[tokio::test]
            async fn clear_db_db_should_keep_the_audit_and_the_backup() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();
                pool.backup_db("alice", "db").await.unwrap();
                let mut database = database(DbKind::File);

                pool.clear_db("alice", "db", &mut database, DbResource::Db)
                    .await
                    .unwrap();

                assert_eq!(count(&pool, "alice", "db").await, 0);
                assert_eq!(pool.audit("alice", "db").await.unwrap().0.len(), 1);
                assert!(
                    fs(&pool)
                        .exists(db_backup_file("alice", "db", &pool.config))
                        .unwrap()
                );
                assert_eq!(database.backup, 5);
            }

            #[tokio::test]
            async fn clear_db_memory_db_should_leave_an_empty_memory_db() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();
                let mut database = database(DbKind::Memory);

                pool.clear_db("alice", "db", &mut database, DbResource::Db)
                    .await
                    .unwrap();

                assert_eq!(count(&pool, "alice", "db").await, 0);
                assert!(
                    !fs(&pool)
                        .exists(data_dir().join("alice").join("db"))
                        .unwrap()
                );
            }

            #[tokio::test]
            async fn clear_db_audit_should_keep_the_db() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();
                let mut database = database(DbKind::Memory);

                pool.clear_db("alice", "db", &mut database, DbResource::Audit)
                    .await
                    .unwrap();

                assert!(pool.audit("alice", "db").await.unwrap().0.is_empty());
                assert_eq!(database.backup, 5);
            }

            #[tokio::test]
            async fn clear_db_backup_should_remove_the_backup_and_its_audit() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                put(fs(&pool), &db_backup_file("alice", "db", &pool.config), "b");
                put(
                    fs(&pool),
                    &db_backup_audit_dir("alice", "db", &pool.config).join("2020-01-01.log"),
                    "",
                );
                let mut database = database(DbKind::Memory);

                pool.clear_db("alice", "db", &mut database, DbResource::Backup)
                    .await
                    .unwrap();

                assert!(
                    !fs(&pool)
                        .exists(db_backup_file("alice", "db", &pool.config))
                        .unwrap()
                );
                assert!(
                    !fs(&pool)
                        .exists(db_backup_audit_dir("alice", "db", &pool.config))
                        .unwrap()
                );
                assert_eq!(database.backup, 0);
            }

            #[tokio::test]
            async fn clear_db_backup_failure_should_fail_and_keep_the_backup_marker() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                let backup = db_backup_file("alice", "db", &pool.config);
                put(fs(&pool), &backup, "b");
                fs(&pool).set_io_error(FsOp::Remove, &backup, Kind::PermissionDenied);
                let mut database = database(DbKind::Memory);

                pool.clear_db("alice", "db", &mut database, DbResource::Backup)
                    .await
                    .unwrap_err();

                assert_eq!(database.backup, 5);
            }

            #[tokio::test]
            async fn clear_db_audit_failure_should_fail() {
                let pool = fake();
                let audit = db_audit_dir("alice", "db", &pool.config);
                put(fs(&pool), &audit.join("2020-01-01.log"), "");
                fs(&pool).set_io_error(FsOp::Remove, &audit, Kind::PermissionDenied);
                let mut database = database(DbKind::Memory);

                pool.clear_db("alice", "db", &mut database, DbResource::Audit)
                    .await
                    .unwrap_err();
            }

            #[tokio::test]
            async fn clear_db_missing_db_should_be_not_found() {
                let pool = fake();
                let mut database = database(DbKind::Memory);

                let error = pool
                    .clear_db("alice", "db", &mut database, DbResource::Db)
                    .await
                    .unwrap_err();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
            }

            #[tokio::test]
            async fn clear_db_all_file_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_file, |pool, _e| {
                        let mut database = database(DbKind::File);
                        pool.clear_db("alice", "db", &mut database, DbResource::All)
                            .await
                    }) > 0
                );
            }

            #[tokio::test]
            async fn clear_db_all_memory_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_memory, |pool, _e| {
                        let mut database = database(DbKind::Memory);
                        pool.clear_db("alice", "db", &mut database, DbResource::All)
                            .await
                    }) > 0
                );
            }

            #[tokio::test]
            async fn clear_db_db_file_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_file, |pool, _e| {
                        let mut database = database(DbKind::File);
                        pool.clear_db("alice", "db", &mut database, DbResource::Db)
                            .await
                    }) > 0
                );
            }

            #[tokio::test]
            async fn clear_db_db_memory_failing_fs_should_not_fail() {
                assert_eq!(
                    sweep!(seeded_memory, |pool, _e| {
                        let mut database = database(DbKind::Memory);
                        pool.clear_db("alice", "db", &mut database, DbResource::Db)
                            .await
                    }),
                    0
                );
            }

            #[tokio::test]
            async fn clear_db_audit_file_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_file, |pool, _e| {
                        let mut database = database(DbKind::File);
                        pool.clear_db("alice", "db", &mut database, DbResource::Audit)
                            .await
                    }) > 0
                );
            }

            #[tokio::test]
            async fn clear_db_audit_memory_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_memory, |pool, _e| {
                        let mut database = database(DbKind::Memory);
                        pool.clear_db("alice", "db", &mut database, DbResource::Audit)
                            .await
                    }) > 0
                );
            }

            #[tokio::test]
            async fn clear_db_backup_file_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_file, |pool, _e| {
                        let mut database = database(DbKind::File);
                        pool.clear_db("alice", "db", &mut database, DbResource::Backup)
                            .await
                    }) > 0
                );
            }

            #[tokio::test]
            async fn clear_db_backup_memory_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_memory, |pool, _e| {
                        let mut database = database(DbKind::Memory);
                        pool.clear_db("alice", "db", &mut database, DbResource::Backup)
                            .await
                    }) > 0
                );
            }

            #[tokio::test]
            async fn clear_db_db_memory_should_not_open_the_file() {
                let (pool, _) = seeded_memory().await;
                fs(&pool).set_io_error(
                    FsOp::Open,
                    db_file("alice", "db", &pool.config),
                    Kind::PermissionDenied,
                );
                let mut database = database(DbKind::Memory);

                pool.clear_db("alice", "db", &mut database, DbResource::Db)
                    .await
                    .unwrap();

                assert_eq!(count(&pool, "alice", "db").await, 0);
            }

            #[tokio::test]
            async fn clear_db_db_unopenable_file_should_fail() {
                let (pool, _) = seeded_file().await;
                fs(&pool).set_io_error(
                    FsOp::Open,
                    db_file("alice", "db", &pool.config),
                    Kind::PermissionDenied,
                );
                let mut database = database(DbKind::File);
                let r = pool
                    .clear_db("alice", "db", &mut database, DbResource::Db)
                    .await;
                r.unwrap_err();
            }
        }

        mod db_stamp {
            use super::*;

            fn database(owner: &str, db: &str, db_type: DbKind) -> Database {
                Database {
                    db_id: None,
                    db: db.to_string(),
                    owner: owner.to_string(),
                    db_type,
                    backup: 1,
                    created: 0,
                }
            }

            async fn stamp(pool: &DbPool<TestPlatform>, owner: &str, db: &str) -> u64 {
                pool.db_stamp(&DbName::new(owner, db))
                    .await
                    .unwrap()
                    .unwrap_or_default()
            }

            #[tokio::test]
            async fn db_stamp_of_a_missing_db_should_be_zero() {
                // GIVEN
                let pool = fake();

                // WHEN
                let stamp = stamp(&pool, "alice", "db").await;

                // THEN
                assert_eq!(stamp, 0);
            }

            #[tokio::test]
            async fn db_stamp_of_a_local_write_should_be_kept() {
                // GIVEN
                let (pool, ()) = seeded_file().await;
                pool.at(3).backup_db("alice", "db").await.unwrap();

                // WHEN
                pool.exec_mut("alice", "db", "alice", insert_node())
                    .await
                    .unwrap();
                pool.optimize_db("alice", "db").await.unwrap();

                // THEN
                assert_eq!(stamp(&pool, "alice", "db").await, 3);
            }

            #[tokio::test]
            async fn db_stamp_of_a_failed_exec_should_be_kept() {
                // GIVEN
                let (pool, ()) = seeded_file().await;
                pool.at(3).backup_db("alice", "db").await.unwrap();
                let failing = Queries(vec![
                    QueryBuilder::insert().nodes().count(1).query().into(),
                    QueryBuilder::insert().aliases("a").ids(1000).query().into(),
                ]);

                // WHEN
                let result = pool.at(4).exec_mut("alice", "db", "alice", failing).await;

                // THEN
                assert!(result.is_err());
                assert_eq!(stamp(&pool, "alice", "db").await, 3);
            }

            #[tokio::test]
            async fn db_stamp_after_every_operation_should_be_its_index() {
                for kind in [DbKind::File, DbKind::Mapped, DbKind::Memory] {
                    // GIVEN
                    let (pool, ()) = seeded(kind).await;
                    let other = if kind == DbKind::File {
                        DbKind::Mapped
                    } else {
                        DbKind::File
                    };
                    let mut alice = database("alice", "db", kind);

                    // WHEN
                    pool.at(1)
                        .exec_mut("alice", "db", "alice", insert_node())
                        .await
                        .unwrap();
                    assert_eq!(stamp(&pool, "alice", "db").await, 1, "{kind:?} exec_mut");
                    pool.at(2).audit_trim("alice", "db", 0).await.unwrap();
                    assert_eq!(stamp(&pool, "alice", "db").await, 2, "{kind:?} audit_trim");
                    pool.at(3).backup_db("alice", "db").await.unwrap();
                    assert_eq!(stamp(&pool, "alice", "db").await, 3, "{kind:?} backup_db");
                    pool.at(4)
                        .clear_db("alice", "db", &mut alice, DbResource::Audit)
                        .await
                        .unwrap();
                    assert_eq!(stamp(&pool, "alice", "db").await, 4, "{kind:?} clear_db");
                    pool.at(5)
                        .convert_db("alice", "db", kind, other)
                        .await
                        .unwrap();
                    assert_eq!(stamp(&pool, "alice", "db").await, 5, "{kind:?} convert_db");
                    pool.at(6).optimize_db("alice", "db").await.unwrap();
                    assert_eq!(stamp(&pool, "alice", "db").await, 6, "{kind:?} optimize_db");
                    pool.at(7).restore_db("alice", "db", other).await.unwrap();
                    assert_eq!(stamp(&pool, "alice", "db").await, 7, "{kind:?} restore_db");
                    pool.at(8).rollback_db("alice", "db", other).await.unwrap();
                    assert_eq!(stamp(&pool, "alice", "db").await, 8, "{kind:?} rollback_db");
                    pool.at(9)
                        .copy_db("alice", "db", "bob", "copy")
                        .await
                        .unwrap();
                    assert_eq!(stamp(&pool, "bob", "copy").await, 9, "{kind:?} copy_db");
                    assert_eq!(
                        stamp(&pool, "alice", "db").await,
                        8,
                        "{kind:?} copy_db source"
                    );
                    pool.at(10)
                        .rename_db("alice", "db", "bob", "renamed")
                        .await
                        .unwrap();
                    assert_eq!(
                        stamp(&pool, "bob", "renamed").await,
                        10,
                        "{kind:?} rename_db"
                    );
                    assert_eq!(
                        stamp(&pool, "alice", "db").await,
                        0,
                        "{kind:?} rename_db source"
                    );
                    pool.at(11).add_db("alice", "new", kind).await.unwrap();
                    assert_eq!(stamp(&pool, "alice", "new").await, 11, "{kind:?} add_db");
                    let mut renamed = database("bob", "renamed", other);
                    pool.at(12)
                        .clear_db("bob", "renamed", &mut renamed, DbResource::All)
                        .await
                        .unwrap();

                    // THEN
                    assert_eq!(
                        stamp(&pool, "bob", "renamed").await,
                        12,
                        "{kind:?} clear_db all"
                    );
                }
            }
        }

        mod db_size {
            use super::*;

            #[tokio::test]
            async fn db_size_should_report_the_size_of_the_db() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();

                assert!(pool.db_size("alice", "db").await.unwrap() > 0);
            }

            #[tokio::test]
            async fn db_size_missing_db_should_be_not_found() {
                let pool = fake();

                let error = pool.db_size("alice", "db").await.unwrap_err();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
            }
        }

        mod convert_db {
            use super::*;

            #[tokio::test]
            async fn convert_db_memory_to_file_should_persist_the_data() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();

                pool.convert_db("alice", "db", DbKind::Memory, DbKind::File)
                    .await
                    .unwrap();

                assert_eq!(count(&pool, "alice", "db").await, 1);
                assert!(
                    fs(&pool)
                        .exists(data_dir().join("alice").join("db"))
                        .unwrap()
                );
            }

            #[tokio::test]
            async fn convert_db_file_to_memory_should_remove_the_file() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();

                pool.convert_db("alice", "db", DbKind::File, DbKind::Memory)
                    .await
                    .unwrap();

                assert_eq!(count(&pool, "alice", "db").await, 1);
                assert!(
                    !fs(&pool)
                        .exists(data_dir().join("alice").join("db"))
                        .unwrap()
                );
            }

            #[tokio::test]
            async fn convert_db_missing_db_should_be_not_found() {
                let pool = fake();

                let error = pool
                    .convert_db("alice", "db", DbKind::Memory, DbKind::File)
                    .await
                    .unwrap_err();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
            }

            #[tokio::test]
            async fn convert_db_failure_should_keep_the_db_in_the_pool() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();
                fs(&pool)
                    .create_dir_all(data_dir().join("alice").join("db"))
                    .unwrap();

                let result = pool
                    .convert_db("alice", "db", DbKind::Memory, DbKind::File)
                    .await;

                assert!(result.is_err());
                assert_eq!(count(&pool, "alice", "db").await, 1);
            }

            #[tokio::test]
            async fn convert_db_to_memory_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_file, |pool, _e| pool
                        .convert_db("alice", "db", DbKind::File, DbKind::Memory)
                        .await)
                        > 0
                );
            }

            #[tokio::test]
            async fn convert_db_to_file_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_memory, |pool, _e| pool
                        .convert_db("alice", "db", DbKind::Memory, DbKind::File)
                        .await)
                        > 0
                );
            }

            #[tokio::test]
            async fn convert_db_unopenable_target_should_fail() {
                let (pool, _) = seeded_file().await;
                fs(&pool).set_io_error(
                    FsOp::Open,
                    db_file("alice", "db", &pool.config),
                    Kind::PermissionDenied,
                );
                let r = pool
                    .convert_db("alice", "db", DbKind::File, DbKind::File)
                    .await;
                r.unwrap_err();
            }
        }

        mod copy_db {
            use super::*;

            #[tokio::test]
            async fn copy_db_should_copy_the_data_and_the_audit() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();

                pool.copy_db("alice", "db", "carol", "copy").await.unwrap();

                assert_eq!(count(&pool, "carol", "copy").await, 1);
                assert_eq!(pool.audit("carol", "copy").await.unwrap().0.len(), 1);
                assert_eq!(count(&pool, "alice", "db").await, 1);
            }

            #[tokio::test]
            async fn copy_db_to_an_existing_db_should_report_db_exists() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                pool.add_db("alice", "other", DbKind::File).await.unwrap();

                let error = pool
                    .copy_db("alice", "db", "alice", "other")
                    .await
                    .unwrap_err();

                assert_eq!(error.status, StatusCode::from(ErrorCode::DbExists));
            }

            #[tokio::test]
            async fn copy_db_to_a_name_with_nul_should_fail_as_invalid_on_every_node() {
                // GIVEN
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();

                // WHEN
                let error = pool
                    .copy_db("alice", "db", "alice", "a\0a")
                    .await
                    .unwrap_err();

                // THEN
                assert_eq!(error.status, StatusCode::from(ErrorCode::DbInvalid));
                assert!(error.is_deterministic());
            }

            #[tokio::test]
            async fn copy_db_to_a_name_outside_its_own_file_should_fail_as_invalid() {
                // GIVEN
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();

                // WHEN
                let error = pool
                    .copy_db("alice", "db", "alice", "../../x")
                    .await
                    .unwrap_err();

                // THEN
                assert_eq!(error.status, StatusCode::from(ErrorCode::DbInvalid));
                assert!(error.is_deterministic());
            }

            #[tokio::test]
            async fn copy_db_target_lookup_failure_should_report_db_invalid() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                fs(&pool).set_io_error(FsOp::Metadata, "/data/carol", Kind::PermissionDenied);

                let error = pool
                    .copy_db("alice", "db", "carol", "copy")
                    .await
                    .unwrap_err();

                assert_eq!(error.status, StatusCode::from(ErrorCode::DbInvalid));
            }

            #[tokio::test]
            async fn copy_db_create_dir_failure_should_fail() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                fs(&pool).set_io_error(FsOp::CreateDir, "/data/carol", Kind::PermissionDenied);

                pool.copy_db("alice", "db", "carol", "copy")
                    .await
                    .unwrap_err();
            }

            #[tokio::test]
            async fn copy_db_missing_source_should_be_not_found() {
                let pool = fake();

                let error = pool
                    .copy_db("alice", "db", "carol", "copy")
                    .await
                    .unwrap_err();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
            }

            #[tokio::test]
            async fn copy_db_audit_failure_should_fail_without_registering_the_copy() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();
                let target_audit = db_audit_dir("carol", "copy", &pool.config);
                fs(&pool)
                    .create_dir_all(target_audit.parent().unwrap())
                    .unwrap();
                fs(&pool).write(&target_audit, "").unwrap();

                pool.copy_db("alice", "db", "carol", "copy")
                    .await
                    .unwrap_err();

                assert!(pool.db("carol", "copy").await.is_err());
            }

            #[tokio::test]
            async fn copy_db_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_file, |pool, _e| pool
                        .copy_db("alice", "db", "bob", "copy")
                        .await)
                        > 0
                );
            }

            #[tokio::test]
            async fn copy_db_unwritable_target_dir_should_fail() {
                let (pool, _) = seeded_file().await;
                fs(&pool).set_io_error(
                    FsOp::Open,
                    db_file("bob", "copy", &pool.config),
                    Kind::PermissionDenied,
                );

                pool.copy_db("alice", "db", "bob", "copy")
                    .await
                    .unwrap_err();

                assert!(pool.db("bob", "copy").await.is_err());
            }
        }

        mod delete_db {
            use super::*;

            #[tokio::test]
            async fn delete_db_should_remove_the_db_and_every_related_file() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                let files = [
                    db_file("alice", "db", &pool.config),
                    db_file("alice", ".db", &pool.config),
                    db_backup_file("alice", "db", &pool.config),
                    db_swap_file("alice", "db", &pool.config),
                    swap_marker(&db_swap_file("alice", "db", &pool.config)),
                    db_backup_audit_legacy_file("alice", "db", &pool.config),
                    db_audit_legacy_file("alice", "db", &pool.config),
                    db_backup_audit_dir("alice", "db", &pool.config).join("2020-01-01.log"),
                    db_audit_dir("alice", "db", &pool.config).join("2020-01-01.log"),
                ];
                for file in &files {
                    put(fs(&pool), file, "x");
                }

                pool.delete_db("alice", "db").await.unwrap();

                for file in &files {
                    assert!(!fs(&pool).exists(file).unwrap(), "{}", file.display());
                }
                assert!(pool.db("alice", "db").await.is_err());
            }

            #[tokio::test]
            async fn delete_db_missing_db_should_be_not_found() {
                let pool = fake();

                let error = pool.delete_db("alice", "db").await.unwrap_err();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
            }

            #[tokio::test]
            async fn delete_db_failure_to_remove_a_file_should_fail() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                for (n, file) in [
                    db_file("alice", "db", &pool.config),
                    db_file("alice", ".db", &pool.config),
                    db_backup_file("alice", "db", &pool.config),
                ]
                .iter()
                .enumerate()
                {
                    put_db(fs(&pool), file, 1);
                    fs(&pool).set_io_error(FsOp::Remove, file, Kind::PermissionDenied);

                    let result = pool.delete_db("alice", "db").await;

                    assert!(result.is_err(), "file {n}");
                    pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                    fs(&pool).clear_faults();
                    fs(&pool).remove_file(file).unwrap();
                }
            }

            #[tokio::test]
            async fn delete_db_failing_fs_should_fail_at_every_call() {
                assert!(sweep!(seeded_file, |pool, _e| pool.delete_db("alice", "db").await) > 0);
            }

            #[tokio::test]
            async fn delete_db_unremovable_backup_legacy_audit_should_fail() {
                let (pool, _) = seeded_file().await;
                let legacy = db_backup_audit_legacy_file("alice", "db", &pool.config);
                put(fs(&pool), &legacy, "[]");
                fs(&pool).set_io_error(FsOp::Remove, &legacy, Kind::Other);
                let r = pool.delete_db("alice", "db").await;
                r.unwrap_err();
            }
        }

        mod exec {
            use super::*;

            #[tokio::test]
            async fn exec_should_run_read_queries() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();

                let result = pool.exec("alice", "db", count_nodes()).await.unwrap();

                assert_eq!(result.len(), 1);
            }

            #[tokio::test]
            async fn exec_missing_db_should_be_not_found() {
                let pool = fake();

                let error = pool.exec("alice", "db", count_nodes()).await.unwrap_err();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
            }
        }

        mod exec_mut {
            use super::*;

            #[tokio::test]
            async fn exec_mut_should_append_the_audit_of_the_queries() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();

                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();

                let audit = pool.audit("alice", "db").await.unwrap();
                assert_eq!(audit.0.len(), 1);
            }

            #[tokio::test]
            async fn exec_mut_without_audited_queries_should_write_no_audit() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();

                pool.exec_mut("alice", "db", "bob", Queries(vec![]))
                    .await
                    .unwrap();

                assert!(
                    !fs(&pool)
                        .exists(db_audit_dir("alice", "db", &pool.config))
                        .unwrap()
                );
            }

            #[tokio::test]
            async fn exec_mut_audit_failure_should_still_succeed_and_commit() {
                // GIVEN: a full disk for the audit of a database
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                fs(&pool).set_io_error(FsOp::Write, "/data/alice/audit", Kind::StorageFull);

                // WHEN: queries are executed
                let results = pool
                    .exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();

                // THEN: the client gets the results and the queries stay committed
                assert_eq!(results.len(), 1);
                assert_eq!(count(&pool, "alice", "db").await, 1);
            }

            #[tokio::test]
            async fn exec_mut_audit_failure_should_not_stop_the_next_audit() {
                // GIVEN: a failed audit write
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                fs(&pool).set_io_errors(
                    FsOp::Open,
                    "/data/alice/audit",
                    [Some(Kind::PermissionDenied), None],
                );
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();

                // WHEN: the next queries are executed
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();

                // THEN: they are audited
                assert_eq!(pool.audit("alice", "db").await.unwrap().0.len(), 1);
                assert_eq!(count(&pool, "alice", "db").await, 2);
            }

            #[tokio::test]
            async fn exec_mut_should_not_sync_the_audit() {
                // GIVEN: syncs that fail and a crash that drops what was not synced
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                fs(&pool).set_io_error(FsOp::SyncAll, "", Kind::Other);
                fs(&pool).set_io_error(FsOp::SyncData, "", Kind::Other);
                fs(&pool).set_io_error(FsOp::SyncDir, "", Kind::Other);

                // WHEN
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();

                // THEN: the audit was written without any sync
                assert_eq!(pool.audit("alice", "db").await.unwrap().0.len(), 1);
            }

            #[tokio::test]
            async fn exec_mut_missing_db_should_be_not_found() {
                let pool = fake();

                let error = pool
                    .exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap_err();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
            }

            #[tokio::test]
            async fn exec_mut_failing_audit_should_not_fail() {
                assert_eq!(
                    sweep!(at db_audit_dir("alice", "db", &pool.config); seeded_file, |pool, _e| pool
                        .exec_mut("alice", "db", "alice", insert_node())
                        .await),
                    0
                );
            }

            #[tokio::test]
            async fn exec_mut_failing_storage_should_be_a_storage_error() {
                // GIVEN
                let (pool, _) = seeded_file().await;
                let file = db_file("alice", "db", &pool.config);
                fs(&pool).set_io_error(FsOp::Write, &file, Kind::Other);

                // WHEN
                let error = pool
                    .exec_mut("alice", "db", "alice", insert_node())
                    .await
                    .unwrap_err();

                // THEN
                assert_eq!(error.status, StatusCode::from(ErrorCode::StorageError));
            }

            #[tokio::test]
            async fn exec_mut_failing_query_should_fail() {
                let (pool, _) = seeded_file().await;
                let queries = Queries(vec![QueryBuilder::select().ids(123456).query().into()]);

                pool.exec_mut("alice", "db", "alice", queries)
                    .await
                    .unwrap_err();
            }
        }

        mod optimize_db {
            use super::*;

            #[tokio::test]
            async fn optimize_db_should_keep_the_data() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();

                pool.optimize_db("alice", "db").await.unwrap();
            }

            #[tokio::test]
            async fn optimize_db_missing_db_should_be_not_found() {
                let pool = fake();

                let error = pool.optimize_db("alice", "db").await.unwrap_err();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
            }

            #[tokio::test]
            async fn optimize_db_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_file, |pool, _e| pool
                        .optimize_db("alice", "db")
                        .await)
                        > 0
                );
            }
        }

        mod remove_db {
            use super::*;

            #[tokio::test]
            async fn remove_db_should_return_the_db_and_unregister_it() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();

                pool.remove_db("alice", "db").await.unwrap();

                assert!(pool.db("alice", "db").await.is_err());
            }

            #[tokio::test]
            async fn remove_db_missing_db_should_be_not_found() {
                let pool = fake();

                let error = pool.remove_db("alice", "db").await.err().unwrap();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
                assert!(error.description.contains("alice/db"));
            }
        }

        mod remove_user_dbs {
            use super::*;

            #[tokio::test]
            async fn remove_user_dbs_should_remove_the_dbs_and_the_user_dir() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                put(fs(&pool), Path::new("/data/alice/backups/db.bak"), "b");

                pool.remove_user_dbs("alice", &[DbName::new("alice", "db")])
                    .await
                    .unwrap();

                assert!(pool.db("alice", "db").await.is_err());
                assert!(!fs(&pool).exists("/data/alice").unwrap());
            }

            #[tokio::test]
            async fn remove_user_dbs_without_a_user_dir_should_succeed() {
                let pool = fake();

                pool.remove_user_dbs("alice", &[]).await.unwrap();
            }

            #[tokio::test]
            async fn remove_user_dbs_failure_should_fail() {
                let pool = fake();
                put(fs(&pool), Path::new("/data/alice/db"), "x");
                fs(&pool).set_io_error(FsOp::Remove, "/data/alice", Kind::PermissionDenied);

                pool.remove_user_dbs("alice", &[]).await.unwrap_err();
            }

            #[tokio::test]
            async fn remove_user_dbs_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_file, |pool, _e| pool
                        .remove_user_dbs("alice", &[DbName::new("alice", "db")])
                        .await)
                        > 0
                );
            }
        }

        mod rename_db {
            use super::*;

            #[tokio::test]
            async fn rename_db_should_move_the_db_backup_and_audit() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();
                pool.backup_db("alice", "db").await.unwrap();

                pool.rename_db("alice", "db", "carol", "moved")
                    .await
                    .unwrap();

                assert_eq!(count(&pool, "carol", "moved").await, 1);
                assert_eq!(pool.audit("carol", "moved").await.unwrap().0.len(), 1);
                assert!(
                    fs(&pool)
                        .exists(db_backup_file("carol", "moved", &pool.config))
                        .unwrap()
                );
                assert!(
                    !fs(&pool)
                        .exists(db_backup_file("alice", "db", &pool.config))
                        .unwrap()
                );
                assert!(pool.db("alice", "db").await.is_err());
            }

            #[tokio::test]
            async fn rename_db_to_an_existing_db_should_report_db_exists() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                pool.add_db("alice", "other", DbKind::File).await.unwrap();

                let error = pool
                    .rename_db("alice", "db", "alice", "other")
                    .await
                    .unwrap_err();

                assert_eq!(error.status, StatusCode::from(ErrorCode::DbExists));
            }

            #[tokio::test]
            async fn rename_db_missing_db_should_be_not_found() {
                let pool = fake();

                let error = pool
                    .rename_db("alice", "db", "alice", "other")
                    .await
                    .unwrap_err();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
            }

            #[tokio::test]
            async fn rename_db_target_lookup_failure_should_report_db_invalid() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                fs(&pool).set_io_error(FsOp::Metadata, "/data/carol", Kind::PermissionDenied);

                let error = pool
                    .rename_db("alice", "db", "carol", "moved")
                    .await
                    .unwrap_err();

                assert_eq!(error.status, StatusCode::from(ErrorCode::DbInvalid));
                assert!(pool.db("alice", "db").await.is_ok());
            }

            #[tokio::test]
            async fn rename_db_to_a_name_with_nul_should_report_db_invalid() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();

                let error = pool
                    .rename_db("alice", "db", "alice", "a\0a")
                    .await
                    .unwrap_err();

                assert_eq!(error.status, StatusCode::from(ErrorCode::DbInvalid));
                assert!(error.is_deterministic());
                assert!(pool.db("alice", "db").await.is_ok());
            }

            #[tokio::test]
            async fn rename_db_to_a_name_outside_its_own_file_should_fail_and_keep_the_db() {
                // GIVEN
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();

                // WHEN
                let error = pool
                    .rename_db("alice", "db", "alice", "/tmp/x")
                    .await
                    .unwrap_err();

                // THEN
                assert_eq!(error.status, StatusCode::from(ErrorCode::DbInvalid));
                assert!(error.is_deterministic());
                assert!(pool.db("alice", "db").await.is_ok());
            }

            #[tokio::test]
            async fn rename_db_create_dir_failure_should_fail_and_keep_the_db() {
                // GIVEN
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();

                for (error, code) in [
                    (Kind::PermissionDenied, ErrorCode::StorageError),
                    (Kind::AlreadyExists, ErrorCode::DbInvalid),
                    (Kind::NotADirectory, ErrorCode::DbInvalid),
                ] {
                    fs(&pool).set_io_error(FsOp::CreateDir, "/data/carol", error);

                    // WHEN
                    let error = pool
                        .rename_db("alice", "db", "carol", "moved")
                        .await
                        .unwrap_err();

                    // THEN
                    assert_eq!(error.status, StatusCode::from(code));
                    assert!(pool.db("alice", "db").await.is_ok());
                    assert!(pool.db("carol", "moved").await.is_err());
                }
            }

            #[tokio::test]
            async fn rename_db_failure_midway_should_keep_the_db_under_its_old_name() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                pool.backup_db("alice", "db").await.unwrap();
                let blocker = db_backup_dir("carol", &pool.config);
                fs(&pool).create_dir_all(blocker.parent().unwrap()).unwrap();
                fs(&pool).write(&blocker, "").unwrap();

                let result = pool.rename_db("alice", "db", "carol", "moved").await;

                assert!(result.is_err());
                assert!(pool.db("alice", "db").await.is_ok());
            }

            #[tokio::test]
            async fn rename_db_owner_path_taken_by_a_file_should_report_db_invalid() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                let blocker = data_dir().join("carol");
                fs(&pool).write(&blocker, "").unwrap();

                let error = pool
                    .rename_db("alice", "db", "carol", "moved")
                    .await
                    .unwrap_err();

                assert!(pool.db("alice", "db").await.is_ok());
                assert_eq!(error.status, StatusCode::from(ErrorCode::DbInvalid));
            }

            #[tokio::test]
            async fn rename_db_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_file, |pool, _e| pool
                        .rename_db("alice", "db", "bob", "renamed")
                        .await)
                        > 0
                );
            }

            #[tokio::test]
            async fn rename_db_failing_rename_should_report_db_invalid() {
                let (pool, _) = seeded_file().await;
                fs(&pool).set_io_error(
                    FsOp::Rename,
                    db_file("alice", "db", &pool.config),
                    Kind::PermissionDenied,
                );
                let r = pool.rename_db("alice", "db", "bob", "renamed").await;
                assert_eq!(
                    r.unwrap_err().status,
                    StatusCode::from(ErrorCode::DbInvalid)
                );
                assert!(pool.db("alice", "db").await.is_ok());
            }

            #[tokio::test]
            async fn rename_db_without_a_backup_should_rename_only_the_db() {
                let (pool, _) = seeded_file().await;
                fs(&pool)
                    .remove_file(db_backup_file("alice", "db", &pool.config))
                    .unwrap();

                pool.rename_db("alice", "db", "bob", "renamed")
                    .await
                    .unwrap();

                assert!(pool.db("bob", "renamed").await.is_ok());
                assert!(
                    !fs(&pool)
                        .exists(db_backup_file("bob", "renamed", &pool.config))
                        .unwrap()
                );
            }
        }

        mod restore_db {
            use super::*;

            #[tokio::test]
            async fn restore_db_should_return_to_the_backed_up_state() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();
                pool.backup_db("alice", "db").await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();

                pool.restore_db("alice", "db", DbKind::File).await.unwrap();

                assert_eq!(count(&pool, "alice", "db").await, 1);
                assert_eq!(pool.audit("alice", "db").await.unwrap().0.len(), 1);
            }

            #[tokio::test]
            async fn restore_db_memory_should_consume_the_main_file() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();
                pool.backup_db("alice", "db").await.unwrap();

                pool.restore_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap();

                assert_eq!(count(&pool, "alice", "db").await, 1);
                assert!(
                    !fs(&pool)
                        .exists(db_file("alice", "db", &pool.config))
                        .unwrap()
                );
            }

            #[tokio::test]
            async fn restore_db_without_a_backup_should_be_not_found() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();

                let error = pool
                    .restore_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap_err();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
                assert_eq!(error.description, "backup not found");
                assert!(pool.db("alice", "db").await.is_ok());
            }

            #[tokio::test]
            async fn restore_db_backup_lookup_failure_should_fail() {
                let pool = fake();
                fs(&pool).set_io_error(
                    FsOp::Metadata,
                    "/data/alice/backups",
                    Kind::PermissionDenied,
                );

                pool.restore_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap_err();
            }

            #[tokio::test]
            async fn restore_db_copy_failure_should_fail() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                let backup = db_backup_file("alice", "db", &pool.config);
                put(fs(&pool), &backup, "backup");
                fs(&pool).set_io_error(FsOp::Open, &backup, Kind::PermissionDenied);

                pool.restore_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap_err();
            }

            #[tokio::test]
            async fn restore_db_unmigratable_audit_should_fail_and_keep_the_db() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                put(fs(&pool), &db_backup_file("alice", "db", &pool.config), "b");
                put(
                    fs(&pool),
                    &db_audit_legacy_file("alice", "db", &pool.config),
                    "[]",
                );
                fs(&pool).set_io_error(FsOp::Rename, "", Kind::PermissionDenied);

                pool.restore_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap_err();

                assert!(pool.db("alice", "db").await.is_ok());
            }

            #[tokio::test]
            async fn restore_db_unfinishable_leftover_should_fail() {
                let pool = fake();
                fs(&pool).set_io_error(
                    FsOp::Metadata,
                    swap_marker(&db_swap_file("alice", "db", &pool.config)),
                    Kind::PermissionDenied,
                );

                pool.restore_db("alice", "db", DbKind::File)
                    .await
                    .unwrap_err();
            }

            #[tokio::test]
            async fn restore_db_file_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_file, |pool, _e| pool
                        .restore_db("alice", "db", DbKind::File)
                        .await)
                        > 0
                );
            }

            #[tokio::test]
            async fn restore_db_memory_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_memory, |pool, _e| pool
                        .restore_db("alice", "db", DbKind::Memory)
                        .await)
                        > 0
                );
            }

            #[tokio::test]
            async fn restore_db_missing_db_with_a_backup_should_fail() {
                let (pool, _) = seeded_file().await;
                let r = pool.restore_db("alice", "db2", DbKind::File).await;
                assert_eq!(r.unwrap_err().status, StatusCode::NOT_FOUND);
            }

            #[tokio::test]
            async fn restore_db_unopenable_file_should_fail() {
                let (pool, _) = seeded_memory().await;
                fs(&pool)
                    .create_dir_all(data_dir().join("alice").join("db"))
                    .unwrap();
                let r = pool.restore_db("alice", "db", DbKind::File).await;
                r.unwrap_err();
            }
        }

        mod resync_db {
            use super::*;

            fn install(_pool: &DbPool<TestPlatform>) -> PathBuf {
                PathBuf::from("/install")
            }

            #[tokio::test]
            async fn resync_db_should_install_the_files_of_the_snapshot() {
                let pool = fake();
                let install = install(&pool);
                put(fs(&pool), &install.join("alice").join("db"), "");
                put(fs(&pool), &install.join("alice/backups/db.bak"), "b");
                put(fs(&pool), &install.join("alice/audit/db.log"), "[]");
                put(
                    fs(&pool),
                    &install.join("alice/audit/db/2020-01-01.log"),
                    "",
                );
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                put(
                    fs(&pool),
                    &db_backup_file("alice", "db", &pool.config),
                    "stale",
                );

                pool.resync_db(
                    "alice",
                    "db",
                    DbKind::Memory,
                    &install,
                    &pool.config.clone(),
                )
                .await
                .unwrap();

                assert_eq!(
                    fs(&pool)
                        .read_to_string(db_backup_file("alice", "db", &pool.config))
                        .unwrap(),
                    "b"
                );
                assert!(pool.db("alice", "db").await.is_ok());
            }

            #[tokio::test]
            async fn resync_db_should_leave_the_old_or_new_db_after_a_failure_or_crash_at_every_call()
             {
                for (op, entries_durable) in
                    ALL_OPS.into_iter().flat_map(|op| [(op, false), (op, true)])
                {
                    let mut before = 0;
                    loop {
                        // GIVEN: a db with 1 node and a snapshot with 2
                        let pool = fake();
                        pool.add_db("alice", "db", DbKind::Mapped).await.unwrap();
                        pool.exec_mut("alice", "db", "admin", insert_node())
                            .await
                            .unwrap();
                        put_db(
                            fs(&pool),
                            &Path::new("/install").join("alice").join("db"),
                            2,
                        );
                        fs(&pool).sync();
                        fs(&pool).set_entries_durable(entries_durable);
                        fs(&pool).set_io_errors(
                            op,
                            "",
                            (0..before).map(|_| None).chain([Some(Kind::Other)]),
                        );

                        // WHEN: the resync fails there and the system crashes
                        let result = pool
                            .resync_db(
                                "alice",
                                "db",
                                DbKind::Mapped,
                                Path::new("/install"),
                                &pool.config.clone(),
                            )
                            .await;
                        let platform = pool.platform.clone();
                        drop(pool);
                        platform.fs.crash();
                        platform.fs.clear_faults();

                        // THEN: the db opens with exactly the old or the new content
                        let name = format!("{op:?} {before} entries durable: {entries_durable}");
                        let db = UserDb::new(
                            &platform,
                            db_file("alice", "db", &config(data_dir()))
                                .to_string_lossy()
                                .as_ref(),
                            DbKind::Mapped,
                            agdb::StorageConfig::default(),
                        )
                        .unwrap();
                        let nodes =
                            db.0.exec(QueryBuilder::select().node_count().query())
                                .unwrap()
                                .result;
                        assert!(nodes == 1 || nodes == 2, "{name}: {nodes} nodes");

                        if result.is_ok() {
                            assert_eq!(nodes, 2, "{name}");
                            break;
                        }

                        before += 1;
                        assert!(before < 1000, "{name}: never succeeded");
                    }
                }
            }

            #[tokio::test]
            async fn resync_db_missing_main_file_should_fail_for_a_file_db() {
                let pool = fake();

                let error = pool
                    .resync_db(
                        "alice",
                        "db",
                        DbKind::File,
                        Path::new("/install"),
                        &pool.config.clone(),
                    )
                    .await
                    .unwrap_err();

                assert!(error.description.contains("snapshot missing main DB file"));
            }

            #[tokio::test]
            async fn resync_db_missing_main_file_should_keep_the_local_db() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                pool.exec_mut("alice", "db", "admin", insert_node())
                    .await
                    .unwrap();

                pool.resync_db(
                    "alice",
                    "db",
                    DbKind::File,
                    Path::new("/install"),
                    &pool.config.clone(),
                )
                .await
                .unwrap_err();

                assert_eq!(count(&pool, "alice", "db").await, 1);
            }

            #[tokio::test]
            async fn resync_db_missing_main_file_should_be_fine_for_a_memory_db() {
                let pool = fake();

                pool.resync_db(
                    "alice",
                    "db",
                    DbKind::Memory,
                    Path::new("/install"),
                    &pool.config.clone(),
                )
                .await
                .unwrap();

                assert!(pool.db("alice", "db").await.is_ok());
            }

            #[tokio::test]
            async fn resync_db_removing_a_stale_file_for_a_memory_db_should_report_the_failure() {
                let pool = fake();
                let main = db_file("alice", "db", &pool.config);
                put(fs(&pool), &main, "stale database");
                fs(&pool).set_io_error(FsOp::Remove, &main, Kind::PermissionDenied);

                let error = pool
                    .resync_db(
                        "alice",
                        "db",
                        DbKind::Memory,
                        Path::new("/install"),
                        &pool.config,
                    )
                    .await
                    .unwrap_err();

                assert!(
                    error.description.contains("simulated Remove failure"),
                    "{error:?}"
                );
                assert!(fs(&pool).exists(&main).unwrap());
            }

            #[tokio::test]
            async fn resync_db_delete_failure_should_fail() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                let backup = db_backup_file("alice", "db", &pool.config);
                put(fs(&pool), &backup, "x");
                fs(&pool).set_io_error(FsOp::Remove, &backup, Kind::PermissionDenied);

                pool.resync_db(
                    "alice",
                    "db",
                    DbKind::Memory,
                    Path::new("/install"),
                    &pool.config.clone(),
                )
                .await
                .unwrap_err();
            }

            #[tokio::test]
            async fn resync_db_create_dir_failure_should_fail() {
                let pool = fake();
                fs(&pool).set_io_error(FsOp::CreateDir, "/data/alice", Kind::PermissionDenied);

                pool.resync_db(
                    "alice",
                    "db",
                    DbKind::Memory,
                    Path::new("/install"),
                    &pool.config.clone(),
                )
                .await
                .unwrap_err();
            }

            #[tokio::test]
            async fn resync_db_copy_failure_should_fail() {
                let pool = fake();
                put(fs(&pool), Path::new("/install/alice/db"), "x");
                fs(&pool).set_io_error(FsOp::Open, "/install", Kind::PermissionDenied);

                pool.resync_db(
                    "alice",
                    "db",
                    DbKind::Memory,
                    Path::new("/install"),
                    &pool.config.clone(),
                )
                .await
                .unwrap_err();
            }

            #[tokio::test]
            async fn resync_db_audit_copy_failure_should_fail() {
                let pool = fake();
                put(fs(&pool), Path::new("/install/alice/backups/db.bak"), "x");
                fs(&pool).set_io_error(FsOp::Open, "/install", Kind::PermissionDenied);

                pool.resync_db(
                    "alice",
                    "db",
                    DbKind::Memory,
                    Path::new("/install"),
                    &pool.config.clone(),
                )
                .await
                .unwrap_err();
            }

            #[tokio::test]
            async fn resync_db_audit_dir_sync_failure_should_fail() {
                let pool = fake();
                put(
                    fs(&pool),
                    Path::new("/install/alice/audit/db/2020-01-01.log"),
                    "",
                );
                fs(&pool).set_io_error(FsOp::Open, "/install", Kind::PermissionDenied);

                pool.resync_db(
                    "alice",
                    "db",
                    DbKind::Memory,
                    Path::new("/install"),
                    &pool.config.clone(),
                )
                .await
                .unwrap_err();
            }

            #[tokio::test]
            async fn resync_db_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_installed, |pool, _e| pool
                        .resync_db(
                            "alice",
                            "db",
                            DbKind::File,
                            Path::new("/install"),
                            &pool.config
                        )
                        .await)
                        > 0
                );
            }

            #[tokio::test]
            async fn resync_db_unopenable_file_should_fail() {
                let (pool, _) = seeded_installed().await;
                fs(&pool).set_io_error(
                    FsOp::Open,
                    db_file("alice", "db", &pool.config),
                    Kind::PermissionDenied,
                );
                let r = pool
                    .resync_db(
                        "alice",
                        "db",
                        DbKind::File,
                        Path::new("/install"),
                        &pool.config,
                    )
                    .await;
                r.unwrap_err();
            }

            #[tokio::test]
            async fn resync_db_memory_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_installed, |pool, _e| pool
                        .resync_db(
                            "alice",
                            "db",
                            DbKind::Memory,
                            Path::new("/install"),
                            &pool.config
                        )
                        .await)
                        > 0
                );
            }
        }

        mod rollback_db {
            use super::*;

            #[tokio::test]
            async fn rollback_db_file_should_swap_the_db_and_the_backup() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();
                pool.backup_db("alice", "db").await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();

                let rolled_back = pool.rollback_db("alice", "db", DbKind::File).await.unwrap();

                assert_eq!(rolled_back, unix_secs(pool.platform.clock()).unwrap());
                assert_eq!(count(&pool, "alice", "db").await, 1);
                assert_eq!(pool.audit("alice", "db").await.unwrap().0.len(), 1);
                pool.rollback_db("alice", "db", DbKind::File).await.unwrap();
                assert_eq!(count(&pool, "alice", "db").await, 2);
            }

            #[tokio::test]
            async fn rollback_db_memory_should_keep_the_backup() {
                let pool = test_pool();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();
                pool.backup_db("alice", "db").await.unwrap();
                pool.exec_mut("alice", "db", "bob", insert_node())
                    .await
                    .unwrap();

                pool.rollback_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap();
                pool.rollback_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap();

                assert_eq!(count(&pool, "alice", "db").await, 1);
                assert!(
                    fs(&pool)
                        .exists(db_backup_file("alice", "db", &pool.config))
                        .unwrap()
                );
                assert!(
                    !fs(&pool)
                        .exists(db_file("alice", "db", &pool.config))
                        .unwrap()
                );
            }

            #[tokio::test]
            async fn rollback_db_without_a_backup_should_be_not_found() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();

                let error = pool
                    .rollback_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap_err();

                assert_eq!(error.status, StatusCode::NOT_FOUND);
                assert_eq!(error.description, "backup not found");
            }

            #[tokio::test]
            async fn rollback_db_backup_lookup_failure_should_fail() {
                let pool = fake();
                fs(&pool).set_io_error(
                    FsOp::Metadata,
                    "/data/alice/backups",
                    Kind::PermissionDenied,
                );

                pool.rollback_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap_err();
            }

            #[tokio::test]
            async fn rollback_db_unmigratable_audit_should_fail_and_keep_the_db() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                put(fs(&pool), &db_backup_file("alice", "db", &pool.config), "b");
                put(
                    fs(&pool),
                    &db_audit_legacy_file("alice", "db", &pool.config),
                    "[]",
                );
                fs(&pool).set_io_error(FsOp::Rename, "", Kind::PermissionDenied);

                pool.rollback_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap_err();

                assert!(pool.db("alice", "db").await.is_ok());
            }

            #[tokio::test]
            async fn rollback_db_memory_copy_failure_should_fail() {
                let pool = fake();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                let backup = db_backup_file("alice", "db", &pool.config);
                put(fs(&pool), &backup, "b");
                fs(&pool).set_io_error(FsOp::Open, &backup, Kind::PermissionDenied);

                pool.rollback_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap_err();
            }

            #[tokio::test]
            async fn rollback_db_file_rename_failure_should_fail() {
                let pool = fake();
                put_db(fs(&pool), &db_file("alice", "db", &pool.config), 1);
                put_db(fs(&pool), &db_backup_file("alice", "db", &pool.config), 2);
                pool.add_db("alice", "db", DbKind::File).await.unwrap();
                fs(&pool).set_io_error(FsOp::Rename, "", Kind::PermissionDenied);

                pool.rollback_db("alice", "db", DbKind::File)
                    .await
                    .unwrap_err();
            }

            #[tokio::test]
            async fn rollback_db_file_swap_dir_failure_should_fail() {
                let pool = fake();
                put(
                    fs(&pool),
                    &db_backup_file("alice", "db", &pool.config),
                    "backup",
                );
                fs(&pool).set_io_error(
                    FsOp::CreateDir,
                    "/data/alice/backups/.swap",
                    Kind::PermissionDenied,
                );

                pool.rollback_db("alice", "db", DbKind::File)
                    .await
                    .unwrap_err();
            }

            fn prepared() -> DbPool<TestPlatform> {
                let pool = test_pool();
                fs(&pool).create_dir_all(data_dir().join("alice")).unwrap();
                pool
            }

            /// The db file with 1 node and its backup with 2.
            async fn with_files(pool: &DbPool<TestPlatform>) {
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                put_db(fs(pool), &db_file("alice", "db", &pool.config), 1);
                put_db(fs(pool), &db_backup_file("alice", "db", &pool.config), 2);
            }

            fn nodes_in(pool: &DbPool<TestPlatform>, path: &Path) -> u64 {
                let platform = Arc::new(test_platform());
                platform
                    .fs
                    .write("/db", fs(pool).read(path).unwrap())
                    .unwrap();
                let db = UserDb::new(
                    &platform,
                    "/db",
                    DbKind::Memory,
                    agdb::StorageConfig::default(),
                )
                .unwrap();
                db.0.exec(QueryBuilder::select().node_count().query())
                    .unwrap()
                    .result as u64
            }

            #[tokio::test]
            async fn rollback_db_file_should_exchange_the_files_and_reopen_the_db() {
                let pool = prepared();
                with_files(&pool).await;

                pool.rollback_db("alice", "db", DbKind::File).await.unwrap();

                assert_eq!(count(&pool, "alice", "db").await, 2);
                pool.clear().await;
                assert_eq!(nodes_in(&pool, &db_file("alice", "db", &pool.config)), 2);
                assert_eq!(
                    nodes_in(&pool, &db_backup_file("alice", "db", &pool.config)),
                    1
                );
            }

            #[tokio::test]
            async fn rollback_db_file_swap_failure_should_recover_and_reopen_the_db() {
                // GIVEN: a swap failing on the second rename only
                let pool = prepared();
                with_files(&pool).await;
                fs(&pool).set_io_errors(
                    FsOp::Rename,
                    "",
                    [None, Some(Kind::PermissionDenied), None],
                );

                // WHEN
                let error = pool
                    .rollback_db("alice", "db", DbKind::File)
                    .await
                    .unwrap_err();

                // THEN: the swap was completed by the recovery and the db is open
                assert!(
                    error.description.contains("denied") || error.description.contains("simulated")
                );
                assert_eq!(count(&pool, "alice", "db").await, 2);
                pool.clear().await;
                assert_eq!(nodes_in(&pool, &db_file("alice", "db", &pool.config)), 2);
                assert_eq!(
                    nodes_in(&pool, &db_backup_file("alice", "db", &pool.config)),
                    1
                );
            }

            #[tokio::test]
            async fn rollback_db_file_unrecoverable_swap_failure_should_keep_the_leftover_and_the_db_closed()
             {
                // GIVEN: a swap failing on every rename after the first
                let pool = prepared();
                with_files(&pool).await;
                fs(&pool).set_io_errors(FsOp::Rename, "", [None, Some(Kind::PermissionDenied)]);

                // WHEN
                pool.rollback_db("alice", "db", DbKind::File)
                    .await
                    .unwrap_err();

                // THEN: the db stays closed and the next start finishes the swap
                assert!(pool.db("alice", "db").await.is_err());
                fs(&pool).clear_faults();
                pool.finish_db_swap("alice", "db").unwrap();
                assert_eq!(nodes_in(&pool, &db_file("alice", "db", &pool.config)), 2);
                assert_eq!(
                    nodes_in(&pool, &db_backup_file("alice", "db", &pool.config)),
                    1
                );
            }

            #[tokio::test]
            async fn rollback_db_file_should_finish_a_leftover_swap_first() {
                // GIVEN: a swap that stopped after its marker, so the backup is not there
                let pool = prepared();
                pool.add_db("alice", "db", DbKind::Memory).await.unwrap();
                let temp = db_swap_file("alice", "db", &pool.config);
                put_db(fs(&pool), &temp, 1);
                put_db(fs(&pool), &db_file("alice", "db", &pool.config), 2);
                fs(&pool).write(swap_marker(&temp), "").unwrap();

                // WHEN
                pool.rollback_db("alice", "db", DbKind::Memory)
                    .await
                    .unwrap();

                // THEN: the leftover swap was finished first
                assert!(
                    fs(&pool)
                        .exists(db_backup_file("alice", "db", &pool.config))
                        .unwrap()
                );
                assert!(!fs(&pool).exists(swap_marker(&temp)).unwrap());
            }

            #[tokio::test]
            async fn rollback_db_unfinishable_leftover_should_fail() {
                let pool = fake();
                fs(&pool).set_io_error(
                    FsOp::Metadata,
                    swap_marker(&db_swap_file("alice", "db", &pool.config)),
                    Kind::PermissionDenied,
                );

                pool.rollback_db("alice", "db", DbKind::File)
                    .await
                    .unwrap_err();
            }

            #[tokio::test]
            async fn rollback_db_file_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_file, |pool, _e| pool
                        .at(7)
                        .rollback_db("alice", "db", DbKind::File)
                        .await)
                        > 0
                );
            }

            #[tokio::test]
            async fn rollback_db_memory_failing_fs_should_fail_at_every_call() {
                assert!(
                    sweep!(seeded_memory, |pool, _e| pool
                        .rollback_db("alice", "db", DbKind::Memory)
                        .await)
                        > 0
                );
            }

            #[tokio::test]
            async fn rollback_db_memory_unreadable_file_should_fail() {
                let (pool, _) = seeded_memory().await;
                fs(&pool)
                    .create_dir_all(data_dir().join("alice").join("db"))
                    .unwrap();
                let r = pool.rollback_db("alice", "db", DbKind::Memory).await;
                r.unwrap_err();
            }

            #[tokio::test]
            async fn rollback_db_file_unopenable_file_should_fail_and_swap() {
                let (pool, _) = seeded_file().await;
                fs(&pool).set_io_error(
                    FsOp::Open,
                    db_file("alice", "db", &pool.config),
                    Kind::PermissionDenied,
                );
                pool.rollback_db("alice", "db", DbKind::File)
                    .await
                    .unwrap_err();

                fs(&pool).clear_faults();
                assert_eq!(nodes_in(&pool, &db_file("alice", "db", &pool.config)), 2);
                assert_eq!(
                    nodes_in(&pool, &db_backup_file("alice", "db", &pool.config)),
                    1
                );
            }

            #[tokio::test]
            async fn rollback_db_memory_clock_before_the_epoch_should_fail() {
                let (pool, _) = seeded_memory().await;
                pool.platform
                    .clock
                    .set_now(UNIX_EPOCH - Duration::from_secs(1));
                let r = pool.rollback_db("alice", "db", DbKind::Memory).await;
                r.unwrap_err();
            }

            #[tokio::test]
            async fn rollback_db_file_clock_before_the_epoch_should_fail() {
                let (pool, _) = seeded_file().await;
                pool.platform
                    .clock
                    .set_now(UNIX_EPOCH - Duration::from_secs(1));
                let r = pool.rollback_db("alice", "db", DbKind::File).await;
                r.unwrap_err();
            }
        }

        mod swap_db_with_backup {
            use super::*;

            fn pool_with_files() -> DbPool<TestPlatform> {
                let pool = fake();
                put(fs(&pool), &db_file("alice", "db", &pool.config), "main");
                put(
                    fs(&pool),
                    &db_backup_file("alice", "db", &pool.config),
                    "backup",
                );
                pool
            }

            fn files(pool: &DbPool<TestPlatform>) -> (String, String) {
                (
                    fs(pool)
                        .read_to_string(db_file("alice", "db", &pool.config))
                        .unwrap(),
                    fs(pool)
                        .read_to_string(db_backup_file("alice", "db", &pool.config))
                        .unwrap(),
                )
            }

            #[test]
            fn swap_db_with_backup_should_exchange_the_db_and_the_backup() {
                let pool = pool_with_files();

                pool.swap_db_with_backup("alice", "db").unwrap();

                assert_eq!(files(&pool), ("backup".to_string(), "main".to_string()));
                assert!(
                    !fs(&pool)
                        .exists(db_swap_file("alice", "db", &pool.config))
                        .unwrap()
                );
            }

            #[test]
            fn swap_db_with_backup_crash_at_any_call_should_lose_neither_file() {
                for op in [
                    FsOp::Rename,
                    FsOp::SyncDir,
                    FsOp::CreateDir,
                    FsOp::Open,
                    FsOp::SyncAll,
                    FsOp::Remove,
                    FsOp::Metadata,
                ] {
                    for before in 0..40 {
                        // GIVEN: a database and its backup, a call that fails
                        let pool = pool_with_files();
                        fs(&pool).sync();
                        fs(&pool).set_entries_durable(false);
                        fs(&pool).set_io_errors(
                            op,
                            "",
                            (0..before).map(|_| None).chain([Some(Kind::Other)]),
                        );

                        // WHEN: the swap fails there, the system crashes and restarts
                        let result = pool.swap_db_with_backup("alice", "db");
                        fs(&pool).crash();
                        fs(&pool).clear_faults();
                        pool.finish_db_swap("alice", "db").unwrap();

                        // THEN: each file holds one of the two contents
                        let found = files(&pool);
                        assert!(
                            found == ("main".to_string(), "backup".to_string())
                                || found == ("backup".to_string(), "main".to_string()),
                            "{op:?} {before}: {found:?}"
                        );
                        assert!(
                            !fs(&pool)
                                .exists(db_swap_file("alice", "db", &pool.config))
                                .unwrap()
                        );

                        if result.is_ok() {
                            assert_eq!(found.0, "backup");
                            break;
                        }
                    }
                }
            }
        }

        mod finish_db_swap {
            use super::*;

            #[test]
            fn finish_db_swap_without_a_leftover_should_do_nothing() {
                let pool = fake();
                put(fs(&pool), &db_file("alice", "db", &pool.config), "main");

                pool.finish_db_swap("alice", "db").unwrap();

                assert_eq!(
                    fs(&pool)
                        .read_to_string(db_file("alice", "db", &pool.config))
                        .unwrap(),
                    "main"
                );
            }

            #[test]
            fn finish_db_swap_failure_should_fail() {
                let pool = fake();
                fs(&pool).set_io_error(FsOp::Metadata, "/data", Kind::PermissionDenied);

                pool.finish_db_swap("alice", "db").unwrap_err();
            }
        }

        mod restore_audit_from_backup {
            use super::*;

            #[test]
            fn restore_audit_from_backup_should_copy_the_backup_audit() {
                let pool = fake();
                put(
                    fs(&pool),
                    &db_backup_audit_dir("alice", "db", &pool.config).join("2020-01-01.log"),
                    "x",
                );

                pool.restore_audit_from_backup("alice", "db").unwrap();

                assert!(
                    fs(&pool)
                        .exists(db_audit_dir("alice", "db", &pool.config).join("2020-01-01.log"))
                        .unwrap()
                );
            }
        }

        mod swap_audit_with_backup {
            use super::*;

            #[test]
            fn swap_audit_with_backup_should_exchange_the_audits() {
                let pool = fake();
                let audit = db_audit_dir("alice", "db", &pool.config);
                let backup = db_backup_audit_dir("alice", "db", &pool.config);
                put(fs(&pool), &audit.join("2020-01-01.log"), "a");
                put(fs(&pool), &backup.join("2020-01-02.log"), "b");

                pool.swap_audit_with_backup("alice", "db").unwrap();

                assert!(fs(&pool).exists(audit.join("2020-01-02.log")).unwrap());
                assert!(fs(&pool).exists(backup.join("2020-01-01.log")).unwrap());
            }
        }

        mod finish_audit_swap {
            use super::*;

            #[test]
            fn finish_audit_swap_without_a_leftover_should_do_nothing() {
                let pool = fake();

                pool.finish_audit_swap("alice", "db").unwrap();
            }
        }
    }

    mod db_not_found {
        use super::*;

        #[test]
        fn db_not_found_should_name_the_db() {
            let error = db_not_found("alice", "db");

            assert_eq!(error.status, StatusCode::NOT_FOUND);
            assert_eq!(error.description, "db not found: alice/db");
        }
    }

    mod db_file {
        use super::*;

        #[test]
        fn db_file_should_nest_under_the_data_dir_and_owner() {
            let config = config(Path::new("/data"));

            assert_eq!(db_file("a", "d", &config), Path::new("/data/a/d"));
        }
    }

    mod db_backup_dir {
        use super::*;

        #[test]
        fn db_backup_dir_should_nest_under_the_data_dir_and_owner() {
            let config = config(Path::new("/data"));

            assert_eq!(db_backup_dir("a", &config), Path::new("/data/a/backups"));
        }
    }

    mod db_backup_file {
        use super::*;

        #[test]
        fn db_backup_file_should_nest_under_the_data_dir_and_owner() {
            let config = config(Path::new("/data"));

            assert_eq!(
                db_backup_file("a", "d", &config),
                Path::new("/data/a/backups/d.bak")
            );
        }
    }

    mod db_swap_dir {
        use super::*;

        #[test]
        fn db_swap_dir_should_nest_under_the_data_dir_and_owner() {
            let config = config(Path::new("/data"));

            assert_eq!(
                db_swap_dir("a", &config),
                Path::new("/data/a/backups/.swap")
            );
        }
    }

    mod db_swap_file {
        use super::*;

        #[test]
        fn db_swap_file_should_be_named_after_the_db_in_the_swap_dir() {
            let config = config(Path::new("/data"));

            assert_eq!(
                db_swap_file("a", "db", &config),
                Path::new("/data/a/backups/.swap/db.bak")
            );
        }
    }

    mod db_audit_swap_dir {
        use super::*;

        #[test]
        fn db_audit_swap_dir_should_nest_under_the_data_dir_and_owner() {
            let config = config(Path::new("/data"));

            assert_eq!(
                db_audit_swap_dir("a", "d", &config),
                Path::new("/data/a/backups/.swap/d.audit")
            );
        }
    }

    mod db_backup_audit_dir {
        use super::*;

        #[test]
        fn db_backup_audit_dir_should_nest_under_the_data_dir_and_owner() {
            let config = config(Path::new("/data"));

            assert_eq!(
                db_backup_audit_dir("a", "d", &config),
                Path::new("/data/a/backups/d.audit")
            );
        }
    }

    mod db_backup_audit_legacy_file {
        use super::*;

        #[test]
        fn db_backup_audit_legacy_file_should_nest_under_the_data_dir_and_owner() {
            let config = config(Path::new("/data"));

            assert_eq!(
                db_backup_audit_legacy_file("a", "d", &config),
                Path::new("/data/a/backups/d.log")
            );
        }
    }

    mod db_audit_dir {
        use super::*;

        #[test]
        fn db_audit_dir_should_nest_under_the_data_dir_and_owner() {
            let config = config(Path::new("/data"));

            assert_eq!(
                db_audit_dir("a", "d", &config),
                Path::new("/data/a/audit/d")
            );
        }
    }

    mod db_audit_legacy_file {
        use super::*;

        #[test]
        fn db_audit_legacy_file_should_nest_under_the_data_dir_and_owner() {
            let config = config(Path::new("/data"));

            assert_eq!(
                db_audit_legacy_file("a", "d", &config),
                Path::new("/data/a/audit/d.log")
            );
        }
    }
}
