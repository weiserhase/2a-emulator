#!/usr/bin/env bash
# Build the release binaries for all platforms into binaries/. Only needs
# docker, so it runs the same on Linux, macOS and Windows (WSL or Git Bash):
#
#   2a-emulator-x86_64-unknown-linux-musl    any x86_64 Linux (static)
#   2a-emulator-aarch64-unknown-linux-musl   any ARM64 Linux (static)
#   2a-emulator-x86_64-pc-windows-gnu.exe    Windows 10/11, only needs system DLLs
#   2a-emulator-universal2-apple-darwin      macOS 11+, Apple Silicon and Intel
#
# Everything is cross-compiled in the cargo-zigbuild image, which brings Rust,
# zig as the linker and the macOS SDK. Apple licenses that SDK for use on Apple
# hardware only; .github/workflows/build.yml builds on real Macs instead.
#
# Other files in binaries/ are kept, and SHA256SUMS covers everything in there.
# Build logs: target/dist/<target>.log. The downloaded crates are cached in the
# docker volume 2a-emulator-cargo-registry.
set -euo pipefail
cd "$(dirname "$0")/.."

IMAGE=ghcr.io/rust-cross/cargo-zigbuild
# Empty on Windows, where the files belong to the user anyway
OWNER=$(id -u 2> /dev/null || true):$(id -g 2> /dev/null || true)

# MSYS_NO_PATHCONV: Git Bash must not rewrite the paths inside the container
MSYS_NO_PATHCONV=1 docker run --rm -i \
    -v "$PWD":/io -w /io \
    -v 2a-emulator-cargo-registry:/usr/local/cargo/registry \
    -e OWNER="$OWNER" -e MACOSX_DEPLOYMENT_TARGET=11.0 \
    "$IMAGE" bash -s <<'CONTAINER'
set -uo pipefail
WINDOWS=x86_64-pc-windows-gnu
targets="x86_64-unknown-linux-musl aarch64-unknown-linux-musl $WINDOWS universal2-apple-darwin"

mkdir -p target/dist binaries
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl "$WINDOWS" \
    aarch64-apple-darwin x86_64-apple-darwin > /dev/null 2>&1
# Download the crates once, not once per target at the same time
cargo fetch --locked > target/dist/fetch.log 2>&1 || { cat target/dist/fetch.log; exit 1; }

# In parallel, each in its own target directory because cargo locks a shared one
pids=
for target in $targets; do
    (
        # cargo-zigbuild's linker wrappers too: writing them concurrently into
        # one directory fails with "File exists"
        if CARGO_TARGET_DIR="target/dist/$target" \
            CARGO_ZIGBUILD_CACHE_DIR="/io/target/dist/$target/zigbuild" \
            cargo zigbuild --locked --release --target "$target" > "target/dist/$target.log" 2>&1
        then
            echo "built $target"
        else
            echo "FAILED: $target, see target/dist/$target.log"
            exit 1
        fi
    ) &
    pids="$pids $!"
done
status=0
for pid in $pids; do wait "$pid" || status=1; done

if [ "$status" = 0 ]; then
    for target in $targets; do
        ext=
        [ "$target" = "$WINDOWS" ] && ext=.exe
        cp "target/dist/$target/$target/release/2a-emulator$ext" "binaries/2a-emulator-$target$ext"
    done
    cd binaries
    # Not the Zone.Identifier files that Windows adds to downloads copied into WSL
    files=()
    for file in 2a-emulator-*; do
        case $file in *:Zone.Identifier) ;; *) files+=("$file") ;; esac
    done
    sha256sum -- "${files[@]}" > SHA256SUMS
    cd ..
fi
# The container runs as root, hand the files back
[ "$OWNER" = : ] || chown -R "$OWNER" target/dist binaries
exit "$status"
CONTAINER

ls -lh binaries
