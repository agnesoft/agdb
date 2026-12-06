//! MCP server (stdio) giving an agent a long-term graph memory in an agdb
//! file, see the `agdb_memory` README.

use agdb_memory::mcp::Server;

const USAGE: &str = "Usage: agdb_memory_mcp [--db <path>]

Serves the agdb_memory tools over MCP (JSON-RPC on stdin/stdout).

  --db <path>  The memory file (default: $AGDB_MEMORY_PATH or agdb_memory.agdb)";

const NOT_UTF8: &str = "the arguments must be valid UTF-8";

fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os().skip(1).map(|arg| arg.into_string());
    let mut db = std::env::var("AGDB_MEMORY_PATH")
        .ok()
        .filter(|path| !path.trim().is_empty())
        .unwrap_or_else(|| "agdb_memory.agdb".into());

    while let Some(arg) = args.next() {
        let Ok(arg) = arg else {
            return usage(NOT_UTF8);
        };

        match arg.as_str() {
            "--db" => match args.next() {
                Some(Ok(path)) => db = path,
                Some(Err(_)) => return usage(NOT_UTF8),
                None => return usage("--db needs a path"),
            },
            "-h" | "--help" => {
                println!("{USAGE}");
                return std::process::ExitCode::SUCCESS;
            }
            "-V" | "--version" => {
                println!("agdb_memory_mcp {}", env!("CARGO_PKG_VERSION"));
                return std::process::ExitCode::SUCCESS;
            }
            _ => return usage(&format!("unknown argument '{arg}'")),
        }
    }

    eprintln!("agdb_memory_mcp: using memory '{db}'");

    match Server::new(db).run(std::io::stdin().lock(), std::io::stdout().lock()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("agdb_memory_mcp: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn usage(error: &str) -> std::process::ExitCode {
    eprintln!("agdb_memory_mcp: {error}\n\n{USAGE}");
    std::process::ExitCode::from(2)
}
