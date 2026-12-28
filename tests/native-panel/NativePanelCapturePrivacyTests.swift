import AppKit
import XCTest

// Asserts the window property only. Whether a recorder honours it depends on the macOS
// version and the capture API, and needs a physical check.
@MainActor
final class NativePanelCapturePrivacyTests: XCTestCase {
  private func window() -> NSWindow {
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 40, height: 40),
      styleMask: [.borderless], backing: .buffered, defer: true)
    window.isReleasedWhenClosed = false
    return window
  }

  func testFollowedWindowsTakeTheCurrentSettingAndEveryLaterChange() {
    _ = NSApplication.shared
    defer { PanelCapturePrivacy.setHidden(false) }
    PanelCapturePrivacy.setHidden(false)
    let early = window()
    let unrelated = window()
    let unrelatedType = unrelated.sharingType
    PanelCapturePrivacy.follow(early)
    XCTAssertEqual(early.sharingType, .readOnly)

    vpasteNativeSetCaptureHidden(true)
    XCTAssertEqual(early.sharingType, NSWindow.SharingType.none)
    let late = window()
    PanelCapturePrivacy.follow(late)
    XCTAssertEqual(late.sharingType, NSWindow.SharingType.none)
    XCTAssertEqual(unrelated.sharingType, unrelatedType)

    vpasteNativeSetCaptureHidden(false)
    XCTAssertEqual(early.sharingType, .readOnly)
    XCTAssertEqual(late.sharingType, .readOnly)
  }

  func testMainPanelAndPasteQueueFollowTheSettingWhileOpen() throws {
    _ = NSApplication.shared
    defer { PanelCapturePrivacy.setHidden(false) }
    PanelCapturePrivacy.setHidden(true)
    let config = try JSONDecoder().decode(PanelConfiguration.self, from: Data("""
      {"session":1,"sizePreview":false,"language":"English","theme":"light","scale":1,
       "mousePasteMode":"single","hoverPreviewEnabled":false,"tabQuickSelectEnabled":true,
       "panelHeight":302,"horizontalBleed":0,"showDuration":0,"hideDuration":0,
       "showCurve":[],"hideCurve":[],"developerReconfigure":true}
      """.utf8))
    let callbacks = VPastePanelCallbacks(abi_version: 1, request: { _, _ in }, set_key: { _ in })
    let controller = NativePanelController(callbacks: callbacks, config: config)
    defer { controller.dismiss(animated: false) }
    controller.present()
    let panel = try XCTUnwrap(NSApp.windows.first { $0.delegate === controller })
    let queue = NativePasteQueueWindow { _ in }
    defer { queue.hide() }

    XCTAssertEqual(panel.sharingType, NSWindow.SharingType.none)
    XCTAssertEqual(queue.window.sharingType, NSWindow.SharingType.none)
    PanelCapturePrivacy.setHidden(false)
    XCTAssertEqual(panel.sharingType, .readOnly)
    XCTAssertEqual(queue.window.sharingType, .readOnly)
    PanelCapturePrivacy.setHidden(true)
    XCTAssertEqual(panel.sharingType, NSWindow.SharingType.none)
    XCTAssertEqual(queue.window.sharingType, NSWindow.SharingType.none)
  }

  func testSizePreviewPanelStaysVisibleInScreenCapture() throws {
    _ = NSApplication.shared
    defer { PanelCapturePrivacy.setHidden(false) }
    PanelCapturePrivacy.setHidden(true)
    let config = try JSONDecoder().decode(PanelConfiguration.self, from: Data("""
      {"session":2,"sizePreview":true,"language":"English","theme":"light","scale":1,
       "mousePasteMode":"single","hoverPreviewEnabled":false,"tabQuickSelectEnabled":true,
       "panelHeight":302,"horizontalBleed":0,"showDuration":0,"hideDuration":0,
       "showCurve":[],"hideCurve":[],"developerReconfigure":true}
      """.utf8))
    let callbacks = VPastePanelCallbacks(abi_version: 1, request: { _, _ in }, set_key: { _ in })
    let controller = NativePanelController(callbacks: callbacks, config: config)
    defer { controller.dismiss(animated: false) }
    controller.present()
    let previewPanel = try XCTUnwrap(NSApp.windows.first { $0.delegate === controller })

    XCTAssertNotEqual(previewPanel.sharingType, NSWindow.SharingType.none)
    PanelCapturePrivacy.setHidden(false)
    PanelCapturePrivacy.setHidden(true)
    XCTAssertNotEqual(previewPanel.sharingType, NSWindow.SharingType.none)
  }
}
