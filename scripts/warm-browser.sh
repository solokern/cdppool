#!/usr/bin/env bash
# Starts the browser of the tests once and ends it again. CI runs this before the tests.
#
# The first start reads about 160 MB from the disk, later ones nothing. The disk of a CI runner can
# be so slow that this takes longer than the 20 seconds in which cdppool wants an answer, and then the
# first test fails, whichever that is. Arguments go to `cargo run`.
set -euo pipefail
cd "$(dirname "$0")/.."

# The same browser that the tests find.
browser=$(cargo run --quiet --locked "$@" -- config --show --json | jq --exit-status --raw-output .browser_found)
profile=$(mktemp -d)
# A helper of the browser may still write one last file.
trap 'rm -rf "$profile" || true' EXIT
SECONDS=0
"$browser" --headless=new --disable-gpu --no-first-run --use-mock-keychain --password-store=basic \
    --user-data-dir="$profile" --dump-dom about:blank > /dev/null
echo "$browser: first start in $SECONDS s"
