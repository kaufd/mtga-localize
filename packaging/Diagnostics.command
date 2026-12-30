#!/bin/bash
set -euo pipefail
umask 077

here="$(cd -- "$(dirname -- "$0")" && pwd)"
exe=""
for app in "$here/MTGA Overlay.app" "$here"/*.app; do
    if [ -x "$app/Contents/MacOS/overlay" ]; then
        exe="$app/Contents/MacOS/overlay"
        break
    fi
done
if [ -z "$exe" ]; then
    echo "overlay not found in: $here" >&2
    exit 1
fi

tmp="$(mktemp "$here/diag-XXXXXXXX")"
out="$tmp.txt"
mv "$tmp" "$out"
printf 'diag launcher start\n' >"$out"

status=0
MTGA_OVERLAY_METRICS=1 "$exe" 2>&1 >/dev/null | {
    while IFS= read -r line || [ -n "$line" ]; do
        if [[ "$line" =~ ^diag\ screen\ ms:\ (still\ [0-9]+\ capture\ [0-9]+\ read|shown)\ [0-9]+$ ]]; then
            printf '%s\n' "$line" >>"$out"
            continue
        fi
        case "$line" in
            "diag fan ready" | "diag fan: closed" | "diag fan: open" | "diag fan: folded" | \
            "diag fan: mulligan without fan" | "diag fan text: ready" | "diag fan text: cleared" | \
            "diag window: missing" | "diag window: not display" | "diag window: changed while held" | \
            "diag press: toggle" | "diag press: presses" | "diag press: focus" | \
            "diag press: window" | "diag press: before off" | "diag press: before pressed" | \
            "diag press: off" | "diag press: short" | "diag press: closed" | \
            "diag press: sample" | \
            "diag count: late" | "diag count: missing" | \
            "diag screen: found" | "diag screen: silent" | "diag screen: no window" | \
            "diag screen: capture failed" | "diag screen: no permission" | \
            "diag screen: first read" | \
            "diag screen path: crop" | "diag screen path: crop 2" | "diag screen path: full" | \
            "diag choice bound" | "diag choice dropped: state" | "diag choice dropped: same card" | \
            "diag choice dropped: other card" | "diag choice dropped: click" | \
            "diag choice missed: hover after click" | "diag choice missed: empty hover first")
                printf '%s\n' "$line" >>"$out"
                ;;
        esac
    done
} || status=$?

printf 'diag launcher exit: %s\n' "$status" >>"$out"
exit "$status"
