#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../.."
work=$(mktemp -d "${TMPDIR:-/tmp}/vpaste-native-xctest.XXXXXX")
trap 'rm -rf -- "$work"' EXIT
bundle="$work/VPasteNativeTests.xctest"
mkdir -p "$bundle/Contents/MacOS"
cat > "$bundle/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>app.vpaste.native-panel-tests</string>
  <key>CFBundleExecutable</key><string>VPasteNativeTests</string>
  <key>CFBundlePackageType</key><string>BNDL</string>
</dict>
</plist>
PLIST

sdk=$(xcrun --sdk macosx --show-sdk-path)
platform=$(xcrun --sdk macosx --show-sdk-platform-path)
frameworks="$platform/Developer/Library/Frameworks"
libraries="$platform/Developer/usr/lib"
swift_flags=(-D VPASTE_NATIVE_DEBUG)
if [[ -f "$sdk/System/Library/Frameworks/AppKit.framework/Headers/NSGlassEffectView.h" ]]; then
  swift_flags+=(-D VPASTE_LIQUID_GLASS_SDK)
fi
xcrun swiftc -swift-version 5 -parse-as-library -module-name VPasteNativeTests \
  -target "$(uname -m)-apple-macos11.0" -sdk "$sdk" "${swift_flags[@]}" \
  -F "$frameworks" -I "$libraries" -L "$libraries" \
  -Xlinker -rpath -Xlinker "$frameworks" -Xlinker -rpath -Xlinker "$libraries" \
  -import-objc-header src-tauri/native-panel/NativePanelBridge.h -Xlinker -bundle \
  -o "$bundle/Contents/MacOS/VPasteNativeTests" \
  src-tauri/native-panel/*.swift tests/native-panel/*Tests.swift

xcrun xctest "$bundle" 2>&1 | tee "$work/results.log"
grep -Eq 'Executed [1-9][0-9]* tests?,' "$work/results.log"
