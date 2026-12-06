//! Runs a command against a shared agdb_server and a shared 3-node cluster:
//! `agdb_harness <command> [args...]`. The command gets their addresses and data
//! directories in `AGDB_SERVER_ADDRESS`, `AGDB_SERVER_DATA_DIR`,
//! `AGDB_CLUSTER_ADDRESSES` and `AGDB_CLUSTER_DATA_DIRS` (comma separated, the
//! leader first). The `agdb_server` binary must be built next to the harness.

mod cluster;
mod server;
mod test_error;

use agdb_api::config_impl::ConfigImpl;
use agdb_api::config_impl::DEFAULT_CLUSTER_MAX_LOG_ENTRIES;
use agplatform::CommandExt;
use agplatform::Env;
use agplatform::Platform;
use agplatform::Process;
use server::HOST;
use server::TestServerImpl;
use server::platform;
use std::process::Command;
use std::process::ExitCode;
use test_error::TestError;

const DEFAULT_PORT: u16 = 3000;

#[tokio::main]
async fn main() -> ExitCode {
    let args = arguments(platform().env().args());

    let mut config = server::default_config();
    config.bind = format!("{HOST}:{DEFAULT_PORT}");
    config.address = format!("http://{}", config.bind);
    run_args(config, &args, 3).await
}

fn arguments<'a>(args: impl Iterator<Item = &'a std::ffi::OsString>) -> Vec<String> {
    args.skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
}

async fn run_args(config: ConfigImpl, args: &[String], cluster_nodes: usize) -> ExitCode {
    let Some((command, args)) = args.split_first() else {
        eprintln!("Usage: agdb_harness <command> [args...]");
        return ExitCode::from(2);
    };

    match run(config, command, args, cluster_nodes).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("agdb_harness: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(
    config: ConfigImpl,
    command: &str,
    args: &[String],
    cluster_nodes: usize,
) -> Result<ExitCode, TestError> {
    if server::api_for_test(&config.address).status().await.is_ok() {
        return Err(TestError::new(format!(
            "{} is already in use",
            config.address
        )));
    }

    let server = TestServerImpl::with_config(config).await?;
    let cluster =
        cluster::start_cluster(cluster_nodes, false, DEFAULT_CLUSTER_MAX_LOG_ENTRIES).await?;
    let addresses: Vec<&str> = cluster.iter().map(|node| node.address.as_str()).collect();
    let data_dirs: Vec<&str> = cluster.iter().map(|node| node.data_dir.as_str()).collect();

    let mut command = shell(command, args);
    command
        .env("AGDB_SERVER_ADDRESS", &server.address)
        .env("AGDB_SERVER_DATA_DIR", &server.data_dir)
        .env("AGDB_CLUSTER_ADDRESSES", addresses.join(","))
        .env("AGDB_CLUSTER_DATA_DIRS", data_dirs.join(","));
    command_exit(platform().process().run_async(command.interactive()).await)
}

fn command_exit(
    result: agplatform::Result<agplatform::CommandOutput>,
) -> Result<ExitCode, TestError> {
    let status = match result {
        Ok(output) => output.status,
        Err(error) => match error.command_output() {
            Some(output) => output.status,
            None => return Err(error.into()),
        },
    };

    Ok(status
        .and_then(|code| u8::try_from(code).ok())
        .map_or(ExitCode::FAILURE, ExitCode::from))
}

/// Windows resolves only `.exe` files without the shell, the package manager shims are `.cmd`.
#[cfg(windows)]
fn shell(command: &str, args: &[String]) -> Command {
    let mut shell = Command::new("cmd");
    shell.arg("/C").arg(command).args(args);
    shell
}

#[cfg(not(windows))]
fn shell(command: &str, args: &[String]) -> Command {
    let mut shell = Command::new(command);
    shell.args(args);
    shell
}

#[cfg(test)]
mod tests {
    use super::*;

    mod command_exit {
        use super::*;

        #[test]
        fn command_exit_should_preserve_exit_codes_and_report_launch_failures() {
            let completed = |status| {
                Ok(agplatform::CommandOutput {
                    status,
                    ..Default::default()
                })
            };
            assert_eq!(command_exit(completed(Some(0))).unwrap(), ExitCode::SUCCESS);
            assert_eq!(command_exit(completed(None)).unwrap(), ExitCode::FAILURE);
            assert_eq!(
                command_exit(completed(Some(256))).unwrap(),
                ExitCode::FAILURE
            );
            let error = command_exit(Err(agplatform::Error::other("launch failed"))).unwrap_err();
            assert!(error.to_string().contains("launch failed"));
        }
    }

    mod arguments {
        use super::*;

        #[test]
        fn arguments_should_skip_the_program_and_preserve_arguments() {
            let args = ["agdb_harness", "command", "an argument", ""].map(std::ffi::OsString::from);
            assert_eq!(arguments(args.iter()), ["command", "an argument", ""]);
        }
    }

    fn config() -> ConfigImpl {
        let port = TestServerImpl::next_port().unwrap();
        let mut config = server::default_config();
        config.bind = format!("{HOST}:{port}");
        config.address = format!("http://{}", config.bind);
        config
    }

    mod run {
        use super::*;
        use agplatform::Fs;

        #[tokio::test]
        async fn run_when_the_standalone_server_exits_should_report_the_startup_error() {
            // GIVEN
            let config = ConfigImpl {
                token_expiry_seconds: 0,
                ..config()
            };

            // WHEN
            let error = run(config, "unused", &[], 3).await.unwrap_err();

            // THEN
            assert!(
                error
                    .to_string()
                    .contains("exited (exit status: 1) before it answered")
            );
        }

        #[tokio::test]
        async fn run_when_the_cluster_cannot_start_should_remove_the_standalone_server_directory() {
            // GIVEN
            let config = config();
            let dir = server::server_dir(config.bind.rsplit(':').next().unwrap());

            // WHEN
            let error = run(config, "unused", &[], 0).await.unwrap_err();

            // THEN
            assert_eq!(error.to_string(), "No cluster nodes to query");
            assert!(!platform().fs().exists(dir).unwrap());
        }
    }

    mod run_args {
        use super::*;

        #[tokio::test]
        async fn run_args_without_a_command_should_return_usage_status() {
            assert_eq!(
                run_args(server::default_config(), &[], 3).await,
                ExitCode::from(2)
            );
        }

        #[tokio::test]
        async fn run_args_with_a_command_should_return_its_exit_status() {
            // GIVEN
            #[cfg(windows)]
            let args = ["exit", "/b", "17"].map(str::to_string);
            #[cfg(not(windows))]
            let args = ["sh", "-c", "exit 17"].map(str::to_string);

            // WHEN
            let status = run_args(config(), &args, 1).await;

            // THEN
            assert_eq!(status, ExitCode::from(17));
        }

        #[tokio::test]
        async fn run_args_with_an_occupied_address_should_fail() {
            // GIVEN
            let server = TestServerImpl::with_config(config()).await.unwrap();
            let config = ConfigImpl {
                address: server.address.clone(),
                ..server::default_config()
            };

            // WHEN
            let status = run_args(config, &["unused".into()], 3).await;

            // THEN
            assert_eq!(status, ExitCode::FAILURE);
        }
    }
}
