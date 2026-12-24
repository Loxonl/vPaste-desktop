import AppKit
import XCTest

@MainActor
private var historyPanelRequests: [[String: Any]] = []
@MainActor
private var syncHistoryReplyHandler: (([String: Any]) -> Void)?

@MainActor
final class NativePanelHistoryTests: XCTestCase {
  func testDeltaReusesKnownRefsAcrossPageBoundariesAndDiscardsUnlistedPages() throws {
    let old = (0..<36).map { ref("old-\($0)") }
    let delta = PanelHistoryDelta(token: PanelToken(viewId: "view", revision: 2), baseRevision: 1,
      full: false, pages: [PanelHistoryRefs(pageIndex: 0, hashes: ["new"] + old.prefix(35).map(\.hash)),
        PanelHistoryRefs(pageIndex: 1, hashes: [old[35].hash])], refs: [ref("new")],
      knownCount: 37, hasMore: false, anchorIndex: 0, selectedIndex: 1, offset: 0,
      viewportRevision: 4, invalidated: [], resourcesChanged: false)
    let merged = try delta.merging([0: old, 9: [ref("discard")]], token: PanelToken(viewId: "view", revision: 1))
    XCTAssertEqual(merged[0]?.first?.hash, "new")
    XCTAssertEqual(merged[1]?.first?.hash, "old-35")
    XCTAssertNil(merged[9])
    XCTAssertEqual(merged.values.flatMap { $0 }.count, 37)
  }

  func testPinDeltaReordersAndRefreshesAnExistingRef() throws {
    let old = [0: [ref("a"), ref("b"), ref("c")]]
    let json = #"{"hash":"c","itemType":"Text","time":1,"label":0,"appSource":"","titleColor":"","pinned":true,"pinnedAt":42}"#
    let pin = try JSONDecoder().decode(PanelRef.self, from: Data(json.utf8))
    let delta = PanelHistoryDelta(token: PanelToken(viewId: "view", revision: 2), baseRevision: 1,
      full: false, pages: [PanelHistoryRefs(pageIndex: 0, hashes: ["c", "a", "b"])], refs: [pin],
      knownCount: 3, hasMore: false, anchorIndex: 0, selectedIndex: 0, offset: 0,
      viewportRevision: 2, invalidated: ["c"], resourcesChanged: false)
    let next = try delta.merging(old, token: PanelToken(viewId: "view", revision: 1))
    XCTAssertEqual(next[0]?.first?.pinnedAt, 42)
    XCTAssertEqual(next[0]?.first?.isPinned, true)
    XCTAssertEqual(PanelHistoryPages.index(of: "c", in: next, count: 3), 0)
    let edits = PanelHistoryEdits(old: old, new: next, oldCount: 3, newCount: 3)
    XCTAssertEqual(edits.removed, [IndexPath(item: 2, section: 0)])
    XCTAssertEqual(edits.inserted, [IndexPath(item: 0, section: 0)])
  }

  func testDeltaRejectsStaleBaseAndMissingRefsInsteadOfCorruptingTheWindow() {
    let patch = PanelHistoryDelta(token: PanelToken(viewId: "view", revision: 3), baseRevision: 2,
      full: false, pages: [PanelHistoryRefs(pageIndex: 0, hashes: ["missing"])], refs: [],
      knownCount: 1, hasMore: false, anchorIndex: 0, selectedIndex: 0, offset: 0,
      viewportRevision: 1, invalidated: [], resourcesChanged: false)
    XCTAssertThrowsError(try patch.merging([:], token: PanelToken(viewId: "view", revision: 1)))
    XCTAssertThrowsError(try patch.merging([:], token: PanelToken(viewId: "view", revision: 2)))
  }

  func testBackendDeletionRechunksPagesWithoutKeepingTheRemovedRef() throws {
    let old = (0..<72).map { ref("h\($0)") }
    let remaining = old.filter { $0.hash != "h2" }
    let delta = PanelHistoryDelta(token: PanelToken(viewId: "view", revision: 2), baseRevision: 1,
      full: false, pages: [PanelHistoryRefs(pageIndex: 0, hashes: Array(remaining.prefix(36)).map(\.hash)),
        PanelHistoryRefs(pageIndex: 1, hashes: Array(remaining.dropFirst(36)).map(\.hash))], refs: [],
      knownCount: 71, hasMore: false, anchorIndex: 0, selectedIndex: 2, offset: 0,
      viewportRevision: 1, invalidated: [], resourcesChanged: false)
    let merged = try delta.merging([0: Array(old.prefix(36)), 1: Array(old.dropFirst(36))],
      token: PanelToken(viewId: "view", revision: 1))
    XCTAssertEqual(merged[0]?[2].hash, "h3")
    XCTAssertEqual(merged[0]?[35].hash, "h36")
    XCTAssertEqual(merged[1]?.first?.hash, "h37")
    XCTAssertEqual(merged[1]?.count, 35)
  }

  func testLiveEditsUseChangedRowsInsteadOfTheTail() {
    let old = [0: ["a", "b", "c"].map(ref)]
    let head = PanelHistoryEdits(old: old, new: [0: ["new", "a", "b", "c"].map(ref)],
      oldCount: 3, newCount: 4)
    XCTAssertEqual(head.inserted, [IndexPath(item: 0, section: 0)])
    XCTAssertTrue(head.removed.isEmpty)
    let middle = PanelHistoryEdits(old: old, new: [0: ["a", "c"].map(ref)],
      oldCount: 3, newCount: 2)
    XCTAssertEqual(middle.removed, [IndexPath(item: 1, section: 0)])
    XCTAssertTrue(middle.inserted.isEmpty)
    let replacement = PanelHistoryEdits(old: old, new: [0: ["a", "new", "c"].map(ref)],
      oldCount: 3, newCount: 3)
    XCTAssertEqual(replacement.removed, [IndexPath(item: 1, section: 0)])
    XCTAssertEqual(replacement.inserted, replacement.removed)
  }

  func testLoadingAnotherPageDoesNotAnimateUnchangedSlots() {
    let old = [0: (0..<36).map { ref("h\($0)") }]
    let new = [1: (36..<72).map { ref("h\($0)") }]
    let edit = PanelHistoryEdits(old: old, new: new, oldCount: 72, newCount: 72)
    XCTAssertTrue(edit.removed.isEmpty)
    XCTAssertTrue(edit.inserted.isEmpty)
  }

  func testSingleFilteredRecordCanBeRemovedAndRestoredWithoutReplacingOtherCards() {
    let before = [0: ["left", "removed", "right"].map(ref)]
    let after = [0: ["left", "right"].map(ref)]
    let path = IndexPath(item: 1, section: 0)
    let removal = PanelHistoryEdits(old: before, new: after, oldCount: 3, newCount: 2)
    let undo = PanelHistoryEdits(old: after, new: before, oldCount: 2, newCount: 3)
    XCTAssertEqual(removal.removed, [path])
    XCTAssertTrue(removal.inserted.isEmpty)
    XCTAssertEqual(undo.inserted, [path])
    XCTAssertTrue(undo.removed.isEmpty)
    let last = PanelHistoryEdits(old: [0: [ref("removed")]], new: [:], oldCount: 1, newCount: 0)
    XCTAssertEqual(last.removed, [IndexPath(item: 0, section: 0)])
    XCTAssertTrue(last.inserted.isEmpty)
  }

  func testLocalPastePrecedesReturnAndUsesPhysicalOptionDigits() {
    let plain = PanelMenuShortcut(key: "\r", shift: true)
    func resolve(_ code: UInt16, _ flags: NSEvent.ModifierFlags, enabled: Bool = true,
      repeatKey: Bool = false, shortcut: PanelMenuShortcut = plain) -> PanelLocalAction? {
      PanelLocalAction.resolve(code, flags, character: "y", repeated: repeatKey,
        quickInput: enabled, plain: shortcut)
    }
    XCTAssertEqual(resolve(36, .shift), .plain)
    XCTAssertNil(resolve(36, []))
    XCTAssertNil(resolve(36, [.control, .shift]))
    XCTAssertEqual(resolve(6, .command, shortcut: PanelMenuShortcut(key: "z", command: true)), .plain)
    for (index, code) in [18,19,20,21,23,22,26,28,25].enumerated() {
      XCTAssertEqual(resolve(UInt16(code), .option), .quick(index))
    }
    XCTAssertNil(resolve(0, .option, enabled: false))
    XCTAssertNil(resolve(3, .option, enabled: false))
    XCTAssertNil(resolve(18, .option, enabled: false))
    XCTAssertNil(resolve(18, .option, repeatKey: true))
    XCTAssertNil(resolve(18, [.command, .option]))
    XCTAssertNil(resolve(29, .option))
  }

  func testPanelDispatchesPlainReturnAndOptionDigitsBeforeOrdinaryPaste() throws {
    try withHistoryPanel(hashes: ["A", "B"]) { controller, list, _ in
      let window = try XCTUnwrap(list.window)
      window.sendEvent(try key(36, characters: "\r", window: window, flags: .shift))
      let plain = try XCTUnwrap(historyRequests(op: "paste").last)
      XCTAssertEqual(plain["hash"] as? String, "A")
      XCTAssertEqual(plain["plain"] as? Bool, true)
      replyHistory(controller, plain, data: [:])
      XCTAssertTrue(window.performKeyEquivalent(with: try key(19, characters: "™", window: window, flags: .option)))
      let quick = try XCTUnwrap(historyRequests(op: "paste").last)
      XCTAssertEqual(quick["hash"] as? String, "B")
      XCTAssertEqual(quick["plain"] as? Bool, false)
      replyHistory(controller, quick, data: [:])
      XCTAssertTrue(window.performKeyEquivalent(with: try key(36, characters: "\r", window: window)))
      XCTAssertEqual(historyRequests(op: "paste").count, 3)
      XCTAssertEqual(historyRequests(op: "paste").last?["plain"] as? Bool, false)
    }
  }

  func testListReturnWithWindowFocusAndModifiedDeletion() throws {
    try withHistoryPanel(hashes: ["A"]) { controller, list, _ in
      let window = try XCTUnwrap(list.window)
      for flags: NSEvent.ModifierFlags in [.option, .control, .command, .shift] {
        for code: UInt16 in [51, 117] {
          window.sendEvent(try key(code, characters: "\u{7f}", window: window, flags: flags))
        }
      }
      XCTAssertTrue(historyRequests(op: "delete").isEmpty)
      window.makeFirstResponder(nil)
      window.sendEvent(try key(36, characters: "\r", window: window))
      XCTAssertEqual(historyRequests(op: "paste").last?["plain"] as? Bool, false)
    }
  }

  func testReservedCommandsBeatCustomPlainPaste() throws {
    for (code, letter): (UInt16, String) in [(0,"a"), (8,"c"), (9,"v"), (7,"x"), (6,"z")] {
      try withHistoryPanel(hashes: ["A"], shortcut: PanelMenuShortcut(key: letter, command: true)) { _, list, _ in
        let window = try XCTUnwrap(list.window as? NativeHistoryPanel)
        let event = try key(code, characters: letter, window: window, flags: .command)
        if letter == "c" || letter == "z" {
          _ = window.performKeyEquivalent(with: event)
          if letter == "c" { XCTAssertEqual(historyRequests(op: "copy").count, 1) }
          XCTAssertTrue(historyRequests(op: "paste").isEmpty)
        }
        _ = window.performKeyEquivalent(with: try key(3, characters: "f", window: window, flags: .command))
        let focused = expectation(description: "Search focus request completed")
        DispatchQueue.main.async { focused.fulfill() }
        wait(for: [focused], timeout: 2)
        XCTAssertTrue(window.firstResponder is NSTextView)
        XCTAssertEqual(window.localKeyHandler?(event), false)
      }
    }
  }

  func testEditAndOptionHintsUseVisibleCards() throws {
    try withHistoryPanel(hashes: ["A", "B"]) { controller, list, _ in
      loadCards(controller, hashes: ["A", "B"])
      let window = try XCTUnwrap(list.window)
      for flags: NSEvent.ModifierFlags in [.option, []] {
        window.sendEvent(try XCTUnwrap(NSEvent.keyEvent(with: .flagsChanged, location: .zero,
          modifierFlags: flags, timestamp: 0, windowNumber: window.windowNumber, context: nil,
          characters: "", charactersIgnoringModifiers: "", isARepeat: false, keyCode: 58)))
        let labels = allHistoryViews(list).compactMap { ($0 as? NSTextField)?.stringValue }
        XCTAssertEqual(labels.contains("⌥2"), flags == .option)
        XCTAssertEqual(fixedTabHints(in: window), flags == .option ? ["A", "F"] : [nil, nil])
      }
      window.sendEvent(try key(120, characters: "\u{f705}", window: window, flags: .function))
      XCTAssertEqual(historyRequests(op: "edit").last?["hash"] as? String, "A")
    }
  }

  func testOptionTabHintsFollowTheCardHintConditions() throws {
    for quickInput in [true, false] {
      try withHistoryPanel(hashes: ["A"], quickInputEnabled: quickInput) { controller, list, _ in
        loadCards(controller, hashes: ["A"])
        let window = try XCTUnwrap(list.window)
        func option(_ flags: NSEvent.ModifierFlags) throws {
          window.sendEvent(try XCTUnwrap(NSEvent.keyEvent(with: .flagsChanged, location: .zero,
            modifierFlags: flags, timestamp: 0, windowNumber: window.windowNumber, context: nil,
            characters: "", charactersIgnoringModifiers: "", isARepeat: false, keyCode: 58)))
        }
        try option(.option)
        let cardHint = allHistoryViews(list).contains { ($0 as? NSTextField)?.stringValue == "⌥1" }
        XCTAssertEqual(cardHint, quickInput)
        XCTAssertEqual(fixedTabHints(in: window), quickInput ? ["A", "F"] : [nil, nil])
        // Option with another modifier, then focus loss, clear the hints like the cards.
        try option([.option, .command])
        XCTAssertEqual(fixedTabHints(in: window), [nil, nil])
        try option(.option)
        controller.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification))
        XCTAssertEqual(fixedTabHints(in: window), [nil, nil])
        XCTAssertFalse(allHistoryViews(list).contains { ($0 as? NSTextField)?.stringValue == "⌥1" })
      }
    }
  }

  private func fixedTabHints(in window: NSWindow) -> [String?] {
    guard let root = window.contentView else { return [] }
    let views = allHistoryViews(root)
    if #available(macOS 12.0, *) {
      for control in views.compactMap({ $0 as? PanelFilterControl }) {
        control.update()
        return control.buttons.prefix(2).map(\.shortcutHint)
      }
    }
    return views.compactMap { $0 as? PanelTabButton }.filter(\.tabID.isEmpty).sorted { $0.tag < $1.tag }
      .map(\.shortcutHint)
  }

  func testRapidSequentialDeletionsRemoveImmediatelyAndDrainInOrderWithOneTrailingSync() throws {
    try withHistoryPanel(hashes: ["A", "B", "C", "D", "E"]) { controller, list, _ in
      let window = try XCTUnwrap(list.window as? NativeHistoryPanel)
      loadCards(controller, hashes: ["A", "B", "C", "D", "E"])
      let survivingE = try XCTUnwrap(cardView(in: list, hash: "E"))

      // Press Delete 4 times rapidly while the first backend delete is still in flight.
      for _ in 0..<4 {
        XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      }
      // Key repeat must still be ignored.
      _ = window.keyHandler?(try key(51, characters: "\u{7f}", window: window, repeating: true))

      // All 4 targeted cards disappear immediately; surviving card E stays in place with list focus.
      XCTAssertEqual(controller.collectionView(list, numberOfItemsInSection: 0), 1)
      XCTAssertEqual(visibleHashes(in: list), ["E"])
      XCTAssertTrue(cardView(in: list, hash: "E") === survivingE, "Surviving card view must be preserved")
      XCTAssertTrue(survivingE.selected)

      // Only the first delete request is in flight initially (FIFO).
      XCTAssertEqual(historyRequests(op: "delete").compactMap { $0["hash"] as? String }, ["A"])
      XCTAssertEqual(historyRequests(op: "delete").first?["recordId"] as? Int, 1)
      XCTAssertTrue(historyRequests(op: "history-sync").isEmpty)

      // Drain A -> B -> C -> D strictly in order.
      let expected = [("A", 1, 101), ("B", 2, 102), ("C", 3, 103), ("D", 4, 104)]
      for (index, entry) in expected.enumerated() {
        let current = try XCTUnwrap(historyRequests(op: "delete").last)
        XCTAssertEqual(current["hash"] as? String, entry.0)
        XCTAssertEqual(current["recordId"] as? Int, entry.1)
        replyHistory(controller, current, data: ["removalUndo": entry.2, "removedHash": entry.0])
        let dispatched = historyRequests(op: "delete").compactMap { $0["hash"] as? String }
        if index + 1 < expected.count {
          XCTAssertEqual(dispatched, Array(expected.prefix(index + 2).map(\.0)))
        } else {
          XCTAssertEqual(dispatched, ["A", "B", "C", "D"])
        }
        // Still zero trailing syncs while draining or immediately before debounce elapses.
        XCTAssertTrue(historyRequests(op: "history-sync").isEmpty)
      }

      // After 150ms idle debounce, exactly one authoritative history-sync fires.
      runMainLoop(atLeast: 0.22) { !historyRequests(op: "history-sync").isEmpty }
      XCTAssertEqual(historyRequests(op: "history-sync").count, 1)

      // Pressing Cmd+Z restores ONLY the latest deleted record (D, token 104).
      XCTAssertTrue(window.performKeyEquivalent(with: try key(6, characters: "z", window: window, flags: .command)))
      let undo = try XCTUnwrap(historyRequests(op: "undo-delete").last)
      XCTAssertEqual(undo["removalUndo"] as? Int, 104)
    }
  }

  func testUndoWhileDeletionsAreDrainingWaitsForQueueAndRestoresLatestDeletedRecord() throws {
    try withHistoryPanel(hashes: ["A", "B", "C"]) { controller, list, _ in
      let window = try XCTUnwrap(list.window as? NativeHistoryPanel)
      loadCards(controller, hashes: ["A", "B", "C"])

      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      XCTAssertEqual(historyRequests(op: "delete").compactMap { $0["hash"] as? String }, ["A"])

      // Trigger Cmd+Z while A is in flight and B is queued.
      XCTAssertTrue(window.performKeyEquivalent(with: try key(6, characters: "z", window: window, flags: .command)))
      XCTAssertTrue(historyRequests(op: "undo-delete").isEmpty, "Undo must not race in-flight deletes")

      let deleteA = try XCTUnwrap(historyRequests(op: "delete").last)
      replyHistory(controller, deleteA, data: ["removalUndo": 201, "removedHash": "A"])
      XCTAssertTrue(historyRequests(op: "undo-delete").isEmpty, "Undo must wait for queued B too")

      let deleteB = try XCTUnwrap(historyRequests(op: "delete").last)
      XCTAssertEqual(deleteB["hash"] as? String, "B")
      replyHistory(controller, deleteB, data: ["removalUndo": 202, "removedHash": "B"])

      let undo = try XCTUnwrap(historyRequests(op: "undo-delete").last)
      XCTAssertEqual(undo["removalUndo"] as? Int, 202)
      replyHistory(controller, undo, data: ["restored": true, "removalUndo": NSNull(), "removedHash": NSNull()])
      XCTAssertEqual(historyRequests(op: "history-sync").count, 1, "Undo should reconcile immediately")
    }
  }

  func testQueuedDeletionFailurePreservesPreviousUndoAndReconcilesAuthoritatively() throws {
    try withHistoryPanel(hashes: ["A", "B", "C"]) { controller, list, _ in
      let window = try XCTUnwrap(list.window as? NativeHistoryPanel)
      loadCards(controller, hashes: ["A", "B", "C"])

      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)

      let deleteA = try XCTUnwrap(historyRequests(op: "delete").last)
      replyHistory(controller, deleteA, data: ["removalUndo": 301, "removedHash": "A"])

      let deleteB = try XCTUnwrap(historyRequests(op: "delete").last)
      XCTAssertEqual(deleteB["hash"] as? String, "B")
      replyHistory(controller, deleteB, data: NSNull(), error: "fixture database busy")

      // Failed deletion triggers immediate authoritative sync without waiting 150ms.
      let sync = try XCTUnwrap(historyRequests(op: "history-sync").last)
      let checkpoint = try XCTUnwrap(sync["checkpoint"] as? [String: Any])
      replyHistory(controller, sync, data: [
        "token": ["viewId": "history-view", "revision": 2], "baseRevision": 1, "full": false,
        "pages": [["pageIndex": 0, "hashes": ["B", "C"]]], "refs": [refDict("B", id: 2), refDict("C", id: 3)],
        "knownCount": 2, "hasMore": false, "anchorIndex": 0, "selectedIndex": 0, "offset": 0,
        "viewportRevision": checkpoint["viewportRevision"] ?? 0, "invalidated": [],
        "resourcesChanged": false, "removalUndo": 301, "removedHash": "A",
      ])

      XCTAssertEqual(controller.collectionView(list, numberOfItemsInSection: 0), 2)
      loadCards(controller, hashes: ["B"])
      XCTAssertEqual(visibleHashes(in: list), ["B", "C"])
      // Previous valid Undo snapshot (A, token 301) is still active.
      XCTAssertTrue(window.performKeyEquivalent(with: try key(6, characters: "z", window: window, flags: .command)))
      XCTAssertEqual(historyRequests(op: "undo-delete").last?["removalUndo"] as? Int, 301)
    }
  }

  func testLocalPageRechunkingCascadesAcrossPagesAndDropsPagesAfterUnloadedGap() {
    let page0 = (0..<36).map { ref("h\($0)") }
    let page1 = (36..<72).map { ref("h\($0)") }
    let shifted = PanelHistoryPages.removeItem(at: 2, from: [0: page0, 1: page1], count: 72)
    XCTAssertEqual(shifted?.count, 71)
    XCTAssertEqual(shifted?.pages[0]?.count, 36)
    XCTAssertEqual(shifted?.pages[0]?[2].hash, "h3")
    XCTAssertEqual(shifted?.pages[0]?[35].hash, "h36")
    XCTAssertEqual(shifted?.pages[1]?.count, 35)
    XCTAssertEqual(shifted?.pages[1]?.first?.hash, "h37")

    // With an unloaded page 1 gap, page 2 is dropped so indices never misalign.
    let gapped = PanelHistoryPages.removeItem(at: 0, from: [0: page0, 2: [ref("h72")]], count: 73)
    XCTAssertEqual(gapped?.count, 72)
    XCTAssertEqual(gapped?.pages[0]?.count, 35)
    XCTAssertNil(gapped?.pages[2])
  }

  func testExternalDirtyAndStaleSyncWaitUntilRapidDeletionDrains() throws {
    try withHistoryPanel(hashes: ["A", "B", "C"]) { controller, list, _ in
      let window = try XCTUnwrap(list.window as? NativeHistoryPanel)
      loadCards(controller, hashes: ["A", "B", "C"])

      // Start a history-sync before any deletion begins.
      controller.bridge.receive(["session": 77, "event": "history-dirty"])
      let staleSync = try XCTUnwrap(historyRequests(op: "history-sync").last)
      let staleCheckpoint = try XCTUnwrap(staleSync["checkpoint"] as? [String: Any])

      // Rapidly delete A and B while that pre-delete sync is still in flight.
      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)

      // External history-dirty arrives mid-burst; must not trigger a sync while draining.
      controller.bridge.receive(["session": 77, "event": "history-dirty"])
      XCTAssertEqual(historyRequests(op: "history-sync").count, 1)

      // Stale pre-delete sync returns while removals are in flight; must be discarded.
      replyHistory(controller, staleSync, data: [
        "token": ["viewId": "history-view", "revision": 2], "baseRevision": 1, "full": false,
        "pages": [["pageIndex": 0, "hashes": ["A", "B", "C"]]],
        "refs": [refDict("A", id: 1), refDict("B", id: 2), refDict("C", id: 3)],
        "knownCount": 3, "hasMore": false, "anchorIndex": 0, "selectedIndex": 0, "offset": 0,
        "viewportRevision": staleCheckpoint["viewportRevision"] ?? 0, "invalidated": [],
        "resourcesChanged": false,
      ])
      XCTAssertEqual(controller.collectionView(list, numberOfItemsInSection: 0), 1)
      XCTAssertEqual(visibleHashes(in: list), ["C"])

      // Drain A and B.
      let deleteA = try XCTUnwrap(historyRequests(op: "delete").last)
      replyHistory(controller, deleteA, data: ["removalUndo": 401, "removedHash": "A"])
      let deleteB = try XCTUnwrap(historyRequests(op: "delete").last)
      replyHistory(controller, deleteB, data: ["removalUndo": 402, "removedHash": "B"])

      // After idle debounce, one authoritative sync fires and applies external addition D.
      runMainLoop(atLeast: 0.22) { historyRequests(op: "history-sync").count >= 2 }
      XCTAssertEqual(historyRequests(op: "history-sync").count, 2)
      let freshSync = try XCTUnwrap(historyRequests(op: "history-sync").last)
      let freshCheckpoint = try XCTUnwrap(freshSync["checkpoint"] as? [String: Any])
      replyHistory(controller, freshSync, data: [
        "token": ["viewId": "history-view", "revision": 3], "baseRevision": 1, "full": false,
        "pages": [["pageIndex": 0, "hashes": ["D", "C"]]],
        "refs": [refDict("D", id: 4), refDict("C", id: 3)],
        "knownCount": 2, "hasMore": false, "anchorIndex": 0, "selectedIndex": 1, "offset": 0,
        "viewportRevision": freshCheckpoint["viewportRevision"] ?? 0, "invalidated": [],
        "resourcesChanged": false, "removalUndo": 402, "removedHash": "B",
      ])
      XCTAssertEqual(controller.collectionView(list, numberOfItemsInSection: 0), 2)
    }
  }

  func testTabSwitchDuringQueuedDeletionsFiltersQueuedTargetsAndContinuesDraining() throws {
    try withHistoryPanel(hashes: ["A", "B", "C"]) { controller, list, _ in
      let window = try XCTUnwrap(list.window as? NativeHistoryPanel)
      let toolbar = try XCTUnwrap(allHistoryViews(try XCTUnwrap(window.contentView)).compactMap {
        $0 as? PanelToolbar
      }.first)
      loadCards(controller, hashes: ["A", "B", "C"])

      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      let deleteA = try XCTUnwrap(historyRequests(op: "delete").last)
      XCTAssertEqual(deleteA["hash"] as? String, "A")

      // Switch to Favorites while A is in flight and B is queued.
      toolbar.onFilter?(1)
      let openFav = try XCTUnwrap(historyRequests(op: "open").last)
      XCTAssertEqual(openFav["tabId"] as? String, "favorite")

      // Favorites query returns containing B and C before B's delete hits SQLite.
      replyHistory(controller, openFav, data: [
        "token": ["viewId": "fav-view", "revision": 1], "pageIndex": 0, "startIndex": 0,
        "items": [refDict("B", id: 2), refDict("C", id: 3)], "knownCount": 2, "hasMore": false,
      ])
      // Still-queued B must be filtered out so it does not flash back.
      XCTAssertEqual(controller.collectionView(list, numberOfItemsInSection: 0), 1)

      // Both A and B continue draining in order.
      replyHistory(controller, deleteA, data: ["removalUndo": 501, "removedHash": "A"])
      let deleteB = try XCTUnwrap(historyRequests(op: "delete").last)
      XCTAssertEqual(deleteB["hash"] as? String, "B")
      replyHistory(controller, deleteB, data: ["removalUndo": 502, "removedHash": "B"])

      // History removal discarded event clears Undo cleanly.
      controller.bridge.receive(["session": 77, "event": "history-removal-discarded"])
      XCTAssertFalse(window.performKeyEquivalent(with: try key(6, characters: "z", window: window, flags: .command)))
      XCTAssertTrue(historyRequests(op: "undo-delete").isEmpty)
    }
  }

  func testSearchEditorRetainsTextUndoAndBackspaceWhileHistoryUndoIsAvailable() throws {
    try withHistoryPanel(hashes: ["A", "B"]) { controller, list, _ in
      let window = try XCTUnwrap(list.window as? NativeHistoryPanel)
      loadCards(controller, hashes: ["A", "B"])

      // Delete A so a valid history Undo snapshot is active.
      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      let deleteA = try XCTUnwrap(historyRequests(op: "delete").last)
      replyHistory(controller, deleteA, data: ["removalUndo": 601, "removedHash": "A"])

      // Focus the search field and enter text.
      XCTAssertTrue(window.performKeyEquivalent(with: try key(3, characters: "f", window: window, flags: .command)))
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.03))
      let search = try XCTUnwrap(allHistoryViews(try XCTUnwrap(window.contentView)).compactMap {
        $0 as? NSSearchField
      }.first)
      if search.currentEditor() !== window.firstResponder { _ = window.makeFirstResponder(search) }
      let editor = try XCTUnwrap(search.currentEditor() as? NSTextView)
      editor.insertText("abc", replacementRange: NSRange(location: 0, length: 0))

      // Cmd+Z while search editor is focused must NOT invoke history undo.
      _ = window.performKeyEquivalent(with: try key(6, characters: "z", window: window, flags: .command))
      XCTAssertTrue(historyRequests(op: "undo-delete").isEmpty)

      // Backspace while search editor is focused must NOT delete history card B.
      editor.deleteBackward(nil)
      XCTAssertEqual(historyRequests(op: "delete").count, 1)
    }
  }

  func testLegacyToolbarUndoButtonTracksAvailabilityAndDisabledStateWhileDraining() throws {
    _ = NSApplication.shared
    let toolbar = PanelLegacyToolbar(frame: NSRect(x: 0, y: 0, width: 800, height: 48))
    let search = PanelSearchField()
    toolbar.configure(scale: 1, search: search, developerTools: false)
    var clicks = 0
    toolbar.onUndoHistory = { clicks += 1 }
    let undo = try XCTUnwrap(allHistoryViews(toolbar).compactMap { $0 as? PanelIconButton }.first {
      $0.symbol == "arrow.uturn.backward"
    })
    XCTAssertTrue(undo.isHidden)

    toolbar.setHistoryUndoAvailable(true, enabled: false)
    XCTAssertFalse(undo.isHidden)
    XCTAssertFalse(undo.isEnabled)
    undo.performClick(nil)
    XCTAssertEqual(clicks, 0, "Disabled Undo button must not fire while draining")

    toolbar.setHistoryUndoAvailable(true, enabled: true)
    XCTAssertFalse(undo.isHidden)
    XCTAssertTrue(undo.isEnabled)
    undo.performClick(nil)
    XCTAssertEqual(clicks, 1)

    toolbar.setHistoryUndoAvailable(false, enabled: false)
    XCTAssertTrue(undo.isHidden)
    toolbar.releaseContent()
  }

  func testFilteredFullPageWithHasMoreClampsCountWithoutNilHolesAndSupportsSubsequentDeletion() throws {
    let hashes = (0..<36).map { "p\($0)" }
    try withHistoryPanel(hashes: hashes) { controller, list, _ in
      let window = try XCTUnwrap(list.window as? NativeHistoryPanel)
      let toolbar = try XCTUnwrap(allHistoryViews(try XCTUnwrap(window.contentView)).compactMap {
        $0 as? PanelToolbar
      }.first)

      // Rapidly delete p0 and p1 while p0 is still in flight.
      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      let delete0 = try XCTUnwrap(historyRequests(op: "delete").last)
      XCTAssertEqual(delete0["hash"] as? String, "p0")

      // Switch to Favorites and return a full 36-item page with knownCount=100, hasMore=true.
      toolbar.onFilter?(1)
      let openFav = try XCTUnwrap(historyRequests(op: "open").last)
      let fullRefs = hashes.enumerated().map { refDict($0.element, id: $0.offset + 1) }
      replyHistory(controller, openFav, data: [
        "token": ["viewId": "fav-paged", "revision": 1], "pageIndex": 0, "startIndex": 0,
        "items": fullRefs, "knownCount": 100, "hasMore": true,
      ])

      // Count must be clamped to 34 with hasMore=false temporarily (no nil slots at 34..35).
      XCTAssertEqual(controller.collectionView(list, numberOfItemsInSection: 0), 34)

      // Deleting the next card (p2, now at index 0) must succeed without index misalignment.
      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      XCTAssertEqual(controller.collectionView(list, numberOfItemsInSection: 0), 33)

      // Drain p0 -> p1 -> p2.
      replyHistory(controller, delete0, data: ["removalUndo": 701, "removedHash": "p0"])
      let delete1 = try XCTUnwrap(historyRequests(op: "delete").last)
      XCTAssertEqual(delete1["hash"] as? String, "p1")
      replyHistory(controller, delete1, data: ["removalUndo": 702, "removedHash": "p1"])
      let delete2 = try XCTUnwrap(historyRequests(op: "delete").last)
      XCTAssertEqual(delete2["hash"] as? String, "p2")
      replyHistory(controller, delete2, data: ["removalUndo": 703, "removedHash": "p2"])

      // Trailing authoritative sync restores true knownCount=97 and hasMore=true (98 with tail slot).
      runMainLoop(atLeast: 0.22) { !historyRequests(op: "history-sync").isEmpty }
      let sync = try XCTUnwrap(historyRequests(op: "history-sync").last)
      let checkpoint = try XCTUnwrap(sync["checkpoint"] as? [String: Any])
      let nextHashes = (3..<39).map { "p\($0)" }
      let nextRefs = nextHashes.enumerated().map { refDict($0.element, id: $0.offset + 4) }
      replyHistory(controller, sync, data: [
        "token": ["viewId": "fav-paged", "revision": 2], "baseRevision": 1, "full": false,
        "pages": [["pageIndex": 0, "hashes": nextHashes]], "refs": nextRefs,
        "knownCount": 97, "hasMore": true, "anchorIndex": 0, "selectedIndex": 0, "offset": 0,
        "viewportRevision": checkpoint["viewportRevision"] ?? 0, "invalidated": [],
        "resourcesChanged": false, "removalUndo": 703, "removedHash": "p2",
      ])
      XCTAssertEqual(controller.collectionView(list, numberOfItemsInSection: 0), 98)
    }
  }

  func testPresentResumeAndDismissLifecycleDuringQueuedDeletionsAndTrailingSync() throws {
    // 1. Mid-drain history-resume filters queued/committed items and preserves newer removalUndo.
    try withHistoryPanel(hashes: ["A", "B", "C"]) { controller, list, _ in
      let window = try XCTUnwrap(list.window as? NativeHistoryPanel)
      loadCards(controller, hashes: ["A", "B", "C"])

      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      let deleteA = try XCTUnwrap(historyRequests(op: "delete").last)
      replyHistory(controller, deleteA, data: ["removalUndo": 801, "removedHash": "A"])
      let deleteB = try XCTUnwrap(historyRequests(op: "delete").last)
      XCTAssertEqual(deleteB["hash"] as? String, "B")

      // Re-present while B is still in flight; stale resume payload includes A, B, C and older undo 1.
      let resumeCountBefore = historyRequests(op: "history-resume").count
      controller.present()
      XCTAssertEqual(historyRequests(op: "history-resume").count, resumeCountBefore + 1)
      let resumeReq = try XCTUnwrap(historyRequests(op: "history-resume").last)
      replyHistory(controller, resumeReq, data: [
        "tabs": [], "tabId": "all", "keywords": "", "label": "", "delta": [
          "token": ["viewId": "history-view", "revision": 2], "baseRevision": 0, "full": true,
          "pages": [["pageIndex": 0, "hashes": ["A", "B", "C"]]],
          "refs": [refDict("A", id: 1), refDict("B", id: 2), refDict("C", id: 3)],
          "knownCount": 3, "hasMore": false, "anchorIndex": 0, "selectedIndex": 0, "offset": 0,
          "viewportRevision": 0, "invalidated": [], "resourcesChanged": false,
          "removalUndo": 1, "removedHash": "older",
        ],
      ])
      XCTAssertEqual(controller.collectionView(list, numberOfItemsInSection: 0), 1)

      // Finish B and confirm Cmd+Z uses 802 (not clobbered by stale resume undo 1).
      replyHistory(controller, deleteB, data: ["removalUndo": 802, "removedHash": "B"])
      XCTAssertTrue(window.performKeyEquivalent(with: try key(6, characters: "z", window: window, flags: .command)))
      XCTAssertEqual(historyRequests(op: "undo-delete").last?["removalUndo"] as? Int, 802)
    }

    // 2. Fresh history-resume after drain cancels the redundant 150ms trailing refresh timer.
    try withHistoryPanel(hashes: ["A", "B", "C"]) { controller, list, _ in
      let window = try XCTUnwrap(list.window as? NativeHistoryPanel)
      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      let deleteA = try XCTUnwrap(historyRequests(op: "delete").last)
      replyHistory(controller, deleteA, data: ["removalUndo": 811, "removedHash": "A"])

      controller.present()
      let resumeReq = try XCTUnwrap(historyRequests(op: "history-resume").last)
      replyHistory(controller, resumeReq, data: [
        "tabs": [], "tabId": "all", "keywords": "", "label": "", "delta": [
          "token": ["viewId": "history-view", "revision": 2], "baseRevision": 0, "full": true,
          "pages": [["pageIndex": 0, "hashes": ["B", "C"]]],
          "refs": [refDict("B", id: 2), refDict("C", id: 3)],
          "knownCount": 2, "hasMore": false, "anchorIndex": 0, "selectedIndex": 0, "offset": 0,
          "viewportRevision": 0, "invalidated": [], "resourcesChanged": false,
          "removalUndo": 811, "removedHash": "A",
        ],
      ])
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.22))
      XCTAssertTrue(historyRequests(op: "history-sync").isEmpty,
        "Fresh history-resume after drain should cancel the redundant trailing sync")
    }

    // 3. Animated dismiss clears pending deferred Undo so an ack arriving mid-hide does not fire undo.
    try withHistoryPanel(hashes: ["A", "B"], hideDuration: 250) { controller, list, _ in
      let window = try XCTUnwrap(list.window as? NativeHistoryPanel)
      XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
      let deleteA = try XCTUnwrap(historyRequests(op: "delete").last)
      XCTAssertTrue(window.performKeyEquivalent(with: try key(6, characters: "z", window: window, flags: .command)))
      controller.dismiss(animated: true)
      replyHistory(controller, deleteA, data: ["removalUndo": 821, "removedHash": "A"])
      XCTAssertTrue(historyRequests(op: "undo-delete").isEmpty,
        "Dismissing must cancel deferred Undo instead of firing during hide")
    }
  }

  func testPartiallyVisibleEdgeCardHoverDoesNotAutoScrollWhileArrowKeyDoes() throws {
    let hashes = (0..<10).map { "edge-\($0)" }
    try withHistoryPanel(hashes: hashes, width: 640) { controller, list, scroll in
      loadCards(controller, hashes: hashes)
      let window = try XCTUnwrap(list.window as? NativeHistoryPanel)
      let initialOffset: CGFloat = 110
      scroll.contentView.scroll(to: NSPoint(x: initialOffset, y: 0))
      scroll.reflectScrolledClipView(scroll.contentView)
      list.layoutSubtreeIfNeeded()
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
      if let extra = historyRequests(op: "cards").last {
        let wanted = (extra["hashes"] as? [String]) ?? []
        replyHistory(controller, extra, data: ["cards": wanted.map(cardDict)])
      }

      let clip = scroll.contentView.bounds
      var leftEdge: PanelCardView?
      var rightEdge: PanelCardView?
      for path in list.indexPathsForVisibleItems() {
        guard let item = list.item(at: path) as? PanelCardItem else { continue }
        let frame = item.view.frame
        if frame.minX < clip.minX && frame.maxX > clip.minX { leftEdge = item.cardView }
        if frame.minX < clip.maxX && frame.maxX > clip.maxX { rightEdge = item.cardView }
      }
      let leftCard = try XCTUnwrap(leftEdge, "Expected a partially clipped card on the left edge")
      let rightCard = try XCTUnwrap(rightEdge, "Expected a partially clipped card on the right edge")

      for edgeCard in [rightCard, leftCard, rightCard] {
        let point = edgeCard.convert(NSPoint(x: edgeCard.bounds.midX, y: edgeCard.bounds.midY), to: nil)
        let enter = try XCTUnwrap(NSEvent.enterExitEvent(with: .mouseEntered, location: point,
          modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber, context: nil,
          eventNumber: 1, trackingNumber: 0, userData: nil))
        let move = try XCTUnwrap(NSEvent.mouseEvent(with: .mouseMoved, location: point,
          modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber, context: nil,
          eventNumber: 2, clickCount: 0, pressure: 0))
        edgeCard.mouseEntered(with: enter)
        edgeCard.mouseMoved(with: move)
        XCTAssertTrue(edgeCard.selected)
        XCTAssertEqual(scroll.contentView.bounds.origin.x, initialOffset, accuracy: 0.5,
          "Hovering a partially clipped edge card must not auto-scroll")
        edgeCard.mouseExited(with: enter)
      }

      // Explicit Right arrow navigation from the hovered right-edge card scrolls it into view.
      XCTAssertTrue(window.keyHandler?(try key(124, characters: "", window: window)) == true)
      XCTAssertGreaterThan(scroll.contentView.bounds.origin.x, initialOffset)
    }
  }

  func testSynchronousBridgeRepliesSeeAssignedRequestIdsForResumeAndSync() throws {
    _ = NSApplication.shared
    let config = try JSONDecoder().decode(PanelConfiguration.self, from: Data("""
      {"session":77,"sizePreview":false,"language":"English","theme":"light","scale":1,
       "mousePasteMode":"double","hoverPreviewEnabled":false,"tabQuickSelectEnabled":true,
       "dockedFrame":{"x":0,"y":0,"width":1280,"height":302},
       "panelHeight":302,"horizontalBleed":0,"showDuration":0,"hideDuration":0,
       "showCurve":[],"hideCurve":[],"developerReconfigure":true}
      """.utf8))
    historyPanelRequests = []
    defer { syncHistoryReplyHandler = nil }
    let callbacks = VPastePanelCallbacks(abi_version: 1, request: { bytes, count in
      guard let bytes, let value = try? JSONSerialization.jsonObject(with: Data(bytes: bytes, count: count))
        as? [String: Any] else { return }
      MainActor.assumeIsolated {
        historyPanelRequests.append(value)
        syncHistoryReplyHandler?(value)
      }
    }, set_key: { _ in })
    let controller = NativePanelController(callbacks: callbacks, config: config)
    defer { controller.dismiss(animated: false) }

    var syncAttempts = 0
    syncHistoryReplyHandler = { [weak controller] request in
      guard let controller, let op = request["op"] as? String else { return }
      switch op {
      case "history-resume":
        self.replyHistory(controller, request, data: [
          "tabs": [], "tabId": "all", "keywords": "", "label": "", "delta": [
            "token": ["viewId": "history-view", "revision": 1], "baseRevision": 0, "full": true,
            "pages": [["pageIndex": 0, "hashes": ["A", "B", "C"]]],
            "refs": [self.refDict("A", id: 1), self.refDict("B", id: 2), self.refDict("C", id: 3)],
            "knownCount": 3, "hasMore": false, "anchorIndex": 0, "selectedIndex": 0, "offset": 0,
            "viewportRevision": 0, "invalidated": [], "resourcesChanged": false,
          ],
        ])
      case "delete":
        let hash = request["hash"] as? String ?? ""
        self.replyHistory(controller, request, data: ["removalUndo": 901, "removedHash": hash])
      case "history-sync":
        syncAttempts += 1
        // 防止回归时因误判 stale 触发无限递归。
        guard syncAttempts <= 3 else { return }
        let checkpoint = request["checkpoint"] as? [String: Any]
        self.replyHistory(controller, request, data: [
          "token": ["viewId": "history-view", "revision": 2], "baseRevision": 1, "full": false,
          "pages": [["pageIndex": 0, "hashes": ["D", "B", "C"]]],
          "refs": [self.refDict("D", id: 4), self.refDict("B", id: 2), self.refDict("C", id: 3)],
          "knownCount": 3, "hasMore": false, "anchorIndex": 0, "selectedIndex": 0, "offset": 0,
          "viewportRevision": checkpoint?["viewportRevision"] ?? 0, "invalidated": [],
          "resourcesChanged": false, "removalUndo": 901, "removedHash": "A",
        ])
      case "open":
        self.replyHistory(controller, request, data: [
          "token": ["viewId": "fav-view", "revision": 1], "pageIndex": 0, "startIndex": 0,
          "items": [self.refDict("E", id: 5)], "knownCount": 1, "hasMore": false,
        ])
      default:
        break
      }
    }

    // 1. history-resume 同步回包时不应读到旧值 0 而被误判为过期响应，也不会多发冗余 history-sync。
    controller.present()
    let window = try XCTUnwrap(NSApp.windows.first { $0.delegate === controller } as? NativeHistoryPanel)
    let root = try XCTUnwrap(window.contentView)
    let views = allHistoryViews(root)
    let list = try XCTUnwrap(views.compactMap { $0 as? PanelList }.first)
    let toolbar = try XCTUnwrap(views.compactMap { $0 as? PanelToolbar }.first)
    window.makeKeyAndOrderFront(nil)
    window.makeFirstResponder(list)
    list.layoutSubtreeIfNeeded()
    XCTAssertEqual(historyRequests(op: "history-resume").count, 1)
    XCTAssertTrue(historyRequests(op: "history-sync").isEmpty)
    XCTAssertEqual(controller.collectionView(list, numberOfItemsInSection: 0), 3)

    // 2. 删除同步回包更新 removalStateAfter 后，紧随的同步 history-sync 不应被误判为 stale 或递归重试。
    XCTAssertTrue(window.keyHandler?(try key(51, characters: "\u{7f}", window: window)) == true)
    XCTAssertEqual(historyRequests(op: "delete").count, 1)
    XCTAssertEqual(controller.collectionView(list, numberOfItemsInSection: 0), 2)

    controller.bridge.receive(["session": 77, "event": "history-dirty"])
    XCTAssertEqual(historyRequests(op: "history-sync").count, 1)
    XCTAssertEqual(controller.collectionView(list, numberOfItemsInSection: 0), 3)

    // 3. 切换标签触发同步 open 回包也应正确消费而不残留脏请求状态。
    toolbar.onFilter?(1)
    XCTAssertEqual(historyRequests(op: "open").count, 1)
    XCTAssertEqual(controller.collectionView(list, numberOfItemsInSection: 0), 1)
  }

  func testPinnedCardResetCursorRectsHandlesClippedPinMarkAndOffscreenCard() throws {
    _ = NSApplication.shared
    let window = NSWindow(
      contentRect: NSRect(x: 0, y: 0, width: 240, height: 230),
      styleMask: .borderless, backing: .buffered, defer: false)
    let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 240, height: 230))
    let document = NSView(frame: NSRect(x: 0, y: 0, width: 800, height: 230))
    let cardView = PanelCardView(frame: NSRect(x: 0, y: 0, width: 220, height: 230))
    document.addSubview(cardView)
    scroll.documentView = document
    window.contentView = scroll
    window.orderBack(nil)
    defer { cardView.releaseContent(); window.orderOut(nil); window.contentView = nil }

    let data = try JSONSerialization.data(withJSONObject: [
      "hash": "pinned-card", "itemType": "Text", "text": "hello", "source": "", "sourceIcon": "",
      "remote": false, "time": 1, "color": "", "favorite": false, "pinned": true, "pinnedAt": 1,
      "tags": [], "assetPath": "", "animationPath": "", "dimensions": "", "mediaWidth": 0,
      "mediaHeight": 0, "displayTitle": "", "displaySubtitle": "", "displaySymbol": "",
      "fileFormat": "", "isGif": false, "rich": [], "exportImage": false,
    ])
    let card = try JSONDecoder().decode(PanelCard.self, from: data)
    cardView.configure(
      card, placeholder: "", media: PanelMedia(), scale: 1, query: "",
      selected: false)
    scroll.layoutSubtreeIfNeeded()

    // 1. 卡片完整可见时，resetCursorRects 正常注册卡片与置顶按钮的光标区域。
    let visibleCardRect = cardView.bounds.intersection(cardView.visibleRect)
    XCTAssertFalse(visibleCardRect.isNull)
    XCTAssertEqual(visibleCardRect.width, 220, accuracy: 0.5)
    window.invalidateCursorRects(for: cardView)
    cardView.resetCursorRects()

    // 2. pinMark 被横向裁切出 visibleRect（intersection 返回 CGRect.null）时，不应抛异常崩溃。
    window.setContentSize(NSSize(width: 160, height: 230))
    scroll.frame = NSRect(x: 0, y: 0, width: 160, height: 230)
    scroll.layoutSubtreeIfNeeded()
    XCTAssertEqual(cardView.bounds.intersection(cardView.visibleRect).width, 160, accuracy: 0.5)
    window.invalidateCursorRects(for: cardView)
    cardView.resetCursorRects()

    // 3. 卡片完全滚出 visibleRect（bounds 与 visibleRect 相交为 CGRect.null 或空）时，不应抛异常。
    scroll.contentView.setBoundsOrigin(NSPoint(x: 400, y: 0))
    scroll.reflectScrolledClipView(scroll.contentView)
    let offscreenRect = cardView.bounds.intersection(cardView.visibleRect)
    XCTAssertTrue(offscreenRect.isNull || offscreenRect.isEmpty)
    window.invalidateCursorRects(for: cardView)
    cardView.resetCursorRects()
  }

  private func ref(_ hash: String) -> PanelRef {
    PanelRef(hash: hash, itemType: "Text", time: 1, label: 0, appSource: "", titleColor: "")
  }

  private func refDict(_ hash: String, id: Int) -> [String: Any] {
    ["id": id, "hash": hash, "itemType": "Text", "time": 1, "label": 0, "appSource": "", "titleColor": ""]
  }

  private func cardDict(_ hash: String) -> [String: Any] {
    ["hash": hash, "itemType": "Text", "text": hash, "source": "", "sourceIcon": "",
     "remote": false, "time": 1, "color": "", "favorite": false, "tags": [], "assetPath": "",
     "animationPath": "", "dimensions": "", "mediaWidth": 0, "mediaHeight": 0, "displayTitle": "",
     "displaySubtitle": "", "displaySymbol": "", "fileFormat": "", "isGif": false, "rich": [],
     "exportImage": false]
  }

  private func historyRequests(op: String) -> [[String: Any]] {
    historyPanelRequests.filter { $0["op"] as? String == op }
  }

  private func replyHistory(
    _ controller: NativePanelController, _ request: [String: Any], data: Any, error: String? = nil
  ) {
    var response: [String: Any] = ["session": 77, "data": data]
    response["id"] = request["id"]
    response["error"] = error
    controller.bridge.receive(response)
  }

  private func loadCards(_ controller: NativePanelController, hashes: [String]) {
    runMainLoop(atLeast: 0.05) { historyRequests(op: "cards").last != nil }
    if let cardsReq = historyRequests(op: "cards").last {
      replyHistory(controller, cardsReq, data: ["cards": hashes.map(cardDict)])
    }
  }

  private func visibleHashes(in list: PanelList) -> [String] {
    list.indexPathsForVisibleItems().sorted(by: { $0.item < $1.item }).compactMap {
      (list.item(at: $0) as? PanelCardItem)?.cardView.card?.hash
    }
  }

  private func cardView(in list: PanelList, hash: String) -> PanelCardView? {
    for path in list.indexPathsForVisibleItems() {
      if let view = (list.item(at: path) as? PanelCardItem)?.cardView, view.card?.hash == hash {
        return view
      }
    }
    return nil
  }

  private func withHistoryPanel(
    hashes: [String], width: Double = 1280, hideDuration: Double = 0,
    shortcut: PanelMenuShortcut = PanelMenuShortcut(key: "\r", shift: true),
    quickInputEnabled: Bool? = nil,
    _ body: (NativePanelController, PanelList, PanelScroll) throws -> Void
  ) throws {
    _ = NSApplication.shared
    var config = try JSONDecoder().decode(PanelConfiguration.self, from: Data("""
      {"session":77,"sizePreview":false,"language":"English","theme":"light","scale":1,
       "mousePasteMode":"double","hoverPreviewEnabled":false,"tabQuickSelectEnabled":true,
       "dockedFrame":{"x":0,"y":0,"width":\(width),"height":302},
       "panelHeight":302,"horizontalBleed":0,"showDuration":0,"hideDuration":\(hideDuration),
       "showCurve":[],"hideCurve":[],"developerReconfigure":true}
      """.utf8))
    config.plainTextShortcut = shortcut
    config.quickInputEnabled = quickInputEnabled
    historyPanelRequests = []
    let callbacks = VPastePanelCallbacks(abi_version: 1, request: { bytes, count in
      guard let bytes, let value = try? JSONSerialization.jsonObject(with: Data(bytes: bytes, count: count))
        as? [String: Any] else { return }
      MainActor.assumeIsolated { historyPanelRequests.append(value) }
    }, set_key: { _ in })
    let controller = NativePanelController(callbacks: callbacks, config: config)
    defer { controller.dismiss(animated: false) }
    controller.present()
    let initial = try XCTUnwrap(historyRequests(op: "history-resume").first)
    let refs = hashes.enumerated().map { refDict($0.element, id: $0.offset + 1) }
    replyHistory(controller, initial, data: [
      "tabs": [], "tabId": "all", "keywords": "", "label": "", "delta": [
        "token": ["viewId": "history-view", "revision": 1], "baseRevision": 0, "full": true,
        "pages": [["pageIndex": 0, "hashes": hashes]], "refs": refs, "knownCount": hashes.count,
        "hasMore": false, "anchorIndex": 0, "selectedIndex": 0, "offset": 0,
        "viewportRevision": 0, "invalidated": [], "resourcesChanged": false,
      ],
    ])
    let window = try XCTUnwrap(NSApp.windows.first { $0.delegate === controller })
    let root = try XCTUnwrap(window.contentView)
    let views = allHistoryViews(root)
    let list = try XCTUnwrap(views.compactMap { $0 as? PanelList }.first)
    let scroll = try XCTUnwrap(views.compactMap { $0 as? PanelScroll }.first)
    window.makeKeyAndOrderFront(nil)
    window.makeFirstResponder(list)
    list.layoutSubtreeIfNeeded()
    try body(controller, list, scroll)
  }

  private func key(
    _ code: UInt16, characters: String, window: NSWindow, flags: NSEvent.ModifierFlags = [],
    repeating: Bool = false
  ) throws -> NSEvent {
    try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0,
      windowNumber: window.windowNumber, context: nil, characters: characters,
      charactersIgnoringModifiers: characters, isARepeat: repeating, keyCode: code))
  }

  private func allHistoryViews(_ root: NSView) -> [NSView] {
    [root] + root.subviews.flatMap(allHistoryViews)
  }
}
