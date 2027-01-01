#!/usr/bin/env bash
set -euo pipefail
root=$(mktemp -d /tmp/herdr-rs.XXXXXXXX)
export HC_SESSION="hrrs$$" HC_SOCKET="$root/core.sock" HERDR_TEST_SOCKET="$root/core.sock"
export XDG_CONFIG_HOME="$root/config" XDG_STATE_HOME="$root/state" XDG_RUNTIME_DIR="$root"
unset HC_TERMINAL_ID HC_TERMINAL_SOCKET HC_SCOPE
hc server start >/dev/null
test -S "$HC_SOCKET"
trap 'hc server stop >/dev/null' EXIT
hc run --no-parent --bg /bin/bash --noprofile --norc >/dev/null
cargo test --locked -p herdr-client --test live -- --include-ignored
