import AppKit
import XCTest

@MainActor private var scriptRequests: [[String: Any]] = []

@MainActor
final class NativeTextScriptsTests: XCTestCase {
  private var bridge: PanelBridge!
  private var scripts: NativeTextScripts!
  private var window: NSWindow!
  private let board = NSPasteboard(name: .init("vpaste.m1.\(ProcessInfo.processInfo.processIdentifier)"))

  override func setUp() async throws {
    scriptRequests = []
    board.clearContents()
    board.setString("A", forType: .string)
    bridge = PanelBridge(VPastePanelCallbacks(abi_version: 1, request: { bytes, count in
      guard let bytes, let value = try? JSONSerialization.jsonObject(with: Data(bytes: bytes, count: count))
        as? [String: Any] else { return }
      MainActor.assumeIsolated { scriptRequests.append(value) }
    }, set_key: { _ in }), session: 1)
    window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 700, height: 500), styleMask: [.titled],
      backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    scripts = NativeTextScripts(bridge: bridge, hash: "card", chinese: false, isolated: true)
    scripts.show(on: window) {}
  }

  override func tearDown() async throws {
    scripts.finish()
    window.close()
    board.releaseGlobally()
  }

  func testCopyWritesTheVerifiedResult() throws {
    try preview("result")
    copyResult()
    XCTAssertEqual(text, "A", "nothing is written before the original is checked")
    let check = try request("script-check")
    XCTAssertEqual(check["hash"] as? String, "card")
    XCTAssertEqual(check["run"] as? UInt64, try request("script-run")["id"] as? UInt64)
    reply(check, data: true)
    XCTAssertEqual(text, "result")
    copyResult()
    reply(try request("script-check"), data: true)
    XCTAssertEqual(text, "result", "its own write is not a conflict")
    XCTAssertTrue(status.contains("Copied"))
  }

  // Report item 18.
  func testCopyKeepsNewerPasteboardContentAndThePreview() throws {
    try preview("result")
    write("B")
    copyResult()
    if let check = last("script-check") { reply(check, data: true) }
    XCTAssertEqual(text, "B")
    XCTAssertEqual(output.string, "result")
    XCTAssertFalse(button("Copy result").isEnabled)
    XCTAssertTrue(status.contains("Clipboard changed"))
    XCTAssertEqual(count("script-run"), 1, "no automatic retry")
  }

  func testPasteboardChangesWhileRunningOrCheckingAlsoConflict() throws {
    button("Run").performClick(nil)
    write("B")
    reply(try request("script-run"), data: "result")
    copyResult()
    if let check = last("script-check") { reply(check, data: true) }
    XCTAssertEqual(text, "B")
    try preview("again")
    copyResult()
    write("C")
    reply(try request("script-check"), data: true)
    XCTAssertEqual(text, "C")
    XCTAssertEqual(output.string, "again")
  }

  // Report item 19.
  func testChangedOrMissingOriginalIsNeverDelivered() throws {
    for (code, message) in [("script.stale", "Original changed"), ("script.missing", "Original unavailable")] {
      try preview("result")
      copyResult()
      if let check = last("script-check") { reply(check, error: code) }
      XCTAssertEqual(text, "A")
      XCTAssertEqual(output.string, "result")
      XCTAssertFalse(button("Copy result").isEnabled)
      XCTAssertTrue(status.contains(message), status)
    }
  }

  func testCancellingTheCheckDropsItsLateReply() throws {
    try preview("result")
    copyResult()
    let check = try request("script-check")
    button("Cancel").performClick(nil)
    reply(check, data: true)
    XCTAssertEqual(text, "A")
    XCTAssertFalse(button("Copy result").isEnabled)
  }

  func testLateResultsNeverReplaceTheCurrentRun() throws {
    button("Run").performClick(nil)
    let old = try request("script-run")
    button("Cancel").performClick(nil)
    XCTAssertEqual(try request("script-cancel")["run"] as? UInt64, old["id"] as? UInt64)
    reply(old, data: "old")
    XCTAssertEqual(output.string, "")
    button("Run").performClick(nil)
    let current = try request("script-run")
    XCTAssertNotEqual(old["id"] as? UInt64, current["id"] as? UInt64)
    reply(old, data: "old")
    XCTAssertEqual(output.string, "")
    reply(current, data: "new")
    reply(old, data: "old")
    XCTAssertEqual(output.string, "new")
  }

  func testEmptyTextIsAResultButCannotBeCopied() throws {
    try preview("")
    XCTAssertTrue(status.contains("Done"), status)
    XCTAssertFalse(button("Copy result").isEnabled)
    button("Run").performClick(nil)
    reply(try request("script-run"), data: 7)
    XCTAssertTrue(status.contains("failed"), "a malformed reply is not an empty result")
  }

  func testBlankLineActionsAreSeparate() throws {
    for (query, action) in [("blank.collapse", "blank.collapse"), ("blank.delete", "blank.delete")] {
      let search = try XCTUnwrap(views(NSSearchField.self).first)
      search.stringValue = query
      scripts.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: search))
      XCTAssertEqual(views(NSTableView.self).first?.numberOfRows, 1)
      button("Run").performClick(nil)
      XCTAssertEqual(try request("script-run")["target"] as? String, action)
    }
  }

  private var text: String? { board.string(forType: .string) }
  private var output: NSTextView { views(NSTextView.self).first { !$0.isFieldEditor }! }
  private var status: String {
    views(NSTextField.self).filter { !($0 is NSSearchField) }.map(\.stringValue).joined(separator: "/")
  }
  private func write(_ value: String) {
    board.clearContents()
    board.setString(value, forType: .string)
  }
  private func preview(_ value: String) throws {
    button("Run").performClick(nil)
    reply(try request("script-run"), data: value)
    XCTAssertEqual(output.string, value)
  }
  private func copyResult() { button("Copy result").performClick(nil) }
  private func reply(_ request: [String: Any], data: Any) {
    bridge.receive(["session": 1, "id": request["id"]!, "data": data])
  }
  private func reply(_ request: [String: Any], error: String) {
    bridge.receive(["session": 1, "id": request["id"]!, "error": error])
  }
  private func count(_ op: String) -> Int { scriptRequests.filter { $0["op"] as? String == op }.count }
  private func last(_ op: String) -> [String: Any]? { scriptRequests.last { $0["op"] as? String == op } }
  private func request(_ op: String) throws -> [String: Any] { try XCTUnwrap(last(op), op) }
  private func button(_ title: String) -> NSButton { views(NSButton.self).first { $0.title == title }! }
  private func views<T: NSView>(_ type: T.Type) -> [T] {
    func all(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap(all) }
    return all(window.attachedSheet!.contentView!).compactMap { $0 as? T }
  }
}
