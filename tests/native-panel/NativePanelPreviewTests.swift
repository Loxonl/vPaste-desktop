import AppKit
import XCTest

@MainActor
final class NativePanelPreviewTests: XCTestCase {
  private let image = PanelPreviewItem(hash: "image", itemType: "Image")

  func testHoverHonorsConfigurationAndUsesExistingDelays() {
    var requests: [(String, [String: Any])] = []
    var scheduled: [(TimeInterval, DispatchWorkItem)] = []
    let preview = PanelPreviewDriver(hoverEnabled: false,
      send: { requests.append(($0, $1)) }, schedule: { scheduled.append(($0, $1)) })
    preview.enter(image)
    XCTAssertTrue(scheduled.isEmpty)
    preview.hoverEnabled = true
    preview.enter(image)
    XCTAssertEqual(scheduled.first?.0, 0.5)
    scheduled[0].1.perform()
    XCTAssertEqual(requests.last?.0, "preview")
    XCTAssertEqual(requests.last?.1["mode"] as? String, "hover")
    preview.leave(image)
    XCTAssertEqual(scheduled.last?.0, 0.25)
    preview.pointerInPreview(true)
    scheduled.last?.1.perform()
    XCTAssertEqual(requests.last?.0, "preview")
    preview.pointerInPreview(false)
    scheduled.last?.1.perform()
    XCTAssertEqual(requests.last?.0, "hover-dismiss")
    preview.close()
  }

  func testApplicationActivationAndDeactivationAreForwardedOnlyWhilePanelLives() {
    let center = NotificationCenter()
    var activation: [Bool] = []
    let observer = PanelApplicationFocus(center: center) { activation.append($0) }
    center.post(name: NSApplication.didResignActiveNotification, object: nil)
    center.post(name: NSApplication.didBecomeActiveNotification, object: nil)
    XCTAssertEqual(activation, [false, true])
    observer.close()
    center.post(name: NSApplication.didResignActiveNotification, object: nil)
    XCTAssertEqual(activation, [false, true], "Closing the panel must remove application observers")
  }

  func testSpaceTogglesOnlyPreviewAndSelectionKeepsDirection() {
    var requests: [(String, [String: Any])] = []
    let preview = PanelPreviewDriver(hoverEnabled: true, send: { requests.append(($0, $1)) })
    preview.toggle(image)
    XCTAssertEqual(requests.last?.0, "preview-toggle")
    XCTAssertEqual(requests.last?.1["hash"] as? String, "image")
    preview.selection(image, direction: -1)
    XCTAssertEqual(requests.last?.1["mode"] as? String, "selection")
    XCTAssertEqual(requests.last?.1["navigationDirection"] as? Int, -1)
    XCTAssertFalse(requests.contains { $0.0 == "close" })
    preview.close()
  }

  func testLeavingBeforeDelayAndClosingCancelLateHoverRequests() {
    var requests: [String] = []
    var scheduled: [DispatchWorkItem] = []
    let preview = PanelPreviewDriver(hoverEnabled: true,
      send: { op, _ in requests.append(op) }, schedule: { _, work in scheduled.append(work) })
    preview.enter(image)
    let old = scheduled[0]
    preview.leave(image)
    old.perform()
    XCTAssertFalse(requests.contains("preview"))
    preview.enter(image)
    let pending = scheduled.last!
    preview.close()
    pending.perform()
    XCTAssertFalse(requests.contains("preview"))
  }

  func testUnsupportedHoverDoesNotOpenButManualPreviewStillWorks() {
    var requests: [String] = []
    let preview = PanelPreviewDriver(hoverEnabled: true, send: { op, _ in requests.append(op) })
    let file = PanelPreviewItem(hash: "file", itemType: "File")
    preview.enter(file)
    XCTAssertTrue(requests.isEmpty)
    preview.open(file)
    XCTAssertEqual(requests.last, "preview")
    preview.close()
  }

  func testEmptyAssetMediaPlaceholderHidesTextScrollAndNeverLeaksInternalPath() {
    _ = NSApplication.shared
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    defer { view.releaseContent() }
    let secretPath = "/Users/test/Library/Application Support/vPaste/data/internal-secret-hash"
    let limitedImage = PanelCard(
      hash: "limited-image", itemType: "Image", text: secretPath, source: "Preview",
      sourceIcon: "", remote: false, time: 0, color: "", favorite: false, tags: [],
      assetPath: "", animationPath: "", dimensions: "4096 × 4096", mediaWidth: 4096,
      mediaHeight: 4096, displayTitle: "", displaySubtitle: "", displaySymbol: "",
      fileFormat: "", isGif: true, rich: [], exportImage: true,
      previewLimited: true, sourceBytes: 34_603_008)

    view.configure(limitedImage, placeholder: "", media: PanelMedia(), scale: 1,
      query: "", selected: false)
    view.needsLayout = true
    view.layoutSubtreeIfNeeded()
    XCTAssertTrue(view.cardTextScrollHidden)
    XCTAssertFalse(view.cardKindIconHidden)
    XCTAssertFalse(view.cardDetailTitleHidden)
    XCTAssertFalse(view.cardDetailSubtitleHidden)
    XCTAssertFalse(view.cardDetailTitleText.contains(secretPath))
    XCTAssertFalse(view.cardDetailSubtitleText.contains(secretPath))
    XCTAssertTrue(view.cardDetailSubtitleText.contains("4096 × 4096"))
    XCTAssertTrue(view.cardDetailSubtitleText.contains("Reduced preview"))
    let imageAccessibility = view.accessibilityLabel() ?? ""
    XCTAssertFalse(imageAccessibility.contains(secretPath))
    XCTAssertTrue(imageAccessibility.contains("Reduced preview"))

    let limitedFile = PanelCard(
      hash: "limited-file", itemType: "File", text: "/Users/test/Downloads/huge-animation.gif",
      source: "Finder", sourceIcon: "", remote: false, time: 0, color: "", favorite: false,
      tags: [], assetPath: "", animationPath: "", dimensions: "3840 × 2160", mediaWidth: 3840,
      mediaHeight: 2160, displayTitle: "huge-animation.gif",
      displaySubtitle: "/Users/test/Downloads/huge-animation.gif", displaySymbol: "doc.fill",
      fileFormat: "GIF", isGif: true, rich: [], exportImage: true,
      previewLimited: true, sourceBytes: 36_700_160)

    view.configure(limitedFile, placeholder: "", media: PanelMedia(), scale: 1,
      query: "", selected: false)
    view.needsLayout = true
    view.layoutSubtreeIfNeeded()
    XCTAssertTrue(view.cardTextScrollHidden)
    XCTAssertFalse(view.cardKindIconHidden)
    XCTAssertEqual(view.cardDetailTitleText, "huge-animation.gif")
    XCTAssertFalse(view.cardDetailSubtitleText.contains("/Users/test/Downloads"))
    XCTAssertTrue(view.cardDetailSubtitleText.contains("Reduced preview"))
    let fileAccessibility = view.accessibilityLabel() ?? ""
    XCTAssertFalse(fileAccessibility.contains("/Users/test/Downloads"))
    XCTAssertTrue(fileAccessibility.contains("huge-animation.gif"))
  }

  func testUnselectedImageDecodeFailureFallsBackToPlaceholderWithoutLeakingPath() {
    _ = NSApplication.shared
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    defer { view.releaseContent() }
    let missingPath = NSTemporaryDirectory() + "vpaste-missing-\(UUID().uuidString).png"
    let card = PanelCard(
      hash: "missing-image-asset", itemType: "Image", text: missingPath, source: "Preview",
      sourceIcon: "", remote: false, time: 0, color: "", favorite: false, tags: [],
      assetPath: missingPath, animationPath: "", dimensions: "", mediaWidth: 0,
      mediaHeight: 0, displayTitle: "", displaySubtitle: "", displaySymbol: "",
      fileFormat: "", isGif: false, rich: [], exportImage: true,
      previewLimited: false, sourceBytes: 0)

    view.configure(card, placeholder: "", media: PanelMedia(), scale: 1,
      query: "", selected: false)
    let deadline = Date(timeIntervalSinceNow: 2.0)
    while view.cardDetailSubtitleHidden && Date() < deadline {
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
    }
    view.layoutSubtreeIfNeeded()
    XCTAssertTrue(view.cardImageHidden)
    XCTAssertTrue(view.cardTextScrollHidden)
    XCTAssertFalse(view.cardKindIconHidden)
    XCTAssertFalse(view.cardDetailTitleHidden)
    XCTAssertFalse(view.cardDetailSubtitleHidden)
    XCTAssertTrue(view.cardDetailSubtitleText.contains("Preview unavailable"))
    XCTAssertFalse(view.cardDetailTitleText.contains(missingPath))
    XCTAssertFalse(view.cardDetailSubtitleText.contains(missingPath))
    let accessibility = view.accessibilityLabel() ?? ""
    XCTAssertFalse(accessibility.contains(missingPath))
    XCTAssertTrue(accessibility.contains("Preview unavailable"))
  }
}
