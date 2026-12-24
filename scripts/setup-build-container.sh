#!/usr/bin/env bash
set -euo pipefail

rust_version="1.100.1"

export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends \
    binutils build-essential ca-certificates cmake curl git pkg-config python3 >/dev/null
curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs \
    | sh -s -- -y --profile minimal --default-toolchain "$rust_version" --no-modify-path
