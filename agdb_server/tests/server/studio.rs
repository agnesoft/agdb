use crate::runner::Test;
use crate::runner::tests;
use crate::test_server::TestServer;
use crate::test_server::TestServerImpl;
use crate::test_server::default_config;
use crate::test_server::reqwest_client;
use crate::test_server::send;
use agdb_api::config_impl::ConfigImpl;

async fn studio_serves_the_index_under_the_basepath() -> anyhow::Result<()> {
    let config = ConfigImpl {
        basepath: "/public".to_string(),
        ..default_config()
    };

    let server = TestServerImpl::with_config(config).await?;

    let response = send(reqwest_client().get(format!("{}/studio", server.address))).await?;
    assert_eq!(response.status, 200);
    assert_eq!(response.headers["content-type"], "text/html");

    Ok(())
}

async fn studio_rewrites_asset_urls_for_the_basepath() -> anyhow::Result<()> {
    let config = ConfigImpl {
        basepath: "/public".to_string(),
        ..default_config()
    };

    let server = TestServerImpl::with_config(config).await?;

    let response = send(reqwest_client().get(format!("{}/studio", server.address))).await?;
    assert_eq!(response.status, 200);
    let index = response.text_lossy();

    let mut js_paths: Vec<String> = Vec::new();

    for fragment in index.split("src=\"").skip(1) {
        if let Some(end) = fragment.find('"') {
            let path = &fragment[..end];
            if path.contains("/studio/assets/") && path.ends_with(".js") {
                js_paths.push(path.to_string());
            }
        }
    }

    for fragment in index.split("href=\"").skip(1) {
        if let Some(end) = fragment.find('"') {
            let path = &fragment[..end];
            if path.contains("/studio/assets/") && path.ends_with(".js") {
                js_paths.push(path.to_string());
            }
        }
    }

    assert!(
        !js_paths.is_empty(),
        "no JS asset paths found in served HTML"
    );

    for js_path in &js_paths {
        assert!(
            js_path.starts_with("/public/studio/assets/"),
            "JS path should have basepath prefix: {js_path}"
        );

        let js_url = format!(
            "{}{}",
            server.address,
            js_path.strip_prefix("/public").unwrap_or(js_path)
        );

        let response = send(reqwest_client().get(js_url)).await?;
        assert_eq!(response.status, 200, "{js_path}");
        let js = response.text_lossy();

        assert!(
            !js.contains("https://localhost:3000"),
            "{js_path} still contains https://localhost:3000"
        );

        assert!(
            !js.contains("http://localhost:3000"),
            "{js_path} still contains http://localhost:3000"
        );

        let bad_studio_prefix = ["\"/studio", "'/studio", "`/studio"]
            .iter()
            .filter_map(|needle| js.match_indices(needle).next())
            .next()
            .map(|(idx, _)| &js[idx..idx + 80.min(js.len().saturating_sub(idx))]);

        assert!(
            bad_studio_prefix.is_none(),
            "{js_path} still contains an unreplaced /studio literal prefix: {:?}",
            bad_studio_prefix
        );
    }

    Ok(())
}

async fn studio_serves_the_index_for_client_routes() -> anyhow::Result<()> {
    // GIVEN
    let server = TestServer::new().await?;
    let client = reqwest_client();
    let index = send(client.get(server.url("/studio/"))).await?;
    assert_eq!(index.status, 200);
    assert!(!index.body.is_empty());

    for path in ["/studio/index.html", "/studio/client-route"] {
        // WHEN
        let response = send(client.get(server.url(path))).await?;

        // THEN
        assert_eq!(response.status, 200, "{path}");
        assert_eq!(response.headers["content-type"], "text/html", "{path}");
        assert_eq!(response.body, index.body, "{path}");
    }

    Ok(())
}

pub(super) const TESTS: &[Test] = tests![
    studio_serves_the_index_under_the_basepath,
    studio_rewrites_asset_urls_for_the_basepath,
    studio_serves_the_index_for_client_routes,
];
