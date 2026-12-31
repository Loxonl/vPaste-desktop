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

  private func writeTemporaryPng(name: String, color: NSColor = .red) throws -> URL {
    let url = URL(fileURLWithPath: NSTemporaryDirectory())
      .appendingPathComponent("vpaste-pr3-\(name)-\(UUID().uuidString).png")
    let rep = NSBitmapImageRep(
      bitmapDataPlanes: nil, pixelsWide: 8, pixelsHigh: 8, bitsPerSample: 8, samplesPerPixel: 4,
      hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    rep.setColor(color, atX: 0, y: 0)
    try rep.representation(using: .png, properties: [:])!.write(to: url)
    return url
  }

  private func makeGifCard(
    hash: String,
    assetPath: String,
    animationPath: String
  ) -> PanelCard {
    PanelCard(
      hash: hash, itemType: "Image", text: "", source: "Safari", sourceIcon: "",
      remote: false, time: 0, color: "", favorite: false, tags: [], assetPath: assetPath,
      animationPath: animationPath, dimensions: "8 × 8", mediaWidth: 8, mediaHeight: 8,
      displayTitle: "", displaySubtitle: "", displaySymbol: "", fileFormat: "GIF", isGif: true,
      rich: [], exportImage: true, previewTier: "autoPlayOnFocus", degradeReason: "none",
      frameCount: 2, previewLimited: false, sourceBytes: 256)
  }

  func testGifCoordinatorEnforcesSingleActive140msDebounceAndStopRestoresPoster() throws {
    _ = NSApplication.shared
    let posterA = try writeTemporaryPng(name: "poster-a", color: .red)
    let posterB = try writeTemporaryPng(name: "poster-b", color: .blue)
    defer {
      try? FileManager.default.removeItem(at: posterA)
      try? FileManager.default.removeItem(at: posterB)
    }

    var scheduled: [(TimeInterval, DispatchWorkItem)] = []
    var startedPaths: [String] = []
    var latestFrameEmitter: ((@MainActor (NSImage) -> Void))?
    var stopCount = 0

    let coordinator = PanelGifCoordinator(
      schedule: { delay, work in scheduled.append((delay, work)) },
      startPlayback: { path, _, update, _ in
        startedPaths.append(path)
        latestFrameEmitter = update
      },
      stopPlayback: {
        stopCount += 1
        latestFrameEmitter = nil
      })

    let viewA = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    let viewB = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    defer {
      coordinator.stop(bumpEpoch: true)
      viewA.releaseContent()
      viewB.releaseContent()
    }

    // 真实有效临时 PNG 作 assetPath，避免空 assetPath 被 showsMediaPlaceholder 拒播。
    let cardA = makeGifCard(hash: "gif-a", assetPath: posterA.path, animationPath: "/tmp/a.gif")
    let cardB = makeGifCard(hash: "gif-b", assetPath: posterB.path, animationPath: "/tmp/b.gif")

    viewA.configure(cardA, placeholder: "", media: PanelMedia(), scale: 1, query: "", selected: true)
    viewB.configure(cardB, placeholder: "", media: PanelMedia(), scale: 1, query: "", selected: false)

    // 1. 切入 A：安排 140ms 防抖且尚未启动播放。
    coordinator.update(
      target: PanelGifCoordinator.Target(hash: "gif-a", path: "/tmp/a.gif", pixels: 480),
      view: viewA, allowed: true)
    XCTAssertEqual(scheduled.last?.0, 0.14)
    XCTAssertTrue(coordinator.isPendingDebounce)
    XCTAssertEqual(coordinator.playingCount, 0)

    // 2. 140ms 前切到 B：A 的旧防抖失效，最终仅 B 启动加载（单活跃硬顶 <= 1）。
    let oldWorkA = scheduled.last!.1
    coordinator.update(
      target: PanelGifCoordinator.Target(hash: "gif-b", path: "/tmp/b.gif", pixels: 480),
      view: viewB, allowed: true)
    oldWorkA.perform()
    XCTAssertTrue(startedPaths.isEmpty, "被抢占的旧 140ms 防抖回调绝不可复活播放 A")

    scheduled.last!.1.perform()
    XCTAssertEqual(startedPaths, ["/tmp/b.gif"])
    // 首帧未真正到达主线程前，绝不可提前置为 isPlayingGif == true。
    XCTAssertTrue(coordinator.isLoading)
    XCTAssertFalse(viewB.isPlayingGif)
    XCTAssertEqual(coordinator.playingCount, 0)

    // 3. 首帧送达后切入播放中态；随后模拟失焦/队列多选/dismiss/reduceMotion 阻断：0ms 立即停播并还原静态底图。
    let animFrame = NSImage(size: NSSize(width: 64, height: 64))
    latestFrameEmitter?(animFrame)
    XCTAssertEqual(coordinator.playingCount, 1)
    XCTAssertEqual(coordinator.activeHash, "gif-b")
    XCTAssertTrue(viewB.isPlayingGif)
    XCTAssertFalse(viewA.isPlayingGif)
    XCTAssertTrue(viewB.cardDisplayedImage === animFrame)

    let stopsBefore = stopCount
    coordinator.update(
      target: PanelGifCoordinator.Target(hash: "gif-b", path: "/tmp/b.gif", pixels: 480),
      view: viewB, allowed: false)
    XCTAssertEqual(coordinator.playingCount, 0)
    XCTAssertFalse(viewB.isPlayingGif)
    XCTAssertGreaterThan(stopCount, stopsBefore)
    // 即使静态 PNG 尚在排队未回包，停播后也必须保留非空后备首帧，绝不可置 nil 变白卡！
    XCTAssertNotNil(viewB.cardDisplayedImage, "动画首帧先到、静帧排队中失焦时绝不可白卡（nil）")
    XCTAssertTrue(
      viewB.cardDisplayedImage === (viewB.cardPosterImage ?? viewB.cardFallbackPosterImage))

    // 等待静态 PNG 异步回包完成后，静帧自动替换后备帧并清空 fallbackGifPoster。
    let deadline = Date(timeIntervalSinceNow: 2.0)
    while viewB.cardPosterImage == nil && Date() < deadline {
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
    }
    XCTAssertNotNil(viewB.cardPosterImage)
    XCTAssertNil(viewB.cardFallbackPosterImage)
    XCTAssertTrue(viewB.cardDisplayedImage === viewB.cardPosterImage)
  }

  func testLateStaticPosterLoadNeverOverwritesPlayingGifAndStopRestoresPoster() throws {
    _ = NSApplication.shared
    let tempUrl = try writeTemporaryPng(name: "late-poster", color: .red)
    defer { try? FileManager.default.removeItem(at: tempUrl) }

    var scheduled: [(TimeInterval, DispatchWorkItem)] = []
    var frameEmitter: ((@MainActor (NSImage) -> Void))?
    let coordinator = PanelGifCoordinator(
      schedule: { delay, work in scheduled.append((delay, work)) },
      startPlayback: { _, _, update, _ in frameEmitter = update },
      stopPlayback: { frameEmitter = nil })

    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    defer {
      coordinator.stop(bumpEpoch: true)
      view.releaseContent()
    }
    let card = makeGifCard(hash: "late-poster-gif", assetPath: tempUrl.path, animationPath: "/tmp/late.gif")

    // 先 configure 发起异步静态海报解码，随即在静态海报回包前进入动图播放并渲染动图帧。
    view.configure(card, placeholder: "", media: PanelMedia(), scale: 1, query: "", selected: true)
    coordinator.update(
      target: PanelGifCoordinator.Target(hash: card.hash, path: card.animationPath, pixels: 480),
      view: view, allowed: true)
    scheduled.last!.1.perform()
    let playingFrame = NSImage(size: NSSize(width: 8, height: 8))
    frameEmitter?(playingFrame)
    XCTAssertTrue(view.isPlayingGif)
    XCTAssertTrue(view.cardDisplayedImage === playingFrame)

    // 等待静态 PanelMedia.load 异步回包完成：绝不覆盖正在播放的动图帧，但会缓存在 cardPosterImage 中。
    let deadline = Date(timeIntervalSinceNow: 2.0)
    while view.cardPosterImage == nil && Date() < deadline {
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
    }
    XCTAssertNotNil(view.cardPosterImage)
    XCTAssertTrue(view.cardDisplayedImage === playingFrame, "静态回包晚到绝不可覆盖正在播放的动图帧")

    // 停播后 0ms 同步将展示图像还原为缓存的静态首帧 posterImage。
    coordinator.stop(bumpEpoch: true)
    XCTAssertFalse(view.isPlayingGif)
    XCTAssertTrue(view.cardDisplayedImage === view.cardPosterImage)
  }

  func testMissingAnimationCopyDoesNotCauseWhiteCardWhenStaticPosterArrivesLate() throws {
    _ = NSApplication.shared
    let posterUrl = try writeTemporaryPng(name: "delayed-poster", color: .green)
    let missingAnimPath = URL(fileURLWithPath: NSTemporaryDirectory())
      .appendingPathComponent("vpaste-pr3-missing-\(UUID().uuidString).gif").path
    defer { try? FileManager.default.removeItem(at: posterUrl) }

    var scheduled: [(TimeInterval, DispatchWorkItem)] = []
    let coordinator = PanelGifCoordinator(
      schedule: { delay, work in scheduled.append((delay, work)) })

    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    defer {
      coordinator.stop(bumpEpoch: true)
      view.releaseContent()
    }
    let card = makeGifCard(
      hash: "missing-anim-copy", assetPath: posterUrl.path, animationPath: missingAnimPath)

    // 启动静帧解码的同时立即触发 140ms 动图开源（指向已缺失副本），验证失败后不白卡且静帧正常上屏。
    view.configure(card, placeholder: "", media: PanelMedia(), scale: 1, query: "", selected: true)
    coordinator.update(
      target: PanelGifCoordinator.Target(hash: card.hash, path: missingAnimPath, pixels: 480),
      view: view, allowed: true)
    scheduled.last!.1.perform()

    let deadline = Date(timeIntervalSinceNow: 2.0)
    while (coordinator.activeHash != nil || view.cardDisplayedImage == nil) && Date() < deadline {
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
    }
    XCTAssertNil(coordinator.activeHash, "缺失动图副本必须通过 onFailure 退出协调器等待态")
    XCTAssertFalse(view.isPlayingGif)
    XCTAssertNotNil(view.cardPosterImage)
    XCTAssertTrue(view.cardDisplayedImage === view.cardPosterImage, "延迟到达的静态海报必须正常上屏，绝不可白卡")
  }

  func testLateStaticPosterFailureNeverClearsPlayingGifFrame() {
    _ = NSApplication.shared
    let brokenPosterPath = URL(fileURLWithPath: NSTemporaryDirectory())
      .appendingPathComponent("vpaste-pr3-broken-poster-\(UUID().uuidString).png").path

    var scheduled: [(TimeInterval, DispatchWorkItem)] = []
    var frameEmitter: ((@MainActor (NSImage) -> Void))?
    let coordinator = PanelGifCoordinator(
      schedule: { delay, work in scheduled.append((delay, work)) },
      startPlayback: { _, _, update, _ in frameEmitter = update },
      stopPlayback: { frameEmitter = nil })

    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    defer {
      coordinator.stop(bumpEpoch: true)
      view.releaseContent()
    }
    let card = makeGifCard(
      hash: "broken-poster-playing-gif", assetPath: brokenPosterPath, animationPath: "/tmp/valid.gif")

    // 先挂入不存在的静帧路径触发异步静帧失败，但首帧动图先送达并开始播放。
    view.configure(card, placeholder: "", media: PanelMedia(), scale: 1, query: "", selected: true)
    coordinator.update(
      target: PanelGifCoordinator.Target(hash: card.hash, path: card.animationPath, pixels: 480),
      view: view, allowed: true)
    scheduled.last!.1.perform()
    let playingFrame = NSImage(size: NSSize(width: 8, height: 8))
    frameEmitter?(playingFrame)
    XCTAssertTrue(view.isPlayingGif)
    XCTAssertTrue(view.cardDisplayedImage === playingFrame)

    // 给后台 PanelMedia.load 失败回包足够时间回到主线程：绝不可清空正在播放的有效动图帧。
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.25))
    XCTAssertTrue(view.isPlayingGif)
    XCTAssertFalse(view.cardImageHidden)
    XCTAssertTrue(view.cardDisplayedImage === playingFrame, "迟到的静态海报失败回调绝不可清空正在播放的动图帧")

    // 停播后静帧既然已失败，才切入原生失败占位视图。
    coordinator.stop(bumpEpoch: true)
    XCTAssertFalse(view.isPlayingGif)
    XCTAssertTrue(view.cardImageHidden)
    XCTAssertFalse(view.cardKindIconHidden)
  }

  func testEmptyAssetPathPlaceholderCardStrictlyRejectsGifPlayback() {
    _ = NSApplication.shared
    var startedCount = 0
    var scheduled: [(TimeInterval, DispatchWorkItem)] = []
    let coordinator = PanelGifCoordinator(
      schedule: { delay, work in scheduled.append((delay, work)) },
      startPlayback: { _, _, _, _ in startedCount += 1 },
      stopPlayback: {})

    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    defer {
      coordinator.stop(bumpEpoch: true)
      view.releaseContent()
    }
    let placeholderCard = makeGifCard(
      hash: "empty-asset-placeholder", assetPath: "", animationPath: "/tmp/should-not-play.gif")
    view.configure(placeholderCard, placeholder: "", media: PanelMedia(), scale: 1, query: "", selected: true)

    coordinator.update(
      target: PanelGifCoordinator.Target(
        hash: placeholderCard.hash, path: placeholderCard.animationPath, pixels: 480),
      view: view, allowed: true)
    XCTAssertTrue(scheduled.isEmpty, "assetPath 为空的占位卡片必须严格拒播")
    XCTAssertEqual(startedCount, 0)
    XCTAssertEqual(coordinator.playingCount, 0)
    XCTAssertFalse(view.isPlayingGif)
  }

  func testGifFocusArbiterIsolatesKeyboardSelectionAndFiltersPointerJitter() {
    var arbiter = PanelGifFocusArbiter()
    // 1. 键盘选中 A 并开启指针静止抑制态。
    arbiter.setKeyboardSelection("card-a", suppressPointer: true)
    XCTAssertEqual(arbiter.resolvedHash, "card-a")

    // 2. 列表重挂触发静止鼠标 mouseEntered 与 < 2pt 微抖动：绝不解除抑制，也绝不抢夺焦点。
    arbiter.notePointerEntered(at: NSPoint(x: 100, y: 100))
    XCTAssertFalse(arbiter.notePointerMoved(to: "card-b", at: NSPoint(x: 101, y: 101)))
    XCTAssertEqual(arbiter.resolvedHash, "card-a")
    XCTAssertTrue(arbiter.keyboardSuppressesPointer)

    // 3. 发生 >= 2pt 真实移动悬停 B：解除抑制切权到 B，但不覆盖独立键盘选中 A。
    XCTAssertTrue(arbiter.notePointerMoved(to: "card-b", at: NSPoint(x: 104, y: 100)))
    XCTAssertEqual(arbiter.resolvedHash, "card-b")
    XCTAssertEqual(arbiter.keyboardSelectedHash, "card-a")

    // 4. 指针移出所有卡片：准确回落到独立保存的键盘选中卡 A。
    arbiter.notePointerExited(hash: "card-b")
    XCTAssertEqual(arbiter.resolvedHash, "card-a")
  }

  private func writeTwoFrameTemporaryGif(name: String) throws -> URL {
    // 合法最小 1x1 两帧 GIF89a（帧延迟 40ms），用于验证后台解码器停机行为。
    let bytes: [UInt8] = [
      0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00,
      0xff, 0x00, 0x00, 0x00, 0x00, 0xff,
      0x21, 0xff, 0x0b, 0x4e, 0x45, 0x54, 0x53, 0x43, 0x41, 0x50, 0x45, 0x32, 0x2e, 0x30,
      0x03, 0x01, 0x00, 0x00, 0x00,
      0x21, 0xf9, 0x04, 0x04, 0x04, 0x00, 0x00, 0x00,
      0x2c, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00,
      0x02, 0x02, 0x44, 0x01, 0x00,
      0x21, 0xf9, 0x04, 0x04, 0x04, 0x00, 0x00, 0x00,
      0x2c, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00,
      0x02, 0x02, 0x4c, 0x01, 0x00,
      0x3b,
    ]
    let url = URL(fileURLWithPath: NSTemporaryDirectory())
      .appendingPathComponent("vpaste-pr3-\(name)-\(UUID().uuidString).gif")
    try Data(bytes).write(to: url)
    return url
  }

  func testLoadingStaticPosterFailureImmediatelyStopsBackgroundGifDecoder() throws {
    _ = NSApplication.shared
    let gifUrl = try writeTwoFrameTemporaryGif(name: "loading-fail-stop")
    let missingPosterPath = URL(fileURLWithPath: NSTemporaryDirectory())
      .appendingPathComponent("vpaste-pr3-missing-poster-\(UUID().uuidString).png").path
    defer { try? FileManager.default.removeItem(at: gifUrl) }

    let card = makeGifCard(
      hash: "loading-poster-fail", assetPath: missingPosterPath, animationPath: gifUrl.path)
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    let player = PanelGIF()
    var scheduled: [(TimeInterval, DispatchWorkItem)] = []
    var frameCallbacks = 0
    var stopCount = 0
    let coordinator = PanelGifCoordinator(
      schedule: { delay, work in scheduled.append((delay, work)) },
      startPlayback: { path, pixels, update, onFailure in
        // 确定性复现“已进入 Loading 态、首帧尚未送达期间静帧先加载失败”的反序时序，避免依赖后台线程竞速。
        let deadline = Date(timeIntervalSinceNow: 2.0)
        while view.canDisplayGifPlayback && Date() < deadline {
          RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
        }
        player.start(
          path: path,
          pixels: pixels,
          update: { frame in
            frameCallbacks += 1
            update(frame)
          },
          onFailure: onFailure)
      },
      stopPlayback: {
        stopCount += 1
        player.stop()
      })
    defer {
      coordinator.stop(bumpEpoch: true)
      view.releaseContent()
    }

    view.configure(card, placeholder: "", media: PanelMedia(), scale: 1, query: "", selected: true)

    // 进入 140ms 防抖并触发进入 Loading；startPlayback 内静帧先失败切占位，随后真实 PanelGIF 首帧触发立即停机。
    coordinator.update(
      target: PanelGifCoordinator.Target(hash: card.hash, path: gifUrl.path, pixels: 480),
      view: view, allowed: true)
    scheduled.last!.1.perform()
    XCTAssertFalse(view.canDisplayGifPlayback, "Loading 期间静帧失败后卡片必须切入占位态")

    // 等待真实后台解码器首帧回主线程触发停机（stopCount >= 1 且 activeHash 归 nil）。
    let stopDeadline = Date(timeIntervalSinceNow: 2.0)
    while coordinator.activeHash != nil && Date() < stopDeadline {
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
    }
    let framesAtStop = frameCallbacks
    let stopsAtStop = stopCount
    XCTAssertNil(coordinator.activeHash, "Loading 期间静帧失败必须彻底停机清空活跃目标")
    XCTAssertFalse(view.isPlayingGif)
    XCTAssertEqual(framesAtStop, 1, "首帧触发停机后不应提前多解码")
    XCTAssertGreaterThanOrEqual(stopsAtStop, 1)

    // 静置 250ms（远超 40ms 帧间隔）确认后台 PanelGIF 定时器已彻底终止，绝不再触发第 2 帧回调。
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.25))
    XCTAssertEqual(
      frameCallbacks, framesAtStop, "停机后后台 PanelGIF 定时器必须已彻底终止，绝不可继续解码下一帧")
  }

  func testPreviewVisibilityGateDoesNotLockOnSelectionAndIgnoresHoverDismissForPinnedPreview() throws {
    _ = NSApplication.shared
    let posterUrl = try writeTemporaryPng(name: "preview-gate", color: .green)
    defer { try? FileManager.default.removeItem(at: posterUrl) }

    var gate = PanelGifPreviewVisibilityGate()
    var sentOperations: [(String, String?)] = []
    let driver = PanelPreviewDriver(hoverEnabled: true, send: { op, args in
      let mode = args["mode"] as? String
      sentOperations.append((op, mode))
      gate.notePreviewDriverSend(operation: op, mode: mode)
    })
    defer { driver.close() }

    var scheduled: [(TimeInterval, DispatchWorkItem)] = []
    var startedPaths: [String] = []
    let coordinator = PanelGifCoordinator(
      schedule: { delay, work in scheduled.append((delay, work)) },
      startPlayback: { path, _, _, _ in startedPaths.append(path) },
      stopPlayback: {})

    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    defer {
      coordinator.stop(bumpEpoch: true)
      view.releaseContent()
    }
    let card = makeGifCard(hash: "gate-gif", assetPath: posterUrl.path, animationPath: "/tmp/gate.gif")
    view.configure(card, placeholder: "", media: PanelMedia(), scale: 1, query: "", selected: true)

    // 1. 无预览窗时方向键切换新 GIF 会触发 selection：绝不可置位阻断，140ms 后正常触发播放。
    driver.selection(PanelPreviewItem(hash: card.hash, itemType: "Image"), direction: 1)
    XCTAssertEqual(sentOperations.last?.0, "preview")
    XCTAssertEqual(sentOperations.last?.1, "selection")
    XCTAssertFalse(gate.isBlocked, "无预览窗时按方向键发送 selection 绝不可锁死 GIF 播放")
    coordinator.update(
      target: PanelGifCoordinator.Target(hash: card.hash, path: card.animationPath, pixels: 480),
      view: view, allowed: !gate.isBlocked)
    XCTAssertEqual(scheduled.last?.0, 0.14)
    scheduled.last!.1.perform()
    XCTAssertEqual(startedPaths, ["/tmp/gate.gif"])

    // 2. 收到真实不抢焦预览窗可见事件 preview-visibility(true)：持续阻断且停播，期间 hover-dismiss 绝不误解锁。
    gate.applyPreviewVisibility(true)
    XCTAssertTrue(gate.isBlocked)
    coordinator.update(
      target: PanelGifCoordinator.Target(hash: card.hash, path: card.animationPath, pixels: 480),
      view: view, allowed: !gate.isBlocked)
    XCTAssertNil(coordinator.activeHash)

    gate.notePreviewDriverSend(operation: "hover-dismiss", mode: nil)
    XCTAssertTrue(gate.isBlocked, "hover-dismiss 绝不可清除仍然可见的手动/固定预览窗阻断态")
    coordinator.update(
      target: PanelGifCoordinator.Target(hash: card.hash, path: card.animationPath, pixels: 480),
      view: view, allowed: !gate.isBlocked)
    XCTAssertNil(coordinator.activeHash)

    // 3. 收到真实 preview-visibility(false) 后解除阻断并恢复 140ms 播放。
    gate.applyPreviewVisibility(false)
    XCTAssertFalse(gate.isBlocked)
    coordinator.update(
      target: PanelGifCoordinator.Target(hash: card.hash, path: card.animationPath, pixels: 480),
      view: view, allowed: !gate.isBlocked)
    scheduled.last!.1.perform()
    XCTAssertEqual(startedPaths, ["/tmp/gate.gif", "/tmp/gate.gif"])
  }
}
