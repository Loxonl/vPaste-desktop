import AppKit

/// Native windows that show clipboard content share one screen-capture setting.
/// Best effort: ScreenCaptureKit on macOS 15 and later can still record these windows.
@MainActor
enum PanelCapturePrivacy {
  private(set) static var hidden = false
  private static let windows = NSHashTable<NSWindow>.weakObjects()

  /// Applies the current setting now and follows later changes while the window is alive.
  static func follow(_ window: NSWindow) {
    windows.add(window)
    apply(to: window)
  }

  static func setHidden(_ value: Bool) {
    hidden = value
    for window in windows.allObjects { apply(to: window) }
  }

  private static func apply(to window: NSWindow) {
    window.sharingType = hidden ? .none : .readOnly
  }
}

@_cdecl("vpaste_native_set_capture_hidden")
public func vpasteNativeSetCaptureHidden(_ hidden: Bool) {
  MainActor.assumeIsolated { PanelCapturePrivacy.setHidden(hidden) }
}
