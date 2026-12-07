#!/usr/bin/env bash
# Check that the versions and OpenAPI specification are up to date.
set -euo pipefail
cargo run -r -p agci
# The query builders generated from the agdb source are up to date.
cargo run -r -p agci -- generate
# The Rust printed from the agsource IR of agdb and agdb_api is the code as written.
cargo run -r -p agci -- roundtrip agdb agdb_api
