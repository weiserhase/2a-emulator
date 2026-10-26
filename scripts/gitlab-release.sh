#!/bin/sh
# Create the GitLab release for $CI_COMMIT_TAG with the binaries in binaries/.
# Run by the release job in .gitlab-ci.yml, authenticated with the job token.
#
# The binaries are uploaded to the generic package registry because job
# artifacts expire. The release links them as
#   <project>/-/releases/<tag>/downloads/binaries/<file>
#
# Release notes: the message of an annotated tag, followed by the commits since
# the previous tag.
set -eu

TAG=$CI_COMMIT_TAG
TAG_URI=$(jq -rn --arg t "$TAG" '$t | @uri')
PACKAGE_URL="$CI_API_V4_URL/projects/$CI_PROJECT_ID/packages/generic/2a-emulator/$TAG_URI"
RELEASES_URL="$CI_API_V4_URL/projects/$CI_PROJECT_ID/releases"

api() {
    curl --fail-with-body --silent --show-error -H "JOB-TOKEN: $CI_JOB_TOKEN" "$@"
}

cd binaries
sha256sum -- * > SHA256SUMS
links='[]'
for file in *; do
    echo "Uploading $file"
    api --upload-file "$file" "$PACKAGE_URL/$file" > /dev/null
    links=$(printf '%s' "$links" | jq --arg name "$file" --arg url "$PACKAGE_URL/$file" '. + [{
        name: $name,
        url: $url,
        direct_asset_path: ("/binaries/" + $name),
        link_type: (if $name == "SHA256SUMS" then "other" else "package" end)
    }]')
done
cd ..

git config --global --add safe.directory "$CI_PROJECT_DIR"
notes=""
if [ "$(git cat-file -t "$TAG")" = tag ]; then
    notes=$(git tag -l --format='%(contents:subject)%0a%0a%(contents:body)' "$TAG")
fi
if prev=$(git describe --tags --abbrev=0 "$TAG^" 2>/dev/null); then
    range="$prev..$TAG"
else
    range=$TAG
fi
notes=$(printf '%s\n\n## Changes\n\n%s\n' "$notes" "$(git log --format='- %s' "$range")")

if api "$RELEASES_URL/$TAG_URI" > /dev/null 2>&1; then
    # A retried job: keep the release, add the links that are missing
    echo "Release $TAG exists, adding missing links"
    printf '%s' "$links" | jq -c '.[]' | while read -r link; do
        api -X POST -H 'Content-Type: application/json' --data "$link" \
            "$RELEASES_URL/$TAG_URI/assets/links" > /dev/null ||
            echo "Link $(printf '%s' "$link" | jq -r .name) not added (probably exists)"
    done
else
    echo "Creating release $TAG"
    jq -n --arg tag "$TAG" --arg notes "$notes" --argjson links "$links" \
        '{tag_name: $tag, name: $tag, description: $notes, assets: {links: $links}}' |
        api -X POST -H 'Content-Type: application/json' --data @- "$RELEASES_URL" > /dev/null
fi
echo "Done: $CI_PROJECT_URL/-/releases/$TAG_URI"
