import AppKit
import UniformTypeIdentifiers

enum PanelMenuAction: Equatable {
  case copyAndPaste, pastePlainText, runScript
  case preview, editText, viewImageText, pin(Bool), favorite(Bool), createTag, retryTags
  case assignTag(PanelTag), removeAllTags, removeTag(PanelTag)
  case exportImage, openFolder, copyFolder, copyColor(String), delete
}

enum PanelMenuTags {
  case loading, failed, loaded([PanelTag])
}

enum PanelMenuIcon: Equatable {
  case symbol(String, fallback: String? = nil)
  case swatch(NSColor)
}

struct PanelMenuShortcut: Decodable, Equatable {
  let key: String
  var command = false
  var control = false
  var option = false
  var shift = false

  var modifiers: NSEvent.ModifierFlags {
    var flags: NSEvent.ModifierFlags = []
    if command { flags.insert(.command) }
    if control { flags.insert(.control) }
    if option { flags.insert(.option) }
    if shift { flags.insert(.shift) }
    return flags
  }
}

struct PanelMenuOption: Equatable {
  let title: String
  // nil for a submenu parent or an inert placeholder.
  var action: PanelMenuAction?
  var children: [PanelMenuOption] = []
  var icon: PanelMenuIcon?
  var enabled = true
  var danger = false
  var checked = false
  var isSeparator = false
  static let separator = Self(title: "", isSeparator: true)
}

struct PanelColorOption: Decodable, Equatable {
  let format: String
  let value: String
}

enum PanelContextMenu {
  private static let labels: [String: (String, String)] = [
    "copyAndPaste": ("Copy and paste", "复制并粘贴"),
    "preview": ("Preview", "预览"),
    "runScript": ("Run script…", "运行脚本…"),
    "editText": ("Edit text", "编辑文本"),
    "imageText": ("Recognize text in image", "识别图片文字"),
    "pin": ("Pin", "置顶"),
    "unpin": ("Unpin", "取消置顶"),
    "addFavorite": ("Add favorite", "收藏"),
    "removeFavorite": ("Remove favorite", "取消收藏"),
    "tags": ("Tags", "标签"),
    "createRecord": ("Create and assign tag…", "新建并添加标签…"),
    "tagsLoading": ("Loading tags… Reopen the menu.", "正在加载标签，请重新打开菜单。"),
    "tagsFailed": ("Tags unavailable", "标签暂不可用"),
    "retryTags": ("Retry loading tags", "重试加载标签"),
    "tagsEmpty": ("No record tags", "没有记录标签"),
    "allAssigned": ("All tags are assigned", "已添加全部标签"),
    "removeAllTags": ("Remove all assigned tags", "移除全部标签"),
    "exportImage": ("Export image…", "导出图片…"),
    "openFolder": ("Open containing folder", "打开所在目录"),
    "copyFolder": ("Copy containing folder", "复制所在目录"),
    "convertColor": ("Copy color as", "复制颜色格式"),
    "colorLoading": ("Loading color formats… Reopen the menu.", "正在加载颜色格式，请重新打开菜单。"),
    "colorUnsupported": ("This color format cannot be converted yet", "当前颜色格式暂不支持转换"),
    "pastePlainText": ("Paste as plain text", "粘贴为纯文本"),
    "deleteRecord": ("Delete record", "删除记录"),
  ]

  static func label(_ key: String, chinese: Bool) -> String {
    guard let pair = labels[key] else { return key }
    return chinese ? pair.1 : pair.0
  }

  static func editorAnchor(mouse: NSPoint, primaryHeight: CGFloat) -> [CGFloat] {
    [mouse.x, primaryHeight - mouse.y]
  }

  static func upwardOrigin(at point: NSPoint, menuHeight: CGFloat, screen: NSRect) -> NSPoint? {
    let height = menuHeight + 4
    // A docked card can sit below the screen area AppKit accepts for menus.
    let bottom = max(point.y, screen.minY)
    guard point.y - screen.minY < height, screen.maxY - bottom >= height else { return nil }
    return NSPoint(x: point.x, y: bottom + height)
  }

  @MainActor
  static func popUp(_ menu: NSMenu, for view: NSView, location: NSPoint, fromPointer: Bool) {
    guard let window = view.window else { return }
    let screenPoint = window.convertPoint(toScreen: location)
    let screen = NSScreen.screens.first { $0.frame.contains(screenPoint) } ?? window.screen
    let anchor: NSPoint
    if fromPointer, let screen, let origin = upwardOrigin(at: screenPoint,
      menuHeight: menu.size.height, screen: screen.visibleFrame) {
      anchor = window.convertPoint(fromScreen: origin)
    } else {
      anchor = location
    }
    if let event = NSEvent.mouseEvent(with: .rightMouseDown, location: anchor, modifierFlags: [],
      timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
      context: nil, eventNumber: 0, clickCount: 1, pressure: 1) {
      NSMenu.popUpContextMenu(menu, with: event, for: view)
    }
  }

  static func symbolImage(_ name: String, fallback: String? = nil, description: String) -> NSImage? {
    guard let configured = PanelSymbol.image(name, fallback: fallback, pointSize: 13,
      weight: .light, scale: .small) else { return nil }
    // AppKit applies its own weight to menu symbols; draw the lighter glyph into a template.
    let template = NSImage(size: configured.size, flipped: false) { rect in
      configured.draw(in: rect)
      return true
    }
    template.alignmentRect = configured.alignmentRect
    template.accessibilityDescription = description
    template.isTemplate = true
    return template
  }

  static func ensureImageVisible(on item: NSMenuItem) {
    if #available(macOS 27.0, *), item.responds(to: NSSelectorFromString("setPreferredImageVisibility:")) {
      // 通过选择器兼容旧 SDK。1 对应 NSMenuItem.ImageVisibility.visible。
      item.setValue(1, forKey: "preferredImageVisibility")
    }
  }

  private static func setImage(_ icon: PanelMenuIcon?, on item: NSMenuItem) {
    switch icon {
    case .symbol(let name, let fallback):
      item.image = symbolImage(name, fallback: fallback, description: item.title)
    case .swatch(let color):
      item.image = NSImage(size: NSSize(width: 12, height: 12), flipped: false) { rect in
        let path = NSBezierPath(roundedRect: rect.insetBy(dx: 0.25, dy: 0.25), xRadius: 2, yRadius: 2)
        color.setFill()
        path.fill()
        NSColor(white: 0.5, alpha: 0.5).setStroke()
        path.lineWidth = 0.5
        path.stroke()
        return true
      }
    case nil: return
    }
    ensureImageVisible(on: item)
  }

  @MainActor
  static func tabKindMenu(chinese: Bool, handler: PanelTabKindHandler) -> NSMenu {
    let menu = NSMenu()
    menu.autoenablesItems = false
    let choices = chinese
      ? [("筛选型标签", "按筛选条件自动归类"), ("记录型标签", "手动添加到粘贴项")]
      : [("Filter Tag", "Auto-grouped by filters"), ("Record Tag", "Manually added to items")]
    for (index, choice) in choices.enumerated() {
      let item = NSMenuItem(title: choice.0, action: #selector(PanelTabKindHandler.select(_:)), keyEquivalent: "")
      if #available(macOS 14.4, *) {
        item.subtitle = choice.1
      } else {
        let title = NSMutableAttributedString(string: choice.0 + "\n",
          attributes: [.font: NSFont.systemFont(ofSize: 13, weight: .semibold)])
        title.append(NSAttributedString(string: choice.1,
          attributes: [.font: NSFont.systemFont(ofSize: 11), .foregroundColor: NSColor.secondaryLabelColor]))
        item.attributedTitle = title
      }
      setImage(index == 0
        ? .symbol("line.3.horizontal.decrease.circle", fallback: "line.horizontal.3.decrease.circle")
        : .symbol("tag"), on: item)
      item.target = handler
      item.tag = index
      menu.addItem(item)
    }
    return menu
  }

  @MainActor
  static func tabMenu(chinese: Bool, handler: PanelTabMenuHandler) -> NSMenu {
    let menu = NSMenu()
    menu.autoenablesItems = false
    let titles = chinese ? ["编辑标签", "删除"] : ["Edit Tab", "Delete"]
    for (index, title) in titles.enumerated() {
      let item = NSMenuItem(title: title, action: #selector(PanelTabMenuHandler.select(_:)), keyEquivalent: "")
      item.target = handler
      item.tag = index
      setImage(.symbol(index == 0 ? "pencil" : "trash"), on: item)
      if index == 1 {
        menu.addItem(.separator())
        item.attributedTitle = NSAttributedString(string: title,
          attributes: [.foregroundColor: NSColor.systemRed, .font: NSFont.menuFont(ofSize: 0)])
      }
      menu.addItem(item)
    }
    return menu
  }

  static func isTextLike(_ type: String) -> Bool { ["Text", "TextFile", "Link"].contains(type) }
  static func isEditableText(_ type: String) -> Bool { isTextLike(type) || type == "Color" }

  static func options(
    card: PanelCard, tags: PanelMenuTags, colors: [PanelColorOption]?, chinese: Bool,
    queueActive: Bool = false, textScripts: Bool = false
  ) -> [PanelMenuOption] {
    func l(_ key: String) -> String { label(key, chinese: chinese) }

    var paste: [PanelMenuOption] = []
    if !queueActive {
      paste.append(PanelMenuOption(title: l("copyAndPaste"), action: .copyAndPaste,
        icon: .symbol("doc.on.clipboard")))
    }
    if isTextLike(card.itemType) {
      paste.append(PanelMenuOption(title: l("pastePlainText"), action: .pastePlainText,
        icon: .symbol("doc.plaintext"), enabled: !queueActive))
    }

    var inspect = [PanelMenuOption(title: l("preview"), action: .preview, icon: .symbol("eye"))]
    if isEditableText(card.itemType) {
      inspect.append(PanelMenuOption(title: l("editText"), action: .editText, icon: .symbol("pencil")))
    }
    if textScripts && isTextLike(card.itemType) {
      inspect.append(PanelMenuOption(title: l("runScript"), action: .runScript,
        icon: .symbol("chevron.left.forwardslash.chevron.right")))
    }
    if card.itemType == "Image" {
      inspect.append(PanelMenuOption(title: l("imageText"), action: .viewImageText,
        icon: .symbol("text.viewfinder", fallback: "doc.text.viewfinder")))
    }

    var organize = [
      PanelMenuOption(title: l(card.isPinned ? "unpin" : "pin"),
        action: .pin(!card.isPinned), icon: .symbol(card.isPinned ? "pin.slash" : "pin", fallback: "pin")),
      PanelMenuOption(title: l(card.favorite ? "removeFavorite" : "addFavorite"),
        action: .favorite(!card.favorite), icon: .symbol(card.favorite ? "star.slash" : "star")),
    ]

    let tagOptions: [PanelMenuOption]
    switch tags {
    case .loading:
      tagOptions = [PanelMenuOption(title: l("tagsLoading"))]
    case .failed:
      tagOptions = [PanelMenuOption(title: l("tagsFailed")),
        PanelMenuOption(title: l("retryTags"), action: .retryTags, icon: .symbol("arrow.clockwise"))]
    case .loaded(let available):
      let assigned = Set(card.tags.map(\.id))
      let assignments = available.map { tag in
        let checked = assigned.contains(tag.id)
        return PanelMenuOption(title: tag.name, action: checked ? .removeTag(tag) : .assignTag(tag),
          icon: .symbol("tag"), checked: checked)
      }
      var children = [PanelMenuOption(title: l("createRecord"), action: .createTag,
        icon: .symbol("plus.circle"))] + assignments
      if assignments.isEmpty { children.append(PanelMenuOption(title: l("tagsEmpty"))) }
      else if assignments.allSatisfy(\.checked) { children.append(PanelMenuOption(title: l("allAssigned"))) }
      if assignments.contains(where: \.checked) {
        children += [.separator, PanelMenuOption(title: l("removeAllTags"), action: .removeAllTags,
          icon: .symbol("tag.slash", fallback: "xmark.circle"), danger: true)]
      }
      tagOptions = children
    }
    organize.append(PanelMenuOption(title: l("tags"), children: tagOptions, icon: .symbol("tag")))
    if card.exportImage {
      organize.append(PanelMenuOption(title: l("exportImage"), action: .exportImage,
        icon: .symbol("square.and.arrow.up")))
    }
    if card.itemType == "File" {
      organize.append(PanelMenuOption(title: l("copyFolder"), action: .copyFolder,
        icon: .symbol("folder.badge.plus", fallback: "doc.on.doc")))
      organize.append(PanelMenuOption(title: l("openFolder"), action: .openFolder, icon: .symbol("folder")))
    }
    if card.itemType == "Color" {
      // The shared converter always returns canonical #RRGGBB[AA]. Use its RGB
      // channels for a solid swatch even when the copied value has transparency.
      let swatch = colors?.first { $0.format == "HEX" }
        .flatMap { panelColor(String($0.value.prefix(7))) }
      let entries = colors?.map {
        PanelMenuOption(title: "\($0.format) \($0.value)", action: .copyColor($0.value),
          icon: swatch.map { .swatch($0) })
      } ?? []
      organize.append(PanelMenuOption(title: l("convertColor"), children: entries.isEmpty
        ? [PanelMenuOption(title: l(colors == nil ? "colorLoading" : "colorUnsupported"))]
        : entries, icon: .symbol("paintpalette")))
    }
    let remove = [PanelMenuOption(title: l("deleteRecord"), action: .delete,
      icon: .symbol("trash"), danger: true)]
    return Array([paste, inspect, organize, remove].filter { !$0.isEmpty }.joined(separator: [.separator]))
  }

  @MainActor
  static func menu(
    _ options: [PanelMenuOption], handler: PanelMenuHandler,
    plainTextShortcut: PanelMenuShortcut? = nil, shortcutsEnabled: Bool = true
  ) -> NSMenu {
    let menu = NSMenu()
    menu.autoenablesItems = false
    for option in options {
      if option.isSeparator { menu.addItem(.separator()); continue }
      let item = NSMenuItem(title: option.title, action: nil, keyEquivalent: "")
      item.state = option.checked ? .on : .off
      setImage(option.icon, on: item)
      if option.danger {
        item.attributedTitle = NSAttributedString(
          string: option.title,
          attributes: [.foregroundColor: NSColor.systemRed, .font: NSFont.menuFont(ofSize: 0)])
      }
      if !option.children.isEmpty {
        item.submenu = Self.menu(option.children, handler: handler)
      } else if let action = option.action {
        item.action = #selector(PanelMenuHandler.select(_:))
        item.target = handler
        item.representedObject = PanelMenuActionBox(action)
        item.isEnabled = option.enabled
        if item.isEnabled, shortcutsEnabled,
          let shortcut = shortcut(for: action, plainText: plainTextShortcut) {
          item.keyEquivalent = shortcut.key
          item.keyEquivalentModifierMask = shortcut.modifiers
          if action == .copyAndPaste { menu.delegate = handler }
        }
      } else {
        item.isEnabled = false
      }
      menu.addItem(item)
    }
    if menu.delegate != nil { menu.minimumWidth = menu.size.width }
    return menu
  }

  private static func shortcut(for action: PanelMenuAction, plainText: PanelMenuShortcut?) -> PanelMenuShortcut? {
    switch action {
    case .copyAndPaste: return PanelMenuShortcut(key: "\r")
    case .preview: return PanelMenuShortcut(key: " ")
    case .pin: return PanelMenuShortcut(key: "p")
    case .delete: return PanelMenuShortcut(key: "\u{8}")
    case .pastePlainText:
      guard let plainText else { return nil }
      if plainText.modifiers.isEmpty, ["\r", "\u{3}", " ", "\u{8}", "\u{7f}", "\u{f728}", "p"].contains(plainText.key.lowercased()) {
        return nil
      }
      if plainText.modifiers == .command, ["c", "f", "r", "z"].contains(plainText.key) { return nil }
      return plainText
    default: return nil
    }
  }
}

final class PanelMenuActionBox: NSObject {
  let action: PanelMenuAction
  init(_ action: PanelMenuAction) { self.action = action }
}

// NSMenuItem.target is weak; the caller keeps this alive while the menu runs.
@MainActor
final class PanelMenuHandler: NSObject, NSMenuDelegate {
  private let chosen: (PanelMenuAction) -> Void
  init(_ chosen: @escaping (PanelMenuAction) -> Void) { self.chosen = chosen }
  func menu(_ menu: NSMenu, willHighlight item: NSMenuItem?) {
    // Return should activate the highlighted row, including inside a submenu.
    guard let paste = menu.items.first(where: {
      ($0.representedObject as? PanelMenuActionBox)?.action == .copyAndPaste
    }), paste.isEnabled else { return }
    let key = item == nil || item === paste ? "\r" : ""
    if paste.keyEquivalent != key { paste.keyEquivalent = key }
  }

  @objc func select(_ item: NSMenuItem) {
    if let box = item.representedObject as? PanelMenuActionBox { chosen(box.action) }
  }
}

@MainActor
final class PanelTabKindHandler: NSObject {
  private let chosen: (Bool) -> Void
  init(_ chosen: @escaping (Bool) -> Void) { self.chosen = chosen }
  @objc func select(_ item: NSMenuItem) { chosen(item.tag == 1) }
}

enum PanelTabMenuAction { case edit, delete }

@MainActor
final class PanelTabMenuHandler: NSObject {
  private let chosen: (PanelTabMenuAction) -> Void
  init(_ chosen: @escaping (PanelTabMenuAction) -> Void) { self.chosen = chosen }
  @objc func select(_ item: NSMenuItem) { chosen(item.tag == 0 ? .edit : .delete) }
}

// Sheets keep the panel's focus-loss dismissal suspended (attachedSheet).
@MainActor
enum PanelMenuSheets {
  static let exportDirectoryKey = "vpaste.imageExportDir.v1"

  // Same formats, default name and remembered folder as the WebView export.
  static func chooseExportTarget(window: NSWindow, completion: @escaping (URL) -> Void) {
    let panel = NSSavePanel()
    panel.allowedContentTypes = [.png, .jpeg, .webP, .bmp]
    panel.allowsOtherFileTypes = false
    panel.nameFieldStringValue = "vpaste-image-\(Int(Date().timeIntervalSince1970 * 1000)).png"
    if let saved = UserDefaults.standard.string(forKey: exportDirectoryKey) {
      panel.directoryURL = URL(fileURLWithPath: saved, isDirectory: true)
    } else {
      panel.directoryURL = FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask)
        .first
    }
    panel.beginSheetModal(for: window) { response in
      guard response == .OK, let url = panel.url else { return }
      completion(url)
    }
  }
  // Called only after a successful export, as the WebView does.
  static func rememberExportDirectory(of url: URL) {
    UserDefaults.standard.set(url.deletingLastPathComponent().path, forKey: exportDirectoryKey)
  }
}
