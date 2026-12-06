mod common;

use agdb_memory::AgentMemoryFile;
use agdb_memory::AgentMemoryInMemory;
use agdb_memory::Entity;
use agdb_memory::Fact;
use agdb_memory::Memo;
use agdb_memory::Message;
use agdb_memory::Remembered;
use common::TestFile;

fn memo() -> Memo {
    Memo {
        messages: vec![
            Message::new("user", "agdb_server is built on agdb.").mentions(["agdb_server", "agdb"]),
            Message::new("assistant", "Noted, and agdb is written in Rust.")
                .mentions(["agdb", "Rust"]),
        ],
        entities: vec![
            Entity::new("server", "agdb_server"),
            Entity::new("database", "agdb"),
            Entity::new("language", "Rust"),
        ],
        facts: vec![
            Fact::new("agdb_server", "is built on", "agdb"),
            Fact::new("agdb", "is written in", "Rust"),
        ],
    }
}

fn remembered(name: &str) -> AgentMemoryInMemory {
    let mut memory = AgentMemoryInMemory::new(name).unwrap();
    memory.remember("chat1", &memo()).unwrap();
    memory
}

fn lines(facts: Vec<Fact>) -> Vec<String> {
    let mut lines: Vec<String> = facts.iter().map(ToString::to_string).collect();
    lines.sort();
    lines
}

mod agent_memory {
    use super::*;

    mod new {
        use super::*;

        #[test]
        fn new_existing_file_should_keep_the_memory() {
            let file = TestFile::new("reopen.agdb");
            {
                let mut memory = AgentMemoryFile::new(&file.path).unwrap();
                memory.remember("chat1", &memo()).unwrap();
            }

            let memory = AgentMemoryFile::new(&file.path).unwrap();

            let indexes = memory
                .db()
                .exec(agdb::QueryBuilder::select().indexes().query())
                .unwrap();
            assert_eq!(indexes.elements[0].values.len(), 1);
            assert_eq!(memory.recall(["agdb_server"], 2).unwrap().len(), 2);
            assert_eq!(memory.conversations().unwrap(), ["chat1"]);
        }
    }

    mod with_db {
        use super::*;

        #[test]
        fn with_db_partially_set_up_should_add_what_is_missing() {
            let db = agdb::DbMemory::new("with_db").unwrap();
            db.exec_mut(
                agdb::QueryBuilder::insert()
                    .nodes()
                    .aliases("conversations")
                    .query(),
            )
            .unwrap();
            db.exec_mut(agdb::QueryBuilder::insert().index("name").query())
                .unwrap();

            let mut memory = AgentMemoryInMemory::with_db(db).unwrap();

            memory.remember("chat1", &memo()).unwrap();
            assert_eq!(memory.entities().unwrap().len(), 3);
            assert_eq!(memory.conversations().unwrap(), ["chat1"]);
        }
    }

    mod remember {
        use super::*;

        #[test]
        fn remember_should_return_what_was_stored() {
            let mut memory = AgentMemoryInMemory::new("remember_stored").unwrap();

            let first = memory.remember("chat1", &memo()).unwrap();
            let second = memory.remember("chat1", &memo()).unwrap();

            assert_eq!(
                first,
                Remembered {
                    messages: 2,
                    entities: 3,
                    facts: 2
                }
            );
            assert_eq!(
                second,
                Remembered {
                    messages: 2,
                    entities: 0,
                    facts: 0
                }
            );
        }

        #[test]
        fn remember_empty_name_or_relation_should_fail_without_storing() {
            let mut memory = AgentMemoryInMemory::new("remember_empty").unwrap();
            let empty_name = Memo {
                facts: vec![Fact::new("agdb", "is written in", " ")],
                ..Default::default()
            };
            let empty_mention = Memo {
                messages: vec![Message::new("user", "hi").mentions([""])],
                ..Default::default()
            };
            let empty_relation = Memo {
                facts: vec![Fact::new("agdb", "", "Rust")],
                ..Default::default()
            };

            let name = memory.remember("chat1", &empty_name);
            let mention = memory.remember("chat1", &empty_mention);
            let relation = memory.remember("chat1", &empty_relation);

            assert_eq!(
                name.unwrap_err().description,
                "an entity name must not be empty"
            );
            assert_eq!(
                mention.unwrap_err().description,
                "an entity name must not be empty"
            );
            assert_eq!(
                relation.unwrap_err().description,
                "a fact relation must not be empty"
            );
            assert!(memory.entities().unwrap().is_empty());
            assert!(memory.conversations().unwrap().is_empty());
        }

        #[test]
        fn remember_known_entities_and_facts_should_reuse_them() {
            let mut memory = remembered("remember_known");

            memory
                .remember(
                    "chat2",
                    &Memo {
                        messages: vec![
                            Message::new("user", "agdb is a graph database.").mentions(["agdb"]),
                        ],
                        entities: vec![],
                        facts: vec![
                            Fact::new("agdb", "is written in", "Rust"),
                            Fact::new("agdb", "is a", "graph database"),
                        ],
                    },
                )
                .unwrap();

            assert_eq!(
                memory.entities().unwrap(),
                [
                    Entity::new("language", "Rust"),
                    Entity::new("database", "agdb"),
                    Entity::new("server", "agdb_server"),
                    Entity::new("", "graph database"),
                ]
            );
            assert_eq!(
                lines(memory.recall(["agdb"], 1).unwrap()),
                [
                    "agdb is a graph database",
                    "agdb is written in Rust",
                    "agdb_server is built on agdb"
                ]
            );
            assert_eq!(memory.sources("agdb").unwrap().len(), 3);
        }

        #[test]
        fn remember_names_with_whitespace_should_reuse_the_trimmed_entity() {
            let mut memory = remembered("remember_whitespace");

            let stored = memory
                .remember(
                    "chat1",
                    &Memo {
                        entities: vec![Entity::new(" database ", " agdb")],
                        facts: vec![Fact::new("agdb ", " is written in ", "\tRust\n")],
                        ..Default::default()
                    },
                )
                .unwrap();

            assert_eq!(stored.entities, 0);
            assert_eq!(stored.facts, 0);
            assert_eq!(memory.entities().unwrap().len(), 3);
            assert_eq!(memory.recall([" Rust "], 1).unwrap().len(), 1);
            assert_eq!(memory.sources(" agdb ").unwrap().len(), 2);
        }

        #[test]
        fn remember_known_relation_to_another_entity_should_store_the_fact() {
            let mut memory = remembered("remember_relation");

            let stored = memory
                .remember(
                    "chat1",
                    &Memo {
                        facts: vec![Fact::new("agdb", "is written in", "C")],
                        ..Default::default()
                    },
                )
                .unwrap();

            assert_eq!(stored.facts, 1);
            assert_eq!(
                lines(memory.recall(["agdb"], 1).unwrap()),
                [
                    "agdb is written in C",
                    "agdb is written in Rust",
                    "agdb_server is built on agdb"
                ]
            );
        }

        #[test]
        fn remember_conversation_should_be_trimmed_and_not_empty() {
            let mut memory = AgentMemoryInMemory::new("remember_conversation").unwrap();

            let empty = memory.remember(" ", &memo());
            memory.remember(" chat1 ", &memo()).unwrap();
            memory.remember("chat1", &Memo::default()).unwrap();

            assert_eq!(
                empty.unwrap_err().description,
                "a conversation must not be empty"
            );
            assert_eq!(memory.conversations().unwrap(), ["chat1"]);
        }

        #[test]
        fn remember_repeated_mention_should_link_the_message_once() {
            let mut memory = AgentMemoryInMemory::new("remember_mention").unwrap();

            memory
                .remember(
                    "chat1",
                    &Memo {
                        messages: vec![
                            Message::new("user", "agdb, agdb, agdb!").mentions(["agdb", "agdb"]),
                        ],
                        ..Default::default()
                    },
                )
                .unwrap();

            assert_eq!(
                memory.sources("agdb").unwrap(),
                [Message::new("user", "agdb, agdb, agdb!")]
            );
        }

        #[test]
        fn remember_known_entity_with_kind_should_update_the_kind() {
            let mut memory = AgentMemoryInMemory::new("remember_kind").unwrap();
            memory
                .remember(
                    "chat1",
                    &Memo {
                        facts: vec![Fact::new("Alice", "works on", "agdb")],
                        ..Default::default()
                    },
                )
                .unwrap();

            memory
                .remember(
                    "chat1",
                    &Memo {
                        entities: vec![Entity::new("person", "Alice")],
                        ..Default::default()
                    },
                )
                .unwrap();

            assert_eq!(
                memory.entities().unwrap(),
                [Entity::new("person", "Alice"), Entity::new("", "agdb")]
            );
            assert_eq!(memory.conversations().unwrap(), ["chat1"]);
        }

        #[test]
        fn remember_conversation_named_like_a_root_should_not_clash() {
            let mut memory = AgentMemoryInMemory::new("remember_roots").unwrap();

            memory.remember("entities", &memo()).unwrap();
            memory.remember("conversations", &Memo::default()).unwrap();

            assert_eq!(
                memory.conversations().unwrap(),
                ["conversations", "entities"]
            );
            assert_eq!(memory.entities().unwrap().len(), 3);
        }
    }

    mod recall {
        use super::*;

        #[test]
        fn recall_should_follow_the_facts_up_to_the_hops() {
            let memory = remembered("recall_hops");

            assert_eq!(
                lines(memory.recall(["agdb_server"], 1).unwrap()),
                ["agdb_server is built on agdb"]
            );
            assert_eq!(
                lines(memory.recall(["agdb_server"], 2).unwrap()),
                ["agdb is written in Rust", "agdb_server is built on agdb"]
            );
            assert!(memory.recall(["agdb_server"], 0).unwrap().is_empty());
            assert!(memory.recall(["unknown"], 2).unwrap().is_empty());
        }

        #[test]
        fn recall_should_follow_the_facts_in_both_directions_closer_first() {
            let memory = remembered("recall_directions");

            let one_hop = memory.recall(["Rust"], 1).unwrap();
            let two_hops = memory.recall(["Rust"], 2).unwrap();

            assert_eq!(lines(one_hop), ["agdb is written in Rust"]);
            assert_eq!(
                two_hops,
                [
                    Fact::new("agdb", "is written in", "Rust"),
                    Fact::new("agdb_server", "is built on", "agdb"),
                ]
            );
        }

        #[test]
        fn recall_more_names_should_return_each_fact_once() {
            let memory = remembered("recall_names");

            let facts = memory
                .recall(["agdb_server", "agdb", "unknown"], 2)
                .unwrap();

            assert_eq!(
                lines(facts),
                ["agdb is written in Rust", "agdb_server is built on agdb"]
            );
        }

        #[test]
        fn recall_max_hops_should_not_overflow() {
            let memory = remembered("recall_max");

            let facts = memory.recall(["agdb_server"], u64::MAX).unwrap();

            assert_eq!(facts.len(), 2);
        }
    }

    mod sources {
        use super::*;

        #[test]
        fn sources_should_return_the_messages_mentioning_the_entity() {
            let memory = remembered("sources");

            let mut sources = memory.sources("agdb").unwrap();

            sources.sort_by(|a, b| a.role.cmp(&b.role));
            assert_eq!(
                sources,
                [
                    Message::new("assistant", "Noted, and agdb is written in Rust."),
                    Message::new("user", "agdb_server is built on agdb."),
                ]
            );
            assert_eq!(
                memory.sources("Rust").unwrap(),
                [Message::new(
                    "assistant",
                    "Noted, and agdb is written in Rust."
                )]
            );
            assert!(memory.sources("unknown").unwrap().is_empty());
        }
    }

    mod entities {
        use super::*;

        #[test]
        fn entities_should_be_ordered_by_name() {
            let mut memory = AgentMemoryInMemory::new("entities").unwrap();
            memory
                .remember(
                    "chat1",
                    &Memo {
                        entities: vec![
                            Entity::new("b", "zeta"),
                            Entity::new("c", "alpha"),
                            Entity::new("a", "beta"),
                        ],
                        ..Default::default()
                    },
                )
                .unwrap();

            let entities = memory.entities().unwrap();

            assert_eq!(
                entities,
                [
                    Entity::new("c", "alpha"),
                    Entity::new("a", "beta"),
                    Entity::new("b", "zeta"),
                ]
            );
        }
    }

    mod conversations {
        use super::*;

        #[test]
        fn conversations_should_be_ordered_by_id() {
            let mut memory = AgentMemoryInMemory::new("conversations").unwrap();
            for conversation in ["chat3", "chat1", "chat2"] {
                memory.remember(conversation, &Memo::default()).unwrap();
            }

            let conversations = memory.conversations().unwrap();

            assert_eq!(conversations, ["chat1", "chat2", "chat3"]);
        }
    }

    mod forget_conversation {
        use super::*;

        #[test]
        fn forget_conversation_should_keep_the_entities_and_facts() {
            let mut memory = remembered("forget_conversation");

            assert!(memory.forget_conversation("chat1").unwrap());

            assert!(memory.conversations().unwrap().is_empty());
            assert!(memory.sources("agdb").unwrap().is_empty());
            assert_eq!(memory.entities().unwrap().len(), 3);
            assert_eq!(memory.recall(["agdb_server"], 2).unwrap().len(), 2);
        }

        #[test]
        fn forget_conversation_with_whitespace_should_forget_the_trimmed_one() {
            let mut memory = remembered("forget_conversation_whitespace");

            assert!(memory.forget_conversation(" chat1 ").unwrap());

            assert!(memory.conversations().unwrap().is_empty());
        }

        #[test]
        fn forget_conversation_unknown_should_return_false() {
            let mut memory = remembered("forget_conversation_unknown");

            assert!(!memory.forget_conversation("chat2").unwrap());

            assert_eq!(memory.conversations().unwrap(), ["chat1"]);
        }
    }

    mod forget_entity {
        use super::*;

        #[test]
        fn forget_entity_should_remove_its_facts_and_mentions() {
            let mut memory = remembered("forget_entity");

            assert!(memory.forget_entity("agdb").unwrap());

            assert!(memory.recall(["agdb_server"], 2).unwrap().is_empty());
            assert_eq!(
                memory.entities().unwrap(),
                [
                    Entity::new("language", "Rust"),
                    Entity::new("server", "agdb_server")
                ]
            );
            assert_eq!(memory.sources("Rust").unwrap().len(), 1);
        }

        #[test]
        fn forget_entity_unknown_should_return_false() {
            let mut memory = remembered("forget_entity_unknown");

            assert!(!memory.forget_entity("unknown").unwrap());

            assert_eq!(memory.entities().unwrap().len(), 3);
        }
    }
}

#[cfg(feature = "serde")]
mod memo {
    use super::*;

    #[test]
    fn memo_should_deserialize_with_missing_parts_defaulted() {
        let json = r#"{ "facts": [{ "from": "agdb", "relation": "is written in", "to": "Rust" }], "messages": [{ "role": "user", "text": "hi" }] }"#;

        let memo: Memo = serde_json::from_str(json).unwrap();

        assert_eq!(
            memo,
            Memo {
                messages: vec![Message::new("user", "hi")],
                entities: vec![],
                facts: vec![Fact::new("agdb", "is written in", "Rust")],
            }
        );
    }
}
