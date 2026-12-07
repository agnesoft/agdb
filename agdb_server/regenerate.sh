#!/usr/bin/env bash
# Regenerate the OpenAPI specification.
set -euo pipefail
cargo test -p agdb_server --bin agdb_server api::tests::api::
