"""Connects to a running agdb server, creates a user and a database and runs
queries on it."""

import os

from agdb_api import AgdbApi, DbKind, QueryBuilder, UrllibClient


def main() -> None:
    # Create the client using the `urllib` transport of the standard library.
    client = AgdbApi.new(
        UrllibClient(), os.environ.get("AGDB_SERVER_ADDRESS", "localhost:3000")
    )

    # Runs the status query against the server and raises if it is not
    # accessible.
    client.status()

    # Login as server admin.
    client.user_login("admin", "admin")

    # Create user "py_user1".
    client.admin_user_add("py_user1", "py_user1")

    # Login as "py_user1".
    client.user_login("py_user1", "py_user1")

    # Creates memory mapped database "db1" for user "py_user1".
    client.db_add("py_user1", "db1", DbKind.Mapped)

    # Prepare the queries to be executed on the remote database.
    queries = [
        # :0: Inserts a root node aliased "users".
        QueryBuilder.insert().nodes().aliases(["users"]).query(),
        # :1: Inserts more nodes with some data.
        QueryBuilder.insert()
        .nodes()
        .values(
            [
                {"username": "user1", "password": "password123"},
                {"username": "user2", "password": "password456"},
            ]
        )
        .query(),
        # :2: Connect the root to the inserted nodes with edges referencing
        # both from previous queries.
        QueryBuilder.insert().edges().from_(":0").to(":1").query(),
        # :3: Find a node starting at the "users" node with specific username.
        QueryBuilder.select()
        .search()
        .from_("users")
        .where()
        .key("username")
        .value("user1")
        .query(),
    ]

    # Execute the queries.
    _, results = client.db_exec_mut("py_user1", "db1", queries)

    # Print the result of the last query.
    user = results[3].elements[0]
    print(f"User (id: {user.id})")

    for kv in user.values:
        print(f"{kv.key.to_json()}: {kv.value.to_json()}")


if __name__ == "__main__":
    main()
