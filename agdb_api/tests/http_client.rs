use agdb::QueryBuilder;
use agdb::QueryResult;
use agdb::QueryType;
use agdb_api::AgdbApiResult;
use agdb_api::HttpClient;
use serde::Serialize;
use serde::de::DeserializeOwned;

struct JsonClient<'a> {
    uri: &'a str,
    token: &'a Option<String>,
    queries: &'a [QueryType],
}

impl HttpClient for JsonClient<'_> {
    async fn delete(&self, _: &str, _: &Option<String>) -> AgdbApiResult<u16> {
        unreachable!()
    }

    async fn get<T: DeserializeOwned + Send>(
        &self,
        _: &str,
        _: &Option<String>,
    ) -> AgdbApiResult<(u16, T)> {
        unreachable!()
    }

    async fn post<T: Serialize + Send, R: DeserializeOwned + Send>(
        &self,
        uri: &str,
        json: Option<T>,
        token: &Option<String>,
    ) -> AgdbApiResult<(u16, R)> {
        assert_eq!(uri, self.uri);
        assert_eq!(token, self.token);
        assert_eq!(
            serde_json::to_value(json).unwrap(),
            serde_json::to_value(self.queries).unwrap()
        );
        let results = serde_json::to_value([QueryResult::default()]).unwrap();
        Ok((200, serde_json::from_value(results).unwrap()))
    }

    async fn put<T: Serialize + Send>(
        &self,
        _: &str,
        _: Option<T>,
        _: &Option<String>,
    ) -> AgdbApiResult<u16> {
        unreachable!()
    }
}

mod http_client {
    use super::*;

    mod exec {
        use super::*;

        #[tokio::test]
        async fn exec_should_post_the_query_batch_as_json() {
            let queries = [QueryBuilder::select().node_count().query().into()];
            let token = Some("token".to_string());
            let uri = "http://localhost/exec";
            let client = JsonClient {
                uri,
                token: &token,
                queries: &queries,
            };

            let result = client.exec(uri, &queries, &token).await.unwrap();

            assert_eq!(result, (200, vec![QueryResult::default()]));
        }
    }
}
