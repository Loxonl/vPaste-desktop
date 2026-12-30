import AppKit

// AppKit owns one main panel at a time. The floating queue has its own snapshot.
enum PanelLanguage {
  static var labels: [String: String] = [:]
  static var code = "English"

  // English source text is the key. Pass `english` only when the key is not the English text itself.
  static func text(_ key: String, english: String? = nil) -> String { labels[key] ?? english ?? key }
  static var locale: Locale {
    Locale(identifier: ["English": "en_US", "Chinese": "zh_CN"][code] ?? code)
  }
}

struct PanelFrame: Decodable {
  let x: Double
  let y: Double
  let width: Double
  let height: Double
  var rect: NSRect { NSRect(x: x, y: y, width: width, height: height) }
}
enum PanelUpdateAction: String, Decodable {
  case restart
  case appStore = "app-store"

  var title: String {
    switch self {
    case .restart: return PanelLanguage.text("Update and restart")
    case .appStore: return PanelLanguage.text("Update in App Store")
    }
  }
}

struct PanelConfiguration: Decodable {
  let session: UInt64
  var labels: [String: String]? = nil
  let pasteQueue: PanelPasteQueueStatus?
  var updateAction: PanelUpdateAction? = nil
  var updateRevision: UInt64? = nil
  var developerReconfigure: Bool? = nil
  var developerTools: Bool? = nil
  var developerCompatibilityMaterial: Bool? = nil
  var editorReturnHash: String? = nil
  var onboarding: PanelOnboardingState? = nil
  let sizePreview: Bool
  let language: String
  let theme: String
  let scale: Double
  let mousePasteMode: String
  let hoverPreviewEnabled: Bool
  var linkAutoPreview: Bool? = nil
  let tabQuickSelectEnabled: Bool
  var quickInputEnabled: Bool? = nil
  var plainTextShortcut: PanelMenuShortcut? = nil
  let dockedFrame: PanelFrame?
  let panelHeight: Double
  let horizontalBleed: Double
  let showDuration: Double
  let hideDuration: Double
  let showCurve: [Double]
  let hideCurve: [Double]
  var isLinkAutoPreviewEnabled: Bool { linkAutoPreview ?? true }
}
// Queue selection carries metadata and hashes, never card/image payloads.
struct PanelPasteQueueStatus: Decodable {
  let active: Bool
  let revision: UInt64
  let activationEpoch: UInt64
  let selectedHashes: [String]
  let selectionRevision: UInt64
  let selectionBusy: Bool
}
struct PanelPasteQueueIndicator {
  private(set) var active = false
  private var revision: UInt64?
  private(set) var activationEpoch: UInt64 = 0
  private(set) var selectedHashes: [String] = []
  private(set) var selectionRevision: UInt64 = 0
  private(set) var selectionBusy = false
  private(set) var error: String?
  mutating func reportError(_ message: String) { error = message }
  mutating func clearError() { error = nil }
  mutating func apply(active: Bool, revision: UInt64) -> Bool {
    guard self.revision.map({ revision >= $0 }) ?? true else { return false }
    self.revision = revision
    self.active = active
    return true
  }
  mutating func apply(_ status: PanelPasteQueueStatus) -> Bool {
    guard status.activationEpoch >= activationEpoch, status.selectionRevision >= selectionRevision,
      apply(active: status.active, revision: status.revision) else { return false }
    if !status.active || status.activationEpoch != activationEpoch { clearError() }
    activationEpoch = status.activationEpoch
    selectedHashes = status.active ? status.selectedHashes : []
    selectionRevision = status.selectionRevision
    selectionBusy = status.selectionBusy && status.active
    return true
  }
}

struct PanelToken: Decodable {
  let viewId: String
  let revision: UInt64
}
struct PanelTag: Decodable, Equatable {
  let id: Int64
  let name: String
}
// A dynamic toolbar tab after All and Favorites: a filter tab or a record tag,
// already ordered, with the history query label it selects.
struct PanelTab: Decodable, Equatable {
  let id: String
  let name: String
  let label: String
  let record: Bool
}
struct PanelRef: Decodable {
  let hash: String
  let itemType: String
  let time: UInt64
  let label: UInt64
  let appSource: String
  let titleColor: String
  var id: Int64? = nil
  var pinned: Bool? = nil
  var pinnedAt: UInt64? = nil
  var isPinned: Bool { pinned ?? false }
}
struct PanelPage: Decodable {
  let token: PanelToken
  let pageIndex: Int
  let startIndex: Int
  let items: [PanelRef]
  let knownCount: Int
  let hasMore: Bool
}
struct PanelHistoryRefs: Decodable {
  let pageIndex: Int
  let hashes: [String]
}
struct PanelHistoryPresentation: Decodable {
  let tabs: [PanelTab]
  let tabId: String
  let keywords: String
  let label: String
  let delta: PanelHistoryDelta
}
struct PanelHistoryDelta: Decodable {
  let token: PanelToken
  let baseRevision: UInt64
  let full: Bool
  let pages: [PanelHistoryRefs]
  let refs: [PanelRef]
  let knownCount: Int
  let hasMore: Bool
  let anchorIndex: Int
  let selectedIndex: Int
  let offset: Double
  let viewportRevision: UInt64
  let invalidated: [String]
  let resourcesChanged: Bool
  var removalUndo: UInt64? = nil
  var removedHash: String? = nil

  func merging(_ previous: [Int: [PanelRef]], token current: PanelToken?) throws -> [Int: [PanelRef]] {
    guard full || (current?.viewId == token.viewId && current?.revision == baseRevision),
      token.revision >= baseRevision, knownCount >= 0, anchorIndex >= 0, selectedIndex >= 0,
      offset.isFinite, (0...1).contains(offset), refs.count <= 216,
      pages.count <= 6, pages.allSatisfy({ $0.pageIndex >= 0 && $0.hashes.count <= 36 }) else {
      throw NSError(domain: "vPaste", code: 1)
    }
    var known: [String: PanelRef] = [:]
    if !full { for item in previous.values.flatMap({ $0 }) { known[item.hash] = item } }
    for item in refs { known[item.hash] = item }
    var result: [Int: [PanelRef]] = [:]
    for page in pages {
      var items: [PanelRef] = []
      for hash in page.hashes {
        guard let item = known[hash] else { throw NSError(domain: "vPaste", code: 2) }
        items.append(item)
      }
      result[page.pageIndex] = items
    }
    return result
  }
}
struct PanelHistoryEdits {
  let removed: Set<IndexPath>
  let inserted: Set<IndexPath>

  init(old: [Int: [PanelRef]], new: [Int: [PanelRef]], oldCount: Int, newCount: Int) {
    func positions(_ pages: [Int: [PanelRef]], count: Int) -> [(index: Int, hash: String)] {
      guard count > 0 else { return [] }
      var seen = Set<String>()
      return pages.keys.sorted().flatMap { page -> [(index: Int, hash: String)] in
        guard page >= 0, page <= (count - 1) / 36 else { return [] }
        let start = page * 36
        return pages[page, default: []].prefix(count - start).enumerated().compactMap {
          seen.insert($0.element.hash).inserted ? (start + $0.offset, $0.element.hash) : nil
        }
      }
    }
    let before = positions(old, count: oldCount)
    let after = positions(new, count: newCount)
    let beforeHashes = before.map(\.hash)
    let afterHashes = after.map(\.hash)
    let removedHashes = Set(afterHashes.difference(from: beforeHashes).removals.compactMap {
      if case let .remove(_, hash, _) = $0 { return hash }
      return nil
    })
    let newIndices = Dictionary(uniqueKeysWithValues: after.map { ($0.hash, $0.index) })
    let anchors = before.compactMap { item -> (Int, Int)? in
      guard !removedHashes.contains(item.hash), let index = newIndices[item.hash] else { return nil }
      return (item.index, index)
    } + [(oldCount, newCount)]
    let newAtIndex = Dictionary(uniqueKeysWithValues: after.map { ($0.index, $0.hash) })
    var removed = Set<IndexPath>()
    var inserted = Set<IndexPath>()
    var oldStart = 0
    var newStart = 0
    var cursor = 0
    for (oldEnd, newEnd) in anchors {
      let oldLength = oldEnd - oldStart
      let newLength = newEnd - newStart
      // Unknown slots belong to unloaded pages. Keep them paired unless the
      // neighboring retained cards prove that the gap gained or lost rows.
      let oldExtra = max(0, oldLength - newLength)
      let newExtra = max(0, newLength - oldLength)
      for index in oldStart..<(oldStart + oldExtra) {
        removed.insert(IndexPath(item: index, section: 0))
      }
      for index in newStart..<(newStart + newExtra) {
        inserted.insert(IndexPath(item: index, section: 0))
      }
      while cursor < before.count, before[cursor].index < oldEnd {
        let oldItem = before[cursor]
        cursor += 1
        guard oldItem.index >= oldStart + oldExtra else { continue }
        let newIndex = newStart + newExtra + (oldItem.index - oldStart - oldExtra)
        if let hash = newAtIndex[newIndex], hash != oldItem.hash {
          removed.insert(IndexPath(item: oldItem.index, section: 0))
          inserted.insert(IndexPath(item: newIndex, section: 0))
        }
      }
      oldStart = oldEnd + 1
      newStart = newEnd + 1
      if cursor < before.count, before[cursor].index == oldEnd { cursor += 1 }
    }
    self.removed = removed
    self.inserted = inserted
  }
}
struct PanelHistoryRemovalTarget: Equatable {
  let hash: String
  let id: Int64?

  func matches(_ ref: PanelRef) -> Bool {
    guard hash == ref.hash else { return false }
    if let id, let refId = ref.id { return id == refId }
    return true
  }
}
enum PanelHistoryPages {
  static func removeItem(
    at index: Int, from pages: [Int: [PanelRef]], count: Int
  ) -> (pages: [Int: [PanelRef]], count: Int)? {
    guard index >= 0, index < count else { return nil }
    let startPage = index / 36
    let slot = index % 36
    guard var current = pages[startPage], slot < current.count else { return nil }
    current.remove(at: slot)
    var next = pages
    next[startPage] = current
    var page = startPage
    while var following = next[page + 1], !following.isEmpty {
      let first = following.removeFirst()
      next[page, default: []].append(first)
      if following.isEmpty {
        next.removeValue(forKey: page + 1)
        break
      }
      next[page + 1] = following
      page += 1
    }
    // Drop non-contiguous pages beyond an unloaded gap whose global indices shifted by -1.
    for key in next.keys where key > page + 1 {
      next.removeValue(forKey: key)
    }
    if next[startPage]?.isEmpty == true {
      next.removeValue(forKey: startPage)
    }
    return (next, max(0, count - 1))
  }

  static func index(of hash: String, in pages: [Int: [PanelRef]], count: Int) -> Int? {
    guard count > 0 else { return nil }
    for pageIndex in pages.keys.sorted() {
      let start = pageIndex * 36
      guard start < count, let items = pages[pageIndex] else { continue }
      for (slot, item) in items.prefix(count - start).enumerated() where item.hash == hash {
        return start + slot
      }
    }
    return nil
  }
}
struct PanelRun: Decodable {
  let text: String
  let bold: Bool
  let italic: Bool
  let underline: Bool
  let mono: Bool
  let color: String
  let background: String
  let size: Double
  let image: String
}
struct PanelBlock: Decodable {
  let runs: [PanelRun]
  let rows: [[[PanelRun]]]
}
struct PanelCard: Decodable {
  let hash: String
  let itemType: String
  let text: String
  let source: String
  let sourceIcon: String
  let remote: Bool
  let time: UInt64
  let color: String
  let favorite: Bool
  var pinned: Bool? = nil
  var pinnedAt: UInt64? = nil
  var isPinned: Bool { pinned ?? false }
  let tags: [PanelTag]
  let assetPath: String
  let animationPath: String
  let dimensions: String
  let mediaWidth: Int
  let mediaHeight: Int
  let displayTitle: String
  let displaySubtitle: String
  let displaySymbol: String
  let fileFormat: String
  let isGif: Bool
  let rich: [PanelBlock]
  // Image, or a File holding exactly one image path (WebView imageExportSourcePath).
  var exportImage = false
  var previewTier: String? = nil
  var degradeReason: String? = nil
  var frameCount: UInt32? = nil
  var previewLimited: Bool? = nil
  var sourceBytes: UInt64? = nil
  var isPreviewLimited: Bool {
    previewTier == "metadataPlaceholderOnly" || (previewLimited ?? false)
  }
  var isStaticPosterOnly: Bool { previewTier == "staticPosterOnly" }
  /// 严格只降不升消费后端 previewTier：缺 previewTier 一律保守拒绝，仅 Level 0（autoPlayOnFocus）且携带受控动图副本时允许播放。
  var allowsGifAutoPlay: Bool {
    guard isGif, !animationPath.isEmpty, !isPreviewLimited else { return false }
    return previewTier == "autoPlayOnFocus"
  }
}
struct PanelCards: Decodable { let cards: [PanelCard] }

func panelDecode<T: Decodable>(_ type: T.Type, _ value: Any) throws -> T {
  try JSONDecoder().decode(type, from: JSONSerialization.data(withJSONObject: value))
}
func panelColor(_ raw: String) -> NSColor? {
  let value = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
  if value.hasPrefix("#") {
    var hex = String(value.dropFirst())
    if hex.count == 3 { hex = hex.map { "\($0)\($0)" }.joined() }
    guard hex.count == 6, let rgb = UInt32(hex, radix: 16) else { return nil }
    return NSColor(
      srgbRed: CGFloat((rgb >> 16) & 255) / 255, green: CGFloat((rgb >> 8) & 255) / 255,
      blue: CGFloat(rgb & 255) / 255, alpha: 1)
  }
  if value.hasPrefix("rgb") {
    let numbers = value.components(separatedBy: CharacterSet(charactersIn: "0123456789.").inverted)
      .compactMap(Double.init)
    if numbers.count >= 3 {
      return NSColor(
        srgbRed: numbers[0] / 255, green: numbers[1] / 255,
        blue: numbers[2] / 255, alpha: numbers.count > 3 ? numbers[3] : 1)
    }
  }
  return [
    "red": NSColor.systemRed, "blue": .systemBlue, "green": .systemGreen,
    "black": .black, "white": .white, "gray": .gray, "orange": .systemOrange,
    "yellow": .systemYellow, "purple": .systemPurple,
  ][value]
}

@MainActor
final class PanelBridge {
  private let callbacks: VPastePanelCallbacks
  let session: UInt64
  private var next: UInt64 = 0
  var lastRequestId: UInt64 { next }
  private var pending: [UInt64: (Result<Any, Error>) -> Void] = [:]
  private(set) var closed = false
  var changed: (() -> Void)?
  var event: ((String, [String: Any]) -> Void)?
  init(_ callbacks: VPastePanelCallbacks, session: UInt64) {
    self.callbacks = callbacks
    self.session = session
  }
  @discardableResult
  func send(
    _ op: String, _ args: [String: Any] = [:], completion: ((Result<Any, Error>) -> Void)? = nil
  ) -> UInt64? {
    send(op, args, onAssigned: { _ in }, completion: completion)
  }
  @discardableResult
  func send(
    _ op: String,
    _ args: [String: Any],
    onAssigned: (UInt64) -> Void,
    completion: ((Result<Any, Error>) -> Void)?
  ) -> UInt64? {
    guard !closed else { return nil }
    next &+= 1
    var request = args
    request["id"] = next
    request["session"] = session
    request["op"] = op
    guard let data = try? JSONSerialization.data(withJSONObject: request) else { return nil }
    guard data.count <= 64 * 1024 else {
      // The editor needs a reply to leave its saving state when a legacy draft is too large.
      if op == "tab-editor-save" {
        completion?(.failure(NSError(domain: "vPaste", code: 1, userInfo: [
          NSLocalizedDescriptionKey: PanelLanguage.text("Tab draft is too large")
        ])))
      }
      return nil
    }
    let id = next
    if let completion { pending[id] = completion }
    // 在底层回调派发前先通知调用方保存请求 ID，避免同步回包时闭包读到旧值或返回后写回已完成 ID。
    onAssigned(id)
    data.withUnsafeBytes { bytes in
      callbacks.request(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
    }
    return id
  }
  func abandon(_ id: UInt64) { pending.removeValue(forKey: id) }
  func receive(_ value: [String: Any]) {
    guard !closed, (value["session"] as? NSNumber)?.uint64Value == session else { return }
    if let name = value["event"] as? String {
      if name == "changed" { changed?() } else { event?(name, value) }
      return
    }
    guard let id = (value["id"] as? NSNumber)?.uint64Value,
      let completion = pending.removeValue(forKey: id)
    else { return }
    if let error = value["error"] as? String {
      completion(
        .failure(NSError(domain: "vPaste", code: 1, userInfo: [NSLocalizedDescriptionKey: PanelLanguage.text(error)])))
    } else {
      completion(.success(value["data"] ?? NSNull()))
    }
  }
  func setKey(_ key: Bool) { callbacks.set_key(key) }
  func close() {
    guard !closed else { return }
    send("close")
    closed = true
    pending.removeAll()
    changed = nil
    event = nil
  }
}
