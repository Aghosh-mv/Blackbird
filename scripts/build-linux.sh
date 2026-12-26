#!/usr/bin/env bash
# Copyright (c) 2026 Kalpajit Bepary — Project Blackbird (Vayu Dynamics).
# Licensed under the Apache License, Version 2.0 (LICENSE.txt); retain this notice
# and the NOTICE attribution in modified copies.
# SPDX-License-Identifier: Apache-2.0

set -euo pipefail

MODE="${1:-all}"

case "$MODE" in
  headless)
    cargo build --workspace --exclude blackbird-ui --release
    ;;
  ui)
    cargo build -p blackbird-ui --release
    ;;
  all)
    cargo build --workspace --release
    ;;
  verify)
    cargo test --workspace --locked
    cargo clippy --workspace --all-targets -- -D warnings
    cargo run --release --bin blackbird -- verify
    ;;
  *)
    echo "Usage: $0 [headless|ui|all|verify]" >&2
    exit 1
    ;;
esac
