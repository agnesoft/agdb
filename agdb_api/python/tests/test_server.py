"""The `test_server` module of the agdb_server tests the route tests are
generated from: the server and the cluster `agdb_harness` starts for the whole
run, named in its environment variables."""

from __future__ import annotations

import itertools
import os

from agdb_api import AgdbApi, UrllibClient

__all__ = [
    "TestCluster",
    "TestServer",
    "api_for_test",
    "api_with_agent",
    "next_db_name",
    "next_user_name",
    "test_agent_name",
]

_counter = itertools.count(1)


def _env(name: str) -> str:
    value = os.environ.get(name, "")

    if value == "":
        raise RuntimeError(f"{name} is not set: run the tests with agdb_harness")

    return value


def test_agent_name() -> str:
    """The name of the running test, the user agent of its clients."""
    current = os.environ.get("PYTEST_CURRENT_TEST", "")
    return current.rsplit(" ", 1)[0] or "agdb_api_test"


# WHY: pytest collects the module-level functions named `test_*` of a module
# a test module star imports.
test_agent_name.__test__ = False  # type: ignore[attr-defined]


def api_with_agent(address: str, agent: str) -> AgdbApi:
    return AgdbApi.new(UrllibClient(agent), address)


def api_for_test(address: str) -> AgdbApi:
    return api_with_agent(address, test_agent_name())


def next_user_name() -> str:
    return f"db_user{os.getpid()}_{next(_counter)}"


def next_db_name() -> str:
    return f"db{os.getpid()}_{next(_counter)}"


class TestServer:
    __test__ = False

    def __init__(self, data_dir: str, api: AgdbApi) -> None:
        self.data_dir = data_dir
        self.api = api

    @staticmethod
    def new() -> TestServer:
        return TestServer(
            _env("AGDB_SERVER_DATA_DIR"),
            api_for_test(_env("AGDB_SERVER_ADDRESS")),
        )


class TestCluster:
    """The leader is the first node."""

    __test__ = False

    def __init__(self, addresses: list[str], data_dirs: list[str]) -> None:
        self.addresses = addresses
        self.data_dirs = data_dirs

    @staticmethod
    def new() -> TestCluster:
        return TestCluster(
            _env("AGDB_CLUSTER_ADDRESSES").split(","),
            _env("AGDB_CLUSTER_DATA_DIRS").split(","),
        )

    def leader(self) -> AgdbApi:
        return api_for_test(self.addresses[0])

    def follower(self) -> AgdbApi:
        return api_for_test(self.addresses[1])
