#!/usr/bin/env bash
# Builds the macOS native panel Swift sources together with tests/native-panel
# into an XCTest bundle and runs it. The tests read repository files by relative
# path, so they run from the repository root.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

out="${NATIVE_PANEL_TEST_DIR:-$root/src-tauri/target/native-panel-tests}"
bundle="$out/VPasteNativeTests.xctest"
rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS" "$out/module-cache"

case "$(uname -m)" in
  arm64) arch=arm64 ;;
  x86_64) arch=x86_64 ;;
  *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac

platform="$(xcrun --sdk macosx --show-sdk-platform-path)/Developer"
sdk="$(xcrun --sdk macosx --show-sdk-path)"
# Same SDK detection and debug define as the Debug build in src-tauri/build.rs.
defines=(-D VPASTE_NATIVE_DEBUG)
if [ -f "$sdk/System/Library/Frameworks/AppKit.framework/Headers/NSGlassEffectView.h" ]; then
  defines+=(-D VPASTE_LIQUID_GLASS_SDK)
fi

xcrun swiftc "${defines[@]}" \
  -swift-version 5 -module-name VPasteNative -parse-as-library \
  -target "$arch-apple-macos11.0" \
  -import-objc-header src-tauri/native-panel/NativePanelBridge.h \
  -module-cache-path "$out/module-cache" \
  -F "$platform/Library/Frameworks" -I "$platform/usr/lib" -L "$platform/usr/lib" \
  -framework XCTest \
  -Xlinker -bundle \
  -Xlinker -rpath -Xlinker "$platform/Library/Frameworks" \
  -Xlinker -rpath -Xlinker "$platform/usr/lib" \
  -o "$bundle/Contents/MacOS/VPasteNativeTests" \
  src-tauri/native-panel/*.swift tests/native-panel/*.swift

cat > "$bundle/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>VPasteNativeTests</string>
  <key>CFBundleIdentifier</key><string>app.vpaste.native-panel-tests</string>
  <key>CFBundlePackageType</key><string>BNDL</string>
</dict>
</plist>
PLIST

xcrun xctest "$bundle"
