import AppKit
import XCTest

// Rust sends the merged label table with every snapshot, so tests read the same sources.
func nativeLabels(_ code: String) throws -> [String: String] {
  let lang = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
    .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("src/lang")
  func read(_ path: String) throws -> [String: Any] {
    let value = try JSONSerialization.jsonObject(with: Data(contentsOf: lang.appendingPathComponent(path)))
    return try XCTUnwrap(value as? [String: Any])
  }
  if code == "English" { return [:] }
  if code == "Chinese" {
    let shared = try XCTUnwrap(read("nativeChinese.json") as? [String: String])
    let mac = try XCTUnwrap(read("nativeChineseMac.json") as? [String: String])
    return shared.merging(mac) { $1 }
  }
  let pack = try read("locales/\(code).json")
  let translations = try XCTUnwrap(pack["translations"] as? [String: String])
  let keys = try XCTUnwrap(read("nativeKeys.json") as? [String: String])
  return try XCTUnwrap(pack["native"] as? [String: String])
    .merging(keys.compactMapValues { translations[$0] }) { $1 }
}

extension XCTestCase {
  /// Applies a language until the test ends, or only around `body` when one is given.
  func useLanguage(_ code: String) throws {
    PanelLanguage.labels = try nativeLabels(code)
    PanelLanguage.code = code
    addTeardownBlock { PanelLanguage.labels = [:]; PanelLanguage.code = "English" }
  }
  func withLanguage<T>(_ code: String, _ body: () throws -> T) throws -> T {
    let previous = (PanelLanguage.labels, PanelLanguage.code)
    defer { (PanelLanguage.labels, PanelLanguage.code) = previous }
    PanelLanguage.labels = try nativeLabels(code)
    PanelLanguage.code = code
    return try body()
  }
}

@MainActor
final class NativePanelLanguageTests: XCTestCase {
  func testEveryLanguageSwitchesOneTableAndKeepsFallbacks() throws {
    let expected = [
      "English": ("Pin", "Update in App Store", "Manually added to items"),
      "Chinese": ("置顶", "前往 App Store 更新", "手动添加到粘贴项"),
      "zh-Hant": ("置頂", "前往 App Store 更新", nil),
      "ja": (nil, "App Store で更新", nil), "es": (nil, nil, nil), "pt": (nil, nil, nil),
      "ko": ("고정", "App Store에서 업데이트", "항목에 수동 추가"),
      "fr": ("Épingler", "Mettre à jour sur l’App Store", "Ajout manuel aux éléments"),
      "de": ("Anheften", "Im App Store aktualisieren", "Manuell zu Einträgen hinzugefügt"),
    ] as [String: (String?, String?, String?)]
    for (code, text) in expected {
      try withLanguage(code) {
        let pin = PanelContextMenu.label("pin")
        let store = PanelUpdateAction.appStore.title
        let manual = PanelLanguage.text("Manually added to items")
        for (actual, wanted) in [(pin, text.0), (store, text.1), (manual, text.2)] {
          if let wanted { XCTAssertEqual(actual, wanted, code) }
        }
        if code != "English" {
          XCTAssertNotEqual(pin, "Pin", code)
          XCTAssertNotEqual(store, "Update in App Store", code)
          XCTAssertNotEqual(manual, "Manually added to items", code)
        }
        XCTAssertEqual(PanelLanguage.text("Unlisted runtime error"), "Unlisted runtime error")
        XCTAssertEqual(PanelContextMenu.label("unknown"), "unknown")
        XCTAssertEqual(PanelLanguage.text("Unlisted key", english: "Shown"), "Shown")
      }
    }
    XCTAssertEqual(PanelContextMenu.label("pin"), "Pin")
  }

  func testRelativeAgesFollowEveryLanguage() throws {
    let locales = ["English": "en_US", "Chinese": "zh_CN", "zh-Hant": "zh-Hant", "ja": "ja", "es": "es", "pt": "pt", "ko": "ko", "fr": "fr", "de": "de"]
    for (code, identifier) in locales {
      try withLanguage(code) { XCTAssertEqual(PanelLanguage.locale.identifier, identifier) }
    }
  }

  func testBridgeErrorsUseTheTableAndKeepUnknownDetails() throws {
    try useLanguage("Chinese")
    XCTAssertEqual(PanelLanguage.text("Tab no longer exists"), "标签已不存在")
    XCTAssertEqual(PanelLanguage.text("history view expired"), "history view expired")
  }
}
