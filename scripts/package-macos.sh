#!/bin/sh
# Builds dist/wisak-<version>-macos-universal.zip, for Intel and Apple silicon,
# with WiSAK.app, the README and the licenses inside one top-level folder, and a
# .sha256 file next to it.
#
#   scripts/package-macos.sh [tag]   a tag such as v0.1.0 must match Cargo.toml
set -eu
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
if [ -n "${1:-}" ] && [ "$1" != "v$version" ]; then
    echo "Tag $1 does not match the Cargo.toml version $version" >&2
    exit 1
fi

scripts/bundle-macos.sh --universal

name=wisak-$version-macos-universal
rm -rf "dist/$name" "dist/$name.zip" "dist/$name.zip.sha256"
mkdir "dist/$name"
mv dist/WiSAK.app "dist/$name/"
cp README.md LICENSE-MIT LICENSE-APACHE THIRD-PARTY-LICENSES.txt "dist/$name/"
# ditto keeps the signature intact, which zip may not.
(cd dist && ditto -c -k --keepParent "$name" "$name.zip" && shasum -a 256 "$name.zip" >"$name.zip.sha256")
rm -r "dist/$name"
echo "dist/$name.zip"
