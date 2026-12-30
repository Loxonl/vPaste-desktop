import AppKit
import XCTest

@MainActor
private var searchRequests: [[String: Any]] = []

@MainActor
private final class SearchCellWithoutCancelButton: NSSearchFieldCell {
  override func cancelButtonRect(forBounds rect: NSRect) -> NSRect { .zero }
}

@MainActor
final class NativePanelSearchTests: XCTestCase {
  func testEmptySearchWithoutCancelButtonStillLaysOutTheFieldEditor() throws {
    _ = NSApplication.shared
    let window = NativeHistoryPanel(dockedFrame: NSRect(x: 100, y: 100, width: 300, height: 60))
    defer { window.close() }
    let search = PanelSearchField(frame: NSRect(x: 20, y: 10, width: 240, height: 36))
    let cell = SearchCellWithoutCancelButton(textCell: "")
    cell.font = search.font
    cell.isEditable = true
    cell.isSelectable = true
    cell.isScrollable = true
    cell.usesSingleLineMode = true
    search.cell = cell
    window.contentView?.addSubview(search)
    window.makeKeyAndOrderFront(nil)
    XCTAssertTrue(window.makeFirstResponder(search))
    let editor = try XCTUnwrap(search.currentEditor() as? NSTextView)
    let clip = try XCTUnwrap(editor.superview as? NSClipView)
    let expected = cell.drawingRect(forBounds: search.bounds)
    XCTAssertFalse(expected.isEmpty)
    clip.frame = expected.offsetBy(dx: 0, dy: 2)
    search.layoutFieldEditor()
    XCTAssertEqual(clip.frame, expected)
    XCTAssertEqual(editor.frame, NSRect(origin: .zero, size: expected.size))
  }

  func testPreviewFailureSurvivesViewportRefreshUntilAnotherCardIsSelected() throws {
    try withPanel(hashes: ["A", "B"]) { controller, search, _ in
      let window = try XCTUnwrap(search.window as? NativeHistoryPanel)
      let content = try XCTUnwrap(window.contentView)
      let footer = try XCTUnwrap(allViews(content).compactMap { $0 as? NSTextField }.first {
        $0.stringValue.hasPrefix("Native preview")
      })

      _ = window.keyHandler?(try key(49, characters: " ", window: window))
      let request = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "preview-toggle" })
      reply(controller, request, data: [:], error: "fixture preview source missing")
      XCTAssertTrue(footer.stringValue.contains("fixture preview source missing"))

      let viewportUpdated = expectation(description: "Refresh the viewport after the footer appears")
      DispatchQueue.main.async { viewportUpdated.fulfill() }
      wait(for: [viewportUpdated], timeout: 1)
      XCTAssertTrue(footer.stringValue.contains("fixture preview source missing"))

      _ = window.keyHandler?(try key(124, characters: "", window: window))
      XCTAssertFalse(footer.stringValue.contains("fixture preview source missing"))
    }
  }

  func testLatePreviewFailureDoesNotReplaceFeedbackForNewerRequest() throws {
    try withPanel(hashes: ["A", "B"]) { controller, search, _ in
      let window = try XCTUnwrap(search.window as? NativeHistoryPanel)
      let content = try XCTUnwrap(window.contentView)
      let space = try key(49, characters: " ", window: window)
      _ = window.keyHandler?(space)
      let first = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "preview-toggle" })
      _ = window.keyHandler?(try key(124, characters: "", window: window))
      _ = window.keyHandler?(space)
      let next = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "preview-toggle" })
      XCTAssertEqual(first["hash"] as? String, "A")
      XCTAssertEqual(next["hash"] as? String, "B")

      reply(controller, next, data: [:])
      reply(controller, first, data: [:], error: "fixture expired preview")
      XCTAssertFalse(allViews(content).compactMap { $0 as? NSTextField }.contains {
        $0.stringValue.contains("fixture expired preview")
      })
    }
  }

  func testSearchKeepsItsEditorAcrossMaterialChangesAndEscapeClearsBeforeClosing() throws {
    try withPanel { controller, search, editor in
      let window = try XCTUnwrap(search.window as? NativeHistoryPanel)
      let content = try XCTUnwrap(window.contentView)
      let toolbar = try XCTUnwrap(allViews(content).compactMap { $0 as? PanelToolbar }.first)
      let capsule = try XCTUnwrap(search.superview)
      let cell = try XCTUnwrap(search.cell as? NSSearchFieldCell)
      let editorRect = editor.convert(editor.bounds, to: search)
      XCTAssertGreaterThanOrEqual(editorRect.minX, cell.searchButtonRect(forBounds: search.bounds).maxX - 1)
      XCTAssertLessThanOrEqual(editorRect.maxX, cell.cancelButtonRect(forBounds: search.bounds).minX + 1)
      editor.setMarkedText("中文", selectedRange: NSRange(location: 2, length: 0),
        replacementRange: NSRange(location: NSNotFound, length: 0))
      XCTAssertTrue(editor.hasMarkedText())
      XCTAssertFalse(controller.control(search, textView: editor, doCommandBy: #selector(NSResponder.moveDown(_:))))
      let optionF = try key(3, characters: "ƒ", window: window, flags: .option)
      XCTAssertEqual(window.localKeyHandler?(optionF), false)
      XCTAssertEqual(window.keyHandler?(try key(36, characters: "\r", window: window)), false)
      toolbar.displayOptions = PanelDisplayOptions(reducedTransparency: true, increasedContrast: true)
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.03))
      XCTAssertTrue(search.superview === capsule)
      XCTAssertTrue(window.firstResponder === editor)
      XCTAssertTrue(editor.hasMarkedText())
      XCTAssertFalse(search.isHiddenOrHasHiddenAncestor)
      XCTAssertFalse(controller.control(search, textView: editor, doCommandBy: #selector(NSResponder.insertNewline(_:))))
      XCTAssertFalse(controller.control(search, textView: editor, doCommandBy: #selector(NSResponder.cancelOperation(_:))))
      XCTAssertTrue(actions.isEmpty)

      editor.unmarkText()
      editor.string = "fixture"
      changed(controller, search)
      XCTAssertTrue(controller.control(search, textView: editor, doCommandBy: #selector(NSResponder.cancelOperation(_:))))
      XCTAssertTrue(editor.string.isEmpty)
      XCTAssertFalse(search.isHiddenOrHasHiddenAncestor)
      XCTAssertTrue(window.firstResponder === editor)
      XCTAssertTrue(controller.control(search, textView: editor, doCommandBy: #selector(NSResponder.cancelOperation(_:))))
      XCTAssertTrue(search.isHiddenOrHasHiddenAncestor)
      XCTAssertFalse(window.firstResponder === editor)
      XCTAssertTrue(window.isVisible)
    }
  }

  private func focusList(_ window: NSWindow) throws {
    let list = try XCTUnwrap(allViews(try XCTUnwrap(window.contentView)).first { $0 is PanelList })
    XCTAssertTrue(window.makeFirstResponder(list))
  }

  func testPinMessageDoesNotRevealDiagnosticsAndExpiresLikeTheWebViewToast() throws {
    try withPanel { controller, search, _ in
      let window = try XCTUnwrap(search.window as? NativeHistoryPanel)
      let bar = try XCTUnwrap(allViews(try XCTUnwrap(window.contentView)).first { $0 is PanelInfoBar } as? PanelInfoBar)
      XCTAssertTrue(bar.isHidden)
      try focusList(window)
      _ = window.keyHandler?(try key(35, characters: "p", window: window))
      let pin = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "pin" })
      XCTAssertEqual(pin["pinned"] as? Bool, true)
      reply(controller, pin, data: [:])
      XCTAssertFalse(bar.isHidden)
      XCTAssertEqual(bar.label.stringValue, "Pinned")

      // The pin reload refreshes the status line; it must not replace the message with diagnostics.
      let sync = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "history-sync" })
      XCTAssertEqual(sync["hash"] as? String, "A")
      let checkpoint = try XCTUnwrap(sync["checkpoint"] as? [String: Any])
      reply(controller, sync, data: [
        "token": ["viewId": "old", "revision": 2], "baseRevision": 1, "full": true,
        "pages": [["pageIndex": 0, "hashes": ["A"]]], "refs": [ref("A")], "knownCount": 1,
        "hasMore": false, "anchorIndex": 0, "selectedIndex": 0, "offset": 0,
        "viewportRevision": checkpoint["viewportRevision"] ?? 0, "invalidated": [], "resourcesChanged": false])
      XCTAssertFalse(bar.isHidden)
      XCTAssertEqual(bar.label.stringValue, "Pinned")

      let expired = expectation(description: "The message bar collapses after the WebView toast duration")
      DispatchQueue.main.asyncAfter(deadline: .now() + 2.7) { expired.fulfill() }
      wait(for: [expired], timeout: 4)
      XCTAssertTrue(bar.isHidden)

      // The developer diagnostics toggle still shows the memory and history details.
      let toolbar = try XCTUnwrap(Mirror(reflecting: controller).children.first { $0.label == "toolbar" }?.value
        as? PanelToolbar)
      toolbar.onDiagnostics?()
      XCTAssertFalse(bar.isHidden)
      XCTAssertTrue(bar.label.stringValue.hasPrefix("Native preview"))
      toolbar.onDiagnostics?()
      XCTAssertTrue(bar.isHidden)
    }
  }

  func testSearchShortcutsAndFiltersKeepEditorAndDownWithTextInput() throws {
    try withPanel(keywords: "fixture") { controller, search, editor in
      let window = try XCTUnwrap(search.window)
      XCTAssertFalse(controller.control(search, textView: editor, doCommandBy: #selector(NSResponder.moveDown(_:))))
      XCTAssertTrue(window.firstResponder === editor)
      for (code, label): (UInt16, String) in [(3, "__favorite"), (0, "")] {
        XCTAssertTrue(window.performKeyEquivalent(with: try key(code, characters: "ƒ", window: window, flags: .option)))
        XCTAssertEqual(searchRequests.last { $0["op"] as? String == "open" }?["label"] as? String, label)
        XCTAssertTrue(window.firstResponder === editor)
      }
      for flags: NSEvent.ModifierFlags in [.control, .command] {
        try focusList(window)
        XCTAssertTrue(window.performKeyEquivalent(with: try key(3, characters: "f", window: window, flags: flags)))
        let focused = expectation(description: "Search focus request completed")
        DispatchQueue.main.async { focused.fulfill() }
        wait(for: [focused], timeout: 2)
        XCTAssertTrue(window.firstResponder === search.currentEditor())
      }
    }
  }

  func testOptionDigitWaitsForFreshResults() throws {
    try withPanel { controller, search, editor in
      let window = try XCTUnwrap(search.window)
      editor.string = "bravo"
      changed(controller, search)
      window.sendEvent(try key(19, characters: "™", window: window, flags: .option))
      XCTAssertTrue(actions.isEmpty)
      let open = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "open" })
      var results = page("B")
      results["items"] = [ref("B"), ref("C")]
      results["knownCount"] = 2
      reply(controller, open, data: results)
      XCTAssertEqual(actions.compactMap { $0["hash"] as? String }, ["C"])
    }
  }

  func testSubmitRepeatCheckIgnoresWindowEventsAndRejectsHeldReturn() throws {
    let notification = try XCTUnwrap(NSEvent.otherEvent(with: .appKitDefined, location: .zero,
      modifierFlags: [], timestamp: 0, windowNumber: 0, context: nil, subtype: 0, data1: 0, data2: 0))
    XCTAssertFalse(NativePanelController.isRepeatedSubmit(notification))
    for repeated in [false, true] {
      let enter = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
        timestamp: 0, windowNumber: 0, context: nil, characters: "\r", charactersIgnoringModifiers: "\r",
        isARepeat: repeated, keyCode: 36))
      XCTAssertEqual(NativePanelController.isRepeatedSubmit(enter), repeated)
    }
  }

  func testReturnWhileDebouncingUsesNewQueryNotOldSelection() throws {
    try withPanel { controller, search, editor in
      editor.string = "bravo"
      changed(controller, search)
      enter(controller, search, editor)
      XCTAssertTrue(actions.isEmpty)
      let open = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "open" })
      XCTAssertEqual(open["keywords"] as? String, "bravo")
      XCTAssertTrue(search.window?.firstResponder === search.currentEditor())
      reply(controller, open, data: page("B"))
      XCTAssertTrue(search.window?.firstResponder === search.currentEditor())
      XCTAssertEqual(actions.compactMap { $0["hash"] as? String }, ["B"])
    }
  }

  func testZeroResultsErrorAndCancellationDoNotReplayEnter() throws {
    for outcome in ["empty", "error", "cancel"] {
      try withPanel { controller, search, editor in
        editor.string = "bravo"
        changed(controller, search)
        enter(controller, search, editor)
        let open = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "open" })
        if outcome == "cancel" {
          _ = controller.control(search, textView: editor, doCommandBy: #selector(NSResponder.cancelOperation(_:)))
        }
        reply(controller, open, data: page(outcome == "cancel" ? "B" : nil), error: outcome == "error" ? "fixture failure" : nil)
        XCTAssertTrue(actions.isEmpty, outcome)
      }
    }
  }

  func testOldListCannotPasteOrDeleteDuringDebounce() throws {
    for (code, characters): (UInt16, String) in [(36, "\r"), (51, "\u{7f}")] {
      try withPanel { controller, search, editor in
        editor.string = "bravo"
        changed(controller, search)
        let window = try XCTUnwrap(search.window as? NativeHistoryPanel)
        try focusList(window)
        _ = window.keyHandler?(try key(code, characters: characters, window: window))
        XCTAssertTrue(actions.isEmpty)
      }
    }
  }

  func testListCommandCUsesOriginalFormatAndShiftCommandCDoesNotCopy() throws {
    try withPanel { controller, search, editor in
      let window = try XCTUnwrap(search.window as? NativeHistoryPanel)
      try focusList(window)
      _ = window.performKeyEquivalent(with: try key(8, characters: "c", window: window, flags: .command))
      let copy = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "copy" })
      XCTAssertEqual(copy["hash"] as? String, "A")
      XCTAssertEqual(copy["plain"] as? Bool, false)
      reply(controller, copy, data: [:])
      XCTAssertTrue(window.isVisible)
      _ = window.performKeyEquivalent(with: try key(8, characters: "c", window: window, flags: [.command, .shift]))
      XCTAssertEqual(searchRequests.filter { $0["op"] as? String == "copy" }.count, 1)
      XCTAssertTrue(actions.isEmpty)
    }
  }

  func testDeleteSendsOneImmediateRequestAndIgnoresKeyRepeat() throws {
    try withPanel { controller, search, editor in
      let window = try XCTUnwrap(search.window as? NativeHistoryPanel)
      try focusList(window)
      _ = window.keyHandler?(try key(51, characters: "\u{7f}", window: window, repeating: true))
      XCTAssertNil(window.attachedSheet)
      XCTAssertTrue(actions.isEmpty)
      _ = window.keyHandler?(try key(51, characters: "\u{7f}", window: window))
      XCTAssertNil(window.attachedSheet)
      XCTAssertEqual(actions.compactMap { $0["op"] as? String }, ["delete"])
      XCTAssertEqual(actions.first?["hash"] as? String, "A")
      _ = window.keyHandler?(try key(51, characters: "\u{7f}", window: window, repeating: true))
      XCTAssertEqual(actions.count, 1)
    }
  }

  func testEscapeInTheCommittedPdfReaderClosesItAndRestoresListFocus() throws {
    try withPanel { controller, search, _ in
      let panel = try XCTUnwrap(search.window as? NativeHistoryPanel)
      let list = try XCTUnwrap(allViews(try XCTUnwrap(panel.contentView)).compactMap {
        $0 as? NSCollectionView
      }.first)
      let reader = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
        styleMask: [.titled], backing: .buffered, defer: false)
      reader.isReleasedWhenClosed = false
      defer { reader.close() }
      reader.makeKeyAndOrderFront(nil)
      controller.bridge.receive(["session": 42, "event": "preview-pdf", "windowNumber": reader.windowNumber])
      searchRequests.removeAll()

      NSApp.sendEvent(try key(49, characters: " ", window: reader))
      XCTAssertFalse(searchRequests.contains { $0["op"] as? String == "preview-close" })
      NSApp.sendEvent(try key(53, characters: "\u{1b}", window: reader))

      XCTAssertEqual(searchRequests.filter { $0["op"] as? String == "preview-close" }.count, 1)
      XCTAssertTrue(panel.firstResponder === list)

      controller.bridge.receive(["session": 42, "event": "preview-pdf"])
      reader.makeKeyAndOrderFront(nil)
      NSApp.sendEvent(try key(53, characters: "\u{1b}", window: reader))
      XCTAssertEqual(searchRequests.filter { $0["op"] as? String == "preview-close" }.count, 1)
    }
  }

  func testCardThatSlidesAfterDeleteUsesItsCurrentIndexForMouseSelection() throws {
    try withPanel(hashes: ["A", "B", "C"]) { controller, search, editor in
      let window = try XCTUnwrap(search.window)
      try focusList(window)
      let cards = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "cards" })
      reply(controller, cards, data: ["cards": ["A", "B", "C"].map(card)])
      let root = try XCTUnwrap(window.contentView)
      let b = try XCTUnwrap(allViews(root).compactMap { $0 as? PanelCardView }.first { $0.card?.hash == "B" })

      controller.performMenu(.delete, card: try panelDecode(PanelCard.self, card("A")))
      let deletion = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "delete" })
      reply(controller, deletion, data: ["removalUndo": 1, "removedHash": "A"])
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.22))
      let sync = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "history-sync" })
      let checkpoint = try XCTUnwrap(sync["checkpoint"] as? [String: Any])
      reply(controller, sync, data: [
        "token": ["viewId": "old", "revision": 2], "baseRevision": 1, "full": false,
        "pages": [["pageIndex": 0, "hashes": ["B", "C"]]], "refs": [ref("B"), ref("C")],
        "knownCount": 2, "hasMore": false, "anchorIndex": 0, "selectedIndex": 0, "offset": 0,
        "viewportRevision": checkpoint["viewportRevision"] ?? 0, "invalidated": [],
        "resourcesChanged": false, "removalUndo": 1, "removedHash": "A",
      ])
      let event = try XCTUnwrap(NSEvent.mouseEvent(with: .mouseMoved, location: b.convert(.zero, to: nil),
        modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber, context: nil,
        eventNumber: 1, clickCount: 0, pressure: 0))
      b.mouseMoved(with: event)
      XCTAssertTrue(b.selected)
      _ = window.performKeyEquivalent(with: try key(8, characters: "c", window: window, flags: .command))
      XCTAssertEqual(searchRequests.last { $0["op"] as? String == "copy" }?["hash"] as? String, "B")
    }
  }

  func testFavoriteMenuKeepsTheCapturedHashAndIntentAfterHistoryReorders() throws {
    try withPanel(hashes: ["A", "B"]) { controller, _, _ in
      let b = try panelDecode(PanelCard.self, card("B"))
      let option = try XCTUnwrap(PanelContextMenu.options(card: b, tags: .loading, colors: nil).first { $0.action == .favorite(true) })
      controller.bridge.receive(["session": 42, "event": "history-dirty"])
      let sync = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "history-sync" })
      let checkpoint = try XCTUnwrap(sync["checkpoint"] as? [String: Any])
      var updatedB = ref("B")
      updatedB["label"] = 1
      reply(controller, sync, data: [
        "token": ["viewId": "old", "revision": 2], "baseRevision": 1, "full": false,
        "pages": [["pageIndex": 0, "hashes": ["B", "A"]]], "refs": [updatedB], "knownCount": 2,
        "hasMore": false, "anchorIndex": 0, "selectedIndex": 1, "offset": 0,
        "viewportRevision": checkpoint["viewportRevision"] ?? 0, "invalidated": ["B"], "resourcesChanged": false,
      ])
      controller.performMenu(try XCTUnwrap(option.action), card: b)
      let favorite = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "favorite" })
      XCTAssertEqual(favorite["hash"] as? String, "B")
      XCTAssertEqual(favorite["favorite"] as? Bool, true)
    }
  }

  func testCopyAndPasteMenuUsesTheOriginalFormatOfTheCapturedCard() throws {
    try withPanel(hashes: ["A", "B"]) { controller, _, _ in
      let b = try panelDecode(PanelCard.self, card("B"))
      let options = PanelContextMenu.options(card: b, tags: .loading, colors: nil)
      controller.performMenu(try XCTUnwrap(options.first { $0.title == "Copy and paste" }?.action), card: b)
      let request = try XCTUnwrap(actions.last)
      XCTAssertEqual(request["op"] as? String, "paste")
      XCTAssertEqual(request["hash"] as? String, "B")
      XCTAssertEqual(request["plain"] as? Bool, false)
    }
  }

  func testOldCardMouseAndMenuCannotPasteOrDeleteDuringDebounce() throws {
    try withPanel { controller, search, editor in
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
      let cards = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "cards" })
      reply(controller, cards, data: ["cards": [card("A")]])
      let window = try XCTUnwrap(search.window)
      let content = try XCTUnwrap(window.contentView)
      let view = try XCTUnwrap(allViews(content).compactMap { $0 as? PanelCardView }.first { $0.card?.hash == "A" })
      let old = try XCTUnwrap(view.card)
      editor.string = "bravo"
      changed(controller, search)
      let location = view.convert(NSPoint(x: view.bounds.midX, y: view.bounds.midY), to: nil)
      for (type, clicks): (NSEvent.EventType, Int) in [(.leftMouseUp, 2), (.rightMouseDown, 1)] {
        let event = try XCTUnwrap(NSEvent.mouseEvent(with: type, location: location, modifierFlags: [], timestamp: 0,
          windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: clicks, pressure: 1))
        if type == .leftMouseUp { view.mouseUp(with: event) }
        else { view.rightMouseDown(with: event) }
      }
      controller.performMenu(.copyAndPaste, card: old)
      controller.performMenu(.pastePlainText, card: old)
      controller.performMenu(.delete, card: old)
      XCTAssertNil(window.attachedSheet)
      XCTAssertTrue(actions.isEmpty)
    }
  }

  func testAnimatedDismissalCancelsPendingPreviewWithoutClosingTheReader() throws {
    try withPanel { controller, search, _ in
      let window = try XCTUnwrap(search.window as? NativeHistoryPanel)
      _ = window.keyHandler?(try key(49, characters: " ", window: window))
      XCTAssertEqual(searchRequests.last?["op"] as? String, "preview-toggle")

      let start = searchRequests.count
      controller.dismiss()
      controller.dismiss()

      let previewOperations = searchRequests.dropFirst(start)
        .compactMap { $0["op"] as? String }
        .filter { $0.hasPrefix("preview-") }
      XCTAssertEqual(previewOperations, ["preview-cancel-pending"])
    }
  }

  func testQueueSelectionDoesNotFollowPreviewButSpaceStillDoes() throws {
    try withPanel(hashes: ["A", "B"]) { controller, search, editor in
      let window = try XCTUnwrap(search.window as? NativeHistoryPanel)
      try focusList(window)
      controller.bridge.receive(["session": 42, "event": "paste-queue-state", "active": true,
        "revision": 1, "activationEpoch": 1, "selectedHashes": ["A"], "selectionRevision": 1,
        "selectionBusy": false])
      let start = searchRequests.count
      _ = window.keyHandler?(try key(124, characters: "", window: window))
      XCTAssertFalse(searchRequests.dropFirst(start).contains {
        $0["op"] as? String == "preview" && $0["mode"] as? String == "selection"
      })
      _ = window.keyHandler?(try key(49, characters: " ", window: window))
      let explicit = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "preview-toggle" })
      XCTAssertEqual(explicit["hash"] as? String, "B")
      XCTAssertFalse(searchRequests.contains { $0["op"] as? String == "paste-queue-select" })
    }
  }

  func testQueueToolbarForwardsEveryToggleWhileTheFirstRequestIsPending() throws {
    try withPanel { _, search, _ in
      let content = try XCTUnwrap(search.window?.contentView)
      let toolbar = try XCTUnwrap(allViews(content).compactMap { $0 as? PanelToolbar }.first)
      toolbar.onPasteQueue?()
      toolbar.onPasteQueue?()
      toolbar.onPasteQueue?()
      XCTAssertEqual(searchRequests.filter { $0["op"] as? String == "paste-queue-toggle" }.count, 3)
    }
  }

  func testQueueMouseReleaseSendsToggleBeforeFocusLossAtTheSamePosition() throws {
    guard #available(macOS 12.0, *) else { throw XCTSkip("SwiftUI toolbar") }
    try withPanel(nonAnimatedStartup: true) { controller, search, _ in
      let main = try XCTUnwrap(search.window)
      let toolbar = try XCTUnwrap(allViews(try XCTUnwrap(main.contentView)).compactMap { $0 as? PanelToolbar }.first)
      let point = toolbar.convert(NSPoint(x: toolbar.bounds.width - 78, y: toolbar.bounds.midY), to: nil)
      let other = NSWindow(contentRect: NSRect(x: 100, y: 500, width: 120, height: 80),
        styleMask: [.titled], backing: .buffered, defer: false)
      other.isReleasedWhenClosed = false
      defer { other.close() }
      @MainActor func mouse(_ type: NSEvent.EventType) throws {
        let event = try XCTUnwrap(NSEvent.mouseEvent(with: type, location: point, modifierFlags: [],
          timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: main.windowNumber, context: nil,
          eventNumber: 41, clickCount: 1, pressure: type == .leftMouseDown ? 1 : 0))
        NSApp.sendEvent(event)
      }
      let start = searchRequests.count
      try mouse(.leftMouseDown)
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.04))
      other.makeKeyAndOrderFront(nil)
      XCTAssertFalse(main.isKeyWindow)
      // XCTest may already be inactive, so deliver the same delegate notification explicitly.
      controller.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification, object: main))
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.15))
      try mouse(.leftMouseUp)
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
      XCTAssertEqual(searchRequests.dropFirst(start).compactMap { $0["op"] as? String }
        .filter { $0 == "blur" || $0 == "paste-queue-toggle" }, ["paste-queue-toggle", "blur"])
    }
  }

  func testQueueButtonHitsItsVisibleCircleBeyondTheSymbol() throws {
    guard #available(macOS 12.0, *) else { throw XCTSkip("SwiftUI toolbar") }
    try withPanel(nonAnimatedStartup: true) { _, search, _ in
      let main = try XCTUnwrap(search.window)
      let toolbar = try XCTUnwrap(allViews(try XCTUnwrap(main.contentView)).compactMap { $0 as? PanelToolbar }.first)
      let center = toolbar.convert(NSPoint(x: toolbar.bounds.width - 78, y: toolbar.bounds.midY), to: nil)
      let samples: [(String, CGFloat, CGFloat, Int)] = [
        ("center", 0, 0, 1), ("top", 0, 11, 1), ("bottom", 0, -11, 1),
        ("left", -11, 0, 1), ("right", 11, 0, 1), ("near the visible rim", 13, 0, 1),
        ("outside", 16, 0, 0), ("corner outside the circle", 11, 11, 0),
      ]
      for (index, sample) in samples.enumerated() {
        let (name, dx, dy, expected) = sample
        let start = searchRequests.count
        let point = NSPoint(x: center.x + dx, y: center.y + dy)
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
          let event = try XCTUnwrap(NSEvent.mouseEvent(with: type, location: point, modifierFlags: [],
            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: main.windowNumber, context: nil,
            eventNumber: 50 + index, clickCount: 1, pressure: type == .leftMouseDown ? 1 : 0))
          NSApp.sendEvent(event)
        }
        XCTAssertEqual(searchRequests.dropFirst(start).filter {
          $0["op"] as? String == "paste-queue-toggle"
        }.count, expected, name)
      }
    }
  }

  func testQueueOrdersAboveMainBelowMenuWithoutTakingKeyFocus() throws {
    try withPanel { _, search, _ in
      let main = try XCTUnwrap(search.window)
      let queue = NSPanel(contentRect: main.frame, styleMask: [.borderless, .nonactivatingPanel],
        backing: .buffered, defer: false)
      queue.isReleasedWhenClosed = false
      defer { queue.close() }
      let key = NSApp.keyWindow
      let desktopTop = CGFloat(CGDisplayPixelsHigh(CGMainDisplayID()))
      let x = main.frame.midX - 180
      let y = desktopTop - main.frame.midY
      vpasteNativePanelOrderQueue(Unmanaged.passUnretained(queue).toOpaque(), x, y, 360, 448)
      XCTAssertTrue(queue.isVisible)
      XCTAssertEqual(queue.frame.origin.x, x)
      XCTAssertEqual(queue.frame.maxY, desktopTop - y)
      XCTAssertEqual(queue.frame.size, NSSize(width: 360, height: 448))
      XCTAssertTrue(queue.frame.intersects(main.frame))
      XCTAssertGreaterThan(queue.level.rawValue, main.level.rawValue)
      XCTAssertLessThan(queue.level.rawValue, NSWindow.Level.mainMenu.rawValue)
      XCTAssertGreaterThan(main.level.rawValue, Int(CGWindowLevelForKey(.dockWindow)))
      XCTAssertTrue(NSApp.keyWindow === key)
    }
  }

  func testTextEditorOpenFailureStaysOnTheNativePanel() throws {
    try withPanel { controller, search, _ in
      let window = try XCTUnwrap(search.window as? NativeHistoryPanel)
      controller.performMenu(.editText, card: try panelDecode(PanelCard.self, card("A")))
      let request = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "edit" })
      reply(controller, request, data: [:], error: "fixture text source missing")

      let sheet = try XCTUnwrap(window.attachedSheet)
      XCTAssertTrue(allViews(try XCTUnwrap(sheet.contentView)).compactMap { $0 as? NSTextField }.contains {
        $0.stringValue.contains("fixture text source missing")
      })
      window.endSheet(sheet)
      XCTAssertTrue(window.isVisible)
    }
  }

  func testQueueListEnterRequiresAnExplicitCardInTheCurrentActivation() throws {
    try withPanel(hashes: ["A", "B"]) { controller, search, editor in
      let window = try XCTUnwrap(search.window as? NativeHistoryPanel)
      try focusList(window)
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
      let cards = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "cards" })
      reply(controller, cards, data: ["cards": [card("A"), card("B")]])
      let content = try XCTUnwrap(window.contentView)
      let b = try XCTUnwrap(allViews(content).compactMap { $0 as? PanelCardView }.first { $0.card?.hash == "B" })
      @MainActor func queueRequests() -> [[String: Any]] {
        searchRequests.filter { $0["op"] as? String == "paste-queue-select" }
      }
      controller.bridge.receive(queueState(epoch: 1))
      let enter = try key(36, characters: "\r", window: window)
      _ = window.keyHandler?(enter)
      XCTAssertTrue(queueRequests().isEmpty)
      XCTAssertFalse(b.queueKeyboardFocused)

      _ = window.keyHandler?(try key(124, characters: "", window: window))
      XCTAssertTrue(b.queueKeyboardFocused)
      XCTAssertFalse(b.queueCheckVisible)
      _ = window.keyHandler?(enter)
      XCTAssertEqual(queueRequests().compactMap { $0["hash"] as? String }, ["B"])
      XCTAssertEqual(queueRequests().last?["activationEpoch"] as? UInt64, 1)

      controller.bridge.receive(queueState(epoch: 2))
      _ = window.keyHandler?(enter)
      XCTAssertFalse(b.queueKeyboardFocused)
      XCTAssertEqual(queueRequests().count, 1)
      XCTAssertTrue(actions.isEmpty)
    }
  }

  func testQueueSearchEnterStillSelectsTheCurrentFirstResult() throws {
    try withPanel { controller, search, editor in
      controller.bridge.receive(queueState(epoch: 1))
      editor.string = "bravo"
      changed(controller, search)
      enter(controller, search, editor)
      let open = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "open" })
      reply(controller, open, data: page("B"))
      let selection = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "paste-queue-select" })
      XCTAssertEqual(selection["hash"] as? String, "B")
      XCTAssertEqual(selection["activationEpoch"] as? UInt64, 1)
      XCTAssertTrue(actions.isEmpty)
    }
  }

  func testMarkedTextDoesNotSubmitOrStartTheDebouncedQuery() throws {
    try withPanel { controller, search, editor in
      editor.setMarkedText("候選", selectedRange: NSRange(location: 0, length: 0), replacementRange: editor.selectedRange())
      XCTAssertTrue(editor.hasMarkedText())
      changed(controller, search)
      XCTAssertFalse(controller.control(search, textView: editor, doCommandBy: #selector(NSResponder.insertNewline(_:))))
      RunLoop.current.run(until: Date().addingTimeInterval(0.20))
      XCTAssertFalse(searchRequests.contains { $0["op"] as? String == "open" })
      XCTAssertTrue(actions.isEmpty)
      editor.unmarkText()
      changed(controller, search)
      enter(controller, search, editor)
      let open = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "open" })
      XCTAssertEqual(open["keywords"] as? String, "候選")
    }
  }

  func testPlainReturnWhileSearchingWaitsForTheNewResult() throws {
    try withPanel { controller, search, editor in
      let window = try XCTUnwrap(search.window)
      editor.string = "bravo"
      changed(controller, search)
      window.sendEvent(try key(36, characters: "\r", window: window, flags: .shift))
      XCTAssertTrue(actions.isEmpty)
      let request = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "open" })
      reply(controller, request, data: page("B"))
      XCTAssertEqual(actions.compactMap { $0["hash"] as? String }, ["B"])
      XCTAssertEqual(actions.first?["plain"] as? Bool, true)
    }
  }

  func testNewQueryDiscardsPendingEnterAndOlderReply() throws {
    try withPanel { controller, search, editor in
      editor.string = "bravo"
      changed(controller, search)
      enter(controller, search, editor)
      let old = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "open" })
      editor.string = "alpha"
      changed(controller, search)
      enter(controller, search, editor)
      let new = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "open" })
      reply(controller, old, data: page("B"))
      XCTAssertTrue(actions.isEmpty)
      reply(controller, new, data: page("A"))
      XCTAssertEqual(actions.compactMap { $0["hash"] as? String }, ["A"])
    }
  }

  func testEmptyStateUsesSceneSymbolsAndRetryPreservesTheSearchEditor() throws {
    try withPanel(hashes: []) { controller, search, editor in
      let window = try XCTUnwrap(search.window)
      let views = allViews(try XCTUnwrap(window.contentView))
      let empty = try XCTUnwrap(views.compactMap { $0 as? PanelEmptyState }.first)
      let imageView = try XCTUnwrap(empty.subviews.compactMap { $0 as? NSImageView }.first)
      @MainActor func check(_ name: String, fallback: String? = nil, title: String) throws {
        empty.layoutSubtreeIfNeeded()
        let expected = try XCTUnwrap(PanelSymbol.image(name, fallback: fallback,
          pointSize: 28, weight: .light, scale: .large))
        let actual = try XCTUnwrap(imageView.image)
        XCTAssertTrue(actual.isTemplate)
        XCTAssertFalse(imageView.isHidden)
        XCTAssertEqual(actual.tiffRepresentation, expected.tiffRepresentation)
        XCTAssertEqual(imageView.imageScaling, .scaleNone)
        XCTAssertEqual(imageView.frame.size, actual.size)
        XCTAssertEqual(imageView.frame.midX, empty.bounds.midX, accuracy: 0.01)
        XCTAssertTrue(empty.accessibilityLabel()?.hasPrefix(title) ?? false)
      }
      try check("clipboard", fallback: "tray", title: "No clipboard history yet")

      editor.string = "bravo"
      changed(controller, search)
      enter(controller, search, editor)
      XCTAssertTrue(imageView.isHidden, "Loading still uses the progress indicator")
      let open = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "open" })
      reply(controller, open, data: NSNull(), error: "fixture error")
      try check("exclamationmark.triangle", title: "Could not load history")
      let retry = try XCTUnwrap(empty.subviews.compactMap { $0 as? NSButton }.first)
      XCTAssertEqual(retry.title, "Retry")
      retry.performClick(nil)
      let retryOpen = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "open" })
      XCTAssertNotEqual(retryOpen["id"] as? UInt64, open["id"] as? UInt64)
      reply(controller, retryOpen, data: page(nil))
      try check("magnifyingglass", title: "No matching history")
      XCTAssertTrue(search.currentEditor() === editor)
      XCTAssertTrue(window.firstResponder === editor)
      XCTAssertEqual(editor.string, "bravo")
      XCTAssertTrue(actions.isEmpty)

      editor.string = ""
      search.stringValue = ""
      let toolbar = try XCTUnwrap(views.compactMap { $0 as? PanelToolbar }.first)
      toolbar.onFilter?(1)
      let favoriteOpen = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "open" })
      XCTAssertEqual(favoriteOpen["tabId"] as? String, "favorite")
      reply(controller, favoriteOpen, data: page(nil))
      try check("star", title: "No matching history")
    }
  }

  func testOversizeSearchReportsFailureWithoutPasting() throws {
    try withPanel { controller, search, editor in
      editor.string = String(repeating: "x", count: 66_000)
      changed(controller, search)
      enter(controller, search, editor)
      XCTAssertTrue(actions.isEmpty)
      XCTAssertFalse(searchRequests.contains { $0["op"] as? String == "open" })
      let content = try XCTUnwrap(search.window?.contentView)
      let retry = allViews(content).compactMap { $0 as? NSButton }.first { $0.title == "Retry" }
      XCTAssertEqual(retry?.isHiddenOrHasHiddenAncestor, false)
    }
  }

  func testRemovingActiveTabRevalidatesPreviewWithoutClearingItFirst() throws {
    let review: [String: Any] = ["id": "record:7", "name": "Review", "label": "review", "record": true]
    try withPanel(tab: review, keywords: "result") { controller, search, editor in
      let window = try XCTUnwrap(search.window as? NativeHistoryPanel)
      try focusList(window)
      _ = window.keyHandler?(try key(49, characters: " ", window: window))
      XCTAssertEqual(searchRequests.last { $0["op"] as? String == "preview-toggle" }?["hash"] as? String, "A")
      searchRequests.removeAll()

      controller.bridge.receive(["session": 42, "event": "tabs-changed"])
      let tabs = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "tabs" })
      reply(controller, tabs, data: [[String: Any]]())
      let open = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "open" })
      XCTAssertEqual(open["tabId"] as? String, "all")
      XCTAssertEqual(open["keywords"] as? String, "result")
      XCTAssertEqual(open["revalidatePreview"] as? Bool, true)
      XCTAssertFalse(searchRequests.contains { $0["op"] as? String == "preview-close" })

      reply(controller, open, data: page(nil), error: "fixture query failure")
      XCTAssertEqual(searchRequests.filter { $0["op"] as? String == "preview-close" }.count, 1)
    }
  }

  func testCreatedTagAssignmentFailureKeepsCurrentResultsAndOffersManualRetry() throws {
    try withPanel(hashes: ["A", "B"], keywords: "result") { controller, search, _ in
      let content = try XCTUnwrap(search.window?.contentView)
      let review: [String: Any] = ["id": "record:9", "name": "Review", "label": "review", "record": true]
      searchRequests.removeAll()

      controller.bridge.receive(["session": 42, "event": "tabs-changed", "activeId": "record:9",
        "assignmentError": "fixture assignment refused"])
      let tabs = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "tabs" })
      reply(controller, tabs, data: [review])

      XCTAssertFalse(searchRequests.contains { $0["op"] as? String == "open" })
      XCTAssertEqual(search.stringValue, "result")
      XCTAssertTrue(allViews(content).compactMap { $0 as? NSTextField }.contains {
        $0.stringValue.contains("Tag created") && $0.stringValue.contains("original card")
      })
    }
  }

  func testCreatedTagAssignmentSuccessSelectsNewTab() throws {
    try withPanel { controller, _, _ in
      let review: [String: Any] = ["id": "record:9", "name": "Review", "label": "review", "record": true]
      searchRequests.removeAll()

      controller.bridge.receive(["session": 42, "event": "tabs-changed", "activeId": "record:9"])
      let tabs = try XCTUnwrap(searchRequests.last { $0["op"] as? String == "tabs" })
      reply(controller, tabs, data: [review])

      XCTAssertEqual(searchRequests.last { $0["op"] as? String == "open" }?["tabId"] as? String, "record:9")
    }
  }

  func testOversizeTabEditorSaveReportsFailureAndAllowsRetry() throws {
    try withPanel { controller, _, _ in
      searchRequests.removeAll()
      var message: String?
      let oversized = String(repeating: "x", count: 64 * 1024)
      XCTAssertNil(controller.bridge.send("tab-editor-save", ["draft": ["name": oversized]]) { result in
        if case .failure(let error) = result { message = error.localizedDescription }
      })
      XCTAssertTrue(message?.contains("Tab draft is too large") == true)
      XCTAssertTrue(searchRequests.isEmpty)

      var saved: String?
      let id = try XCTUnwrap(controller.bridge.send("tab-editor-save", ["draft": ["name": "Review"]]) { result in
        saved = ((try? result.get()) as? [String: Any])?["activeId"] as? String
      })
      let request = try XCTUnwrap(searchRequests.last)
      XCTAssertEqual(request["id"] as? UInt64, id)
      reply(controller, request, data: ["activeId": "record:9"])
      XCTAssertEqual(saved, "record:9")
    }
  }

  private var actions: [[String: Any]] {
    searchRequests.filter { ["paste", "delete"].contains($0["op"] as? String ?? "") }
  }

  func testImmediatePasteWaitsForInitialHistory() throws {
    for code: UInt16 in [36, 18] {
      try withPanel(hashes: ["B", "A"], earlyKey: code) { _, _, _ in
        XCTAssertEqual(searchRequests.filter { $0["op"] as? String == "paste" }
          .compactMap { $0["hash"] as? String }, ["B"])
      }
    }
  }

  private func withPanel(hashes: [String] = ["A"], tab: [String: Any]? = nil, keywords: String = "",
    nonAnimatedStartup: Bool = false, earlyKey: UInt16? = nil, _ body: (NativePanelController, NSSearchField, NSTextView) throws -> Void
  ) throws {
    _ = NSApplication.shared
    var config = try JSONDecoder().decode(PanelConfiguration.self, from: Data("""
      {"session":42,"sizePreview":false,"language":"English","theme":"light","scale":1,
       "mousePasteMode":"double","hoverPreviewEnabled":false,"tabQuickSelectEnabled":true,
       "panelHeight":302,"horizontalBleed":0,"showDuration":0,"hideDuration":0,
       "showCurve":[],"hideCurve":[],"developerReconfigure":\(nonAnimatedStartup)}
      """.utf8))
    config.plainTextShortcut = PanelMenuShortcut(key: "\r", shift: true)
    searchRequests = []
    let callbacks = VPastePanelCallbacks(abi_version: 1, request: { bytes, count in
      guard let bytes, let value = try? JSONSerialization.jsonObject(with: Data(bytes: bytes, count: count))
        as? [String: Any] else { return }
      MainActor.assumeIsolated { searchRequests.append(value) }
    }, set_key: { _ in })
    let controller = NativePanelController(callbacks: callbacks, config: config)
    defer { controller.dismiss(animated: false) }
    controller.present()
    let window = try XCTUnwrap(NSApp.windows.first { $0.delegate === controller })
    let initial = try XCTUnwrap(searchRequests.first { $0["op"] as? String == "history-resume" })
    if let earlyKey {
      let panel = try XCTUnwrap(window as? NativeHistoryPanel)
      if earlyKey == 36 {
        _ = panel.keyHandler?(try key(36, characters: "\r", window: window))
      } else {
        _ = panel.localKeyHandler?(try key(18, characters: "1", window: window, flags: .option))
      }
      XCTAssertFalse(searchRequests.contains { $0["op"] as? String == "paste" })
    }
    if !keywords.isEmpty {
      _ = window.performKeyEquivalent(with: try key(3, characters: "f", window: window, flags: .command))
    }
    reply(controller, initial, data: ["tabs": tab.map { [$0] } ?? [], "tabId": tab?["id"] as? String ?? "all",
      "keywords": keywords, "label": tab?["label"] as? String ?? "", "delta": [
      "token": ["viewId": "old", "revision": 1], "baseRevision": 0, "full": true,
      "pages": [["pageIndex": 0, "hashes": hashes]], "refs": hashes.map(ref), "knownCount": hashes.count,
      "hasMore": false, "anchorIndex": 0, "selectedIndex": 0, "offset": 0,
      "viewportRevision": 0, "invalidated": [], "resourcesChanged": false]])
    if keywords.isEmpty {
      _ = window.performKeyEquivalent(with: try key(3, characters: "f", window: window, flags: .command))
    }
    let searchReady = expectation(description: "Toolbar installed the field editor")
    DispatchQueue.main.async { searchReady.fulfill() }
    wait(for: [searchReady], timeout: 1)
    let search = try XCTUnwrap(allViews(try XCTUnwrap(window.contentView)).compactMap { $0 as? NSSearchField }.first)
    if !keywords.isEmpty { XCTAssertTrue(search.currentEditor() === window.firstResponder) }
    if search.currentEditor() !== window.firstResponder { _ = window.makeFirstResponder(search) }
    let editor = try XCTUnwrap(search.currentEditor() as? NSTextView)
    try body(controller, search, editor)
  }

  private func changed(_ controller: NativePanelController, _ search: NSSearchField) {
    controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: search))
  }
  private func enter(_ controller: NativePanelController, _ search: NSSearchField, _ editor: NSTextView) {
    _ = controller.control(search, textView: editor, doCommandBy: #selector(NSResponder.insertNewline(_:)))
  }
  private func reply(_ controller: NativePanelController, _ request: [String: Any], data: Any, error: String? = nil) {
    var response: [String: Any] = ["session": 42, "data": data]
    response["id"] = request["id"]
    response["error"] = error
    controller.bridge.receive(response)
  }
  private func ref(_ hash: String) -> [String: Any] {
    ["hash": hash, "itemType": "Text", "time": 1, "label": 0, "appSource": "", "titleColor": ""]
  }
  private func queueState(epoch: UInt64) -> [String: Any] {
    ["session": 42, "event": "paste-queue-state", "active": true, "revision": epoch,
     "activationEpoch": epoch, "selectedHashes": [String](), "selectionRevision": epoch,
     "selectionBusy": false]
  }
  private func card(_ hash: String) -> [String: Any] {
    ["hash": hash, "itemType": "Text", "text": hash, "source": "", "sourceIcon": "",
     "remote": false, "time": 1, "color": "", "favorite": false, "tags": [], "assetPath": "",
     "animationPath": "", "dimensions": "", "mediaWidth": 0, "mediaHeight": 0, "displayTitle": "",
     "displaySubtitle": "", "displaySymbol": "", "fileFormat": "", "isGif": false, "rich": [],
     "exportImage": false]
  }
  private func page(_ hash: String?) -> [String: Any] {
    ["token": ["viewId": "new", "revision": 1], "pageIndex": 0, "startIndex": 0,
     "items": hash.map { [ref($0)] } ?? [], "knownCount": hash == nil ? 0 : 1, "hasMore": false]
  }
  private func key(_ code: UInt16, characters: String, window: NSWindow, flags: NSEvent.ModifierFlags = [],
    repeating: Bool = false) throws -> NSEvent {
    try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0,
      windowNumber: window.windowNumber, context: nil, characters: characters,
      charactersIgnoringModifiers: characters, isARepeat: repeating, keyCode: code))
  }
  private func allViews(_ root: NSView) -> [NSView] { [root] + root.subviews.flatMap(allViews) }
}
