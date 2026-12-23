import AppKit
import XCTest

@MainActor
final class NativePanelPasteQueueTests: XCTestCase {
  func testQueueGlyphsUseConfiguredTemplateSymbolsWithinTheirHitAreas() throws {
    let expected: [(PasteQueueGlyph, String)] = [
      (.close, "xmark"), (.reverse, "arrow.up.arrow.down"), (.more, "ellipsis"),
      (.grip, "line.3.horizontal"), (.remove, "trash"), (.undo, "arrow.uturn.backward"),
    ]
    for (glyph, name) in expected {
      XCTAssertEqual(glyph.rawValue, name)
      let image = try XCTUnwrap(glyph.image)
      let system = NSImage(systemSymbolName: name, accessibilityDescription: nil)
        ?? NSImage(systemSymbolName: "line.horizontal.3", accessibilityDescription: nil)
      let styled = try XCTUnwrap(system?.withSymbolConfiguration(.init(pointSize: 13.5, weight: .medium)))
      XCTAssertTrue(image.isTemplate)
      XCTAssertEqual(image.size, styled.size)
      XCTAssertGreaterThan(image.size.width, 0)
      XCTAssertGreaterThan(image.size.height, 0)
      XCTAssertLessThan(image.size.width, 32)
      XCTAssertLessThan(image.size.height, 32)
    }
  }

  func testQueueIndicatorIgnoresAnOlderInitialSnapshotAfterAnEvent() throws {
    var indicator = PanelPasteQueueIndicator()
    XCTAssertTrue(indicator.apply(active: true, revision: 12))
    XCTAssertFalse(indicator.apply(active: false, revision: 11))
    XCTAssertTrue(indicator.active)
    XCTAssertTrue(indicator.apply(active: false, revision: 13))
    XCTAssertFalse(indicator.active)
    XCTAssertTrue(indicator.apply(active: true, revision: 14))
    XCTAssertTrue(indicator.active)
  }

  func testPendingQueueSelectionRejectsOlderRepliesAndKeepsClickOrder() {
    var state = PanelPasteQueueIndicator()
    let first = PanelPasteQueueStatus(active: true, revision: 10, activationEpoch: 3,
      selectedHashes: ["b", "a"], selectionRevision: 4, selectionBusy: false)
    XCTAssertTrue(state.apply(first))
    XCTAssertEqual(state.selectedHashes, ["b", "a"])
    XCTAssertFalse(state.apply(PanelPasteQueueStatus(active: true, revision: 10, activationEpoch: 3,
      selectedHashes: ["b"], selectionRevision: 3, selectionBusy: false)))
    XCTAssertEqual(state.selectedHashes, ["b", "a"])
    XCTAssertTrue(state.apply(PanelPasteQueueStatus(active: false, revision: 11, activationEpoch: 4,
      selectedHashes: [], selectionRevision: 5, selectionBusy: false)))
    XCTAssertTrue(state.selectedHashes.isEmpty)
    XCTAssertFalse(state.active)
  }

  func testQueueFailureSurvivesUnrelatedStatusUpdatesUntilTheNextUserAction() {
    var state = PanelPasteQueueIndicator()
    let selected = PanelPasteQueueStatus(active: true, revision: 5, activationEpoch: 1,
      selectedHashes: ["a"], selectionRevision: 2, selectionBusy: false)
    XCTAssertTrue(state.apply(selected))
    state.reportError("Queue is full")
    XCTAssertTrue(state.apply(selected))
    XCTAssertEqual(state.error, "Queue is full")
    state.clearError()
    XCTAssertNil(state.error)
    state.reportError("Queue is full")
    XCTAssertTrue(state.apply(PanelPasteQueueStatus(active: false, revision: 6, activationEpoch: 2,
      selectedHashes: [], selectionRevision: 3, selectionBusy: false)))
    XCTAssertNil(state.error)
  }

  func testQueueFooterShowsCountDisablesDuplicateSubmissionAndReleasesAction() throws {
    let bar = PanelPasteQueueBar(scale: 0.8)
    var calls = 0
    bar.onAdd = { calls += 1 }
    bar.update(count: 2, busy: false)
    let button = try XCTUnwrap(descendants(of: bar).compactMap { $0 as? NSButton }.first)
    XCTAssertEqual(button.title, "Add 2 items")
    XCTAssertFalse(button.acceptsFirstResponder)
    button.performClick(nil)
    XCTAssertEqual(calls, 1)
    bar.update(count: 2, busy: true)
    XCTAssertFalse(button.isEnabled)
    bar.update(count: 0, busy: false)
    XCTAssertFalse(button.isEnabled)
    bar.releaseContent()
    XCTAssertNil(bar.onAdd)
  }

  func testQueueFooterFitsNativeControlsAsCountsAndPanelScaleChange() throws {
    for language in ["English", "Chinese"] {
      try useLanguage(language)
      for scale: CGFloat in [0.8, 0.9, 1] {
        let host = NSView(frame: NSRect(x: 0, y: 0, width: 720, height: 120))
        let bar = PanelPasteQueueBar(scale: scale)
        bar.translatesAutoresizingMaskIntoConstraints = false
        host.addSubview(bar)
        NSLayoutConstraint.activate([
          bar.centerXAnchor.constraint(equalTo: host.centerXAnchor),
          bar.centerYAnchor.constraint(equalTo: host.centerYAnchor),
        ])
        var firstWidth: CGFloat = 0
        for count in [0, 1, 7, 100, 12345] {
          bar.update(count: count, busy: false)
          host.layoutSubtreeIfNeeded()
          bar.layoutSubtreeIfNeeded()
          let views = descendants(of: bar)
          let button = try XCTUnwrap(views.compactMap { $0 as? NSButton }.first)
          for control in views.compactMap({ $0 as? NSControl }) {
            XCTAssertGreaterThanOrEqual(control.bounds.width, control.fittingSize.width)
            let rect = control.convert(control.bounds, to: bar)
            XCTAssertGreaterThanOrEqual(rect.minX, 8 * scale)
            XCTAssertLessThanOrEqual(rect.maxX, bar.bounds.width - 8 * scale)
          }
          let controls = views.compactMap { $0 as? NSControl }
            .map { $0.convert($0.bounds, to: bar) }.sorted { $0.minX < $1.minX }
          XCTAssertEqual(controls.count, 3)
          XCTAssertGreaterThan(controls[1].minX, controls[0].maxX)
          XCTAssertGreaterThan(controls[2].minX, controls[1].maxX)
          XCTAssertGreaterThanOrEqual(button.bounds.height, button.fittingSize.height)
          XCTAssertEqual(bar.frame.midX, host.bounds.midX, accuracy: 0.5)
          XCTAssertLessThanOrEqual(bar.frame.maxX, host.bounds.maxX)
          if count == 0 { firstWidth = bar.frame.width }
          if count == 12345 { XCTAssertGreaterThan(bar.frame.width, firstWidth) }
        }
      }
    }
  }

  func testQueueFooterSwitchesMaterialWithoutReplacingControls() throws {
    let bar = PanelPasteQueueBar(scale: 1)
    bar.reducedTransparency = false
    bar.frame = NSRect(x: 0, y: 0, width: 320, height: bar.intrinsicContentSize.height)
    bar.update(count: 1, busy: false)
    bar.layoutSubtreeIfNeeded()
    let material = try XCTUnwrap(bar.subviews.first)
    XCTAssertEqual(material.layer?.borderWidth ?? 0, 0)
    let add = try XCTUnwrap(descendants(of: bar).compactMap { $0 as? NSButton }.first)
    var submitted = false
    bar.onAdd = { submitted = true }

    bar.appearance = NSAppearance(named: .aqua)
    bar.reducedTransparency = true
    bar.layoutSubtreeIfNeeded()
    let opaque = try XCTUnwrap(bar.subviews.first)
    XCTAssertFalse(opaque === material)
    XCTAssertEqual(opaque.layer?.backgroundColor?.alpha, 1)
    XCTAssertEqual(opaque.layer?.borderWidth, 1)
    var expectedLightBorder: CGColor?
    bar.effectiveAppearance.performAsCurrentDrawingAppearance {
      expectedLightBorder = NSColor.separatorColor.cgColor
    }
    XCTAssertEqual(opaque.layer?.borderColor, expectedLightBorder)
    XCTAssertTrue(add.isDescendant(of: opaque))
    XCTAssertTrue(add.isEnabled)
    add.performClick(nil)
    XCTAssertTrue(submitted)

    // 切换深色外观时，降低透明度模式的外描边色应同步刷新。
    bar.appearance = NSAppearance(named: .darkAqua)
    bar.viewDidChangeEffectiveAppearance()
    var expectedDarkBorder: CGColor?
    bar.effectiveAppearance.performAsCurrentDrawingAppearance {
      expectedDarkBorder = NSColor.separatorColor.cgColor
    }
    XCTAssertEqual(opaque.layer?.borderColor, expectedDarkBorder)
    XCTAssertNotEqual(expectedLightBorder, expectedDarkBorder)

    bar.reducedTransparency = false
    bar.layoutSubtreeIfNeeded()
    let restored = try XCTUnwrap(bar.subviews.first)
    XCTAssertFalse(restored === opaque)
    XCTAssertTrue(type(of: restored) == type(of: material))
    XCTAssertEqual(restored.layer?.borderWidth ?? 0, 0)
    XCTAssertTrue(add.isDescendant(of: restored))
  }

  func testNarrowQueueFooterKeepsCountAndAddButtonFullyVisible() throws {
    for scale: CGFloat in [0.8, 0.9, 1] {
      let bar = PanelPasteQueueBar(scale: scale)
      bar.frame = NSRect(x: 0, y: 0, width: 228, height: bar.intrinsicContentSize.height)
      bar.reducedTransparency = true
      for count in [0, 1, 100] {
        bar.update(count: count, busy: false)
        bar.layoutSubtreeIfNeeded()
        let controls = descendants(of: bar).compactMap { $0 as? NSControl }
        let prompt = try XCTUnwrap(controls.first { ($0 as? NSTextField)?.stringValue.contains("Select") == true })
        let badge = try XCTUnwrap(controls.first { ($0 as? NSTextField)?.stringValue == String(count) })
        let button = try XCTUnwrap(controls.first { $0 is NSButton })
        XCTAssertLessThan(prompt.bounds.width, prompt.fittingSize.width)
        for control in [badge, button] {
          XCTAssertGreaterThanOrEqual(control.bounds.width, control.fittingSize.width)
          XCTAssertTrue(bar.bounds.contains(control.convert(control.bounds, to: bar)))
        }
        let badgeFrame = badge.convert(badge.bounds, to: bar)
        XCTAssertLessThan(prompt.convert(prompt.bounds, to: bar).maxX, badgeFrame.minX)
        XCTAssertLessThan(badgeFrame.maxX, button.convert(button.bounds, to: bar).minX)
      }
    }
  }

  private func descendants(of view: NSView) -> [NSView] {
    view.subviews.flatMap { [$0] + descendants(of: $0) }
  }

  func testQueueCardClickCannotPasteAndExternalDragDoesNotStart() throws {
    let view = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    view.queueSelectionMode = true
    view.singleClick = false
    var activations = 0
    var drags = 0
    view.activate = { activations += 1 }
    view.prepareDrag = { _ in drags += 1 }
    let down = try XCTUnwrap(NSEvent.mouseEvent(with: .leftMouseDown, location: NSPoint(x: 20, y: 20),
      modifierFlags: [], timestamp: 0, windowNumber: 0, context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
    let move = try XCTUnwrap(NSEvent.mouseEvent(with: .leftMouseDragged, location: NSPoint(x: 50, y: 20),
      modifierFlags: [], timestamp: 0.1, windowNumber: 0, context: nil, eventNumber: 1, clickCount: 1, pressure: 1))
    let up = try XCTUnwrap(NSEvent.mouseEvent(with: .leftMouseUp, location: NSPoint(x: 20, y: 20),
      modifierFlags: [], timestamp: 0.2, windowNumber: 0, context: nil, eventNumber: 2, clickCount: 1, pressure: 0))
    view.mouseDown(with: down)
    view.mouseDragged(with: move)
    view.mouseUp(with: up)
    XCTAssertEqual(drags, 0)
    XCTAssertEqual(activations, 0, "Dragging to scroll must not toggle a card")
    view.mouseDown(with: down)
    view.mouseUp(with: up)
    XCTAssertEqual(activations, 1, "Queue selection must ignore the ordinary double-click preference")
    view.selected = true
    XCTAssertTrue(view.queueCheckVisible)
    view.selected = false
    XCTAssertFalse(view.queueCheckVisible)
    view.releaseContent()
    XCTAssertFalse(view.queueCheckVisible)
  }

  func testToolbarForwardsQueueActionAndReleasesItOnClose() throws {
    let toolbar = PanelToolbar(frame: NSRect(x: 0, y: 0, width: 1080, height: 48))
    toolbar.configure(scale: 1, search: NSSearchField())
    let content = try XCTUnwrap(toolbar.subviews.first as? PanelToolbarContent)
    var calls = 0
    toolbar.onPasteQueue = { calls += 1 }
    content.onPasteQueue?()
    XCTAssertEqual(calls, 1)
    toolbar.setQueueActive(true)
    toolbar.releaseContent()
    content.onPasteQueue?()
    XCTAssertEqual(calls, 1)
    XCTAssertNil(toolbar.onPasteQueue)
  }

  @available(macOS 12.0, *)
  func testSwiftUIQueueIndicatorDoesNotChangeSelectionAndReleasesAction() {
    let state = PanelToolbarState(scale: 1, search: NSSearchField())
    state.selected = 1
    var calls = 0
    state.onPasteQueue = { calls += 1 }
    state.queueActive = true
    XCTAssertEqual(state.selected, 1)
    state.onPasteQueue?()
    XCTAssertEqual(calls, 1)
    state.close()
    state.onPasteQueue?()
    XCTAssertEqual(calls, 1)
  }

  func testAppKitQueueButtonTracksStateAndDoesNotOverlapSettings() throws {
    for scale: CGFloat in [0.8, 0.9, 1] {
      let toolbar = PanelLegacyToolbar(frame: NSRect(x: 0, y: 0, width: 1080, height: 48 * scale))
      toolbar.configure(scale: scale, search: NSSearchField())
      toolbar.layoutSubtreeIfNeeded()
      let queue = try XCTUnwrap(toolbar.subviews.compactMap { $0 as? PanelIconButton }
        .first { $0.accessibilityLabel() == "Open paste queue" })
      let settings = try XCTUnwrap(toolbar.subviews.compactMap { $0 as? PanelIconButton }
        .first { $0.accessibilityLabel() == "Settings" })
      XCTAssertLessThanOrEqual(queue.frame.maxX, settings.frame.minX)
      XCTAssertFalse(queue.acceptsFirstResponder)
      var calls = 0
      toolbar.onPasteQueue = { calls += 1 }
      queue.performClick(nil)
      XCTAssertEqual(calls, 1)
      toolbar.setQueueActive(true)
      XCTAssertTrue(queue.active)
      XCTAssertEqual(queue.accessibilityLabel(), "Close paste queue")
      toolbar.setQueueActive(false)
      XCTAssertFalse(queue.active)
      toolbar.releaseContent()
      queue.performClick(nil)
      XCTAssertEqual(calls, 1)
    }
  }
}

@MainActor
final class NativePasteQueueWindowTests: XCTestCase {
  func testDragInsertionUsesRowCentersIncludingTheLastSlot() {
    let rows = [
      NSRect(x: 0, y: 0, width: 360, height: 64),
      NSRect(x: 0, y: 64, width: 360, height: 64),
    ]
    XCTAssertEqual(NativePasteQueueWindow.insertionSlot(y: 31, rows: rows), 0)
    XCTAssertEqual(NativePasteQueueWindow.insertionSlot(y: 48, rows: rows), 1)
    XCTAssertEqual(NativePasteQueueWindow.insertionSlot(y: 100, rows: rows), 2)
  }

  func testMouseDragPreviewsTwoPositionsAndOnlyCommitsOnValidRelease() throws {
    _ = NSApplication.shared
    var committed: [[String]] = []
    let queue = NativePasteQueueWindow {
      if let hashes = $0["hashes"] as? [String] { committed.append(hashes) }
    }
    defer { queue.hide() }
    var snapshot = try JSONDecoder().decode(NativePasteQueueSnapshot.self, from: Data("""
      {"active":true,"busy":false,"capacity":100,"epoch":2,"revision":5,"language":"English",
       "theme":"light","items":[{"hash":"a","kind":"Text","title":"Duplicate"},
       {"hash":"b","kind":"Text","title":"Duplicate"},{"hash":"c","kind":"Text","title":"Synthetic C"}]}
      """.utf8))
    queue.apply(snapshot)
    queue.order(x: 100, y: 100, width: 360, height: 448)
    let root = try XCTUnwrap(queue.window.contentView)
    root.layoutSubtreeIfNeeded()
    func preview() -> NSImageView? { root.subviews.compactMap { $0 as? NSImageView }.first }
    func assertPreviewCleared() {
      XCTAssertNil(preview())
      for row in 0..<queue.table.numberOfRows {
        XCTAssertEqual(queue.table.view(atColumn: 0, row: row, makeIfNecessary: true)?.alphaValue, 1)
      }
    }
    func order() -> [String] {
      (0..<queue.table.numberOfRows).compactMap {
        queue.table.view(atColumn: 0, row: $0, makeIfNecessary: true)?
          .subviews.last?.identifier?.rawValue
      }
    }
    func nextLabels() -> [Int] {
      (0..<queue.table.numberOfRows).filter {
        guard let cell = queue.table.view(atColumn: 0, row: $0, makeIfNecessary: true),
          let button = cell.subviews.dropFirst().first as? NSButton else { return false }
        return button.accessibilityLabel()?.hasSuffix(", Next") == true
      }
    }
    func finishAnimation() {
      // Let AppKit finish moving the cells before pressing another grip.
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.2))
    }
    var eventNumber = 0
    @discardableResult
    func mouse(_ type: NSEvent.EventType, row: Int, x: CGFloat = 17) throws -> NSPoint {
      eventNumber += 1
      let location = queue.table.convert(NSPoint(x: x, y: queue.table.rect(ofRow: row).midY + 6), to: nil)
      let event = try XCTUnwrap(NSEvent.mouseEvent(with: type, location: location,
        modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
        windowNumber: queue.window.windowNumber, context: nil, eventNumber: eventNumber,
        clickCount: 1, pressure: type == .leftMouseUp ? 0 : 1))
      NSApp.sendEvent(event)
      return root.convert(location, from: nil)
    }

    try mouse(.leftMouseDown, row: 0)
    try mouse(.leftMouseUp, row: 0)
    XCTAssertTrue(queue.window.canBecomeKey)
    XCTAssertEqual((queue.window.firstResponder as? NSButton)?.accessibilityLabel(), "Drag to reorder")
    queue.window.sendEvent(try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero,
      modifierFlags: [], timestamp: 0, windowNumber: queue.window.windowNumber, context: nil,
      characters: "\u{f701}", charactersIgnoringModifiers: "\u{f701}", isARepeat: false, keyCode: 125)))
    XCTAssertEqual(committed, [["b", "a", "c"]])
    committed.removeAll()

    try mouse(.mouseMoved, row: 0)
    XCTAssertEqual(NSCursor.current, .openHand)
    try mouse(.mouseMoved, row: 0, x: 100)
    XCTAssertEqual(NSCursor.current, .pointingHand)
    let original = try XCTUnwrap(queue.table.view(atColumn: 0, row: 0, makeIfNecessary: true))
    let frame = original.convert(original.bounds, to: root)
    let down = try mouse(.leftMouseDown, row: 0)
    XCTAssertNil(preview())
    XCTAssertEqual(order(), ["a", "b", "c"])
    let first = try mouse(.leftMouseDragged, row: 1)
    XCTAssertEqual(NSCursor.current, .closedHand)
    XCTAssertEqual(order(), ["b", "a", "c"])
    let ghost = try XCTUnwrap(preview())
    XCTAssertEqual(ghost.identifier?.rawValue, "a")
    XCTAssertNotNil(ghost.image)
    XCTAssertEqual(ghost.layer?.cornerRadius, 8)
    XCTAssertNotNil(ghost.layer?.shadowPath)
    XCTAssertGreaterThan(ghost.layer?.shadowOpacity ?? 0, 0)
    XCTAssertEqual(ghost.layer?.masksToBounds, false)
    XCTAssertGreaterThan(ghost.alphaValue, 0)
    XCTAssertLessThan(ghost.alphaValue, 1)
    XCTAssertNil(ghost.hitTest(first))
    XCTAssertEqual(original.alphaValue, 0)
    XCTAssertEqual(ghost.frame.minX, frame.minX + first.x - down.x, accuracy: 0.5)
    XCTAssertEqual(ghost.frame.minY, frame.minY + first.y - down.y, accuracy: 0.5)
    let second = try mouse(.leftMouseDragged, row: 2, x: 52)
    XCTAssertTrue(preview() === ghost)
    XCTAssertEqual(ghost.frame.minX, frame.minX + second.x - down.x, accuracy: 0.5)
    XCTAssertEqual(ghost.frame.minY, frame.minY + second.y - down.y, accuracy: 0.5)
    XCTAssertEqual(order(), ["b", "c", "a"])
    XCTAssertEqual(nextLabels(), [0])
    XCTAssertTrue(committed.isEmpty)
    try mouse(.leftMouseUp, row: 2, x: -30)
    assertPreviewCleared()
    XCTAssertEqual(order(), ["a", "b", "c"])
    XCTAssertTrue(committed.isEmpty)
    finishAnimation()

    try mouse(.leftMouseDown, row: 0)
    try mouse(.leftMouseDragged, row: 2)
    let escape = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
      timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: queue.window.windowNumber,
      context: nil, characters: "\u{1b}", charactersIgnoringModifiers: "\u{1b}",
      isARepeat: false, keyCode: 53))
    NSApp.sendEvent(escape)
    assertPreviewCleared()
    try mouse(.leftMouseUp, row: 2)
    XCTAssertEqual(order(), ["a", "b", "c"])
    XCTAssertTrue(committed.isEmpty)
    finishAnimation()

    try mouse(.leftMouseDown, row: 0)
    try mouse(.leftMouseDragged, row: 2)
    snapshot.revision += 1
    queue.apply(snapshot)
    XCTAssertEqual(order(), ["b", "c", "a"])
    try mouse(.leftMouseUp, row: 2)
    assertPreviewCleared()
    XCTAssertEqual(committed, [["b", "c", "a"]])
    snapshot.items.append(snapshot.items.removeFirst())
    snapshot.revision += 1
    queue.apply(snapshot)
    XCTAssertEqual(order(), ["b", "c", "a"])
    finishAnimation()

    try mouse(.leftMouseDown, row: 0)
    try mouse(.leftMouseDragged, row: 2)
    XCTAssertEqual(order(), ["c", "a", "b"])
    snapshot.items.removeLast()
    snapshot.revision += 1
    queue.apply(snapshot)
    try mouse(.leftMouseUp, row: 1)
    XCTAssertEqual(order(), ["b", "c"])
    XCTAssertEqual(committed.count, 1)
    finishAnimation()

    try mouse(.leftMouseDown, row: 0)
    try mouse(.leftMouseDragged, row: 1)
    XCTAssertNotNil(preview())
    queue.hide()
    assertPreviewCleared()
    XCTAssertEqual(order(), ["b", "c"])
    XCTAssertEqual(committed.count, 1)
  }

  func testHoverAddsFeedbackOnlyToTheRemoveButtonInANonKeyQueue() throws {
    _ = NSApplication.shared
    let queue = NativePasteQueueWindow { _ in }
    defer { queue.hide() }
    let snapshot = try JSONDecoder().decode(NativePasteQueueSnapshot.self, from: Data("""
      {"active":true,"busy":false,"capacity":100,"epoch":2,"revision":5,"language":"English",
       "theme":"light","items":[{"hash":"a","kind":"Text","title":"Synthetic A"},
       {"hash":"b","kind":"Text","title":"Synthetic B"}]}
      """.utf8))
    queue.apply(snapshot)
    queue.order(x: 100, y: 100, width: 360, height: 448)
    queue.window.contentView?.layoutSubtreeIfNeeded()
    XCTAssertFalse(queue.window.isKeyWindow)
    let cell = try XCTUnwrap(queue.table.view(atColumn: 0, row: 0, makeIfNecessary: true))
    let controls = cell.subviews.compactMap { $0 as? NSButton }
    XCTAssertEqual(controls.count, 3)
    cell.layoutSubtreeIfNeeded()
    let grip = try XCTUnwrap(controls.first)
    let paste = try XCTUnwrap(controls.dropFirst().first)
    let remove = try XCTUnwrap(controls.last)
    func drawing(_ view: NSView) throws -> Data {
      let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
      view.cacheDisplay(in: view.bounds, to: bitmap)
      return try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
    }
    func move(_ point: NSPoint) throws {
      let event = try XCTUnwrap(NSEvent.mouseEvent(with: .mouseMoved, location: point,
        modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: queue.window.windowNumber,
        context: nil, eventNumber: 141, clickCount: 0, pressure: 0))
      NSApp.sendEvent(event)
    }
    let neighbor = try XCTUnwrap(queue.table.view(atColumn: 0, row: 1, makeIfNecessary: true))
    let inactiveRow = try drawing(cell)
    let inactiveNeighbor = try drawing(neighbor)
    let inactiveRemove = try drawing(remove)
    try move(paste.convert(NSPoint(x: 1, y: paste.bounds.midY), to: nil))
    XCTAssertEqual(NSCursor.current, .pointingHand)
    let hoveredRow = try drawing(cell)
    XCTAssertNotEqual(hoveredRow, inactiveRow)
    XCTAssertEqual(try drawing(neighbor), inactiveNeighbor)
    XCTAssertNotEqual(try drawing(remove), inactiveRemove)
    try move(grip.convert(NSPoint(x: grip.bounds.maxX - 1, y: grip.bounds.midY), to: nil))
    XCTAssertEqual(NSCursor.current, .openHand)
    XCTAssertEqual(try drawing(cell), hoveredRow)
    let revealedRemove = try drawing(remove)
    let hoveredPaste = try drawing(paste)
    let hoveredGrip = try drawing(grip)
    try move(remove.convert(NSPoint(x: 1, y: remove.bounds.midY), to: nil))
    XCTAssertEqual(NSCursor.current, .pointingHand)
    XCTAssertNotEqual(try drawing(remove), revealedRemove)
    XCTAssertEqual(try drawing(paste), hoveredPaste)
    XCTAssertEqual(try drawing(grip), hoveredGrip)
    try move(grip.convert(NSPoint(x: grip.bounds.maxX - 1, y: grip.bounds.midY), to: nil))
    XCTAssertEqual(NSCursor.current, .openHand)
    XCTAssertEqual(try drawing(cell), hoveredRow)
    try move(neighbor.convert(NSPoint(x: 100, y: neighbor.bounds.midY), to: nil))
    XCTAssertEqual(try drawing(cell), inactiveRow)
    XCTAssertNotEqual(try drawing(neighbor), inactiveNeighbor)
    try move(NSPoint(x: 3, y: 3))
    XCTAssertEqual(NSCursor.current, .arrow)
    XCTAssertEqual(try drawing(neighbor), inactiveNeighbor)
    XCTAssertEqual(try drawing(remove), inactiveRemove)
    remove.isEnabled = false
    let disabledRemove = try drawing(remove)
    try move(remove.convert(NSPoint(x: remove.bounds.midX, y: remove.bounds.midY), to: nil))
    XCTAssertEqual(NSCursor.current, .arrow)
    XCTAssertEqual(try drawing(remove), disabledRemove)
  }

  func testRemovalAndUndoKeepSurvivingCellsAndNextLabel() throws {
    _ = NSApplication.shared
    var actions: [[String: Any]] = []
    let queue = NativePasteQueueWindow { actions.append($0) }
    defer { queue.hide() }
    var state = try JSONDecoder().decode(NativePasteQueueSnapshot.self, from: Data("""
      {"active":true,"busy":false,"capacity":100,"epoch":2,"revision":5,"language":"English",
       "theme":"light","items":[{"hash":"a","kind":"Text","title":"Synthetic A"},
       {"hash":"b","kind":"Text","title":"Synthetic B"},{"hash":"c","kind":"Text","title":"Synthetic C"}]}
      """.utf8))
    queue.apply(state)
    queue.order(x: 100, y: 100, width: 360, height: 448)
    let root = try XCTUnwrap(queue.window.contentView)
    root.layoutSubtreeIfNeeded()
    func cell(_ row: Int) throws -> NSView {
      try XCTUnwrap(queue.table.view(atColumn: 0, row: row, makeIfNecessary: true))
    }
    func button(in view: NSView, named label: String) -> NSButton? {
      if let button = view as? NSButton, button.accessibilityLabel() == label { return button }
      return view.subviews.lazy.compactMap { button(in: $0, named: label) }.first
    }
    let b = try cell(1)
    let c = try cell(2)
    let remove = try XCTUnwrap(button(in: try cell(0), named: "Remove from queue"))
    remove.performClick(nil)
    XCTAssertEqual(actions.last?["hash"] as? String, "a")
    let a = state.items.removeFirst()
    state.revision += 1
    state.removalUndo = state.revision
    queue.apply(state)
    XCTAssertTrue(try cell(0) === b)
    XCTAssertTrue(try cell(1) === c)
    XCTAssertNotNil(button(in: b, named: "Synthetic B, Next"))
    let undo = try XCTUnwrap(button(in: root, named: "Restore to queue"))
    XCTAssertFalse(undo.isHidden)
    undo.performClick(nil)
    XCTAssertEqual(actions.last?["op"] as? String, "undo-remove")
    XCTAssertEqual(actions.last?["removalUndo"] as? UInt64, state.removalUndo)
    state.items.insert(a, at: 0)
    state.revision += 1
    state.removalUndo = nil
    queue.apply(state)
    XCTAssertTrue(try cell(1) === b)
    XCTAssertTrue(try cell(2) === c)
    XCTAssertNotNil(button(in: try cell(0), named: "Synthetic A, Next"))
    XCTAssertTrue(undo.isHidden)
    XCTAssertEqual(queue.table.enclosingScrollView?.contentView.bounds.minY, 0)
  }

  func testClearConfirmationClipsOnlyTheQueueHostAndTracksTheSurfaceLayout() throws {
    _ = NSApplication.shared
    let queue = NativePasteQueueWindow { _ in }
    defer { queue.hide() }
    let snapshot = try JSONDecoder().decode(NativePasteQueueSnapshot.self, from: Data("""
      {"active":true,"busy":false,"capacity":100,"epoch":2,"revision":5,"language":"English",
       "theme":"light","items":[{"hash":"a","kind":"Text","title":"Synthetic A"}]}
      """.utf8))
    queue.apply(snapshot)
    queue.order(x: 100, y: 100, width: 360, height: 448)
    let root = try XCTUnwrap(queue.window.contentView)
    let surface = try XCTUnwrap(root.subviews.first)
    let frame = try XCTUnwrap(root.superview)
    root.layoutSubtreeIfNeeded()
    let mask = try XCTUnwrap(frame.layer?.mask)
    XCTAssertTrue(NSApp.sendAction(NSSelectorFromString("clearQueue"), to: queue, from: nil))
    let sheet = try XCTUnwrap(queue.window.attachedSheet)
    XCTAssertEqual(mask.frame, surface.convert(surface.bounds, to: frame))
    XCTAssertEqual(mask.cornerRadius, surface.layer?.cornerRadius)
    XCTAssertFalse(sheet.contentView?.superview?.layer?.mask === mask)
    queue.window.setContentSize(NSSize(width: 410, height: 510))
    root.layoutSubtreeIfNeeded()
    XCTAssertEqual(mask.frame, surface.convert(surface.bounds, to: frame))
    XCTAssertEqual(mask.frame.size, NSSize(width: 390, height: 490))
    queue.window.endSheet(sheet, returnCode: .alertSecondButtonReturn)
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.5))
    XCTAssertTrue(frame.layer?.mask === mask)

    XCTAssertTrue(NSApp.sendAction(NSSelectorFromString("clearQueue"), to: queue, from: nil))
    XCTAssertNotNil(queue.window.attachedSheet)
    queue.hide()
    queue.hide()
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.5))
    XCTAssertNil(queue.window.attachedSheet)
    XCTAssertTrue(frame.layer?.mask === mask)
  }

  func testQueueWindowUsesLiveNativeControlsAndRejectsStaleSnapshots() throws {
    _ = NSApplication.shared
    var actions: [[String: Any]] = []
    let queue = NativePasteQueueWindow { actions.append($0) }
    defer { queue.hide() }
    let table = String(decoding: try JSONSerialization.data(withJSONObject: nativeLabels("Chinese")), as: UTF8.self)
    let snapshot = try JSONDecoder().decode(NativePasteQueueSnapshot.self, from: Data("""
      {"active":true,"busy":false,"capacity":100,"epoch":2,"revision":5,"language":"Chinese","labels":\(table),
       "theme":"dark","items":[{"hash":"a","kind":"Text","title":"Synthetic A"}]}
      """.utf8))
    queue.apply(snapshot)
    queue.order(x: 100, y: 100, width: 360, height: 448)
    XCTAssertTrue(queue.window.isVisible)
    XCTAssertFalse(queue.window.canBecomeKey)
    XCTAssertTrue(queue.window.hasShadow)
    XCTAssertEqual(queue.table.numberOfRows, 1)
    XCTAssertEqual(queue.window.appearance?.name, .darkAqua)
    XCTAssertEqual(queue.window.title, "粘贴队列")
    let root = try XCTUnwrap(queue.window.contentView)
    root.layoutSubtreeIfNeeded()
    func controls(in view: NSView) -> [NSButton] {
      if let button = view as? NSButton { return [button] }
      return view.subviews.flatMap(controls(in:))
    }
    let exit = try XCTUnwrap(controls(in: root).first { $0.accessibilityLabel() == "退出粘贴队列" })
    XCTAssertEqual(exit.bounds.size, NSSize(width: 32, height: 32))
    XCTAssertFalse(exit.isBordered)
    exit.performClick(nil)
    XCTAssertEqual(actions.last?["op"] as? String, "close")
    func labels(in view: NSView) -> [NSTextField] {
      if let label = view as? NSTextField { return [label] }
      return view.subviews.flatMap(labels(in:))
    }
    let next = try XCTUnwrap(labels(in: root).first { $0.stringValue == "下一项" })
    XCTAssertEqual(next.font, .systemFont(ofSize: 10, weight: .semibold))
    let nextColor: NSColor = PanelDisplayOptions.system.reducedTransparency ? .labelColor : PanelStyle.accent(next)
    XCTAssertEqual(next.textColor, nextColor)
    XCTAssertGreaterThan(next.superview?.bounds.width ?? 0, next.fittingSize.width)
    let surface = try XCTUnwrap(root.subviews.first)
    let material = try XCTUnwrap(surface.subviews.first)
    #if VPASTE_LIQUID_GLASS_SDK
    if #available(macOS 26.0, *) {
      XCTAssertTrue(material is NSGlassEffectView)
    } else {
      XCTAssertTrue(material is NSVisualEffectView)
    }
    #else
    XCTAssertTrue(material is NSVisualEffectView)
    #endif
    XCTAssertEqual(surface.frame, NSRect(x: 10, y: 10, width: 340, height: 428))
    let firstRow = queue.table.convert(queue.table.rect(ofRow: 0), to: root)
    XCTAssertEqual(root.bounds.size, NSSize(width: 360, height: 448))
    XCTAssertEqual(firstRow.minX, 11, accuracy: 0.5)
    XCTAssertEqual(root.bounds.height - firstRow.maxY, 66, accuracy: 0.5)
    XCTAssertEqual(firstRow.height, 67, accuracy: 0.5)
    var stale = snapshot
    stale.revision = 4
    stale.items = []
    queue.apply(stale)
    XCTAssertEqual(queue.table.numberOfRows, 1)
    let cell = try XCTUnwrap(queue.table.view(atColumn: 0, row: 0, makeIfNecessary: true))
    let handle = try XCTUnwrap(cell.subviews.first as? NSButton)
    let remove = try XCTUnwrap(cell.subviews.last as? NSButton)
    cell.layoutSubtreeIfNeeded()
    XCTAssertEqual(handle.frame.width, 34)
    XCTAssertEqual(remove.frame.width, 32)
    XCTAssertEqual(remove.convert(remove.bounds, to: root).midX, 325, accuracy: 0.5)
    remove.performClick(nil)
    XCTAssertEqual(actions.last?["op"] as? String, "remove")
    XCTAssertEqual(actions.last?["hash"] as? String, "a")
    XCTAssertEqual(actions.last?["epoch"] as? UInt64, 2)
    queue.hide()
    XCTAssertFalse(queue.window.isVisible)
  }

  func testDeveloperCompatibilityMaterialTogglesQueueSurfaceAndBarWithoutDroppingState() throws {
    _ = NSApplication.shared
    let bar = PanelPasteQueueBar(scale: 1, liquidGlass: false)
    bar.frame = NSRect(x: 0, y: 0, width: 320, height: 48)
    bar.reducedTransparency = false
    bar.layoutSubtreeIfNeeded()
    XCTAssertEqual((bar.subviews.first as? NSVisualEffectView)?.material, .popover)
    bar.reducedTransparency = true
    bar.layoutSubtreeIfNeeded()
    XCTAssertFalse(bar.subviews.first is NSVisualEffectView)
    XCTAssertEqual(bar.subviews.first?.layer?.borderWidth, 1)
    bar.reducedTransparency = false
    bar.layoutSubtreeIfNeeded()
    XCTAssertEqual((bar.subviews.first as? NSVisualEffectView)?.material, .popover)

    let queue = NativePasteQueueWindow { _ in }
    defer { queue.hide() }
    var snapshot = try JSONDecoder().decode(NativePasteQueueSnapshot.self, from: Data("""
      {"active":true,"busy":false,"capacity":100,"epoch":3,"revision":2,"language":"English",
       "theme":"light","items":[{"hash":"a","kind":"Text","title":"Keep me"}],
       "developerCompatibilityMaterial":false}
      """.utf8))
    queue.apply(snapshot)
    queue.order(x: 100, y: 100, width: 360, height: 448)
    let root = try XCTUnwrap(queue.window.contentView)
    let surface = try XCTUnwrap(root.subviews.first)
    for compatibility in [false, true, false] {
      snapshot.developerCompatibilityMaterial = compatibility
      queue.apply(snapshot)
      root.layoutSubtreeIfNeeded()
      #if VPASTE_NATIVE_DEBUG
        let expectedGlass = PanelToolbarMaterial.liquidGlass && !compatibility
      #else
        let expectedGlass = PanelToolbarMaterial.liquidGlass
      #endif
      let material = try XCTUnwrap(surface.subviews.first)
      XCTAssertEqual(material is NSVisualEffectView, !expectedGlass)
      #if VPASTE_LIQUID_GLASS_SDK
        if #available(macOS 26.0, *) {
          XCTAssertEqual(material is NSGlassEffectView, expectedGlass)
        }
      #endif
      XCTAssertEqual(queue.table.numberOfRows, 1)
      XCTAssertEqual(surface.frame, NSRect(x: 10, y: 10, width: 340, height: 428))
    }
  }

  func testPasteQueueHandleResetCursorRectsHandlesScrolledOffscreenRow() throws {
    _ = NSApplication.shared
    let queue = NativePasteQueueWindow { _ in }
    defer { queue.hide() }
    let items = (0..<12).map { index in
      ["hash": "h\(index)", "kind": "Text", "title": "Item \(index)"]
    }
    let data = try JSONSerialization.data(withJSONObject: [
      "active": true, "busy": false, "capacity": 100, "epoch": 4, "revision": 3,
      "language": "English", "theme": "light", "items": items,
    ])
    let snapshot = try JSONDecoder().decode(NativePasteQueueSnapshot.self, from: data)
    queue.apply(snapshot)
    queue.order(x: 100, y: 100, width: 360, height: 448)
    queue.window.contentView?.layoutSubtreeIfNeeded()
    let cell = try XCTUnwrap(queue.table.view(atColumn: 0, row: 0, makeIfNecessary: true))
    let handle = try XCTUnwrap(cell.subviews.first as? NSButton)
    cell.layoutSubtreeIfNeeded()
    XCTAssertTrue(handle.isEnabled)

    // 1. 句柄可见时正常注册 openHand 光标区域。
    XCTAssertFalse(handle.visibleRect.isNull)
    XCTAssertFalse(handle.visibleRect.isEmpty)
    queue.window.invalidateCursorRects(for: handle)
    handle.resetCursorRects()

    // 2. 将真实的 PasteQueueHandle 放入滚动容器并完全滚出可见区域（bounds 与 visibleRect 相交为 CGRect.null 或空），
    //    触发 resetCursorRects 不应抛异常崩溃。
    let clipWindow = NSWindow(
      contentRect: NSRect(x: 0, y: 0, width: 120, height: 100),
      styleMask: .borderless, backing: .buffered, defer: false)
    let clipScroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 120, height: 100))
    let document = NSView(frame: NSRect(x: 0, y: 0, width: 120, height: 400))
    handle.removeFromSuperview()
    handle.translatesAutoresizingMaskIntoConstraints = true
    handle.frame = NSRect(x: 0, y: 0, width: 34, height: 67)
    document.addSubview(handle)
    clipScroll.documentView = document
    clipWindow.contentView = clipScroll
    clipWindow.orderBack(nil)
    defer { clipWindow.orderOut(nil); clipWindow.contentView = nil }
    clipScroll.layoutSubtreeIfNeeded()
    clipScroll.contentView.setBoundsOrigin(NSPoint(x: 0, y: 200))
    clipScroll.reflectScrolledClipView(clipScroll.contentView)
    XCTAssertNotNil(handle.window)
    let offscreenRect = handle.bounds.intersection(handle.visibleRect)
    XCTAssertTrue(offscreenRect.isNull || offscreenRect.isEmpty,
      "Expected offscreen handle rect to be null or empty, got \(offscreenRect)")
    clipWindow.invalidateCursorRects(for: handle)
    handle.resetCursorRects()
  }
}
