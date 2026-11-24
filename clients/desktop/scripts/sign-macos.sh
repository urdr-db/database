#!/usr/bin/env bash
# Signs and notarizes the macOS desktop app on a Mac, with a Developer ID
# certificate from this Mac's keychain (docs/studio/desktop.md). For
# builds from CI while the signing secrets are not in GitHub Actions.
#
#   scripts/sign-macos.sh APP_TAR_GZ_OR_APP [IDENTITY]
#
# APP_TAR_GZ_OR_APP is the desktop workflow's urdr-studio-VERSION-macos.app.tar.gz,
# or an .app. IDENTITY defaults to the first "Developer ID Application"
# certificate in the keychain. Notarization uses the keychain profile in
# NOTARY_PROFILE (default urdr-notary), made once with:
#
#   xcrun notarytool store-credentials urdr-notary \
#     --apple-id YOU@EXAMPLE.ORG --team-id TEAMID --password APP-SPECIFIC-PASSWORD
#
# Writes "Urðr Studio-VERSION.dmg" (signed, notarized and stapled) here.
set -euo pipefail

input=${1:?usage: sign-macos.sh APP_TAR_GZ_OR_APP [IDENTITY]}
identity=${2:-$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -n 1)}
profile=${NOTARY_PROFILE:-urdr-notary}
[ -n "$identity" ] || { echo "no Developer ID Application certificate in the keychain" >&2; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
case "$input" in
  *.tar.gz) tar -xzf "$input" -C "$work" ;;
  *.app) cp -R "$input" "$work/" ;;
  *) echo "expected an .app or .app.tar.gz, got $input" >&2; exit 1 ;;
esac
app=$(find "$work" -maxdepth 1 -name '*.app' | head -n 1)
version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")
name=$(basename "$app" .app)
dmg="$PWD/$name-$version.dmg"

echo "Signing $app as $identity"
# Downloaded files carry a quarantine flag that signing must not keep.
xattr -cr "$app"
codesign --force --deep --options runtime --timestamp --sign "$identity" "$app"
codesign --verify --strict --verbose=2 "$app"

echo "Making $dmg"
rm -f "$dmg"
hdiutil create -volname "$name" -srcfolder "$app" -ov -format UDZO "$dmg" > /dev/null
codesign --force --timestamp --sign "$identity" "$dmg"

echo "Notarizing (this takes a few minutes)"
xcrun notarytool submit "$dmg" --keychain-profile "$profile" --wait
xcrun stapler staple "$dmg"
spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
echo "Done: $dmg"
