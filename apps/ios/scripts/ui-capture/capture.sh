#!/bin/bash
# UI capture for design review: drives the real keyboard and the app into each state on one
# simulator at a time, in light and dark, and writes the shots plus the keyboard's geometry log.
#
#   scripts/ui-capture/capture.sh <out-dir> [device-type ...]
#
# Device types default to the audit's three widths. Environment:
#   RUNTIME       simulator runtime id (default: the newest installed iOS)
#   APPEARANCES   "light dark" (default)
#   TESTS         "keyboard safari app" (default); "alternates" probes what Apple's keys offer when held;
#                 "returnkeys" shoots Apple's return key for every return key type;
#                 "emoji" shoots the emoji panel's states, logs its footprint and types "pizza" for 🍕;
#                 "appleemoji" shoots Apple's emoji keyboard: browsing, a category, skin tones, search;
#                 "tryout" steps through Settings › Keyboard › Try the keyboard
#   CAPTURE_HOSTS, CAPTURE_ORIENTATIONS, CAPTURE_STATES, CAPTURE_SCREENS  passed through to the tests
#   CAPTURE_APPLE=0       skip the Apple keyboard reference shots
#   SKIP_ENABLE=1         the keyboard is already added with Full Access
#   CAPTURE_TOP_INSET=17  give the keyboard the top safe-area inset iOS 27 gives it on a device
#   SKIP_BUILD=1  reuse the last build in <out-dir>/build
#
# A failed test run doesn't stop the matrix, but the script exits non-zero at the end.
set -euo pipefail

here="$(cd "$(dirname "$0")/../.." && pwd)"
out="$(mkdir -p "$1" && cd "$1" && pwd)"
shift
devices=("$@")
[ ${#devices[@]} -eq 0 ] && devices=("iPhone SE (3rd generation)" "iPhone 17 Pro" "iPhone 17 Pro Max")
appearances=(${APPEARANCES:-light dark})
tests=(${TESTS:-keyboard safari app})
runtime="${RUNTIME:-$(xcrun simctl list runtimes -j | python3 -c 'import json,sys; r=[x for x in json.load(sys.stdin)["runtimes"] if x["platform"]=="iOS" and x["isAvailable"]]; print(sorted(r,key=lambda x:[int(p) for p in x["version"].split(".")])[-1]["identifier"])')}"
build="$out/build"
shots="$out/shots"
logs="$out/logs"
mkdir -p "$build" "$shots" "$logs"

if [ "${SKIP_BUILD:-0}" != 1 ]; then
  (cd "$here" && xcodegen generate >/dev/null)
  xcodebuild build-for-testing -project "$here/YapStack.xcodeproj" -scheme YapUICapture \
    -destination 'generic/platform=iOS Simulator' -derivedDataPath "$build/dd" \
    ARCHS=arm64 ONLY_ACTIVE_ARCH=NO >"$build/build.log" 2>&1 || { tail -30 "$build/build.log"; exit 1; }
fi
products="$build/dd/Build/Products/Debug-iphonesimulator"
xctestrun="$(ls -t "$build"/dd/Build/Products/*.xctestrun | head -1)"
failed=0

slug() { echo "$1" | tr -cd '[:alnum:]' ; }

for type in "${devices[@]}"; do
  name="YapCapture $(slug "$type") $(basename "$runtime")"
  udid="$(xcrun simctl list devices -j | python3 -c "import json,sys; n=sys.argv[1]; print(next((d['udid'] for r in json.load(sys.stdin)['devices'].values() for d in r if d['name']==n), ''))" "$name")"
  [ -z "$udid" ] && udid="$(xcrun simctl create "$name" "$type" "$runtime")"
  label="$(slug "$type")"
  echo "== $type ($udid)"
  xcrun simctl boot "$udid" 2>/dev/null || true
  trap 'xcrun simctl shutdown "$udid" >/dev/null 2>&1 || true' EXIT
  trap 'exit 130' INT TERM
  xcrun simctl bootstatus "$udid" -b >/dev/null
  xcrun simctl status_bar "$udid" override --time 9:41 --batteryState charged --batteryLevel 100 --cellularBars 4 --wifiBars 3
  xcrun simctl install "$udid" "$products/YapStack.app"
  xcrun simctl install "$udid" "$products/YapCaptureHost.app"
  xcrun simctl privacy "$udid" grant microphone dev.yapstack.app >/dev/null 2>&1 || true

  run() {
    local only="$1" appearance="$2"
    TEST_RUNNER_CAPTURE_DIR="$shots" TEST_RUNNER_CAPTURE_DEVICE="$label" TEST_RUNNER_CAPTURE_APPEARANCE="$appearance" \
    TEST_RUNNER_CAPTURE_HOSTS="${CAPTURE_HOSTS:-}" TEST_RUNNER_CAPTURE_ORIENTATIONS="${CAPTURE_ORIENTATIONS:-}" \
    TEST_RUNNER_CAPTURE_STATES="${CAPTURE_STATES:-}" TEST_RUNNER_CAPTURE_SCREENS="${CAPTURE_SCREENS:-}" TEST_RUNNER_CAPTURE_TOP_INSET="${CAPTURE_TOP_INSET:-}" TEST_RUNNER_CAPTURE_APPLE="${CAPTURE_APPLE:-}" \
    xcodebuild test-without-building -xctestrun "$xctestrun" -destination "id=$udid" \
      -only-testing:"$only" -resultBundlePath "$logs/$(slug "$only")-$label-$appearance-$(date +%s).xcresult" \
      >"$logs/$(slug "$only")-$label-$appearance.log" 2>&1 \
      || { failed=1; echo "   $only reported failures; see $logs/$(slug "$only")-$label-$appearance.log"; }
  }

  [ "${SKIP_ENABLE:-0}" = 1 ] || run YapUICaptureTests/KeyboardCaptureTests/testEnableKeyboard light
  for appearance in "${appearances[@]}"; do
    xcrun simctl ui "$udid" appearance "$appearance"
    since="$(date '+%Y-%m-%d %H:%M:%S')"
    for t in "${tests[@]}"; do
      case "$t" in
        keyboard) run YapUICaptureTests/KeyboardCaptureTests/testCaptureKeyboard "$appearance" ;;
        safari) run YapUICaptureTests/KeyboardCaptureTests/testCaptureSafari "$appearance" ;;
        alternates) run YapUICaptureTests/KeyboardCaptureTests/testProbeAppleAlternates "$appearance" ;;
        tryout) run YapUICaptureTests/KeyboardCaptureTests/testCaptureTryout "$appearance" ;;
        returnkeys) run YapUICaptureTests/KeyboardCaptureTests/testCaptureAppleReturnKeys "$appearance" ;;
        emoji) run YapUICaptureTests/KeyboardCaptureTests/testCaptureEmoji "$appearance" ;;
        appleemoji) run YapUICaptureTests/KeyboardCaptureTests/testCaptureAppleEmoji "$appearance" ;;
        app) run YapUICaptureTests/AppCaptureTests/testCaptureAppScreens "$appearance" ;;
      esac
    done
    # Appended, so a narrower rerun never clobbers an earlier pass's geometry.
    xcrun simctl spawn "$udid" log show --style compact --start "$since" \
      --predicate 'subsystem == "dev.yapstack.harness"' >>"$logs/geometry-$label-$appearance.log" 2>/dev/null || true
  done
  xcrun simctl shutdown "$udid"
  trap - EXIT INT TERM
done
echo "Shots: $shots"
if [ "$failed" = 1 ]; then
  echo "Some test runs failed; see $logs" >&2
  exit 1
fi
