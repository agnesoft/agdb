//! Runs a command against a shared agdb_server and a shared 3-node cluster:
//! `agdb_harness <command> [args...]`. The command gets their addresses and data
//! directories in `AGDB_SERVER_ADDRESS`, `AGDB_SERVER_DATA_DIR`,
//! `AGDB_CLUSTER_ADDRESSES` and `AGDB_CLUSTER_DATA_DIRS` (comma separated, the
//! leader first). The `agdb_server` binary must be built next to the harness.

mod cluster;
mod server;
mod test_error;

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
    let args: Vec<String> = platform()
        .env()
        .args()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();

    let Some((command, args)) = args.split_first() else {
        eprintln!("Usage: agdb_harness <command> [args...]");
        return ExitCode::from(2);
    };

    match run(command, args).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("agdb_harness: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(command: &str, args: &[String]) -> Result<ExitCode, TestError> {
    let mut config = server::default_config();
    config.bind = format!("{HOST}:{DEFAULT_PORT}");
    config.address = format!("http://{}", config.bind);

    if server::api_for_test(&config.address).status().await.is_ok() {
        return Err(TestError::new(format!(
            "{} is already in use",
            config.address
        )));
    }

    let server = TestServerImpl::with_config(config).await?;
    let cluster = cluster::start_cluster(3, false, DEFAULT_CLUSTER_MAX_LOG_ENTRIES).await?;
    let addresses: Vec<&str> = cluster.iter().map(|node| node.address.as_str()).collect();
    let data_dirs: Vec<&str> = cluster.iter().map(|node| node.data_dir.as_str()).collect();

    let mut command = shell(command, args);
    command
        .env("AGDB_SERVER_ADDRESS", &server.address)
        .env("AGDB_SERVER_DATA_DIR", &server.data_dir)
        .env("AGDB_CLUSTER_ADDRESSES", addresses.join(","))
        .env("AGDB_CLUSTER_DATA_DIRS", data_dirs.join(","));
    let status = match platform().process().run_async(command.interactive()).await {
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
fn shell(command: &str, args: &[String]) -> Command {
    if cfg!(windows) {
        let mut shell = Command::new("cmd");
        shell.arg("/C").arg(command).args(args);
        shell
    } else {
        let mut shell = Command::new(command);
        shell.args(args);
        shell
    }
}
