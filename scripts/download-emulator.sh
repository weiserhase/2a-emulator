#!/usr/bin/env bash
# Download the 2a-emulator binary built by GitLab CI (job build:linux).
#
# Usage: download-emulator.sh [-t TOKEN] [-r REF] [TARGET_DIR]
#
#   -t TOKEN     GitLab token with read_api scope: a project access token
#                (Settings > Access tokens) or a personal access token.
#                Default: $GITLAB_TOKEN. Not needed if the project is public.
#   -r REF       tag or branch whose artifact to download (default: main)
#   TARGET_DIR   directory to put the binary in (default: current directory)
#
# Note: deploy keys/tokens cannot read job artifacts, hence the access token.
set -euo pipefail

GITLAB=${GITLAB_URL:-https://es-git.cs.uni-tuebingen.de}
PROJECT=${GITLAB_PROJECT:-es/lehre/pmc/2a-emulator}
JOB=build:linux
FILE=binaries/2a-emulator-x86_64-unknown-linux-musl
TOKEN=${GITLAB_TOKEN:-}
REF=main

while getopts "t:r:h" opt; do
    case $opt in
        t) TOKEN=$OPTARG ;;
        r) REF=$OPTARG ;;
        *) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; exit 1 ;;
    esac
done
shift $((OPTIND - 1))
DIR=${1:-.}
OUT=$DIR/2a-emulator

# URL-encode the project path and the ref (e.g. "/" -> %2F)
urlencode() { printf '%s' "$1" | sed 's|/|%2F|g; s|+|%2B|g'; }
URL="$GITLAB/api/v4/projects/$(urlencode "$PROJECT")/jobs/artifacts/$(urlencode "$REF")/raw/$FILE"

AUTH=()
[ -n "$TOKEN" ] && AUTH=(-H "PRIVATE-TOKEN: $TOKEN")

mkdir -p "$DIR"
echo "Downloading $FILE ($REF, job $JOB) to $OUT"
curl --fail --silent --show-error --location -G \
    --data-urlencode "job=$JOB" "${AUTH[@]}" \
    -o "$OUT.part" "$URL"
mv "$OUT.part" "$OUT"
chmod +x "$OUT"
echo "Done: $("$OUT" --version)"
