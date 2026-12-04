#!/usr/bin/env bash
# Build the release binaries into binaries/. Which ones depends on the system
# the script runs on, because the macOS binaries can only be linked on a Mac
# (they need Apple's SDK):
#
#   On Linux (needs rustup and Nix, which provides zig and the MinGW toolchain):
#     2a-emulator-x86_64-unknown-linux-musl    any x86_64 Linux (static)
#     2a-emulator-aarch64-unknown-linux-musl   any ARM64 Linux (static)
#     2a-emulator-x86_64-pc-windows-gnu.exe    Windows 10/11, only needs system DLLs
#
#   On macOS (needs rustup and the Xcode command line tools):
#     2a-emulator-aarch64-apple-darwin         Apple Silicon
#     2a-emulator-x86_64-apple-darwin          Intel
#
# For a complete set run it on both and copy the files of one binaries/ into the
# other: binaries of other platforms are kept, and SHA256SUMS always covers
# everything in binaries/. .github/workflows/build.yml builds all of them too.
#
# The targets are built in parallel, each in its own target directory because
# cargo locks a shared one.
set -euo pipefail
cd "$(dirname "$0")/.."

LINUX_X86=x86_64-unknown-linux-musl
LINUX_ARM=aarch64-unknown-linux-musl
WINDOWS=x86_64-pc-windows-gnu
MAC_ARM=aarch64-apple-darwin
MAC_X86=x86_64-apple-darwin

build() { # <cargo subcommand> <target>
    CARGO_TARGET_DIR="target/dist/$2" cargo "$1" --locked --release --target "$2" \
        > "target/dist/$2.log" 2>&1 || { echo "FAILED: $2, see target/dist/$2.log"; return 1; }
    echo "built $2"
}

mkdir -p target/dist binaries
pids=()
if [ "$(uname -s)" = Darwin ]; then
    targets=("$MAC_ARM" "$MAC_X86")
    rustup target add "${targets[@]}"
    for target in "${targets[@]}"; do
        build build "$target" & pids+=($!)
    done
else
    if [ -z "${IN_BUILD_SHELL:-}" ]; then
        export PTHREADS
        PTHREADS=$(nix build --no-link --print-out-paths \
            nixpkgs#pkgsCross.mingwW64.windows.pthreads | head -n1)
        IN_BUILD_SHELL=1 exec nix shell nixpkgs#zig nixpkgs#cargo-zigbuild \
            nixpkgs#pkgsCross.mingwW64.stdenv.cc --command "$0" "$@"
    fi
    targets=("$LINUX_X86" "$LINUX_ARM" "$WINDOWS")
    rustup target add "${targets[@]}"
    export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
    export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-L native=$PTHREADS/lib"
    build build "$LINUX_X86" & pids+=($!)
    build zigbuild "$LINUX_ARM" & pids+=($!)
    build build "$WINDOWS" & pids+=($!)
fi
failed=0
for pid in "${pids[@]}"; do wait "$pid" || failed=1; done
[ "$failed" = 0 ]

for target in "${targets[@]}"; do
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
if command -v sha256sum > /dev/null; then
    sha256sum -- "${files[@]}" > SHA256SUMS
else
    shasum -a 256 -- "${files[@]}" > SHA256SUMS
fi
ls -lh
