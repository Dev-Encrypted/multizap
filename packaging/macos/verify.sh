#!/bin/bash
# Verify the app that users receive inside a release DMG.
#
#   packaging/macos/verify.sh <dmg> [notarized|unsigned]
#
# notarized (the default): the DMG was signed with Developer ID and notarized,
# so Apple's ticket and Gatekeeper's verdict are checked too.
# unsigned: no Apple credentials were set, so the app keeps the ad-hoc
# signature bundle.sh gave it and there is no ticket to check. Gatekeeper
# would reject it, so only the signature's integrity, both architectures and
# the permission metadata are checked.
set -euo pipefail

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    echo "usage: $0 <dmg> [notarized|unsigned]" >&2
    exit 2
fi
dmg="$1"
mode="${2:-notarized}"
case "$mode" in
    notarized | unsigned) ;;
    *)
        echo "unknown mode '$mode': expected notarized or unsigned" >&2
        exit 2
        ;;
esac
temporary="$(mktemp -d)"
mount="$temporary/mount"
mkdir "$mount"
cleanup() {
    hdiutil detach "$mount" >/dev/null 2>&1 || true
    rm -f "$temporary/entitlements.plist"
    rmdir "$mount" "$temporary" 2>/dev/null || true
}
trap cleanup EXIT

if [ "$mode" = notarized ]; then
    xcrun stapler validate "$dmg"
fi
hdiutil attach "$dmg" -readonly -nobrowse -mountpoint "$mount" >/dev/null
app="$mount/MultiZap.app"
codesign --verify --strict --deep "$app"
if [ "$mode" = notarized ]; then
    spctl --assess --type execute --verbose=2 "$app"
fi
lipo "$app/Contents/MacOS/multizap" -verify_arch x86_64 arm64
codesign --display --entitlements - --xml "$app" > "$temporary/entitlements.plist"

python3 - "$app/Contents/Info.plist" "$temporary/entitlements.plist" "$mode" <<'PY'
import plistlib
import sys

with open(sys.argv[1], "rb") as source:
    info = plistlib.load(source)
with open(sys.argv[2], "rb") as source:
    entitlements = plistlib.load(source)
signed = "Developer ID-signed" if sys.argv[3] == "notarized" else "ad-hoc signed"
if not info.get("NSMicrophoneUsageDescription", "").strip():
    sys.exit("The release app is missing its microphone permission description")
if entitlements.get("com.apple.security.device.audio-input") is not True:
    sys.exit(f"The {signed} release app is missing its audio-input entitlement")
if not info.get("NSCameraUsageDescription", "").strip():
    sys.exit("The release app is missing its camera permission description")
if entitlements.get("com.apple.security.device.camera") is not True:
    sys.exit(f"The {signed} release app is missing its camera entitlement")
print(f"Verified microphone and camera permission metadata in the {signed} universal app")
PY
