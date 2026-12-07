//! The stamps of the resources: the index of the last log applied to each,
//! written with its effect. A barrier stamps the server db as a whole, so the
//! effective stamp of a resource is the higher of its own and the barrier. An
//! abandoned log is accepted by stamping its resources as they are.
//!
//! A user db that cannot be opened is stamped in the catalog like a removed one, and once open
//! again its stamp is the higher of its own and the catalog's.

use crate::action::Access;
use crate::action::ClusterAction;
use crate::action::Resource;
use crate::db_files::DbFiles;
use crate::server_db::ServerDb;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;

#[derive(Debug, PartialEq)]
pub(crate) enum Stamped {
    /// Every resource the log stamps holds it, it was applied.
    All,
    /// No resource the log stamps holds it, it was not applied.
    None,
    /// Only some hold it, the rest lost its effect.
    Some(Vec<Resource>),
}

pub(crate) async fn stamp<P: ServerPlatform>(
    db: &ServerDb<P>,
    db_files: &DbFiles<P>,
    resource: &Resource,
) -> ServerResult<u64> {
    let barrier = db.barrier_stamp().await?;
    Ok(own_stamp(db, db_files, resource).await?.max(barrier))
}

pub(crate) async fn stamped<P: ServerPlatform>(
    db: &ServerDb<P>,
    db_files: &DbFiles<P>,
    index: u64,
    action: &ClusterAction,
) -> ServerResult<Stamped> {
    if db.barrier_stamp().await? >= index {
        return Ok(Stamped::All);
    }

    let holders = match action.access() {
        Access::Resources { write, .. } => write,
        Access::Barrier => vec![],
    };
    let mut below = vec![];

    for resource in &holders {
        if own_stamp(db, db_files, resource).await? < index {
            below.push(resource.clone());
        }
    }

    Ok(if below.len() == holders.len() {
        Stamped::None
    } else if below.is_empty() {
        Stamped::All
    } else {
        Stamped::Some(below)
    })
}

pub(crate) async fn accept<P: ServerPlatform>(
    db: &ServerDb<P>,
    db_files: &DbFiles<P>,
    resource: &Resource,
    index: u64,
) -> ServerResult {
    if let Resource::Db(name) = resource
        && let Some(stamp) = db_files.db_stamp(name).await?
    {
        return if stamp < index {
            db_files.set_db_stamp(name, index).await
        } else {
            Ok(())
        };
    }

    if catalog_stamp(db, resource).await? < index {
        db.set_stamp(resource, index).await
    } else {
        Ok(())
    }
}

async fn own_stamp<P: ServerPlatform>(
    db: &ServerDb<P>,
    db_files: &DbFiles<P>,
    resource: &Resource,
) -> ServerResult<u64> {
    if let Resource::Db(name) = resource
        && let Some(stamp) = db_files.db_stamp(name).await?
    {
        return Ok(stamp.max(catalog_stamp(db, resource).await?));
    }

    catalog_stamp(db, resource).await
}

async fn catalog_stamp<P: ServerPlatform>(
    db: &ServerDb<P>,
    resource: &Resource,
) -> ServerResult<u64> {
    match resource {
        Resource::User(name) => db.user_stamp(name).await,
        Resource::Db(_) => db.tombstone(resource.clone()).await,
        Resource::DbMeta(name) => db.db_meta_stamp(name).await,
        Resource::Dashboard(owner, name) => db.dashboard_stamp(owner, name).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::dashboard_save::DashboardSave;
    use crate::action::db_add::DbAdd;
    use crate::action::db_delete::DbDelete;
    use crate::action::remove_all_tokens::RemoveAllTokens;
    use crate::action::user_add::UserAdd;
    use crate::db_files::DbName;
    use crate::server_state::ServerState;
    use crate::server_state::test_state;
    use agdb_api::DbKind;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use std::io::ErrorKind;

    fn user_add(user: &str) -> ClusterAction {
        UserAdd {
            user: user.to_string(),
            password: vec![1],
            salt: vec![2],
        }
        .into()
    }

    fn db_add() -> ClusterAction {
        DbAdd {
            owner: "alice".to_string(),
            db: "db".to_string(),
            db_type: DbKind::Memory,
            files: None,
        }
        .into()
    }

    async fn applied(actions: Vec<(u64, ClusterAction)>) -> ServerState<TestPlatform> {
        let state = test_state().await;
        for (index, action) in actions {
            action
                .exec_locked(index, state.server_db.clone(), state.db_files.clone())
                .await
                .unwrap();
        }
        state
    }

    async fn stamped_at(
        state: &ServerState<TestPlatform>,
        index: u64,
        action: &ClusterAction,
    ) -> Stamped {
        stamped(&state.server_db, &state.db_files, index, action)
            .await
            .unwrap()
    }

    async fn with_faulted_barrier() -> ServerState<TestPlatform> {
        let state = applied(vec![(1, user_add("alice")), (2, db_add())]).await;
        state.platform.fs.set_io_error(
            FsOp::Write,
            format!(
                "{}/{}",
                state.config.data_dir,
                crate::server_db::SERVER_DB_FILE
            ),
            ErrorKind::StorageFull,
        );
        assert!(state.server_db.at(30).remove_all_tokens().await.is_err());
        state
    }

    mod stamp {
        use super::*;

        #[tokio::test]
        async fn stamp_with_an_unreadable_barrier_should_report_the_storage_error() {
            // GIVEN
            let state = with_faulted_barrier().await;
            let resource = Resource::Db(DbName::new("alice", "db"));

            // WHEN
            let error = stamp(&state.server_db, &state.db_files, &resource)
                .await
                .unwrap_err();

            // THEN
            assert!(!error.is_deterministic());
        }

        #[tokio::test]
        async fn stamp_of_a_db_with_an_unreadable_catalog_stamp_should_report_the_storage_error() {
            // GIVEN
            let state = applied(vec![(1, user_add("alice")), (2, db_add())]).await;
            let resource = Resource::Db(DbName::new("alice", "db"));

            // WHEN
            let (result, failed) = crate::server_db::fail_query_after(
                0,
                stamp(&state.server_db, &state.db_files, &resource),
            )
            .await;

            // THEN
            assert!(failed);
            assert!(!result.unwrap_err().is_deterministic());
        }

        #[tokio::test]
        async fn stamp_should_be_the_own_stamp_of_each_resource() {
            // GIVEN
            let state = applied(vec![
                (1, user_add("alice")),
                (2, db_add()),
                (
                    3,
                    DashboardSave {
                        owner: "alice".to_string(),
                        name: "dash".to_string(),
                        config: "{}".to_string(),
                        create: true,
                        updated: 0,
                    }
                    .into(),
                ),
            ])
            .await;
            let name = DbName::new("alice", "db");

            // WHEN
            let mut stamps = vec![];
            for resource in [
                Resource::User("alice".to_string()),
                Resource::Db(name.clone()),
                Resource::DbMeta(name),
                Resource::Dashboard("alice".to_string(), "dash".to_string()),
                Resource::User("bob".to_string()),
            ] {
                stamps.push(
                    stamp(&state.server_db, &state.db_files, &resource)
                        .await
                        .unwrap(),
                );
            }

            // THEN
            assert_eq!(stamps, vec![1, 2, 2, 3, 0]);
        }

        #[tokio::test]
        async fn stamp_below_the_barrier_should_be_the_barrier() {
            // GIVEN
            let state = applied(vec![(1, user_add("alice")), (2, RemoveAllTokens {}.into())]).await;

            // WHEN
            let stamp = stamp(
                &state.server_db,
                &state.db_files,
                &Resource::User("alice".to_string()),
            )
            .await
            .unwrap();

            // THEN
            assert_eq!(stamp, 2);
        }
    }

    mod stamped {
        use super::*;

        #[tokio::test]
        async fn stamped_with_an_unreadable_barrier_should_report_the_storage_error() {
            // GIVEN
            let state = with_faulted_barrier().await;

            // WHEN
            let error = stamped(&state.server_db, &state.db_files, 30, &db_add())
                .await
                .unwrap_err();

            // THEN
            assert!(!error.is_deterministic());
        }

        #[tokio::test]
        async fn stamped_above_every_holder_should_be_none() {
            // GIVEN
            let state = applied(vec![(1, user_add("alice")), (2, db_add())]).await;

            // WHEN
            let stamped = stamped_at(&state, 3, &db_add()).await;

            // THEN
            assert_eq!(stamped, Stamped::None);
        }

        #[tokio::test]
        async fn stamped_at_or_below_every_holder_should_be_all() {
            // GIVEN
            let state = applied(vec![(1, user_add("alice")), (2, db_add())]).await;

            // WHEN
            let at = stamped_at(&state, 2, &db_add()).await;
            let below = stamped_at(&state, 1, &user_add("alice")).await;

            // THEN
            assert_eq!(at, Stamped::All);
            assert_eq!(below, Stamped::All);
        }

        #[tokio::test]
        async fn stamped_at_or_below_the_barrier_should_be_all() {
            // GIVEN
            let state = applied(vec![(1, user_add("alice")), (3, RemoveAllTokens {}.into())]).await;

            // WHEN
            let unstamped = stamped_at(&state, 2, &user_add("bob")).await;
            let barrier = stamped_at(&state, 3, &RemoveAllTokens {}.into()).await;

            // THEN
            assert_eq!(unstamped, Stamped::All);
            assert_eq!(barrier, Stamped::All);
        }

        #[tokio::test]
        async fn stamped_of_some_holders_should_be_the_unstamped_ones() {
            // GIVEN
            let state = applied(vec![(1, user_add("alice"))]).await;
            crate::db_files::testing::add_files(
                &state.db_files,
                2,
                &DbName::new("alice", "db"),
                DbKind::Memory,
            )
            .await;

            // WHEN
            let stamped = stamped_at(&state, 2, &db_add()).await;

            // THEN
            assert_eq!(
                stamped,
                Stamped::Some(vec![Resource::DbMeta(DbName::new("alice", "db"))])
            );
        }

        #[tokio::test]
        async fn stamped_of_a_removal_should_be_by_the_tombstones() {
            // GIVEN
            let delete: ClusterAction = DbDelete {
                owner: "alice".to_string(),
                db: "db".to_string(),
            }
            .into();
            let state = applied(vec![
                (1, user_add("alice")),
                (2, db_add()),
                (3, delete.clone()),
            ])
            .await;

            // WHEN
            let stamped = (
                stamped_at(&state, 3, &delete).await,
                stamped_at(&state, 4, &delete).await,
            );

            // THEN
            assert_eq!(stamped, (Stamped::All, Stamped::None));
        }
    }

    mod accept {
        use super::*;

        #[tokio::test]
        async fn accept_with_an_unreadable_catalog_stamp_should_keep_the_resource_stamp() {
            // GIVEN
            let state = applied(vec![(1, user_add("alice"))]).await;
            let resource = Resource::User("alice".into());

            // WHEN
            let (result, failed) = crate::server_db::fail_query_after(
                0,
                accept(&state.server_db, &state.db_files, &resource, 2),
            )
            .await;

            // THEN
            assert!(failed);
            assert!(!result.unwrap_err().is_deterministic());
            assert_eq!(state.server_db.user_stamp("alice").await.unwrap(), 1);
        }

        #[tokio::test]
        async fn accept_with_an_unreadable_database_stamp_should_report_the_storage_error() {
            // GIVEN
            let state = applied(vec![
                (1, user_add("alice")),
                (
                    2,
                    DbAdd {
                        owner: "alice".into(),
                        db: "db".into(),
                        db_type: DbKind::File,
                        files: None,
                    }
                    .into(),
                ),
            ])
            .await;
            let name = DbName::new("alice", "db");
            let resource = Resource::Db(name.clone());
            state.platform.fs.set_io_error(
                FsOp::Write,
                crate::db_files::db_file("alice", "db", &state.config),
                ErrorKind::StorageFull,
            );
            assert!(state.db_files.set_db_stamp(&name, 3).await.is_err());

            // WHEN
            let error = accept(&state.server_db, &state.db_files, &resource, 4)
                .await
                .unwrap_err();

            // THEN
            assert!(!error.is_deterministic());
            assert!(
                stamp(&state.server_db, &state.db_files, &resource)
                    .await
                    .is_err()
            );
            state.platform.fs.clear_faults();
            state.db_files.set_db_stamp(&name, 3).await.unwrap();
            accept(&state.server_db, &state.db_files, &resource, 4)
                .await
                .unwrap();
            assert_eq!(
                stamp(&state.server_db, &state.db_files, &resource)
                    .await
                    .unwrap(),
                4
            );
        }

        async fn own_stamps(state: &ServerState<TestPlatform>, resources: &[Resource]) -> Vec<u64> {
            let mut stamps = vec![];
            for resource in resources {
                stamps.push(
                    own_stamp(&state.server_db, &state.db_files, resource)
                        .await
                        .unwrap(),
                );
            }
            stamps
        }

        #[tokio::test]
        async fn accept_should_stamp_every_resource_whether_it_exists_or_not() {
            // GIVEN
            let state = applied(vec![(1, user_add("alice")), (2, db_add())]).await;
            let users = state.server_db.user_count().await.unwrap();
            let name = DbName::new("alice", "db");
            let resources = [
                Resource::User("alice".to_string()),
                Resource::Db(name.clone()),
                Resource::DbMeta(name),
                Resource::User("bob".to_string()),
                Resource::Db(DbName::new("bob", "db")),
                Resource::Dashboard("alice".to_string(), "dash".to_string()),
            ];

            // WHEN
            for resource in &resources {
                accept(&state.server_db, &state.db_files, resource, 5)
                    .await
                    .unwrap();
            }

            // THEN
            assert_eq!(own_stamps(&state, &resources).await, vec![5; 6]);
            assert_eq!(state.server_db.user_count().await.unwrap(), users);
        }

        async fn unavailable() -> (ServerState<TestPlatform>, DbName) {
            let state = applied(vec![
                (1, user_add("alice")),
                (
                    2,
                    DbAdd {
                        owner: "alice".into(),
                        db: "db".into(),
                        db_type: DbKind::File,
                        files: None,
                    }
                    .into(),
                ),
            ])
            .await;
            let name = DbName::new("alice", "db");
            state.db_files.close(&name, DbKind::File, "lost");
            (state, name)
        }

        #[tokio::test]
        async fn accept_of_an_unavailable_db_should_stamp_it() {
            // GIVEN
            let (state, name) = unavailable().await;
            let resource = Resource::Db(name);

            // WHEN
            accept(&state.server_db, &state.db_files, &resource, 5)
                .await
                .unwrap();

            // THEN
            assert_eq!(
                stamp(&state.server_db, &state.db_files, &resource)
                    .await
                    .unwrap(),
                5
            );
        }

        #[tokio::test]
        async fn accept_of_an_unavailable_db_should_keep_its_stamp_once_reopened() {
            // GIVEN
            let (state, name) = unavailable().await;
            let resource = Resource::Db(name.clone());
            accept(&state.server_db, &state.db_files, &resource, 5)
                .await
                .unwrap();

            // WHEN
            state
                .db_files
                .acquire(crate::db_files::write_all(std::slice::from_ref(&name)))
                .await
                .recover_db(&name)
                .await
                .unwrap();

            // THEN
            assert_eq!(state.db_files.db_stamp(&name).await.unwrap(), Some(2));
            assert_eq!(
                stamp(&state.server_db, &state.db_files, &resource)
                    .await
                    .unwrap(),
                5
            );
        }

        #[tokio::test]
        async fn accept_below_the_own_stamp_should_keep_it() {
            // GIVEN
            let state = applied(vec![(1, user_add("alice")), (4, db_add())]).await;
            let name = DbName::new("alice", "db");
            let resources = [
                Resource::User("alice".to_string()),
                Resource::Db(name.clone()),
                Resource::DbMeta(name),
            ];

            // WHEN
            for resource in &resources {
                accept(&state.server_db, &state.db_files, resource, 3)
                    .await
                    .unwrap();
            }

            // THEN
            assert_eq!(own_stamps(&state, &resources).await, vec![3, 4, 4]);
        }
    }
}
