//! The arguments of the server process, the exclusive lock of its data directory and the recovery
//! of a cluster node whose server db or log cannot be opened: its data directory is moved aside to
//! `.agdb_server.broken/<unix seconds>` and the node starts empty, to be resynced by the leader once
//! it sat out the elections it may have voted in.

use crate::config::Config;
use crate::server_db::SERVER_DB_FILE;
use crate::server_db::ServerDb;
use crate::server_error::ServerError;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use crate::utilities::unix_secs;
use agplatform::Fs;
use agplatform::OpenWriteOptions;
use agplatform::Platform;
use agplatform::WriteFile;
use std::ffi::OsString;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub(crate) const LOCK_FILE: &str = ".agdb_server.lock";
pub(crate) const BROKEN_DIR: &str = ".agdb_server.broken";

pub(crate) const USAGE: &str = "\
Usage: agdb_server [-h | --help] [-V | --version]

Starts the server with the configuration agdb_server.yaml in the current directory,
written with the defaults when missing.

Options:
  -h, --help     Print this help and exit
  -V, --version  Print the version and exit
";

#[derive(Debug, PartialEq)]
pub(crate) enum Command {
    Serve,
    Help,
    Version,
}

/// The command of the process arguments, the first being the program.
pub(crate) fn command<'a>(args: impl Iterator<Item = &'a OsString>) -> Result<Command, String> {
    let args: Vec<String> = args
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();

    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => Ok(Command::Serve),
        ["-h" | "--help"] => Ok(Command::Help),
        ["-V" | "--version"] => Ok(Command::Version),
        ["-h" | "--help" | "-V" | "--version", unexpected, ..] | [unexpected, ..] => {
            Err(format!("unexpected argument '{unexpected}'"))
        }
    }
}

/// Locks `data_dir` for this process until it exits, before anything in it is opened.
pub(crate) fn lock_data_dir<F: Fs>(fs: &F, data_dir: &str) -> ServerResult<F::WriteHandle> {
    fs.create_dir_all(data_dir)?;
    let path = Path::new(data_dir).join(LOCK_FILE);
    let file = fs.open_write_options(&path, OpenWriteOptions::new().create())?;
    held(file.try_lock()?, data_dir, &path).map(|()| file)
}

fn held(locked: bool, data_dir: &str, path: &Path) -> ServerResult {
    if locked {
        Ok(())
    } else {
        Err(ServerError::from(format!(
            "data directory '{data_dir}' is used by another agdb_server process (locked {})",
            path.display()
        )))
    }
}

/// Moves the data directory of a cluster node aside when its server db or log cannot be opened, see
/// the module. Returns where it was moved.
pub(crate) fn recover_node_state<P: ServerPlatform>(
    platform: &Arc<P>,
    config: &Config,
) -> ServerResult<Option<PathBuf>> {
    if config.cluster.len() < 2 {
        return Ok(None);
    }

    let Err(error) = open_node_state(platform, config) else {
        return Ok(None);
    };
    let data_dir = Path::new(&config.data_dir);
    let moved = data_dir
        .join(BROKEN_DIR)
        .join(unix_secs(platform.clock())?.to_string());
    platform.fs().create_dir_all(&moved)?;

    for entry in platform.fs().read_dir(data_dir)? {
        let entry = entry?;
        let name = entry.file_name();

        if name != LOCK_FILE && name != BROKEN_DIR {
            platform.fs().rename(entry.path(), moved.join(name))?;
        }
    }

    crate::error!(
        "The server db or the cluster log cannot be opened: {}. The data directory was moved to '{}', the node starts empty to be resynced by the leader",
        error.description,
        moved.display()
    );
    Ok(Some(moved))
}

fn open_node_state<P: ServerPlatform>(platform: &Arc<P>, config: &Config) -> ServerResult {
    crate::cluster::open_log(platform, config)?;
    let server_db = Path::new(&config.data_dir).join(SERVER_DB_FILE);
    ServerDb::new(
        platform.clone(),
        &server_db.to_string_lossy(),
        config.token_expiry_seconds,
    )
    .map(drop)
    .map_err(|e| e.opening(&server_db.to_string_lossy()))
}

/// Recovers the node state, see [`recover_node_state`], and returns how long the node sits out
/// before it joins the cluster, see [`sit_out`].
pub(crate) fn rejoin<P: ServerPlatform>(
    platform: &Arc<P>,
    config: &Config,
) -> ServerResult<Duration> {
    recover_node_state(platform, config)?;
    sit_out(platform.as_ref(), config)
}

/// How long this node still waits before it joins the cluster: twice the longest election delay
/// since its data directory was last moved aside, also across restarts, so every election it might
/// have voted in before it lost its vote is over.
pub(crate) fn sit_out<P: Platform>(platform: &P, config: &Config) -> ServerResult<Duration> {
    let dir = Path::new(&config.data_dir).join(BROKEN_DIR);
    if config.cluster.len() < 2 || !platform.fs().exists(&dir)? {
        return Ok(Duration::ZERO);
    }

    let mut moved = None;
    for entry in platform.fs().read_dir(&dir)? {
        let secs = entry?
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok());
        moved = moved.max(secs);
    }
    let Some(moved) = moved else {
        return Ok(Duration::ZERO);
    };

    let elapsed = Duration::from_secs(unix_secs(platform.clock())?.saturating_sub(moved));
    let longest = config.cluster_term_timeout_ms
        + config.cluster_election_factor_ms * config.cluster.len().saturating_sub(1) as u64;
    let left = Duration::from_millis(longest * 2).saturating_sub(elapsed);

    if !left.is_zero() {
        crate::warn!(
            "The data directory was moved aside at {moved} (unix seconds), the node sits out {} ms before it joins the cluster",
            left.as_millis()
        );
    }

    Ok(left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agplatform::Platform;
    use agplatform::test_platform::test_fs::FsOp;
    use agplatform::test_platform::test_platform;

    type Fault = fn(&agplatform::test_platform::TestPlatform);

    fn args(args: &[&str]) -> Vec<OsString> {
        std::iter::once("agdb_server")
            .chain(args.iter().copied())
            .map(OsString::from)
            .collect()
    }

    mod command {
        use super::*;

        #[test]
        fn command_should_parse_the_options() {
            // GIVEN
            let cases = [
                (vec![], Ok(Command::Serve)),
                (vec!["-h"], Ok(Command::Help)),
                (vec!["--help"], Ok(Command::Help)),
                (vec!["-V"], Ok(Command::Version)),
                (vec!["--version"], Ok(Command::Version)),
                (vec!["--bogus"], Err("unexpected argument '--bogus'")),
                (vec!["serve", "-h"], Err("unexpected argument 'serve'")),
                (vec!["-h", "extra"], Err("unexpected argument 'extra'")),
                (vec!["--version", "-h"], Err("unexpected argument '-h'")),
            ];

            for (given, expected) in cases {
                // WHEN
                let parsed = command(args(&given).iter());

                // THEN
                assert_eq!(parsed, expected.map_err(str::to_string), "{given:?}");
            }
        }
    }

    mod lock_data_dir {
        use super::*;

        #[test]
        fn lock_data_dir_should_create_the_directory_and_its_lock_file() {
            // GIVEN
            let platform = test_platform();

            // WHEN
            let lock = lock_data_dir(platform.fs(), "/data/node");

            // THEN
            assert!(lock.is_ok());
            assert!(
                platform
                    .fs()
                    .exists(format!("/data/node/{LOCK_FILE}"))
                    .unwrap()
            );
        }

        #[test]
        fn lock_data_dir_with_a_file_at_the_directory_should_report_it() {
            // GIVEN
            let platform = test_platform();
            platform.fs().write("/data", b"file").unwrap();

            // WHEN
            let error = lock_data_dir(platform.fs(), "/data").err().unwrap();

            // THEN
            assert!(
                error.description.replace('\\', "/").contains("/data"),
                "{}",
                error.description
            );
        }

        #[test]
        fn lock_data_dir_with_a_directory_at_the_lock_file_should_report_it() {
            // GIVEN
            let platform = test_platform();
            platform
                .fs()
                .create_dir_all(format!("/data/{LOCK_FILE}"))
                .unwrap();

            // WHEN
            let error = lock_data_dir(platform.fs(), "/data").err().unwrap();

            // THEN
            assert!(
                error.description.contains(LOCK_FILE),
                "{}",
                error.description
            );
        }

        #[test]
        fn lock_data_dir_with_a_failed_lock_should_report_it() {
            // GIVEN
            let platform = test_platform();
            platform
                .fs
                .set_io_error(FsOp::Lock, "/data", std::io::ErrorKind::Unsupported);

            // WHEN
            let error = lock_data_dir(platform.fs(), "/data").err().unwrap();

            // THEN
            assert!(
                error.description.contains(LOCK_FILE),
                "{}",
                error.description
            );
        }
    }

    mod held {
        use super::*;

        #[test]
        fn held_by_another_process_should_name_the_directory_and_the_lock_file() {
            // WHEN
            let error = held(false, "data", Path::new("data/.agdb_server.lock")).unwrap_err();

            // THEN
            assert_eq!(
                error.description,
                "data directory 'data' is used by another agdb_server process (locked data/.agdb_server.lock)"
            );
        }
    }

    fn cluster_config(nodes: usize) -> Config {
        Arc::new(agdb_api::config_impl::ConfigImpl {
            data_dir: "/data".to_string(),
            cluster: (0..nodes).map(|i| format!("http://node{i}:3000")).collect(),
            cluster_term_timeout_ms: 3000,
            cluster_election_factor_ms: 5000,
            ..crate::config::default_config()
        })
    }

    fn corrupt() -> Vec<u8> {
        [0_u64, 8, 2, 0, u64::MAX]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    fn broken_platform(file: &str) -> Arc<agplatform::test_platform::TestPlatform> {
        let platform = Arc::new(test_platform());
        platform
            .clock
            .set_now(std::time::UNIX_EPOCH + Duration::from_secs(100));
        platform.fs.create_dir_all("/data/alice").unwrap();
        platform.fs.write("/data/alice/db", b"db").unwrap();
        platform
            .fs
            .write(format!("/data/{LOCK_FILE}"), b"")
            .unwrap();
        platform
            .fs
            .create_dir_all(format!("/data/{BROKEN_DIR}/1"))
            .unwrap();
        platform
            .fs
            .write(format!("/data/{file}"), corrupt())
            .unwrap();
        platform
    }

    fn names(platform: &agplatform::test_platform::TestPlatform, dir: &str) -> Vec<String> {
        let mut names: Vec<String> = platform
            .fs
            .read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    mod recover_node_state {
        use super::*;
        use crate::cluster::LOG_FILE;

        #[test]
        fn recover_node_state_of_a_single_node_should_keep_a_broken_state() {
            // GIVEN
            let platform = broken_platform(SERVER_DB_FILE);

            // WHEN
            let moved = recover_node_state(&platform, &cluster_config(1)).unwrap();

            // THEN
            assert_eq!(moved, None);
            assert_eq!(
                platform.fs.read(format!("/data/{SERVER_DB_FILE}")).unwrap(),
                corrupt()
            );
        }

        #[test]
        fn recover_node_state_of_an_openable_state_should_keep_it() {
            // GIVEN
            let platform = Arc::new(test_platform());
            platform.fs.create_dir_all("/data/alice").unwrap();

            // WHEN
            let moved = recover_node_state(&platform, &cluster_config(3)).unwrap();

            // THEN
            assert_eq!(moved, None);
            assert!(platform.fs.exists("/data/alice").unwrap());
        }

        #[test]
        fn recover_node_state_with_a_broken_server_db_or_log_should_move_the_data_directory_aside()
        {
            for file in [SERVER_DB_FILE, LOG_FILE] {
                // GIVEN
                let platform = broken_platform(file);

                // WHEN
                let moved = recover_node_state(&platform, &cluster_config(3)).unwrap();

                // THEN
                let expected = Path::new("/data").join(BROKEN_DIR).join("100");
                assert_eq!(moved.as_deref(), Some(expected.as_path()), "{file}");
                assert_eq!(names(&platform, "/data"), [BROKEN_DIR, LOCK_FILE], "{file}");
                assert_eq!(
                    platform.fs.read(expected.join(file)).unwrap(),
                    corrupt(),
                    "{file}"
                );
                assert_eq!(
                    platform.fs.read(expected.join("alice/db")).unwrap(),
                    b"db",
                    "{file}"
                );
                assert_eq!(
                    names(&platform, &format!("/data/{BROKEN_DIR}")),
                    ["1", "100"],
                    "{file}"
                );
            }
        }

        #[test]
        fn recover_node_state_with_failed_io_should_report_it_and_keep_the_state() {
            let cases: [(&str, Fault); 5] = [
                ("clock", |platform| {
                    platform
                        .clock
                        .set_now(std::time::UNIX_EPOCH - Duration::from_secs(1))
                }),
                ("create dir", |platform| {
                    platform.fs.set_io_error(
                        FsOp::CreateDir,
                        format!("/data/{BROKEN_DIR}/100"),
                        std::io::ErrorKind::PermissionDenied,
                    )
                }),
                ("read dir", |platform| {
                    platform.fs.set_io_error(
                        FsOp::ReadDir,
                        "/data",
                        std::io::ErrorKind::PermissionDenied,
                    )
                }),
                ("read dir entry", |platform| {
                    platform.fs.set_io_error(
                        FsOp::ReadDirEntry,
                        "/data/alice",
                        std::io::ErrorKind::PermissionDenied,
                    )
                }),
                ("rename", |platform| {
                    platform.fs.set_io_error(
                        FsOp::Rename,
                        "/data/alice",
                        std::io::ErrorKind::PermissionDenied,
                    )
                }),
            ];

            for (case, fail) in cases {
                // GIVEN
                let platform = broken_platform(SERVER_DB_FILE);
                fail(&platform);

                // WHEN
                let result = recover_node_state(&platform, &cluster_config(3));

                // THEN
                assert!(result.is_err(), "{case}");
                assert!(platform.fs.exists("/data/alice/db").unwrap(), "{case}");
            }
        }
    }

    mod rejoin {
        use super::*;

        #[test]
        fn rejoin_with_a_broken_state_should_move_it_aside_and_sit_out() {
            // GIVEN
            let platform = broken_platform(SERVER_DB_FILE);

            // WHEN
            let left = rejoin(&platform, &cluster_config(3)).unwrap();

            // THEN
            assert_eq!(left, Duration::from_millis(2 * (3000 + 5000 * 2)));
            assert!(
                platform
                    .fs
                    .exists(format!("/data/{BROKEN_DIR}/100/alice/db"))
                    .unwrap()
            );
        }

        #[test]
        fn rejoin_with_failed_io_should_report_it() {
            let cases: [(&str, Fault); 2] = [
                ("recover", |platform| {
                    platform.fs.set_io_error(
                        FsOp::CreateDir,
                        format!("/data/{BROKEN_DIR}/100"),
                        std::io::ErrorKind::PermissionDenied,
                    )
                }),
                ("sit out", |platform| {
                    platform.fs.set_io_error(
                        FsOp::ReadDir,
                        format!("/data/{BROKEN_DIR}"),
                        std::io::ErrorKind::PermissionDenied,
                    )
                }),
            ];

            for (case, fail) in cases {
                // GIVEN
                let platform = broken_platform(SERVER_DB_FILE);
                fail(&platform);

                // WHEN
                let left = rejoin(&platform, &cluster_config(3));

                // THEN
                assert!(left.is_err(), "{case}");
            }
        }
    }

    mod sit_out {
        use super::*;

        fn moved_at(secs: &[u64], now: u64) -> agplatform::test_platform::TestPlatform {
            let platform = test_platform();
            platform
                .clock
                .set_now(std::time::UNIX_EPOCH + Duration::from_secs(now));
            for secs in secs {
                platform
                    .fs
                    .create_dir_all(format!("/data/{BROKEN_DIR}/{secs}"))
                    .unwrap();
            }
            platform
        }

        #[test]
        fn sit_out_should_be_left_of_twice_the_longest_election_delay_since_the_last_move() {
            let cases = [
                (vec![], 1000, Duration::ZERO),
                (vec![1000], 1000, Duration::from_secs(26)),
                (vec![10, 990], 1000, Duration::from_secs(16)),
                (vec![974], 1000, Duration::ZERO),
                (vec![1010], 1000, Duration::from_secs(26)),
            ];

            for (moved, now, expected) in cases {
                // GIVEN
                let platform = moved_at(&moved, now);

                // WHEN
                let left = sit_out(&platform, &cluster_config(3)).unwrap();

                // THEN
                assert_eq!(left, expected, "{moved:?}");
            }
        }

        #[test]
        fn sit_out_should_ignore_other_entries_and_a_single_node() {
            // GIVEN
            let platform = moved_at(&[1000], 1000);
            platform
                .fs
                .write(format!("/data/{BROKEN_DIR}/notes"), b"")
                .unwrap();

            // WHEN
            let single = sit_out(&platform, &cluster_config(1)).unwrap();
            platform
                .fs
                .remove_dir_all(format!("/data/{BROKEN_DIR}/1000"))
                .unwrap();
            let other = sit_out(&platform, &cluster_config(3)).unwrap();

            // THEN
            assert_eq!((single, other), (Duration::ZERO, Duration::ZERO));
        }

        #[test]
        fn sit_out_with_failed_io_should_report_it() {
            let cases: [(&str, Fault); 4] = [
                ("clock", |platform| {
                    platform
                        .clock
                        .set_now(std::time::UNIX_EPOCH - Duration::from_secs(1))
                }),
                ("exists", |platform| {
                    platform.fs.set_io_error(
                        FsOp::Metadata,
                        format!("/data/{BROKEN_DIR}"),
                        std::io::ErrorKind::PermissionDenied,
                    )
                }),
                ("read dir", |platform| {
                    platform.fs.set_io_error(
                        FsOp::ReadDir,
                        format!("/data/{BROKEN_DIR}"),
                        std::io::ErrorKind::PermissionDenied,
                    )
                }),
                ("read dir entry", |platform| {
                    platform.fs.set_io_error(
                        FsOp::ReadDirEntry,
                        format!("/data/{BROKEN_DIR}/1000"),
                        std::io::ErrorKind::PermissionDenied,
                    )
                }),
            ];

            for (case, fail) in cases {
                // GIVEN
                let platform = moved_at(&[1000], 1000);
                fail(&platform);

                // WHEN
                let left = sit_out(&platform, &cluster_config(3));

                // THEN
                assert!(left.is_err(), "{case}");
            }
        }
    }
}
