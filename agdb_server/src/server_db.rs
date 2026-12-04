use crate::action::Resource;
use crate::config::Config;
use crate::db_pool::DbName;
use crate::password::Password;
use crate::server_error::ServerError;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use crate::utilities::copy_durable;
use crate::utilities::now_secs;
use crate::utilities::remove_file_if_exists;
use crate::utilities::rename_durable;
use agdb::AgdbSerialize;
use agdb::DbElement;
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

mod records;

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

    db.db
        .exec_mut(QueryBuilder::insert().aliases(ADMIN).ids(admin).query())?;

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
            let indexes: Vec<String> = t.exec(QueryBuilder::select().indexes().query())?.elements
                [0]
            .values
            .iter()
            .map(|kv| kv.key.to_string())
            .collect();

            if !indexes.iter().any(|i| i == USERNAME) {
                t.exec_mut(QueryBuilder::insert().index(USERNAME).query())?;
            }

            if !indexes.iter().any(|i| i == TOKEN) {
                t.exec_mut(QueryBuilder::insert().index(TOKEN).query())?;
            }

            if !indexes.iter().any(|i| i == SESSION) {
                t.exec_mut(QueryBuilder::insert().index(SESSION).query())?;
            }

            if !indexes.iter().any(|i| i == TOMBSTONE) {
                t.exec_mut(QueryBuilder::insert().index(TOMBSTONE).query())?;
            }

            if t.exec(QueryBuilder::select().ids(LEGACY_CLUSTER_LOG).query())
                .is_ok()
            {
                t.exec_mut(
                    QueryBuilder::remove()
                        .search()
                        .from(LEGACY_CLUSTER_LOG)
                        .query(),
                )?;
            }

            for index in [LEGACY_COMMITTED, LEGACY_EXECUTED] {
                if indexes.iter().any(|i| i == index) {
                    t.exec_mut(QueryBuilder::remove().index(index).query())?;
                }
            }

            if t.exec(QueryBuilder::select().ids(USERS).query()).is_err() {
                t.exec_mut(QueryBuilder::insert().nodes().aliases(USERS).query())?;
            }

            if t.exec(QueryBuilder::select().ids(DBS).query()).is_err() {
                t.exec_mut(QueryBuilder::insert().nodes().aliases(DBS).query())?;
            }

            if t.exec(QueryBuilder::select().ids(DASHBOARDS).query())
                .is_err()
            {
                t.exec_mut(QueryBuilder::insert().nodes().aliases(DASHBOARDS).query())?;
            }

            if t.exec(QueryBuilder::select().ids(PUBLIC_DASHBOARDS).query())
                .is_err()
            {
                t.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(PUBLIC_DASHBOARDS)
                        .query(),
                )?;
            }

            // Give owners of dashboards created before sharing their admin role, remove in later versions
            let dashboards = t
                .exec(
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
                let has_role = t
                    .exec(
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
                    .exec(
                        QueryBuilder::search()
                            .index(USERNAME)
                            .value(dashboard.values[0].value.to_string())
                            .query(),
                    )?
                    .elements
                    .first()
                    .map(|e| e.id);
                if let Some(owner) = owner
                    && !has_role
                {
                    t.exec_mut(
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
            if t.exec(QueryBuilder::select().values(TOKEN).ids(ADMIN).query())
                .is_ok()
            {
                t.exec_mut(QueryBuilder::remove().index(TOKEN).query())?;
                t.exec_mut(
                    QueryBuilder::remove()
                        .values(TOKEN)
                        .search()
                        .from(USERS)
                        .where_()
                        .neighbor()
                        .query(),
                )?;
                t.exec_mut(QueryBuilder::insert().index(TOKEN).query())?;
            }

            //Populate created field for existing databases, remove in later versions
            t.exec_mut(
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
            t.exec_mut(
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
            }
        }
        Ok(())
    }

    fn node_stamp(&self, query: SearchQuery, resource: &Resource) -> ServerResult<u64> {
        let node = self.db.exec(QueryBuilder::select().ids(query).query())?;
        match node.elements.first() {
            Some(node) => Ok(stamp_of(node)),
            None => self.tombstone_stamp(resource),
        }
    }

    fn tombstone_stamp(&self, resource: &Resource) -> ServerResult<u64> {
        let tombstone = self.db.exec(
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
            .and_then(|_| Ok(self.db.restore(&live.to_string_lossy())?))
            .and_then(|()| rename_durable(fs, &temp, file));
        let restored = self.db.restore(&file.to_string_lossy());
        for path in [&temp, &live, &wal_file(&temp), &wal_file(&live)] {
            remove_file_if_exists(fs, path)?;
        }
        replaced?;
        Ok(restored?)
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
            let record = t.exec(resource_query(resource))?;
            if record.result == 0 {
                return set_tombstone(t, resource, stamp);
            }
            t.exec_mut(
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
            .exec(QueryBuilder::select().edge_count_from().ids(DBS).query())?
            .result)
    }

    pub(crate) async fn db_users(&self, db: DbId) -> ServerResult<Vec<DbUser>> {
        let mut users = vec![];

        self.db
            .exec(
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

    pub(crate) async fn dashboard(&self, owner: &str, name: &str) -> ServerResult<ServerDashboard> {
        self.db
            .exec(find_dashboard_query(owner, name))?
            .try_into()
            .map_err(|_| dashboard_not_found(name))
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
            let dashboard: ServerDashboard = t
                .exec(find_dashboard_query(owner, name))?
                .try_into()
                .map_err(|_| dashboard_not_found(name))?;
            let id = dashboard.db_id.ok_or_else(|| dashboard_not_found(name))?;
            let role = role_edges(&t.exec(dashboard_edges_query(id))?)
                .into_iter()
                .find(|edge| edge.from == user)
                .map(|edge| edge.role);
            let public = !t.exec(public_edge_query(id))?.ids().is_empty();
            match (role, public) {
                (Some(role), _) => Ok(DashboardAccess {
                    dashboard,
                    role,
                    member: true,
                    public,
                }),
                (None, true) => Ok(DashboardAccess {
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
        Ok(!self.db.exec(public_edge_query(dashboard))?.ids().is_empty())
    }

    /// Dashboards `user` has a role on (owned and shared) and the public
    /// ones, without their (possibly large) configs, sorted by owner and name.
    pub(crate) async fn user_dashboards(&self, user: DbId) -> ServerResult<Vec<DashboardSummary>> {
        let mut dashboards = self
            .db
            .transaction(|t| -> ServerResult<Vec<DashboardSummary>> {
                let all: HashSet<DbId> =
                    t.exec(all_dashboards_query())?.ids().into_iter().collect();
                let public: HashSet<DbId> = t
                    .exec(public_dashboards_query())?
                    .ids()
                    .into_iter()
                    .collect();
                let roles: Vec<RoleEdge> = role_edges(&t.exec(user_edges_query(user))?)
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
                    .exec(
                        QueryBuilder::select()
                            .elements::<DashboardListing>()
                            .ids(ids)
                            .query(),
                    )?
                    .try_into()?;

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
                    .exec(public_dashboards_query())?
                    .ids()
                    .into_iter()
                    .collect();
                let listings: Vec<DashboardListing> = t
                    .exec(
                        QueryBuilder::select()
                            .elements::<DashboardListing>()
                            .search()
                            .from(DASHBOARDS)
                            .where_()
                            .neighbor()
                            .query(),
                    )?
                    .try_into()?;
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
            let edges: Vec<DbId> = t.exec(public_edge_query(dashboard))?.ids();

            match (public, edges.is_empty()) {
                (true, true) => {
                    t.exec_mut(
                        QueryBuilder::insert()
                            .edges()
                            .from(PUBLIC_DASHBOARDS)
                            .to(dashboard)
                            .query(),
                    )?;
                }
                (false, false) => {
                    t.exec_mut(QueryBuilder::remove().ids(edges).query())?;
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
            let edges = t.exec(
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
                        .exec(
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
            let existing = role_edges(&t.exec(dashboard_edges_query(dashboard))?)
                .into_iter()
                .find(|edge| edge.from == user);

            if let Some(edge) = existing {
                t.exec_mut(
                    QueryBuilder::insert()
                        .values([[(ROLE, role).into()]])
                        .ids(edge.id)
                        .query(),
                )?;
            } else {
                t.exec_mut(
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
            let public = !t.exec(public_edge_query(dashboard))?.ids().is_empty();
            let edges: Vec<DbId> = t
                .exec(dashboard_edges_query(dashboard))?
                .elements
                .into_iter()
                .filter(|edge| edge.from == user)
                .filter(|edge| !public || !has_key(edge, HOME_DASHBOARD))
                .map(|edge| edge.id)
                .collect();

            if !edges.is_empty() {
                t.exec_mut(QueryBuilder::remove().ids(edges).query())?;
            }
            self.stamp(t, dashboard)
        })
    }

    /// The dashboard `user` opens by default, if any.
    pub(crate) async fn home_dashboard(&self, user: DbId) -> ServerResult<Option<DashboardName>> {
        self.db
            .transaction(|t| -> ServerResult<Option<DashboardName>> {
                let Some(edge) = t.exec(home_edges_query(user))?.elements.into_iter().next() else {
                    return Ok(None);
                };
                let dashboard = &t
                    .exec(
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
                .exec(home_edges_query(user))?
                .elements
                .into_iter()
                .map(|edge| edge.id)
                .collect();

            if !existing.is_empty() {
                t.exec_mut(QueryBuilder::remove().ids(existing).query())?;
            }

            if let Some(dashboard) = dashboard {
                t.exec_mut(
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
            t.exec_mut(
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
            let mut dashboard: ServerDashboard = t
                .exec(find_dashboard_query(owner, name))?
                .try_into()
                .map_err(|_| dashboard_not_found(name))?;
            // An add or rename applied after the request was checked may have taken the name.
            if t.exec(find_dashboard_query(owner, new_name))?.result != 0 {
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
                .exec(find_dashboard_query(&dashboard.owner, &dashboard.name))?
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
                    .exec(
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
                    .exec_mut(QueryBuilder::insert().element(&dashboard).query())?
                    .elements[0]
                    .id;
                t.exec_mut(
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
            .exec(
                QueryBuilder::select()
                    .elements::<Database>()
                    .search()
                    .from(DBS)
                    .where_()
                    .neighbor()
                    .query(),
            )?
            .try_into()?;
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
            .exec(find_user_db_query(user, owner, db))?
            .elements
            .first()
            .map(|e| e.id))
    }

    pub(crate) async fn find_token_id(&self, token: &str) -> ServerResult<Option<DbId>> {
        Ok(self
            .db
            .exec(QueryBuilder::search().index(TOKEN).value(token).query())?
            .elements
            .first()
            .map(|e| e.id))
    }

    pub(crate) async fn find_user_id(&self, username: &str) -> ServerResult<Option<DbId>> {
        Ok(self
            .db
            .exec(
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
                .exec_mut(QueryBuilder::insert().element(&db).query())?
                .elements[0]
                .id;
            t.exec_mut(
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
                .exec_mut(QueryBuilder::insert().element(&user).query())?
                .elements[0]
                .id;
            t.exec_mut(QueryBuilder::insert().edges().from(USERS).to(id).query())?;
            self.stamp(t, id)?;
            Ok(id)
        })
    }

    pub(crate) async fn admin_id(&self, token: &str) -> ServerResult<Option<DbId>> {
        self.db.transaction(|t| {
            let (id, expires_at) = t
                .exec(
                    QueryBuilder::select()
                        .values(EXPIRES_AT)
                        .search()
                        .index(TOKEN)
                        .value(token)
                        .query(),
                )?
                .elements
                .first()
                .map(|e| (e.id, e.values[0].value.to_u64().unwrap_or_default()))
                .ok_or_else(|| token_not_found(token))?;

            if expires_at < self.now() {
                return Ok(None);
            }

            Ok(t.exec(QueryBuilder::search().from(id).to(ADMIN).query())?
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
            .exec(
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
        self.db.transaction_mut(|t| {
            let db_id = t
                .exec(find_user_db_query(user, owner, db))?
                .elements
                .first()
                .ok_or(db_not_found(db))?
                .id;

            t.exec_mut(QueryBuilder::remove().ids(db_id).query())?;
            let name = DbName::new(owner, db);
            self.bury(t, &[Resource::Db(name.clone()), Resource::DbMeta(name)])
        })
    }

    pub(crate) async fn remove_db_user(&self, db: DbId, user: DbId) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            t.exec_mut(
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
            t.exec_mut(remove_tokens_query(user))?;
            t.exec_mut(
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
            t.exec_mut(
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
            t.exec_mut(QueryBuilder::remove().ids(user).query())?;
            self.stamp_barrier(t);
            Ok(())
        })
    }

    pub(crate) async fn remove_all_tokens(&self) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            let users = t
                .exec(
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
                t.exec_mut(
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
            t.exec_mut(remove_tokens_query(user))?;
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
                .exec_mut(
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

            t.exec_mut(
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
        self.db
            .exec(
                QueryBuilder::select()
                    .elements::<ServerUser>()
                    .search()
                    .index(USERNAME)
                    .value(username)
                    .query(),
            )?
            .try_into()
            .map_err(|_| user_not_found(username))
    }

    pub(crate) async fn user_name(&self, id: DbId) -> ServerResult<String> {
        Ok(self
            .db
            .exec(QueryBuilder::select().values(USERNAME).ids(id).query())?
            .elements[0]
            .values[0]
            .value
            .to_string())
    }

    pub(crate) async fn user_by_id(&self, id: DbId) -> ServerResult<ServerUser> {
        Ok(self
            .db
            .exec(
                QueryBuilder::select()
                    .elements::<ServerUser>()
                    .ids(id)
                    .query(),
            )?
            .try_into()?)
    }

    pub(crate) async fn user_db(
        &self,
        user: DbId,
        owner: &str,
        db: &str,
    ) -> ServerResult<Database> {
        self.db
            .exec(
                QueryBuilder::select()
                    .elements::<Database>()
                    .ids(find_user_db_query(user, owner, db))
                    .query(),
            )?
            .try_into()
            .map_err(|_| db_not_found(db))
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
                    .exec(find_user_db_query(user, owner, db))?
                    .elements
                    .first()
                    .ok_or(db_not_found(db))?
                    .id;
                Ok(t.exec(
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
            .exec(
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
                dbs.push((role, Database::from_db_element(&e)?));
            }
        }

        dbs.sort_by(|(_, a), (_, b)| (&a.owner, &a.db).cmp(&(&b.owner, &b.db)));
        Ok(dbs)
    }

    pub(crate) async fn user_count(&self) -> ServerResult<u64> {
        Ok(self
            .db
            .exec(QueryBuilder::select().edge_count_from().ids(USERS).query())?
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
            .exec(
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
            let (token_id, expires_at) = t
                .exec(
                    QueryBuilder::select()
                        .values(EXPIRES_AT)
                        .search()
                        .index(TOKEN)
                        .value(token)
                        .query(),
                )?
                .elements
                .first()
                .map(|e| (e.id, e.values[0].value.to_u64().unwrap_or_default()))
                .ok_or_else(|| token_not_found(token))?;

            if expires_at < self.now() {
                return Err(token_expired(token));
            }

            Ok(t.exec(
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
        Ok(self
            .db
            .exec(user_sessions_query(user_id, self.now()))?
            .try_into()?)
    }

    /// All users sorted by name.
    pub(crate) async fn user_statuses(&self) -> ServerResult<Vec<UserStatus>> {
        let now = self.now();
        let mut users = self.db.transaction(|t| -> ServerResult<Vec<UserStatus>> {
            let admin_id = t
                .exec(QueryBuilder::select().aliases().ids(ADMIN).query())?
                .elements[0]
                .id;
            t.exec(
                QueryBuilder::select()
                    .values([USERNAME])
                    .search()
                    .from(USERS)
                    .where_()
                    .neighbor()
                    .query(),
            )?
            .elements
            .into_iter()
            .map(|e| {
                let sessions: Vec<UserSession> =
                    t.exec(user_sessions_query(e.id, now))?.try_into()?;

                Ok(UserStatus {
                    username: e.values[0].value.to_string(),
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
                .exec(
                    QueryBuilder::search()
                        .from(USERS)
                        .where_()
                        .neighbor()
                        .query(),
                )?
                .ids();

            for user in users {
                t.exec_mut(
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
                t.exec_mut(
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
                t.exec_mut(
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
            t.exec_mut(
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
                Some(user) => t.exec_mut(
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
                None => t.exec_mut(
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

/// Removes the home edges to a private dashboard of the users without a role on it.
fn remove_guest_homes<S: agdb::StorageData>(
    t: &mut TransactionMut<S>,
    dashboard: DbId,
) -> ServerResult<()> {
    let incoming = t
        .exec(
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
        t.exec_mut(QueryBuilder::remove().ids(homes).query())?;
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

fn set_tombstone<S: agdb::StorageData>(
    t: &mut TransactionMut<S>,
    resource: &Resource,
    stamp: u64,
) -> ServerResult<()> {
    let existing = t.exec(tombstone_query(resource))?;
    if existing.result != 0 {
        t.exec_mut(
            QueryBuilder::insert()
                .values([[(STAMP, stamp).into()]])
                .ids(existing)
                .query(),
        )?;
    } else {
        t.exec_mut(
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
    let inserted = t.exec_mut(QueryBuilder::insert().element(element).query())?;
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
    let existing_role = t.exec(
        QueryBuilder::search()
            .from(user)
            .to(db.clone())
            .limit(1)
            .where_()
            .keys(ROLE)
            .query(),
    )?;

    if existing_role.result == 1 {
        t.exec_mut(
            QueryBuilder::insert()
                .values([[(ROLE, role).into()]])
                .ids(existing_role)
                .query(),
        )?;
    } else {
        t.exec_mut(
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
    use agdb::DbKeyOrder;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_platform;

    const FILE: &str = "/agdb_server.agdb";

    fn raw_db(platform: &Arc<TestPlatform>) -> ServerResult<DbImpl<ServerStorage<TestPlatform>>> {
        Ok(DbImpl::with_data(ServerStorage::with_platform(
            platform.clone(),
            FILE,
        )?)?)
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

    async fn test_user(db: &ServerDb<TestPlatform>, username: &str) -> ServerResult<DbId> {
        db.insert_user(user(username)).await
    }

    async fn dashboard_id(
        db: &ServerDb<TestPlatform>,
        owner: &str,
        name: &str,
    ) -> ServerResult<DbId> {
        Ok(db.dashboard(owner, name).await?.db_id.unwrap())
    }

    fn names(dashboards: Vec<DashboardSummary>) -> Vec<String> {
        dashboards
            .into_iter()
            .map(|d| format!("{}/{}:{}", d.owner, d.name, d.role))
            .collect()
    }

    mod server_db {
        use super::*;

        #[tokio::test]
        async fn server_db_counts_should_report_missing_catalog_aliases() -> ServerResult<()> {
            // GIVEN
            let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600)?;
            let owner = test_user(&db, "owner").await?;
            db.insert_db(
                owner,
                Database {
                    owner: "owner".into(),
                    db: "data".into(),
                    db_type: DbKind::Memory,
                    ..Database::default()
                },
            )
            .await?;
            assert_eq!(db.db_count().await?, 1);
            assert_eq!(db.user_count().await?, 1);

            // WHEN
            db.db
                .exec_mut(QueryBuilder::remove().aliases([DBS, USERS]).query())?;
            let databases = db.db_count().await.unwrap_err();
            let users = db.user_count().await.unwrap_err();

            // THEN
            assert!(databases.description.contains(DBS));
            assert!(users.description.contains(USERS));
            Ok(())
        }

        #[tokio::test]
        async fn server_db_listing_a_dashboard_with_missing_metadata_should_fail()
        -> ServerResult<()> {
            // GIVEN
            let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600)?;
            let owner = test_user(&db, "owner").await?;
            db.save_dashboard(test_dashboard("owner", "ops"), true)
                .await?;
            let dashboard = dashboard_id(&db, "owner", "ops").await?;
            db.db.exec_mut(
                QueryBuilder::remove()
                    .values("updated")
                    .ids(dashboard)
                    .query(),
            )?;

            // WHEN
            let admin_error = db.dashboards().await.unwrap_err();
            let user_error = db.user_dashboards(owner).await.unwrap_err();

            // THEN
            assert!(admin_error.description.contains("updated"));
            assert_eq!(user_error.status, admin_error.status);
            assert!(user_error.description.contains("updated"));
            Ok(())
        }

        mod new {
            use super::*;

            #[test]
            fn new_with_invalid_storage_contents_should_report_a_storage_error() -> ServerResult<()>
            {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform.fs.write(FILE, "invalid database contents")?;

                // WHEN
                let error = ServerDb::new(platform, FILE, 3600).err().unwrap();

                // THEN
                assert_eq!(
                    error.status,
                    StatusCode::from(crate::error_code::ErrorCode::StorageError)
                );
                Ok(())
            }

            #[test]
            fn new_legacy_cluster_log_should_be_removed() -> ServerResult<()> {
                // GIVEN
                let platform = Arc::new(test_platform());
                {
                    let db = raw_db(&platform)?;
                    db.transaction_mut(|t| -> ServerResult {
                        t.exec_mut(QueryBuilder::insert().index(LEGACY_COMMITTED).query())?;
                        t.exec_mut(QueryBuilder::insert().index(LEGACY_EXECUTED).query())?;
                        let logs = t.exec_mut(
                            QueryBuilder::insert()
                                .nodes()
                                .values([[("index", 1).into()], [("index", 2).into()]])
                                .query(),
                        )?;
                        t.exec_mut(
                            QueryBuilder::insert()
                                .nodes()
                                .aliases(LEGACY_CLUSTER_LOG)
                                .query(),
                        )?;
                        t.exec_mut(
                            QueryBuilder::insert()
                                .edges()
                                .from(LEGACY_CLUSTER_LOG)
                                .to(logs)
                                .query(),
                        )?;
                        Ok(())
                    })?;
                }

                // WHEN
                ServerDb::new(platform.clone(), FILE, 3600)?;

                // THEN
                let db = raw_db(&platform)?;
                let indexes: Vec<String> =
                    db.exec(QueryBuilder::select().indexes().query())?.elements[0]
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
                let logs = db.exec(
                    QueryBuilder::search()
                        .elements()
                        .where_()
                        .keys("index")
                        .query(),
                )?;
                assert!(logs.elements.is_empty());
                Ok(())
            }

            #[test]
            fn new_old_token_format_should_be_migrated() -> ServerResult<()> {
                let platform = Arc::new(test_platform());

                {
                    let db = raw_db(&platform)?;
                    db.transaction_mut(|t| {
                        t.exec_mut(QueryBuilder::insert().nodes().aliases(USERS).query())?;
                        t.exec_mut(QueryBuilder::insert().index(TOKEN).query())?;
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
                            )?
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
                            )?
                            .ids();
                        users.extend(admin);
                        t.exec_mut(QueryBuilder::insert().edges().from(USERS).to(users).query())
                    })?;
                }

                ServerDb::new(platform.clone(), FILE, 3600)?;

                let db = raw_db(&platform)?;
                let indexes = db.exec(QueryBuilder::select().indexes().query())?;
                assert_eq!(indexes.elements[0].values[0], (USERNAME, 3_u64).into());
                assert_eq!(indexes.elements[0].values[1], (SESSION, 0_u64).into());
                assert_eq!(indexes.elements[0].values[2], (TOMBSTONE, 0_u64).into());
                assert_eq!(indexes.elements[0].values[3], (TOKEN, 0_u64).into());
                let result = db.exec(
                    QueryBuilder::search()
                        .elements()
                        .where_()
                        .keys(TOKEN)
                        .query(),
                )?;
                assert_eq!(result.result, 0, "{result:?}");

                Ok(())
            }

            #[tokio::test]
            async fn new_dashboard_without_owner_role_should_be_migrated() -> ServerResult<()> {
                let platform = Arc::new(test_platform());

                {
                    let db = ServerDb::new(platform.clone(), FILE, 3600)?;
                    test_user(&db, "user").await?;
                    // WHEN a dashboard saved before owners got their role edge.
                    db.db.transaction_mut(|t| -> ServerResult<()> {
                        let id = t
                            .exec_mut(
                                QueryBuilder::insert()
                                    .element(test_dashboard("user", "old"))
                                    .query(),
                            )?
                            .elements[0]
                            .id;
                        t.exec_mut(
                            QueryBuilder::insert()
                                .edges()
                                .from(DASHBOARDS)
                                .to(id)
                                .query(),
                        )?;
                        Ok(())
                    })?;
                }

                let db = ServerDb::new(platform.clone(), FILE, 3600)?;
                let user = db.user_id("user").await?;
                assert_eq!(
                    names(db.user_dashboards(user).await?),
                    vec!["user/old:admin"]
                );
                drop(db);
                // AND starting again adds no second role.
                let db = ServerDb::new(platform.clone(), FILE, 3600)?;
                let id = dashboard_id(&db, "user", "old").await?;
                assert_eq!(db.dashboard_users(id).await?.len(), 1);
                Ok(())
            }

            #[tokio::test]
            async fn new_missing_db_created_should_be_migrated_only() -> ServerResult<()> {
                let platform = Arc::new(test_platform());
                let existing_created = 123_u64;

                {
                    let db = raw_db(&platform)?;
                    db.transaction_mut(|t| {
                        t.exec_mut(QueryBuilder::insert().nodes().aliases(DBS).query())?;
                        let dbs = t.exec_mut(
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
                        )?;

                        t.exec_mut(QueryBuilder::insert().edges().from(DBS).to(dbs).query())
                    })?;
                }

                let db = ServerDb::new(platform.clone(), FILE, 3600)?;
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
                    )?
                    .try_into()?;

                assert_eq!(dbs[0].created, 0_u64);
                assert_eq!(dbs[1].created, 123_u64);

                Ok(())
            }
        }

        mod save_dashboard {
            use super::*;

            #[tokio::test]
            async fn save_dashboard_conflicts_should_be_checked_when_applied() -> ServerResult<()> {
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600)?;
                let user = test_user(&db, "user").await?;
                db.save_dashboard(test_dashboard("user", "a"), true).await?;
                db.save_dashboard(test_dashboard("user", "b"), true).await?;

                // WHEN an add that lost a race to another add does not replace it.
                let error = db
                    .save_dashboard(test_dashboard("user", "a"), true)
                    .await
                    .unwrap_err();
                assert_eq!(error.status, StatusCode::CONFLICT);
                db.save_dashboard(test_dashboard("user", "a"), false)
                    .await?;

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
                    names(db.user_dashboards(user).await?),
                    vec!["user/a:admin", "user/b:admin"]
                );
                Ok(())
            }
        }

        mod insert_dashboard_user {
            use super::*;

            #[tokio::test]
            async fn insert_dashboard_user_should_share_roles() -> ServerResult<()> {
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600)?;
                let owner = test_user(&db, "owner").await?;
                let user = test_user(&db, "user").await?;
                db.save_dashboard(test_dashboard("owner", "ops"), true)
                    .await?;
                db.save_dashboard(test_dashboard("user", "own"), true)
                    .await?;
                let ops = dashboard_id(&db, "owner", "ops").await?;

                assert!(matches!(
                    db.user_dashboard(user, "owner", "ops").await,
                    Err(e) if e.status == StatusCode::NOT_FOUND
                ));

                db.insert_dashboard_user(ops, user, DbUserRole::Read)
                    .await?;
                db.set_home_dashboard(user, Some(ops)).await?;
                // WHEN the home edge next to the role edge changes neither the role nor the users.
                db.insert_dashboard_user(ops, user, DbUserRole::Write)
                    .await?;
                assert_eq!(
                    db.user_dashboard(user, "owner", "ops").await?.role,
                    DbUserRole::Write
                );
                assert_eq!(
                    names(db.user_dashboards(user).await?),
                    vec!["owner/ops:write", "user/own:admin"]
                );
                assert_eq!(
                    db.dashboard_users(ops).await?,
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
                    names(db.user_dashboards(owner).await?),
                    vec!["owner/ops:admin"]
                );

                // AND removing the role removes the dashboard as home too.
                db.remove_dashboard_user(ops, user).await?;
                assert_eq!(db.home_dashboard(user).await?, None);
                assert_eq!(
                    names(db.user_dashboards(user).await?),
                    vec!["user/own:admin"]
                );
                Ok(())
            }
        }

        mod set_home_dashboard {
            use super::*;

            #[tokio::test]
            async fn set_home_dashboard_should_follow_rename_and_remove() -> ServerResult<()> {
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600)?;
                let user = test_user(&db, "user").await?;
                db.save_dashboard(test_dashboard("user", "a"), true).await?;
                db.save_dashboard(test_dashboard("user", "b"), true).await?;
                let a = dashboard_id(&db, "user", "a").await?;
                let b = dashboard_id(&db, "user", "b").await?;
                let home = |name: &str| {
                    Some(DashboardName {
                        owner: "user".to_string(),
                        name: name.to_string(),
                    })
                };

                assert_eq!(db.home_dashboard(user).await?, None);
                db.set_home_dashboard(user, Some(a)).await?;
                db.set_home_dashboard(user, Some(b)).await?;
                assert_eq!(db.home_dashboard(user).await?, home("b"));

                // WHEN the home follows a rename and goes with a remove.
                db.rename_dashboard("user", "b", "c", 2).await?;
                assert_eq!(db.home_dashboard(user).await?, home("c"));
                db.remove_dashboard("user", "c").await?;
                assert_eq!(db.home_dashboard(user).await?, None);

                db.set_home_dashboard(user, Some(a)).await?;
                db.set_home_dashboard(user, None).await?;
                assert_eq!(db.home_dashboard(user).await?, None);
                // AND clearing only removed the home, not the owner's role.
                assert_eq!(names(db.user_dashboards(user).await?), vec!["user/a:admin"]);
                Ok(())
            }
        }

        mod user_dbs {
            use super::*;

            #[tokio::test]
            async fn user_dbs_should_skip_dashboards() -> ServerResult<()> {
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600)?;
                let owner = test_user(&db, "owner").await?;
                let user = test_user(&db, "user").await?;
                db.insert_db(
                    user,
                    Database {
                        db: "data".to_string(),
                        owner: "user".to_string(),
                        ..Default::default()
                    },
                )
                .await?;
                db.save_dashboard(test_dashboard("user", "own"), true)
                    .await?;
                db.save_dashboard(test_dashboard("owner", "ops"), true)
                    .await?;
                let ops = dashboard_id(&db, "owner", "ops").await?;
                db.insert_dashboard_user(ops, user, DbUserRole::Read)
                    .await?;
                db.set_home_dashboard(user, Some(ops)).await?;
                db.set_dashboard_public(ops, true).await?;

                let dbs = db.user_dbs(user).await?;
                assert_eq!(dbs.len(), 1);
                assert_eq!(dbs[0].0, DbUserRole::Admin);
                assert_eq!(dbs[0].1.db, "data");
                assert!(db.user_dbs(owner).await?.is_empty());
                Ok(())
            }
        }

        mod set_dashboard_public {
            use super::*;

            #[tokio::test]
            async fn set_dashboard_public_should_make_dashboard_visible_to_everyone()
            -> ServerResult<()> {
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600)?;
                test_user(&db, "owner").await?;
                let member = test_user(&db, "member").await?;
                let viewer = test_user(&db, "viewer").await?;
                db.save_dashboard(test_dashboard("owner", "ops"), true)
                    .await?;
                db.save_dashboard(test_dashboard("owner", "other"), true)
                    .await?;
                let ops = dashboard_id(&db, "owner", "ops").await?;
                db.insert_dashboard_user(ops, member, DbUserRole::Write)
                    .await?;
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

                assert!(!db.dashboard_public(ops).await?);
                assert!(db.user_dashboards(viewer).await?.is_empty());

                // WHEN twice is the same as once.
                db.set_dashboard_public(ops, true).await?;
                db.set_dashboard_public(ops, true).await?;
                assert!(db.dashboard_public(ops).await?);
                let access = db.user_dashboard(viewer, "owner", "ops").await?;
                assert_eq!(access.role, DbUserRole::Read);
                assert!(!access.member && access.public);
                let access = db.user_dashboard(member, "owner", "ops").await?;
                assert_eq!(access.role, DbUserRole::Write);
                assert!(access.member && access.public);
                assert_eq!(
                    listed(db.user_dashboards(viewer).await?),
                    vec!["owner/ops:read:true:false"]
                );
                assert_eq!(
                    listed(db.user_dashboards(member).await?),
                    vec!["owner/ops:write:true:true"]
                );
                assert_eq!(
                    listed(db.dashboards().await?),
                    vec!["owner/ops:admin:true:true", "owner/other:admin:false:true"]
                );
                // AND the public link is not a user.
                assert_eq!(db.dashboard_users(ops).await?.len(), 2);

                // AND a member removed from a public dashboard keeps it as home.
                db.set_home_dashboard(viewer, Some(ops)).await?;
                db.set_home_dashboard(member, Some(ops)).await?;
                db.remove_dashboard_user(ops, member).await?;
                assert!(db.home_dashboard(member).await?.is_some());
                db.insert_dashboard_user(ops, member, DbUserRole::Read)
                    .await?;

                // AND private again: only users with a role keep it as home.
                db.set_dashboard_public(ops, false).await?;
                db.set_dashboard_public(ops, false).await?;
                assert!(!db.dashboard_public(ops).await?);
                assert_eq!(db.home_dashboard(viewer).await?, None);
                assert!(db.home_dashboard(member).await?.is_some());
                assert!(matches!(
                    db.user_dashboard(viewer, "owner", "ops").await,
                    Err(e) if e.status == StatusCode::NOT_FOUND
                ));
                assert!(db.user_dashboards(viewer).await?.is_empty());

                // AND a rename keeps it public, a remove drops the public link.
                db.set_dashboard_public(ops, true).await?;
                db.rename_dashboard("owner", "ops", "sales", 2).await?;
                assert_eq!(
                    listed(db.user_dashboards(viewer).await?),
                    vec!["owner/sales:read:true:false"]
                );
                db.remove_dashboard("owner", "sales").await?;
                assert!(db.user_dashboards(viewer).await?.is_empty());
                Ok(())
            }
        }

        mod remove_expired_tokens {
            use super::*;

            #[tokio::test]
            async fn remove_expired_tokens_should_remove_only_expired() -> ServerResult<()> {
                let platform = Arc::new(test_platform());
                platform.clock.advance(Duration::from_secs(10));
                let db = ServerDb::new(platform.clone(), FILE, 3600)?;

                let user1 = db
                    .insert_user(ServerUser {
                        db_id: None,
                        username: "user1".to_string(),
                        password: vec![],
                        salt: vec![],
                    })
                    .await?;
                let user2 = db
                    .insert_user(ServerUser {
                        db_id: None,
                        username: "user2".to_string(),
                        password: vec![],
                        salt: vec![],
                    })
                    .await?;

                let expired1 = db
                    .save_token(user1, "token1", "agent".to_string(), String::new())
                    .await?;
                let expired2 = db
                    .save_token(user1, "token2", "agent".to_string(), String::new())
                    .await?;
                db.save_token(user2, "token3", "agent".to_string(), String::new())
                    .await?;
                db.save_token(user2, "token4", "agent".to_string(), String::new())
                    .await?;

                db.db.exec_mut(
                    QueryBuilder::insert()
                        .values_uniform([(EXPIRES_AT, 0_u64).into()])
                        .ids([expired1, expired2])
                        .query(),
                )?;

                assert_eq!(db.users_with_token().await?, 2);

                db.remove_expired_tokens().await?;
                assert_eq!(db.users_with_token().await?, 1);

                Ok(())
            }
        }

        mod user_id_from_token {
            use super::*;

            #[tokio::test]
            async fn user_id_from_token_without_a_user_should_fail() -> ServerResult<()> {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600)?;
                let alice = test_user(&db, "alice").await?;
                let token = db
                    .save_token(alice, "orphan", String::new(), String::new())
                    .await?;
                db.db.exec_mut(
                    QueryBuilder::remove()
                        .search()
                        .from(token)
                        .where_()
                        .edge()
                        .and()
                        .distance(1)
                        .query(),
                )?;
                assert!(db.find_token_id("orphan").await?.is_some());

                // WHEN
                let error = db.user_id_from_token("orphan").await.unwrap_err();

                // THEN
                assert_eq!(error.status, StatusCode::NOT_FOUND);
                assert_eq!(error.description, "token not found: orphan");
                Ok(())
            }

            #[tokio::test]
            async fn user_id_from_token_should_expire_with_the_clock() -> ServerResult<()> {
                // GIVEN a token of a one hour expiry
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600)?;
                let alice = test_user(&db, "alice").await?;
                db.save_token(alice, "token", "agent".to_string(), String::new())
                    .await?;

                // WHEN the clock passes the expiry
                platform.clock.advance(Duration::from_secs(3600));
                let at_expiry = db.user_id_from_token("token").await;
                platform.clock.advance(Duration::from_secs(1));
                let after = db.user_id_from_token("token").await;

                // THEN the token is valid up to it and expired after
                assert_eq!(at_expiry?, alice);
                assert_eq!(after.unwrap_err().status, StatusCode::UNAUTHORIZED);

                Ok(())
            }
        }

        mod replace {
            use super::*;
            use agplatform::test_platform::test_fs::FsOp;

            #[tokio::test]
            async fn replace_after_a_failed_rename_should_keep_the_original_and_allow_retry()
            -> ServerResult<()> {
                // GIVEN
                let platform = Arc::new(test_platform());
                let file = Path::new(FILE);
                let source = Path::new("/replacement.agdb");
                let replacement = ServerDb::new(platform.clone(), source.to_str().unwrap(), 3600)?;
                replacement.insert_user(user("bob")).await?;
                drop(replacement);
                let db = ServerDb::new(platform.clone(), FILE, 3600)?;
                db.insert_user(user("alice")).await?;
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
                assert!(db.find_user_id("alice").await?.is_some());
                assert!(db.find_user_id("bob").await?.is_none());
                assert!(!platform.fs.exists(file.with_extension("replacing"))?);
                assert!(!platform.fs.exists(file.with_extension("replaced"))?);

                // AND
                db.replace(source, file).await?;
                assert!(db.find_user_id("alice").await?.is_none());
                assert!(db.find_user_id("bob").await?.is_some());
                Ok(())
            }

            #[tokio::test]
            async fn replace_with_an_invalid_db_should_fail_and_keep_the_content()
            -> ServerResult<()> {
                // GIVEN
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600)?;
                db.insert_user(user("alice")).await?;
                platform.fs.write("/invalid", b"invalid").unwrap();

                // WHEN
                let replaced = db.replace(Path::new("/invalid"), Path::new(FILE)).await;

                // THEN
                assert!(replaced.is_err());
                assert!(db.user_id("alice").await.is_ok());
                assert!(
                    !platform
                        .fs
                        .exists(Path::new(FILE).with_extension("replacing"))?
                );
                Ok(())
            }
        }

        mod remove_session {
            use super::*;

            #[tokio::test]
            async fn remove_session_without_a_user_should_remove_it_and_stamp_the_barrier()
            -> ServerResult<()> {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600)?;
                let alice = db.at(1).insert_user(user("alice")).await?;
                db.at(2)
                    .save_token(alice, "t", String::new(), "s".to_string())
                    .await?;

                // WHEN
                db.at(3).remove_session(None, "s".to_string()).await?;

                // THEN
                assert_eq!(db.user_sessions(alice).await?.len(), 0);
                assert_eq!(db.barrier_stamp().await?, 3);
                Ok(())
            }
        }

        mod remove_token {
            use super::*;

            #[tokio::test]
            async fn remove_token_of_another_user_should_keep_token_and_session() -> ServerResult<()>
            {
                // GIVEN
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600)?;
                let alice = test_user(&db, "alice").await?;
                let bob = test_user(&db, "bob").await?;
                db.save_token(alice, "token", "agent".to_string(), "session".to_string())
                    .await?;
                db.save_token(
                    alice,
                    "other",
                    "agent".to_string(),
                    "other_session".to_string(),
                )
                .await?;

                // WHEN
                db.remove_token(Some(bob), "token").await?;
                let session = db
                    .remove_session(Some(bob), "other_session".to_string())
                    .await;

                // THEN
                assert_eq!(db.user_id_from_token("token").await?, alice);
                assert_eq!(session.unwrap_err().status, StatusCode::NOT_FOUND);
                assert_eq!(db.user_id_from_token("other").await?, alice);
                db.remove_token(Some(alice), "token").await?;
                db.remove_session(Some(alice), "other_session".to_string())
                    .await?;
                assert_eq!(db.user_sessions(alice).await?.len(), 0);

                Ok(())
            }
        }

        mod stamp {
            use super::*;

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

            #[tokio::test]
            async fn stamp_of_missing_resources_should_be_zero() -> ServerResult<()> {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600)?;

                // WHEN
                let stamps = (
                    db.user_stamp("alice").await?,
                    db.db_meta_stamp(&DbName::new("alice", "db")).await?,
                    db.dashboard_stamp("alice", "dash").await?,
                    db.barrier_stamp().await?,
                );

                // THEN
                assert_eq!(stamps, (0, 0, 0, 0));
                Ok(())
            }

            #[tokio::test]
            async fn stamp_should_be_written_with_the_effect() -> ServerResult<()> {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600)?;
                let name = DbName::new("alice", "db");

                // WHEN
                let alice = db.at(1).insert_user(user("alice")).await?;
                let bob = db.at(2).insert_user(user("bob")).await?;
                let database = db.at(3).insert_db(alice, database("alice", "db")).await?;
                db.at(4)
                    .save_dashboard(test_dashboard("alice", "dash"), true)
                    .await?;
                db.at(5)
                    .save_token(alice, "t", String::new(), "s".to_string())
                    .await?;
                db.at(6)
                    .insert_db_user(database, bob, DbUserRole::Read)
                    .await?;
                let dashboard = dashboard_id(&db, "alice", "dash").await?;
                db.at(7)
                    .insert_dashboard_user(dashboard, bob, DbUserRole::Read)
                    .await?;
                db.at(8).set_home_dashboard(bob, Some(dashboard)).await?;

                // THEN
                assert_eq!(db.user_stamp("alice").await?, 5);
                assert_eq!(db.user_stamp("bob").await?, 8);
                assert_eq!(db.db_meta_stamp(&name).await?, 6);
                assert_eq!(db.dashboard_stamp("alice", "dash").await?, 7);
                assert_eq!(db.barrier_stamp().await?, 0);
                Ok(())
            }

            #[tokio::test]
            async fn stamp_of_a_failed_write_should_be_kept() -> ServerResult<()> {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600)?;
                db.at(1).insert_user(user("alice")).await?;
                db.at(2)
                    .save_dashboard(test_dashboard("alice", "dash"), true)
                    .await?;

                // WHEN
                let error = db
                    .at(3)
                    .save_dashboard(test_dashboard("alice", "dash"), true)
                    .await
                    .unwrap_err();

                // THEN
                assert_eq!(error.status, StatusCode::CONFLICT);
                assert_eq!(db.dashboard_stamp("alice", "dash").await?, 2);
                Ok(())
            }

            #[tokio::test]
            async fn stamp_of_a_local_write_should_be_kept() -> ServerResult<()> {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600)?;
                let alice = db.at(1).insert_user(user("alice")).await?;

                // WHEN
                db.save_token(alice, "t", String::new(), "s".to_string())
                    .await?;
                db.remove_all_tokens().await?;

                // THEN
                assert_eq!(db.user_stamp("alice").await?, 1);
                assert_eq!(db.barrier_stamp().await?, 0);
                Ok(())
            }

            #[tokio::test]
            async fn stamp_of_a_removed_resource_should_be_its_tombstone() -> ServerResult<()> {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600)?;
                let alice = db.at(1).insert_user(user("alice")).await?;
                db.at(2).insert_db(alice, database("alice", "a")).await?;
                db.at(3).insert_db(alice, database("alice", "b")).await?;
                for name in ["a", "b"] {
                    db.at(4)
                        .save_dashboard(test_dashboard("alice", name), true)
                        .await?;
                }
                let mut renamed = db.user_db(alice, "alice", "b").await?;
                renamed.db = "c".to_string();

                // WHEN
                db.at(5).remove_db(alice, "alice", "a").await?;
                db.at(6)
                    .rename_db(&DbName::new("alice", "b"), &renamed, None)
                    .await?;
                db.at(7).remove_dashboard("alice", "a").await?;
                db.at(8).rename_dashboard("alice", "b", "c", 0).await?;
                db.at(2).insert_db(alice, database("alice", "a")).await?;

                // THEN
                let tombstone = |r: Resource| db.tombstone(r);
                let meta = |name: &str| DbName::new("alice", name);
                assert_eq!(db.db_meta_stamp(&meta("a")).await?, 2);
                assert_eq!(tombstone(Resource::Db(meta("a"))).await?, 5);
                assert_eq!(db.db_meta_stamp(&meta("b")).await?, 6);
                assert_eq!(tombstone(Resource::Db(meta("b"))).await?, 6);
                assert_eq!(db.db_meta_stamp(&meta("c")).await?, 6);
                assert_eq!(db.dashboard_stamp("alice", "a").await?, 7);
                assert_eq!(db.dashboard_stamp("alice", "b").await?, 8);
                assert_eq!(db.dashboard_stamp("alice", "c").await?, 8);
                assert_eq!(tombstone(Resource::User("alice".to_string())).await?, 0);
                Ok(())
            }

            #[tokio::test]
            async fn stamp_of_a_local_removal_should_leave_no_tombstone() -> ServerResult<()> {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600)?;
                let alice = db.at(1).insert_user(user("alice")).await?;
                db.at(2).insert_db(alice, database("alice", "a")).await?;

                // WHEN
                db.remove_db(alice, "alice", "a").await?;

                // THEN
                assert_eq!(db.db_meta_stamp(&DbName::new("alice", "a")).await?, 0);
                Ok(())
            }

            #[tokio::test]
            async fn stamp_of_a_barrier_should_be_the_server_db_stamp() -> ServerResult<()> {
                // GIVEN
                let db = ServerDb::new(Arc::new(test_platform()), FILE, 3600)?;
                let alice = db.at(1).insert_user(user("alice")).await?;
                db.at(2)
                    .save_token(alice, "t", String::new(), "s".to_string())
                    .await?;

                // WHEN
                db.at(3).remove_all_tokens().await?;
                db.at(4).remove_token(None, "t").await?;
                db.at(5).remove_user("alice").await?;

                // THEN
                assert_eq!(db.barrier_stamp().await?, 5);
                assert_eq!(db.user_stamp("alice").await?, 0);
                Ok(())
            }
        }

        mod user_statuses {
            use super::*;

            #[tokio::test]
            async fn user_statuses_should_be_sorted_by_name() -> ServerResult<()> {
                // GIVEN
                let platform = Arc::new(test_platform());
                let db = ServerDb::new(platform.clone(), FILE, 3600)?;
                let zed = test_user(&db, "zed").await?;
                let amy = test_user(&db, "amy").await?;
                db.db
                    .exec_mut(QueryBuilder::insert().aliases(ADMIN).ids(amy).query())?;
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
                    .await?;
                }

                // WHEN
                let users: Vec<String> = db
                    .user_statuses()
                    .await?
                    .into_iter()
                    .map(|u| u.username)
                    .collect();
                let dbs: Vec<String> = db.dbs().await?.into_iter().map(|d| d.db).collect();
                let user_dbs: Vec<String> = db
                    .user_dbs(zed)
                    .await?
                    .into_iter()
                    .map(|(_, d)| d.db)
                    .collect();

                // THEN
                assert_eq!(users, ["amy", "zed"]);
                assert_eq!(dbs, ["a", "b"]);
                assert_eq!(user_dbs, ["a", "b"]);

                Ok(())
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
        async fn new_with_a_blocked_data_directory_should_report_a_storage_error()
        -> ServerResult<()> {
            // GIVEN
            let platform = Arc::new(test_platform());
            let (shutdown, _) = broadcast::channel(1);
            platform.fs.write("/data", "")?;

            // WHEN
            let error = started(&platform, &shutdown).await.err().unwrap();

            // THEN
            assert_eq!(
                error.status,
                StatusCode::from(crate::error_code::ErrorCode::StorageError)
            );
            Ok(())
        }

        #[tokio::test]
        async fn new_with_a_directory_at_the_database_path_should_report_a_storage_error()
        -> ServerResult<()> {
            // GIVEN
            let platform = Arc::new(test_platform());
            let (shutdown, _) = broadcast::channel(1);
            platform
                .fs
                .create_dir_all(format!("/data/{SERVER_DB_FILE}"))?;

            // WHEN
            let error = started(&platform, &shutdown).await.err().unwrap();

            // THEN
            assert_eq!(
                error.status,
                StatusCode::from(crate::error_code::ErrorCode::StorageError)
            );
            Ok(())
        }

        #[tokio::test]
        async fn new_should_remove_expired_tokens_every_token_expiry() -> ServerResult<()> {
            // GIVEN a server db with a token of a one hour expiry
            let platform = Arc::new(test_platform());
            let (shutdown, _) = broadcast::channel(1);
            let db = started(&platform, &shutdown).await?;
            let alice = test_user(&db, "alice").await?;
            db.save_token(alice, "token", "agent".to_string(), String::new())
                .await?;
            cleanup_sleeping(&platform).await;

            // WHEN the cleanup runs at the expiry and one period later
            platform.clock.advance(Duration::from_secs(3600));
            cleanup_sleeping(&platform).await;
            let at_expiry = db.users_with_token().await?;
            platform.clock.advance(Duration::from_secs(3600));
            cleanup_sleeping(&platform).await;
            let after = db.users_with_token().await?;

            // THEN the token is kept up to its expiry and removed after it
            assert_eq!(at_expiry, 1);
            assert_eq!(after, 0);
            Ok(())
        }

        #[tokio::test]
        async fn new_should_retry_token_cleanup_after_a_failed_write() -> ServerResult<()> {
            // GIVEN
            let platform = Arc::new(test_platform());
            let (shutdown, _) = broadcast::channel(1);
            let db = started(&platform, &shutdown).await?;
            let alice = test_user(&db, "alice").await?;
            db.save_token(alice, "token", "agent".to_string(), String::new())
                .await?;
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
            assert!(db.find_token_id("token").await?.is_some());

            // AND
            platform.clock.advance(Duration::from_secs(3600));
            cleanup_sleeping(&platform).await;
            assert!(db.find_token_id("token").await?.is_none());
            Ok(())
        }

        #[tokio::test]
        async fn new_shutdown_should_stop_the_token_cleanup() -> ServerResult<()> {
            // GIVEN a server db waiting for its token cleanup
            let platform = Arc::new(test_platform());
            let (shutdown, _) = broadcast::channel(1);
            let _db = started(&platform, &shutdown).await?;
            cleanup_sleeping(&platform).await;

            // WHEN the server shuts down
            shutdown.send(()).unwrap();

            // THEN the cleanup stops waiting for the clock
            until(async || platform.clock.sleepers() == 0).await;
            Ok(())
        }
    }
}
