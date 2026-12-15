use crate::runner::Test;
use crate::runner::tests;
use crate::test_server::ADMIN;
use crate::test_server::TestServer;
use crate::test_server::next_db_name;
use crate::test_server::next_user_name;
use crate::test_server::test_error::TestError;
use agdb::DbElement;
use agdb::DbId;
use agdb::QueryBuilder;
use agdb::QueryResult;
use agdb::QueryType;
use agdb_api::DbKind;
use agdb_api::DbUserRole;

async fn read_write() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[
        QueryBuilder::insert()
            .nodes()
            .aliases("root")
            .values([[("key", 1.1).into()]])
            .query()
            .into(),
        QueryBuilder::select().ids("root").query().into(),
    ];
    let (status, results) = server.api.db_exec_mut(owner, db, queries).await?;
    assert_eq!(status, 200);
    let expected = vec![
        QueryResult {
            result: 1,
            elements: vec![DbElement {
                id: DbId(1),
                from: DbId::default(),
                to: DbId::default(),
                values: vec![],
            }],
        },
        QueryResult {
            result: 1,
            elements: vec![DbElement {
                id: DbId(1),
                from: DbId::default(),
                to: DbId::default(),
                values: vec![("key", 1.1).into()],
            }],
        },
    ];
    assert_eq!(results, expected);
    Ok(())
}

async fn read_queries() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[QueryBuilder::insert()
        .nodes()
        .aliases("node1")
        .values([[("key", "value").into()]])
        .query()
        .into()];
    server.api.db_exec_mut(owner, db, queries).await?;
    let queries: &[QueryType] = &[
        QueryBuilder::search().from(1).query().into(),
        QueryBuilder::select().ids(1).query().into(),
        QueryBuilder::select().aliases().ids(1).query().into(),
        QueryBuilder::select().aliases().query().into(),
        QueryBuilder::select().edge_count().ids(1).query().into(),
        QueryBuilder::select()
            .edge_count_from()
            .ids(1)
            .query()
            .into(),
        QueryBuilder::select().edge_count_to().ids(1).query().into(),
        QueryBuilder::select().indexes().query().into(),
        QueryBuilder::select().keys().ids(1).query().into(),
        QueryBuilder::select().key_count().ids(1).query().into(),
        QueryBuilder::select().node_count().query().into(),
        QueryBuilder::select().values("key").ids(1).query().into(),
    ];
    let (status, results) = server.api.db_exec(owner, db, queries).await?;
    assert_eq!(status, 200);
    assert_eq!(results.len(), 12);
    Ok(())
}

async fn write_queries() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[
        QueryBuilder::insert().nodes().count(2).query().into(),
        QueryBuilder::insert()
            .aliases(["node1", "node2"])
            .ids([1, 2])
            .query()
            .into(),
        QueryBuilder::insert()
            .edges()
            .from("node1")
            .to("node2")
            .query()
            .into(),
        QueryBuilder::insert()
            .values([[("key", 1.1).into()]])
            .ids("node1")
            .query()
            .into(),
        QueryBuilder::insert().index("key").query().into(),
        QueryBuilder::search().from(1).query().into(),
        QueryBuilder::select().ids(1).query().into(),
        QueryBuilder::select().aliases().ids(1).query().into(),
        QueryBuilder::select().aliases().query().into(),
        QueryBuilder::select().edge_count().ids(1).query().into(),
        QueryBuilder::select()
            .edge_count_from()
            .ids(1)
            .query()
            .into(),
        QueryBuilder::select().edge_count_to().ids(1).query().into(),
        QueryBuilder::select().indexes().query().into(),
        QueryBuilder::select().keys().ids(1).query().into(),
        QueryBuilder::select().key_count().ids(1).query().into(),
        QueryBuilder::select().node_count().query().into(),
        QueryBuilder::select().values("key").ids(1).query().into(),
        QueryBuilder::remove().aliases("node2").query().into(),
        QueryBuilder::remove().index("key").query().into(),
        QueryBuilder::remove().values("key").ids(1).query().into(),
        QueryBuilder::remove().ids("node1").query().into(),
    ];
    let (status, results) = server.api.db_exec_mut(owner, db, queries).await?;
    assert_eq!(status, 200);
    assert_eq!(results.len(), 21);
    Ok(())
}

async fn use_result_of_previous_query() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[
        QueryBuilder::insert()
            .nodes()
            .aliases("users")
            .query()
            .into(),
        QueryBuilder::insert()
            .nodes()
            .values([[("key", 1.1).into()], [("key", 2.2).into()]])
            .query()
            .into(),
        QueryBuilder::insert()
            .edges()
            .from("users")
            .to(":1")
            .query()
            .into(),
        QueryBuilder::select()
            .ids(
                QueryBuilder::search()
                    .from("users")
                    .where_()
                    .keys("key")
                    .query(),
            )
            .query()
            .into(),
    ];
    let (status, results) = server.api.db_exec_mut(owner, db, queries).await?;
    assert_eq!(status, 200);
    assert_eq!(
        results[3],
        QueryResult {
            result: 2,
            elements: vec![
                DbElement {
                    id: DbId(3),
                    from: DbId::default(),
                    to: DbId(-2),
                    values: vec![("key", 2.2).into()]
                },
                DbElement {
                    id: DbId(2),
                    from: DbId::default(),
                    to: DbId(-1),
                    values: vec![("key", 1.1).into()]
                }
            ]
        }
    );

    Ok(())
}

async fn use_result_in_subquery() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[
        QueryBuilder::insert()
            .nodes()
            .aliases("users")
            .query()
            .into(),
        QueryBuilder::insert()
            .nodes()
            .values([[("key", 1.1).into()], [("key", 2.2).into()]])
            .query()
            .into(),
        QueryBuilder::insert()
            .edges()
            .from("users")
            .to(":1")
            .query()
            .into(),
        QueryBuilder::select()
            .ids(
                QueryBuilder::search()
                    .from(":0")
                    .where_()
                    .keys("key")
                    .query(),
            )
            .query()
            .into(),
    ];
    let (status, results) = server.api.db_exec_mut(owner, db, queries).await?;
    assert_eq!(status, 200);
    assert_eq!(
        results[3],
        QueryResult {
            result: 2,
            elements: vec![
                DbElement {
                    id: DbId(3),
                    from: DbId::default(),
                    to: DbId(-2),
                    values: vec![("key", 2.2).into()]
                },
                DbElement {
                    id: DbId(2),
                    from: DbId::default(),
                    to: DbId(-1),
                    values: vec![("key", 1.1).into()]
                }
            ]
        }
    );

    Ok(())
}

async fn use_result_in_condition() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[
        QueryBuilder::insert()
            .nodes()
            .aliases("users")
            .query()
            .into(),
        QueryBuilder::search()
            .from("users")
            .where_()
            .ids(":0")
            .query()
            .into(),
    ];
    let (status, results) = server.api.db_exec_mut(owner, db, queries).await?;
    assert_eq!(status, 200);
    assert_eq!(
        results[1],
        QueryResult {
            result: 1,
            elements: vec![DbElement {
                id: DbId(1),
                from: DbId::default(),
                to: DbId::default(),
                values: vec![]
            },]
        }
    );

    Ok(())
}

async fn use_result_in_search() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[
        QueryBuilder::insert().nodes().count(1).query().into(),
        QueryBuilder::insert().nodes().count(1).query().into(),
        QueryBuilder::insert()
            .edges()
            .from(":0")
            .to(":1")
            .query()
            .into(),
        QueryBuilder::search().from(":0").to(":1").query().into(),
    ];
    let (status, results) = server.api.db_exec_mut(owner, db, queries).await?;
    assert_eq!(status, 200);
    assert_eq!(
        results[3],
        QueryResult {
            result: 3,
            elements: vec![
                DbElement {
                    id: DbId(1),
                    from: DbId(-1),
                    to: DbId::default(),
                    values: vec![]
                },
                DbElement {
                    id: DbId(-1),
                    from: DbId(1),
                    to: DbId(2),
                    values: vec![]
                },
                DbElement {
                    id: DbId(2),
                    from: DbId::default(),
                    to: DbId(-1),
                    values: vec![]
                }
            ]
        }
    );
    Ok(())
}

async fn use_result_in_insert_ids() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[
        QueryBuilder::insert()
            .nodes()
            .aliases("root")
            .query()
            .into(),
        QueryBuilder::insert()
            .nodes()
            .ids(
                QueryBuilder::search()
                    .from("root")
                    .where_()
                    .node()
                    .and()
                    .neighbor()
                    .query(),
            )
            .count(3)
            .query()
            .into(),
        QueryBuilder::insert()
            .edges()
            .ids(
                QueryBuilder::search()
                    .from("root")
                    .to(":1")
                    .where_()
                    .edge()
                    .query(),
            )
            .from(":0")
            .to(":1")
            .query()
            .into(),
        QueryBuilder::search().from(":0").to(":1").query().into(),
    ];
    let (status, results) = server.api.db_exec_mut(owner, db, queries).await?;
    assert_eq!(status, 200);
    assert_eq!(
        results[3],
        QueryResult {
            result: 3,
            elements: vec![
                DbElement {
                    id: DbId(1),
                    from: DbId(-3),
                    to: DbId::default(),
                    values: vec![]
                },
                DbElement {
                    id: DbId(-1),
                    from: DbId(1),
                    to: DbId(2),
                    values: vec![]
                },
                DbElement {
                    id: DbId(2),
                    from: DbId::default(),
                    to: DbId(-1),
                    values: vec![]
                }
            ]
        }
    );
    Ok(())
}

async fn reentrant_queries() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[
        QueryBuilder::insert()
            .nodes()
            .aliases("root")
            .query()
            .into(),
        QueryBuilder::insert()
            .nodes()
            .ids(
                QueryBuilder::search()
                    .from(":0")
                    .where_()
                    .node()
                    .and()
                    .neighbor()
                    .query(),
            )
            .count(3)
            .query()
            .into(),
        QueryBuilder::search()
            .from(":0")
            .to(":1")
            .where_()
            .edge()
            .query()
            .into(),
        QueryBuilder::insert()
            .edges()
            .ids(":2")
            .from(":0")
            .to(":1")
            .query()
            .into(),
        QueryBuilder::search().from(":0").to(":1").query().into(),
        QueryBuilder::search().from(":0").to(":1").query().into(),
    ];
    let (status, results) = server.api.db_exec_mut(owner, db, queries).await?;
    assert_eq!(status, 200);
    assert_eq!(
        results[4],
        QueryResult {
            result: 3,
            elements: vec![
                DbElement {
                    id: DbId(1),
                    from: DbId(-3),
                    to: DbId::default(),
                    values: vec![]
                },
                DbElement {
                    id: DbId(-1),
                    from: DbId(1),
                    to: DbId(2),
                    values: vec![]
                },
                DbElement {
                    id: DbId(2),
                    from: DbId::default(),
                    to: DbId(-1),
                    values: vec![]
                }
            ]
        }
    );
    let (status, results) = server.api.db_exec_mut(owner, db, queries).await?;
    assert_eq!(status, 200);
    assert_eq!(
        results[4],
        QueryResult {
            result: 3,
            elements: vec![
                DbElement {
                    id: DbId(1),
                    from: DbId(-3),
                    to: DbId::default(),
                    values: vec![]
                },
                DbElement {
                    id: DbId(-3),
                    from: DbId(1),
                    to: DbId(4),
                    values: vec![]
                },
                DbElement {
                    id: DbId(4),
                    from: DbId::default(),
                    to: DbId(-3),
                    values: vec![]
                }
            ]
        }
    );
    Ok(())
}

async fn use_result_in_search_bad_query() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[QueryBuilder::search().from(":bad").query().into()];
    let error = server.api.db_exec(owner, db, queries).await.unwrap_err();
    assert_eq!(error.status, Some(470));
    assert_eq!(error.description, "Alias ':bad' not found");
    Ok(())
}

async fn use_result_in_search_empty_result() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[
        QueryBuilder::remove().ids(0).query().into(),
        QueryBuilder::search().from(":0").query().into(),
    ];
    let error = server
        .api
        .db_exec_mut(owner, db, queries)
        .await
        .unwrap_err();
    assert_eq!(error.status, Some(470));
    assert_eq!(error.description, "No element found in the result");
    Ok(())
}

async fn use_result_bad_query() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[QueryBuilder::insert()
        .aliases("alias")
        .ids(":bad")
        .query()
        .into()];
    let error = server
        .api
        .db_exec_mut(owner, db, queries)
        .await
        .unwrap_err();
    assert_eq!(error.status, Some(470));
    assert_eq!(error.description, "Alias ':bad' not found");
    Ok(())
}

async fn use_result_out_of_bounds() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[QueryBuilder::insert()
        .aliases("alias")
        .ids(":1")
        .query()
        .into()];
    let error = server
        .api
        .db_exec_mut(owner, db, queries)
        .await
        .unwrap_err();
    assert_eq!(error.status, Some(470));
    assert_eq!(error.description, "Results index out of bounds '1' (> 0)");
    Ok(())
}

async fn query_error() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[
        QueryBuilder::insert()
            .nodes()
            .values([[("key", 1.1).into()]])
            .query()
            .into(),
        QueryBuilder::select().ids("root").query().into(),
    ];
    let error = server
        .api
        .db_exec_mut(owner, db, queries)
        .await
        .unwrap_err();
    assert_eq!(error.status, Some(470));
    assert_eq!(error.description, "Alias 'root' not found");
    Ok(())
}

async fn compare_and_set_batch() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let setup: &[QueryType] = &[
        QueryBuilder::insert().index("id").query().into(),
        QueryBuilder::insert()
            .nodes()
            .values([[("id", 1).into(), ("version", 1).into()]])
            .query()
            .into(),
    ];
    server.api.db_exec_mut(owner, db, setup).await?;
    // WHY: the alias insert runs first so that the failing batch has a
    // change to roll back; each attempt has its own alias.
    let first_swap: &[QueryType] = &[
        QueryBuilder::insert()
            .nodes()
            .aliases("attempt:1")
            .query()
            .into(),
        QueryBuilder::insert()
            .values([[("version", 2).into()]])
            .search()
            .index("id")
            .value(1)
            .where_()
            .key("version")
            .value(1)
            .query()
            .into(),
    ];
    let stale_swap: &[QueryType] = &[
        QueryBuilder::insert()
            .nodes()
            .aliases("attempt:2")
            .query()
            .into(),
        QueryBuilder::insert()
            .values([[("version", 2).into()]])
            .search()
            .index("id")
            .value(1)
            .where_()
            .key("version")
            .value(1)
            .query()
            .into(),
    ];

    let (status, _) = server.api.db_exec_mut(owner, db, first_swap).await?;
    let stale = server
        .api
        .db_exec_mut(owner, db, stale_swap)
        .await
        .unwrap_err();

    assert_eq!(status, 200);
    assert_eq!(stale.status, Some(470));
    assert_eq!(stale.description, "Ids (0) must match values (1)");
    let check: &[QueryType] = &[
        QueryBuilder::select()
            .values("version")
            .search()
            .index("id")
            .value(1)
            .query()
            .into(),
        QueryBuilder::select().aliases().query().into(),
    ];
    let (_, results) = server.api.db_exec(owner, db, check).await?;
    assert_eq!(results[0].elements[0].values, vec![("version", 2).into()]);
    assert_eq!(results[1].elements.len(), 1);
    assert_eq!(
        results[1].elements[0].values,
        vec![("alias", "attempt:1").into()]
    );
    Ok(())
}

async fn permission_denied() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let user = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.admin_user_add(user, user).await?;
    server.api.admin_db_add(owner, db, DbKind::Mapped).await?;
    server
        .api
        .admin_db_user_add(owner, db, user, DbUserRole::Read)
        .await?;
    server.api.user_login(user, user).await?;
    let queries: &[QueryType] = &[
        QueryBuilder::insert()
            .nodes()
            .aliases("root")
            .values([[("key", 1.1).into()]])
            .query()
            .into(),
        QueryBuilder::select().ids("root").query().into(),
    ];
    let error = server
        .api
        .db_exec_mut(owner, db, queries)
        .await
        .unwrap_err();
    assert_eq!(error.status, Some(403));
    Ok(())
}

async fn db_not_found() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    let status = server
        .api
        .db_exec(owner, "db", &[])
        .await
        .unwrap_err()
        .status;
    assert_eq!(status, Some(404));
    Ok(())
}

async fn someone_elses_db() -> Result<(), TestError> {
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    let user = &next_user_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.admin_user_add(user, user).await?;
    server.api.admin_db_add(owner, db, DbKind::Memory).await?;
    server.api.user_login(user, user).await?;
    let status = server.api.db_exec(owner, db, &[]).await.unwrap_err().status;
    assert_eq!(status, Some(404));
    Ok(())
}

async fn no_token() -> Result<(), TestError> {
    let server = TestServer::new().await?;
    let status = server
        .api
        .db_exec("owner", "db", &[])
        .await
        .unwrap_err()
        .status;
    assert_eq!(status, Some(401));
    Ok(())
}

pub(super) const TESTS: &[Test] = tests![
    read_write,
    read_queries,
    write_queries,
    use_result_of_previous_query,
    use_result_in_subquery,
    use_result_in_condition,
    use_result_in_search,
    use_result_in_insert_ids,
    reentrant_queries,
    use_result_in_search_bad_query,
    use_result_in_search_empty_result,
    use_result_bad_query,
    use_result_out_of_bounds,
    query_error,
    compare_and_set_batch,
    permission_denied,
    db_not_found,
    someone_elses_db,
    no_token,
];
