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

  func testPreviewTierLevel1StillHintAndLevel2DegradePlaceholderWithoutPathLeak() {
    _ = NSApplication.shared
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    defer { view.releaseContent() }

    // Level 1（staticPosterOnly）：在尺寸胶囊追加 Still preview，且绝不允许自动播放。
    let level1Gif = PanelCard(
      hash: "level1-static-poster", itemType: "Image", text: "", source: "Safari",
      sourceIcon: "", remote: false, time: 0, color: "", favorite: false, tags: [],
      assetPath: "/tmp/nonexistent-poster-placeholder.png", animationPath: "",
      dimensions: "1920 × 1080", mediaWidth: 1920, mediaHeight: 1080,
      displayTitle: "", displaySubtitle: "", displaySymbol: "", fileFormat: "GIF",
      isGif: true, rich: [], exportImage: true,
      previewTier: "staticPosterOnly", degradeReason: "tooManyFrames", frameCount: 201,
      previewLimited: false, sourceBytes: 8_388_608)
    XCTAssertTrue(level1Gif.isStaticPosterOnly)
    XCTAssertFalse(level1Gif.allowsGifAutoPlay)

    view.configure(level1Gif, placeholder: "", media: PanelMedia(), scale: 1,
      query: "", selected: true)
    view.needsLayout = true
    view.layoutSubtreeIfNeeded()
    XCTAssertFalse(view.cardDimensionsHidden)
    XCTAssertTrue(view.cardDimensionsText.contains("1920 × 1080"))
    XCTAssertTrue(view.cardDimensionsText.contains("Still preview"))

    // Level 2（metadataPlaceholderOnly）：展示 13 字节头读出的宽高、GIF、体积与原因，零路径泄漏。
    let secretFilePath = "/Users/demo/Private/oversized-animation.gif"
    let level2Gif = PanelCard(
      hash: "level2-huge-gif", itemType: "File", text: secretFilePath, source: "Finder",
      sourceIcon: "", remote: false, time: 0, color: "", favorite: false, tags: [],
      assetPath: "", animationPath: "", dimensions: "2560 × 1440", mediaWidth: 2560,
      mediaHeight: 1440, displayTitle: "oversized-animation.gif",
      displaySubtitle: secretFilePath, displaySymbol: "doc.fill", fileFormat: "GIF",
      isGif: false, rich: [], exportImage: true,
      previewTier: "metadataPlaceholderOnly", degradeReason: "fileTooLarge", frameCount: 0,
      previewLimited: true, sourceBytes: 34_603_008)
    XCTAssertTrue(level2Gif.isPreviewLimited)
    XCTAssertFalse(level2Gif.allowsGifAutoPlay)

    view.configure(level2Gif, placeholder: "", media: PanelMedia(), scale: 1,
      query: "", selected: false)
    view.needsLayout = true
    view.layoutSubtreeIfNeeded()
    XCTAssertTrue(view.cardTextScrollHidden)
    XCTAssertFalse(view.cardKindIconHidden)
    XCTAssertEqual(view.cardDetailTitleText, "oversized-animation.gif")
    XCTAssertTrue(view.cardDetailSubtitleText.contains("GIF"))
    XCTAssertTrue(view.cardDetailSubtitleText.contains("2560 × 1440"))
    XCTAssertTrue(view.cardDetailSubtitleText.contains("33 MB"))
    XCTAssertTrue(view.cardDetailSubtitleText.contains("Reduced preview"))
    XCTAssertTrue(view.cardDetailSubtitleText.contains("File too large"))
    XCTAssertFalse(view.cardDetailSubtitleText.contains("/Users/demo/Private"))
    let accessibility = view.accessibilityLabel() ?? ""
    XCTAssertFalse(accessibility.contains("/Users/demo/Private"))
    XCTAssertTrue(accessibility.contains("File too large"))

    // 防御校验：1) 缺 previewTier 默认保守拒绝播放；2) 即使脏数据残留旧 assetPath，L2 也必须最先拦截进入占位绝不加载旧图。
    let missingTierGif = PanelCard(
      hash: "missing-tier-gif", itemType: "Image", text: "", source: "Safari",
      sourceIcon: "", remote: false, time: 0, color: "", favorite: false, tags: [],
      assetPath: "/tmp/poster.png", animationPath: "/tmp/anim.gif",
      dimensions: "100 × 100", mediaWidth: 100, mediaHeight: 100,
      displayTitle: "", displaySubtitle: "", displaySymbol: "", fileFormat: "GIF",
      isGif: true, rich: [], exportImage: true,
      previewTier: nil, degradeReason: nil, frameCount: nil,
      previewLimited: false, sourceBytes: 1024)
    XCTAssertFalse(missingTierGif.allowsGifAutoPlay)

    let staleAssetL2 = PanelCard(
      hash: "stale-asset-l2", itemType: "Image", text: "", source: "Safari",
      sourceIcon: "", remote: false, time: 0, color: "", favorite: false, tags: [],
      assetPath: "/tmp/stale-old-poster.png", animationPath: "",
      dimensions: "4096 × 4096", mediaWidth: 4096, mediaHeight: 4096,
      displayTitle: "", displaySubtitle: "", displaySymbol: "", fileFormat: "GIF",
      isGif: false, rich: [], exportImage: true,
      previewTier: "metadataPlaceholderOnly", degradeReason: "resolutionTooLarge", frameCount: 0,
      previewLimited: true, sourceBytes: 2048)
    view.configure(staleAssetL2, placeholder: "", media: PanelMedia(), scale: 1,
      query: "", selected: false)
    view.needsLayout = true
    view.layoutSubtreeIfNeeded()
    XCTAssertTrue(view.cardImageHidden)
    XCTAssertFalse(view.cardKindIconHidden)
    XCTAssertTrue(view.cardDetailSubtitleText.contains("GIF"))
    XCTAssertTrue(view.cardDetailSubtitleText.contains("4096 × 4096"))
    XCTAssertTrue(view.cardDetailSubtitleText.contains("Resolution too large"))
  }
}
