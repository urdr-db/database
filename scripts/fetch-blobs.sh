#!/usr/bin/env bash
# Usage: fetch-blobs.sh REPO PATH...
#
# After a partial fetch (`git fetch --depth 1 --filter=blob:none origin
# COMMIT`) into REPO, downloads the blobs of the files under PATH... in
# FETCH_HEAD in one request, so the checkout that follows has every file
# it needs. Checkout could fetch them on demand instead, but git 2.56 on
# the Windows runners fails there with "unable to read sha1 file".
set -euo pipefail

repo=$1
shift
git -C "$repo" ls-tree -r --format='%(objectname)' FETCH_HEAD -- "$@" \
  | git -C "$repo" fetch -q --no-tags --no-write-fetch-head --stdin origin
