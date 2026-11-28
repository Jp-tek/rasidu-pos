#!/usr/bin/env bash
# Check that each interactive Slint element has an accessible role and label.
# The rules are in crates/rasidu-app/tests/a11y.rs.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo test -p rasidu-app --test a11y -- --nocapture
