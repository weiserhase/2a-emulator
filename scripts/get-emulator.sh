#!/usr/bin/env bash
set -euo pipefail

TOKEN="glpat-REPLACE_ME"
DIR="/opt/2a-emulator"
REF="v8.3.2"

URL="https://es-git.cs.uni-tuebingen.de/api/v4/projects/es%2Flehre%2Fpmc%2F2a-emulator/jobs/artifacts/$REF/raw/binaries/2a-emulator-x86_64-unknown-linux-musl?job=build%3Alinux"

mkdir -p "$DIR"
curl --fail --silent --show-error --location -H "PRIVATE-TOKEN: $TOKEN" -o "$DIR/2a-emulator.part" "$URL"
mv "$DIR/2a-emulator.part" "$DIR/2a-emulator"
chmod +x "$DIR/2a-emulator"
"$DIR/2a-emulator" --version
