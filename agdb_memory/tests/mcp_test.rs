#![cfg(feature = "mcp")]

mod common;

use agdb_memory::mcp::Server;
use common::TMP;
use common::TestFile;
use serde_json::Value;
use serde_json::json;
use std::io::Write;
use std::process::Command;
use std::process::Stdio;

const BIN: &str = env!("CARGO_BIN_EXE_agdb_memory_mcp");

// Removes the directory with its content and the lock file next to it when
// dropped.
struct TestDir {
    path: String,
}

impl TestDir {
    fn new(name: &str) -> Self {
        let dir = Self {
            path: format!("{TMP}/{name}"),
        };
        dir.remove();
        std::fs::create_dir_all(&dir.path).unwrap();
        dir
    }

    fn remove(&self) {
        let _ = std::fs::remove_dir_all(&self.path);
        let _ = std::fs::remove_file(format!("{}.lock", self.path));
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        self.remove();
    }
}

struct FailingIo {
    fail_write: bool,
}

impl std::io::Read for FailingIo {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("read failed"))
    }
}

impl std::io::BufRead for FailingIo {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        Err(std::io::Error::other("read failed"))
    }

    fn consume(&mut self, _: usize) {}
}

impl Write for FailingIo {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.fail_write {
            Err(std::io::Error::other("write failed"))
        } else {
            Ok(buf.len())
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Err(std::io::Error::other("flush failed"))
    }
}

fn list_entities(command: &mut Command) -> std::process::Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        call(1, "list_entities", json!({}))
    )
    .unwrap();
    child.wait_with_output().unwrap()
}

fn call(id: i64, tool: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments }
    })
}

fn handle(server: &Server, request: Value) -> Value {
    serde_json::from_str(&server.handle(&request.to_string()).unwrap()).unwrap()
}

fn text(response: &Value) -> &str {
    response["result"]["content"][0]["text"].as_str().unwrap()
}

fn is_error(response: &Value) -> bool {
    response["result"]["isError"].as_bool().unwrap()
}

fn responses(output: &[u8]) -> Vec<Value> {
    String::from_utf8_lossy(output)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

mod server {
    use super::*;

    mod run {
        use super::*;

        #[test]
        fn run_should_answer_each_request_line() {
            let file = TestFile::new("mcp_run.agdb");
            let server = Server::new(&file.path);
            let mut input = b"\n".to_vec();
            input.extend(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n");
            input.extend(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n");
            input.extend(b"\xff\xfe\n");
            input.extend(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}");
            let mut output = vec![];

            server.run(input.as_slice(), &mut output).unwrap();

            let responses = responses(&output);
            assert_eq!(responses.len(), 3);
            assert_eq!(responses[0]["id"], 1);
            assert_eq!(responses[1]["error"]["code"], -32700);
            assert_eq!(responses[1]["id"], Value::Null);
            assert_eq!(responses[2]["id"], 2);
        }

        #[test]
        fn run_failing_io_should_return_the_error() {
            let server = Server::new(format!("{TMP}/unused.agdb"));
            let ping = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n".as_slice();

            let read = server.run(FailingIo { fail_write: false }, vec![]);
            let write = server.run(ping, FailingIo { fail_write: true });
            let flush = server.run(ping, FailingIo { fail_write: false });

            assert_eq!(read.unwrap_err().to_string(), "read failed");
            assert_eq!(write.unwrap_err().to_string(), "write failed");
            assert_eq!(flush.unwrap_err().to_string(), "flush failed");
        }
    }

    mod handle {
        use super::*;

        #[test]
        fn handle_initialize_should_agree_on_the_protocol_version() {
            let server = Server::new(format!("{TMP}/unused.agdb"));
            let initialize = |version: Value| {
                handle(
                    &server,
                    json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": version } }),
                )
            };

            let supported = initialize(json!("2025-03-26"));
            let unsupported = initialize(json!("1999-01-01"));
            let missing = initialize(Value::Null);

            assert_eq!(supported["result"]["protocolVersion"], "2025-03-26");
            assert_eq!(supported["result"]["serverInfo"]["name"], "agdb_memory");
            assert_eq!(unsupported["result"]["protocolVersion"], "2025-11-25");
            assert_eq!(missing["result"]["protocolVersion"], "2025-11-25");
        }

        #[test]
        fn handle_tools_list_should_list_the_tools() {
            let server = Server::new(format!("{TMP}/unused.agdb"));

            let response = handle(
                &server,
                json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            );

            let tools: Vec<&str> = response["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| tool["name"].as_str().unwrap())
                .collect();
            assert_eq!(
                tools,
                [
                    "remember",
                    "recall",
                    "sources",
                    "list_entities",
                    "list_conversations",
                    "forget_conversation",
                    "forget_entity"
                ]
            );
        }

        #[test]
        fn handle_notifications_and_responses_should_not_be_answered() {
            let server = Server::new(format!("{TMP}/unused.agdb"));

            let notification = server.handle(
                &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string(),
            );
            let result =
                server.handle(&json!({ "jsonrpc": "2.0", "id": 1, "result": {} }).to_string());
            let error = server.handle(
                &json!({ "jsonrpc": "2.0", "id": 2, "error": { "code": -1, "message": "no" } })
                    .to_string(),
            );

            assert_eq!(notification, None);
            assert_eq!(result, None);
            assert_eq!(error, None);
        }

        #[test]
        fn handle_invalid_messages_should_return_protocol_errors() {
            let server = Server::new(format!("{TMP}/unused.agdb"));

            let parse = server.handle("{not json").unwrap();
            let not_object = handle(&server, json!("not an object"));
            let no_method = handle(&server, json!({ "jsonrpc": "2.0", "id": 3 }));
            let method = handle(
                &server,
                json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/list" }),
            );
            let tool = handle(&server, call(2, "unknown", json!({})));

            assert!(parse.contains("-32700"));
            assert_eq!(not_object["error"]["code"], -32600);
            assert_eq!(not_object["id"], Value::Null);
            assert_eq!(no_method["error"]["code"], -32600);
            assert_eq!(no_method["id"], 3);
            assert_eq!(method["error"]["code"], -32601);
            assert_eq!(tool["error"]["code"], -32602);
        }

        #[test]
        fn handle_tools_call_should_remember_recall_and_forget() {
            let file = TestFile::new("mcp_tools.agdb");
            let server = Server::new(&file.path);

            let remember = handle(
                &server,
                call(
                    1,
                    "remember",
                    json!({
                        "conversation": "chat1",
                        "entities": [{ "name": "agdb", "kind": "database" }],
                        "facts": [
                            { "from": "agdb_server", "relation": "is built on", "to": "agdb" },
                            { "from": "agdb", "relation": "is written in", "to": "Rust" }
                        ],
                        "messages": [{ "role": "user", "text": "agdb_server is built on agdb.", "mentions": ["agdb_server", "agdb"] }]
                    }),
                ),
            );
            let one_hop = handle(
                &server,
                call(2, "recall", json!({ "names": ["agdb_server"], "hops": 1 })),
            );
            let two_hops = handle(
                &server,
                call(3, "recall", json!({ "names": ["agdb_server"] })),
            );
            let sources = handle(&server, call(4, "sources", json!({ "name": "agdb" })));
            let entities = handle(&server, call(5, "list_entities", json!({})));
            let conversations = handle(&server, call(6, "list_conversations", json!({})));
            let forget_entity =
                handle(&server, call(7, "forget_entity", json!({ "name": "agdb" })));
            let forgotten = handle(
                &server,
                call(8, "recall", json!({ "names": ["agdb_server"] })),
            );
            let forget_conversation = handle(
                &server,
                call(9, "forget_conversation", json!({ "conversation": "chat1" })),
            );

            assert!(!is_error(&remember));
            assert_eq!(
                text(&remember),
                "Remembered in conversation 'chat1': 1 message(s), 3 new entity(ies), 2 new fact(s)."
            );
            assert_eq!(text(&one_hop), "agdb_server is built on agdb");
            let mut facts: Vec<&str> = text(&two_hops).lines().collect();
            facts.sort();
            assert_eq!(
                facts,
                ["agdb is written in Rust", "agdb_server is built on agdb"]
            );
            assert_eq!(text(&sources), "user: agdb_server is built on agdb.");
            assert_eq!(text(&entities), "Rust\nagdb (database)\nagdb_server");
            assert_eq!(text(&conversations), "chat1");
            assert_eq!(text(&forget_entity), "Forgot 'agdb' with its facts.");
            assert_eq!(text(&forgotten), "Nothing known about: agdb_server.");
            assert_eq!(text(&forget_conversation), "Forgot conversation 'chat1'.");
        }

        #[test]
        fn handle_tools_call_padded_names_and_multiline_text_should_reply_cleanly() {
            let file = TestFile::new("mcp_padded.agdb");
            let server = Server::new(&file.path);

            let remember = handle(
                &server,
                call(
                    1,
                    "remember",
                    json!({
                        "conversation": " chat1 ",
                        "messages": [{ "role": "user", "text": "agdb\nis a graph database.", "mentions": ["agdb"] }]
                    }),
                ),
            );
            let recall = handle(&server, call(2, "recall", json!({ "names": [" agdb "] })));
            let sources = handle(&server, call(3, "sources", json!({ "name": " agdb " })));
            let forget = handle(
                &server,
                call(
                    4,
                    "forget_conversation",
                    json!({ "conversation": " chat1 " }),
                ),
            );
            let missing = handle(&server, call(5, "sources", json!({ "name": " agdb " })));

            assert!(text(&remember).starts_with("Remembered in conversation 'chat1': "));
            assert_eq!(text(&recall), "Nothing known about: agdb.");
            assert_eq!(text(&sources), "user: agdb\\nis a graph database.");
            assert_eq!(text(&forget), "Forgot conversation 'chat1'.");
            assert_eq!(text(&missing), "No messages mention 'agdb'.");
        }

        #[test]
        fn handle_tools_call_large_memory_should_limit_the_lines() {
            let file = TestFile::new("mcp_large.agdb");
            let server = Server::new(&file.path);
            let facts: Vec<Value> = (0..250)
                .map(|i| json!({ "from": "agdb", "relation": "has", "to": format!("part{i:03}") }))
                .collect();
            handle(
                &server,
                call(
                    1,
                    "remember",
                    json!({ "conversation": "chat1", "facts": facts }),
                ),
            );

            let recall = handle(
                &server,
                call(2, "recall", json!({ "names": ["agdb"], "hops": 1 })),
            );
            let entities = handle(&server, call(3, "list_entities", json!({})));
            let filtered = handle(
                &server,
                call(4, "list_entities", json!({ "contains": "PART24" })),
            );
            let unmatched = handle(
                &server,
                call(5, "list_entities", json!({ "contains": "none" })),
            );

            assert_eq!(text(&recall).lines().count(), 201);
            assert!(text(&recall).ends_with("... and 50 more facts, recall fewer names or hops."));
            assert_eq!(text(&entities).lines().count(), 201);
            assert!(
                text(&entities).ends_with("... and 51 more entities, narrow them with `contains`.")
            );
            assert_eq!(
                text(&filtered),
                (240..250)
                    .map(|i| format!("part{i:03}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            assert_eq!(text(&unmatched), "No entity names contain 'none'.");
        }

        #[test]
        fn handle_tools_call_on_empty_memory_should_say_nothing_is_known() {
            let file = TestFile::new("mcp_empty.agdb");
            let server = Server::new(&file.path);

            let sources = handle(&server, call(1, "sources", json!({ "name": "agdb" })));
            let entities = handle(&server, call(2, "list_entities", json!({})));
            let conversations = handle(&server, call(3, "list_conversations", json!({})));
            let conversation = handle(
                &server,
                call(4, "forget_conversation", json!({ "conversation": "chat1" })),
            );
            let entity = handle(&server, call(5, "forget_entity", json!({ "name": "agdb" })));

            assert_eq!(text(&sources), "No messages mention 'agdb'.");
            assert_eq!(text(&entities), "No entities are known yet.");
            assert_eq!(text(&conversations), "No conversations are remembered.");
            assert_eq!(text(&conversation), "There is no conversation 'chat1'.");
            assert_eq!(text(&entity), "There is no entity 'agdb'.");
        }

        #[test]
        fn handle_tools_call_invalid_arguments_should_return_a_tool_error() {
            let server = Server::new(format!("{TMP}/unused.agdb"));

            let wrong_type = handle(&server, call(1, "recall", json!({ "names": "agdb" })));
            let no_names = handle(&server, call(2, "recall", json!({ "names": [] })));
            let missing = handle(&server, call(3, "remember", json!({})));
            let zero_hops = handle(
                &server,
                call(4, "recall", json!({ "names": ["agdb"], "hops": 0 })),
            );
            let many_hops = handle(
                &server,
                call(10, "recall", json!({ "names": ["agdb"], "hops": 6 })),
            );
            let misspelled = handle(
                &server,
                call(
                    5,
                    "remember",
                    json!({ "conversation": "chat1", "fact": [] }),
                ),
            );
            let nested_misspelled = handle(
                &server,
                call(
                    6,
                    "remember",
                    json!({ "conversation": "chat1", "entities": [{ "name": "Alice", "type": "person" }] }),
                ),
            );
            let recall_misspelled = handle(
                &server,
                call(7, "recall", json!({ "names": ["agdb"], "hop": 3 })),
            );
            let file = TestFile::new("mcp_invalid.agdb");
            let empty_name = handle(
                &Server::new(&file.path),
                call(
                    8,
                    "remember",
                    json!({ "conversation": "chat1", "entities": [{ "name": "" }] }),
                ),
            );
            let empty_conversation = handle(
                &Server::new(&file.path),
                call(9, "remember", json!({ "conversation": " " })),
            );

            assert!(is_error(&wrong_type));
            assert!(text(&wrong_type).starts_with("Invalid arguments: "));
            assert!(is_error(&no_names));
            assert_eq!(text(&no_names), "Give the names of the entities to recall.");
            assert!(is_error(&missing));
            assert!(text(&missing).contains("missing field `conversation`"));
            assert!(is_error(&zero_hops));
            assert_eq!(text(&zero_hops), "The hops must be between 1 and 5.");
            assert!(is_error(&many_hops));
            assert_eq!(text(&many_hops), "The hops must be between 1 and 5.");
            assert!(is_error(&misspelled));
            assert!(text(&misspelled).contains("unknown field `fact`"));
            assert!(is_error(&nested_misspelled));
            assert!(text(&nested_misspelled).contains("unknown field `type`"));
            assert!(is_error(&recall_misspelled));
            assert!(text(&recall_misspelled).contains("unknown field `hop`"));
            assert!(is_error(&empty_conversation));
            assert!(text(&empty_conversation).contains("a conversation must not be empty"));
            assert!(is_error(&empty_name));
            assert!(text(&empty_name).contains("an entity name must not be empty"));
        }

        #[test]
        fn handle_tools_call_unusable_file_should_return_a_tool_error() {
            let directory = TestDir::new("mcp_directory.agdb");
            let unlockable = Server::new(format!("{TMP}/missing/memory.agdb"));
            let unopenable = Server::new(&directory.path);

            let lock = handle(&unlockable, call(1, "list_entities", json!({})));
            let open = handle(&unopenable, call(2, "list_entities", json!({})));

            assert!(is_error(&lock));
            assert!(text(&lock).starts_with("Cannot lock the memory "));
            assert!(is_error(&open));
            assert!(text(&open).starts_with("Memory error: "));
        }
    }
}

mod main {
    use super::*;

    #[test]
    fn main_should_serve_the_memory_given_by_db() {
        let file = TestFile::new("mcp_main.agdb");
        let mut child = Command::new(BIN)
            .args(["--db", &file.path])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();

        writeln!(
            child.stdin.take().unwrap(),
            "{}",
            call(1, "remember", json!({ "conversation": "chat1", "facts": [{ "from": "a", "relation": "is", "to": "b" }] }))
        )
        .unwrap();
        let output = child.wait_with_output().unwrap();

        assert!(output.status.success());
        assert!(!is_error(&responses(&output.stdout)[0]));
        assert!(std::path::Path::new(&file.path).exists());
    }

    #[test]
    fn main_without_db_should_use_the_environment_variable() {
        let directory = TestDir::new("mcp_env");
        let file = TestFile::new("mcp_env.agdb");

        let output = list_entities(
            Command::new(BIN)
                .current_dir(&directory.path)
                .env("AGDB_MEMORY_PATH", &file.path),
        );

        assert!(output.status.success());
        assert!(std::path::Path::new(&file.path).exists());
        assert!(!std::path::Path::new(&format!("{}/agdb_memory.agdb", directory.path)).exists());
    }

    #[test]
    fn main_without_db_and_environment_should_use_the_default() {
        let directory = TestDir::new("mcp_default");

        let output = list_entities(
            Command::new(BIN)
                .current_dir(&directory.path)
                .env_remove("AGDB_MEMORY_PATH"),
        );

        assert!(output.status.success());
        assert!(std::path::Path::new(&format!("{}/agdb_memory.agdb", directory.path)).exists());
    }

    #[test]
    fn main_empty_environment_variable_should_use_the_default() {
        let directory = TestDir::new("mcp_empty_env");

        let output = list_entities(
            Command::new(BIN)
                .current_dir(&directory.path)
                .env("AGDB_MEMORY_PATH", " "),
        );

        assert!(output.status.success());
        assert!(std::path::Path::new(&format!("{}/agdb_memory.agdb", directory.path)).exists());
    }

    #[test]
    fn main_help_and_version_should_print_and_exit() {
        let help = Command::new(BIN).arg("--help").output().unwrap();
        let version = Command::new(BIN).arg("-V").output().unwrap();

        assert!(help.status.success());
        assert!(String::from_utf8_lossy(&help.stdout).starts_with("Usage: agdb_memory_mcp"));
        assert!(version.status.success());
        assert_eq!(
            String::from_utf8_lossy(&version.stdout).trim(),
            format!("agdb_memory_mcp {}", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn main_invalid_arguments_should_print_the_usage_and_fail() {
        let missing = Command::new(BIN).arg("--db").output().unwrap();
        let unknown = Command::new(BIN).arg("--unknown").output().unwrap();

        assert_eq!(missing.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&missing.stderr).contains("--db needs a path"));
        assert_eq!(unknown.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown argument '--unknown'"));
    }

    // WHY: a write to /dev/full always fails (with no space left), unlike a
    // closed pipe that another test spawning a process at the same time may
    // briefly keep open.
    #[cfg(target_os = "linux")]
    #[test]
    fn main_failing_output_should_fail() {
        let mut child = Command::new(BIN)
            .args(["--db", &format!("{TMP}/unused.agdb")])
            .stdin(Stdio::piped())
            .stdout(
                std::fs::OpenOptions::new()
                    .write(true)
                    .open("/dev/full")
                    .unwrap(),
            )
            .stderr(Stdio::null())
            .spawn()
            .unwrap();

        writeln!(
            child.stdin.take().unwrap(),
            "{}",
            json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" })
        )
        .unwrap();
        let status = child.wait().unwrap();

        assert_eq!(status.code(), Some(1));
    }

    #[cfg(unix)]
    #[test]
    fn main_non_utf8_arguments_should_print_the_usage_and_fail() {
        use std::os::unix::ffi::OsStrExt;
        let invalid = std::ffi::OsStr::from_bytes(b"\xff");

        let argument = Command::new(BIN).arg(invalid).output().unwrap();
        let path = Command::new(BIN).arg("--db").arg(invalid).output().unwrap();

        assert_eq!(argument.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&argument.stderr).contains("must be valid UTF-8"));
        assert_eq!(path.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&path.stderr).contains("must be valid UTF-8"));
    }
}
