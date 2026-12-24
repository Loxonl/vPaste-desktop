// macOS 11 fallback; newer systems use the SwiftUI toolbar.
import AppKit

@MainActor
class PanelPointerButton: NSButton {
  override var isEnabled: Bool {
    didSet { if oldValue != isEnabled { window?.invalidateCursorRects(for: self) } }
  }
  override func resetCursorRects() {
    super.resetCursorRects()
    let rect = bounds.intersection(visibleRect)
    if isEnabled, !rect.isNull, !rect.isEmpty { addCursorRect(rect, cursor: .pointingHand) }
  }
}

@MainActor
enum PanelToolbarIcon {
  static let hoverDuration = 0.14
  static let updateSymbol = NSImage(systemSymbolName: "arrow.triangle.2.circlepath",
    accessibilityDescription: nil) != nil ? "arrow.triangle.2.circlepath" : "arrow.clockwise"

  static let hasListClipboard: Bool = {
    guard #available(macOS 13.0, *) else { return false }
    return ["list.clipboard", "list.clipboard.fill"].allSatisfy {
      NSImage(systemSymbolName: $0, accessibilityDescription: nil) != nil
    }
  }()

  static func queueSymbol(active: Bool, usesList: Bool? = nil) -> String {
    let base = (usesList ?? hasListClipboard) ? "list.clipboard" : "doc.on.clipboard"
    return active ? base + ".fill" : base
  }

  static func pointSize(_ scale: CGFloat) -> CGFloat { 14 * scale }

  static func image(_ name: String, scale: CGFloat) -> NSImage? {
    guard !name.isEmpty else { return nil }
    let image = PanelSymbol.image(name, pointSize: pointSize(scale), weight: .medium)
    image?.accessibilityDescription = name
    return image
  }

  static func accent(dark: Bool) -> NSColor { PanelStyle.rgb(dark ? 0x8ab7ff : 0x2466d8) }

  static func hover(dark: Bool) -> NSColor {
    (dark ? NSColor.white : NSColor.black).withAlphaComponent(dark ? 0.10 : 0.06)
  }
}

@MainActor
private final class PanelIconHover: NSAnimation {
  var update: ((CGFloat) -> Void)?
  override var currentProgress: NSAnimation.Progress {
    didSet { update?(CGFloat(currentValue)) }
  }
}

@MainActor
final class PanelIconButton: PanelPointerButton {
  override var acceptsFirstResponder: Bool { false }
  var scale: CGFloat = 1 {
    didSet { if scale != oldValue { updateImage() } }
  }
  var symbol: String {
    didSet { if symbol != oldValue { updateImage() } }
  }
  var increasedContrast = NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast {
    didSet { if oldValue != increasedContrast { updateTint(); needsDisplay = true } }
  }
  var active = false {
    didSet { if oldValue != active { updateTint(); needsDisplay = true } }
  }
  private var hoverAmount: CGFloat = 0
  private var hoverMotion: PanelIconHover?
  private var tracking: NSTrackingArea?

  init(symbol: String, label: String) {
    self.symbol = symbol
    super.init(frame: .zero)
    title = ""
    updateImage()
    imagePosition = .imageOnly
    imageScaling = .scaleProportionallyDown
    isBordered = false
    bezelStyle = .regularSquare
    focusRingType = .none
    setButtonType(.momentaryChange)
    toolTip = label
    setAccessibilityLabel(label)
    updateTint()
  }
  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
  private func updateImage() { image = PanelToolbarIcon.image(symbol, scale: scale) }
  private func updateTint() {
    contentTintColor = active ? PanelStyle.accent(self) : increasedContrast ? .labelColor : PanelStyle.secondary(self)
  }
  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    updateTint()
    needsDisplay = true
  }
  override func viewDidMoveToWindow() {
    super.viewDidMoveToWindow()
    if window == nil {
      hoverMotion?.stop()
      hoverMotion = nil
      hoverAmount = 0
    }
  }
  override func updateTrackingAreas() {
    if let tracking { removeTrackingArea(tracking) }
    let area = NSTrackingArea(
      rect: .zero, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect], owner: self)
    addTrackingArea(area)
    tracking = area
    super.updateTrackingAreas()
  }
  override func mouseEntered(with event: NSEvent) { setHover(isEnabled) }
  override func mouseExited(with event: NSEvent) { setHover(false) }
  private func setHover(_ hovering: Bool) {
    hoverMotion?.stop()
    hoverMotion = nil
    let start = hoverAmount
    let end: CGFloat = hovering ? 1 : 0
    guard start != end else { return }
    if NSWorkspace.shared.accessibilityDisplayShouldReduceMotion || window == nil {
      hoverAmount = end
      needsDisplay = true
      return
    }
    let motion = PanelIconHover(duration: PanelToolbarIcon.hoverDuration, animationCurve: .easeOut)
    motion.animationBlockingMode = .nonblocking
    motion.update = { [weak self] progress in
      self?.hoverAmount = start + (end - start) * progress
      self?.needsDisplay = true
    }
    hoverMotion = motion
    motion.start()
  }
  override func draw(_ dirtyRect: NSRect) {
    let dark = PanelStyle.dark(self)
    let rect = bounds.insetBy(dx: 0.5 * scale, dy: 0.5 * scale)
    let radius = min(rect.width, rect.height) / 2
    let shape = NSBezierPath(roundedRect: rect, xRadius: radius, yRadius: radius)
    if active {
      PanelStyle.accent(self).withAlphaComponent(0.16).setFill()
      shape.fill()
    } else if isEnabled && hoverAmount > 0 {
      let color = PanelToolbarIcon.hover(dark: dark)
      color.withAlphaComponent(color.alphaComponent * hoverAmount).setFill()
      shape.fill()
    }
    if increasedContrast {
      NSColor.labelColor.withAlphaComponent(isEnabled ? 0.70 : 0.35).setStroke()
      shape.lineWidth = 1
      shape.stroke()
    }
    guard isHighlighted, !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion,
      let context = NSGraphicsContext.current?.cgContext else { super.draw(dirtyRect); return }
    context.saveGState()
    context.translateBy(x: bounds.midX, y: bounds.midY)
    context.scaleBy(x: 0.92, y: 0.92)
    context.translateBy(x: -bounds.midX, y: -bounds.midY)
    super.draw(dirtyRect)
    context.restoreGState()
  }
}

@MainActor
final class PanelTabButton: PanelPointerButton {
  var onContextMenu: ((NSPoint) -> Void)?
  var tabID = ""
  override var acceptsFirstResponder: Bool { false }
  var scale: CGFloat = 1
  var emoji = ""
  var symbol = "" { didSet { updateImage() } }
  var showsShortcutHint = false {
    didSet { if showsShortcutHint != oldValue { needsDisplay = true } }
  }
  var shortcutHint: String? { showsShortcutHint ? choice.shortcutHint : nil }
  var increasedContrast = false {
    didSet { if increasedContrast != oldValue { needsDisplay = true } }
  }
  var selected = false {
    didSet {
      guard oldValue != selected else { return }
      state = selected ? .on : .off
      updateImage()
      needsDisplay = true
    }
  }
  private var hovering = false
  private var tracking: NSTrackingArea?
  override init(frame: NSRect) {
    super.init(frame: frame)
    isBordered = false
    focusRingType = .none
    setButtonType(.momentaryChange)
    setAccessibilityRole(.radioButton)
  }
  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
  override func rightMouseDown(with event: NSEvent) { onContextMenu?(NSEvent.mouseLocation) }
  override func mouseDown(with event: NSEvent) {
    if event.modifierFlags.contains(.control) { rightMouseDown(with: event) }
    else { super.mouseDown(with: event) }
  }
  private var choice: PanelFilterChoice { PanelFilterChoice(title: title, emoji: emoji, symbol: symbol) }
  var preferredWidth: CGFloat { choice.width(scale: scale, selected: true) }
  private func updateImage() {
    image = choice.icon(scale: scale, selected: selected)
    imagePosition = choice.isFixed ? .imageLeading : .noImage
  }
  override func updateTrackingAreas() {
    if let tracking { removeTrackingArea(tracking) }
    tracking = NSTrackingArea(
      rect: .zero, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
      owner: self)
    addTrackingArea(tracking!)
    super.updateTrackingAreas()
  }
  override func mouseEntered(with event: NSEvent) {
    hovering = true
    needsDisplay = true
  }
  override func mouseExited(with event: NSEvent) {
    hovering = false
    needsDisplay = true
  }
  override func draw(_ dirtyRect: NSRect) {
    choice.drawLabel(in: self, scale: scale, selected: selected, hovering: isEnabled && hovering,
      glass: false, image: image, shortcutHint: shortcutHint, increasedContrast: increasedContrast)
  }
}

@MainActor
final class PanelDeveloperGroup: NSView {
  override func draw(_ dirtyRect: NSRect) {
    let rect = bounds.insetBy(dx: 0.5, dy: 0.5)
    (PanelStyle.dark(self)
      ? PanelStyle.rgb(0x21262d, 0.64) : NSColor.white.withAlphaComponent(0.44)).setFill()
    let path = NSBezierPath(
      roundedRect: rect, xRadius: bounds.height / 2, yRadius: bounds.height / 2)
    path.fill()
    PanelStyle.secondary(self).withAlphaComponent(0.13).setStroke()
    path.stroke()
  }
}

@MainActor
private final class PanelSearchFieldCell: NSSearchFieldCell {
  private var lineHeight: CGFloat {
    guard let font else { return 16 }
    return ceil(font.ascender - font.descender + font.leading)
  }

  override func drawingRect(forBounds rect: NSRect) -> NSRect {
    let text = super.drawingRect(forBounds: rect)
    return text.insetBy(dx: 0, dy: max(0, (text.height - lineHeight) / 2))
  }
}

@MainActor
final class PanelSearchField: NSSearchField {
  override class var cellClass: AnyClass? {
    get { PanelSearchFieldCell.self }
    set {}
  }

  override func becomeFirstResponder() -> Bool {
    let began = super.becomeFirstResponder()
    layoutFieldEditor()
    superview?.needsDisplay = true
    return began
  }

  func layoutFieldEditor() {
    guard let editor = currentEditor() as? NSTextView, let clip = editor.superview as? NSClipView,
      clip.superview === self, let cell = cell as? NSSearchFieldCell else { return }
    var rect = cell.drawingRect(forBounds: bounds)
    let clear = cell.cancelButtonRect(forBounds: bounds)
    if !clear.isEmpty && clear.minX > rect.minX {
      rect.size.width = min(rect.maxX, clear.minX) - rect.minX
    }
    guard !rect.isEmpty, clip.frame != rect else { return }
    clip.frame = rect
    editor.frame = NSRect(origin: .zero, size: rect.size)
    clip.scroll(to: .zero)
  }

  override func textDidEndEditing(_ notification: Notification) {
    super.textDidEndEditing(notification)
    superview?.needsDisplay = true
  }
}

@MainActor
final class PanelSearchCapsule: NSView {
  let search: NSSearchField
  private var displayOptions = PanelDisplayOptions.system
  private var usesGlass = false
  private let inset: CGFloat
  private let height: CGFloat

  init(search: NSSearchField, scale: CGFloat) {
    self.search = search
    inset = 6 * scale
    height = 30 * scale
    super.init(frame: NSRect(x: 0, y: 0, width: 28 * scale, height: height))
    search.controlSize = .regular
    search.font = PanelToolbarTypography.font(size: 13 * scale, cssWeight: 450)
    search.isBezeled = false
    search.isBordered = false
    search.drawsBackground = false
    search.focusRingType = .none
    clipsToBounds = true
    addSubview(search)
  }

  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

  func setFieldWidth(_ width: CGFloat) {
    let rect = NSRect(x: inset, y: 0, width: width - 2 * inset, height: height)
    if search.frame != rect { search.frame = rect }
  }

  override func hitTest(_ point: NSPoint) -> NSView? {
    guard !search.isHidden, bounds.contains(convert(point, from: superview)) else { return nil }
    return super.hitTest(point)
  }

  func setMaterial(_ options: PanelDisplayOptions, glass: Bool) {
    displayOptions = options
    usesGlass = glass
    needsDisplay = true
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    needsDisplay = true
  }

  override func draw(_ dirtyRect: NSRect) {
    let radius = bounds.height / 2
    if !usesGlass {
      let fill = displayOptions.reducedTransparency ? NSColor.windowBackgroundColor
        : NSColor.white.withAlphaComponent(PanelStyle.dark(self) ? 0.09 : 0.78)
      fill.setFill()
      NSBezierPath(roundedRect: bounds, xRadius: radius, yRadius: radius).fill()
    }
    let focused = search.currentEditor() != nil
    guard (focused && !usesGlass) || displayOptions.increasedContrast else { return }
    let inset: CGFloat = 0.75
    let ring = NSBezierPath(roundedRect: bounds.insetBy(dx: inset, dy: inset),
      xRadius: radius - inset, yRadius: radius - inset)
    let contour = focused ? PanelStyle.accent(self) : NSColor.labelColor.withAlphaComponent(0.45)
    contour.setStroke()
    ring.lineWidth = 1.5
    ring.stroke()
  }
}

@MainActor
private final class PanelLegacyFixedTabHost: NSView {
  override var acceptsFirstResponder: Bool { false }
  override var canBecomeKeyView: Bool { false }
  override var isFlipped: Bool { true }
}

@MainActor
final class PanelLegacyToolbar: NSView {
  var onFilter: ((Int) -> Void)?
  var onAddTab: (() -> Void)?
  var onTabContextMenu: ((String, NSPoint) -> Void)?
  var onTabReorder: PanelTabMoveHandler?
  var onTabDragging: ((Bool) -> Void)?
  var onRefresh: (() -> Void)?
  var onClose: (() -> Void)?
  var onUndoHistory: (() -> Void)?
  var onPasteQueue: (() -> Void)?
  var onSettings: (() -> Void)?
  var onUpdate: ((PanelUpdateAction) -> Void)?
  var onDiagnostics: (() -> Void)?
  var onDeveloper: ((String) -> Void)?
  private let fixedTabHost = PanelLegacyFixedTabHost()
  private let tabDivider = PanelTabDividerView()
  private var shortcutHintsVisible = false
  private var increasedContrast = NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast
  private let tabScroll = PanelTabScroll()
  private let underline = PanelTabUnderline()
  private weak var underlineHost: NSView?
  private var animateTabSelection = false
  private let tabStrip = PanelTabDragSurface()
  private let addButton = PanelIconButton(symbol: "plus", label: "Add tab")
  private var tabs: [PanelTabButton] = []
  private var developer: PanelDeveloperToolbar!
  private var tools: PanelDeveloperTools!
  private var searchButton: PanelIconButton!
  private var undoButton: PanelIconButton!
  private var queueButton: PanelIconButton!
  private var settingsButton: PanelIconButton!
  private var updateButton: PanelIconButton!
  private var updateAction: PanelUpdateAction?
  private var updateEnabled = true
  private var historyUndoEnabled = true
  private var searchCapsule: PanelSearchCapsule!
  private var search: NSSearchField? { searchCapsule?.search }
  private var animateSearchLayout = false
  private var scale: CGFloat = 1
  private var searchOpen = false
  private var searchTransition = 0
  private var navigationLocked = false
  private var built = false
  override init(frame: NSRect) { super.init(frame: frame) }
  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

  func configure(scale: CGFloat, search: NSSearchField, developerTools: Bool = true,
    compatibilityMaterial: Bool = false) {
    guard !built else { return }
    built = true
    self.scale = scale
    func icon(_ symbol: String, _ label: String, _ action: Selector, in host: NSView? = nil)
      -> PanelIconButton
    {
      let button = PanelIconButton(symbol: symbol, label: label)
      button.scale = scale
      button.target = self
      button.action = action
      (host ?? self).addSubview(button)
      return button
    }
    searchButton = icon("magnifyingglass", PanelLanguage.text("Search (⌘F)"), #selector(beginSearch))
    searchCapsule = PanelSearchCapsule(search: search, scale: scale)
    search.isHidden = true
    searchCapsule.alphaValue = 0
    addSubview(searchCapsule)
    tabStrip.scale = scale
    tabStrip.tabViews = { [weak self] in
      self?.tabs.filter { !$0.tabID.isEmpty }.map { ($0.tabID, $0) } ?? []
    }
    tabStrip.onMove = { [weak self] source, target, before, finish in
      guard let move = self?.onTabReorder else { finish(); return }
      move(source, target, before, finish)
    }
    fixedTabHost.wantsLayer = true
    addSubview(fixedTabHost)
    tabDivider.isHidden = true
    tabDivider.setAccessibilityElement(false)
    addSubview(tabDivider)
    tabStrip.onDragChanged = { [weak self] id in
      self?.underline.isHidden = id != nil
      self?.needsLayout = true
      self?.onTabDragging?(id != nil)
    }
    fixedTabHost.layer?.addSublayer(underline)
    underlineHost = fixedTabHost
    tabScroll.configureFade(scale: scale)
    tabScroll.documentView = tabStrip
    tabScroll.drawsBackground = false
    tabScroll.hasHorizontalScroller = false
    tabScroll.hasVerticalScroller = false
    tabScroll.horizontalScrollElasticity = .none
    tabScroll.verticalScrollElasticity = .none
    tabScroll.setAccessibilityLabel(PanelLanguage.text("History filters"))
    addSubview(tabScroll)
    addTab(PanelLanguage.text("All"), symbol: "grid")
    addTab(PanelLanguage.text("Favorites"), symbol: "star")
    addButton.scale = scale
    addButton.target = self
    addButton.action = #selector(requestAddTab)
    addButton.toolTip = PanelLanguage.text("Add tab")
    addButton.setAccessibilityLabel(addButton.toolTip)
    tabStrip.addSubview(addButton)
    tools = PanelDeveloperTools(scale: scale, enabled: developerTools,
      compatibilityMaterial: compatibilityMaterial)
    developer = PanelDeveloperToolbar(tools: tools)
    tools.onAction = { [weak self] action in
      switch action {
      case "refresh": self?.onRefresh?()
      case "diagnostics": self?.onDiagnostics?()
      default: self?.onDeveloper?(action)
      }
    }
    tools.onExpansionChanged = { [weak self] in self?.needsLayout = true }
    if developerTools { addSubview(developer) }
    undoButton = icon("arrow.uturn.backward", PanelLanguage.text("Undo history deletion"),
      #selector(undoHistory))
    undoButton.isHidden = true
    queueButton = icon(PanelToolbarIcon.queueSymbol(active: false), PanelLanguage.text("Open paste queue"), #selector(toggleQueue))
    settingsButton = icon("gearshape", PanelLanguage.text("Settings"), #selector(settings))
    updateButton = icon(PanelToolbarIcon.updateSymbol, "", #selector(requestUpdate))
    updateButton.isHidden = true
    updateButton.active = true
    setSelection(0)
  }
  private func addTab(_ title: String, symbol: String = "", id: String = "") {
    let button = PanelTabButton()
    button.title = title
    button.scale = scale
    button.symbol = symbol
    button.tabID = id
    button.tag = tabs.count
    button.target = self
    button.action = #selector(selectFilter(_:))
    button.setAccessibilityLabel(title)
    if !id.isEmpty {
      button.onContextMenu = { [weak self] point in
        if let self, !self.navigationLocked, !self.tabStrip.isReordering { self.onTabContextMenu?(id, point) }
      }
    }
    button.isEnabled = !navigationLocked
    button.showsShortcutHint = shortcutHintsVisible
    button.increasedContrast = increasedContrast
    tabs.append(button)
    if id.isEmpty {
      fixedTabHost.addSubview(button)
    } else {
      tabStrip.addSubview(button)
    }
  }
  // Dynamic tabs follow the fixed All and Favorites tabs.
  func setTabs(_ dynamic: [PanelTab]) {
    guard built else { return }
    let selectedID = tabs.first(where: { $0.selected })?.tabID
    let fixedSelection = tabs.firstIndex(where: { $0.selected && $0.tabID.isEmpty })
    tabStrip.cancelInteraction(replacingTabs: true)
    for button in tabs.dropFirst(PanelFilterQuery.fixed) { button.removeFromSuperview() }
    tabs.removeSubrange(min(PanelFilterQuery.fixed, tabs.count)...)
    for tab in dynamic { addTab(tab.name, id: tab.id) }
    select(fixedSelection ?? tabs.firstIndex { $0.tabID == selectedID } ?? 0, animated: false)
  }
  var tabTitles: [String] { tabs.map(\.title) }
  func releaseContent() {
    tabStrip.releaseContent()
    onFilter = nil
    onAddTab = nil
    onTabContextMenu = nil
    onTabReorder = nil
    onTabDragging = nil
    onRefresh = nil
    onClose = nil
    onUndoHistory = nil
    onPasteQueue = nil
    onSettings = nil
    onUpdate = nil
    onDiagnostics = nil
    onDeveloper = nil
    tools?.releaseContent()
  }
  func chooseTab(_ index: Int) {
    guard tabs.indices.contains(index) else { return }
    selectFilter(tabs[index])
  }
  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    underline.backgroundColor = PanelStyle.accent(tabStrip).cgColor
    needsDisplay = true
  }
  override func layout() {
    super.layout()
    guard built else { return }
    let button: CGFloat = 28 * scale
    let pad: CGFloat = 28 * scale
    let gap: CGFloat = 8 * scale
    let center = (bounds.height - button) / 2
    searchButton.frame = NSRect(x: pad, y: center, width: button, height: button)
    let devWidth = tools.width(toolbarWidth: bounds.width, searching: searchOpen)
    let undoWidth = undoButton.isHidden ? 0 : button + gap
    let updateWidth = updateButton.isHidden ? 0 : button + gap
    let fieldWidth = min(
      276 * scale,
      max(100 * scale, bounds.width - 2 * pad - devWidth - undoWidth - updateWidth - 3 * button - 4 * gap - 68 * scale))
    searchCapsule.setFieldWidth(fieldWidth)
    let searchWidth = searchOpen ? fieldWidth : button
    let capsuleFrame = NSRect(x: pad, y: (bounds.height - 30 * scale) / 2,
      width: searchWidth, height: 30 * scale)
    if animateSearchLayout { searchCapsule.animator().frame = capsuleFrame }
    else { searchCapsule.frame = capsuleFrame }
    updateButton.frame = NSRect(
      x: bounds.width - pad - button, y: center, width: button, height: button)
    settingsButton.frame = updateButton.frame.offsetBy(dx: -updateWidth, dy: 0)
    queueButton.frame = settingsButton.frame.offsetBy(dx: -button - gap, dy: 0)
    undoButton.frame = queueButton.frame.offsetBy(dx: -button - gap, dy: 0)
    developer.frame = NSRect(
      x: queueButton.frame.minX - undoWidth - gap - devWidth, y: (bounds.height - 32 * scale) / 2,
      width: devWidth, height: 32 * scale)
    let left = pad + searchWidth + 15 * scale
    let tabsLimitRight = developer.frame.minX - 10 * scale
    let fixedTabs = Array(tabs.prefix(PanelFilterQuery.fixed))
    let dynamicTabs = Array(tabs.dropFirst(PanelFilterQuery.fixed))
    let hasDynamic = !dynamicTabs.isEmpty
    var fixedX: CGFloat = 0
    for tab in fixedTabs {
      let width = tab.preferredWidth
      tab.frame = NSRect(x: fixedX, y: 0, width: width, height: bounds.height)
      fixedX += width + 8 * scale
    }
    let fixedWidth = max(0, fixedX - 8 * scale)
    let fixedHostFrame = NSRect(x: left, y: 0, width: fixedWidth, height: bounds.height)
    let dividerWidth: CGFloat = hasDynamic ? scale : 0
    let dividerFrame = NSRect(
      x: fixedHostFrame.maxX + 8 * scale,
      y: (bounds.height - 16 * scale) / 2,
      width: dividerWidth,
      height: 16 * scale)
    tabDivider.isHidden = !hasDynamic
    let scrollLeft = hasDynamic ? (dividerFrame.maxX + 8 * scale) : (fixedHostFrame.maxX + 8 * scale)
    let tabFrame = NSRect(x: scrollLeft, y: 0,
      width: max(40 * scale, tabsLimitRight - scrollLeft), height: bounds.height)
    if animateSearchLayout {
      fixedTabHost.animator().frame = fixedHostFrame
      tabDivider.animator().frame = dividerFrame
      tabScroll.animator().frame = tabFrame
    } else {
      fixedTabHost.frame = fixedHostFrame
      tabDivider.frame = dividerFrame
      tabScroll.frame = tabFrame
    }
    var x: CGFloat = 0
    for tab in dynamicTabs {
      let width = tab.preferredWidth
      if !tabStrip.isReordering {
        tab.frame = NSRect(x: x, y: 0, width: width, height: bounds.height)
      }
      x += width + 8 * scale
    }
    let addX = hasDynamic ? (max(0, x - 8 * scale) + scale) : 0
    addButton.frame = NSRect(x: addX, y: (bounds.height - 36 * scale) / 2,
      width: 36 * scale, height: 36 * scale)
    tabStrip.frame = NSRect(
      x: 0, y: 0, width: max(tabFrame.width, addButton.frame.maxX), height: bounds.height)
    tabScroll.updateFade()
    if let selected = tabs.first(where: \.selected), !tabStrip.isReordering {
      let targetHost: NSView = selected.tabID.isEmpty ? fixedTabHost : tabStrip
      if underlineHost !== targetHost {
        let previous = underline.presentation()?.frame ?? underline.frame
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        if let oldHost = underlineHost, !previous.isEmpty {
          underline.frame = targetHost.convert(previous, from: oldHost)
        }
        underline.removeFromSuperlayer()
        targetHost.layer?.addSublayer(underline)
        CATransaction.commit()
        underlineHost = targetHost
      }
      underline.place(under: selected.frame, in: targetHost, scale: scale, animated: animateTabSelection)
    }
  }
  func showSearch() { setSearchOpen(true) }
  @objc func beginSearch() {
    guard !navigationLocked else { return }
    showSearch()
    if let window, let search, search.currentEditor() !== window.firstResponder {
      window.makeFirstResponder(search)
      (search as? PanelSearchField)?.layoutFieldEditor()
    }
  }
  func endEmptySearch() {
    guard let search, (search.currentEditor()?.string ?? search.stringValue).isEmpty else { return }
    setSearchOpen(false)
  }
  func setSearchMaterial(_ options: PanelDisplayOptions, liquidGlass: Bool) {
    searchCapsule.setMaterial(options, glass: false)
    tabDivider.increasedContrast = options.increasedContrast
    increasedContrast = options.increasedContrast
    for tab in tabs { tab.increasedContrast = options.increasedContrast }
    for button in [searchButton, addButton, undoButton, queueButton, updateButton, settingsButton] {
      button?.increasedContrast = options.increasedContrast
    }
    developer?.increasedContrast = options.increasedContrast
  }
  private func setSearchOpen(_ open: Bool) {
    guard searchOpen != open else { return }
    searchOpen = open
    searchTransition &+= 1
    let transition = searchTransition
    searchButton.isHidden = true
    search?.isHidden = !open
    needsLayout = true
    if window == nil || NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
      searchCapsule.alphaValue = open ? 1 : 0
      layoutSubtreeIfNeeded()
      searchButton.isHidden = open
    } else {
      NSAnimationContext.runAnimationGroup { context in
        context.duration = 0.24
        context.timingFunction = CAMediaTimingFunction(controlPoints: 0.22, 1, 0.36, 1)
        searchCapsule.animator().alphaValue = open ? 1 : 0
        animateSearchLayout = true
        layoutSubtreeIfNeeded()
        animateSearchLayout = false
      } completionHandler: { [weak self] in
        MainActor.assumeIsolated {
          guard let self, self.searchTransition == transition, !self.searchOpen else { return }
          self.searchButton.isHidden = false
        }
      }
    }
  }
  func setSelection(_ index: Int) { select(index, animated: true) }
  private func select(_ index: Int, animated: Bool) {
    let changed = tabs.firstIndex(where: \.selected) != index
    for (i, tab) in tabs.enumerated() { tab.selected = i == index }
    animateTabSelection = changed && animated && window?.isVisible == true
    needsLayout = true
    layoutSubtreeIfNeeded()
    animateTabSelection = false
    if tabs.indices.contains(index), !tabs[index].tabID.isEmpty {
      tabs[index].scrollToVisible(tabs[index].bounds)
    }
  }
  func setNavigationLocked(_ locked: Bool) {
    navigationLocked = locked
    searchButton?.isEnabled = !locked
    search?.isEnabled = !locked
    addButton.isEnabled = !locked
    undoButton?.isEnabled = !locked && historyUndoEnabled && !(undoButton?.isHidden ?? true)
    updateButton?.isEnabled = !locked && updateEnabled
    tabs.forEach { $0.isEnabled = !locked }
    tabStrip.interactionEnabled = !locked
  }
  func cancelInteraction() { tabStrip.cancelInteraction() }
  func setInfoVisible(_ visible: Bool) { developer?.infoVisible = visible }
  func setShortcutHintsVisible(_ visible: Bool) {
    shortcutHintsVisible = visible
    for tab in tabs { tab.showsShortcutHint = visible }
  }
  func setQueueActive(_ active: Bool) {
    queueButton?.active = active
    queueButton?.symbol = PanelToolbarIcon.queueSymbol(active: active)
    let label = active
      ? (PanelLanguage.text("Close paste queue"))
      : (PanelLanguage.text("Open paste queue"))
    queueButton?.toolTip = label
    queueButton?.setAccessibilityLabel(label)
  }
  @objc private func selectFilter(_ sender: PanelTabButton) {
    guard !navigationLocked, !tabStrip.isReordering else { return }
    setSelection(sender.tag)
    onFilter?(sender.tag)
  }
  @objc private func requestAddTab() {
    if !navigationLocked && !tabStrip.isReordering { onAddTab?() }
  }
  func setHistoryUndoAvailable(_ available: Bool, enabled: Bool = true) {
    let hidden = !available
    if undoButton.isHidden != hidden {
      undoButton.isHidden = hidden
      needsLayout = true
    }
    historyUndoEnabled = available && enabled
    undoButton.isEnabled = historyUndoEnabled && !navigationLocked
  }
  @objc private func undoHistory() {
    if !navigationLocked && historyUndoEnabled { onUndoHistory?() }
  }
  @objc private func toggleQueue() { onPasteQueue?() }
  func setUpdateAction(_ action: PanelUpdateAction?, enabled: Bool) {
    let hidden = action == nil
    if updateButton.isHidden != hidden {
      updateButton.isHidden = hidden
      needsLayout = true
    }
    updateAction = action
    updateEnabled = enabled
    updateButton.isEnabled = enabled && !navigationLocked
    let label = action?.title
    updateButton.toolTip = label
    updateButton.setAccessibilityLabel(label)
  }
  @objc private func requestUpdate() {
    if !navigationLocked, updateEnabled, let updateAction { onUpdate?(updateAction) }
  }
  @objc private func settings() { onSettings?() }
}
