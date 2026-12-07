use crate::runner::Test;
use crate::runner::tests;
use crate::test_server::test_error::TestError;

async fn exec_negotiates_encoding() -> Result<(), TestError> {
    use crate::test_server::ADMIN;
    use crate::test_server::TestServer;
    use crate::test_server::next_db_name;
    use crate::test_server::next_user_name;
    use crate::test_server::reqwest_client;
    use crate::test_server::send;
    use agdb::AgdbSerialize;
    use agdb::QueryBuilder;
    use agdb::QueryResult;
    use agdb::QueryType;
    use agdb_api::BINARY_CONTENT_TYPE;
    use agdb_api::DbKind;

    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Memory).await?;
    let token = server.api.token.clone().unwrap_or_default();
    let url = format!("{}/db/{owner}/{db}/exec_mut", server.api.base_url());
    let queries: Vec<QueryType> = vec![QueryBuilder::insert().nodes().count(1).query().into()];
    let client = reqwest_client();

    let json = send(client.post(&url).bearer_auth(&token).json(&queries)).await?;
    assert_eq!(json.status, 200);
    assert_eq!(json.headers["content-type"], "application/json");
    assert_eq!(
        serde_json::from_slice::<Vec<QueryResult>>(&json.body)?[0].result,
        1
    );

    let binary_request = AgdbSerialize::serialize(&queries);
    let binary = send(
        client
            .post(&url)
            .bearer_auth(&token)
            .header("content-type", BINARY_CONTENT_TYPE)
            .body(binary_request.clone()),
    )
    .await?;
    assert_eq!(binary.status, 200);
    assert_eq!(binary.headers["content-type"], BINARY_CONTENT_TYPE);
    let results = <Vec<QueryResult> as AgdbSerialize>::deserialize(&binary.body)?;
    assert_eq!(results[0].ids(), vec![agdb::DbId(2)]);

    let truncated = send(
        client
            .post(&url)
            .bearer_auth(&token)
            .header("content-type", BINARY_CONTENT_TYPE)
            .body(binary_request[..binary_request.len() - 1].to_vec()),
    )
    .await?;
    assert_eq!(truncated.status, 400);

    Ok(())
}

async fn exec_falls_back_to_json_for_older_servers() -> Result<(), TestError> {
    use agdb::QueryBuilder;
    use agdb::QueryResult;
    use agdb::QueryType;
    use agdb_api::AgdbApi;
    use agdb_api::BINARY_CONTENT_TYPE;
    use agdb_api::ReqwestClient;
    use axum::http::HeaderMap;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    #[derive(Default)]
    struct OldServer {
        binary_attempts: AtomicUsize,
        down: AtomicBool,
    }

    // Like servers that predate binary support: JSON only, 415 otherwise.
    async fn exec(
        axum::extract::State(state): axum::extract::State<Arc<OldServer>>,
        headers: HeaderMap,
        body: axum::body::Bytes,
    ) -> axum::response::Response {
        if state.down.swap(false, Ordering::Relaxed) {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }

        if headers["content-type"] == BINARY_CONTENT_TYPE {
            state.binary_attempts.fetch_add(1, Ordering::Relaxed);
            return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
        }

        let queries: Vec<QueryType> = serde_json::from_slice(&body).unwrap_or_default();
        axum::Json(vec![QueryResult::default(); queries.len()]).into_response()
    }

    let state = Arc::new(OldServer::default());
    let app = axum::Router::new()
        .route("/api/v1/db/{owner}/{db}/exec", axum::routing::post(exec))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, app).await });
    let api = AgdbApi::new(ReqwestClient::new(), &address);
    let queries: Vec<QueryType> = vec![QueryBuilder::select().node_count().query().into()];

    assert_eq!(api.db_exec("o", "d", &queries).await?.1.len(), 1);
    assert_eq!(api.db_exec("o", "d", &queries).await?.1.len(), 1);
    assert_eq!(state.binary_attempts.load(Ordering::Relaxed), 1);

    // An outage may be an upgrade, so binary is tried again afterwards.
    state.down.store(true, Ordering::Relaxed);
    assert_eq!(
        api.db_exec("o", "d", &queries).await.unwrap_err().status,
        Some(503)
    );
    assert_eq!(api.db_exec("o", "d", &queries).await?.1.len(), 1);
    assert_eq!(state.binary_attempts.load(Ordering::Relaxed), 2);

    Ok(())
}

async fn exec_rejects_missing_result_references_and_rolls_back_mutations() -> Result<(), TestError>
{
    use crate::test_server::{ADMIN, TestServer, next_db_name, next_user_name};
    use agdb::{QueryBuilder, QueryType};
    use agdb_api::DbKind;

    // GIVEN
    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Memory).await?;
    let reads: Vec<QueryType> = vec![
        QueryBuilder::select().aliases().ids(":9").query().into(),
        QueryBuilder::select().keys().ids(":9").query().into(),
        QueryBuilder::select().key_count().ids(":9").query().into(),
        QueryBuilder::select().ids(":9").query().into(),
    ];
    let writes: Vec<QueryType> = vec![
        QueryBuilder::insert()
            .aliases("node")
            .ids(":9")
            .query()
            .into(),
        QueryBuilder::insert()
            .edges()
            .ids(":9")
            .from(1)
            .to(2)
            .query()
            .into(),
        QueryBuilder::insert()
            .edges()
            .from(":9")
            .to(2)
            .query()
            .into(),
        QueryBuilder::insert()
            .edges()
            .from(1)
            .to(":9")
            .query()
            .into(),
        QueryBuilder::insert()
            .nodes()
            .ids(":9")
            .count(1)
            .query()
            .into(),
        QueryBuilder::insert()
            .values_uniform([("key", 1).into()])
            .ids(":9")
            .query()
            .into(),
        QueryBuilder::remove().ids(":9").query().into(),
        QueryBuilder::remove()
            .values("key")
            .ids(":9")
            .query()
            .into(),
    ];
    let insert: QueryType = QueryBuilder::insert().nodes().count(2).query().into();

    // WHEN
    for query in &reads {
        let error = server
            .api
            .db_exec(owner, db, std::slice::from_ref(query))
            .await
            .unwrap_err();

        // THEN
        assert_eq!(error.status, Some(470));
        assert!(
            error
                .description
                .contains("Results index out of bounds '9'")
        );
    }

    // WHEN
    for query in reads.into_iter().chain(writes) {
        let error = server
            .api
            .db_exec_mut(owner, db, &[insert.clone(), query])
            .await
            .unwrap_err();

        // THEN
        assert_eq!(error.status, Some(470));
        assert!(
            error
                .description
                .contains("Results index out of bounds '9'")
        );
    }

    let (_, results) = server
        .api
        .db_exec(
            owner,
            db,
            &[QueryBuilder::select().node_count().query().into()],
        )
        .await?;
    assert_eq!(results[0].result, 0);
    Ok(())
}

async fn read_only() -> Result<(), TestError> {
    use crate::test_server::ADMIN;
    use crate::test_server::TestServer;
    use crate::test_server::next_db_name;
    use crate::test_server::next_user_name;
    use crate::test_server::reqwest_client;
    use crate::test_server::send;
    use agdb::DbElement;
    use agdb::DbId;
    use agdb::QueryBuilder;
    use agdb::QueryResult;
    use agdb::QueryType;
    use agdb_api::DbKind;

    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.user_login(owner, owner).await?;
    server.api.db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[QueryBuilder::insert()
        .nodes()
        .aliases("root")
        .values([[("key", 1.1).into()]])
        .query()
        .into()];
    let (status, _) = server.api.db_exec_mut(owner, db, queries).await?;
    assert_eq!(status, 200);
    let queries: &[QueryType] = &[QueryBuilder::select().ids("root").query().into()];
    let (status, results) = server.api.db_exec(owner, db, queries).await?;
    assert_eq!(status, 200);
    let response = send(
        reqwest_client()
            .post(format!(
                "{}/db/{owner}/{db}/exec_mut",
                server.api.base_url()
            ))
            .bearer_auth(server.api.token.as_deref().unwrap())
            .json(queries),
    )
    .await?;
    assert_eq!(response.status, 200);
    assert_eq!(response.headers["commit-index"], "0");
    assert_eq!(
        serde_json::from_slice::<Vec<QueryResult>>(&response.body)?,
        results
    );

    let malformed = [QueryBuilder::select().ids("missing").query().into()];
    let error = server
        .api
        .db_exec_mut(owner, db, &malformed)
        .await
        .unwrap_err();
    assert!(error.description.contains("missing"));

    let write = [QueryBuilder::insert().nodes().count(1).query().into()];
    let error = server.api.db_exec(owner, db, &write).await.unwrap_err();
    assert_eq!(error.status, Some(403));
    let expected = vec![QueryResult {
        result: 1,
        elements: vec![DbElement {
            id: DbId(1),
            from: DbId::default(),
            to: DbId::default(),
            values: vec![("key", 1.1).into()],
        }],
    }];
    assert_eq!(results, expected);
    Ok(())
}

async fn admin_read_only() -> Result<(), TestError> {
    use crate::test_server::ADMIN;
    use crate::test_server::TestServer;
    use crate::test_server::next_db_name;
    use crate::test_server::next_user_name;
    use crate::test_server::reqwest_client;
    use crate::test_server::send;
    use agdb::DbElement;
    use agdb::DbId;
    use agdb::QueryBuilder;
    use agdb::QueryResult;
    use agdb::QueryType;
    use agdb_api::DbKind;

    let mut server = TestServer::new().await?;
    let owner = &next_user_name();
    let db = &next_db_name();
    server.api.user_login(ADMIN, ADMIN).await?;
    server.api.admin_user_add(owner, owner).await?;
    server.api.admin_db_add(owner, db, DbKind::Mapped).await?;
    let queries: &[QueryType] = &[QueryBuilder::insert()
        .nodes()
        .aliases("root")
        .values([[("key", 1.1).into()]])
        .query()
        .into()];
    let (status, _) = server.api.admin_db_exec_mut(owner, db, queries).await?;
    assert_eq!(status, 200);
    let queries: &[QueryType] = &[QueryBuilder::select().ids("root").query().into()];
    let (status, results) = server.api.admin_db_exec(owner, db, queries).await?;
    assert_eq!(status, 200);
    let response = send(
        reqwest_client()
            .post(format!(
                "{}/admin/db/{owner}/{db}/exec_mut",
                server.api.base_url()
            ))
            .bearer_auth(server.api.token.as_deref().unwrap())
            .json(queries),
    )
    .await?;
    assert_eq!(response.status, 200);
    assert_eq!(response.headers["commit-index"], "0");
    assert_eq!(
        serde_json::from_slice::<Vec<QueryResult>>(&response.body)?,
        results
    );

    let malformed = [QueryBuilder::select().ids("missing").query().into()];
    let error = server
        .api
        .admin_db_exec_mut(owner, db, &malformed)
        .await
        .unwrap_err();
    assert!(error.description.contains("missing"));

    let write = [QueryBuilder::insert().nodes().count(1).query().into()];
    let error = server
        .api
        .admin_db_exec(owner, db, &write)
        .await
        .unwrap_err();
    assert_eq!(error.status, Some(403));
    let expected = vec![QueryResult {
        result: 1,
        elements: vec![DbElement {
            id: DbId(1),
            from: DbId::default(),
            to: DbId::default(),
            values: vec![("key", 1.1).into()],
        }],
    }];
    assert_eq!(results, expected);
    Ok(())
}

pub(super) const TESTS: &[Test] = tests![
    exec_negotiates_encoding,
    exec_falls_back_to_json_for_older_servers,
    exec_rejects_missing_result_references_and_rolls_back_mutations,
    read_only,
    admin_read_only,
];
