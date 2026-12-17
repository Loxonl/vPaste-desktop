import AppKit
import QuartzCore
import XCTest
import UniformTypeIdentifiers

@MainActor private var dragHistoryRequest: UInt64?
@MainActor private var dismissKeyStates: [Bool] = []

// Compile alongside the native-panel sources. These cases do not use a WebView
// or the user's clipboard/database. Window focus requires a foreground XCTest host.
@MainActor
final class NativePanelWindowBehaviorTests: XCTestCase {
  func testFinderContentTypesUseFolderHintsAndDeclaredExtensions() {
    XCTAssertEqual(PanelFileIcons.contentType(directory: true, extension: "pdf"), .folder)
    XCTAssertEqual(PanelFileIcons.contentType(directory: false, extension: "PDF"), .pdf)
    XCTAssertEqual(PanelFileIcons.contentType(directory: false, extension: "TXT"), .plainText)
    XCTAssertEqual(PanelFileIcons.contentType(directory: false, extension: "vpaste-fictional"), .data)
    XCTAssertEqual(PanelFileIcons.contentType(directory: false, extension: ""), .data)
  }

  func testCachedFinderIconCompletesBeforeReturning() {
    let loaded = expectation(description: "Finder icon loaded")
    var initial: NSImage?
    PanelFileIcons.load(directory: false, extension: "PDF") { image in
      initial = image
      loaded.fulfill()
    }
    wait(for: [loaded], timeout: 3)
    var reuse: NSImage?
    PanelFileIcons.load(directory: false, extension: "pdf") { reuse = $0 }
    XCTAssertNotNil(reuse)
    XCTAssertTrue(initial === reuse)
  }

  func testThumbnailBorderUpdatesOnAppearanceChange() throws {
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    view.appearance = NSAppearance(named: .aqua)
    view.needsLayout = true
    view.layoutSubtreeIfNeeded()
    let images = try XCTUnwrap(view.subviews.first).subviews.compactMap { $0 as? NSImageView }
    let thumbnail = try XCTUnwrap(images.first { $0.layer?.cornerRadius == 6 })
    XCTAssertEqual(thumbnail.layer?.borderColor?.alpha ?? 0, 0.07, accuracy: 0.001)
    view.appearance = NSAppearance(named: .darkAqua)
    XCTAssertTrue(view.needsLayout)
    view.layoutSubtreeIfNeeded()
    XCTAssertEqual(thumbnail.layer?.borderColor?.alpha ?? 0, 0.10, accuracy: 0.001)
  }

  func testPlainHoverCancellationAndReduceMotion() throws {
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    let media = PanelMedia()
    let text = textCard("A", String(repeating: "Fixture line\n", count: 30))
    func configure() {
      view.configure(text, placeholder: "", media: media, scale: 1, chinese: false,
        query: "", selected: false)
      view.layout()
    }
    view.updateDisplayOptions(increasedContrast: false, reduceMotion: false)
    configure()
    let scroll = try XCTUnwrap(view.subviews.first?.subviews.compactMap { $0 as? NSScrollView }.first)
    let enter = try XCTUnwrap(NSEvent.enterExitEvent(with: .mouseEntered, location: .zero,
      modifierFlags: [], timestamp: 0, windowNumber: 0, context: nil, eventNumber: 0,
      trackingNumber: 0, userData: nil))
    view.mouseEntered(with: enter)
    view.mouseExited(with: enter)
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.41))
    XCTAssertEqual(scroll.contentView.bounds.minY, 0)
    view.mouseEntered(with: enter)
    configure()
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.41))
    XCTAssertEqual(scroll.contentView.bounds.minY, 0)
    view.mouseEntered(with: enter)
    view.updateDisplayOptions(increasedContrast: false, reduceMotion: true)
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.41))
    XCTAssertEqual(scroll.contentView.bounds.minY, 0)
    view.mouseEntered(with: enter)
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.41))
    XCTAssertEqual(scroll.contentView.bounds.minY, 0)
    view.releaseContent()
  }

  func testRichCanvasAndTableEdgesKeepExplicitRunColors() throws {
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    view.appearance = NSAppearance(named: .darkAqua)
    let media = PanelMedia()
    let explicit = PanelRun(text: "Explicit", bold: false, italic: false, underline: false, mono: false,
      color: "#dd3355", background: "#aaffaa", size: 13, image: "")
    let plain = PanelRun(text: "Default", bold: false, italic: false, underline: false, mono: false,
      color: "", background: "", size: 13, image: "")
    let scroll = try XCTUnwrap(view.subviews.first?.subviews.compactMap { $0 as? NSScrollView }.first)
    let text = try XCTUnwrap(scroll.documentView as? NSTextView)
    for darkCanvas in [false, true] {
      let hint = PanelRun(text: "Hint\n", bold: false, italic: false, underline: false, mono: false,
        color: darkCanvas ? "#ffffff" : "", background: "", size: 13, image: "")
      let rich = [PanelBlock(runs: [hint], rows: [[[explicit], [plain]]])]
      view.configure(textCard("rich", "", rich: rich), placeholder: "", media: media, scale: 1,
        chinese: false, query: "", selected: false)
      XCTAssertTrue(scroll.drawsBackground)
      XCTAssertEqual(scroll.backgroundColor, PanelStyle.previewCanvas(darkCanvas))
      let storage = try XCTUnwrap(text.textStorage)
      let start = (storage.string as NSString).range(of: "Explicit").location
      let paragraph = try XCTUnwrap(storage.attribute(.paragraphStyle, at: start,
        effectiveRange: nil) as? NSParagraphStyle)
      let cell = try XCTUnwrap(paragraph.textBlocks.first as? NSTextTableBlock)
      XCTAssertEqual(cell.borderColor(for: .minX),
        (darkCanvas ? NSColor.white.withAlphaComponent(0.18) : NSColor.black.withAlphaComponent(0.12)))
      XCTAssertEqual(storage.attribute(.foregroundColor, at: start, effectiveRange: nil) as? NSColor,
        panelColor("#dd3355"))
      XCTAssertEqual(storage.attribute(.backgroundColor, at: start, effectiveRange: nil) as? NSColor,
        panelColor("#aaffaa"))
      let plainStart = (storage.string as NSString).range(of: "Default").location
      XCTAssertEqual(storage.attribute(.foregroundColor, at: plainStart, effectiveRange: nil) as? NSColor,
        darkCanvas ? .white : PanelStyle.rgb(0x222222))
    }
    view.releaseContent()
    XCTAssertFalse(scroll.drawsBackground)
  }

  func testCardBorderFollowsScaleAppearanceAndContrast() throws {
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 176, height: 184))
    view.appearance = NSAppearance(named: .aqua)
    view.configure(nil, placeholder: "", media: PanelMedia(), scale: 0.8, chinese: false,
      query: "", selected: false)
    view.updateDisplayOptions(increasedContrast: false, reduceMotion: false)
    view.layout()
    let surface = try XCTUnwrap(view.subviews.first?.layer)
    XCTAssertEqual(surface.borderWidth, 0.4, accuracy: 0.001)
    XCTAssertEqual(surface.borderColor?.alpha ?? 0, 0.07, accuracy: 0.001)
    view.updateDisplayOptions(increasedContrast: true, reduceMotion: false)
    view.layout()
    XCTAssertEqual(surface.borderWidth, 0.8, accuracy: 0.001)
    XCTAssertEqual(surface.borderColor?.alpha ?? 0, 0.25, accuracy: 0.001)
    view.appearance = NSAppearance(named: .darkAqua)
    view.layout()
    XCTAssertEqual(surface.borderColor?.alpha ?? 0, 0.35, accuracy: 0.001)
    view.updateDisplayOptions(increasedContrast: false, reduceMotion: false)
    view.layout()
    XCTAssertEqual(surface.borderWidth, 0.4, accuracy: 0.001)
    XCTAssertEqual(surface.borderColor?.alpha ?? 0, 0.12, accuracy: 0.001)
  }

  func testCardSelectionDistinguishesQueueHoverCheckAndFocusAndHonorsReduceMotion() throws {
    _ = NSApplication.shared
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 300),
      styleMask: [.borderless], backing: .buffered, defer: false)
    let view = PanelCardView(frame: NSRect(x: 20, y: 20, width: 220, height: 230))
    window.contentView?.addSubview(view)
    window.orderFrontRegardless()
    defer { view.releaseContent(); window.orderOut(nil) }
    view.configure(textCard("A", "Selection fixture"), placeholder: "", media: PanelMedia(), scale: 1,
      chinese: false, query: "", selected: false)
    view.updateDisplayOptions(increasedContrast: false, reduceMotion: false)
    view.layout()
    let ring = try XCTUnwrap(view.layer?.sublayers?.compactMap { $0 as? CAShapeLayer }.first)
    XCTAssertEqual(ring.path?.boundingBox, view.bounds.insetBy(dx: -3, dy: -3))
    XCTAssertEqual(ring.lineWidth, 2)
    XCTAssertEqual(ring.strokeColor, PanelStyle.accent(view).cgColor)
    view.selected = true
    let fade = try XCTUnwrap(ring.animation(forKey: "card-selection") as? CABasicAnimation)
    XCTAssertEqual(fade.duration, 0.11, accuracy: 0.001)
    XCTAssertEqual(fade.fromValue as? Float, 0)
    XCTAssertEqual(fade.toValue as? Float, 1)
    view.layout()
    XCTAssertNotNil(ring.animation(forKey: "card-selection"))
    view.updateDisplayOptions(increasedContrast: false, reduceMotion: true)
    XCTAssertNil(ring.animation(forKey: "card-selection"))

    view.selected = false
    view.queueSelectionMode = true
    let mouse = try XCTUnwrap(NSEvent.mouseEvent(with: .mouseMoved, location: NSPoint(x: 40, y: 40),
      modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber, context: nil,
      eventNumber: 0, clickCount: 0, pressure: 0))
    view.mouseMoved(with: mouse)
    XCTAssertEqual(ring.opacity, 0.35, accuracy: 0.001)
    XCTAssertFalse(view.queueCheckVisible)
    XCTAssertNil(ring.animation(forKey: "card-selection"))
    view.queueKeyboardFocused = true
    XCTAssertEqual(ring.opacity, 1)
    XCTAssertFalse(view.queueCheckVisible)
    view.selected = true
    view.queueKeyboardFocused = false
    view.clearQueueHover()
    XCTAssertEqual(ring.opacity, 1)
    XCTAssertTrue(view.queueCheckVisible)
    XCTAssertNil(ring.animation(forKey: "card-selection"))

    view.configure(textCard("B", "Reused card"), placeholder: "", media: PanelMedia(), scale: 1,
      chinese: false, query: "", selected: false)
    XCTAssertEqual(ring.opacity, 0)
    XCTAssertFalse(view.queueCheckVisible)
    XCTAssertNil(ring.animation(forKey: "card-selection"))
  }

  func testPlainTextFadeFollowsZoomAndOnlyMasksUnreadTextAcrossReuse() throws {
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 198, height: 207))
    let media = PanelMedia()
    func configure(_ card: PanelCard) {
      view.configure(card, placeholder: "", media: media, scale: 0.9, chinese: false,
        query: "", selected: false)
      view.layout()
    }
    let long = String(repeating: "Synthetic line\n", count: 24)
    configure(textCard("A", long))
    let scroll = try XCTUnwrap(view.subviews.first?.subviews.compactMap { $0 as? NSScrollView }.first)
    let mask = try XCTUnwrap(scroll.layer?.mask as? CAGradientLayer)
    XCTAssertEqual(mask.frame, scroll.bounds)
    let start = try XCTUnwrap(mask.locations?.first).doubleValue
    XCTAssertEqual((1 - start) * scroll.bounds.height, 16.2, accuracy: 0.01)

    configure(textCard("B", "Fits" + String(repeating: "\n", count: 24)))
    XCTAssertNil(scroll.layer?.mask, "Empty trailing lines are not more readable content")
    configure(textCard("C", long, rich: [PanelBlock(runs: [], rows: [])]))
    XCTAssertNil(scroll.layer?.mask, "Rich rendering is independent of the plain-text mask")
    configure(textCard("D", long))
    XCTAssertNotNil(scroll.layer?.mask)
    let text = try XCTUnwrap(scroll.documentView as? NSTextView)
    let layout = try XCTUnwrap(text.layoutManager)
    let container = try XCTUnwrap(text.textContainer)
    layout.ensureLayout(for: container)
    let height = layout.usedRect(for: container).height + 8
    text.setFrameSize(NSSize(width: scroll.bounds.width, height: height))
    scroll.contentView.scroll(to: NSPoint(x: 0, y: height - scroll.contentView.bounds.height))
    let event = try XCTUnwrap(NSEvent.enterExitEvent(with: .mouseEntered, location: .zero,
      modifierFlags: [], timestamp: 0, windowNumber: 0, context: nil, eventNumber: 0,
      trackingNumber: 0, userData: nil))
    view.mouseEntered(with: event)
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.20))
    XCTAssertNotNil(scroll.layer?.mask, "Hover must wait before running the scroll step")
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.26))
    XCTAssertNil(scroll.layer?.mask, "The bottom of the existing hover scroll has no hidden line")
    view.mouseExited(with: event)
    XCTAssertNotNil(scroll.layer?.mask)
    text.string = "Shortened"
    view.layout()
    XCTAssertNil(scroll.layer?.mask, "A stale text range must clear the mask when TextKit storage shrinks")
    view.releaseContent()
    XCTAssertNil(scroll.layer?.mask)
    XCTAssertEqual(scroll.contentView.bounds.origin, .zero)
  }

  func testCardBadgesUpdateWithEffectiveAppearance() throws {
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    view.appearance = NSAppearance(named: .darkAqua)
    view.configure(textCard("GIF", "", tags: [PanelTag(id: 1, name: "Fixture")], isGif: true),
      placeholder: "", media: PanelMedia(), scale: 1, chinese: false, query: "", selected: false)
    let labels = try XCTUnwrap(view.subviews.first).subviews.compactMap { $0 as? NSTextField }
    let tag = try XCTUnwrap(labels.first { $0.stringValue == "Fixture" })
    let format = try XCTUnwrap(labels.first { $0.stringValue == "GIF" })
    XCTAssertEqual(tag.textColor, PanelStyle.rgb(0x93c5fd))
    XCTAssertEqual(tag.layer?.backgroundColor, PanelStyle.rgb(0x161b22, 0.88).cgColor)
    XCTAssertEqual(tag.layer?.borderColor?.alpha ?? 0, 0.14, accuracy: 0.001)
    XCTAssertEqual(tag.layer?.borderWidth, 0.5)
    XCTAssertEqual(format.textColor, .white)
    XCTAssertEqual(format.layer?.backgroundColor?.alpha ?? 0, 0.42, accuracy: 0.001)
    view.appearance = NSAppearance(named: .aqua)
    view.viewDidChangeEffectiveAppearance()
    XCTAssertEqual(tag.textColor, PanelStyle.rgb(0x114f9e))
    XCTAssertEqual(tag.layer?.backgroundColor?.alpha ?? 0, 0.9, accuracy: 0.001)
    XCTAssertEqual(tag.layer?.borderWidth, 0)
    XCTAssertEqual(format.layer?.backgroundColor?.alpha ?? 0, 0.82, accuracy: 0.001)
  }

  private func textCard(_ hash: String, _ text: String, tags: [PanelTag] = [],
    isGif: Bool = false, rich: [PanelBlock] = []) -> PanelCard {
    PanelCard(hash: hash, itemType: "Text", text: text, source: "", sourceIcon: "", remote: false,
      time: 0, color: "", favorite: false, tags: tags, assetPath: "", animationPath: "",
      dimensions: "", mediaWidth: 0, mediaHeight: 0, displayTitle: "", displaySubtitle: "",
      displaySymbol: "", fileFormat: "", isGif: isGif, rich: rich)
  }

  func testCardPinHoverAndHitTarget() throws {
    _ = NSApplication.shared
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    defer { view.releaseContent() }
    var card = textCard("pin", "Fixture")
    func configure() {
      view.configure(card, placeholder: "", media: PanelMedia(), scale: 1, chinese: false,
        query: "", selected: false)
      view.layoutSubtreeIfNeeded()
    }
    configure()
    let badge = try XCTUnwrap(view.subviews.first?.subviews.first { $0 is PanelPinBadge })
    let mouse = try XCTUnwrap(NSEvent.mouseEvent(with: .mouseMoved, location: .zero,
      modifierFlags: [], timestamp: 0, windowNumber: 0, context: nil, eventNumber: 0,
      clickCount: 0, pressure: 0))
    XCTAssertTrue(badge.isHidden)
    XCTAssertEqual(view.accessibilityCustomActions()?.first?.name, "Pin")
    view.mouseEntered(with: mouse)
    XCTAssertFalse(badge.isHidden)
    let point = view.convert(NSPoint(x: badge.frame.midX, y: badge.frame.midY), to: nil)
    let button = try XCTUnwrap(view.hitTest(point) as? NSButton)
    XCTAssertEqual(button.accessibilityLabel(), "Pin")
    view.singleClick = true
    view.activate = { XCTFail("Pin must not paste") }
    view.prepareDrag = { _ in XCTFail("Pin must not drag") }
    view.updateDisplayOptions(increasedContrast: false, reduceMotion: false)
    view.togglePin = { [weak view] in view?.showPin(true, animated: true) }
    button.performClick(nil)
    XCTAssertEqual(button.accessibilityLabel(), "Unpin")
    XCTAssertNotNil(badge.layer?.animation(forKey: "pin"))
    view.updateDisplayOptions(increasedContrast: false, reduceMotion: true)
    XCTAssertNil(badge.layer?.animation(forKey: "pin"))
    view.showPin(false, animated: false)
    XCTAssertEqual(button.accessibilityLabel(), "Pin")
    view.mouseExited(with: mouse)
    XCTAssertTrue(badge.isHidden)
    XCTAssertTrue(view.hitTest(point) === view)
    card.pinned = true
    configure()
    XCTAssertFalse(badge.isHidden)
    XCTAssertEqual(button.accessibilityLabel(), "Unpin")
    view.togglePin = { [weak view] in view?.showPin(false, animated: true) }
    button.performClick(nil)
    XCTAssertTrue(badge.isHidden)
    XCTAssertNil(badge.layer?.animation(forKey: "pin"))
    configure()
    view.queueSelectionMode = true
    XCTAssertTrue(view.accessibilityCustomActions()?.isEmpty == true)
    XCTAssertTrue(view.hitTest(point) === view)
    view.releaseContent()
    XCTAssertTrue(badge.isHidden)
  }

  func testCardDragUsesClosedHandOnlyAfterThresholdAndRestoresOnRelease() throws {
    _ = NSApplication.shared
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    let card = PanelCard(hash: "cursor", itemType: "Text", text: "Drag fixture", source: "",
      sourceIcon: "", remote: false, time: 0, color: "", favorite: false, tags: [], assetPath: "",
      animationPath: "", dimensions: "", mediaWidth: 0, mediaHeight: 0, displayTitle: "",
      displaySubtitle: "", displaySymbol: "", fileFormat: "", isGif: false, rich: [])
    view.configure(card, placeholder: "", media: PanelMedia(), scale: 1, chinese: false,
      query: "", selected: false)
    var prepared = 0
    var activated = 0
    view.prepareDrag = { _ in prepared += 1 } // Hold preparation; never touches the pasteboard.
    view.activate = { activated += 1 }
    defer { view.releaseContent(); NSCursor.arrow.set() }
    func mouse(_ type: NSEvent.EventType, x: CGFloat) throws -> NSEvent {
      try XCTUnwrap(NSEvent.mouseEvent(with: type, location: NSPoint(x: x, y: 20),
        modifierFlags: [], timestamp: 0, windowNumber: 0, context: nil, eventNumber: 0,
        clickCount: 1, pressure: 1))
    }
    NSCursor.openHand.set()
    view.mouseDown(with: try mouse(.leftMouseDown, x: 20))
    view.mouseDragged(with: try mouse(.leftMouseDragged, x: 22))
    XCTAssertEqual(prepared, 0)
    XCTAssertTrue(NSCursor.current === NSCursor.openHand)
    view.mouseDragged(with: try mouse(.leftMouseDragged, x: 30))
    XCTAssertEqual(prepared, 1)
    XCTAssertTrue(NSCursor.current === NSCursor.closedHand)
    view.mouseUp(with: try mouse(.leftMouseUp, x: 30))
    XCTAssertTrue(NSCursor.current === NSCursor.openHand)
    XCTAssertEqual(activated, 0, "A drag must not also trigger the paste click")
  }

  func testFilterEntryMotionUsesWebViewSpringAndStagger() throws {
    try XCTSkipIf(NSWorkspace.shared.accessibilityDisplayShouldReduceMotion)
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    view.configure(nil, placeholder: "Loading…", media: PanelMedia(), scale: 1,
      chinese: false, query: "", selected: false)
    defer { view.releaseContent() }
    let start = CACurrentMediaTime()
    view.playFilterEntry(sequence: 1, hash: "entry", index: 13)
    let slide = try XCTUnwrap(
      view.layer?.animation(forKey: "filterEntry.slide") as? CASpringAnimation)
    let fade = try XCTUnwrap(
      view.layer?.animation(forKey: "filterEntry.fade") as? CABasicAnimation)
    XCTAssertEqual(slide.fromValue as? CGFloat, 16)
    XCTAssertEqual(slide.toValue as? CGFloat, 0)
    XCTAssertEqual(slide.mass, 1)
    XCTAssertEqual(slide.stiffness, 220)
    XCTAssertEqual(slide.damping, 28)
    XCTAssertEqual(slide.beginTime - start, 0.018, accuracy: 0.002)
    XCTAssertEqual(fade.duration, 0.18, accuracy: 0.001)
    XCTAssertEqual(fade.fromValue as? CGFloat, 0)
    XCTAssertEqual(fade.toValue as? CGFloat, 1)

    let begin = slide.beginTime
    view.playFilterEntry(sequence: 1, hash: "entry", index: 13)
    XCTAssertEqual(
      (view.layer?.animation(forKey: "filterEntry.slide") as? CASpringAnimation)?.beginTime,
      begin, "The same card must not restart its entry")
  }

  func testDragPreviewIsTheWholeCardScaledToSixtyPercent() throws {
    _ = NSApplication.shared
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 300),
      styleMask: [.titled], backing: .buffered, defer: false)
    let view = PanelCardView(frame: NSRect(x: 60, y: 30, width: 220, height: 230))
    window.contentView?.addSubview(view)
    view.configure(nil, placeholder: "Loading…", media: PanelMedia(), scale: 1,
      chinese: false, query: "", selected: true)
    view.layoutSubtreeIfNeeded()
    let preview = try XCTUnwrap(view.dragPreviewImage())
    XCTAssertEqual(preview.size.width, 132, accuracy: 0.01)
    XCTAssertEqual(preview.size.height, 138, accuracy: 0.01)
    window.orderOut(nil)
  }

  func testDragPreviewKeepsTheGrabPointUnderThePointerAfterMovingAndScrolling() {
    _ = NSApplication.shared
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 300),
      styleMask: [.titled], backing: .buffered, defer: false)
    let scroll = NSScrollView(frame: window.contentView!.bounds)
    let document = NSView(frame: NSRect(x: 0, y: 0, width: 800, height: 300))
    let view = PanelCardView(frame: NSRect(x: 150, y: 30, width: 220, height: 230))
    window.contentView?.addSubview(scroll)
    scroll.documentView = document
    document.addSubview(view)

    let size = NSSize(width: 132, height: 138)
    let firstPointerX = view.convert(NSPoint.zero, to: nil).x
    let grabs = [(12, 14), (208, 14), (12, 216), (208, 216), (110, 115)]
    for offset in [0.0, 130.0] {
      scroll.contentView.scroll(to: NSPoint(x: offset, y: 0))
      XCTAssertEqual(view.convert(NSPoint.zero, to: nil).x, firstPointerX - offset)
      for (x, y) in grabs {
        let grab = NSPoint(x: x, y: y)
        let down = view.convert(grab, to: nil)
        let pointer = NSPoint(x: down.x + 22, y: down.y - 14)
        let frame = view.dragPreviewFrame(size: size, grab: grab, at: pointer)
        let windowFrame = view.convert(frame, to: nil)
        XCTAssertEqual(pointer.x - windowFrame.minX, grab.x * 0.6, accuracy: 0.001)
        XCTAssertEqual(windowFrame.maxY - pointer.y, grab.y * 0.6, accuracy: 0.001)
        XCTAssertEqual(frame.size, size)
      }
    }
  }

  func testCardDragHidesThePanelOnlyAfterLeavingAndDefersClosingUntilItEnds() throws {
    _ = NSApplication.shared
    let config = try JSONDecoder().decode(PanelConfiguration.self, from: Data("""
      {"session":1,"sizePreview":false,"language":"English","theme":"light","scale":1,
       "mousePasteMode":"double","hoverPreviewEnabled":false,"tabQuickSelectEnabled":true,
       "panelHeight":302,"horizontalBleed":0,"showDuration":0,"hideDuration":0,
       "showCurve":[],"hideCurve":[],"developerReconfigure":true}
      """.utf8))
    dragHistoryRequest = nil
    let callbacks = VPastePanelCallbacks(abi_version: 1, request: { bytes, count in
      guard let bytes, let request = try? JSONSerialization.jsonObject(with: Data(bytes: bytes, count: count))
        as? [String: Any], request["op"] as? String == "history-resume" else { return }
      MainActor.assumeIsolated { dragHistoryRequest = request["id"] as? UInt64 }
    }, set_key: { _ in })
    let controller = NativePanelController(callbacks: callbacks, config: config)
    defer { controller.dismiss(animated: false) }
    controller.present()
    controller.bridge.receive(["session": 1, "id": try XCTUnwrap(dragHistoryRequest), "data": [
      "tabs": [], "tabId": "all", "keywords": "", "label": "", "delta": [
        "token": ["viewId": "drag-fixture", "revision": 1], "baseRevision": 0, "full": true,
        "pages": [["pageIndex": 0, "hashes": ["fixture"]]], "refs": [
          ["hash": "fixture", "itemType": "Text", "time": 1, "label": 0, "appSource": "", "titleColor": ""],
        ], "knownCount": 1, "hasMore": false, "anchorIndex": 0, "selectedIndex": 0, "offset": 0,
        "viewportRevision": 0, "invalidated": [], "resourcesChanged": false,
      ],
    ]])
    let window = try XCTUnwrap(NSApp.windows.first { $0.delegate === controller })
    let root = try XCTUnwrap(window.contentView)
    let list = try XCTUnwrap(descendants(of: root).compactMap { $0 as? PanelList }.first)
    let item = try XCTUnwrap(controller.collectionView(list, itemForRepresentedObjectAt:
      IndexPath(item: 0, section: 0)) as? PanelCardItem)
    let card = item.cardView
    defer { card.dragEnded?() }

    let frame = window.frame
    let inside = NSPoint(x: frame.midX, y: frame.maxY - 1)
    let outside = NSPoint(x: frame.midX, y: frame.maxY + 1)
    card.dragMoved?(inside)
    XCTAssertTrue(window.isVisible)
    card.dragEnded?()
    XCTAssertTrue(window.isVisible, "A drag completed inside the window must leave it open")
    XCTAssertFalse(controller.bridge.closed)

    card.dragMoved?(outside)
    XCTAssertFalse(window.isVisible)
    XCTAssertTrue(window.contentView === root)
    XCTAssertFalse(controller.bridge.closed)
    card.dragMoved?(inside)
    XCTAssertTrue(controller.activate(toggle: false))
    XCTAssertTrue(controller.activate(toggle: true))
    controller.dismiss()
    XCTAssertFalse(window.isVisible)
    XCTAssertFalse(window.isKeyWindow)
    XCTAssertFalse(controller.bridge.closed, "Focus loss must not dispose of the drag source")

    card.dragEnded?()
    XCTAssertTrue(controller.bridge.closed)
    XCTAssertFalse(window.isVisible)
    XCTAssertFalse(controller.activate(toggle: false), "The next wake should create a fresh panel")
  }

  func testCardSurfaceKeepsTextReadableOverVariableGlass() {
    XCTAssertGreaterThanOrEqual(PanelStyle.cardSurface(false).alphaComponent, 0.98)
    XCTAssertGreaterThanOrEqual(PanelStyle.cardSurface(true).alphaComponent, 0.99)
  }

  func testVerticalWheelWithHorizontalNoiseBrowsesTheRow() {
    XCTAssertEqual(
      PanelScroll.targetOffset(current: 100, maximum: 500, deltaX: -0.4, deltaY: -20, precise: true),
      120)
  }

  func testHorizontalTrackpadAndMouseWheelKeepTheirDirectionAndUnits() {
    XCTAssertEqual(
      PanelScroll.targetOffset(current: 100, maximum: 500, deltaX: -30, deltaY: -2, precise: true),
      130)
    XCTAssertEqual(
      PanelScroll.targetOffset(current: 100, maximum: 500, deltaX: 0, deltaY: -3, precise: false),
      136)
    XCTAssertEqual(
      PanelScroll.targetOffset(current: 100, maximum: 500, deltaX: 0, deltaY: 3, precise: false),
      64)
  }

  func testWheelStopsAtBothEdgesAndShortContentStaysAtZero() {
    XCTAssertEqual(
      PanelScroll.targetOffset(current: 5, maximum: 500, deltaX: 0, deltaY: 20, precise: true), 0)
    XCTAssertEqual(
      PanelScroll.targetOffset(current: 490, maximum: 500, deltaX: -20, deltaY: 0, precise: true),
      500)
    XCTAssertEqual(
      PanelScroll.targetOffset(current: 0, maximum: 0, deltaX: 0, deltaY: -20, precise: true), 0)
  }

  func testPanelHasNoScrollbarsButRetainsItsScrollDocument() {
    let scroll = PanelScroll(frame: NSRect(x: 0, y: 0, width: 400, height: 200))
    let document = PanelList(frame: NSRect(x: 0, y: 0, width: 2000, height: 200))
    document.collectionViewLayout = PanelListLayout()
    scroll.documentView = document
    // Collection layout can request a scroller again after attachment.
    scroll.hasHorizontalScroller = true
    scroll.hasVerticalScroller = true
    XCTAssertFalse(scroll.hasHorizontalScroller)
    XCTAssertFalse(scroll.hasVerticalScroller)
    XCTAssertTrue(scroll.documentView === document)
  }

  func testCardContentKeepsWebViewCornersWithoutClippingItsOutlineOrShadow() throws {
    _ = NSApplication.shared
    for scale: CGFloat in [0.8, 0.9, 1] {
      let card = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220 * scale, height: 230 * scale))
      card.configure(nil, placeholder: "Loading", media: PanelMedia(), scale: scale,
        chinese: false, query: "", selected: true)
      card.needsLayout = true
      card.layoutSubtreeIfNeeded()
      XCTAssertFalse(card.layer?.masksToBounds ?? true, "The outer outline and shadow must remain visible")
      XCTAssertNotNil(card.layer?.shadowPath)
      let queueBadge = try XCTUnwrap(card.subviews.first { $0 is NSImageView })
      XCTAssertTrue(queueBadge.isHidden)
      card.queueSelectionMode = true
      XCTAssertFalse(queueBadge.isHidden)
      XCTAssertTrue(card.bounds.contains(queueBadge.frame))

      let content = descendants(of: card).filter {
        ($0 is NSImageView && $0 !== queueBadge) || $0 is NSTextField
      }
      XCTAssertFalse(content.isEmpty)
      for view in content {
        var ancestor = view.superview
        var clippedAtCardBounds = false
        while let parent = ancestor, parent !== card {
          if parent.frame == card.bounds, parent.layer?.masksToBounds == true,
            parent.layer?.cornerRadius == 14 * scale, parent.isFlipped == card.isFlipped {
            clippedAtCardBounds = true
            break
          }
          ancestor = parent.superview
        }
        XCTAssertTrue(clippedAtCardBounds, "Images and labels must share the card's rounded clipping")
      }
      card.releaseContent()
    }
  }

  private func descendants(of view: NSView) -> [NSView] {
    view.subviews.flatMap { [$0] + descendants(of: $0) }
  }

  func testDockedWindowRetainsExactFrameAndCannotBeMoved() {
    _ = NSApplication.shared
    let frame = NSRect(x: -1932, y: -900, width: 1944, height: 272)
    let panel = NativeHistoryPanel(dockedFrame: frame)
    defer { panel.close() }
    XCTAssertEqual(panel.frame, frame)
    XCTAssertEqual(panel.constrainFrameRect(frame, to: NSScreen.main), frame)
    XCTAssertFalse(panel.isMovable)
    XCTAssertFalse(panel.isMovableByWindowBackground)
    XCTAssertFalse(panel.styleMask.contains(.titled))
    XCTAssertTrue(panel.canBecomeKey)
  }

  func testDockedWindowIsNonActivatingFullscreenOverlay() {
    _ = NSApplication.shared
    let panel = NativeHistoryPanel(dockedFrame: NSRect(x: 0, y: 0, width: 1200, height: 302))
    defer { panel.close() }
    XCTAssertTrue(panel.styleMask.contains(.nonactivatingPanel))
    XCTAssertTrue(panel.isFloatingPanel)
    XCTAssertFalse(panel.becomesKeyOnlyIfNeeded)
    XCTAssertFalse(panel.hidesOnDeactivate)
    XCTAssertEqual(panel.level, NSWindow.Level(rawValue: 103))
    XCTAssertTrue(panel.collectionBehavior.contains(.canJoinAllSpaces))
    XCTAssertTrue(panel.collectionBehavior.contains(.fullScreenAuxiliary))
    XCTAssertTrue(panel.collectionBehavior.contains(.ignoresCycle))
  }

  func testToolbarHostingViewAcceptsFirstMouseForInactiveAppClicks() {
    _ = NSApplication.shared
    if #available(macOS 12.0, *) {
      let host = PanelSwiftUIToolbarHost(scale: 1, chinese: false, search: NSSearchField(), developerTools: false)
      XCTAssertTrue(host.acceptsFirstMouse(for: nil))
    }
  }

  func testNonActivatingPanelForwardsStandardTextEditingShortcuts() throws {
    _ = NSApplication.shared
    let panel = NativeHistoryPanel(dockedFrame: NSRect(x: 0, y: 0, width: 800, height: 302))
    defer { panel.close() }
    let field = NSSearchField(frame: NSRect(x: 10, y: 10, width: 200, height: 24))
    field.stringValue = "hello world"
    panel.contentView?.addSubview(field)
    panel.makeFirstResponder(field)
    let editor = try XCTUnwrap(field.currentEditor() as? NSTextView)
    editor.selectedRange = NSRange(location: 0, length: 0)
    let selectAll = try XCTUnwrap(NSEvent.keyEvent(
      with: .keyDown, location: .zero, modifierFlags: [.command],
      timestamp: 0, windowNumber: panel.windowNumber, context: nil,
      characters: "a", charactersIgnoringModifiers: "a", isARepeat: false, keyCode: 0
    ))
    XCTAssertTrue(panel.performKeyEquivalent(with: selectAll))
    XCTAssertEqual(editor.selectedRange.length, 11)
  }

  func testSizePreviewCannotTakeKeyboardOrMainWindowFocus() {
    _ = NSApplication.shared
    let panel = NativeHistoryPanel(dockedFrame: NSRect(x: -12, y: 0, width: 1944, height: 302))
    defer { panel.close() }
    panel.sizePreview = true
    XCTAssertFalse(panel.canBecomeKey)
    XCTAssertFalse(panel.canBecomeMain)
    XCTAssertFalse(panel.isMovable)
  }

  func testPreviewCanKeepKeyboardFocusWhileNativePanelRetainsMainAppearance() throws {
    try XCTSkipUnless(NSApplication.shared.isActive, "Window focus needs a foreground XCTest host")
    let panel = NativeHistoryPanel(dockedFrame: NSRect(x: 0, y: 0, width: 800, height: 302))
    let preview = NSWindow(contentRect: NSRect(x: 100, y: 320, width: 400, height: 300),
      styleMask: [.titled], backing: .buffered, defer: false)
    preview.isReleasedWhenClosed = false
    defer { preview.close(); panel.close() }
    panel.makeKeyAndOrderFront(nil)
    panel.makeMain()
    preview.makeKeyAndOrderFront(nil)
    preview.makeMain()
    XCTAssertTrue(preview.isKeyWindow)
    XCTAssertFalse(panel.isMainWindow)
    let panelFrame = panel.frame
    let panelAlpha = panel.alphaValue

    panel.retainMainAppearanceForPreview()

    XCTAssertTrue(panel.isMainWindow, "The glass must retain the main-window appearance")
    XCTAssertTrue(preview.isKeyWindow, "The preview must still receive typing and shortcuts")
    XCTAssertTrue(NSApp.keyWindow === preview)
    XCTAssertEqual(panel.alphaValue, panelAlpha)
    XCTAssertEqual(panel.frame, panelFrame)
    XCTAssertFalse(panel.isMovable)

    preview.makeMain()
    panel.orderOut(nil)
    panel.retainMainAppearanceForPreview()
    XCTAssertTrue(preview.isMainWindow, "A hidden native panel must not retake the main role")
    panel.sizePreview = true
    panel.orderFrontRegardless()
    panel.retainMainAppearanceForPreview()
    XCTAssertTrue(preview.isMainWindow, "Settings size previews must remain noninteractive")
  }

  func testLiquidGlassKeepsActiveAppearanceAfterResigningKeyAndMain() throws {
    #if VPASTE_LIQUID_GLASS_SDK
      guard #available(macOS 26.0, *) else { return }
      _ = NSApplication.shared
      let panel = NativeHistoryPanel(dockedFrame: NSRect(x: 0, y: 0, width: 800, height: 302))
      panel.contentView = PanelBackdrop(scale: 1)
      defer { panel.close() }
      let selector = NSSelectorFromString("_hasMainAppearance")
      let method = try XCTUnwrap(class_getInstanceMethod(NSWindow.self, selector))
      typealias Appearance = @convention(c) (AnyObject, Selector) -> Bool
      let appearance = unsafeBitCast(method_getImplementation(method), to: Appearance.self)
      panel.makeKeyAndOrderFront(nil)
      panel.makeMain()
      let frame = panel.frame
      let alpha = panel.alphaValue

      // Paste and outside clicks can transfer focus before the 200 ms exit ends.
      panel.resignKey()
      panel.resignMain()
      XCTAssertFalse(panel.isKeyWindow)
      XCTAssertFalse(panel.isMainWindow)
      XCTAssertTrue(appearance(panel, selector), "Glass must remain active during the closing slide")
      XCTAssertEqual(panel.frame, frame)
      XCTAssertEqual(panel.alphaValue, alpha)

      panel.sizePreview = true
      XCTAssertFalse(appearance(panel, selector), "Settings size previews must keep their existing appearance")
      panel.orderOut(nil)
      XCTAssertFalse(panel.isVisible)
    #endif
  }

  func testReducedMotionUpdatesContentWithoutMovingTheHost() {
    let root = NSView(frame: NSRect(x: 0, y: 0, width: 1944, height: 302))
    let surface = NSView(frame: root.bounds)
    surface.wantsLayer = true
    root.addSubview(surface)
    PanelSlide.prepare(surface, hidden: true)
    XCTAssertEqual(surface.frame.origin.y, -302)
    var completed = false
    PanelSlide.animate(surface, show: true, duration: 0.15, curve: [0.2, 0.8, 0.2, 1], reduced: true) {
      completed = true
    }
    XCTAssertTrue(completed)
    XCTAssertEqual(surface.frame, root.bounds)
    XCTAssertNil(surface.layer?.animation(forKey: "position"))
    PanelSlide.animate(surface, show: false, duration: 0.2, curve: [0.42, 0, 0.58, 1], reduced: true) {}
    XCTAssertEqual(surface.frame.origin.y, -302)
    XCTAssertEqual(root.frame.origin, .zero)
  }

  func testNormalSlideAnimatesOnlyTheContentPosition() {
    let root = NSView(frame: NSRect(x: 0, y: 0, width: 1944, height: 302))
    let surface = NSView(frame: root.bounds)
    surface.wantsLayer = true
    root.addSubview(surface)
    PanelSlide.prepare(surface, hidden: true)
    PanelSlide.animate(surface, show: true, duration: 0.15, curve: [0.2, 0.8, 0.2, 1], reduced: false) {}
    let animation = surface.layer?.animation(forKey: "position") as? CABasicAnimation
    XCTAssertEqual(animation?.keyPath, "position")
    XCTAssertEqual(animation?.duration, 0.15)
    XCTAssertEqual(surface.frame, root.bounds)
    XCTAssertEqual(root.frame.origin, .zero)
    surface.layer?.removeAllAnimations()
  }

  func testLinkCardRemovesMediaAreaWhenLinkAutoPreviewIsDisabled() {
    _ = NSApplication.shared
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 260, height: 262))
    defer { view.releaseContent() }
    let card = PanelCard(
      hash: "link-compact", itemType: "Link", text: "https://example.com:8080/preview",
      source: "Safari", sourceIcon: "", remote: false, time: 0, color: "", favorite: false,
      tags: [], assetPath: "", animationPath: "", dimensions: "", mediaWidth: 0, mediaHeight: 0,
      displayTitle: "example.com:8080", displaySubtitle: "https://example.com:8080/preview",
      displaySymbol: "link", fileFormat: "", isGif: false, rich: [])

    view.configure(card, placeholder: "", media: PanelMedia(), scale: 1, chinese: true,
      query: "", selected: false, linkAutoPreview: true)
    view.needsLayout = true
    view.layoutSubtreeIfNeeded()
    XCTAssertTrue(view.linkMediaVisible)
    XCTAssertFalse(view.linkKindIconHidden)
    XCTAssertGreaterThan(view.linkTitleFrame.minY, 150)

    let cachedCard = PanelCard(
      hash: "link-compact-cached", itemType: "Link", text: "https://example.com/docs/guide",
      source: "Safari", sourceIcon: "", remote: false, time: 0, color: "", favorite: false,
      tags: [], assetPath: "/tmp/stale-link-preview.png", animationPath: "", dimensions: "",
      mediaWidth: 320, mediaHeight: 180, displayTitle: "Example Docs",
      displaySubtitle: "https://example.com/docs/guide", displaySymbol: "link", fileFormat: "",
      isGif: false, rich: [])
    view.configure(cachedCard, placeholder: "", media: PanelMedia(), scale: 1, chinese: true,
      query: "", selected: false, linkAutoPreview: false)
    view.needsLayout = true
    view.layoutSubtreeIfNeeded()
    XCTAssertFalse(view.linkMediaVisible)
    XCTAssertTrue(view.linkKindIconHidden)
    XCTAssertTrue(view.linkImageHidden)
    XCTAssertLessThan(view.linkTitleFrame.minY, 70)
    XCTAssertGreaterThan(view.linkSubtitleFrame.height, 40)
    XCTAssertGreaterThanOrEqual(view.linkSubtitleFrame.minY, view.linkTitleFrame.maxY)

    // 重新启用链接自动预览时，应恢复媒体区域与缓存缩略图可见状态
    view.configure(cachedCard, placeholder: "", media: PanelMedia(), scale: 1, chinese: true,
      query: "", selected: false, linkAutoPreview: true)
    view.needsLayout = true
    view.layoutSubtreeIfNeeded()
    XCTAssertTrue(view.linkMediaVisible)
    XCTAssertFalse(view.linkImageHidden)
    XCTAssertGreaterThan(view.linkTitleFrame.minY, 150)
  }

  func testAnimatedDismissReleasesKeyStatusBeforeSlideFinishes() throws {
    _ = NSApplication.shared
    let config = try JSONDecoder().decode(PanelConfiguration.self, from: Data("""
      {"session":1,"sizePreview":false,"language":"English","theme":"light","scale":1,
       "mousePasteMode":"single","hoverPreviewEnabled":false,"tabQuickSelectEnabled":true,
       "panelHeight":302,"horizontalBleed":0,"showDuration":0,"hideDuration":200,
       "showCurve":[],"hideCurve":[0.42,0,0.58,1],"developerReconfigure":true}
      """.utf8))
    dismissKeyStates = []
    let callbacks = VPastePanelCallbacks(abi_version: 1, request: { _, _ in }, set_key: { key in
      MainActor.assumeIsolated { dismissKeyStates.append(key) }
    })
    let controller = NativePanelController(callbacks: callbacks, config: config)
    defer { controller.dismiss(animated: false) }
    controller.present()
    let window = try XCTUnwrap(NSApp.windows.first { $0.delegate === controller })

    controller.dismiss(animated: true)
    XCTAssertFalse(window.isKeyWindow)
    XCTAssertEqual(dismissKeyStates.last, false)
  }
}
