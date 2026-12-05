use crate::config::Config;
use crate::routes::ServerResult;
use crate::server_error::ServerError;
use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use include_dir::Dir;
use include_dir::File;
use include_dir::include_dir;
use std::collections::HashMap;
use std::sync::OnceLock;

const DEFAULT_SERVER_HTTPS: &str = "https://localhost:3000";
const DEFAULT_SERVER_HTTP: &str = "http://localhost:3000";
static AGDB_STUDIO: Dir = include_dir!("agdb_studio/app/dist");
type StudioFiles = OnceLock<HashMap<String, StudioFile>>;
type StudioResponse<'a> = (StatusCode, [(&'static str, &'static str); 1], &'a [u8]);
static STUDIO_FILES: StudioFiles = OnceLock::new();

struct StudioFile {
    content: Vec<u8>,
    content_type: &'static str,
}

fn all_files<'a>(dir: &'a Dir<'a>) -> Vec<&'a File<'a>> {
    let mut files: Vec<&File> = dir.files().collect();
    for subdir in dir.dirs() {
        files.extend(all_files(subdir));
    }
    files
}

fn content_type(path: &str) -> &'static str {
    if path.ends_with(".js") {
        "application/javascript"
    } else if path.ends_with(".css") {
        "text/css"
    } else if path.ends_with(".svg") {
        "image/svg+xml"
    } else if path.ends_with(".ico") {
        "image/x-icon"
    } else {
        "text/html"
    }
}

pub(crate) fn init(config: &Config) -> ServerResult {
    load(&STUDIO_FILES, config)
}

fn load(studio: &StudioFiles, config: &Config) -> ServerResult {
    let mut files = HashMap::new();
    let server_url = config.server_url();
    let basepath = &config.basepath;

    for file in all_files(&AGDB_STUDIO) {
        let path = file.path().to_string_lossy().into_owned();

        let ct = content_type(&path);

        let content = if let Some(text) = file.contents_utf8() {
            let mut text = if text.contains(DEFAULT_SERVER_HTTPS) {
                text.replace(DEFAULT_SERVER_HTTPS, &server_url)
            } else {
                text.replace(DEFAULT_SERVER_HTTP, &server_url)
            };
            if !basepath.is_empty() {
                text = text.replace("\"/studio", &format!("\"{basepath}/studio"));
                text = text.replace("`/studio", &format!("`{basepath}/studio"));
                text = text.replace("'/studio", &format!("'{basepath}/studio"));
            }
            text.into_bytes()
        } else {
            file.contents().to_vec()
        };

        files.insert(
            path,
            StudioFile {
                content,
                content_type: ct,
            },
        );
    }

    studio
        .set(files)
        .map_err(|_| init_error("STUDIO_FILES already initialized"))
}

fn init_error(msg: &str) -> ServerError {
    ServerError::new(StatusCode::INTERNAL_SERVER_ERROR, msg)
}

fn serve<'a>(studio: &'a StudioFiles, path: &str) -> ServerResult<StudioResponse<'a>> {
    let files = studio.get().ok_or(ServerError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "studio files not initialized",
    ))?;
    let requested = if path.ends_with("index.html") {
        None
    } else {
        files.get(path)
    };

    let file = requested
        .or_else(|| files.get("index.html"))
        .ok_or(ServerError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "index.html not found",
        ))?;
    Ok((
        StatusCode::OK,
        [("Content-Type", file.content_type)],
        &file.content,
    ))
}

pub(crate) async fn studio_root() -> ServerResult<impl IntoResponse> {
    serve(&STUDIO_FILES, "index.html")
}

pub(crate) async fn studio(Path(file): Path<String>) -> ServerResult<impl IntoResponse> {
    serve(&STUDIO_FILES, &file)
}

#[cfg(test)]
mod tests {
    use super::*;

    mod load {
        use super::*;

        #[test]
        fn load_should_reject_a_second_initialization() {
            // GIVEN
            let config = std::sync::Arc::new(crate::config::default_config());
            let studio = StudioFiles::new();
            load(&studio, &config).unwrap();

            // WHEN
            let error = load(&studio, &config).unwrap_err();

            // THEN
            assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(error.description, "STUDIO_FILES already initialized");
        }
    }

    mod serve {
        use super::*;

        #[test]
        fn serve_without_assets_or_an_index_should_report_the_missing_content() {
            // GIVEN
            let studio = StudioFiles::new();

            // WHEN
            let uninitialized = serve(&studio, "index.html").unwrap_err();
            assert!(studio.set(HashMap::new()).is_ok());
            let missing = serve(&studio, "missing").unwrap_err();

            // THEN
            assert_eq!(uninitialized.description, "studio files not initialized");
            assert_eq!(missing.description, "index.html not found");
            assert_eq!(uninitialized.status, StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(missing.status, StatusCode::INTERNAL_SERVER_ERROR);
        }

        #[test]
        fn serve_should_return_the_asset_or_fall_back_to_the_index() {
            // GIVEN
            let config = std::sync::Arc::new(crate::config::default_config());
            let studio = StudioFiles::new();
            load(&studio, &config).unwrap();
            let files = studio.get().unwrap();
            let asset = files.keys().find(|path| path.ends_with(".js")).unwrap();

            // WHEN
            let (_, asset_headers, js) = serve(&studio, asset).unwrap();
            let (_, index_headers, index) = serve(&studio, "client-route").unwrap();
            let (_, explicit_headers, explicit_index) = serve(&studio, "index.html").unwrap();

            // THEN
            assert_eq!(asset_headers, [("Content-Type", "application/javascript")]);
            assert_eq!(js, files[asset].content);
            assert_eq!(index_headers, [("Content-Type", "text/html")]);
            assert_eq!(index, files["index.html"].content);
            assert_eq!((explicit_headers, explicit_index), (index_headers, index));
        }
    }
}
