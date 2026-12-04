import AppKit
import XCTest

@MainActor
final class MacOSTrayMenuTests: XCTestCase {
  private func content(paused: Bool, update: Int?) throws -> TrayMenuContent {
    var rows: [[String: Any]] = [
      ["id": 1, "title": paused ? "恢复记录" : "Pause Recording",
        "recording": ["paused": paused, "label": paused ? "已暂停" : "On"]],
      ["id": 4, "title": "Show Main Panel", "separatorBefore": true,
        "shortcut": ["key": " ", "command": true, "control": false, "option": false, "shift": true]],
      ["id": 5, "title": "Settings",
        "shortcut": ["key": ",", "command": true, "control": false, "option": false, "shift": false]],
    ]
    if let update {
      rows.append(["id": update, "title": update == 2 ? "Update and restart" : "Update in App Store",
        "separatorBefore": true])
    }
    rows.append(["id": 6, "title": "Quit", "separatorBefore": update == nil,
      "shortcut": ["key": "q", "command": true, "control": false, "option": false, "shift": false]])
    let data = try JSONSerialization.data(withJSONObject: ["title": "Fixture tray", "rows": rows])
    return try JSONDecoder().decode(TrayMenuContent.self, from: data)
  }

  func testNativeSeparatorsIconsAndKeyEquivalentsAcrossUpdateStates() throws {
    _ = NSApplication.shared
    for update: Int? in [nil, 2, 3] {
      let selection = TrayMenuSelection()
      let model = try content(paused: update == 2, update: update)
      let menu = model.makeMenu(selection: selection)
      var expected = [1, 0, 4, 5, 0]
      if let update { expected.append(update) }
      expected.append(6)
      XCTAssertEqual(menu.items.map { $0.isSeparatorItem ? 0 : $0.tag }, expected)
      XCTAssertEqual(menu.items.filter(\.isSeparatorItem).count, 2)
      let entries = menu.items.filter { !$0.isSeparatorItem }
      for entry in entries {
        let image = try XCTUnwrap(entry.image)
        XCTAssertEqual(image.isTemplate, entry.tag != 1)
        if #available(macOS 27.0, *), entry.responds(to: NSSelectorFromString("preferredImageVisibility")) {
          XCTAssertEqual((entry.value(forKey: "preferredImageVisibility") as? NSNumber)?.intValue, 1)
        }
      }
      XCTAssertEqual(menu.item(withTag: 4)?.keyEquivalent, " ")
      XCTAssertEqual(menu.item(withTag: 4)?.keyEquivalentModifierMask, [.command, .shift])
      XCTAssertEqual(menu.item(withTag: 5)?.keyEquivalent, ",")
      XCTAssertEqual(menu.item(withTag: 6)?.keyEquivalent, "q")
      let recording = try XCTUnwrap(menu.item(withTag: 1))
      let normal = try XCTUnwrap(recording.image)
      XCTAssertTrue(recording.keyEquivalent.isEmpty)
      selection.menu(menu, willHighlight: recording)
      XCTAssertNotNil(recording.image)
      XCTAssertFalse(recording.image === normal)
      selection.menu(menu, willHighlight: menu.item(withTag: 4))
      XCTAssertTrue(recording.image === normal)
      if #available(macOS 14, *) {
        XCTAssertNotNil(menu.item(withTag: 1)?.badge)
      }
      menu.performActionForItem(at: menu.indexOfItem(withTag: update ?? 4))
      XCTAssertEqual(selection.action, Int32(update ?? 4))
      menu.performActionForItem(at: menu.indexOfItem(withTag: 6))
      XCTAssertEqual(selection.action, Int32(update ?? 4))
    }
  }

  func testUnsetShortcutRemainsEmptyAndRecordingRetainsSemanticColor() throws {
    let old = Data("""
      {"title":"Fixture","rows":[{"id":4,"title":"Show Main Panel"}]}
      """.utf8)
    let model = try JSONDecoder().decode(TrayMenuContent.self, from: old)
    let selection = TrayMenuSelection()
    XCTAssertTrue(model.makeMenu(selection: selection).items[0].keyEquivalent.isEmpty)
    for paused in [false, true] {
      let row = try content(paused: paused, update: nil).rows[0]
      let image = try XCTUnwrap(row.image())
      let bitmap = try XCTUnwrap(NSBitmapImageRep(data: try XCTUnwrap(image.tiffRepresentation)))
      let colors = (0..<bitmap.pixelsWide).flatMap { x in
        (0..<bitmap.pixelsHigh).compactMap { y in bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) }
      }
      XCTAssertTrue(colors.contains { color in
        color.alphaComponent > 0.8 && (paused
          ? color.redComponent > color.greenComponent + 0.2
          : color.greenComponent > color.redComponent + 0.2)
      })
    }
  }

  func testDeleteKeyEquivalentsDispatchOnlyTheirMatchingKey() throws {
    _ = NSApplication.shared
    let keys: [(character: String, keyCode: UInt16)] = [("\u{7f}", 51), ("\u{f728}", 117)]
    for (index, key) in keys.enumerated() {
      let row: [String: Any] = ["id": 4, "title": "Show Main Panel", "shortcut": [
        "key": key.character, "control": true, "command": false, "option": false, "shift": false,
      ]]
      let data = try JSONSerialization.data(withJSONObject: ["title": "Fixture tray", "rows": [row]])
      let selection = TrayMenuSelection()
      let menu = try JSONDecoder().decode(TrayMenuContent.self, from: data).makeMenu(selection: selection)
      func event(_ key: (character: String, keyCode: UInt16)) throws -> NSEvent {
        try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: .control,
          timestamp: 0, windowNumber: 0, context: nil, characters: key.character,
          charactersIgnoringModifiers: key.character, isARepeat: false, keyCode: key.keyCode))
      }
      XCTAssertFalse(menu.performKeyEquivalent(with: try event(keys[1 - index])))
      XCTAssertEqual(selection.action, 0)
      XCTAssertTrue(menu.performKeyEquivalent(with: try event(key)))
      XCTAssertEqual(selection.action, 4)
    }
  }
}
