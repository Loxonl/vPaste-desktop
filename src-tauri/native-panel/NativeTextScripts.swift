import AppKit

@MainActor
final class NativeTextScripts: NSObject, NSSearchFieldDelegate, NSTableViewDataSource, NSTableViewDelegate {
  private let bridge: PanelBridge
  private let cardHash: String
  private let chinese: Bool
  private let isolated: Bool
  private let panel = NSPanel(contentRect: NSRect(x: 0, y: 0, width: 620, height: 340),
    styleMask: [.titled], backing: .buffered, defer: false)
  private let search = NSSearchField()
  private let list = NSTableView()
  private let preview = NSTextView()
  private let status = NSTextField(labelWithString: "")
  private let run = NSButton()
  private let copy = NSButton()
  private let close = NSButton()
  private let board: NSPasteboard
  private var request: UInt64?
  // The run whose original Rust still remembers, and the pasteboard it started from.
  private var ran: UInt64?
  private var boardCount = 0
  private let tools = [
    ("dedupe", "Remove duplicate lines", "按行去重"),
    ("blank.collapse", "Collapse blank lines", "合并连续空行"),
    ("blank.delete", "Remove all blank lines", "删除所有空行"),
    ("trim", "Trim whitespace", "清理首尾空格"),
    ("upper", "Uppercase", "转为大写"),
    ("lower", "Lowercase", "转为小写"),
    ("format", "Format JSON", "JSON 格式化"),
    ("compact", "Minify JSON", "JSON 压缩"),
    ("encode", "URL encode", "URL 编码"),
    ("decode", "URL decode", "URL 解码")
  ]
  private var matches: [(String, String, String)] = []

  init(bridge: PanelBridge, hash: String, chinese: Bool, isolated: Bool) {
    self.bridge = bridge
    self.cardHash = hash
    self.chinese = chinese
    self.isolated = isolated
    board = isolated ? NSPasteboard(name: .init("vpaste.m1.\(ProcessInfo.processInfo.processIdentifier)")) : .general
  }

  private func local(_ en: String, _ zh: String) -> String { chinese ? zh : en }

  func show(on parent: NSWindow, completion: @escaping () -> Void) {
    panel.title = local("Run script", "运行脚本")
    panel.isReleasedWhenClosed = false
    panel.appearance = parent.appearance
    search.placeholderString = local("Search scripts", "搜索脚本")
    search.setAccessibilityLabel(search.placeholderString)
    search.delegate = self
    list.headerView = nil
    list.rowHeight = 24
    list.allowsEmptySelection = false
    list.addTableColumn(NSTableColumn(identifier: .init("script")))
    list.delegate = self
    list.dataSource = self
    list.target = self
    list.doubleAction = #selector(start)
    list.setAccessibilityLabel(local("Text scripts", "文本脚本"))
    let picker = NSScrollView()
    picker.documentView = list
    picker.hasVerticalScroller = true
    picker.borderType = .bezelBorder
    let output = NSScrollView()
    output.hasVerticalScroller = true
    output.borderType = .bezelBorder
    preview.isEditable = false
    preview.isSelectable = !isolated
    preview.isRichText = false
    preview.isVerticallyResizable = true
    preview.autoresizingMask = [.width]
    preview.textContainer?.widthTracksTextView = true
    preview.textContainerInset = NSSize(width: 8, height: 8)
    preview.font = .monospacedSystemFont(ofSize: NSFont.systemFontSize, weight: .regular)
    preview.setAccessibilityLabel(local("Result preview", "结果预览"))
    output.documentView = preview
    let body = NSStackView(views: [picker, output])
    body.alignment = .height
    run.title = local("Run", "运行")
    run.keyEquivalent = "\r"
    run.action = #selector(start)
    copy.title = local("Copy result", "复制结果")
    copy.action = #selector(copyResult)
    close.keyEquivalent = "\u{1b}"
    close.action = #selector(cancelOrClose)
    for button in [run, close, copy] {
      button.bezelStyle = .rounded
      button.target = self
    }
    status.lineBreakMode = .byTruncatingTail
    status.setContentHuggingPriority(.defaultLow, for: .horizontal)
    let footer = NSStackView(views: [status, close, run, copy])
    let stack = NSStackView(views: [search, body, footer])
    stack.orientation = .vertical
    stack.alignment = .width
    stack.spacing = 12
    stack.edgeInsets = NSEdgeInsets(top: 16, left: 16, bottom: 16, right: 16)
    panel.contentView = stack
    picker.widthAnchor.constraint(equalToConstant: 210).isActive = true
    panel.setContentSize(NSSize(width: 620, height: 360))
    panel.initialFirstResponder = search
    search.sendsSearchStringImmediately = true
    filter()
    parent.beginSheet(panel) { _ in completion() }
  }

  func numberOfRows(in tableView: NSTableView) -> Int { matches.count }

  func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
    let tool = matches[row]
    return NSTextField(labelWithString: local(tool.1, tool.2))
  }

  func controlTextDidChange(_ notification: Notification) { filter() }

  private func filter() {
    let query = search.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
    matches = tools.filter {
      query.isEmpty || [$0.0, $0.1, $0.2].contains { $0.localizedCaseInsensitiveContains(query) }
    }
    list.reloadData()
    if !matches.isEmpty { select(0) }
    reset()
  }

  private func select(_ row: Int) {
    list.selectRowIndexes(IndexSet(integer: row), byExtendingSelection: false)
    list.scrollRowToVisible(row)
  }

  func control(_ control: NSControl, textView: NSTextView, doCommandBy command: Selector) -> Bool {
    guard !textView.hasMarkedText() else { return false }
    switch command {
    case #selector(NSResponder.moveDown(_:)), #selector(NSResponder.moveUp(_:)):
      if !matches.isEmpty {
        let step = command == #selector(NSResponder.moveDown(_:)) ? 1 : -1
        select(max(0, min(list.selectedRow + step, matches.count - 1)))
      }
    case #selector(NSResponder.insertNewline(_:)): start()
    case #selector(NSResponder.cancelOperation(_:)): cancelOrClose()
    default: return false
    }
    return true
  }

  func tableViewSelectionDidChange(_ notification: Notification) { reset() }

  private func reset() {
    if let request { bridge.abandon(request) }
    if let ran { bridge.send("script-cancel", ["run": ran]) }
    ran = nil
    idle()
    preview.string = ""
    copy.isEnabled = false
    status.stringValue = matches.isEmpty ? local("No matching scripts", "没有匹配的脚本")
      : local("Local only · Preview before copying", "仅在本机运行 · 先预览再复制")
  }

  private func idle() {
    request = nil
    close.title = local("Close", "关闭")
    run.isEnabled = matches.indices.contains(list.selectedRow)
  }

  private func busy(_ message: String) {
    run.isEnabled = false
    copy.isEnabled = false
    close.title = local("Cancel", "取消")
    status.stringValue = message
  }

  @objc private func start() {
    guard request == nil, matches.indices.contains(list.selectedRow) else { return }
    reset()
    let action = matches[list.selectedRow].0
    busy(local("Running…", "运行中…"))
    boardCount = board.changeCount
    var token: UInt64 = 0
    if bridge.send("script-run", ["hash": cardHash, "target": action], onAssigned: {
      token = $0
      self.request = $0
      self.ran = $0
    }, completion: { [weak self] result in
      guard let self, self.request == token else { return }
      do {
        guard let text = try result.get() as? String else { throw CocoaError(.coderInvalidValue) }
        self.idle()
        self.preview.string = text
        self.preview.scrollRangeToVisible(NSRange(location: 0, length: 0))
        self.copy.isEnabled = !text.isEmpty
        self.status.stringValue = text.isEmpty
          ? self.local("Done · Empty result, nothing to copy", "已完成 · 结果为空，不可复制")
          : self.local("Done · Original unchanged", "已完成 · 原记录未改动")
      } catch {
        self.reset()
        self.status.stringValue = self.message(error.localizedDescription)
      }
    }) == nil {
      reset()
      status.stringValue = message("")
    }
  }

  private func message(_ code: String) -> String {
    switch code {
    case "script.limit": return local("Text exceeds the size limit", "文本超出大小限制")
    case "script.timeout": return local("Timed out. Try less text.", "运行超时，请缩短文本")
    case "script.invalid": return local("Check the input format", "请检查输入格式")
    case "script.stale": return local("Original changed. Run again.", "原记录已变化，请重新运行")
    case "script.missing": return local("Original unavailable", "原记录已不可用")
    default: return local("Run failed. Try again.", "运行失败，请重试")
    }
  }

  @objc private func copyResult() {
    guard copy.isEnabled, let ran, !preview.string.isEmpty, boardUnchanged() else { return }
    busy(local("Checking original…", "正在核对原记录…"))
    var token: UInt64 = 0
    if bridge.send("script-check", ["hash": cardHash, "run": ran], onAssigned: {
      token = $0
      self.request = $0
    }, completion: { [weak self] result in
      guard let self, self.request == token else { return }
      self.idle()
      switch result {
      case .success: self.writeResult()
      case .failure(let error): self.status.stringValue = self.message(error.localizedDescription)
      }
    }) == nil {
      idle()
      status.stringValue = message("")
    }
  }

  // The preview stays. Copying needs a new run, so nothing is retried behind the user's back.
  private func boardUnchanged() -> Bool {
    if board.changeCount == boardCount { return true }
    copy.isEnabled = false
    status.stringValue = local("Clipboard changed and was kept. Run again to copy.", "剪贴板有新内容，已保留。重新运行后可复制")
    return false
  }

  private func writeResult() {
    // shortcut: NSPasteboard has no conditional write, another app can still copy between these two lines.
    guard boardUnchanged() else { return }
    boardCount = board.clearContents()
    copy.isEnabled = true
    guard board.setString(preview.string, forType: .string) else {
      status.stringValue = local("Copy failed", "复制失败")
      return
    }
    status.stringValue = isolated ? local("Copied to test pasteboard", "已复制到测试粘贴板") : local("Copied", "已复制")
  }

  @objc private func cancelOrClose() {
    if request == nil { finish(); return }
    reset()
    status.stringValue = local("Cancelled", "已取消")
  }

  func finish() {
    reset()
    panel.sheetParent?.endSheet(panel)
  }
}
