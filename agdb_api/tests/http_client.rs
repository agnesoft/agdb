use agdb::QueryBuilder;
use agdb::QueryResult;
use agdb::QueryType;
use agdb_api::AgdbApi;
use agdb_api::AgdbApiResult;
use agdb_api::HttpClient;
use serde::Serialize;
use serde::de::DeserializeOwned;

struct MockClient;

impl HttpClient for MockClient {
    async fn delete(&self, _: &str, _: Option<&str>) -> AgdbApiResult<u16> {
        unreachable!()
    }

    async fn get<T: DeserializeOwned + Send>(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> AgdbApiResult<(u16, T)> {
        unreachable!()
    }

    async fn post<T: Serialize + Send, R: DeserializeOwned + Send>(
        &self,
        _: &str,
        _: Option<T>,
        _: Option<&str>,
    ) -> AgdbApiResult<(u16, R)> {
        unreachable!()
    }

    async fn put<T: Serialize + Send>(
        &self,
        _: &str,
        _: Option<T>,
        _: Option<&str>,
    ) -> AgdbApiResult<u16> {
        unreachable!()
    }

    async fn exec(
        &self,
        uri: &str,
        queries: &[QueryType],
        token: Option<&str>,
    ) -> AgdbApiResult<(u16, Vec<QueryResult>)> {
        assert_eq!(uri, "http://localhost/api/v1/db/o/d/exec");
        assert_eq!(token, Some("token"));
        assert_eq!(queries.len(), 1);
        Ok((200, vec![QueryResult::default()]))
    }
}

mod http_client {
    use super::*;

    mod exec {
        use super::*;

        #[tokio::test]
        async fn exec_of_a_custom_client_should_be_sendable_to_another_task() {
            let mut api = AgdbApi::new(MockClient, "localhost");
            api.token = Some("token".to_string());

            let result = tokio::spawn(async move {
                let queries = [QueryBuilder::select().node_count().query().into()];
                api.db_exec("o", "d", &queries).await
            })
            .await
            .unwrap()
            .unwrap();

            assert_eq!(result, (200, vec![QueryResult::default()]));
        }
    }
}
