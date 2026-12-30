#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    echo "usage: packaging/build.sh <cards.db> [output.app]" >&2
    exit 2
fi

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
case "$1" in
/*) db="$1" ;;
*) db="$PWD/$1" ;;
esac
if [ "$#" -eq 2 ]; then
    case "$2" in
    /*) out="$2" ;;
    *) out="$PWD/$2" ;;
    esac
else
    out="$root/dist/MTGA Overlay.app"
fi

if [ ! -f "$db" ]; then
    echo "error: database not found: $1" >&2
    exit 1
fi
if [ -e "$out" ] || [ -L "$out" ]; then
    echo "error: output already exists, refusing to overwrite: $out" >&2
    exit 1
fi

target="${CARGO_TARGET_DIR:-$root/target}"
case "$target" in
/*) ;;
*) target="$root/$target" ;;
esac

stage="$(mktemp -d "${TMPDIR:-/tmp}/mtga-overlay-build.XXXXXX")"
trap 'rm -rf "$stage"' EXIT

cd "$root"
cargo build --locked --offline --release -p builder -p overlay

bundle="$stage/MTGA Overlay.app"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
cp "$root/packaging/Info.plist" "$bundle/Contents/Info.plist"
cp "$target/release/overlay" "$bundle/Contents/MacOS/overlay"
chmod 755 "$bundle/Contents/MacOS/overlay"
cp "$root/packaging/icon.icns" "$bundle/Contents/Resources/icon.icns"
cp "$db" "$bundle/Contents/Resources/cards.db"
chmod 644 "$bundle/Contents/Resources/cards.db"
cp "$root/overlay/resources/en.ftl" "$bundle/Contents/Resources/en.ftl"
cp "$root/overlay/resources/ru.ftl" "$bundle/Contents/Resources/ru.ftl"
cp "$root/LICENSE" "$bundle/Contents/Resources/LICENSE.txt"
cp "$root/overlay/resources/mana/LICENSE" "$bundle/Contents/Resources/Mana-LICENSE.txt"
cp "$root/vendor/gpui/LICENSE-APACHE" "$bundle/Contents/Resources/GPUI-LICENSE-APACHE.txt"
chmod 644 "$bundle/Contents/Resources/icon.icns" "$bundle/Contents/Resources/en.ftl" "$bundle/Contents/Resources/ru.ftl" \
    "$bundle/Contents/Resources/LICENSE.txt" "$bundle/Contents/Resources/Mana-LICENSE.txt" \
    "$bundle/Contents/Resources/GPUI-LICENSE-APACHE.txt"
if [ -n "${BUNDLE_ID_SUFFIX:-}" ]; then
    plutil -replace CFBundleIdentifier -string "local.mtga-overlay.$BUNDLE_ID_SUFFIX" "$bundle/Contents/Info.plist"
    plutil -replace CFBundleDisplayName -string "MTGA Overlay $BUNDLE_ID_SUFFIX" "$bundle/Contents/Info.plist"
    plutil -replace CFBundleName -string "MTGA Overlay $BUNDLE_ID_SUFFIX" "$bundle/Contents/Info.plist"
fi
plutil -lint "$bundle/Contents/Info.plist" >/dev/null

# Audit the exact database placed into the bundle before publishing it.
if ! "$target/release/builder" audit "$bundle/Contents/Resources/cards.db"; then
    echo "error: audit failed; bundle not published" >&2
    exit 1
fi

codesign --force --sign "${SIGN_IDENTITY:--}" "$bundle"
codesign --verify --deep --strict "$bundle"

if [ -e "$out" ] || [ -L "$out" ]; then
    echo "error: output appeared during build, refusing to overwrite: $out" >&2
    exit 1
fi
mkdir -p "$(dirname "$out")"
mv "$bundle" "$out"
echo "packaged: $out"
