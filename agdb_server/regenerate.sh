#!/usr/bin/env bash
# The OpenAPI spec and the test queries the API clients are generated from.
set -euo pipefail
cargo test -p agdb_server --bin agdb_server api::tests::api::
