use crate::runner::Test;
use crate::runner::tests;
use crate::test_server::ADMIN;
use crate::test_server::TestServer;
use crate::test_server::next_db_name;
use crate::test_server::next_user_name;
use crate::test_server::test_error::TestError;
use agdb::QueryBuilder;
use agdb::QueryType;
use agdb_api::DbKind;
use agdb_api::DbUserRole;

async fn backup_overwrite() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[QueryBuilder::insert()
        .nodes()
        .aliases(["root"])
        .query()
        .into()];
    server.api.db_exec_mut(owner, db, queries).await?;
    let status = server.api.db_backup(owner, db).await?;
    assert_eq!(status, 201);
    assert!(
        server
            .api
            .db_list()
            .await?
            .1
            .iter()
            .any(|d| d.owner == *owner && d.db == *db && d.backup != 0)
    );
    let queries: &[QueryType] = &[QueryBuilder::remove().ids("root").query().into()];
    server.api.db_exec_mut(owner, db, queries).await?;
    let status = server.api.db_backup(owner, db).await?;
    assert_eq!(status, 201);
    assert!(
        server
            .api
            .db_list()
            .await?
            .1
            .iter()
            .any(|d| d.owner == *owner && d.db == *db && d.backup != 0)
    );
    let status = server.api.db_restore(owner, db).await?;
    assert_eq!(status, 201);
    let queries: &[QueryType] = &[QueryBuilder::select().ids("root").query().into()];
    let results = server
        .api
        .db_exec(owner, db, queries)
        .await
        .unwrap_err()
        .description;
    assert_eq!(results, "Alias 'root' not found");
    Ok(())
}

async fn backup_of_backup() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[QueryBuilder::insert()
        .nodes()
        .aliases(["root"])
        .query()
        .into()];
    server.api.db_exec_mut(owner, db, queries).await?;
    let status = server.api.db_backup(owner, db).await?;
    assert_eq!(status, 201);
    assert!(
        server
            .api
            .db_list()
            .await?
            .1
            .iter()
            .any(|d| d.owner == *owner && d.db == *db && d.backup != 0)
    );
    let queries: &[QueryType] = &[QueryBuilder::remove().ids("root").query().into()];
    server.api.db_exec_mut(owner, db, queries).await?;
    let status = server.api.db_restore(owner, db).await?;
    assert_eq!(status, 201);
    let status = server.api.db_restore(owner, db).await?;
    assert_eq!(status, 201);
    let queries: &[QueryType] = &[QueryBuilder::select().ids("root").query().into()];
    let results = server.api.db_exec(owner, db, queries).await?.1;
    assert_eq!(results[0].result, 1);

    Ok(())
}

async fn restore_no_backup() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let status = server.api.db_restore(owner, db).await.unwrap_err().status;
    assert_eq!(status, Some(404));
    let status = server.api.db_rollback(owner, db).await.unwrap_err().status;
    assert_eq!(status, Some(404));
    Ok(())
}

async fn in_memory() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Memory).await?;
    server
        .api
        .db_exec_mut(
            owner,
            db,
            &[QueryBuilder::insert().nodes().count(1).query().into()],
        )
        .await?;
    let status = server.api.db_backup(owner, db).await?;
    assert_eq!(status, 201);
    server
        .api
        .db_exec_mut(
            owner,
            db,
            &[QueryBuilder::insert().nodes().count(1).query().into()],
        )
        .await?;
    let status = server.api.db_restore(owner, db).await?;
    assert_eq!(status, 201);
    let status = server.api.db_rollback(owner, db).await?;
    assert_eq!(status, 201);
    let result = server
        .api
        .db_exec(
            owner,
            db,
            &[QueryBuilder::select().node_count().query().into()],
        )
        .await?
        .1;
    assert_eq!(result[0].result, 1);

    Ok(())
}

async fn non_admin() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let user = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.admin_user_add(user, user).await?;
    server.api.admin_db_add(owner, db, DbKind::Memory).await?;
    server
        .api
        .admin_db_user_add(owner, db, user, DbUserRole::Write)
        .await?;
    server.api.user_login(user, user).await?;
    let status = server.api.db_backup(owner, db).await.unwrap_err().status;
    assert_eq!(status, Some(403));
    let status = server.api.db_restore(owner, db).await.unwrap_err().status;
    assert_eq!(status, Some(403));
    let status = server.api.db_rollback(owner, db).await.unwrap_err().status;
    assert_eq!(status, Some(403));
    Ok(())
}

async fn no_token() -> Result<(), TestError> {
    let server = TestServer::new().await?;
    let status = server.api.db_backup("user", "db").await.unwrap_err().status;
    assert_eq!(status, Some(401));
    let status = server
        .api
        .db_restore("owner", "db")
        .await
        .unwrap_err()
        .status;
    assert_eq!(status, Some(401));
    let status = server
        .api
        .db_rollback("owner", "db")
        .await
        .unwrap_err()
        .status;
    assert_eq!(status, Some(401));
    Ok(())
}

pub(super) const TESTS: &[Test] = tests![
    backup_overwrite,
    backup_of_backup,
    restore_no_backup,
    in_memory,
    non_admin,
    no_token,
];
