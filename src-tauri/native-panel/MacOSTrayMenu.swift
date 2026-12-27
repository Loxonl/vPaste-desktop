@preconcurrency import AppKit

struct TrayMenuContent: Decodable {
  enum Action: Int32, Decodable {
    case pause = 1, restart, appStore, showMain, settings, quit
    case timedPause, pauseFor5Minutes, pauseFor15Minutes, pauseFor30Minutes, pauseFor1Hour
    case pauseUntilResumed
  }

  struct RecordingStatus: Decodable {
    let paused: Bool
    let label: String
  }

  struct Row: Decodable {
    let id: Action
    let title: String
    let recording: RecordingStatus?
    let separatorBefore: Bool?
    let shortcut: PanelMenuShortcut?
    let submenu: [Row]?

    func image(recordingHighlighted: Bool = false) -> NSImage? {
      switch id {
      case .pause:
        let paused = recording?.paused == true
        let name = paused ? "pause.circle.fill" : "record.circle.fill"
        guard let template = PanelContextMenu.symbolImage(name,
          fallback: paused ? "pause.circle" : "record.circle", description: title) else { return nil }
        // Preserve recording status color while the ordinary entries use the system selection tint.
        let statusColor = paused ? NSColor.systemRed : NSColor.systemGreen
        let image = NSImage(size: template.size, flipped: false) { rect in
          template.draw(in: rect)
          let color = recordingHighlighted
            ? statusColor.blended(withFraction: 0.78, of: .selectedMenuItemTextColor) ?? statusColor
            : statusColor
          color.setFill()
          rect.fill(using: .sourceIn)
          return true
        }
        image.alignmentRect = template.alignmentRect
        image.accessibilityDescription = title
        return image
      case .showMain:
        return PanelContextMenu.symbolImage("rectangle.bottomthird.inset.filled",
          fallback: "macwindow", description: title)
      case .settings:
        return PanelContextMenu.symbolImage("gearshape", fallback: "gear", description: title)
      case .restart, .appStore:
        return PanelContextMenu.symbolImage("arrow.triangle.2.circlepath",
          fallback: "arrow.clockwise", description: title)
      case .quit:
        return PanelContextMenu.symbolImage("power", description: title)
      case .timedPause:
        return PanelContextMenu.symbolImage("timer", fallback: "clock", description: title)
      case .pauseFor5Minutes, .pauseFor15Minutes, .pauseFor30Minutes, .pauseFor1Hour, .pauseUntilResumed:
        return nil
      }
    }
  }

  let title: String
  let rows: [Row]

  func makeMenu(selection: TrayMenuSelection) -> NSMenu {
    let menu = Self.menu(title: title, rows: rows, selection: selection)
    menu.delegate = selection
    return menu
  }

  private static func menu(title: String, rows: [Row], selection: TrayMenuSelection) -> NSMenu {
    let menu = NSMenu(title: title)
    menu.autoenablesItems = false
    for row in rows {
      if row.separatorBefore == true { menu.addItem(.separator()) }
      let entry = NSMenuItem(title: row.title, action: #selector(TrayMenuSelection.select(_:)),
        keyEquivalent: row.shortcut?.key ?? "")
      entry.keyEquivalentModifierMask = row.shortcut?.modifiers ?? []
      entry.tag = Int(row.id.rawValue)
      entry.target = selection
      entry.image = row.image()
      PanelContextMenu.ensureImageVisible(on: entry)
      if let recording = row.recording {
        selection.setRecordingItem(entry, highlightedImage: row.image(recordingHighlighted: true))
        let fullTitle = "\(row.title) — \(recording.label)"
        if #available(macOS 14.0, *) {
          entry.badge = NSMenuItemBadge(string: recording.label)
          entry.setAccessibilityLabel(fullTitle)
        } else {
          entry.title = fullTitle
        }
      }
      if let submenu = row.submenu, !submenu.isEmpty {
        // The parent only opens its choices; it must never report a selection of its own.
        entry.action = nil
        entry.target = nil
        entry.submenu = Self.menu(title: row.title, rows: submenu, selection: selection)
      }
      menu.addItem(entry)
    }
    return menu
  }
}

final class TrayMenuSelection: NSObject, NSMenuDelegate {
  private(set) var action: Int32 = 0
  private weak var recordingItem: NSMenuItem?
  private var recordingImage: NSImage?
  private var highlightedRecordingImage: NSImage?

  func setRecordingItem(_ item: NSMenuItem, highlightedImage: NSImage?) {
    recordingItem = item
    recordingImage = item.image
    highlightedRecordingImage = highlightedImage
  }

  func menu(_ menu: NSMenu, willHighlight item: NSMenuItem?) {
    guard let recordingItem else { return }
    let image = item === recordingItem ? highlightedRecordingImage ?? recordingImage : recordingImage
    if recordingItem.image !== image { recordingItem.image = image }
  }

  @objc func select(_ sender: NSMenuItem) {
    guard action == 0, sender.isEnabled, let id = Int32(exactly: sender.tag), id > 0 else { return }
    action = id
  }
}

@_cdecl("vpaste_show_macos_tray_menu")
public func vpasteShowMacOSTrayMenu(
  _ statusItem: UnsafeRawPointer, _ bytes: UnsafePointer<UInt8>, _ length: Int,
  _ displayID: UnsafeMutablePointer<UInt32>
) -> Int32 {
  // The Rust bridge dispatches to AppKit without requiring Swift Concurrency on macOS 11.
  guard Thread.isMainThread else { return -1 }
  let item = Unmanaged<NSStatusItem>.fromOpaque(statusItem).takeUnretainedValue()
  guard let button = item.button, let screen = button.window?.screen, item.isVisible else { return 0 }
  defer { button.highlight(false) }
  guard let content = try? JSONDecoder().decode(TrayMenuContent.self, from: Data(bytes: bytes, count: length))
  else { return -1 }

  displayID.pointee = (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?
    .uint32Value ?? 0
  let selection = TrayMenuSelection()
  // The status item supplies the system material and menu-bar placement while tracking.
  item.menu = content.makeMenu(selection: selection)
  defer { item.menu = nil }
  button.performClick(nil)
  return selection.action
}
