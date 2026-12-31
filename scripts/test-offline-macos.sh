#!/bin/bash
# Exercise the committed preview in a clean build with networking denied.
set -euo pipefail

if [[ "$(uname -s)" != Darwin || ! -x /usr/bin/sandbox-exec ]]; then
    echo 'This check requires macOS with sandbox-exec.' >&2
    exit 1
fi

cd "$(git rev-parse --show-toplevel)"
toolchain="$(dirname "$(rustup which rustc)")"
work="$(mktemp -d "${TMPDIR:-/tmp}/keygate-offline.XXXXXXXX")"
trap 'rm -rf -- "$work"' EXIT
mkdir "$work"/{source,home,cargo,tmp}

# Include the tracked build inputs only. Do not reuse a target directory.
git archive HEAD -- Cargo.toml Cargo.lock src tests examples | tar -x -C "$work/source"
cd "$work/source"
cargo vendor --locked --versioned-dirs "$work/vendor" > "$work/cargo/config.toml"

env -i HOME="$work/home" CARGO_HOME="$work/cargo" TMPDIR="$work/tmp" \
    PATH="$toolchain:/usr/bin:/bin:/usr/sbin:/sbin" \
    /usr/bin/sandbox-exec -p '(version 1)(allow default)(deny network*)' \
    /bin/bash -euo pipefail <<'OFFLINE'
# Confirm enforcement without sending traffic to any remote host.
/usr/bin/python3 -I - <<'PY'
import socket

try:
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
except PermissionError:
    print("Network restriction confirmed.")
else:
    raise SystemExit("Network restriction missing. Refusing to run the offline check.")
PY

# The clean environment invokes Cargo directly. Restore only the toolchain
# library directory that rustup normally supplies to rust-objcopy.
sysroot="$(rustc --print sysroot)"
export DYLD_FALLBACK_LIBRARY_PATH="$sysroot/lib"

# A failed strip step can leave Cargo's exit status at zero.
checked_cargo() {
    cargo "$@" 2>&1 | tee "$TMPDIR/cargo.log"
    if grep -Fq 'warning: stripping debug info' "$TMPDIR/cargo.log"; then
        echo 'The release build could not strip debug information.' >&2
        exit 1
    fi
}
checked_cargo build --release --frozen --bin keygate
checked_cargo test --release --frozen --lib --test preview
OFFLINE
