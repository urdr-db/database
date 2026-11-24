#!/usr/bin/env bash
# Signs and notarizes the macOS parts of a GitHub release on your own Mac,
# then puts the signed files back on the release (docs/releasing.md,
# "Signing the macOS files"). No Apple secrets go into CI: the certificate
# stays in this Mac's keychain.
#
#   scripts/sign-macos.sh [options] TAG
#
# It handles two things:
#
#   - the server: urdr-VERSION-aarch64-apple-darwin.tar.gz and
#     urdr-VERSION-x86_64-apple-darwin.tar.gz from the release. The `urdr`
#     binary inside each is signed, notarized and packed again under the
#     same name.
#   - Urðr Studio, the desktop app: urdr-studio-VERSION-macos.app.tar.gz
#     from the "Desktop app" workflow run for the tag's commit (it is a
#     workflow artifact, not a release asset). It becomes the signed,
#     notarized and stapled urdr-studio-VERSION-macos.dmg, made by
#     clients/desktop/scripts/sign-macos.sh.
#
# Then SHA256SUMS is updated for the new files and everything is uploaded
# with `gh release upload --clobber`, replacing the unsigned archives.
#
# Options:
#   -i, --identity NAME  Signing identity (or SIGN_IDENTITY). Default: the
#                        first "Developer ID Application" in the keychain.
#   -p, --profile NAME   notarytool keychain profile (or NOTARY_PROFILE).
#                        Default: urdr-notary.
#   -R, --repo O/N       Repository (default silencesys/dh--urdr).
#   --studio FILE        Sign this urdr-studio-VERSION-macos.app.tar.gz
#                        instead of downloading the workflow artifact.
#   --no-studio          Sign only the server.
#   --no-server          Sign only Studio.
#   --no-upload          Sign and notarize, but leave the release alone.
#   -o, --out DIR        Where the signed files go (default ./signed-TAG).
#   -h, --help           Show this help.
#
# Needs macOS with Xcode's command line tools (codesign, notarytool,
# stapler) and the GitHub CLI, logged in (`gh auth login`).
#
# Written for the bash 3.2 that ships with macOS.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
app_signer="$here/../clients/desktop/scripts/sign-macos.sh"

repo=silencesys/dh--urdr
identity=${SIGN_IDENTITY:-}
profile=${NOTARY_PROFILE:-urdr-notary}
studio_file=
do_server=true
do_studio=true
do_upload=true
out=
tag=

step() { printf '\n==> %s\n' "$*"; }
fail() { printf '\nerror: %s\n' "$*" >&2; exit 1; }
usage() { sed -n '2,/^set -euo/p' "$0" | sed -e '$d' -e 's/^# \{0,1\}//'; }

while [ $# -gt 0 ]; do
  case "$1" in
    -i|--identity) identity=${2:?"$1 needs a value"}; shift 2 ;;
    -p|--profile) profile=${2:?"$1 needs a value"}; shift 2 ;;
    -R|--repo) repo=${2:?"$1 needs a value"}; shift 2 ;;
    -o|--out) out=${2:?"$1 needs a value"}; shift 2 ;;
    --studio) studio_file=${2:?"$1 needs a value"}; shift 2 ;;
    --no-studio) do_studio=false; shift ;;
    --no-server) do_server=false; shift ;;
    --no-upload) do_upload=false; shift ;;
    -h|--help) usage; exit 0 ;;
    -*) fail "unknown option $1 (see --help)" ;;
    *) [ -z "$tag" ] || fail "only one tag, please (got $tag and $1)"; tag=$1; shift ;;
  esac
done
[ -n "$tag" ] || { usage >&2; exit 2; }
[ "$do_server" = true ] || [ "$do_studio" = true ] || fail "--no-server and --no-studio leave nothing to do"
version=${tag#v}
case "$version" in [0-9]*) ;; *) fail "expected a release tag such as v0.4.0, got $tag" ;; esac
if [ -n "$studio_file" ]; then
  [ -f "$studio_file" ] || fail "no such file: $studio_file"
  studio_file=$(cd "$(dirname "$studio_file")" && pwd)/$(basename "$studio_file")
fi
out=${out:-$PWD/signed-$tag}

# ---------------------------------------------------------------------------
step "Checking this Mac"

[ "$(uname -s)" = Darwin ] || fail "this script runs on macOS only"
for tool in gh codesign xcrun ditto hdiutil shasum security tar; do
  command -v "$tool" > /dev/null || fail "$tool is not installed (xcode-select --install; gh: https://cli.github.com)"
done
xcrun --find notarytool > /dev/null 2>&1 || fail "notarytool is missing: install Xcode 13 or later, or its command line tools"
xcrun --find stapler > /dev/null 2>&1 || fail "stapler is missing: install Xcode's command line tools"
gh auth status > /dev/null 2>&1 || fail "the GitHub CLI is not logged in: run gh auth login"
[ "$do_studio" = false ] || [ -x "$app_signer" ] || fail "missing $app_signer: run this from a checkout of $repo"

if [ -z "$identity" ]; then
  identity=$(security find-identity -v -p codesigning |
    sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -n 1)
  [ -n "$identity" ] || fail "no \"Developer ID Application\" certificate in the keychain (docs/releasing.md, one-time setup)"
else
  security find-identity -v -p codesigning | grep -F "\"$identity\"" > /dev/null ||
    fail "no valid signing certificate called \"$identity\" in the keychain"
fi
echo "Signing as:      $identity"

xcrun notarytool history --keychain-profile "$profile" > /dev/null 2>&1 ||
  fail "notarytool cannot log in with keychain profile \"$profile\". Make it once with xcrun notarytool store-credentials (docs/releasing.md)"
echo "Notarizing with: keychain profile $profile"

gh release view "$tag" --repo "$repo" > /dev/null 2>&1 ||
  fail "no release $tag in $repo (a draft release counts; check the tag and gh auth status)"
echo "Release:         $tag in $repo"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$out"
signed=()   # files to put on the release, inside $out

# Sends FILE (a .zip or .dmg) to Apple and waits. Prints Apple's log and
# stops when it is not accepted.
notarize() {
  local file=$1 result id
  echo "Sending $(basename "$file") to Apple's notary service (usually a few minutes)"
  if ! result=$(xcrun notarytool submit "$file" --keychain-profile "$profile" --wait --output-format json); then
    echo "$result" >&2
    fail "notarytool could not submit $(basename "$file")"
  fi
  if ! printf '%s' "$result" | grep -q '"status" *: *"Accepted"'; then
    id=$(printf '%s' "$result" | sed -n 's/.*"id" *: *"\([^"]*\)".*/\1/p' | head -n 1)
    echo "$result" >&2
    [ -z "$id" ] || xcrun notarytool log "$id" --keychain-profile "$profile" >&2 || true
    fail "Apple did not accept $(basename "$file"); its log is above"
  fi
  echo "Accepted."
}

# ---------------------------------------------------------------------------
if [ "$do_server" = true ]; then
  step "Server: downloading the macOS archives"
  targets="aarch64-apple-darwin x86_64-apple-darwin"
  mkdir -p "$work/server-dl" "$work/server" "$work/notarize/urdr-$version"
  for t in $targets; do
    name=urdr-$version-$t
    gh release download "$tag" --repo "$repo" --pattern "$name.tar.gz" --dir "$work/server-dl" --clobber ||
      fail "the release has no $name.tar.gz (was it released with the binaries part ticked?)"
    tar -xzf "$work/server-dl/$name.tar.gz" -C "$work/server"
    [ -f "$work/server/$name/urdr" ] || fail "$name.tar.gz has no $name/urdr inside"
  done

  step "Server: signing"
  for t in $targets; do
    name=urdr-$version-$t
    bin=$work/server/$name/urdr
    # Downloaded files carry a quarantine flag that signing must not keep.
    xattr -cr "$work/server/$name"
    codesign --force --options runtime --timestamp --sign "$identity" "$bin" ||
      fail "codesign failed for $name/urdr"
    codesign --verify --strict --verbose=2 "$bin" || fail "the signature on $name/urdr does not verify"
    mkdir -p "$work/notarize/urdr-$version/$t"
    cp -p "$bin" "$work/notarize/urdr-$version/$t/urdr"
  done

  step "Server: notarizing"
  # A bare binary cannot be sent alone: both go in one zip, one submission.
  # Nor can a ticket be stapled to it; Gatekeeper finds it online instead.
  ditto -c -k --keepParent "$work/notarize/urdr-$version" "$work/urdr-$version-macos.zip"
  notarize "$work/urdr-$version-macos.zip"

  step "Server: packing the archives again"
  for t in $targets; do
    name=urdr-$version-$t
    # COPYFILE_DISABLE keeps macOS's ._ metadata files out of the archive.
    (cd "$work/server" && COPYFILE_DISABLE=1 tar -czf "$out/$name.tar.gz" "$name") ||
      fail "could not pack $name.tar.gz"
    signed+=("$name.tar.gz")
    echo "$out/$name.tar.gz"
  done
fi

# ---------------------------------------------------------------------------
if [ "$do_studio" = true ]; then
  step "Studio: finding the desktop app"
  if [ -z "$studio_file" ]; then
    sha=$(gh api "repos/$repo/commits/$tag" --jq .sha) || fail "cannot find the commit of $tag"
    run=$(gh run list --repo "$repo" --workflow desktop.yml --commit "$sha" --status success \
      --limit 1 --json databaseId --jq '.[0].databaseId // empty') || fail "cannot list the Desktop app workflow runs"
    [ -n "$run" ] || fail "no successful \"Desktop app\" run for $tag (commit ${sha:0:7}). Start one with
  gh workflow run desktop.yml --repo $repo --ref $tag
and run this again when it is green, or pass --studio FILE (or --no-studio)."
    echo "Desktop app run $run"
    gh run download "$run" --repo "$repo" --name urdr-studio-desktop-macOS --dir "$work/studio-dl" ||
      fail "cannot download the macOS app from run $run. Artifacts are kept for 14 days; if it has expired, run the workflow again (see above)"
    studio_file=$(find "$work/studio-dl" -name '*.app.tar.gz' | head -n 1)
    [ -n "$studio_file" ] || fail "run $run has no .app.tar.gz in its urdr-studio-desktop-macOS artifact"
  fi
  case "$(basename "$studio_file")" in
    "urdr-studio-$version-macos.app.tar.gz") ;;
    *) fail "$(basename "$studio_file") is not urdr-studio-$version-macos.app.tar.gz: is it the right version?" ;;
  esac
  echo "$studio_file"

  step "Studio: signing, notarizing and stapling"
  mkdir -p "$work/studio"
  (cd "$work/studio" && NOTARY_PROFILE=$profile "$app_signer" "$studio_file" "$identity") ||
    fail "signing the desktop app failed (clients/desktop/scripts/sign-macos.sh, output above)"
  dmg=$(find "$work/studio" -maxdepth 1 -name '*.dmg' | head -n 1)
  [ -n "$dmg" ] || fail "clients/desktop/scripts/sign-macos.sh made no .dmg"
  # A plain ASCII name: GitHub would turn the space in "Urðr Studio" into a dot.
  mv "$dmg" "$out/urdr-studio-$version-macos.dmg"
  signed+=("urdr-studio-$version-macos.dmg")
  echo "$out/urdr-studio-$version-macos.dmg"
fi

# ---------------------------------------------------------------------------
step "Updating SHA256SUMS"
sums=$out/SHA256SUMS
if gh release download "$tag" --repo "$repo" --pattern SHA256SUMS --dir "$work" --clobber > /dev/null 2>&1; then
  cp "$work/SHA256SUMS" "$sums.old"
else
  echo "The release has no SHA256SUMS; making one for the signed files."
  : > "$sums.old"
fi
(cd "$out" && shasum -a 256 "${signed[@]}") > "$work/new-sums"
# Keep every line of the old file whose file was not signed here, in order,
# then add the new lines.
awk 'NR == FNR { new[$2] = 1; next } !($2 in new)' "$work/new-sums" "$sums.old" > "$sums"
cat "$work/new-sums" >> "$sums"
rm -f "$sums.old"
cat "$sums"

# ---------------------------------------------------------------------------
if [ "$do_upload" = true ]; then
  step "Uploading to the release"
  (cd "$out" && gh release upload "$tag" --repo "$repo" --clobber "${signed[@]}" SHA256SUMS) ||
    fail "upload failed; the signed files are in $out, so run gh release upload $tag --clobber with them"
  echo "Done. $tag now has the signed macOS files."
else
  step "Not uploading (--no-upload)"
  echo "The signed files and SHA256SUMS are in $out. Upload them with:"
  echo "  (cd $out && gh release upload $tag --repo $repo --clobber ${signed[*]} SHA256SUMS)"
fi
