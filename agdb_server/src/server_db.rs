use crate::action::Resource;
use crate::config::Config;
use crate::db_pool::DbName;
use crate::password::Password;
use crate::server_error::ServerError;
use crate::server_error::ServerResult;
use crate::server_error::storage_error;
use crate::server_state::ServerPlatform;
use crate::utilities::copy_durable;
use crate::utilities::now_secs;
use crate::utilities::remove_file_if_exists;
use crate::utilities::rename_durable;
use agdb::AgdbSerialize;
use agdb::DbElement;
use agdb::DbError;
use agdb::DbErrorCategory;
use agdb::DbErrorType;
use agdb::DbId;
use agdb::DbImpl;
use agdb::DbType;
use agdb::FileStorageMemoryMappedImpl;
use agdb::QueryBuilder;
use agdb::QueryId;
use agdb::QueryResult;
use agdb::SearchQuery;
use agdb::SelectValuesQuery;
use agdb::TransactionMut;
use agdb_api::DashboardName;
use agdb_api::DashboardSummary;
use agdb_api::DbKind;
use agdb_api::DbUser;
use agdb_api::DbUserRole;
use agdb_api::UserSession;
use agdb_api::UserStatus;
use agplatform::Clock;
use agplatform::Fs;
use agplatform::Platform;
use agplatform::PlatformImpl;
use axum::http::StatusCode;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;

mod query;
mod records;

use query::ReadQuery;
use query::WriteQuery;
#[cfg(test)]
pub(crate) use query::fault::fail_after as fail_query_after;

#[derive(DbType)]
pub(crate) struct ServerUser {
    pub(crate) db_id: Option<DbId>,
    pub(crate) username: String,
    pub(crate) password: Vec<u8>,
    pub(crate) salt: Vec<u8>,
}

#[derive(DbType)]
pub(crate) struct UserToken {
    pub(crate) db_id: Option<DbId>,
    pub(crate) token: String,
    pub(crate) created: u64,
    pub(crate) expires_at: u64,
    pub(crate) agent: String,
    pub(crate) session: String,
}

#[derive(Default, DbType)]
pub(crate) struct Database {
    pub(crate) db_id: Option<DbId>,
    pub(crate) db: String,
    pub(crate) owner: String,
    pub(crate) db_type: DbKind,
    pub(crate) backup: u64,
    pub(crate) created: u64,
}

#[derive(Default, DbType)]
pub(crate) struct ServerDashboard {
    pub(crate) db_id: Option<DbId>,
    pub(crate) owner: String,
    pub(crate) name: String,
    pub(crate) config: String,
    pub(crate) updated: u64,
}

impl Database {
    pub(crate) fn name(&self) -> DbName {
        DbName {
            owner: self.owner.clone(),
            db: self.db.clone(),
        }
    }
}

/// The dashboard fields listed without the config.
#[derive(DbType)]
struct DashboardListing {
    db_id: Option<DbId>,
    owner: String,
    name: String,
    updated: u64,
}

/// What a user may do with a dashboard.
pub(crate) struct DashboardAccess {
    pub(crate) id: DbId,
    pub(crate) dashboard: ServerDashboard,
    /// The user's role; read on a public dashboard the user has no role on.
    pub(crate) role: DbUserRole,
    /// The user has a role on the dashboard (as its owner or shared).
    pub(crate) member: bool,
    pub(crate) public: bool,
}

/// A `user —role→ db/dashboard` edge.
struct RoleEdge {
    id: DbId,
    from: DbId,
    to: DbId,
    role: DbUserRole,
}

pub(crate) type ServerStorage<P> = FileStorageMemoryMappedImpl<P>;

pub(crate) struct ServerDb<P: ServerPlatform = PlatformImpl> {
    pub(crate) db: Arc<DbImpl<ServerStorage<P>>>,
    pub(crate) token_expiry_seconds: u64,
    platform: Arc<P>,
    index: u64,
}

impl<P: ServerPlatform> Clone for ServerDb<P> {
    fn clone(&self) -> Self {
        Self {
            db: self.db.clone(),
            token_expiry_seconds: self.token_expiry_seconds,
            platform: self.platform.clone(),
            index: self.index,
        }
    }
}

const ADMIN: &str = "admin";
const CREATED: &str = "created";
const DASHBOARDS: &str = "dashboards";
const DB: &str = "db";
const DBS: &str = "dbs";
const EXPIRES_AT: &str = "expires_at";
const HOME_DASHBOARD: &str = "home_dashboard";
const OWNER: &str = "owner";
/// Alias of the node linking to every public dashboard.
const PUBLIC_DASHBOARDS: &str = "public_dashboards";
const NAME: &str = "name";
const ROLE: &str = "role";
const TOKEN: &str = "token";
const USERS: &str = "users";
const USERNAME: &str = "username";
pub(crate) const SERVER_DB_FILE: &str = "agdb_server.agdb";
const SESSION: &str = "session";
const STAMP: &str = "stamp";
const TOMBSTONE: &str = "tombstone";
const PURGE: &str = "purge";
const LEGACY_CLUSTER_LOG: &str = "cluster_log";
const LEGACY_COMMITTED: &str = "committed";
const LEGACY_EXECUTED: &str = "executed";

pub(crate) async fn new<P: ServerPlatform>(
    platform: Arc<P>,
    config: &Config,
    mut shutdown_receiver: broadcast::Receiver<()>,
) -> ServerResult<ServerDb<P>> {
    platform.fs().create_dir_all(&config.data_dir)?;
    let db_name = format!("{}/{}", config.data_dir, SERVER_DB_FILE);
    let db = ServerDb::new(platform, &db_name, config.token_expiry_seconds)?;

    db.db
        .set_storage_config(crate::config::server_storage(config));

    let admin = if let Some(admin_id) = db.find_user_id(&config.admin).await? {
        admin_id
    } else {
        let admin_password = Password::create(&config.admin, &config.admin);
        let admin = ServerUser {
            db_id: None,
            username: config.admin.clone(),
            password: admin_password.password.to_vec(),
            salt: admin_password.user_salt.to_vec(),
        };
        db.insert_user(admin).await?
    };

    db.db.transaction_mut(|t| {
        t.query_mut(QueryBuilder::insert().aliases(ADMIN).ids(admin).query())
    })?;

    let expiry = config.token_expiry_seconds;

    if let Err(e) = db.remove_expired_tokens().await {
        crate::warn!("Token cleanup on startup failed: {e:?}");
    }

    let cleanup_db = db.clone();
    tokio::spawn(async move {
        let clock = cleanup_db.platform.clock().clone();
        let mut next = clock.instant();
        loop {
            next += Duration::from_secs(expiry);
            tokio::select! {
                () = clock.sleep_until(next) => {
                    if let Err(e) = cleanup_db
                        .remove_expired_tokens()
                        .await
                    {
                        crate::warn!("Token cleanup failed: {e:?}");
                    }
                }
                _ = shutdown_receiver.recv() => {
                    break;
                }
            }
        }
    });

    Ok(db)
}

impl<P: ServerPlatform> ServerDb<P> {
    pub(crate) fn new(
        platform: Arc<P>,
        name: &str,
        token_expiry_seconds: u64,
    ) -> ServerResult<Self> {
        let db = DbImpl::with_data(ServerStorage::with_platform(platform.clone(), name)?)?;
        crate::utilities::log_migration(name, &db);

        db.transaction_mut(|t| -> ServerResult<()> {
            let indexes: Vec<String> = t.query(QueryBuilder::select().indexes().query())?.elements
                [0]
            .values
            .iter()
            .map(|kv| kv.key.to_string())
            .collect();

            for index in [USERNAME, TOKEN, SESSION, TOMBSTONE] {
                if !indexes.iter().any(|i| i == index) {
                    t.query_mut(QueryBuilder::insert().index(index).query())?;
                }
            }

            if catalog_entry_exists(t, QueryBuilder::select().ids(LEGACY_CLUSTER_LOG).query())? {
                t.query_mut(
                    QueryBuilder::remove()
                        .search()
                        .from(LEGACY_CLUSTER_LOG)
                        .query(),
                )?;
            }

            for index in [LEGACY_COMMITTED, LEGACY_EXECUTED] {
                if indexes.iter().any(|i| i == index) {
                    t.query_mut(QueryBuilder::remove().index(index).query())?;
                }
            }

            for alias in [USERS, DBS, DASHBOARDS, PUBLIC_DASHBOARDS] {
                if !catalog_entry_exists(t, QueryBuilder::select().ids(alias).query())? {
                    t.query_mut(QueryBuilder::insert().nodes().aliases(alias).query())?;
                }
            }

            // Give owners of dashboards created before sharing their admin role, remove in later versions
            let dashboards = t
                .query(
                    QueryBuilder::select()
                        .values([OWNER])
                        .search()
                        .from(DASHBOARDS)
                        .where_()
                        .neighbor()
                        .query(),
                )?
                .elements;
            for dashboard in dashboards {
                let Some(owner) = dashboard.values.first() else {
                    return Err(storage_error(&format!(
                        "Dashboard {} is missing '{OWNER}'",
                        dashboard.id.0
                    )));
                };
                let has_role = t
                    .query(
                        QueryBuilder::search()
                            .to(dashboard.id)
                            .where_()
                            .distance(1)
                            .and()
                            .keys(ROLE)
                            .query(),
                    )?
                    .result
                    != 0;
                let owner = t
                    .query(
                        QueryBuilder::search()
                            .index(USERNAME)
                            .value(owner.value.to_string())
                            .query(),
                    )?
                    .elements
                    .first()
                    .map(|e| e.id);
                if let Some(owner) = owner
                    && !has_role
                {
                    t.query_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(owner)
                            .to(dashboard.id)
                            .values_uniform([(ROLE, DbUserRole::Admin).into()])
                            .query(),
                    )?;
                }
            }

            // Remove all old user tokens still on users from previous db version, remove in later versions
            if catalog_entry_exists(t, QueryBuilder::select().values(TOKEN).ids(ADMIN).query())? {
                t.query_mut(QueryBuilder::remove().index(TOKEN).query())?;
                t.query_mut(
                    QueryBuilder::remove()
                        .values(TOKEN)
                        .search()
                        .from(USERS)
                        .where_()
                        .neighbor()
                        .query(),
                )?;
                t.query_mut(QueryBuilder::insert().index(TOKEN).query())?;
            }

            //Populate created field for existing databases, remove in later versions
            t.query_mut(
                QueryBuilder::insert()
                    .values_uniform([(CREATED, 0_u64).into()])
                    .search()
                    .from(DBS)
                    .where_()
                    .neighbor()
                    .and()
                    .not()
                    .keys(CREATED)
                    .query(),
            )?;

            Ok(())
        })?;

        Ok(Self {
            db: Arc::new(db),
            token_expiry_seconds,
            platform,
            index: 0,
        })
    }

    /// The handle that stamps its writes with the log `index`.
    pub(crate) fn at(&self, index: u64) -> Self {
        Self {
            index,
            ..self.clone()
        }
    }

    fn now(&self) -> u64 {
        now_secs(self.platform.clock())
    }

    fn stamp(
        &self,
        t: &mut TransactionMut<ServerStorage<P>>,
        id: impl Into<QueryId>,
    ) -> ServerResult<()> {
        if self.index != 0 {
            t.query_mut(
                QueryBuilder::insert()
                    .values([[(STAMP, self.index).into()]])
                    .ids(id.into())
                    .query(),
            )?;
        }
        Ok(())
    }

    fn stamp_barrier(&self, t: &mut TransactionMut<ServerStorage<P>>) {
        if self.index != 0 {
            t.set_stamp(self.index);
        }
    }

    fn bury(
        &self,
        t: &mut TransactionMut<ServerStorage<P>>,
        resources: &[Resource],
    ) -> ServerResult<()> {
        if self.index != 0 {
            for resource in resources {
                set_tombstone(t, resource, self.index)?;
                if matches!(resource, Resource::Db(_)) {
                    mark_purge(t, resource, false)?;
                }
            }
        }
        Ok(())
    }

    fn node_stamp(&self, query: SearchQuery, resource: &Resource) -> ServerResult<u64> {
        let node = self.db.query(QueryBuilder::select().ids(query).query())?;
        match node.elements.first() {
            Some(node) => Ok(stamp_of(node)),
            None => self.tombstone_stamp(resource),
        }
    }

    fn tombstone_stamp(&self, resource: &Resource) -> ServerResult<u64> {
        let tombstone = self.db.query(
            QueryBuilder::select()
                .ids(tombstone_query(resource))
                .query(),
        )?;
        Ok(tombstone.elements.first().map(stamp_of).unwrap_or_default())
    }

    /// The stamp of the removal of the resource, 0 if none was removed with a stamp.
    pub(crate) async fn tombstone(&self, resource: Resource) -> ServerResult<u64> {
        self.tombstone_stamp(&resource)
    }

    /// Replaces the content with the server db at `source`, the db stays in its `file`.
    pub(crate) async fn replace(&self, source: &Path, file: &Path) -> ServerResult<()> {
        let fs = self.platform.fs();
        let temp = file.with_extension("replacing");
        let live = file.with_extension("replaced");
        copy_durable(fs, source, &temp, &live)?;
        let valid = ServerStorage::with_platform(self.platform.clone(), &temp.to_string_lossy())
            .and_then(DbImpl::with_data)
            .map(|_| ());
        if let Err(e) = valid {
            remove_file_if_exists(fs, &temp)?;
            remove_file_if_exists(fs, &wal_file(&temp))?;
            return Err(e.into());
        }

        // WHY: an open file cannot be replaced on every platform, the db moves to a copy meanwhile.
        let replaced = fs
            .copy(&temp, &live)
            .map_err(ServerError::from)
            .and_then(|_| {
                self.db
                    .restore(&live.to_string_lossy())
                    .map_err(ServerError::from)
            })
            .and_then(|()| rename_durable(fs, &temp, file));
        let restored = self.db.restore(&file.to_string_lossy());
        for path in [&temp, &live, &wal_file(&temp), &wal_file(&live)] {
            remove_file_if_exists(fs, path)?;
        }
        replaced?;
        restored.map_err(ServerError::from)
    }

    /// Records the removal of the resource at `stamp`.
    pub(crate) async fn set_tombstone(&self, resource: &Resource, stamp: u64) -> ServerResult<()> {
        self.db
            .transaction_mut(|t| set_tombstone(t, resource, stamp))
    }

    pub(crate) async fn barrier_stamp(&self) -> ServerResult<u64> {
        Ok(self.db.transaction(|t| t.stamp())?)
    }

    pub(crate) async fn user_stamp(&self, username: &str) -> ServerResult<u64> {
        let resource = Resource::User(username.to_string());
        self.node_stamp(resource_query(&resource), &resource)
    }

    pub(crate) async fn db_meta_stamp(&self, name: &DbName) -> ServerResult<u64> {
        let resource = Resource::DbMeta(name.clone());
        self.node_stamp(resource_query(&resource), &resource)
    }

    pub(crate) async fn dashboard_stamp(&self, owner: &str, name: &str) -> ServerResult<u64> {
        let resource = Resource::Dashboard(owner.to_string(), name.to_string());
        self.node_stamp(resource_query(&resource), &resource)
    }

    /// Stamps the record of the resource at `stamp`, a missing one with its tombstone.
    pub(crate) async fn set_stamp(&self, resource: &Resource, stamp: u64) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            let record = t.query(resource_query(resource))?;
            if record.result == 0 {
                return set_tombstone(t, resource, stamp);
            }
            t.query_mut(
                QueryBuilder::insert()
                    .values([[(STAMP, stamp).into()]])
                    .ids(record)
                    .query(),
            )?;
            Ok(())
        })
    }

    pub(crate) async fn db_count(&self) -> ServerResult<u64> {
        Ok(self
            .db
            .query(QueryBuilder::select().edge_count_from().ids(DBS).query())?
            .result)
    }

    pub(crate) async fn db_users(&self, db: DbId) -> ServerResult<Vec<DbUser>> {
        let mut users = vec![];

        self.db
            .query(
                QueryBuilder::select()
                    .search()
                    .depth_first()
                    .to(db)
                    .where_()
                    .distance_less_than_or_equal(2)
                    .and()
                    .where_()
                    .keys("role")
                    .or()
                    .keys("password")
                    .query(),
            )?
            .elements
            .into_iter()
            .for_each(|e| {
                if e.id.0 < 0 {
                    users.push(DbUser {
                        username: String::new(),
                        role: (&e.values[0].value).into(),
                    });
                } else {
                    users
                        .last_mut()
                        .expect("Expected at least one user")
                        .username = e.values[0].value.to_string();
                }
            });

        Ok(users)
    }

    pub(crate) async fn dashboard_exists(&self, owner: &str, name: &str) -> ServerResult<bool> {
        Ok(self.db.query(find_dashboard_query(owner, name))?.result != 0)
    }

    pub(crate) async fn dashboard(
        &self,
        owner: &str,
        name: &str,
    ) -> ServerResult<(DbId, ServerDashboard)> {
        read_dashboard(self.db.query(find_dashboard_query(owner, name))?, name)
    }

    /// The dashboard and what `user` may do with it. Without a role the
    /// dashboard is not found, as with databases, unless it is public.
    pub(crate) async fn user_dashboard(
        &self,
        user: DbId,
        owner: &str,
        name: &str,
    ) -> ServerResult<DashboardAccess> {
        self.db.transaction(|t| -> ServerResult<DashboardAccess> {
            let (id, dashboard) =
                read_dashboard(t.query(find_dashboard_query(owner, name))?, name)?;
            let role = role_edges(&t.query(dashboard_edges_query(id))?)
                .into_iter()
                .find(|edge| edge.from == user)
                .map(|edge| edge.role);
            let public = !t.query(public_edge_query(id))?.ids().is_empty();
            match (role, public) {
                (Some(role), _) => Ok(DashboardAccess {
                    id,
                    dashboard,
                    role,
                    member: true,
                    public,
                }),
                (None, true) => Ok(DashboardAccess {
                    id,
                    dashboard,
                    role: DbUserRole::Read,
                    member: false,
                    public,
                }),
                (None, false) => Err(dashboard_not_found(name)),
            }
        })
    }

    /// Whether the dashboard is public.
    pub(crate) async fn dashboard_public(&self, dashboard: DbId) -> ServerResult<bool> {
        Ok(!self
            .db
            .query(public_edge_query(dashboard))?
            .ids()
            .is_empty())
    }

    /// Dashboards `user` has a role on (owned and shared) and the public
    /// ones, without their (possibly large) configs, sorted by owner and name.
    pub(crate) async fn user_dashboards(&self, user: DbId) -> ServerResult<Vec<DashboardSummary>> {
        let mut dashboards = self
            .db
            .transaction(|t| -> ServerResult<Vec<DashboardSummary>> {
                let all: HashSet<DbId> =
                    t.query(all_dashboards_query())?.ids().into_iter().collect();
                let public: HashSet<DbId> = t
                    .query(public_dashboards_query())?
                    .ids()
                    .into_iter()
                    .collect();
                let roles: Vec<RoleEdge> = role_edges(&t.query(user_edges_query(user))?)
                    .into_iter()
                    .filter(|edge| all.contains(&edge.to))
                    .collect();
                let member: HashMap<DbId, DbUserRole> =
                    roles.iter().map(|edge| (edge.to, edge.role)).collect();
                let ids: Vec<DbId> = member
                    .keys()
                    .copied()
                    .chain(public.iter().copied().filter(|id| !member.contains_key(id)))
                    .collect();

                if ids.is_empty() {
                    return Ok(vec![]);
                }

                let listings: Vec<DashboardListing> = t
                    .query(
                        QueryBuilder::select()
                            .elements::<DashboardListing>()
                            .ids(ids)
                            .query(),
                    )
                    .and_then(QueryResult::try_into)
                    .map_err(corrupt)?;

                Ok(listings
                    .into_iter()
                    .map(|listing| {
                        let role = listing.db_id.and_then(|id| member.get(&id).copied());
                        summary(
                            listing,
                            role.unwrap_or(DbUserRole::Read),
                            role.is_some(),
                            &public,
                        )
                    })
                    .collect())
            })?;
        dashboards.sort_by(|a, b| (&a.owner, &a.name).cmp(&(&b.owner, &b.name)));
        Ok(dashboards)
    }

    /// Every dashboard for server admins, who act as their owners, sorted by
    /// owner and name.
    pub(crate) async fn dashboards(&self) -> ServerResult<Vec<DashboardSummary>> {
        let mut dashboards = self
            .db
            .transaction(|t| -> ServerResult<Vec<DashboardSummary>> {
                let public: HashSet<DbId> = t
                    .query(public_dashboards_query())?
                    .ids()
                    .into_iter()
                    .collect();
                let listings: Vec<DashboardListing> = t
                    .query(
                        QueryBuilder::select()
                            .elements::<DashboardListing>()
                            .search()
                            .from(DASHBOARDS)
                            .where_()
                            .neighbor()
                            .query(),
                    )
                    .and_then(QueryResult::try_into)
                    .map_err(corrupt)?;
                Ok(listings
                    .into_iter()
                    .map(|listing| summary(listing, DbUserRole::Admin, true, &public))
                    .collect())
            })?;
        dashboards.sort_by(|a, b| (&a.owner, &a.name).cmp(&(&b.owner, &b.name)));
        Ok(dashboards)
    }

    /// Makes the dashboard public or private. Users who can no longer see a
    /// private dashboard lose it as their home.
    pub(crate) async fn set_dashboard_public(
        &self,
        dashboard: DbId,
        public: bool,
    ) -> ServerResult<()> {
        self.db.transaction_mut(|t| -> ServerResult<()> {
            let edges: Vec<DbId> = t.query(public_edge_query(dashboard))?.ids();

            match (public, edges.is_empty()) {
                (true, true) => {
                    t.query_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(PUBLIC_DASHBOARDS)
                            .to(dashboard)
                            .query(),
                    )?;
                }
                (false, false) => {
                    t.query_mut(QueryBuilder::remove().ids(edges).query())?;
                    remove_guest_homes(t, dashboard)?;
                }
                _ => {}
            }
            self.stamp(t, dashboard)
        })
    }

    /// Users with a role on the dashboard (including its owner) by name.
    pub(crate) async fn dashboard_users(&self, dashboard: DbId) -> ServerResult<Vec<DbUser>> {
        let mut users = self.db.transaction(|t| -> ServerResult<Vec<DbUser>> {
            let edges = t.query(
                QueryBuilder::select()
                    .values([ROLE])
                    .search()
                    .to(dashboard)
                    .where_()
                    .distance(1)
                    .and()
                    .keys(ROLE)
                    .query(),
            )?;

            edges
                .elements
                .iter()
                .map(|edge| {
                    let username = t
                        .query(
                            QueryBuilder::select()
                                .values(USERNAME)
                                .ids(edge.from)
                                .query(),
                        )?
                        .elements[0]
                        .values[0]
                        .value
                        .to_string();
                    Ok(DbUser {
                        username,
                        role: (&edge.values[0].value).into(),
                    })
                })
                .collect()
        })?;
        users.sort_by(|a, b| a.username.cmp(&b.username));
        Ok(users)
    }

    /// Adds or changes the role of `user` on the dashboard.
    pub(crate) async fn insert_dashboard_user(
        &self,
        dashboard: DbId,
        user: DbId,
        role: DbUserRole,
    ) -> ServerResult<()> {
        self.db.transaction_mut(|t| -> ServerResult<()> {
            let existing = role_edges(&t.query(dashboard_edges_query(dashboard))?)
                .into_iter()
                .find(|edge| edge.from == user);

            if let Some(edge) = existing {
                t.query_mut(
                    QueryBuilder::insert()
                        .values([[(ROLE, role).into()]])
                        .ids(edge.id)
                        .query(),
                )?;
            } else {
                t.query_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from(user)
                        .to(dashboard)
                        .values_uniform([(ROLE, role).into()])
                        .query(),
                )?;
            }
            self.stamp(t, dashboard)
        })
    }

    /// Removes the role of `user` on the dashboard, and the dashboard as the
    /// user's home with it unless it is public (so the user still sees it).
    pub(crate) async fn remove_dashboard_user(
        &self,
        dashboard: DbId,
        user: DbId,
    ) -> ServerResult<()> {
        self.db.transaction_mut(|t| -> ServerResult<()> {
            let public = !t.query(public_edge_query(dashboard))?.ids().is_empty();
            let edges: Vec<DbId> = t
                .query(dashboard_edges_query(dashboard))?
                .elements
                .into_iter()
                .filter(|edge| edge.from == user)
                .filter(|edge| !public || !has_key(edge, HOME_DASHBOARD))
                .map(|edge| edge.id)
                .collect();

            if !edges.is_empty() {
                t.query_mut(QueryBuilder::remove().ids(edges).query())?;
            }
            self.stamp(t, dashboard)
        })
    }

    /// The dashboard `user` opens by default, if any.
    pub(crate) async fn home_dashboard(&self, user: DbId) -> ServerResult<Option<DashboardName>> {
        self.db
            .transaction(|t| -> ServerResult<Option<DashboardName>> {
                let Some(edge) = t.query(home_edges_query(user))?.elements.into_iter().next()
                else {
                    return Ok(None);
                };
                let dashboard = &t
                    .query(
                        QueryBuilder::select()
                            .values([OWNER, NAME])
                            .ids(edge.to)
                            .query(),
                    )?
                    .elements[0];
                Ok(Some(DashboardName {
                    owner: dashboard.values[0].value.to_string(),
                    name: dashboard.values[1].value.to_string(),
                }))
            })
    }

    /// Replaces the home dashboard of `user`; `None` clears it.
    pub(crate) async fn set_home_dashboard(
        &self,
        user: DbId,
        dashboard: Option<DbId>,
    ) -> ServerResult<()> {
        self.db.transaction_mut(|t| -> ServerResult<()> {
            let existing: Vec<DbId> = t
                .query(home_edges_query(user))?
                .elements
                .into_iter()
                .map(|edge| edge.id)
                .collect();

            if !existing.is_empty() {
                t.query_mut(QueryBuilder::remove().ids(existing).query())?;
            }

            if let Some(dashboard) = dashboard {
                t.query_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from(user)
                        .to(dashboard)
                        .values_uniform([(HOME_DASHBOARD, true).into()])
                        .query(),
                )?;
            }
            self.stamp(t, user)
        })
    }

    pub(crate) async fn remove_dashboard(&self, owner: &str, name: &str) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            t.query_mut(
                QueryBuilder::remove()
                    .search()
                    .from(DASHBOARDS)
                    .where_()
                    .neighbor()
                    .and()
                    .key(OWNER)
                    .value(owner)
                    .and()
                    .key(NAME)
                    .value(name)
                    .query(),
            )?;
            self.bury(
                t,
                &[Resource::Dashboard(owner.to_string(), name.to_string())],
            )
        })
    }

    pub(crate) async fn rename_dashboard(
        &self,
        owner: &str,
        name: &str,
        new_name: &str,
        updated: u64,
    ) -> ServerResult<()> {
        self.db.transaction_mut(|t| -> ServerResult<()> {
            let (_, mut dashboard) =
                read_dashboard(t.query(find_dashboard_query(owner, name))?, name)?;
            // An add or rename applied after the request was checked may have taken the name.
            if t.query(find_dashboard_query(owner, new_name))?.result != 0 {
                return Err(dashboard_exists(new_name));
            }
            dashboard.name = new_name.to_string();
            dashboard.updated = updated;
            let id = save(t, &dashboard)?;
            self.bury(
                t,
                &[Resource::Dashboard(owner.to_string(), name.to_string())],
            )?;
            self.stamp(t, id)
        })
    }

    /// With `create` inserts a new dashboard owned (with the admin role) by
    /// its `owner`; an existing dashboard is an error (a concurrent add won).
    /// Otherwise replaces the config of an existing dashboard.
    pub(crate) async fn save_dashboard(
        &self,
        mut dashboard: ServerDashboard,
        create: bool,
    ) -> ServerResult<()> {
        self.db.transaction_mut(|t| -> ServerResult<()> {
            dashboard.db_id = t
                .query(find_dashboard_query(&dashboard.owner, &dashboard.name))?
                .elements
                .first()
                .map(|e| e.id);

            match (create, dashboard.db_id) {
                (true, Some(_)) => return Err(dashboard_exists(&dashboard.name)),
                // A remove or rename applied after the request was checked.
                (false, None) => return Err(dashboard_not_found(&dashboard.name)),
                _ => {}
            }

            if create {
                let owner = t
                    .query(
                        QueryBuilder::search()
                            .index(USERNAME)
                            .value(&dashboard.owner)
                            .query(),
                    )?
                    .elements
                    .first()
                    .map(|e| e.id)
                    .ok_or_else(|| user_not_found(&dashboard.owner))?;
                let id = t
                    .query_mut(QueryBuilder::insert().element(&dashboard).query())?
                    .elements[0]
                    .id;
                t.query_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([QueryId::from(owner), DASHBOARDS.into()])
                        .to(id)
                        .values([vec![(ROLE, DbUserRole::Admin).into()], vec![]])
                        .query(),
                )?;
                self.stamp(t, id)
            } else {
                let id = save(t, &dashboard)?;
                self.stamp(t, id)
            }
        })
    }

    /// All databases sorted by owner and name.
    pub(crate) async fn dbs(&self) -> ServerResult<Vec<Database>> {
        let mut dbs: Vec<Database> = self
            .db
            .query(
                QueryBuilder::select()
                    .elements::<Database>()
                    .search()
                    .from(DBS)
                    .where_()
                    .neighbor()
                    .query(),
            )
            .and_then(QueryResult::try_into)
            .map_err(corrupt)?;
        dbs.sort_by(|a, b| (&a.owner, &a.db).cmp(&(&b.owner, &b.db)));
        Ok(dbs)
    }

    pub(crate) async fn find_user_db_id(
        &self,
        user: DbId,
        owner: &str,
        db: &str,
    ) -> ServerResult<Option<DbId>> {
        Ok(self
            .db
            .query(find_user_db_query(user, owner, db))?
            .elements
            .first()
            .map(|e| e.id))
    }

    pub(crate) async fn find_token_id(&self, token: &str) -> ServerResult<Option<DbId>> {
        Ok(self
            .db
            .query(QueryBuilder::search().index(TOKEN).value(token).query())?
            .elements
            .first()
            .map(|e| e.id))
    }

    pub(crate) async fn find_user_id(&self, username: &str) -> ServerResult<Option<DbId>> {
        Ok(self
            .db
            .query(
                QueryBuilder::search()
                    .index(USERNAME)
                    .value(username)
                    .query(),
            )?
            .elements
            .first()
            .map(|e| e.id))
    }

    pub(crate) async fn insert_db(&self, owner: DbId, db: Database) -> ServerResult<DbId> {
        self.db.transaction_mut(|t| {
            let id = t
                .query_mut(QueryBuilder::insert().element(&db).query())?
                .elements[0]
                .id;
            t.query_mut(
                QueryBuilder::insert()
                    .edges()
                    .from([QueryId::from(owner), DBS.into()])
                    .to(id)
                    .values([vec![(ROLE, DbUserRole::Admin).into()], vec![]])
                    .query(),
            )?;
            self.stamp(t, id)?;
            Ok(id)
        })
    }

    pub(crate) async fn insert_db_user(
        &self,
        db: DbId,
        user: DbId,
        role: DbUserRole,
    ) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            insert_db_user(t, db.into(), user, role)?;
            self.stamp(t, db)
        })
    }

    /// Saves the `db` renamed from `old` and gives its `new_owner`, if another, the admin role.
    pub(crate) async fn rename_db(
        &self,
        old: &DbName,
        db: &Database,
        new_owner: Option<DbId>,
    ) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            let id = save(t, db)?;
            self.bury(
                t,
                &[Resource::Db(old.clone()), Resource::DbMeta(old.clone())],
            )?;
            if let Some(owner) = new_owner {
                insert_db_user(t, id.clone(), owner, DbUserRole::Admin)?;
            }
            self.stamp(t, id)
        })
    }

    pub(crate) async fn insert_user(&self, user: ServerUser) -> ServerResult<DbId> {
        self.db.transaction_mut(|t| {
            let id = t
                .query_mut(QueryBuilder::insert().element(&user).query())?
                .elements[0]
                .id;
            t.query_mut(QueryBuilder::insert().edges().from(USERS).to(id).query())?;
            self.stamp(t, id)?;
            Ok(id)
        })
    }

    pub(crate) async fn admin_id(&self, token: &str) -> ServerResult<Option<DbId>> {
        self.db.transaction(|t| {
            let (id, expires_at) = token_details(t, token)?;

            if expires_at < self.now() {
                return Ok(None);
            }

            Ok(t.query(QueryBuilder::search().from(id).to(ADMIN).query())?
                .elements
                .iter()
                .skip(1)
                .find(|e| e.id.0 > 0)
                .map(|e| e.id))
        })
    }

    pub(crate) async fn is_db_admin(&self, user: DbId, db: DbId) -> ServerResult<bool> {
        Ok(self
            .db
            .query(
                QueryBuilder::search()
                    .from(user)
                    .to(db)
                    .limit(1)
                    .where_()
                    .distance_less_than_or_equal(2)
                    .and()
                    .key(ROLE)
                    .value(DbUserRole::Admin)
                    .query(),
            )?
            .result
            == 1)
    }

    pub(crate) async fn remove_db(&self, user: DbId, owner: &str, db: &str) -> ServerResult<()> {
        self.unregister_db(user, owner, db, false)
    }

    pub(crate) async fn delete_db(&self, user: DbId, owner: &str, db: &str) -> ServerResult<()> {
        self.unregister_db(user, owner, db, true)
    }

    pub(crate) async fn deleted_dbs(&self) -> ServerResult<Vec<DbName>> {
        self.db.transaction(|t| -> ServerResult<Vec<DbName>> {
            let marked = t.query(
                QueryBuilder::select()
                    .ids(
                        QueryBuilder::search()
                            .elements()
                            .where_()
                            .key(PURGE)
                            .value(true)
                            .query(),
                    )
                    .query(),
            )?;
            let mut deleted = vec![];
            for name in marked.elements.iter().filter_map(tombstone_db) {
                if t.query(records::db_query(&name))?.result == 0 {
                    deleted.push(name);
                }
            }
            Ok(deleted)
        })
    }

    pub(crate) async fn mark_deleted(&self, name: &DbName) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            let resource = Resource::Db(name.clone());
            if t.query(tombstone_query(&resource))?.result == 0 {
                set_tombstone(t, &resource, 0)?;
            }
            mark_purge(t, &resource, true)
        })
    }

    pub(crate) async fn purged(&self, name: &DbName) -> ServerResult<()> {
        self.db
            .transaction_mut(|t| mark_purge(t, &Resource::Db(name.clone()), false))
    }

    fn unregister_db(&self, user: DbId, owner: &str, db: &str, delete: bool) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            let db_id = t
                .query(find_user_db_query(user, owner, db))?
                .elements
                .first()
                .ok_or(db_not_found(db))?
                .id;

            t.query_mut(QueryBuilder::remove().ids(db_id).query())?;
            let name = DbName::new(owner, db);
            self.bury(
                t,
                &[Resource::Db(name.clone()), Resource::DbMeta(name.clone())],
            )?;
            if delete {
                mark_purge(t, &Resource::Db(name), true)?;
            }
            Ok(())
        })
    }

    pub(crate) async fn remove_db_user(&self, db: DbId, user: DbId) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            t.query_mut(
                QueryBuilder::remove()
                    .search()
                    .from(user)
                    .to(db)
                    .limit(1)
                    .where_()
                    .keys(ROLE)
                    .query(),
            )?;
            self.stamp(t, db)
        })
    }

    /// The databases owned by the user.
    pub(crate) async fn owned_dbs(&self, username: &str) -> ServerResult<Vec<DbName>> {
        let user = self.user_id(username).await?;
        Ok(self
            .user_dbs(user)
            .await?
            .into_iter()
            .filter(|(_role, db)| db.owner == username)
            .map(|(_role, db)| db.name())
            .collect())
    }

    /// Removes the user with its tokens, dashboards and the records of the databases it owns.
    pub(crate) async fn remove_user(&self, username: &str) -> ServerResult<()> {
        let user = self.user_id(username).await?;
        self.db.transaction_mut(|t| {
            t.query_mut(remove_tokens_query(user))?;
            t.query_mut(
                QueryBuilder::remove()
                    .search()
                    .from(DASHBOARDS)
                    .where_()
                    .neighbor()
                    .and()
                    .key(OWNER)
                    .value(username)
                    .query(),
            )?;
            t.query_mut(
                QueryBuilder::remove()
                    .search()
                    .from(user)
                    .where_()
                    .neighbor()
                    .and()
                    .key(OWNER)
                    .value(username)
                    .and()
                    .keys(DB)
                    .query(),
            )?;
            t.query_mut(QueryBuilder::remove().ids(user).query())?;
            self.stamp_barrier(t);
            Ok(())
        })
    }

    pub(crate) async fn remove_all_tokens(&self) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            let users = t
                .query(
                    QueryBuilder::search()
                        .from(USERS)
                        .where_()
                        .neighbor()
                        .and()
                        .not()
                        .ids(ADMIN)
                        .query(),
                )?
                .ids();

            for user in users {
                t.query_mut(
                    QueryBuilder::remove()
                        .search()
                        .to(user)
                        .where_()
                        .neighbor()
                        .and()
                        .not()
                        .ids(USERS)
                        .query(),
                )?;
            }

            self.stamp_barrier(t);
            Ok(())
        })
    }

    pub(crate) async fn remove_tokens(&self, user: DbId) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            t.query_mut(remove_tokens_query(user))?;
            self.stamp(t, user)
        })
    }

    pub(crate) async fn save_db(&self, db: &Database) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            let id = save(t, db)?;
            self.stamp(t, id)
        })
    }

    pub(crate) async fn save_token(
        &self,
        user: DbId,
        token: &str,
        agent: String,
        session: String,
    ) -> ServerResult<DbId> {
        let created = self.now();
        let expires_at = created + self.token_expiry_seconds;
        self.db.transaction_mut(|t| -> ServerResult<DbId> {
            let token_id = t
                .query_mut(
                    QueryBuilder::insert()
                        .element(&UserToken {
                            db_id: None,
                            token: token.to_string(),
                            created,
                            expires_at,
                            agent,
                            session,
                        })
                        .query(),
                )?
                .elements[0]
                .id;

            t.query_mut(
                QueryBuilder::insert()
                    .edges()
                    .from(token_id)
                    .to(user)
                    .query(),
            )?;
            self.stamp(t, user)?;

            Ok(token_id)
        })
    }

    pub(crate) async fn save_user(&self, user: ServerUser) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            let id = save(t, &user)?;
            self.stamp(t, id)
        })
    }

    pub(crate) async fn user(&self, username: &str) -> ServerResult<ServerUser> {
        let result = self
            .db
            .query(
                QueryBuilder::select()
                    .elements::<ServerUser>()
                    .search()
                    .index(USERNAME)
                    .value(username)
                    .query(),
            )
            .map_err(corrupt)?;
        let user = result
            .elements
            .first()
            .ok_or_else(|| user_not_found(username))?;
        ServerUser::try_from(user).map_err(corrupt)
    }

    pub(crate) async fn user_name(&self, id: DbId) -> ServerResult<String> {
        Ok(self
            .db
            .query(QueryBuilder::select().values(USERNAME).ids(id).query())
            .map_err(corrupt)?
            .elements[0]
            .values[0]
            .value
            .to_string())
    }

    pub(crate) async fn user_by_id(&self, id: DbId) -> ServerResult<ServerUser> {
        self.db
            .query(
                QueryBuilder::select()
                    .elements::<ServerUser>()
                    .ids(id)
                    .query(),
            )
            .and_then(QueryResult::try_into)
            .map_err(corrupt)
    }

    pub(crate) async fn user_db(
        &self,
        user: DbId,
        owner: &str,
        db: &str,
    ) -> ServerResult<Database> {
        let result = self
            .db
            .query(
                QueryBuilder::select()
                    .elements::<Database>()
                    .ids(find_user_db_query(user, owner, db))
                    .query(),
            )
            .map_err(corrupt)?;
        let database = result.elements.first().ok_or_else(|| db_not_found(db))?;
        Database::try_from(database).map_err(corrupt)
    }

    pub(crate) async fn user_db_id(&self, user: DbId, owner: &str, db: &str) -> ServerResult<DbId> {
        self.find_user_db_id(user, owner, db)
            .await?
            .ok_or(db_not_found(db))
    }

    pub(crate) async fn user_db_role(
        &self,
        user: DbId,
        owner: &str,
        db: &str,
    ) -> ServerResult<DbUserRole> {
        Ok((&self
            .db
            .transaction(|t| -> Result<QueryResult, ServerError> {
                let db_id = t
                    .query(find_user_db_query(user, owner, db))?
                    .elements
                    .first()
                    .ok_or(db_not_found(db))?
                    .id;
                Ok(t.query(
                    QueryBuilder::select()
                        .search()
                        .depth_first()
                        .from(user)
                        .to(db_id)
                        .limit(1)
                        .where_()
                        .distance_less_than_or_equal(2)
                        .and()
                        .keys("role")
                        .query(),
                )?)
            })?
            .elements[0]
            .values[0]
            .value)
            .into())
    }

    pub(crate) async fn user_dbs(&self, user: DbId) -> ServerResult<Vec<(DbUserRole, Database)>> {
        let mut dbs = vec![];

        let elements = self
            .db
            .query(
                QueryBuilder::select()
                    .search()
                    .depth_first()
                    .from(user)
                    .where_()
                    .distance(1)
                    .or()
                    .neighbor()
                    .query(),
            )?
            .elements;

        // Each edge precedes its node. Users also point at dashboards (role and
        // home edges), which are skipped.
        let mut role = None;
        for e in elements {
            if e.id.0 < 0 {
                role = e
                    .values
                    .iter()
                    .find(|kv| kv.key == ROLE.into())
                    .map(|kv| DbUserRole::from(&kv.value));
            } else if let Some(role) = role.take()
                && has_key(&e, DB)
            {
                dbs.push((role, Database::from_db_element(&e).map_err(corrupt)?));
            }
        }

        dbs.sort_by(|(_, a), (_, b)| (&a.owner, &a.db).cmp(&(&b.owner, &b.db)));
        Ok(dbs)
    }

    pub(crate) async fn user_count(&self) -> ServerResult<u64> {
        Ok(self
            .db
            .query(QueryBuilder::select().edge_count_from().ids(USERS).query())?
            .result)
    }

    pub(crate) async fn user_id(&self, username: &str) -> ServerResult<DbId> {
        self.find_user_id(username)
            .await?
            .ok_or(user_not_found(username))
    }

    pub(crate) async fn users_with_token(&self) -> ServerResult<u64> {
        Ok(self
            .db
            .query(
                QueryBuilder::search()
                    .from(USERS)
                    .where_()
                    .neighbor()
                    .and()
                    .not()
                    .edge_count_to(1)
                    .query(),
            )?
            .result)
    }

    pub(crate) async fn user_id_from_token(&self, token: &str) -> ServerResult<DbId> {
        self.db.transaction(|t| {
            let (token_id, expires_at) = token_details(t, token)?;

            if expires_at < self.now() {
                return Err(token_expired(token));
            }

            Ok(t.query(
                QueryBuilder::search()
                    .from(token_id)
                    .limit(1)
                    .where_()
                    .neighbor()
                    .query(),
            )?
            .elements
            .first()
            .ok_or_else(|| token_not_found(token))?
            .id)
        })
    }

    pub(crate) async fn user_sessions(&self, user_id: DbId) -> ServerResult<Vec<UserSession>> {
        self.db
            .query(user_sessions_query(user_id, self.now()))
            .and_then(QueryResult::try_into)
            .map_err(corrupt)
    }

    /// All users sorted by name.
    pub(crate) async fn user_statuses(&self) -> ServerResult<Vec<UserStatus>> {
        let now = self.now();
        let mut users = self.db.transaction(|t| -> ServerResult<Vec<UserStatus>> {
            let admin_id = t
                .query(QueryBuilder::select().aliases().ids(ADMIN).query())
                .map_err(corrupt)?
                .elements[0]
                .id;
            t.query(
                QueryBuilder::select()
                    .values([USERNAME])
                    .search()
                    .from(USERS)
                    .where_()
                    .neighbor()
                    .query(),
            )
            .map_err(corrupt)?
            .elements
            .into_iter()
            .map(|e| {
                let sessions: Vec<UserSession> = t
                    .query(user_sessions_query(e.id, now))
                    .and_then(QueryResult::try_into)
                    .map_err(corrupt)?;

                let username = e
                    .values
                    .first()
                    .ok_or_else(|| storage_error(&format!("user {} has no username", e.id.0)))?;

                Ok(UserStatus {
                    username: username.value.to_string(),
                    login: !sessions.is_empty(),
                    admin: e.id == admin_id,
                    sessions,
                })
            })
            .collect::<ServerResult<Vec<UserStatus>>>()
        })?;
        users.sort_by(|a, b| a.username.cmp(&b.username));
        Ok(users)
    }

    pub(crate) async fn remove_expired_tokens(&self) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            let users = t
                .query(
                    QueryBuilder::search()
                        .from(USERS)
                        .where_()
                        .neighbor()
                        .query(),
                )?
                .ids();

            for user in users {
                t.query_mut(
                    QueryBuilder::remove()
                        .search()
                        .to(user)
                        .where_()
                        .neighbor()
                        .and()
                        .not()
                        .ids(USERS)
                        .and()
                        .key(EXPIRES_AT)
                        .less_than(self.now())
                        .query(),
                )?;
            }

            Ok(())
        })
    }

    /// Removes the token, only if it belongs to `user` when given.
    pub(crate) async fn remove_token(&self, user: Option<DbId>, token: &str) -> ServerResult<()> {
        self.db.transaction_mut(|t| match user {
            Some(user) => {
                t.query_mut(
                    QueryBuilder::remove()
                        .search()
                        .to(user)
                        .where_()
                        .neighbor()
                        .and()
                        .key(TOKEN)
                        .value(token)
                        .query(),
                )?;
                self.stamp(t, user)
            }
            None => {
                t.query_mut(
                    QueryBuilder::remove()
                        .search()
                        .index(TOKEN)
                        .value(token)
                        .query(),
                )?;
                self.stamp_barrier(t);
                Ok(())
            }
        })
    }

    pub(crate) async fn remove_tokens_except(&self, user: DbId, token: &str) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            t.query_mut(
                QueryBuilder::remove()
                    .search()
                    .to(user)
                    .where_()
                    .neighbor()
                    .and()
                    .not()
                    .ids(USERS)
                    .and()
                    .not()
                    .key(TOKEN)
                    .value(token)
                    .query(),
            )?;

            self.stamp(t, user)
        })
    }

    /// Removes the session, only if it belongs to `user` when given.
    pub(crate) async fn remove_session(
        &self,
        user: Option<DbId>,
        session: String,
    ) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            let removed = match user {
                Some(user) => t.query_mut(
                    QueryBuilder::remove()
                        .search()
                        .to(user)
                        .where_()
                        .neighbor()
                        .and()
                        .key(SESSION)
                        .value(&session)
                        .query(),
                )?,
                None => t.query_mut(
                    QueryBuilder::remove()
                        .search()
                        .index(SESSION)
                        .value(&session)
                        .query(),
                )?,
            };

            if removed.result == 0 {
                return Err(session_not_found(&session));
            }

            match user {
                Some(user) => self.stamp(t, user),
                None => {
                    self.stamp_barrier(t);
                    Ok(())
                }
            }
        })
    }
}

fn catalog_entry_exists(t: &impl ReadQuery, query: impl agdb::Query) -> ServerResult<bool> {
    match t.query(query) {
        Ok(_) => Ok(true),
        Err(error)
            if matches!(error.category, DbErrorCategory::Db | DbErrorCategory::Query)
                && error.ty == DbErrorType::NotFound =>
        {
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

/// Removes the home edges to a private dashboard of the users without a role on it.
fn remove_guest_homes<S: agdb::StorageData>(
    t: &mut TransactionMut<S>,
    dashboard: DbId,
) -> ServerResult<()> {
    let incoming = t
        .query(
            QueryBuilder::select()
                .search()
                .to(dashboard)
                .where_()
                .distance(1)
                .query(),
        )?
        .elements;
    let members: Vec<DbId> = incoming
        .iter()
        .filter(|edge| has_key(edge, ROLE))
        .map(|edge| edge.from)
        .collect();
    let homes: Vec<DbId> = incoming
        .iter()
        .filter(|edge| has_key(edge, HOME_DASHBOARD) && !members.contains(&edge.from))
        .map(|edge| edge.id)
        .collect();
    if !homes.is_empty() {
        t.query_mut(QueryBuilder::remove().ids(homes).query())?;
    }
    Ok(())
}

fn wal_file(file: &Path) -> PathBuf {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    file.with_file_name(format!(".{name}"))
}

fn stamp_of(element: &DbElement) -> u64 {
    element
        .values
        .iter()
        .find(|kv| kv.key == STAMP.into())
        .and_then(|kv| kv.value.to_u64().ok())
        .unwrap_or_default()
}

fn resource_query(resource: &Resource) -> SearchQuery {
    match resource {
        Resource::User(name) => QueryBuilder::search().index(USERNAME).value(name).query(),
        Resource::Db(_) => tombstone_query(resource),
        Resource::DbMeta(name) => QueryBuilder::search()
            .from(DBS)
            .where_()
            .neighbor()
            .and()
            .key(OWNER)
            .value(&name.owner)
            .and()
            .key(DB)
            .value(&name.db)
            .query(),
        Resource::Dashboard(owner, name) => QueryBuilder::search()
            .from(DASHBOARDS)
            .where_()
            .neighbor()
            .and()
            .key(OWNER)
            .value(owner)
            .and()
            .key(NAME)
            .value(name)
            .query(),
    }
}

fn tombstone_query(resource: &Resource) -> SearchQuery {
    QueryBuilder::search()
        .index(TOMBSTONE)
        .value(AgdbSerialize::serialize(resource))
        .query()
}

fn mark_purge<S: agdb::StorageData>(
    t: &mut TransactionMut<S>,
    resource: &Resource,
    purge: bool,
) -> ServerResult<()> {
    t.query_mut(
        QueryBuilder::insert()
            .values_uniform([(PURGE, purge).into()])
            .ids(tombstone_query(resource))
            .query(),
    )?;
    Ok(())
}

fn tombstone_db(element: &DbElement) -> Option<DbName> {
    element
        .values
        .iter()
        .find(|kv| kv.key == TOMBSTONE.into())
        .and_then(|kv| Resource::deserialize(kv.value.bytes().ok()?).ok())
        .and_then(|resource| match resource {
            Resource::Db(name) => Some(name),
            _ => None,
        })
}

fn set_tombstone<S: agdb::StorageData>(
    t: &mut TransactionMut<S>,
    resource: &Resource,
    stamp: u64,
) -> ServerResult<()> {
    let existing = t.query(tombstone_query(resource))?;
    if existing.result != 0 {
        t.query_mut(
            QueryBuilder::insert()
                .values([[(STAMP, stamp).into()]])
                .ids(existing)
                .query(),
        )?;
    } else {
        t.query_mut(
            QueryBuilder::insert()
                .nodes()
                .values([[
                    (TOMBSTONE, AgdbSerialize::serialize(resource)).into(),
                    (STAMP, stamp).into(),
                ]])
                .query(),
        )?;
    }
    Ok(())
}

/// Inserts the element, or updates it when it has an id, returning its id.
fn save<S: agdb::StorageData>(
    t: &mut TransactionMut<S>,
    element: &impl DbType,
) -> ServerResult<QueryId> {
    let inserted = t.query_mut(QueryBuilder::insert().element(element).query())?;
    Ok(element
        .db_id()
        .unwrap_or_else(|| inserted.elements[0].id.into()))
}

fn insert_db_user<S: agdb::StorageData>(
    t: &mut TransactionMut<S>,
    db: QueryId,
    user: DbId,
    role: DbUserRole,
) -> ServerResult<()> {
    let existing_role = t.query(
        QueryBuilder::search()
            .from(user)
            .to(db.clone())
            .limit(1)
            .where_()
            .keys(ROLE)
            .query(),
    )?;

    if existing_role.result == 1 {
        t.query_mut(
            QueryBuilder::insert()
                .values([[(ROLE, role).into()]])
                .ids(existing_role)
                .query(),
        )?;
    } else {
        t.query_mut(
            QueryBuilder::insert()
                .edges()
                .from(user)
                .to(db)
                .values_uniform([(ROLE, role).into()])
                .query(),
        )?;
    }
    Ok(())
}

/// The tokens of the user.
fn remove_tokens_query(user: DbId) -> agdb::RemoveQuery {
    QueryBuilder::remove()
        .search()
        .to(user)
        .where_()
        .neighbor()
        .and()
        .not()
        .ids(USERS)
        .query()
}

fn user_sessions_query(user_id: DbId, now: u64) -> SelectValuesQuery {
    QueryBuilder::select()
        .elements::<UserSession>()
        .search()
        .to(user_id)
        .where_()
        .neighbor()
        .and()
        .key(EXPIRES_AT)
        .greater_than_or_equal(now)
        .query()
}

pub(crate) fn dashboard_exists(name: &str) -> ServerError {
    ServerError::new(
        StatusCode::CONFLICT,
        &format!("dashboard already exists: {name}"),
    )
}

pub(crate) fn dashboard_not_found(name: &str) -> ServerError {
    ServerError::new(
        StatusCode::NOT_FOUND,
        &format!("dashboard not found: {name}"),
    )
}

fn db_not_found(name: &str) -> ServerError {
    ServerError::new(StatusCode::NOT_FOUND, &format!("db not found: {name}"))
}

fn read_dashboard(result: QueryResult, name: &str) -> ServerResult<(DbId, ServerDashboard)> {
    let element = result
        .elements
        .first()
        .ok_or_else(|| dashboard_not_found(name))?;
    let dashboard = ServerDashboard::try_from(element).map_err(corrupt)?;
    Ok((element.id, dashboard))
}

fn corrupt(error: DbError) -> ServerError {
    storage_error(&error.description)
}

fn find_dashboard_query(owner: &str, name: &str) -> SelectValuesQuery {
    QueryBuilder::select()
        .element::<ServerDashboard>()
        .search()
        .from(DASHBOARDS)
        .where_()
        .neighbor()
        .and()
        .key(OWNER)
        .value(owner)
        .and()
        .key(NAME)
        .value(name)
        .query()
}

fn all_dashboards_query() -> SearchQuery {
    QueryBuilder::search()
        .from(DASHBOARDS)
        .where_()
        .neighbor()
        .query()
}

/// The edge that makes the dashboard public, if it is.
fn public_edge_query(dashboard: DbId) -> SearchQuery {
    QueryBuilder::search()
        .from(PUBLIC_DASHBOARDS)
        .to(dashboard)
        .where_()
        .edge()
        .query()
}

fn public_dashboards_query() -> SearchQuery {
    QueryBuilder::search()
        .from(PUBLIC_DASHBOARDS)
        .where_()
        .neighbor()
        .query()
}

fn summary(
    listing: DashboardListing,
    role: DbUserRole,
    member: bool,
    public: &HashSet<DbId>,
) -> DashboardSummary {
    DashboardSummary {
        public: listing.db_id.is_some_and(|id| public.contains(&id)),
        owner: listing.owner,
        name: listing.name,
        updated: listing.updated,
        role,
        member,
    }
}

fn has_key(element: &DbElement, key: &str) -> bool {
    element.values.iter().any(|kv| kv.key == key.into())
}

/// The outgoing edges of a user: roles on dbs and dashboards, and the home
/// dashboard. Each carries its destination in `to`.
fn user_edges_query(user: DbId) -> SelectValuesQuery {
    QueryBuilder::select()
        .search()
        .from(user)
        .where_()
        .distance(1)
        .query()
}

/// The incoming edges of a dashboard: the roles of its users, their homes and
/// the public alias. Far fewer than the outgoing edges of a user.
fn dashboard_edges_query(dashboard: DbId) -> SelectValuesQuery {
    QueryBuilder::select()
        .search()
        .to(dashboard)
        .where_()
        .distance(1)
        .query()
}

/// The home dashboard edge of a user (at most one).
fn home_edges_query(user: DbId) -> SelectValuesQuery {
    QueryBuilder::select()
        .search()
        .from(user)
        .where_()
        .distance(1)
        .and()
        .keys(HOME_DASHBOARD)
        .query()
}

fn role_edges(result: &QueryResult) -> Vec<RoleEdge> {
    result
        .elements
        .iter()
        .filter_map(|edge| {
            let role = edge.values.iter().find(|kv| kv.key == ROLE.into())?;
            Some(RoleEdge {
                id: edge.id,
                from: edge.from,
                to: edge.to,
                role: (&role.value).into(),
            })
        })
        .collect()
}

fn find_user_db_query(user: DbId, owner: &str, db: &str) -> SearchQuery {
    QueryBuilder::search()
        .depth_first()
        .from(user)
        .limit(1)
        .where_()
        .neighbor()
        .and()
        .key(OWNER)
        .value(owner)
        .and()
        .key(DB)
        .value(db)
        .query()
}

fn token_details(t: &impl ReadQuery, token: &str) -> ServerResult<(DbId, u64)> {
    let result = t.query(
        QueryBuilder::select()
            .values(EXPIRES_AT)
            .search()
            .index(TOKEN)
            .value(token)
            .query(),
    )?;
    let element = result
        .elements
        .first()
        .ok_or_else(|| token_not_found(token))?;
    let expiry = element
        .values
        .first()
        .ok_or_else(|| storage_error("Token record is missing its expiry"))?;
    Ok((element.id, expiry.value.to_u64().unwrap_or_default()))
}

fn token_expired(token: &str) -> ServerError {
    ServerError::new(StatusCode::UNAUTHORIZED, &format!("token expired: {token}"))
}

fn token_not_found(token: &str) -> ServerError {
    ServerError::new(StatusCode::NOT_FOUND, &format!("token not found: {token}"))
}

fn session_not_found(session: &str) -> ServerError {
    ServerError::new(
        StatusCode::NOT_FOUND,
        &format!("session not found: {session}"),
    )
}

fn user_not_found(name: &str) -> ServerError {
    ServerError::new(StatusCode::NOT_FOUND, &format!("user not found: {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error_code::ErrorCode;
    use agdb::DbKeyOrder;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_platform;

    const FILE: &str = "/agdb_server.agdb";

    fn raw_db(platform: &Arc<TestPlatform>) -> DbImpl<ServerStorage<TestPlatform>> {
        DbImpl::with_data(ServerStorage::with_platform(platform.clone(), FILE).unwrap()).unwrap()
    }

    fn test_dashboard(owner: &str, name: &str) -> ServerDashboard {
        ServerDashboard {
            db_id: None,
            owner: owner.to_string(),
            name: name.to_string(),
            config: "{}".to_string(),
            updated: 1,
        }
    }

    fn user(username: &str) -> ServerUser {
        ServerUser {
            db_id: None,
            username: username.to_string(),
            password: vec![],
            salt: vec![],
        }
    }

    async fn test_user(db: &ServerDb<TestPlatform>, username: &str) -> DbId {
        db.insert_user(user(username)).await.unwrap()
    }

    async fn dashboard_id(db: &ServerDb<TestPlatform>, owner: &str, name: &str) -> DbId {
        db.dashboard(owner, name).await.unwrap().0
    }

    fn names(dashboards: Vec<DashboardSummary>) -> Vec<String> {
        dashboards
            .into_iter()
            .map(|d| format!("{}/{}:{}", d.owner, d.name, d.role))
            .collect()
    }

    pub(super) async fn fail_each_query<T, F>(
        db: &ServerDb<TestPlatform>,
        mut operation: impl FnMut() -> F,
    ) -> T
    where
        F: Future<Output = ServerResult<T>>,
    {
        use super::query::fault;

        let contents = QueryBuilder::select().search().elements().query();
        let before = db.db.exec(&contents).unwrap();
        let barrier = db.barrier_stamp().await.unwrap();
        let mut index = 0;

        loop {
            let (result, failed) = fault::fail_after(index, operation()).await;
            if !failed {
                assert!(index > 0, "expected the operation to run catalog queries");
                return result.unwrap();
            }

            let error = result
                .err()
                .expect("catalog query failure should propagate");
            assert!(
                error.description.contains(fault::MESSAGE),
                "query {index}: {error:?}"
            );
            assert!(!error.is_deterministic());
            assert_eq!(db.db.exec(&contents).unwrap(), before, "query {index}");
            assert_eq!(db.barrier_stamp().await.unwrap(), barrier, "query {index}");
            index += 1;
        }
    }

    mod save {
        use super::*;

        #[tokio::test]
        async fn save_without_an_id_should_return_the_inserted_id() {
            // GIVEN
            let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();

            // WHEN
            let id = db
                .db
                .transaction_mut(|transaction| save(transaction, &user("owner")))
                .unwrap();

            // THEN
            let stored = db.user("owner").await.unwrap();
            assert_eq!(stored.db_id.map(QueryId::from), Some(id));
        }
    }

    mod server_db {
        use super::*;

        #[tokio::test]
        async fn server_db_dashboard_transactions_should_propagate_query_failures_and_allow_retry()
        {
            // GIVEN
            let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
            test_user(&db, "owner").await;
            let member = test_user(&db, "member").await;
            let guest = test_user(&db, "guest").await;
            let stamped = db.at(42);

            // WHEN
            fail_each_query(&db, || {
                stamped.save_dashboard(test_dashboard("owner", "ops"), true)
            })
            .await;
            let dashboard = dashboard_id(&db, "owner", "ops").await;
            fail_each_query(&db, || {
                stamped.insert_dashboard_user(dashboard, member, DbUserRole::Read)
            })
            .await;
            fail_each_query(&db, || {
                stamped.insert_dashboard_user(dashboard, member, DbUserRole::Write)
            })
            .await;
            fail_each_query(&db, || stamped.set_dashboard_public(dashboard, true)).await;
            fail_each_query(&db, || stamped.set_home_dashboard(guest, Some(dashboard))).await;
            let access = fail_each_query(&db, || db.user_dashboard(member, "owner", "ops")).await;
            let dashboards = fail_each_query(&db, || db.user_dashboards(member)).await;
            let all = fail_each_query(&db, || db.dashboards()).await;
            let users = fail_each_query(&db, || db.dashboard_users(dashboard)).await;
            let home = fail_each_query(&db, || db.home_dashboard(guest)).await;

            // THEN
            assert_eq!(access.role, DbUserRole::Write);
            assert!(access.public);
            assert_eq!(dashboards[0].name, "ops");
            assert_eq!(all[0].name, "ops");
            assert_eq!(users.len(), 2);
            assert_eq!(home.unwrap().name, "ops");

            // WHEN
            fail_each_query(&db, || stamped.set_home_dashboard(guest, Some(dashboard))).await;
            fail_each_query(&db, || stamped.set_dashboard_public(dashboard, false)).await;
            fail_each_query(&db, || stamped.remove_dashboard_user(dashboard, member)).await;
            fail_each_query(&db, || {
                stamped.save_dashboard(test_dashboard("owner", "ops"), false)
            })
            .await;
            fail_each_query(&db, || {
                stamped.rename_dashboard("owner", "ops", "renamed", 2)
            })
            .await;

            // THEN
            assert_eq!(db.home_dashboard(guest).await.unwrap(), None);
            assert_eq!(db.dashboard_stamp("owner", "renamed").await.unwrap(), 42);

            // WHEN
            fail_each_query(&db, || stamped.remove_dashboard("owner", "renamed")).await;

            // THEN
            assert!(db.dashboard("owner", "renamed").await.is_err());
        }

        #[tokio::test]
        async fn server_db_account_and_database_queries_should_propagate_failures_and_allow_retry()
        {
            // GIVEN
            let state = crate::server_state::test_state().await;
            let db = &state.server_db;
            let stamped = db.at(42);
            let name = DbName::new("owner", "data");
            let renamed = DbName::new("member", "data");

            // WHEN
            let owner = fail_each_query(db, || stamped.insert_user(user("owner"))).await;
            let member = fail_each_query(db, || stamped.insert_user(user("member"))).await;
            let id = fail_each_query(db, || {
                stamped.insert_db(
                    owner,
                    Database {
                        owner: name.owner.clone(),
                        db: name.db.clone(),
                        ..Database::default()
                    },
                )
            })
            .await;
            fail_each_query(db, || stamped.insert_db_user(id, member, DbUserRole::Read)).await;
            fail_each_query(db, || stamped.insert_db_user(id, member, DbUserRole::Write)).await;
            fail_each_query(db, || {
                stamped.save_token(owner, "token", "agent".into(), "session".into())
            })
            .await;
            let looked_up = fail_each_query(db, || db.user_id_from_token("token")).await;
            let admin = db.user_id(ADMIN).await.unwrap();
            db.save_token(admin, "admin-token", "agent".into(), "admin-session".into())
                .await
                .unwrap();
            let admin_by_token = fail_each_query(db, || db.admin_id("admin-token")).await;
            let user_name = fail_each_query(db, || db.user_name(owner)).await;
            let owner_by_id = fail_each_query(db, || db.user_by_id(owner)).await;
            let owner_by_name = fail_each_query(db, || db.user("owner")).await;
            let entries_count = fail_each_query(db, || db.db_count()).await;
            let users_count = fail_each_query(db, || db.user_count()).await;
            let owners_count = fail_each_query(db, || db.users_with_token()).await;
            let by_role = fail_each_query(db, || db.user_db(member, "owner", "data")).await;
            let by_id = fail_each_query(db, || db.user_db_id(member, "owner", "data")).await;
            let databases = fail_each_query(db, || db.dbs()).await;
            let is_admin = fail_each_query(db, || db.is_db_admin(owner, id)).await;
            let sessions = fail_each_query(db, || db.user_sessions(owner)).await;
            let users = fail_each_query(db, || db.user_statuses()).await;
            let role = fail_each_query(db, || db.user_db_role(member, "owner", "data")).await;
            let no_role = db.user_db_role(admin, "owner", "data").await.unwrap_err();
            let entries = fail_each_query(db, || db.user_dbs(member)).await;
            let db_users = fail_each_query(db, || db.db_users(id)).await;

            // THEN
            assert_eq!(looked_up, owner);
            assert_eq!(admin_by_token, Some(admin));
            assert_eq!(user_name, "owner");
            assert_eq!(owner_by_id.username, owner_by_name.username);
            assert_eq!(entries_count, 1);
            assert_eq!(users_count, 3);
            assert_eq!(owners_count, 2);
            assert_eq!(no_role.status, db_not_found("data").status);
            assert_eq!(by_role.name(), name);
            assert_eq!(by_id, id);
            assert_eq!(databases[0].name(), name);
            assert!(is_admin);
            assert_eq!(sessions.len(), 1);
            assert_eq!(users.len(), 3);
            assert_eq!(role, DbUserRole::Write);
            assert_eq!(entries[0].1.name(), name);
            assert_eq!(db_users.len(), 2);

            // WHEN
            fail_each_query(db, || stamped.remove_db_user(id, member)).await;
            let replacement = Database {
                db_id: Some(id),
                owner: renamed.owner.clone(),
                db: renamed.db.clone(),
                ..Database::default()
            };
            fail_each_query(db, || stamped.rename_db(&name, &replacement, Some(member))).await;
            fail_each_query(db, || stamped.remove_tokens_except(owner, "token")).await;
            fail_each_query(db, || stamped.remove_token(Some(owner), "absent")).await;
            fail_each_query(db, || stamped.remove_token(None, "absent")).await;
            fail_each_query(db, || stamped.remove_session(Some(owner), "session".into())).await;
            fail_each_query(db, || stamped.remove_session(None, "admin-session".into())).await;
            fail_each_query(db, || stamped.remove_tokens(member)).await;
            fail_each_query(db, || stamped.remove_expired_tokens()).await;
            fail_each_query(db, || stamped.remove_all_tokens()).await;
            fail_each_query(db, || {
                stamped.remove_db(member, &renamed.owner, &renamed.db)
            })
            .await;
            fail_each_query(db, || stamped.remove_user("owner")).await;

            // THEN
            assert_eq!(db.find_token_id("token").await.unwrap(), None);
            assert_eq!(db.find_user_id("owner").await.unwrap(), None);
            assert_eq!(db.db_meta_stamp(&renamed).await.unwrap(), 42);
        }

        #[tokio::test]
        async fn server_db_counts_should_report_missing_catalog_aliases() {
            // GIVEN
            let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
            let owner = test_user(&db, "owner").await;
            db.insert_db(
                owner,
                Database {
                    owner: "owner".into(),
                    db: "data".into(),
                    db_type: DbKind::Memory,
                    ..Database::default()
                },
            )
            .await
            .unwrap();
            assert_eq!(db.db_count().await.unwrap(), 1);
            assert_eq!(db.user_count().await.unwrap(), 1);

            // WHEN
            db.db
                .exec_mut(QueryBuilder::remove().aliases([DBS, USERS]).query())
                .unwrap();
            let databases = db.db_count().await.unwrap_err();
            let users = db.user_count().await.unwrap_err();

            // THEN
            assert!(databases.description.contains(DBS));
            assert!(users.description.contains(USERS));
        }

        #[tokio::test]
        async fn server_db_listing_a_dashboard_with_missing_metadata_should_report_a_storage_error()
        {
            // GIVEN
            let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
            let owner = test_user(&db, "owner").await;
            db.save_dashboard(test_dashboard("owner", "ops"), true)
                .await
                .unwrap();
            let dashboard = dashboard_id(&db, "owner", "ops").await;
            db.db
                .exec_mut(
                    QueryBuilder::remove()
                        .values("updated")
                        .ids(dashboard)
                        .query(),
                )
                .unwrap();

            // WHEN
            let admin_error = db.dashboards().await.unwrap_err();
            let user_error = db.user_dashboards(owner).await.unwrap_err();
            let dashboard_error = db.dashboard("owner", "ops").await.err().unwrap();
            let access_error = db
                .user_dashboard(owner, "owner", "ops")
                .await
                .err()
                .unwrap();
            let rename_error = db
                .rename_dashboard("owner", "ops", "ops2", 1)
                .await
                .unwrap_err();

            // THEN
            for error in [
                admin_error,
                user_error,
                dashboard_error,
                access_error,
                rename_error,
            ] {
                assert_eq!(
                    error.status,
                    StatusCode::from(ErrorCode::StorageError),
                    "{error:?}"
                );
                assert!(error.description.contains("updated"), "{error:?}");
            }
        }

        #[tokio::test]
        async fn server_db_reading_records_with_missing_values_should_report_a_storage_error() {
            // GIVEN: a user without a password, a db without its creation time and a session
            // without its agent
            let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
            let owner = test_user(&db, "owner").await;
            db.db
                .exec_mut(QueryBuilder::insert().aliases(ADMIN).ids(owner).query())
                .unwrap();
            let user_db = db
                .insert_db(
                    owner,
                    Database {
                        db_id: None,
                        db: "mydb".to_string(),
                        owner: "owner".to_string(),
                        db_type: DbKind::Memory,
                        backup: 0,
                        created: 0,
                    },
                )
                .await
                .unwrap();
            let token = db
                .save_token(owner, "token", "agent".to_string(), "session".to_string())
                .await
                .unwrap();
            for (key, id) in [("password", owner), ("created", user_db), ("agent", token)] {
                db.db
                    .exec_mut(QueryBuilder::remove().values(key).ids(id).query())
                    .unwrap();
            }

            // WHEN
            let errors = [
                ("password", db.user("owner").await.err().unwrap()),
                ("password", db.user_by_id(owner).await.err().unwrap()),
                ("created", db.dbs().await.err().unwrap()),
                (
                    "created",
                    db.user_db(owner, "owner", "mydb").await.err().unwrap(),
                ),
                ("created", db.user_dbs(owner).await.err().unwrap()),
                ("agent", db.user_sessions(owner).await.unwrap_err()),
                ("agent", db.user_statuses().await.unwrap_err()),
            ];

            // THEN
            for (key, error) in errors {
                assert_eq!(
                    error.status,
                    StatusCode::from(ErrorCode::StorageError),
                    "{error:?}"
                );
                assert!(error.description.contains(key), "{key}: {error:?}");
            }
        }

        #[tokio::test]
        async fn server_db_reading_a_user_without_a_name_should_report_a_storage_error() {
            // GIVEN
            let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
            let owner = test_user(&db, "owner").await;
            db.db
                .exec_mut(QueryBuilder::insert().aliases(ADMIN).ids(owner).query())
                .unwrap();
            db.db
                .exec_mut(QueryBuilder::remove().values("username").ids(owner).query())
                .unwrap();

            // WHEN
            let errors = [
                db.user_name(owner).await.unwrap_err(),
                db.user_statuses().await.unwrap_err(),
            ];

            // THEN
            for error in errors {
                assert_eq!(
                    error.status,
                    StatusCode::from(ErrorCode::StorageError),
                    "{error:?}"
                );
                assert!(error.description.contains("username"), "{error:?}");
            }
        }

        #[tokio::test]
        async fn server_db_user_statuses_without_the_admin_alias_should_report_a_storage_error() {
            let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
            test_user(&db, "owner").await;

            let error = db.user_statuses().await.unwrap_err();

            assert_eq!(error.status, StatusCode::from(ErrorCode::StorageError));
            assert!(error.description.contains("admin"), "{error:?}");
        }

        #[tokio::test]
        async fn server_db_with_a_missing_public_dashboards_alias_should_report_a_catalog_error() {
            // GIVEN
            let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
            let owner = test_user(&db, "owner").await;
            db.save_dashboard(test_dashboard("owner", "ops"), true)
                .await
                .unwrap();
            let dashboard = dashboard_id(&db, "owner", "ops").await;
            db.db
                .exec_mut(QueryBuilder::remove().aliases(PUBLIC_DASHBOARDS).query())
                .unwrap();

            // WHEN
            let errors = [
                db.dashboard_public(dashboard).await.unwrap_err(),
                db.user_dashboard(owner, "owner", "ops")
                    .await
                    .err()
                    .unwrap(),
                db.user_dashboards(owner).await.unwrap_err(),
                db.dashboards().await.unwrap_err(),
                db.at(10)
                    .set_dashboard_public(dashboard, true)
                    .await
                    .unwrap_err(),
            ];

            // THEN
            let description = format!("Alias '{PUBLIC_DASHBOARDS}' not found");
            for error in errors {
                assert!(error.description.contains(&description), "{error:?}");
                assert!(!error.is_deterministic());
            }
            assert_eq!(db.dashboard_stamp("owner", "ops").await.unwrap(), 0);
        }

        #[tokio::test]
        async fn server_db_with_malformed_records_should_report_the_conversion_errors() {
            // GIVEN
            let state = crate::server_state::test_state().await;
            let db = &state.server_db;
            let owner = test_user(db, "owner").await;
            let token = db
                .save_token(owner, "token", "agent".into(), "session".into())
                .await
                .unwrap();
            db.save_dashboard(test_dashboard("owner", "ops"), true)
                .await
                .unwrap();
            let dashboard = dashboard_id(db, "owner", "ops").await;
            let database = db
                .insert_db(
                    owner,
                    Database {
                        owner: "owner".into(),
                        db: "data".into(),
                        ..Database::default()
                    },
                )
                .await
                .unwrap();
            for (id, property) in [
                (owner, "password"),
                (token, CREATED),
                (dashboard, "updated"),
                (database, "backup"),
            ] {
                db.db
                    .exec_mut(
                        QueryBuilder::insert()
                            .values([[(property, "invalid").into()]])
                            .ids(id)
                            .query(),
                    )
                    .unwrap();
            }

            // WHEN
            let errors = [
                db.user_by_id(owner).await.err().unwrap(),
                db.user_sessions(owner).await.unwrap_err(),
                db.user_statuses().await.unwrap_err(),
                db.user_dashboards(owner).await.unwrap_err(),
                db.user_dbs(owner).await.err().unwrap(),
                db.owned_dbs("owner").await.unwrap_err(),
            ];

            // THEN
            for error in errors {
                assert!(!error.is_deterministic(), "{error:?}");
            }
        }

        mod insert_db {
            use super::*;

            #[tokio::test]
            async fn insert_db_with_a_missing_owner_should_roll_back_and_allow_retry() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let owner = test_user(&db, "owner").await;
                let unknown = DbId(i64::MAX);
                let database = || Database {
                    owner: "owner".into(),
                    db: "data".into(),
                    db_type: DbKind::Memory,
                    ..Database::default()
                };
                let name = database().name();
                let nodes = QueryBuilder::select().node_count().query();
                let before = db.db.exec(&nodes).unwrap().result;
                let stamped = db.at(42);

                // WHEN
                let error = stamped.insert_db(unknown, database()).await.unwrap_err();

                // THEN
                assert!(
                    error
                        .description
                        .contains(&format!("Id '{}' not found", unknown.0))
                );
                assert_eq!(db.db.exec(&nodes).unwrap().result, before);
                assert_eq!(db.db_count().await.unwrap(), 0);
                assert_eq!(db.db_meta_stamp(&name).await.unwrap(), 0);

                // WHEN
                let id = stamped.insert_db(owner, database()).await.unwrap();

                // THEN
                assert_eq!(db.db.exec(&nodes).unwrap().result, before + 1);
                assert_eq!(db.db_count().await.unwrap(), 1);
                assert_eq!(
                    db.user_db_id(owner, &name.owner, &name.db).await.unwrap(),
                    id
                );
                assert_eq!(db.db_meta_stamp(&name).await.unwrap(), 42);
            }
        }

        mod rename_db {
            use super::*;

            #[tokio::test]
            async fn rename_db_with_a_missing_new_owner_should_roll_back_and_allow_retry() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let owner = test_user(&db, "owner").await;
                let new_owner = test_user(&db, "recipient").await;
                let old = DbName::new("owner", "data");
                let new = DbName::new("recipient", "other");
                let id = db
                    .at(10)
                    .insert_db(
                        owner,
                        Database {
                            owner: old.owner.clone(),
                            db: old.db.clone(),
                            ..Database::default()
                        },
                    )
                    .await
                    .unwrap();
                let renamed = Database {
                    db_id: Some(id),
                    owner: new.owner.clone(),
                    db: new.db.clone(),
                    ..Database::default()
                };

                // WHEN
                let missing = DbId(i64::MAX);
                let stamped = db.at(11);
                let error = stamped
                    .rename_db(&old, &renamed, Some(missing))
                    .await
                    .unwrap_err();

                // THEN
                assert!(
                    error
                        .description
                        .contains(&format!("Id '{}' not found", missing.0))
                );
                assert_eq!(db.dbs().await.unwrap()[0].name(), old);
                assert_eq!(db.db_meta_stamp(&old).await.unwrap(), 10);
                for resource in [Resource::Db(old.clone()), Resource::DbMeta(old.clone())] {
                    assert_eq!(db.tombstone(resource).await.unwrap(), 0);
                }

                // WHEN
                stamped
                    .rename_db(&old, &renamed, Some(new_owner))
                    .await
                    .unwrap();

                // THEN
                assert_eq!(db.dbs().await.unwrap()[0].name(), new);
                assert_eq!(
                    db.user_db_id(new_owner, &new.owner, &new.db).await.unwrap(),
                    id
                );
                assert_eq!(db.db_meta_stamp(&new).await.unwrap(), 11);
                for resource in [Resource::Db(old.clone()), Resource::DbMeta(old)] {
                    assert_eq!(db.tombstone(resource).await.unwrap(), 11);
                }
            }
        }

        mod new {
            use super::*;

            #[tokio::test]
            async fn new_with_a_failed_migration_query_should_keep_the_previous_catalog_and_allow_retry()
             {
                // GIVEN
                let platform = Arc::new(test_platform());
                let contents = QueryBuilder::select().search().elements().query();
                let indexes = QueryBuilder::select().indexes().query();
                let (old_catalog, old_indexes) = {
                    let db = raw_db(&platform);
                    for index in [LEGACY_COMMITTED, LEGACY_EXECUTED, TOKEN] {
                        db.exec_mut(QueryBuilder::insert().index(index).query())
                            .unwrap();
                    }
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases([LEGACY_CLUSTER_LOG, USERS, DBS, DASHBOARDS, ADMIN])
                            .query(),
                    )
                    .unwrap();
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[(USERNAME, "owner").into(), (TOKEN, "legacy").into()]])
                            .ids(ADMIN)
                            .query(),
                    )
                    .unwrap();
                    db.exec_mut(QueryBuilder::insert().edges().from(USERS).to(ADMIN).query())
                        .unwrap();
                    let dashboard = db
                        .exec_mut(
                            QueryBuilder::insert()
                                .element(test_dashboard("owner", "ops"))
                                .query(),
                        )
                        .unwrap()
                        .elements[0]
                        .id;
                    db.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(DASHBOARDS)
                            .to(dashboard)
                            .query(),
                    )
                    .unwrap();
                    (db.exec(&contents).unwrap(), db.exec(&indexes).unwrap())
                };

                let mut ordinal = 0;
                let db = loop {
                    // WHEN
                    let (result, failed) =
                        crate::server_db::query::fault::fail_after(ordinal, async {
                            ServerDb::new(platform.clone(), FILE, 3600)
                        })
                        .await;
                    if !failed {
                        break result.unwrap();
                    }

                    // THEN
                    let error = result
                        .err()
                        .expect("catalog migration should report the query failure");
                    assert!(
                        error
                            .description
                            .contains(crate::server_db::query::fault::MESSAGE),
                        "query {ordinal}: {error:?}"
                    );
                    let db = raw_db(&platform);
                    assert_eq!(db.exec(&contents).unwrap(), old_catalog, "query {ordinal}");
                    assert_eq!(db.exec(&indexes).unwrap(), old_indexes, "query {ordinal}");
                    ordinal += 1;
                };

                assert!(ordinal > 0);
                let owner = db.user_id("owner").await.unwrap();
                let dashboard = db.user_dashboard(owner, "owner", "ops").await.unwrap();
                assert_eq!(dashboard.role, DbUserRole::Admin);
                assert!(
                    db.db
                        .exec(QueryBuilder::select().ids(LEGACY_CLUSTER_LOG).query())
                        .is_err()
                );
                assert!(
                    db.db
                        .exec(QueryBuilder::select().values(TOKEN).ids(ADMIN).query())
                        .is_err()
                );
            }

            #[tokio::test]
            async fn new_with_missing_dashboard_metadata_should_roll_back_catalog_setup() {
                // GIVEN
                let platform = Arc::new(test_platform());
                let dashboard = {
                    let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                    test_user(&db, "owner").await;
                    db.save_dashboard(test_dashboard("owner", "ops"), true)
                        .await
                        .unwrap();
                    let dashboard = dashboard_id(&db, "owner", "ops").await;
                    db.db
                        .exec_mut(QueryBuilder::remove().aliases(PUBLIC_DASHBOARDS).query())
                        .unwrap();
                    db.db
                        .exec_mut(QueryBuilder::remove().index(TOMBSTONE).query())
                        .unwrap();
                    db.db
                        .exec_mut(QueryBuilder::remove().values(OWNER).ids(dashboard).query())
                        .unwrap();
                    dashboard
                };

                // WHEN
                let error = ServerDb::new(platform.clone(), FILE, 3600).err().unwrap();

                // THEN
                assert!(error.description.contains(OWNER));
                assert_eq!(
                    error.status,
                    StatusCode::from(crate::error_code::ErrorCode::StorageError)
                );
                {
                    let db = raw_db(&platform);
                    assert!(
                        db.exec(QueryBuilder::select().ids(PUBLIC_DASHBOARDS).query())
                            .is_err()
                    );
                    let indexes = db.exec(QueryBuilder::select().indexes().query()).unwrap();
                    assert!(!has_key(&indexes.elements[0], TOMBSTONE));

                    // WHEN the dashboard owner is repaired
                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[(OWNER, "owner").into()]])
                            .ids(dashboard)
                            .query(),
                    )
                    .unwrap();
                }

                // AND startup is retried
                let db = ServerDb::new(platform, FILE, 3600).unwrap();

                // THEN
                assert_eq!(dashboard_id(&db, "owner", "ops").await, dashboard);
                assert!(!db.dashboard_public(dashboard).await.unwrap());
                let indexes = db
                    .db
                    .exec(QueryBuilder::select().indexes().query())
                    .unwrap();
                assert!(has_key(&indexes.elements[0], TOMBSTONE));
            }

            #[test]
            fn new_with_invalid_storage_contents_should_report_a_storage_error() {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform
                    .fs
                    .write(FILE, "invalid database contents")
                    .unwrap();

                // WHEN
                let error = ServerDb::new(platform, FILE, 3600).err().unwrap();

                // THEN
                assert_eq!(
                    error.status,
                    StatusCode::from(crate::error_code::ErrorCode::StorageError)
                );
            }

            #[test]
            fn new_legacy_cluster_log_should_be_removed() {
                // GIVEN
                let platform = Arc::new(test_platform());
                {
                    let db = raw_db(&platform);
                    db.transaction_mut(|t| -> Result<_, agdb::DbError> {
                        t.exec_mut(QueryBuilder::insert().index(LEGACY_COMMITTED).query())
                            .unwrap();
                        t.exec_mut(QueryBuilder::insert().index(LEGACY_EXECUTED).query())
                            .unwrap();
                        let logs = t
                            .exec_mut(
                                QueryBuilder::insert()
                                    .nodes()
                                    .values([[("index", 1).into()], [("index", 2).into()]])
                                    .query(),
                            )
                            .unwrap();
                        t.exec_mut(
                            QueryBuilder::insert()
                                .nodes()
                                .aliases(LEGACY_CLUSTER_LOG)
                                .query(),
                        )
                        .unwrap();
                        t.exec_mut(
                            QueryBuilder::insert()
                                .edges()
                                .from(LEGACY_CLUSTER_LOG)
                                .to(logs)
                                .query(),
                        )
                        .unwrap();
                        Ok(())
                    })
                    .unwrap();
                }

                // WHEN
                ServerDb::new(platform.clone(), FILE, 3600).unwrap();

                // THEN
                let db = raw_db(&platform);
                let indexes: Vec<String> = db
                    .exec(QueryBuilder::select().indexes().query())
                    .unwrap()
                    .elements[0]
                    .values
                    .iter()
                    .map(|kv| kv.key.to_string())
                    .collect();
                assert!(
                    db.exec(QueryBuilder::select().ids(LEGACY_CLUSTER_LOG).query())
                        .is_err()
                );
                assert!(
                    !indexes
                        .iter()
                        .any(|i| i == LEGACY_COMMITTED || i == LEGACY_EXECUTED)
                );
                let logs = db
                    .exec(
                        QueryBuilder::search()
                            .elements()
                            .where_()
                            .keys("index")
                            .query(),
                    )
                    .unwrap();
                assert!(logs.elements.is_empty());
            }

            #[test]
            fn new_old_token_format_should_be_migrated() {
                let platform = Arc::new(test_platform());

                {
                    let db = raw_db(&platform);
                    db.transaction_mut(|t| {
                        t.exec_mut(QueryBuilder::insert().nodes().aliases(USERS).query())
                            .unwrap();
                        t.exec_mut(QueryBuilder::insert().index(TOKEN).query())
                            .unwrap();
                        let admin = t
                            .exec_mut(
                                QueryBuilder::insert()
                                    .nodes()
                                    .aliases(ADMIN)
                                    .values([[
                                        (USERNAME, "admin").into(),
                                        (TOKEN, "token0").into(),
                                    ]])
                                    .query(),
                            )
                            .unwrap()
                            .ids();
                        let mut users = t
                            .exec_mut(
                                QueryBuilder::insert()
                                    .nodes()
                                    .values([
                                        [(USERNAME, "user1").into(), (TOKEN, "token1").into()],
                                        [(USERNAME, "user2").into(), (TOKEN, "token2").into()],
                                    ])
                                    .query(),
                            )
                            .unwrap()
                            .ids();
                        users.extend(admin);
                        t.exec_mut(QueryBuilder::insert().edges().from(USERS).to(users).query())
                    })
                    .unwrap();
                }

                ServerDb::new(platform.clone(), FILE, 3600).unwrap();

                let db = raw_db(&platform);
                let indexes = db.exec(QueryBuilder::select().indexes().query()).unwrap();
                assert_eq!(indexes.elements[0].values[0], (USERNAME, 3_u64).into());
                assert_eq!(indexes.elements[0].values[1], (SESSION, 0_u64).into());
                assert_eq!(indexes.elements[0].values[2], (TOMBSTONE, 0_u64).into());
                assert_eq!(indexes.elements[0].values[3], (TOKEN, 0_u64).into());
                let result = db
                    .exec(
                        QueryBuilder::search()
                            .elements()
                            .where_()
                            .keys(TOKEN)
                            .query(),
                    )
                    .unwrap();
                assert_eq!(result.result, 0, "{result:?}");
            }

            #[tokio::test]
            async fn new_dashboard_without_owner_role_should_be_migrated() {
                let platform = Arc::new(test_platform());

                {
                    let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                    test_user(&db, "user").await;
                    // WHEN a dashboard saved before owners got their role edge.
                    db.db
                        .transaction_mut(|t| -> Result<_, agdb::DbError> {
                            let id = t
                                .exec_mut(
                                    QueryBuilder::insert()
                                        .element(test_dashboard("user", "old"))
                                        .query(),
                                )
                                .unwrap()
                                .elements[0]
                                .id;
                            t.exec_mut(
                                QueryBuilder::insert()
                                    .edges()
                                    .from(DASHBOARDS)
                                    .to(id)
                                    .query(),
                            )
                            .unwrap();
                            Ok(())
                        })
                        .unwrap();
                }

                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                let user = db.user_id("user").await.unwrap();
                assert_eq!(
                    names(db.user_dashboards(user).await.unwrap()),
                    vec!["user/old:admin"]
                );
                drop(db);
                // AND starting again adds no second role.
                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                let id = dashboard_id(&db, "user", "old").await;
                assert_eq!(db.dashboard_users(id).await.unwrap().len(), 1);
            }

            #[tokio::test]
            async fn new_missing_db_created_should_be_migrated_only() {
                let platform = Arc::new(test_platform());
                let existing_created = 123_u64;

                {
                    let db = raw_db(&platform);
                    db.transaction_mut(|t| {
                        t.exec_mut(QueryBuilder::insert().nodes().aliases(DBS).query())
                            .unwrap();
                        let dbs = t
                            .exec_mut(
                                QueryBuilder::insert()
                                    .nodes()
                                    .values(vec![
                                        vec![
                                            (DB, "db_missing").into(),
                                            (OWNER, "owner").into(),
                                            ("db_type", "memory").into(),
                                            ("backup", 0).into(),
                                        ],
                                        vec![
                                            (DB, "db_existing").into(),
                                            (OWNER, "owner").into(),
                                            ("db_type", "memory").into(),
                                            ("backup", 0).into(),
                                            (CREATED, existing_created).into(),
                                        ],
                                    ])
                                    .query(),
                            )
                            .unwrap();

                        t.exec_mut(QueryBuilder::insert().edges().from(DBS).to(dbs).query())
                    })
                    .unwrap();
                }

                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                let dbs: Vec<Database> = db
                    .db
                    .exec(
                        QueryBuilder::select()
                            .elements::<Database>()
                            .search()
                            .from(DBS)
                            .order_by(DbKeyOrder::Asc(CREATED.into()))
                            .where_()
                            .neighbor()
                            .query(),
                    )
                    .unwrap()
                    .try_into()
                    .unwrap();

                assert_eq!(dbs[0].created, 0_u64);
                assert_eq!(dbs[1].created, 123_u64);
            }
        }

        mod save_dashboard {
            use super::*;

            #[tokio::test]
            async fn save_dashboard_conflicts_should_be_checked_when_applied() {
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                let user = test_user(&db, "user").await;
                db.save_dashboard(test_dashboard("user", "a"), true)
                    .await
                    .unwrap();
                db.save_dashboard(test_dashboard("user", "b"), true)
                    .await
                    .unwrap();

                // WHEN an add that lost a race to another add does not replace it.
                let error = db
                    .save_dashboard(test_dashboard("user", "a"), true)
                    .await
                    .unwrap_err();
                assert_eq!(error.status, StatusCode::CONFLICT);
                db.save_dashboard(test_dashboard("user", "a"), false)
                    .await
                    .unwrap();

                // AND a save that lost a race to a remove does not recreate it.
                let error = db
                    .save_dashboard(test_dashboard("user", "c"), false)
                    .await
                    .unwrap_err();
                assert_eq!(error.status, StatusCode::NOT_FOUND);

                // AND a rename onto a name taken meanwhile does not create a duplicate.
                let error = db.rename_dashboard("user", "a", "b", 2).await.unwrap_err();
                assert_eq!(error.status, StatusCode::CONFLICT);
                assert_eq!(
                    names(db.user_dashboards(user).await.unwrap()),
                    vec!["user/a:admin", "user/b:admin"]
                );
            }
        }

        mod insert_dashboard_user {
            use super::*;

            #[tokio::test]
            async fn insert_dashboard_user_should_share_roles() {
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                let owner = test_user(&db, "owner").await;
                let user = test_user(&db, "user").await;
                db.save_dashboard(test_dashboard("owner", "ops"), true)
                    .await
                    .unwrap();
                db.save_dashboard(test_dashboard("user", "own"), true)
                    .await
                    .unwrap();
                let ops = dashboard_id(&db, "owner", "ops").await;

                assert!(matches!(
                    db.user_dashboard(user, "owner", "ops").await,
                    Err(e) if e.status == StatusCode::NOT_FOUND
                ));

                db.insert_dashboard_user(ops, user, DbUserRole::Read)
                    .await
                    .unwrap();
                db.set_home_dashboard(user, Some(ops)).await.unwrap();
                // WHEN the home edge next to the role edge changes neither the role nor the users.
                db.insert_dashboard_user(ops, user, DbUserRole::Write)
                    .await
                    .unwrap();
                assert_eq!(
                    db.user_dashboard(user, "owner", "ops").await.unwrap().role,
                    DbUserRole::Write
                );
                assert_eq!(
                    names(db.user_dashboards(user).await.unwrap()),
                    vec!["owner/ops:write", "user/own:admin"]
                );
                assert_eq!(
                    db.dashboard_users(ops).await.unwrap(),
                    vec![
                        DbUser {
                            username: "owner".to_string(),
                            role: DbUserRole::Admin,
                        },
                        DbUser {
                            username: "user".to_string(),
                            role: DbUserRole::Write,
                        },
                    ]
                );
                assert_eq!(
                    names(db.user_dashboards(owner).await.unwrap()),
                    vec!["owner/ops:admin"]
                );

                // AND removing the role removes the dashboard as home too.
                db.remove_dashboard_user(ops, user).await.unwrap();
                assert_eq!(db.home_dashboard(user).await.unwrap(), None);
                assert_eq!(
                    names(db.user_dashboards(user).await.unwrap()),
                    vec!["user/own:admin"]
                );
            }
        }

        mod set_home_dashboard {
            use super::*;

            #[tokio::test]
            async fn set_home_dashboard_with_a_missing_target_should_keep_the_previous_home_and_stamp()
             {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let user = test_user(&db, "owner").await;
                db.save_dashboard(test_dashboard("owner", "current"), true)
                    .await
                    .unwrap();
                db.save_dashboard(test_dashboard("owner", "next"), true)
                    .await
                    .unwrap();
                let current = dashboard_id(&db, "owner", "current").await;
                let next = dashboard_id(&db, "owner", "next").await;
                db.at(10)
                    .set_home_dashboard(user, Some(current))
                    .await
                    .unwrap();

                // WHEN
                let missing = DbId(i64::MAX);
                let stamped = db.at(11);
                let error = stamped
                    .set_home_dashboard(user, Some(missing))
                    .await
                    .unwrap_err();

                // THEN
                assert!(
                    error
                        .description
                        .contains(&format!("Id '{}' not found", missing.0))
                );
                assert_eq!(
                    db.home_dashboard(user).await.unwrap().unwrap().name,
                    "current"
                );
                assert_eq!(db.user_stamp("owner").await.unwrap(), 10);

                // WHEN
                stamped.set_home_dashboard(user, Some(next)).await.unwrap();

                // THEN
                assert_eq!(db.home_dashboard(user).await.unwrap().unwrap().name, "next");
                assert_eq!(db.user_stamp("owner").await.unwrap(), 11);
            }

            #[tokio::test]
            async fn set_home_dashboard_should_follow_rename_and_remove() {
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                let user = test_user(&db, "user").await;
                db.save_dashboard(test_dashboard("user", "a"), true)
                    .await
                    .unwrap();
                db.save_dashboard(test_dashboard("user", "b"), true)
                    .await
                    .unwrap();
                let a = dashboard_id(&db, "user", "a").await;
                let b = dashboard_id(&db, "user", "b").await;
                let home = |name: &str| {
                    Some(DashboardName {
                        owner: "user".to_string(),
                        name: name.to_string(),
                    })
                };

                assert_eq!(db.home_dashboard(user).await.unwrap(), None);
                db.set_home_dashboard(user, Some(a)).await.unwrap();
                db.set_home_dashboard(user, Some(b)).await.unwrap();
                assert_eq!(db.home_dashboard(user).await.unwrap(), home("b"));

                // WHEN the home follows a rename and goes with a remove.
                db.rename_dashboard("user", "b", "c", 2).await.unwrap();
                assert_eq!(db.home_dashboard(user).await.unwrap(), home("c"));
                db.remove_dashboard("user", "c").await.unwrap();
                assert_eq!(db.home_dashboard(user).await.unwrap(), None);

                db.set_home_dashboard(user, Some(a)).await.unwrap();
                db.set_home_dashboard(user, None).await.unwrap();
                assert_eq!(db.home_dashboard(user).await.unwrap(), None);
                // AND clearing only removed the home, not the owner's role.
                assert_eq!(
                    names(db.user_dashboards(user).await.unwrap()),
                    vec!["user/a:admin"]
                );
            }
        }

        mod user_dbs {
            use super::*;

            #[tokio::test]
            async fn user_dbs_should_skip_dashboards() {
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                let owner = test_user(&db, "owner").await;
                let user = test_user(&db, "user").await;
                db.insert_db(
                    user,
                    Database {
                        db: "data".to_string(),
                        owner: "user".to_string(),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
                db.save_dashboard(test_dashboard("user", "own"), true)
                    .await
                    .unwrap();
                db.save_dashboard(test_dashboard("owner", "ops"), true)
                    .await
                    .unwrap();
                let ops = dashboard_id(&db, "owner", "ops").await;
                db.insert_dashboard_user(ops, user, DbUserRole::Read)
                    .await
                    .unwrap();
                db.set_home_dashboard(user, Some(ops)).await.unwrap();
                db.set_dashboard_public(ops, true).await.unwrap();

                let dbs = db.user_dbs(user).await.unwrap();
                assert_eq!(dbs.len(), 1);
                assert_eq!(dbs[0].0, DbUserRole::Admin);
                assert_eq!(dbs[0].1.db, "data");
                assert!(db.user_dbs(owner).await.unwrap().is_empty());
            }
        }

        mod set_dashboard_public {
            use super::*;

            #[tokio::test]
            async fn set_dashboard_public_should_make_dashboard_visible_to_everyone() {
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                test_user(&db, "owner").await;
                let member = test_user(&db, "member").await;
                let viewer = test_user(&db, "viewer").await;
                db.save_dashboard(test_dashboard("owner", "ops"), true)
                    .await
                    .unwrap();
                db.save_dashboard(test_dashboard("owner", "other"), true)
                    .await
                    .unwrap();
                let ops = dashboard_id(&db, "owner", "ops").await;
                db.insert_dashboard_user(ops, member, DbUserRole::Write)
                    .await
                    .unwrap();
                let listed = |dashboards: Vec<DashboardSummary>| {
                    dashboards
                        .into_iter()
                        .map(|d| {
                            format!(
                                "{}/{}:{}:{}:{}",
                                d.owner, d.name, d.role, d.public, d.member
                            )
                        })
                        .collect::<Vec<_>>()
                };

                assert!(!db.dashboard_public(ops).await.unwrap());
                assert!(db.user_dashboards(viewer).await.unwrap().is_empty());

                // WHEN twice is the same as once.
                db.set_dashboard_public(ops, true).await.unwrap();
                db.set_dashboard_public(ops, true).await.unwrap();
                assert!(db.dashboard_public(ops).await.unwrap());
                let access = db.user_dashboard(viewer, "owner", "ops").await.unwrap();
                assert_eq!(access.role, DbUserRole::Read);
                assert!(!access.member && access.public);
                let access = db.user_dashboard(member, "owner", "ops").await.unwrap();
                assert_eq!(access.role, DbUserRole::Write);
                assert!(access.member && access.public);
                assert_eq!(
                    listed(db.user_dashboards(viewer).await.unwrap()),
                    vec!["owner/ops:read:true:false"]
                );
                assert_eq!(
                    listed(db.user_dashboards(member).await.unwrap()),
                    vec!["owner/ops:write:true:true"]
                );
                assert_eq!(
                    listed(db.dashboards().await.unwrap()),
                    vec!["owner/ops:admin:true:true", "owner/other:admin:false:true"]
                );
                // AND the public link is not a user.
                assert_eq!(db.dashboard_users(ops).await.unwrap().len(), 2);

                // AND a member removed from a public dashboard keeps it as home.
                db.set_home_dashboard(viewer, Some(ops)).await.unwrap();
                db.set_home_dashboard(member, Some(ops)).await.unwrap();
                db.remove_dashboard_user(ops, member).await.unwrap();
                assert!(db.home_dashboard(member).await.unwrap().is_some());
                db.insert_dashboard_user(ops, member, DbUserRole::Read)
                    .await
                    .unwrap();

                // AND private again: only users with a role keep it as home.
                db.set_dashboard_public(ops, false).await.unwrap();
                db.set_dashboard_public(ops, false).await.unwrap();
                assert!(!db.dashboard_public(ops).await.unwrap());
                assert_eq!(db.home_dashboard(viewer).await.unwrap(), None);
                assert!(db.home_dashboard(member).await.unwrap().is_some());
                assert!(matches!(
                    db.user_dashboard(viewer, "owner", "ops").await,
                    Err(e) if e.status == StatusCode::NOT_FOUND
                ));
                assert!(db.user_dashboards(viewer).await.unwrap().is_empty());

                // AND a rename keeps it public, a remove drops the public link.
                db.set_dashboard_public(ops, true).await.unwrap();
                db.rename_dashboard("owner", "ops", "sales", 2)
                    .await
                    .unwrap();
                assert_eq!(
                    listed(db.user_dashboards(viewer).await.unwrap()),
                    vec!["owner/sales:read:true:false"]
                );
                db.remove_dashboard("owner", "sales").await.unwrap();
                assert!(db.user_dashboards(viewer).await.unwrap().is_empty());
            }
        }

        mod remove_expired_tokens {
            use super::*;

            #[tokio::test]
            async fn remove_expired_tokens_should_remove_only_expired() {
                let platform = Arc::new(test_platform());
                platform.clock.advance(Duration::from_secs(10));
                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();

                let user1 = db
                    .insert_user(ServerUser {
                        db_id: None,
                        username: "user1".to_string(),
                        password: vec![],
                        salt: vec![],
                    })
                    .await
                    .unwrap();
                let user2 = db
                    .insert_user(ServerUser {
                        db_id: None,
                        username: "user2".to_string(),
                        password: vec![],
                        salt: vec![],
                    })
                    .await
                    .unwrap();

                let expired1 = db
                    .save_token(user1, "token1", "agent".to_string(), String::new())
                    .await
                    .unwrap();
                let expired2 = db
                    .save_token(user1, "token2", "agent".to_string(), String::new())
                    .await
                    .unwrap();
                db.save_token(user2, "token3", "agent".to_string(), String::new())
                    .await
                    .unwrap();
                db.save_token(user2, "token4", "agent".to_string(), String::new())
                    .await
                    .unwrap();

                db.db
                    .exec_mut(
                        QueryBuilder::insert()
                            .values_uniform([(EXPIRES_AT, 0_u64).into()])
                            .ids([expired1, expired2])
                            .query(),
                    )
                    .unwrap();

                assert_eq!(db.users_with_token().await.unwrap(), 2);

                db.remove_expired_tokens().await.unwrap();
                assert_eq!(db.users_with_token().await.unwrap(), 1);
            }
        }

        mod user_id_from_token {
            use super::*;

            #[tokio::test]
            async fn user_id_from_token_with_no_expiry_should_report_a_storage_error() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let user = test_user(&db, "owner").await;
                let id = db
                    .save_token(user, "token", "agent".into(), "session".into())
                    .await
                    .unwrap();
                db.db
                    .exec_mut(QueryBuilder::remove().values(EXPIRES_AT).ids(id).query())
                    .unwrap();

                // WHEN
                let user = db.user_id_from_token("token").await.unwrap_err();
                let admin = db.admin_id("token").await.unwrap_err();

                // THEN
                for error in [user, admin] {
                    assert_eq!(
                        error.status,
                        StatusCode::from(crate::error_code::ErrorCode::StorageError)
                    );
                    assert!(error.description.contains("missing its expiry"));
                }
            }

            #[tokio::test]
            async fn user_id_from_token_without_a_user_should_fail() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let alice = test_user(&db, "alice").await;
                let token = db
                    .save_token(alice, "orphan", String::new(), String::new())
                    .await
                    .unwrap();
                db.db
                    .exec_mut(
                        QueryBuilder::remove()
                            .search()
                            .from(token)
                            .where_()
                            .edge()
                            .and()
                            .distance(1)
                            .query(),
                    )
                    .unwrap();
                assert!(db.find_token_id("orphan").await.unwrap().is_some());

                // WHEN
                let error = db.user_id_from_token("orphan").await.unwrap_err();

                // THEN
                assert_eq!(error.status, StatusCode::NOT_FOUND);
                assert_eq!(error.description, "token not found: orphan");
            }

            #[tokio::test]
            async fn user_id_from_token_should_expire_with_the_clock() {
                // GIVEN a token of a one hour expiry
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                let alice = test_user(&db, "alice").await;
                db.db
                    .exec_mut(QueryBuilder::insert().aliases(ADMIN).ids(alice).query())
                    .unwrap();
                db.save_token(alice, "token", "agent".to_string(), String::new())
                    .await
                    .unwrap();

                // WHEN the clock passes the expiry
                platform.clock.advance(Duration::from_secs(3600));
                let at_expiry = db.user_id_from_token("token").await;
                let admin_at_expiry = db.admin_id("token").await.unwrap();
                platform.clock.advance(Duration::from_secs(1));
                let after = db.user_id_from_token("token").await;
                let admin_after = db.admin_id("token").await.unwrap();

                // THEN the token is valid up to it and expired after
                assert_eq!(at_expiry.unwrap(), alice);
                assert_eq!(admin_at_expiry, Some(alice));
                assert_eq!(after.unwrap_err().status, StatusCode::UNAUTHORIZED);
                assert_eq!(admin_after, None);
            }
        }

        mod set_stamp {
            use super::*;

            #[tokio::test]
            async fn set_stamp_with_failed_queries_should_keep_the_record_or_tombstone_stamp() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let present = Resource::User("alice".into());
                let removed = Resource::User("bob".into());
                db.at(1).insert_user(user("alice")).await.unwrap();
                db.set_tombstone(&removed, 2).await.unwrap();

                // WHEN
                fail_each_query(&db, || db.set_stamp(&present, 3)).await;
                fail_each_query(&db, || db.set_stamp(&removed, 4)).await;

                // THEN
                assert_eq!(db.user_stamp("alice").await.unwrap(), 3);
                assert_eq!(db.user_stamp("bob").await.unwrap(), 4);
                assert_eq!(db.find_user_id("bob").await.unwrap(), None);
            }
        }

        mod tombstone {
            use super::*;

            #[tokio::test]
            async fn tombstone_with_an_unreadable_catalog_should_report_the_storage_error() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let resource = Resource::User("alice".into());
                db.set_tombstone(&resource, 42).await.unwrap();

                // WHEN
                let stamp = fail_each_query(&db, || db.tombstone(resource.clone())).await;

                // THEN
                assert_eq!(stamp, 42);
            }
        }

        fn database(owner: &str, db: &str) -> Database {
            Database {
                db_id: None,
                db: db.to_string(),
                owner: owner.to_string(),
                db_type: DbKind::Memory,
                backup: 0,
                created: 0,
            }
        }

        mod deleted_dbs {
            use super::*;

            #[tokio::test]
            async fn deleted_dbs_should_list_the_deleted_dbs_neither_added_again_nor_removed_since()
            {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let alice = db.at(1).insert_user(user("alice")).await.unwrap();
                for name in ["deleted", "added", "removed", "renamed", "delete_removed"] {
                    db.at(2)
                        .insert_db(alice, database("alice", name))
                        .await
                        .unwrap();
                }
                let mut renamed = db.user_db(alice, "alice", "renamed").await.unwrap();
                renamed.db = "other".to_string();

                // WHEN
                db.at(3).delete_db(alice, "alice", "deleted").await.unwrap();
                db.at(4).delete_db(alice, "alice", "added").await.unwrap();
                db.at(5)
                    .insert_db(alice, database("alice", "added"))
                    .await
                    .unwrap();
                db.at(6).remove_db(alice, "alice", "removed").await.unwrap();
                db.at(7)
                    .delete_db(alice, "alice", "delete_removed")
                    .await
                    .unwrap();
                db.at(8)
                    .insert_db(alice, database("alice", "delete_removed"))
                    .await
                    .unwrap();
                db.at(9)
                    .remove_db(alice, "alice", "delete_removed")
                    .await
                    .unwrap();
                db.at(10)
                    .delete_db(alice, "alice", "renamed")
                    .await
                    .unwrap();
                db.at(11)
                    .insert_db(alice, database("alice", "renamed"))
                    .await
                    .unwrap();
                db.at(12)
                    .rename_db(&DbName::new("alice", "renamed"), &renamed, None)
                    .await
                    .unwrap();
                db.set_stamp(&Resource::Db(DbName::new("alice", "deleted")), 13)
                    .await
                    .unwrap();

                // THEN
                assert_eq!(
                    db.deleted_dbs().await.unwrap(),
                    vec![DbName::new("alice", "deleted")]
                );
            }

            #[tokio::test]
            async fn deleted_dbs_should_skip_a_purged_db_and_an_unreadable_mark() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let alice = db.at(1).insert_user(user("alice")).await.unwrap();
                db.at(2)
                    .insert_db(alice, database("alice", "db"))
                    .await
                    .unwrap();
                db.at(3).delete_db(alice, "alice", "db").await.unwrap();
                db.db
                    .transaction_mut(|t| {
                        for tombstone in [
                            agdb::DbValue::from(vec![255_u8]),
                            agdb::DbValue::from(1_u64),
                            AgdbSerialize::serialize(&Resource::User("alice".to_string())).into(),
                        ] {
                            t.query_mut(
                                QueryBuilder::insert()
                                    .nodes()
                                    .values([[(TOMBSTONE, tombstone).into(), (PURGE, true).into()]])
                                    .query(),
                            )
                            .unwrap();
                        }
                        Ok::<(), ServerError>(())
                    })
                    .unwrap();

                // WHEN
                let name = DbName::new("alice", "db");
                fail_each_query(&db, || db.purged(&name)).await;

                // THEN
                assert_eq!(db.deleted_dbs().await.unwrap(), vec![]);
            }

            #[tokio::test]
            async fn deleted_dbs_with_an_unreadable_catalog_should_report_the_storage_error() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let alice = db.at(1).insert_user(user("alice")).await.unwrap();
                db.at(2)
                    .insert_db(alice, database("alice", "db"))
                    .await
                    .unwrap();
                db.at(3).delete_db(alice, "alice", "db").await.unwrap();

                // WHEN
                let deleted = fail_each_query(&db, || db.deleted_dbs()).await;

                // THEN
                assert_eq!(deleted, vec![DbName::new("alice", "db")]);
            }
        }

        mod mark_deleted {
            use super::*;

            #[tokio::test]
            async fn mark_deleted_should_list_the_db_keeping_its_stamp() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let alice = db.at(1).insert_user(user("alice")).await.unwrap();
                db.at(2)
                    .insert_db(alice, database("alice", "removed"))
                    .await
                    .unwrap();
                db.at(3).remove_db(alice, "alice", "removed").await.unwrap();
                let (removed, never) = (
                    DbName::new("alice", "removed"),
                    DbName::new("alice", "never"),
                );

                // WHEN
                fail_each_query(&db, || db.mark_deleted(&removed)).await;
                fail_each_query(&db, || db.mark_deleted(&never)).await;

                // THEN
                assert_eq!(
                    db.deleted_dbs().await.unwrap(),
                    vec![removed.clone(), never.clone()]
                );
                assert_eq!(db.tombstone(Resource::Db(removed)).await.unwrap(), 3);
                assert_eq!(db.tombstone(Resource::Db(never)).await.unwrap(), 0);
            }
        }

        mod replace {
            use super::*;
            use agplatform::test_platform::test_fs::FsOp;

            #[tokio::test]
            async fn replace_after_a_failed_rename_should_keep_the_original_and_allow_retry() {
                // GIVEN
                let platform = Arc::new(test_platform());
                let file = Path::new(FILE);
                let source = Path::new("/replacement.agdb");
                let replacement =
                    ServerDb::new(platform.clone(), source.to_str().unwrap(), 3600).unwrap();
                replacement.insert_user(user("bob")).await.unwrap();
                drop(replacement);
                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                db.insert_user(user("alice")).await.unwrap();
                platform.fs.set_io_errors(
                    FsOp::Rename,
                    file.with_extension("replacing"),
                    [Some(std::io::ErrorKind::PermissionDenied), None],
                );

                // WHEN
                let error = db.replace(source, file).await.unwrap_err();

                // THEN
                assert_eq!(
                    error.status,
                    StatusCode::from(crate::error_code::ErrorCode::StorageError)
                );
                assert!(db.find_user_id("alice").await.unwrap().is_some());
                assert!(db.find_user_id("bob").await.unwrap().is_none());
                assert!(
                    !platform
                        .fs
                        .exists(file.with_extension("replacing"))
                        .unwrap()
                );
                assert!(!platform.fs.exists(file.with_extension("replaced")).unwrap());

                // AND
                db.replace(source, file).await.unwrap();
                assert!(db.find_user_id("alice").await.unwrap().is_none());
                assert!(db.find_user_id("bob").await.unwrap().is_some());
            }

            #[tokio::test]
            async fn replace_with_an_invalid_db_should_fail_and_keep_the_content() {
                // GIVEN
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                db.insert_user(user("alice")).await.unwrap();
                platform.fs.write("/invalid", b"invalid").unwrap();

                // WHEN
                let replaced = db.replace(Path::new("/invalid"), Path::new(FILE)).await;

                // THEN
                let error = replaced.unwrap_err();
                assert_eq!(
                    error.status,
                    StatusCode::from(ErrorCode::StorageError),
                    "{error:?}"
                );
                assert!(db.user_id("alice").await.is_ok());
                assert!(
                    !platform
                        .fs
                        .exists(Path::new(FILE).with_extension("replacing"))
                        .unwrap()
                );
            }

            #[tokio::test]
            async fn replace_when_an_invalid_copy_cannot_be_removed_should_keep_the_live_db() {
                let file = Path::new(FILE);
                let temp = file.with_extension("replacing");
                for path in [temp.clone(), wal_file(&temp)] {
                    // GIVEN
                    let platform = Arc::new(test_platform());
                    let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                    db.insert_user(user("alice")).await.unwrap();
                    platform.fs.write("/invalid", b"invalid").unwrap();
                    platform.fs.set_io_error(
                        FsOp::Remove,
                        &path,
                        std::io::ErrorKind::PermissionDenied,
                    );

                    // WHEN
                    let error = db.replace(Path::new("/invalid"), file).await.unwrap_err();

                    // THEN
                    assert_eq!(
                        error.status,
                        StatusCode::from(ErrorCode::StorageError),
                        "{path:?}"
                    );
                    assert!(
                        error.description.contains("simulated Remove failure"),
                        "{error:?}"
                    );
                    assert!(db.user_id("alice").await.is_ok());
                    assert!(platform.fs.exists(&path).unwrap(), "{path:?}");
                }
            }

            #[tokio::test]
            async fn replace_with_failed_copy_or_cleanup_should_report_the_storage_error_and_allow_retry()
             {
                // GIVEN
                let platform = Arc::new(test_platform());
                let file = Path::new(FILE);
                let source = Path::new("/replacement.agdb");
                let replacement =
                    ServerDb::new(platform.clone(), source.to_str().unwrap(), 3600).unwrap();
                replacement.insert_user(user("bob")).await.unwrap();
                drop(replacement);
                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                db.insert_user(user("alice")).await.unwrap();
                let replaced = file.with_extension("replaced");
                platform
                    .fs
                    .set_io_error(FsOp::Open, source, std::io::ErrorKind::PermissionDenied);
                let error = db.replace(source, file).await.unwrap_err();
                assert!(!error.is_deterministic());
                assert!(db.find_user_id("alice").await.unwrap().is_some());
                platform.fs.clear_faults();

                platform.fs.set_io_error(
                    FsOp::Remove,
                    &replaced,
                    std::io::ErrorKind::PermissionDenied,
                );

                // WHEN
                let error = db.replace(source, file).await.unwrap_err();

                // THEN
                assert!(!error.is_deterministic());
                platform.fs.clear_faults();
                db.replace(source, file).await.unwrap();
                assert!(db.find_user_id("bob").await.unwrap().is_some());
                assert!(!platform.fs.exists(replaced).unwrap());
            }
        }

        mod remove_session {
            use super::*;

            #[tokio::test]
            async fn remove_session_without_a_user_should_remove_it_and_stamp_the_barrier() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let alice = db.at(1).insert_user(user("alice")).await.unwrap();
                db.at(2)
                    .save_token(alice, "t", String::new(), "s".to_string())
                    .await
                    .unwrap();

                // WHEN
                db.at(3)
                    .remove_session(None, "s".to_string())
                    .await
                    .unwrap();

                // THEN
                assert_eq!(db.user_sessions(alice).await.unwrap().len(), 0);
                assert_eq!(db.barrier_stamp().await.unwrap(), 3);
            }
        }

        mod remove_token {
            use super::*;

            #[tokio::test]
            async fn remove_token_without_an_index_should_keep_the_token_and_barrier_stamp() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let user = test_user(&db, "owner").await;
                let token = db
                    .save_token(user, "token", "agent".into(), "session".into())
                    .await
                    .unwrap();
                db.at(10).remove_token(None, "absent").await.unwrap();
                db.db
                    .exec_mut(QueryBuilder::remove().index(TOKEN).query())
                    .unwrap();

                // WHEN
                let stamped = db.at(11);
                let error = stamped.remove_token(None, "token").await.unwrap_err();

                // THEN
                assert!(
                    error
                        .description
                        .contains(&format!("Index '{TOKEN}' not found")),
                    "{error:?}"
                );
                assert_eq!(db.user_sessions(user).await.unwrap().len(), 1);
                assert_eq!(db.barrier_stamp().await.unwrap(), 10);

                // WHEN the index is rebuilt
                db.db
                    .exec_mut(QueryBuilder::insert().index(TOKEN).query())
                    .unwrap();
                assert_eq!(db.find_token_id("token").await.unwrap(), Some(token));

                // AND token removal is retried
                stamped.remove_token(None, "token").await.unwrap();

                // THEN
                assert_eq!(db.find_token_id("token").await.unwrap(), None);
                assert_eq!(db.barrier_stamp().await.unwrap(), 11);
            }

            #[tokio::test]
            async fn remove_token_of_another_user_should_keep_token_and_session() {
                // GIVEN
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                let alice = test_user(&db, "alice").await;
                let bob = test_user(&db, "bob").await;
                db.save_token(alice, "token", "agent".to_string(), "session".to_string())
                    .await
                    .unwrap();
                db.save_token(
                    alice,
                    "other",
                    "agent".to_string(),
                    "other_session".to_string(),
                )
                .await
                .unwrap();

                // WHEN
                db.remove_token(Some(bob), "token").await.unwrap();
                let session = db
                    .remove_session(Some(bob), "other_session".to_string())
                    .await;

                // THEN
                assert_eq!(db.user_id_from_token("token").await.unwrap(), alice);
                assert_eq!(session.unwrap_err().status, StatusCode::NOT_FOUND);
                assert_eq!(db.user_id_from_token("other").await.unwrap(), alice);
                db.remove_token(Some(alice), "token").await.unwrap();
                db.remove_session(Some(alice), "other_session".to_string())
                    .await
                    .unwrap();
                assert_eq!(db.user_sessions(alice).await.unwrap().len(), 0);
            }
        }

        mod stamp {
            use super::*;

            #[tokio::test]
            async fn stamp_of_missing_resources_should_be_zero() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();

                // WHEN
                let stamps = (
                    db.user_stamp("alice").await.unwrap(),
                    db.db_meta_stamp(&DbName::new("alice", "db")).await.unwrap(),
                    db.dashboard_stamp("alice", "dash").await.unwrap(),
                    db.barrier_stamp().await.unwrap(),
                );

                // THEN
                assert_eq!(stamps, (0, 0, 0, 0));
            }

            #[tokio::test]
            async fn stamp_should_be_written_with_the_effect() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let name = DbName::new("alice", "db");

                // WHEN
                let alice = db.at(1).insert_user(user("alice")).await.unwrap();
                let bob = db.at(2).insert_user(user("bob")).await.unwrap();
                let database = db
                    .at(3)
                    .insert_db(alice, database("alice", "db"))
                    .await
                    .unwrap();
                db.at(4)
                    .save_dashboard(test_dashboard("alice", "dash"), true)
                    .await
                    .unwrap();
                db.at(5)
                    .save_token(alice, "t", String::new(), "s".to_string())
                    .await
                    .unwrap();
                db.at(6)
                    .insert_db_user(database, bob, DbUserRole::Read)
                    .await
                    .unwrap();
                let dashboard = dashboard_id(&db, "alice", "dash").await;
                db.at(7)
                    .insert_dashboard_user(dashboard, bob, DbUserRole::Read)
                    .await
                    .unwrap();
                db.at(8)
                    .set_home_dashboard(bob, Some(dashboard))
                    .await
                    .unwrap();

                // THEN
                assert_eq!(db.user_stamp("alice").await.unwrap(), 5);
                assert_eq!(db.user_stamp("bob").await.unwrap(), 8);
                assert_eq!(db.db_meta_stamp(&name).await.unwrap(), 6);
                assert_eq!(db.dashboard_stamp("alice", "dash").await.unwrap(), 7);
                assert_eq!(db.barrier_stamp().await.unwrap(), 0);
            }

            #[tokio::test]
            async fn stamp_of_a_failed_write_should_be_kept() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                db.at(1).insert_user(user("alice")).await.unwrap();
                db.at(2)
                    .save_dashboard(test_dashboard("alice", "dash"), true)
                    .await
                    .unwrap();

                // WHEN
                let error = db
                    .at(3)
                    .save_dashboard(test_dashboard("alice", "dash"), true)
                    .await
                    .unwrap_err();

                // THEN
                assert_eq!(error.status, StatusCode::CONFLICT);
                assert_eq!(db.dashboard_stamp("alice", "dash").await.unwrap(), 2);
            }

            #[tokio::test]
            async fn stamp_of_a_local_write_should_be_kept() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let alice = db.at(1).insert_user(user("alice")).await.unwrap();

                // WHEN
                db.save_token(alice, "t", String::new(), "s".to_string())
                    .await
                    .unwrap();
                db.remove_all_tokens().await.unwrap();

                // THEN
                assert_eq!(db.user_stamp("alice").await.unwrap(), 1);
                assert_eq!(db.barrier_stamp().await.unwrap(), 0);
            }

            #[tokio::test]
            async fn stamp_of_a_removed_resource_should_be_its_tombstone() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let alice = db.at(1).insert_user(user("alice")).await.unwrap();
                db.at(2)
                    .insert_db(alice, database("alice", "a"))
                    .await
                    .unwrap();
                db.at(3)
                    .insert_db(alice, database("alice", "b"))
                    .await
                    .unwrap();
                for name in ["a", "b"] {
                    db.at(4)
                        .save_dashboard(test_dashboard("alice", name), true)
                        .await
                        .unwrap();
                }
                let mut renamed = db.user_db(alice, "alice", "b").await.unwrap();
                renamed.db = "c".to_string();

                // WHEN
                db.at(5).remove_db(alice, "alice", "a").await.unwrap();
                db.at(6)
                    .rename_db(&DbName::new("alice", "b"), &renamed, None)
                    .await
                    .unwrap();
                db.at(7).remove_dashboard("alice", "a").await.unwrap();
                db.at(8)
                    .rename_dashboard("alice", "b", "c", 0)
                    .await
                    .unwrap();
                db.at(2)
                    .insert_db(alice, database("alice", "a"))
                    .await
                    .unwrap();

                // THEN
                let tombstone = |r: Resource| db.tombstone(r);
                let meta = |name: &str| DbName::new("alice", name);
                assert_eq!(db.db_meta_stamp(&meta("a")).await.unwrap(), 2);
                assert_eq!(tombstone(Resource::Db(meta("a"))).await.unwrap(), 5);
                assert_eq!(db.db_meta_stamp(&meta("b")).await.unwrap(), 6);
                assert_eq!(tombstone(Resource::Db(meta("b"))).await.unwrap(), 6);
                assert_eq!(db.db_meta_stamp(&meta("c")).await.unwrap(), 6);
                assert_eq!(db.dashboard_stamp("alice", "a").await.unwrap(), 7);
                assert_eq!(db.dashboard_stamp("alice", "b").await.unwrap(), 8);
                assert_eq!(db.dashboard_stamp("alice", "c").await.unwrap(), 8);
                assert_eq!(
                    tombstone(Resource::User("alice".to_string()))
                        .await
                        .unwrap(),
                    0
                );
            }

            #[tokio::test]
            async fn stamp_of_a_local_removal_should_leave_no_tombstone() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let alice = db.at(1).insert_user(user("alice")).await.unwrap();
                db.at(2)
                    .insert_db(alice, database("alice", "a"))
                    .await
                    .unwrap();

                // WHEN
                db.remove_db(alice, "alice", "a").await.unwrap();

                // THEN
                assert_eq!(
                    db.db_meta_stamp(&DbName::new("alice", "a")).await.unwrap(),
                    0
                );
            }

            #[tokio::test]
            async fn stamp_of_a_barrier_should_be_the_server_db_stamp() {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600).unwrap();
                let alice = db.at(1).insert_user(user("alice")).await.unwrap();
                db.at(2)
                    .save_token(alice, "t", String::new(), "s".to_string())
                    .await
                    .unwrap();

                // WHEN
                db.at(3).remove_all_tokens().await.unwrap();
                db.at(4).remove_token(None, "t").await.unwrap();
                db.at(5).remove_user("alice").await.unwrap();

                // THEN
                assert_eq!(db.barrier_stamp().await.unwrap(), 5);
                assert_eq!(db.user_stamp("alice").await.unwrap(), 0);
            }
        }

        mod user_statuses {
            use super::*;

            #[tokio::test]
            async fn user_statuses_should_be_sorted_by_name() {
                // GIVEN
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600).unwrap();
                let zed = test_user(&db, "zed").await;
                let amy = test_user(&db, "amy").await;
                db.db
                    .exec_mut(QueryBuilder::insert().aliases(ADMIN).ids(amy).query())
                    .unwrap();
                for (owner, name) in [(zed, "b"), (zed, "a")] {
                    db.insert_db(
                        owner,
                        Database {
                            db_id: None,
                            db: name.to_string(),
                            owner: "zed".to_string(),
                            db_type: DbKind::Memory,
                            backup: 0,
                            created: 0,
                        },
                    )
                    .await
                    .unwrap();
                }

                // WHEN
                let users: Vec<String> = db
                    .user_statuses()
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|u| u.username)
                    .collect();
                let dbs: Vec<String> = db.dbs().await.unwrap().into_iter().map(|d| d.db).collect();
                let user_dbs: Vec<String> = db
                    .user_dbs(zed)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|(_, d)| d.db)
                    .collect();

                // THEN
                assert_eq!(users, ["amy", "zed"]);
                assert_eq!(dbs, ["a", "b"]);
                assert_eq!(user_dbs, ["a", "b"]);
            }
        }
    }

    mod new {
        use super::*;
        use crate::utilities::until;
        use agplatform::test_platform::test_fs::FsOp;

        async fn started(
            platform: &Arc<TestPlatform>,
            shutdown: &broadcast::Sender<()>,
        ) -> ServerResult<ServerDb<TestPlatform>> {
            crate::password::init(None);
            let config = Arc::new(agdb_api::config_impl::ConfigImpl {
                data_dir: "/data".to_string(),
                token_expiry_seconds: 3600,
                ..crate::config::default_config()
            });
            new(platform.clone(), &config, shutdown.subscribe()).await
        }

        async fn cleanup_sleeping(platform: &TestPlatform) {
            until(async || platform.clock.sleepers() == 1).await;
        }

        #[tokio::test]
        async fn new_with_failed_admin_queries_should_allow_startup_to_be_retried() {
            // GIVEN
            let file = format!("/data/{SERVER_DB_FILE}");
            let mut query = 0;
            loop {
                let platform = Arc::new(test_platform());
                platform.fs.create_dir_all("/data").unwrap();
                drop(ServerDb::new(platform.clone(), &file, 3600).unwrap());
                let (shutdown, _) = broadcast::channel(1);

                // WHEN
                let (result, failed) = fail_query_after(query, started(&platform, &shutdown)).await;

                // THEN
                match result {
                    Ok(_) => {
                        assert!(failed, "the initial cleanup should also run a query");
                        assert!(query >= 4, "expected query failures during admin setup");
                        break;
                    }
                    Err(error) => {
                        assert!(failed);
                        assert!(
                            error.description.contains(query::fault::MESSAGE),
                            "{error:?}"
                        );
                    }
                }
                let db = started(&platform, &shutdown).await.unwrap();
                let id = db.user_id("admin").await.unwrap();
                assert_eq!(
                    db.db
                        .exec(QueryBuilder::select().ids(ADMIN).query())
                        .unwrap()
                        .ids(),
                    [id],
                );
                assert_eq!(db.user_count().await.unwrap(), 1);
                shutdown.send(()).unwrap();
                query += 1;
            }
        }

        #[tokio::test]
        async fn new_with_a_failed_initial_cleanup_should_start_and_leave_the_token_for_retry() {
            // GIVEN
            let mut query = 0;
            loop {
                let platform = Arc::new(test_platform());
                platform.fs.create_dir_all("/data").unwrap();
                let file = format!("/data/{SERVER_DB_FILE}");
                {
                    let db = ServerDb::new(platform.clone(), &file, 3600).unwrap();
                    let admin = test_user(&db, "admin").await;
                    db.save_token(admin, "expired", "agent".into(), "session".into())
                        .await
                        .unwrap();
                }
                platform.clock.advance(Duration::from_secs(3601));
                let (shutdown, _) = tokio::sync::broadcast::channel(1);

                // WHEN
                let (result, failed) = fail_query_after(query, started(&platform, &shutdown)).await;

                // THEN
                assert!(failed, "initial cleanup should be able to fail");
                match result {
                    Ok(db) => {
                        assert!(db.find_token_id("expired").await.unwrap().is_some());
                        db.remove_expired_tokens().await.unwrap();
                        assert_eq!(db.find_token_id("expired").await.unwrap(), None);
                        break;
                    }
                    Err(error) => assert!(
                        error.description.contains(query::fault::MESSAGE),
                        "query {query}: {error:?}"
                    ),
                }
                query += 1;
            }
        }

        #[tokio::test]
        async fn new_with_a_blocked_data_directory_should_report_a_storage_error() {
            // GIVEN
            let platform = Arc::new(test_platform());
            let (shutdown, _) = broadcast::channel(1);
            platform.fs.write("/data", "").unwrap();

            // WHEN
            let error = started(&platform, &shutdown).await.err().unwrap();

            // THEN
            assert_eq!(
                error.status,
                StatusCode::from(crate::error_code::ErrorCode::StorageError)
            );
        }

        #[tokio::test]
        async fn new_with_a_directory_at_the_database_path_should_report_a_storage_error() {
            // GIVEN
            let platform = Arc::new(test_platform());
            let (shutdown, _) = broadcast::channel(1);
            platform
                .fs
                .create_dir_all(format!("/data/{SERVER_DB_FILE}"))
                .unwrap();

            // WHEN
            let error = started(&platform, &shutdown).await.err().unwrap();

            // THEN
            assert_eq!(
                error.status,
                StatusCode::from(crate::error_code::ErrorCode::StorageError)
            );
        }

        #[tokio::test]
        async fn new_should_remove_expired_tokens_every_token_expiry() {
            // GIVEN a server db with a token of a one hour expiry
            let platform = Arc::new(test_platform());
            let (shutdown, _) = broadcast::channel(1);
            let db = started(&platform, &shutdown).await.unwrap();
            let alice = test_user(&db, "alice").await;
            db.save_token(alice, "token", "agent".to_string(), String::new())
                .await
                .unwrap();
            cleanup_sleeping(&platform).await;

            // WHEN the cleanup runs at the expiry and one period later
            platform.clock.advance(Duration::from_secs(3600));
            cleanup_sleeping(&platform).await;
            let at_expiry = db.users_with_token().await.unwrap();
            platform.clock.advance(Duration::from_secs(3600));
            cleanup_sleeping(&platform).await;
            let after = db.users_with_token().await.unwrap();

            // THEN the token is kept up to its expiry and removed after it
            assert_eq!(at_expiry, 1);
            assert_eq!(after, 0);
        }

        #[tokio::test]
        async fn new_should_retry_token_cleanup_after_a_failed_write() {
            // GIVEN
            let platform = Arc::new(test_platform());
            let (shutdown, _) = broadcast::channel(1);
            let db = started(&platform, &shutdown).await.unwrap();
            let alice = test_user(&db, "alice").await;
            db.save_token(alice, "token", "agent".to_string(), String::new())
                .await
                .unwrap();
            cleanup_sleeping(&platform).await;
            platform.fs.set_io_errors(
                FsOp::Write,
                "/data",
                [Some(std::io::ErrorKind::StorageFull), None],
            );

            // WHEN
            platform.clock.advance(Duration::from_secs(3601));
            cleanup_sleeping(&platform).await;

            // THEN
            assert!(db.find_token_id("token").await.unwrap().is_some());

            // AND
            platform.clock.advance(Duration::from_secs(3600));
            cleanup_sleeping(&platform).await;
            assert!(db.find_token_id("token").await.unwrap().is_none());
        }

        #[tokio::test]
        async fn new_shutdown_should_stop_the_token_cleanup() {
            // GIVEN a server db waiting for its token cleanup
            let platform = Arc::new(test_platform());
            let (shutdown, _) = broadcast::channel(1);
            let _db = started(&platform, &shutdown).await.unwrap();
            cleanup_sleeping(&platform).await;

            // WHEN the server shuts down
            shutdown.send(()).unwrap();

            // THEN the cleanup stops waiting for the clock
            until(async || platform.clock.sleepers() == 0).await;
        }
    }
}
