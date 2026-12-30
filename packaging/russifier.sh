#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    echo "usage: packaging/russifier.sh <package.db> [output.app]" >&2
    exit 2
fi

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
case "$1" in
/*) package="$1" ;;
*) package="$PWD/$1" ;;
esac
out="${2:-$root/dist/MTGA Russifier.app}"
case "$out" in
/*) ;;
*) out="$PWD/$out" ;;
esac

if [ ! -f "$package" ]; then
    echo "error: package not found: $1" >&2
    exit 1
fi
if [ -e "$out" ] || [ -L "$out" ]; then
    echo "error: output already exists, refusing to overwrite: $out" >&2
    exit 1
fi

# The same directory whether or not the crate belongs to a workspace.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
# The same value as LSMinimumSystemVersion in russifier-Info.plist.
export MACOSX_DEPLOYMENT_TARGET=14.0
stage="$(mktemp -d "${TMPDIR:-/tmp}/mtga-russifier-build.XXXXXX")"
trap 'rm -rf "$stage"' EXIT

cd "$root/russifier"
nice -n 19 cargo build --locked --offline --release -j 2

bundle="$stage/MTGA Russifier.app"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
cp "$root/packaging/russifier-Info.plist" "$bundle/Contents/Info.plist"
cp "$CARGO_TARGET_DIR/release/mtga-ru" "$bundle/Contents/MacOS/mtga-ru"
cp "$package" "$bundle/Contents/Resources/package.db"
cp "$root/LICENSE" "$bundle/Contents/Resources/LICENSE.txt"
cp "$root/packaging/russifier-icon.icns" "$bundle/Contents/Resources/icon.icns"
chmod 755 "$bundle/Contents/MacOS/mtga-ru"
chmod 644 "$bundle/Contents/Info.plist" "$bundle/Contents/Resources/"*
plutil -lint "$bundle/Contents/Info.plist" >/dev/null
codesign --force --sign - "$bundle"
codesign --verify --deep --strict "$bundle"

if [ -e "$out" ] || [ -L "$out" ]; then
    echo "error: output appeared during build, refusing to overwrite: $out" >&2
    exit 1
fi
mkdir -p "$(dirname "$out")"
mv "$bundle" "$out"
echo "packaged: $out"
