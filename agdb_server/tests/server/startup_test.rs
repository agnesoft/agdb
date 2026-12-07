use crate::runner::Test;
use crate::runner::tests;
use crate::test_server::ADMIN;
use crate::test_server::CONFIG_FILE;
use crate::test_server::SERVER_DATA_DIR;
use crate::test_server::TestServerImpl;
use crate::test_server::default_config;
use crate::test_server::platform;
use crate::test_server::reqwest_client;
use crate::test_server::test_dir::TestDir;
use crate::test_server::test_error::TestError;
use agdb::QueryBuilder;
use agdb_api::AgdbApi;
use agdb_api::DbKind;
use agdb_api::ReqwestClient;
use agdb_api::config_impl::ConfigImpl;
use agplatform::CommandExt;
use agplatform::Env;
use agplatform::Fs;
use agplatform::Platform;
use agplatform::Process;
use std::collections::BTreeMap;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

const LOCK_FILE: &str = ".agdb_server.lock";

struct Exit {
    status: Option<i32>,
    stdout: String,
    stderr: String,
}

async fn run_server(dir: &Path, args: &[&str]) -> Result<Exit, TestError> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_agdb_server"));
    command.current_dir(dir).args(args);
    let output = match platform()
        .process()
        .run_async(command.timeout(std::time::Duration::from_secs(10)))
        .await
    {
        Ok(output) => output,
        Err(error) => error
            .command_output()
            .cloned()
            .ok_or_else(|| TestError::new(error.to_string()))?,
    };

    Ok(Exit {
        status: output.status,
        stdout: output.stdout_str()?.to_owned(),
        stderr: output.stderr_str()?.to_owned(),
    })
}

fn files(dir: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>, TestError> {
    let mut files = BTreeMap::new();
    let mut dirs = vec![dir.to_path_buf()];

    while let Some(dir) = dirs.pop() {
        for entry in platform().fs().read_dir(&dir)? {
            let entry = entry?;
            if entry.file_type().is_dir() {
                dirs.push(entry.path().to_path_buf());
            } else {
                // WHY: Windows refuses to read a file while another process holds its lock.
                let content = if entry.file_name() == LOCK_FILE {
                    platform()
                        .fs()
                        .metadata(entry.path())?
                        .len
                        .to_le_bytes()
                        .to_vec()
                } else {
                    platform().fs().read(entry.path())?
                };
                files.insert(entry.path().to_path_buf(), content);
            }
        }
    }

    Ok(files)
}

async fn version_and_help_print_without_touching_the_directory() -> Result<(), TestError> {
    // GIVEN
    let fixture = TestDir::new()?;

    // WHEN
    let version = run_server(&fixture.dir, &["--version"]).await?;
    let short_version = run_server(&fixture.dir, &["-V"]).await?;
    let help = run_server(&fixture.dir, &["--help"]).await?;
    let short_help = run_server(&fixture.dir, &["-h"]).await?;

    // THEN
    let expected = format!("agdb_server {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(version.status, Some(0), "{}", version.stderr);
    assert_eq!(version.stdout, expected);
    assert_eq!(short_version.stdout, expected);
    assert_eq!(help.status, Some(0), "{}", help.stderr);
    assert!(
        help.stdout.starts_with("Usage: agdb_server"),
        "{}",
        help.stdout
    );
    assert_eq!(short_help.stdout, help.stdout);
    assert!(files(&fixture.dir)?.is_empty());
    assert!(platform().fs().read_dir(&fixture.dir)?.next().is_none());
    Ok(())
}

async fn unknown_argument_fails_without_touching_the_directory() -> Result<(), TestError> {
    // GIVEN
    let fixture = TestDir::new()?;

    // WHEN
    let unknown = run_server(&fixture.dir, &["--bogus"]).await?;
    let extra = run_server(&fixture.dir, &["--version", "extra"]).await?;

    // THEN
    assert_eq!(unknown.status, Some(2), "{}", unknown.stdout);
    assert!(unknown.stderr.contains("'--bogus'"), "{}", unknown.stderr);
    assert!(
        unknown.stderr.contains("Usage: agdb_server"),
        "{}",
        unknown.stderr
    );
    assert_eq!(extra.status, Some(2), "{}", extra.stdout);
    assert!(extra.stderr.contains("'extra'"), "{}", extra.stderr);
    assert!(platform().fs().read_dir(&fixture.dir)?.next().is_none());
    Ok(())
}

async fn second_server_on_a_data_dir_exits_and_leaves_its_files_untouched() -> anyhow::Result<()> {
    // GIVEN
    let server = TestServerImpl::new().await?;
    let mut client = AgdbApi::new(
        ReqwestClient::with_client(reqwest_client()),
        &server.address,
    );
    client.user_login(ADMIN, ADMIN).await?;
    client.admin_db_add(ADMIN, "file", DbKind::File).await?;
    client.admin_db_add(ADMIN, "memory", DbKind::Memory).await?;
    for db in ["file", "memory"] {
        client
            .admin_db_exec_mut(
                ADMIN,
                db,
                &[QueryBuilder::insert().nodes().count(10).query().into()],
            )
            .await?;
    }
    client.user_login(ADMIN, ADMIN).await?;
    let data_dir = platform().env().current_dir().join(&server.data_dir);
    let before = files(&data_dir)?;
    let other_port = TestDir::new()?;
    let port = TestServerImpl::next_port()?;
    platform().fs().write(
        other_port.dir.join(CONFIG_FILE),
        agdb_api::config_impl::config_to_str(&ConfigImpl {
            bind: format!("localhost:{port}"),
            address: format!("http://localhost:{port}"),
            data_dir: data_dir.to_string_lossy().into_owned(),
            ..default_config()
        }),
    )?;

    // WHEN
    let same_port = run_server(Path::new(&server.dir), &[]).await?;
    let different_port = run_server(&other_port.dir, &[]).await?;

    // THEN
    for exit in [&same_port, &different_port] {
        assert_eq!(exit.status, Some(1), "{}{}", exit.stdout, exit.stderr);
        assert!(
            exit.stderr
                .contains("is used by another agdb_server process"),
            "{}",
            exit.stderr
        );
    }
    assert!(!other_port.dir.join(SERVER_DATA_DIR).exists());
    assert_eq!(files(&data_dir)?, before);
    let node_count = client
        .admin_db_exec(
            ADMIN,
            "memory",
            &[QueryBuilder::select().node_count().query().into()],
        )
        .await?
        .1[0]
        .result;
    assert_eq!(node_count, 10);
    Ok(())
}

async fn cluster_node_with_an_unreadable_broken_directory_exits_and_names_it() -> anyhow::Result<()>
{
    // GIVEN
    let fixture = TestDir::new()?;
    let data_dir = platform()
        .env()
        .current_dir()
        .join(&fixture.dir)
        .join(SERVER_DATA_DIR);
    let broken = data_dir.join(".agdb_server.broken");
    platform().fs().create_dir_all(&data_dir)?;
    platform().fs().write(&broken, b"")?;
    let port = TestServerImpl::next_port()?;
    platform().fs().write(
        fixture.dir.join(CONFIG_FILE),
        agdb_api::config_impl::config_to_str(&ConfigImpl {
            bind: format!("localhost:{port}"),
            address: format!("http://localhost:{port}"),
            data_dir: data_dir.to_string_lossy().into_owned(),
            cluster: vec![
                format!("http://localhost:{port}"),
                "http://localhost:1".to_string(),
            ],
            ..default_config()
        }),
    )?;

    // WHEN
    let exit = run_server(&fixture.dir, &[]).await?;

    // THEN
    assert_eq!(exit.status, Some(1), "{}{}", exit.stdout, exit.stderr);
    assert!(
        exit.stderr.contains(&*broken.to_string_lossy()),
        "{}",
        exit.stderr
    );
    assert_eq!(platform().fs().read(&broken)?, b"");
    Ok(())
}

pub(super) const TESTS: &[Test] = tests![
    version_and_help_print_without_touching_the_directory,
    unknown_argument_fails_without_touching_the_directory,
    second_server_on_a_data_dir_exits_and_leaves_its_files_untouched,
    cluster_node_with_an_unreadable_broken_directory_exits_and_names_it,
];
