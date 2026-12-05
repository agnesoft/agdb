//! The records of the server db resources for a resource resync: a user with its tokens and home
//! dashboard, a database with its roles and a dashboard with its roles and public flag, each
//! without its stamp. Installing a record replaces the resource in place with the given stamp,
//! keeping the node and the edges of the other resources. Installing none removes the resource
//! and leaves its tombstone at the stamp.

use super::DASHBOARDS;
use super::DB;
use super::DBS;
use super::HOME_DASHBOARD;
use super::NAME;
use super::OWNER;
use super::PUBLIC_DASHBOARDS;
use super::ROLE;
use super::STAMP;
use super::ServerDb;
use super::ServerStorage;
use super::USERNAME;
use super::USERS;
use super::public_edge_query;
use super::query::ReadQuery;
use super::query::WriteQuery;
use super::remove_guest_homes;
use super::set_tombstone;
use crate::action::Resource;
use crate::db_files::DbName;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use agdb::DbElement;
use agdb::DbId;
use agdb::DbKeyValue;
use agdb::DbSerialize;
use agdb::QueryBuilder;
use agdb::SearchQuery;
use agdb::Transaction;
use agdb::TransactionMut;

#[derive(Debug, PartialEq, DbSerialize)]
pub(crate) struct UserRecord {
    values: Vec<DbKeyValue>,
    tokens: Vec<Vec<DbKeyValue>>,
    home: Option<(String, String)>,
}

#[derive(Debug, PartialEq, DbSerialize)]
pub(crate) struct DbMetaRecord {
    values: Vec<DbKeyValue>,
    roles: Vec<(String, Vec<DbKeyValue>)>,
}

#[derive(Debug, PartialEq, DbSerialize)]
pub(crate) struct DashboardRecord {
    values: Vec<DbKeyValue>,
    roles: Vec<(String, Vec<DbKeyValue>)>,
    public: bool,
}

type Read<'a, P> = Transaction<'a, ServerStorage<P>>;
type Write<'a, P> = TransactionMut<'a, ServerStorage<P>>;

impl<P: ServerPlatform> ServerDb<P> {
    pub(crate) async fn user_record(&self, username: &str) -> ServerResult<Option<UserRecord>> {
        self.db.transaction(|t| {
            let Some(user) = node(t, user_query(username))? else {
                return Ok(None);
            };
            let tokens = t
                .query(QueryBuilder::select().ids(tokens_query(user.id)).query())?
                .elements
                .into_iter()
                .map(|token| token.values)
                .collect();
            let home = match t.query(home_query(user.id))?.elements.first() {
                Some(edge) => {
                    let dashboard = &t
                        .query(
                            QueryBuilder::select()
                                .values([OWNER, NAME])
                                .ids(edge.to)
                                .query(),
                        )?
                        .elements[0];
                    Some((
                        dashboard.values[0].value.to_string(),
                        dashboard.values[1].value.to_string(),
                    ))
                }
                None => None,
            };

            Ok(Some(UserRecord {
                values: unstamped(user),
                tokens,
                home,
            }))
        })
    }

    pub(crate) async fn db_meta_record(&self, name: &DbName) -> ServerResult<Option<DbMetaRecord>> {
        self.db.transaction(|t| {
            let Some(db) = node(t, db_query(name))? else {
                return Ok(None);
            };
            Ok(Some(DbMetaRecord {
                roles: roles(t, db.id)?,
                values: unstamped(db),
            }))
        })
    }

    pub(crate) async fn dashboard_record(
        &self,
        owner: &str,
        name: &str,
    ) -> ServerResult<Option<DashboardRecord>> {
        self.db.transaction(|t| {
            let Some(dashboard) = node(t, dashboard_query(owner, name))? else {
                return Ok(None);
            };
            Ok(Some(DashboardRecord {
                roles: roles(t, dashboard.id)?,
                public: t.query(public_edge_query(dashboard.id))?.result != 0,
                values: unstamped(dashboard),
            }))
        })
    }

    pub(crate) async fn install_user(
        &self,
        username: &str,
        record: Option<UserRecord>,
        stamp: u64,
    ) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            let existing = id(t, user_query(username))?;
            let Some(record) = record else {
                if let Some(user) = existing {
                    t.query_mut(QueryBuilder::remove().ids(tokens_query(user)).query())?;
                    t.query_mut(QueryBuilder::remove().ids(user).query())?;
                }
                return set_tombstone(t, &Resource::User(username.to_string()), stamp);
            };

            let user = upsert(t, existing, USERS, record.values, stamp)?;
            t.query_mut(QueryBuilder::remove().ids(tokens_query(user)).query())?;
            if !record.tokens.is_empty() {
                let tokens = t
                    .query_mut(QueryBuilder::insert().nodes().values(record.tokens).query())?
                    .ids();
                t.query_mut(QueryBuilder::insert().edges().from(tokens).to(user).query())?;
            }

            t.query_mut(QueryBuilder::remove().ids(home_query(user)).query())?;
            if let Some((owner, name)) = record.home
                && let Some(dashboard) = id(t, dashboard_query(&owner, &name))?
            {
                t.query_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from(user)
                        .to(dashboard)
                        .values_uniform([(HOME_DASHBOARD, true).into()])
                        .query(),
                )?;
            }
            Ok(())
        })
    }

    pub(crate) async fn install_db_meta(
        &self,
        name: &DbName,
        record: Option<DbMetaRecord>,
        stamp: u64,
    ) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            let existing = id(t, db_query(name))?;
            let Some(record) = record else {
                remove(t, existing)?;
                return set_tombstone(t, &Resource::DbMeta(name.clone()), stamp);
            };

            let db = upsert(t, existing, DBS, record.values, stamp)?;
            set_roles(t, db, record.roles)
        })
    }

    pub(crate) async fn install_dashboard(
        &self,
        owner: &str,
        name: &str,
        record: Option<DashboardRecord>,
        stamp: u64,
    ) -> ServerResult<()> {
        self.db.transaction_mut(|t| {
            let existing = id(t, dashboard_query(owner, name))?;
            let Some(record) = record else {
                remove(t, existing)?;
                let resource = Resource::Dashboard(owner.to_string(), name.to_string());
                return set_tombstone(t, &resource, stamp);
            };

            let dashboard = upsert(t, existing, DASHBOARDS, record.values, stamp)?;
            set_roles(t, dashboard, record.roles)?;
            t.query_mut(
                QueryBuilder::remove()
                    .ids(public_edge_query(dashboard))
                    .query(),
            )?;
            if record.public {
                t.query_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from(PUBLIC_DASHBOARDS)
                        .to(dashboard)
                        .query(),
                )?;
            } else {
                remove_guest_homes(t, dashboard)?;
            }
            Ok(())
        })
    }
}

fn user_query(username: &str) -> SearchQuery {
    QueryBuilder::search()
        .index(USERNAME)
        .value(username)
        .query()
}

pub(super) fn db_query(name: &DbName) -> SearchQuery {
    QueryBuilder::search()
        .from(DBS)
        .where_()
        .neighbor()
        .and()
        .key(OWNER)
        .value(&name.owner)
        .and()
        .key(DB)
        .value(&name.db)
        .query()
}

fn dashboard_query(owner: &str, name: &str) -> SearchQuery {
    QueryBuilder::search()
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

fn tokens_query(user: DbId) -> SearchQuery {
    QueryBuilder::search()
        .to(user)
        .where_()
        .neighbor()
        .and()
        .not()
        .ids(USERS)
        .query()
}

fn home_query(user: DbId) -> SearchQuery {
    QueryBuilder::search()
        .from(user)
        .where_()
        .distance(1)
        .and()
        .keys(HOME_DASHBOARD)
        .query()
}

fn role_edges_query(to: DbId) -> SearchQuery {
    QueryBuilder::search()
        .to(to)
        .where_()
        .distance(1)
        .and()
        .keys(ROLE)
        .query()
}

fn node<P: ServerPlatform>(t: &Read<P>, query: SearchQuery) -> ServerResult<Option<DbElement>> {
    Ok(t.query(QueryBuilder::select().ids(query).query())?
        .elements
        .into_iter()
        .next())
}

fn id<P: ServerPlatform>(t: &Write<P>, query: SearchQuery) -> ServerResult<Option<DbId>> {
    Ok(t.query(query)?.elements.first().map(|e| e.id))
}

fn unstamped(element: DbElement) -> Vec<DbKeyValue> {
    element
        .values
        .into_iter()
        .filter(|kv| kv.key != STAMP.into())
        .collect()
}

/// The roles on the resource by the name of their user.
fn roles<P: ServerPlatform>(
    t: &Read<P>,
    resource: DbId,
) -> ServerResult<Vec<(String, Vec<DbKeyValue>)>> {
    let mut roles = vec![];
    for edge in t
        .query(
            QueryBuilder::select()
                .ids(role_edges_query(resource))
                .query(),
        )?
        .elements
    {
        let user = t.query(
            QueryBuilder::select()
                .values([USERNAME])
                .ids(edge.from)
                .query(),
        )?;
        roles.push((user.elements[0].values[0].value.to_string(), edge.values));
    }
    roles.sort();
    Ok(roles)
}

fn set_roles<P: ServerPlatform>(
    t: &mut Write<P>,
    resource: DbId,
    roles: Vec<(String, Vec<DbKeyValue>)>,
) -> ServerResult<()> {
    t.query_mut(
        QueryBuilder::remove()
            .ids(role_edges_query(resource))
            .query(),
    )?;
    for (username, values) in roles {
        if let Some(user) = id(t, user_query(&username))? {
            t.query_mut(
                QueryBuilder::insert()
                    .edges()
                    .from(user)
                    .to(resource)
                    .values_uniform(values)
                    .query(),
            )?;
        }
    }
    Ok(())
}

/// Updates the node, or inserts it under `parent`, with the values and the stamp.
fn upsert<P: ServerPlatform>(
    t: &mut Write<P>,
    existing: Option<DbId>,
    parent: &str,
    mut values: Vec<DbKeyValue>,
    stamp: u64,
) -> ServerResult<DbId> {
    values.push((STAMP, stamp).into());
    if let Some(id) = existing {
        t.query_mut(QueryBuilder::insert().values([values]).ids(id).query())?;
        return Ok(id);
    }

    let id = t
        .query_mut(QueryBuilder::insert().nodes().values([values]).query())?
        .elements[0]
        .id;
    t.query_mut(QueryBuilder::insert().edges().from(parent).to(id).query())?;
    Ok(id)
}

fn remove<P: ServerPlatform>(t: &mut Write<P>, existing: Option<DbId>) -> ServerResult<()> {
    if let Some(id) = existing {
        t.query_mut(QueryBuilder::remove().ids(id).query())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::ClusterAction;
    use crate::action::dashboard_home_set::DashboardHomeSet;
    use crate::action::dashboard_public_set::DashboardPublicSet;
    use crate::action::tests::cluster_action::exec::prepared;
    use crate::server_db::tests::fail_each_query;
    use crate::server_state::ServerState;
    use crate::server_state::test_state;
    use crate::wire::decode;
    use crate::wire::encode;
    use agdb::AgdbSerialize;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;

    type State = ServerState<TestPlatform>;

    const USERS: [&str; 3] = ["alice", "bob", "carol"];

    fn meta() -> DbName {
        DbName::new("alice", "mydb")
    }

    fn transfer<T: AgdbSerialize + PartialEq + std::fmt::Debug>(record: Option<T>) -> Option<T> {
        let record = record.unwrap();
        let bytes = encode(&record);
        for end in 0..bytes.len() {
            assert!(
                decode::<T>(&bytes[..end]).is_err(),
                "truncated at byte {end}"
            );
        }
        let received = decode(&bytes).unwrap();
        assert_eq!(record, received);
        Some(received)
    }

    async fn run(state: &State, index: u64, actions: Vec<ClusterAction>) {
        for action in actions {
            action
                .exec_locked(index, state.server_db.clone(), state.db_files.clone())
                .await
                .unwrap();
        }
    }

    fn home(user: &str, dashboard: bool) -> ClusterAction {
        DashboardHomeSet {
            user: user.to_string(),
            dashboard: dashboard.then(|| ("alice".to_string(), "dash".to_string())),
        }
        .into()
    }

    fn public(public: bool) -> ClusterAction {
        DashboardPublicSet {
            owner: "alice".to_string(),
            name: "dash".to_string(),
            public,
        }
        .into()
    }

    async fn install_users(from: &State, to: &State, stamp: u64) {
        for user in USERS {
            let record =
                fail_each_query(&from.server_db, || from.server_db.user_record(user)).await;
            let bytes = record.as_ref().map(encode);
            fail_each_query(&to.server_db, || {
                to.server_db.install_user(
                    user,
                    bytes.as_deref().map(|bytes| decode(bytes).unwrap()),
                    stamp,
                )
            })
            .await;
        }
    }

    async fn install_db_meta(from: &State, to: &State, stamp: u64) {
        let name = meta();
        let record =
            fail_each_query(&from.server_db, || from.server_db.db_meta_record(&name)).await;
        let bytes = record.as_ref().map(encode);
        fail_each_query(&to.server_db, || {
            to.server_db.install_db_meta(
                &name,
                bytes.as_deref().map(|bytes| decode(bytes).unwrap()),
                stamp,
            )
        })
        .await;
    }

    async fn install_dashboard(from: &State, to: &State, stamp: u64) {
        let record = fail_each_query(&from.server_db, || {
            from.server_db.dashboard_record("alice", "dash")
        })
        .await;
        let bytes = record.as_ref().map(encode);
        fail_each_query(&to.server_db, || {
            to.server_db.install_dashboard(
                "alice",
                "dash",
                bytes.as_deref().map(|bytes| decode(bytes).unwrap()),
                stamp,
            )
        })
        .await;
    }

    async fn homes(state: &State) -> Vec<Option<(String, String)>> {
        let mut homes = vec![];
        for user in ["bob", "carol"] {
            homes.push(
                state
                    .server_db
                    .user_record(user)
                    .await
                    .unwrap()
                    .unwrap()
                    .home,
            );
        }
        homes
    }

    mod server_db {
        use super::*;

        #[tokio::test]
        async fn server_db_install_failed_write_should_keep_the_record_and_its_stamp() {
            // GIVEN
            let target = prepared().await;
            let source = prepared().await;
            run(&source, 20, vec![public(true)]).await;
            let db = &target.server_db;
            let original = db.dashboard_record("alice", "dash").await.unwrap();
            let stamp = db.dashboard_stamp("alice", "dash").await.unwrap();
            target.platform.fs.set_io_errors(
                FsOp::Write,
                "/data",
                [Some(std::io::ErrorKind::StorageFull), None],
            );

            // WHEN
            let incoming = source
                .server_db
                .dashboard_record("alice", "dash")
                .await
                .unwrap();
            let result = db.install_dashboard("alice", "dash", incoming, 30).await;

            // THEN
            assert!(result.is_err());
            assert_eq!(
                db.dashboard_record("alice", "dash").await.unwrap(),
                original
            );
            assert_eq!(db.dashboard_stamp("alice", "dash").await.unwrap(), stamp);

            // AND
            install_dashboard(&source, &target, 30).await;
            assert_eq!(db.dashboard_stamp("alice", "dash").await.unwrap(), 30);
        }

        #[tokio::test]
        async fn server_db_install_should_make_the_same_records_on_another_node() {
            // GIVEN
            let source = prepared().await;
            run(&source, 20, vec![public(true), home("bob", true)]).await;
            let target = test_state().await;

            // WHEN
            let (from, to) = (&source.server_db, &target.server_db);
            install_users(&source, &target, 30).await;
            let db = transfer(from.db_meta_record(&meta()).await.unwrap());
            to.install_db_meta(&meta(), db, 31).await.unwrap();
            let dashboard = transfer(from.dashboard_record("alice", "dash").await.unwrap());
            to.install_dashboard("alice", "dash", dashboard, 32)
                .await
                .unwrap();
            for user in USERS {
                let record = transfer(from.user_record(user).await.unwrap());
                let bytes = encode(&record.unwrap());
                fail_each_query(to, || {
                    to.install_user(user, Some(decode(&bytes).unwrap()), 33)
                })
                .await;
            }

            // THEN
            for user in USERS {
                assert_eq!(
                    to.user_record(user).await.unwrap(),
                    from.user_record(user).await.unwrap()
                );
                assert_eq!(to.user_stamp(user).await.unwrap(), 33);
            }
            assert_eq!(
                to.db_meta_record(&meta()).await.unwrap(),
                from.db_meta_record(&meta()).await.unwrap()
            );
            assert_eq!(
                to.dashboard_record("alice", "dash").await.unwrap(),
                from.dashboard_record("alice", "dash").await.unwrap()
            );
            assert_eq!(to.db_meta_stamp(&meta()).await.unwrap(), 31);
            assert_eq!(to.dashboard_stamp("alice", "dash").await.unwrap(), 32);
            assert!(to.user_record("bob").await.unwrap().unwrap().home.is_some());
            assert_eq!(
                to.user_record("alice").await.unwrap().unwrap().tokens.len(),
                1
            );
        }

        #[tokio::test]
        async fn server_db_install_of_an_existing_resource_should_replace_it_in_place() {
            // GIVEN
            let source = prepared().await;
            let target = prepared().await;
            run(
                &target,
                20,
                vec![public(true), home("bob", true), home("carol", true)],
            )
            .await;
            let alice = target.server_db.user_id("alice").await.unwrap();

            // WHEN
            install_users(&source, &target, 30).await;
            install_db_meta(&source, &target, 31).await;
            install_dashboard(&source, &target, 32).await;

            // THEN
            let to = &target.server_db;
            for user in USERS {
                assert_eq!(
                    to.user_record(user).await.unwrap(),
                    source.server_db.user_record(user).await.unwrap()
                );
            }
            assert_eq!(to.user_id("alice").await.unwrap(), alice);
            assert!(
                !to.dashboard_record("alice", "dash")
                    .await
                    .unwrap()
                    .unwrap()
                    .public
            );
            assert_eq!(homes(&target).await, vec![None, None]);
        }

        #[tokio::test]
        async fn server_db_install_of_a_private_dashboard_should_keep_only_the_homes_of_its_members()
         {
            // GIVEN
            let source = prepared().await;
            let target = prepared().await;
            run(
                &target,
                20,
                vec![public(true), home("bob", true), home("carol", true)],
            )
            .await;

            // WHEN
            install_dashboard(&source, &target, 30).await;

            // THEN
            let dashboard = Some(("alice".to_string(), "dash".to_string()));
            assert_eq!(homes(&target).await, vec![dashboard, None]);
        }

        #[tokio::test]
        async fn server_db_install_should_drop_the_roles_and_homes_of_missing_users_and_dashboards()
        {
            // GIVEN
            let source = prepared().await;
            run(&source, 20, vec![home("bob", true)]).await;
            let target = test_state().await;
            let alice = source.server_db.user_record("alice").await.unwrap();
            target
                .server_db
                .install_user("alice", alice, 30)
                .await
                .unwrap();

            let without_dashboard = test_state().await;

            // WHEN
            install_db_meta(&source, &target, 31).await;
            install_dashboard(&source, &target, 32).await;
            let bob = source.server_db.user_record("bob").await.unwrap();
            without_dashboard
                .server_db
                .install_user("bob", bob, 33)
                .await
                .unwrap();

            // THEN
            let to = &target.server_db;
            let users = |roles: Vec<(String, Vec<DbKeyValue>)>| {
                roles.into_iter().map(|(user, _)| user).collect::<Vec<_>>()
            };
            let db = to.db_meta_record(&meta()).await.unwrap().unwrap();
            let dashboard = to.dashboard_record("alice", "dash").await.unwrap().unwrap();
            assert_eq!(users(db.roles), vec!["alice"]);
            assert_eq!(users(dashboard.roles), vec!["alice"]);
            let bob = without_dashboard
                .server_db
                .user_record("bob")
                .await
                .unwrap();
            assert_eq!(bob.unwrap().home, None);
        }

        #[tokio::test]
        async fn server_db_install_of_no_record_should_remove_the_resource_and_leave_its_tombstone()
        {
            // GIVEN
            let source = test_state().await;
            let target = prepared().await;

            // WHEN
            install_db_meta(&source, &target, 40).await;
            install_dashboard(&source, &target, 41).await;
            install_users(&source, &target, 42).await;

            // THEN
            let to = &target.server_db;
            assert_eq!(to.db_meta_record(&meta()).await.unwrap(), None);
            assert_eq!(to.dashboard_record("alice", "dash").await.unwrap(), None);
            assert_eq!(to.db_meta_stamp(&meta()).await.unwrap(), 40);
            assert_eq!(to.dashboard_stamp("alice", "dash").await.unwrap(), 41);
            for user in USERS {
                assert_eq!(to.user_record(user).await.unwrap(), None);
                assert_eq!(to.user_stamp(user).await.unwrap(), 42);
            }
            assert_eq!(to.find_token_id("t").await.unwrap(), None);
        }

        #[tokio::test]
        async fn server_db_install_of_no_record_of_a_missing_resource_should_leave_its_tombstone() {
            // GIVEN
            let (source, target) = (test_state().await, test_state().await);

            // WHEN
            install_db_meta(&source, &target, 40).await;
            install_dashboard(&source, &target, 41).await;
            install_users(&source, &target, 42).await;

            // THEN
            let to = &target.server_db;
            assert_eq!(to.db_meta_record(&meta()).await.unwrap(), None);
            assert_eq!(to.db_meta_stamp(&meta()).await.unwrap(), 40);
            assert_eq!(to.dashboard_stamp("alice", "dash").await.unwrap(), 41);
            for user in USERS {
                assert_eq!(to.user_stamp(user).await.unwrap(), 42);
            }
        }
    }
}
