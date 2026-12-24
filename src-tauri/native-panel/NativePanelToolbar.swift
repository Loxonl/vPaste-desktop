import AppKit
import SwiftUI

@MainActor
protocol PanelToolbarContent: AnyObject {
  var onFilter: ((Int) -> Void)? { get set }
  var onAddTab: (() -> Void)? { get set }
  var onTabContextMenu: ((String, NSPoint) -> Void)? { get set }
  var onTabReorder: PanelTabMoveHandler? { get set }
  var onTabDragging: ((Bool) -> Void)? { get set }
  var onRefresh: (() -> Void)? { get set }
  var onClose: (() -> Void)? { get set }
  var onUndoHistory: (() -> Void)? { get set }
  var onPasteQueue: (() -> Void)? { get set }
  var onSettings: (() -> Void)? { get set }
  var onUpdate: ((PanelUpdateAction) -> Void)? { get set }
  var onDiagnostics: (() -> Void)? { get set }
  var onDeveloper: ((String) -> Void)? { get set }
  func showSearch()
  func beginSearch()
  func endEmptySearch()
  func setSearchMaterial(_ options: PanelDisplayOptions, liquidGlass: Bool)
  func setSelection(_ index: Int)
  func setTabs(_ tabs: [PanelTab])
  func setInfoVisible(_ visible: Bool)
  func setHistoryUndoAvailable(_ available: Bool, enabled: Bool)
  func setQueueActive(_ active: Bool)
  func setShortcutHintsVisible(_ visible: Bool)
  func setUpdateAction(_ action: PanelUpdateAction?, enabled: Bool)
  func setNavigationLocked(_ locked: Bool)
  func cancelInteraction()
  func releaseContent()
}

// Stable AppKit boundary: the controller keeps owning search/IME and window
// behavior, while SwiftUI hosts actions and AppKit owns the complete filter control.
@MainActor
final class PanelToolbar: NSView {
  var onFilter: ((Int) -> Void)?
  var onAddTab: (() -> Void)?
  var onTabContextMenu: ((String, NSPoint) -> Void)?
  var onTabReorder: PanelTabMoveHandler?
  var onTabDragging: ((Bool) -> Void)?
  var onRefresh: (() -> Void)?
  var onClose: (() -> Void)?
  var onUndoHistory: (() -> Void)?
  var onPasteQueue: (() -> Void)?
  var onPasteQueuePress: ((Bool) -> Void)?
  var onSettings: (() -> Void)?
  var onUpdate: ((PanelUpdateAction) -> Void)?
  var onDiagnostics: (() -> Void)?
  var onDeveloper: ((String) -> Void)?
  private var content: (NSView & PanelToolbarContent)?
  private(set) var rendererName = "unconfigured"

  var usesLiquidGlass = PanelToolbarMaterial.liquidGlass {
    didSet {
      needsDisplay = true
      content?.setSearchMaterial(displayOptions, liquidGlass: usesLiquidGlass)
    }
  }
  var surfaceRadius: CGFloat = 0 {
    didSet { needsDisplay = true }
  }
  var displayOptions = PanelDisplayOptions.system {
    didSet {
      guard oldValue != displayOptions else { return }
      needsDisplay = true
      content?.setSearchMaterial(displayOptions, liquidGlass: usesLiquidGlass)
    }
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    needsDisplay = true
  }

  override func draw(_ dirtyRect: NSRect) {
    guard !usesLiquidGlass || displayOptions.reducedTransparency || displayOptions.increasedContrast,
      let context = NSGraphicsContext.current?.cgContext else { return }
    context.saveGState()
    defer { context.restoreGState() }
    context.addPath(panelTopRoundedPath(bounds, radius: surfaceRadius))
    context.clip()
    let dark = PanelStyle.dark(self)
    if displayOptions.reducedTransparency {
      NSColor.windowBackgroundColor.setFill()
      bounds.fill()
    } else if !usesLiquidGlass {
      NSGradient(starting: NSColor.white.withAlphaComponent(dark ? 0.06 : 0.12),
        ending: NSColor.white.withAlphaComponent(dark ? 0 : 0.04))?.draw(in: bounds, angle: -90)
    }
    let divider = dark ? NSColor.white : NSColor.black
    divider.withAlphaComponent(displayOptions.increasedContrast ? 0.40 : 0.08).setFill()
    NSRect(x: bounds.minX, y: bounds.minY, width: bounds.width, height: 0.5).fill()
  }

  func configure(scale: CGFloat, search: NSSearchField, developerTools: Bool = true,
    compatibilityMaterial: Bool = false) {
    guard content == nil else { return }
    usesLiquidGlass = PanelToolbarMaterial.liquidGlass && !compatibilityMaterial
    let view: NSView & PanelToolbarContent
    if #available(macOS 12.0, *) {
      let host = PanelSwiftUIToolbarHost(scale: scale, search: search,
        developerTools: developerTools, compatibilityMaterial: compatibilityMaterial)
      host.onPasteQueuePress = { [weak self] in self?.onPasteQueuePress?($0) }
      view = host
      rendererName = "SwiftUI"
    } else {
      let fallback = PanelLegacyToolbar()
      fallback.configure(scale: scale, search: search,
        developerTools: developerTools, compatibilityMaterial: compatibilityMaterial)
      view = fallback
      rendererName = "AppKit fallback"
    }
    view.onFilter = { [weak self] in self?.onFilter?($0) }
    view.onAddTab = { [weak self] in self?.onAddTab?() }
    view.onTabContextMenu = { [weak self] in self?.onTabContextMenu?($0, $1) }
    view.onTabReorder = { [weak self] source, target, before, finish in
      guard let move = self?.onTabReorder else { finish(); return }
      move(source, target, before, finish)
    }
    view.onTabDragging = { [weak self] in self?.onTabDragging?($0) }
    view.onRefresh = { [weak self] in self?.onRefresh?() }
    view.onClose = { [weak self] in self?.onClose?() }
    view.onUndoHistory = { [weak self] in self?.onUndoHistory?() }
    view.onPasteQueue = { [weak self] in self?.onPasteQueue?() }
    view.onSettings = { [weak self] in self?.onSettings?() }
    view.onUpdate = { [weak self] action in self?.onUpdate?(action) }
    view.onDiagnostics = { [weak self] in self?.onDiagnostics?() }
    view.onDeveloper = { [weak self] in self?.onDeveloper?($0) }
    view.frame = bounds
    view.autoresizingMask = [.width, .height]
    addSubview(view)
    content = view
    view.setSearchMaterial(displayOptions, liquidGlass: usesLiquidGlass)
  }
  func showSearch() { content?.showSearch() }
  func beginSearch() { content?.beginSearch() }
  func endEmptySearch() { content?.endEmptySearch() }
  func setSelection(_ index: Int) { content?.setSelection(index) }
  func setTabs(_ tabs: [PanelTab]) { content?.setTabs(tabs) }
  func setInfoVisible(_ visible: Bool) { content?.setInfoVisible(visible) }
  func setHistoryUndoAvailable(_ available: Bool, enabled: Bool = true) {
    content?.setHistoryUndoAvailable(available, enabled: enabled)
  }
  func setQueueActive(_ active: Bool) { content?.setQueueActive(active) }
  func setShortcutHintsVisible(_ visible: Bool) { content?.setShortcutHintsVisible(visible) }
  func setUpdateAction(_ action: PanelUpdateAction?, enabled: Bool) {
    content?.setUpdateAction(action, enabled: enabled)
  }
  func setNavigationLocked(_ locked: Bool) { content?.setNavigationLocked(locked) }
  func cancelInteraction() { content?.cancelInteraction() }
  func releaseContent() {
    content?.releaseContent()
    content?.removeFromSuperview()
    content = nil
    onFilter = nil
    onAddTab = nil
    onTabContextMenu = nil
    onTabReorder = nil
    onTabDragging = nil
    onRefresh = nil
    onClose = nil
    onUndoHistory = nil
    onPasteQueue = nil
    onPasteQueuePress = nil
    onSettings = nil
    onUpdate = nil
    onDiagnostics = nil
    onDeveloper = nil
  }
}

extension PanelLegacyToolbar: PanelToolbarContent {}

struct PanelFilterChoice: Equatable {
  let title: String
  let emoji: String
  let symbol: String
  // Fixed tabs carry a symbol. Dynamic tabs show their stored name, which
  // already includes any emoji prefix; `record` marks a record tag.
  var record = false
  var id = ""
  var isFixed: Bool { !symbol.isEmpty }
  var label: String { emoji.isEmpty ? title : "\(emoji) \(title)" }
  // Option-A and Option-F select the fixed tabs; dynamic tabs have no shortcut.
  var shortcutHint: String? { !isFixed ? nil : symbol == "star" ? "F" : "A" }
  // Only the macOS 11–15 non-glass strip retains WebView-compatible sizing.
  func width(scale: CGFloat, selected: Bool = false) -> CGFloat {
    let text = (label as NSString).size(withAttributes: [
      .font: PanelToolbarTypography.tabFont(scale: scale, selected: selected)
    ]).width
    // 固定标签使用对称 10/10px 内边距（17px 图标槽 + 5px 间距 + 20px 左右内边距 = 42px），
    // 不再为不存在的 A/F 徽章预留额外右侧空白。
    let extra: CGFloat = (isFixed ? 42 : 20) * scale
    // .tab-item.record has a 74px minimum width in the WebView.
    let minimum: CGFloat = record ? 74 : 58
    return min(128 * scale, max(minimum * scale, text + extra))
  }
}

extension PanelFilterChoice {
  @MainActor
  func icon(scale: CGFloat, selected: Bool) -> NSImage? {
    guard isFixed else { return nil }
    let base = symbol == "star" ? "star" : "square.grid.3x3"
    let name = selected ? base + ".fill" : base
    let image = PanelSymbol.image(name, fallback: selected ? base : nil, pointSize: 12.5 * scale,
      weight: selected ? .semibold : .medium)
    image?.accessibilityDescription = name
    return image
  }

  @MainActor
  func drawLabel(in view: NSView, scale: CGFloat, selected: Bool, hovering: Bool,
    glass: Bool, image: NSImage?, shortcutHint: String? = nil, increasedContrast: Bool = false) {
    let bounds = view.bounds
    let dark = PanelStyle.dark(view)
    if hovering && !selected {
      (dark ? NSColor.white : NSColor.black).withAlphaComponent(dark ? 0.08 : 0.05).setFill()
      let hover = bounds.insetBy(dx: (glass ? 2 : 1) * scale, dy: 2 * scale)
      let radius = glass ? hover.height / 2 : 8 * scale
      NSBezierPath(roundedRect: hover, xRadius: radius, yRadius: radius).fill()
    }
    let color = glass ? NSColor.labelColor : selected ? PanelStyle.accent(view)
      : hovering ? NSColor.labelColor
      : dark && isFixed ? PanelStyle.rgb(0xf7f9fc, 0.78) : PanelStyle.secondary(view)
    let font = glass ? NSFont.systemFont(ofSize: 14 * scale)
      : PanelToolbarTypography.tabFont(scale: scale, selected: selected)
    let text = label as NSString
    let size = text.size(withAttributes: [.font: font])
    let iconSize = 12.5 * scale
    let iconSpace = image == nil ? 0 : iconSize + 5 * scale
    let textWidth = min(ceil(size.width), max(0, bounds.width - 12 * scale - iconSpace))
    let left = bounds.midX - (iconSpace + textWidth) / 2
    if image != nil, let shortcutHint {
      // The hint replaces the icon in its slot, so the label and width stay put.
      Self.drawShortcutHint(shortcutHint, centeredAt: NSPoint(x: left + iconSize / 2, y: bounds.midY),
        scale: scale, dark: dark, increasedContrast: increasedContrast)
    } else if let image, let context = NSGraphicsContext.current?.cgContext,
      image.size.width > 0, image.size.height > 0 {
      let ratio = iconSize / max(image.size.width, image.size.height)
      let width = image.size.width * ratio
      let height = image.size.height * ratio
      let rect = NSRect(x: left + (iconSize - width) / 2, y: bounds.midY - height / 2,
        width: width, height: height)
      context.beginTransparencyLayer(auxiliaryInfo: nil)
      image.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
      color.setFill()
      rect.fill(using: .sourceIn)
      context.endTransparencyLayer()
    }
    let paragraph = NSMutableParagraphStyle()
    paragraph.lineBreakMode = .byTruncatingTail
    text.draw(in: NSRect(x: left + iconSpace, y: bounds.midY - ceil(size.height) / 2,
      width: textWidth, height: ceil(size.height)), withAttributes: [
        .font: font, .foregroundColor: color, .paragraphStyle: paragraph
      ])
  }

  // Muted 16x16 keycap matching the WebView `.alt-tab-hint`. It never uses the
  // selection accent so a selected tab shows the same hint as an unselected one.
  @MainActor
  static func shortcutHintColors(dark: Bool, increasedContrast: Bool)
    -> (text: NSColor, surface: NSColor, border: NSColor) {
    dark
      ? (PanelStyle.rgb(0xdde2eb, increasedContrast ? 0.95 : 0.72),
        PanelStyle.rgb(0x222730, increasedContrast ? 0.85 : 0.44),
        NSColor.white.withAlphaComponent(increasedContrast ? 0.55 : 0.16))
      : (PanelStyle.rgb(0x2c3431, increasedContrast ? 0.92 : 0.62),
        NSColor.white.withAlphaComponent(increasedContrast ? 0.92 : 0.56),
        PanelStyle.rgb(0x282d2b, increasedContrast ? 0.5 : 0.12))
  }

  @MainActor
  static func drawShortcutHint(_ hint: String, centeredAt center: NSPoint, scale: CGFloat,
    dark: Bool, increasedContrast: Bool) {
    let colors = shortcutHintColors(dark: dark, increasedContrast: increasedContrast)
    let side = 16 * scale
    let rect = NSRect(x: center.x - side / 2, y: center.y - side / 2, width: side, height: side)
    let path = NSBezierPath(roundedRect: rect.insetBy(dx: 0.5 * scale, dy: 0.5 * scale),
      xRadius: 4 * scale, yRadius: 4 * scale)
    colors.surface.setFill()
    path.fill()
    colors.border.setStroke()
    path.lineWidth = scale
    path.stroke()
    let attributes: [NSAttributedString.Key: Any] = [
      .font: NSFont.systemFont(ofSize: 10.5 * scale, weight: .regular),
      .foregroundColor: colors.text,
    ]
    let text = hint as NSString
    let size = text.size(withAttributes: attributes)
    text.draw(at: NSPoint(x: center.x - size.width / 2, y: center.y - size.height / 2),
      withAttributes: attributes)
  }
}

@MainActor
final class PanelTabDividerView: NSView {
  var increasedContrast = NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast {
    didSet { if oldValue != increasedContrast { needsDisplay = true } }
  }
  override var acceptsFirstResponder: Bool { false }
  override var canBecomeKeyView: Bool { false }
  override func hitTest(_ point: NSPoint) -> NSView? { nil }
  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    needsDisplay = true
  }
  override func draw(_ dirtyRect: NSRect) {
    let dark = PanelStyle.dark(self)
    let alpha: CGFloat = increasedContrast ? 0.45 : (dark ? 0.18 : 0.14)
    (dark ? NSColor.white : NSColor.black).withAlphaComponent(alpha).setFill()
    bounds.fill()
  }
}

@MainActor
final class PanelTabUnderline: CALayer {
  static let motionKey = "tab-selection"
  static let duration: CFTimeInterval = 0.32

  static func horizontalFrame(from start: CGRect, to end: CGRect, progress: CGFloat) -> CGRect {
    func ease(_ t: CGFloat) -> CGFloat { 1 - pow(1 - min(1, max(0, t)), 3) }
    let front = ease(progress / 0.66)
    let back = ease((progress - 0.18) / 0.82)
    let rightward = end.midX >= start.midX
    let left = start.minX + (end.minX - start.minX) * (rightward ? back : front)
    let right = start.maxX + (end.maxX - start.maxX) * (rightward ? front : back)
    return CGRect(x: left, y: end.minY, width: right - left, height: end.height)
  }

  func place(under tab: NSRect, in view: NSView, scale: CGFloat, animated: Bool,
    reducedMotion: Bool = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion) {
    let height = 3 * scale
    let y = view.isFlipped ? view.bounds.maxY - height : view.bounds.minY
    let target = NSRect(x: tab.minX + 10 * scale, y: y, width: tab.width - 20 * scale, height: height)
    let start = presentation()?.frame ?? frame
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    backgroundColor = PanelStyle.accent(view).cgColor
    cornerRadius = height / 2
    removeAnimation(forKey: Self.motionKey)
    frame = target
    CATransaction.commit()
    guard animated, !reducedMotion, !start.isEmpty, start != target else { return }
    let frames = (0...20).map { Self.horizontalFrame(from: start, to: target, progress: CGFloat($0) / 20) }
    let position = CAKeyframeAnimation(keyPath: "position.x")
    position.values = frames.map(\.midX)
    let width = CAKeyframeAnimation(keyPath: "bounds.size.width")
    width.values = frames.map(\.width)
    for motion in [position, width] { motion.duration = Self.duration }
    let motion = CAAnimationGroup()
    motion.animations = [position, width]
    motion.duration = Self.duration
    add(motion, forKey: Self.motionKey)
  }
}

#if VPASTE_LIQUID_GLASS_SDK
  @MainActor
  private final class PanelTabGlassSelection: NSView {
    override init(frame: NSRect) {
      super.init(frame: frame)
      wantsLayer = true
      updateFill()
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }
    override func viewDidChangeEffectiveAppearance() {
      super.viewDidChangeEffectiveAppearance()
      updateFill()
    }
    private func updateFill() {
      layer?.backgroundColor = (PanelStyle.dark(self) ? NSColor.white.withAlphaComponent(0.22)
        : NSColor.black.withAlphaComponent(0.10)).cgColor
    }
  }
#endif

// History query label per tab: All, Favorites, then the user's dynamic tabs.
enum PanelFilterQuery {
  static let fixed = 2
  static func count(tabs: [PanelTab]) -> Int { fixed + tabs.count }
  static func index(id: String, tabs: [PanelTab]) -> Int? {
    tabs.firstIndex { $0.id == id }.map { fixed + $0 }
  }
  static func label(index: Int, tabs: [PanelTab]) -> String? {
    guard index >= 0, index < count(tabs: tabs) else { return nil }
    return index == 0 ? "" : index == 1 ? "__favorite" : tabs[index - fixed].label
  }
}

@available(macOS 12.0, *)
@MainActor
final class PanelToolbarState: ObservableObject {
  @Published var selected = 0
  @Published private(set) var draggingTabID = ""
  var cancelTabDrag: ((Bool) -> Void)?
  var releaseTabDrag: (() -> Void)?
  @Published var infoVisible = false
  @Published var historyUndoAvailable = false
  @Published var historyUndoEnabled = true
  @Published var updateAction: PanelUpdateAction?
  @Published var updateEnabled = true
  @Published var queueActive = false
  @Published var shortcutHintsVisible = false
  @Published private(set) var navigationLocked = false
  @Published private(set) var searchOpen = false
  let scale: CGFloat
  let searchCapsule: PanelSearchCapsule
  var search: NSSearchField { searchCapsule.search }
  @Published private(set) var searchGlass = false
  @Published private(set) var displayOptions = PanelDisplayOptions.system
  let developer: PanelDeveloperTools
  let liquidGlass: Bool
  @Published private(set) var choices: [PanelFilterChoice]
  private let fixedChoices: [PanelFilterChoice]
  private(set) var closed = false
  var onFilter: ((Int) -> Void)?
  var onAddTab: (() -> Void)?
  var onTabContextMenu: ((String, NSPoint) -> Void)?
  var onTabReorder: PanelTabMoveHandler?
  var onTabDragging: ((Bool) -> Void)?
  var onRefresh: (() -> Void)?
  var onClose: (() -> Void)?
  var onUndoHistory: (() -> Void)?
  var onPasteQueue: (() -> Void)?
  var onPasteQueuePress: ((Bool) -> Void)?
  var onSettings: (() -> Void)?
  var onUpdate: ((PanelUpdateAction) -> Void)?
  var onDiagnostics: (() -> Void)?
  var onDeveloper: ((String) -> Void)?

  init(scale: CGFloat, search: NSSearchField, developerTools: Bool = true,
    compatibilityMaterial: Bool = false) {
    self.scale = scale
    searchCapsule = PanelSearchCapsule(search: search, scale: scale)
    liquidGlass = PanelToolbarMaterial.liquidGlass && !compatibilityMaterial
    developer = PanelDeveloperTools(scale: scale, enabled: developerTools,
      compatibilityMaterial: compatibilityMaterial)
    fixedChoices = [
      ("All", "", "square.grid.3x3.fill"), ("Favorites", "", "star"),
    ].map { PanelFilterChoice(title: PanelLanguage.text($0.0), emoji: $0.1, symbol: $0.2) }
    choices = fixedChoices
    developer.onAction = { [weak self] action in
      guard let self, !self.closed else { return }
      switch action {
      case "refresh": self.onRefresh?()
      case "diagnostics": self.onDiagnostics?()
      default: self.onDeveloper?(action)
      }
    }
    search.isHidden = true
    setSearchMaterial(.system, liquidGlass: liquidGlass)
  }
  var interactive: Bool { !closed && !navigationLocked && draggingTabID.isEmpty }
  func dragging(_ id: String?) {
    guard !closed else { return }
    let next = id ?? ""
    guard draggingTabID != next else { return }
    draggingTabID = next
    onTabDragging?(id != nil)
  }
  func cancelInteraction() { cancelTabDrag?(false); dragging(nil) }
  func setNavigationLocked(_ locked: Bool) {
    guard navigationLocked != locked else { return }
    navigationLocked = locked
    search.isEnabled = !locked
    if locked { cancelInteraction() }
  }
  func select(_ index: Int) {
    guard !closed, choices.indices.contains(index) else { return }
    if selected != index { selected = index }
  }
  func addTab() { if interactive { onAddTab?() } }
  func setTabs(_ tabs: [PanelTab]) {
    let id = choices.indices.contains(selected) ? choices[selected].id : ""
    let next = fixedChoices + tabs.map {
      PanelFilterChoice(title: $0.name, emoji: "", symbol: "", record: $0.record, id: $0.id)
    }
    cancelTabDrag?(next != choices)
    dragging(nil)
    choices = next
    if !id.isEmpty { selected = choices.firstIndex { $0.id == id } ?? 0 }
    else if !choices.indices.contains(selected) { selected = 0 }
  }
  func contextMenu(id: String, at point: NSPoint) {
    guard interactive, !id.isEmpty, choices.contains(where: { $0.id == id }) else { return }
    onTabContextMenu?(id, point)
  }
  func choose(_ index: Int) {
    guard interactive, choices.indices.contains(index) else { return }
    select(index)
    onFilter?(index)
  }
  func beginSearch() {
    guard !closed, !navigationLocked else { return }
    if !searchOpen { searchOpen = true }
    search.isHidden = false
  }
  func endEmptySearch() {
    guard searchOpen, (search.currentEditor()?.string ?? search.stringValue).isEmpty else { return }
    searchOpen = false
    search.isHidden = true
  }
  func setSearchMaterial(_ options: PanelDisplayOptions, liquidGlass: Bool) {
    if displayOptions != options { displayOptions = options }
    let glass = liquidGlass && !options.reducedTransparency
    if searchGlass != glass { searchGlass = glass }
    searchCapsule.setMaterial(options, glass: glass)
  }
  func close() {
    guard !closed else { return }
    closed = true
    releaseTabDrag?()
    releaseTabDrag = nil
    cancelTabDrag = nil
    developer.releaseContent()
    draggingTabID = ""
    onFilter = nil
    onAddTab = nil
    onTabContextMenu = nil
    onTabReorder = nil
    onTabDragging = nil
    onRefresh = nil
    onClose = nil
    onUndoHistory = nil
    onPasteQueue = nil
    onPasteQueuePress = nil
    onSettings = nil
    onUpdate = nil
    onDiagnostics = nil
    onDeveloper = nil
    searchOpen = false
    search.isHidden = true
  }
}

// Toolbar buttons use pointer actions and explicit window shortcuts. Keep both
// hosting and filter surfaces out of AppKit's key-view loop; the embedded NSSearchField
// remains independently focusable for text input.
@available(macOS 12.0, *)
@MainActor
class PanelToolbarHostingView<Content: View>: NSHostingView<Content> {
  override var acceptsFirstResponder: Bool { false }
  override var canBecomeKeyView: Bool { false }
  override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}

@available(macOS 12.0, *)
@MainActor
final class PanelSwiftUIToolbarHost: PanelToolbarHostingView<PanelToolbarView>, PanelToolbarContent {
  private let state: PanelToolbarState
  private var focusRequest = 0
  init(scale: CGFloat, search: NSSearchField, developerTools: Bool = true,
    compatibilityMaterial: Bool = false) {
    state = PanelToolbarState(scale: scale, search: search,
      developerTools: developerTools, compatibilityMaterial: compatibilityMaterial)
    super.init(rootView: PanelToolbarView(state: state, tools: state.developer))
    rootView.onSearch = { [weak self] in self?.beginSearch() }
  }
  required init(rootView: PanelToolbarView) { fatalError("Use the configured initializer") }
  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
  var onFilter: ((Int) -> Void)? { get { state.onFilter } set { state.onFilter = newValue } }
  var onAddTab: (() -> Void)? { get { state.onAddTab } set { state.onAddTab = newValue } }
  var onTabContextMenu: ((String, NSPoint) -> Void)? {
    get { state.onTabContextMenu } set { state.onTabContextMenu = newValue }
  }
  var onTabReorder: PanelTabMoveHandler? {
    get { state.onTabReorder } set { state.onTabReorder = newValue }
  }
  var onTabDragging: ((Bool) -> Void)? { get { state.onTabDragging } set { state.onTabDragging = newValue } }
  var onUndoHistory: (() -> Void)? { get { state.onUndoHistory } set { state.onUndoHistory = newValue } }
  var onRefresh: (() -> Void)? { get { state.onRefresh } set { state.onRefresh = newValue } }
  var onClose: (() -> Void)? { get { state.onClose } set { state.onClose = newValue } }
  var onPasteQueue: (() -> Void)? { get { state.onPasteQueue } set { state.onPasteQueue = newValue } }
  var onPasteQueuePress: ((Bool) -> Void)? {
    get { state.onPasteQueuePress }
    set { state.onPasteQueuePress = newValue }
  }
  var onSettings: (() -> Void)? { get { state.onSettings } set { state.onSettings = newValue } }
  var onUpdate: ((PanelUpdateAction) -> Void)? { get { state.onUpdate } set { state.onUpdate = newValue } }
  var onDiagnostics: (() -> Void)? { get { state.onDiagnostics } set { state.onDiagnostics = newValue } }
  var onDeveloper: ((String) -> Void)? { get { state.onDeveloper } set { state.onDeveloper = newValue } }
  func showSearch() { state.beginSearch() }
  func beginSearch() {
    showSearch()
    focusRequest &+= 1
    let request = focusRequest
    DispatchQueue.main.async { [weak self] in
      guard let self, !self.state.closed, !self.state.navigationLocked,
        self.state.searchOpen, self.focusRequest == request else { return }
      self.layoutSubtreeIfNeeded()
      if let window = self.window, self.state.search.currentEditor() !== window.firstResponder {
        window.makeFirstResponder(self.state.search)
        (self.state.search as? PanelSearchField)?.layoutFieldEditor()
      }
    }
  }
  func endEmptySearch() { state.endEmptySearch() }
  func setSearchMaterial(_ options: PanelDisplayOptions, liquidGlass: Bool) {
    state.setSearchMaterial(options, liquidGlass: liquidGlass)
  }
  func setSelection(_ index: Int) {
    state.select(index)
  }
  func setInfoVisible(_ visible: Bool) { state.infoVisible = visible }
  func setHistoryUndoAvailable(_ available: Bool, enabled: Bool = true) {
    state.historyUndoAvailable = available
    state.historyUndoEnabled = available && enabled
  }
  func setQueueActive(_ active: Bool) { state.queueActive = active }
  func setShortcutHintsVisible(_ visible: Bool) {
    if state.shortcutHintsVisible != visible { state.shortcutHintsVisible = visible }
  }
  func setUpdateAction(_ action: PanelUpdateAction?, enabled: Bool) {
    if state.updateAction != action { state.updateAction = action }
    if state.updateEnabled != enabled { state.updateEnabled = enabled }
  }
  func setNavigationLocked(_ locked: Bool) { state.setNavigationLocked(locked) }
  func cancelInteraction() { state.cancelInteraction() }
  func setTabs(_ tabs: [PanelTab]) { state.setTabs(tabs) }
  func releaseContent() {
    focusRequest &+= 1
    rootView.onSearch = nil
    state.close()
  }
}

@available(macOS 12.0, *)
@MainActor
struct PanelToolbarView: View {
  @ObservedObject var state: PanelToolbarState
  @ObservedObject var tools: PanelDeveloperTools
  @State private var filterContentWidth: CGFloat?
  @Environment(\.colorScheme) private var scheme
  @Environment(\.accessibilityReduceMotion) private var reducedMotion
  var onSearch: (() -> Void)?
  private var dark: Bool { scheme == .dark }
  var body: some View { toolbar }
  private var toolbar: some View {
    GeometryReader { geometry in
      PanelSearchExpansion(progress: state.searchOpen ? 1 : 0) { progress in
        row(size: geometry.size, progress: progress)
      }
      .animation(reducedMotion || NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        ? nil : .spring(response: 0.24, dampingFraction: 0.88), value: state.searchOpen)
    }
  }
  private func row(size: CGSize, progress: CGFloat) -> some View {
    let s = state.scale
    let button = 28 * s
    let pad = 28 * s
    let gap = 8 * s
    let developerWidth = tools.width(toolbarWidth: size.width, searching: state.searchOpen)
    let updateX = size.width - pad - button / 2
    let updateWidth = state.updateAction == nil ? 0 : button + gap
    let settingsX = updateX - updateWidth
    let queueX = settingsX - button - gap
    let undoX = queueX - button - gap
    let undoWidth = state.historyUndoAvailable ? button + gap : 0
    let developerX = queueX - undoWidth - button / 2 - gap - developerWidth / 2
    let fieldWidth = min(276 * s, max(100 * s,
      size.width - 2 * pad - developerWidth - undoWidth - updateWidth - 3 * button - 4 * gap - 68 * s))
    let searchWidth = button + (fieldWidth - button) * progress
    let left = pad + searchWidth + 15 * s
    let tabsWidth = max(50 * s, developerX - developerWidth / 2 - left - 10 * s)
    let viewportWidth = min(filterContentWidth ?? .greatestFiniteMagnitude, max(6 * s, tabsWidth - 44 * s))
    let searchOpacity = min(1, max(0, Double(progress)))
    return ZStack(alignment: .topLeading) {
      if progress < 0.99 {
        icon("magnifyingglass", PanelLanguage.text("Search (⌘F)")) { onSearch?() }
          .disabled(state.navigationLocked)
          .opacity(max(0, 1 - searchOpacity * 2))
          .allowsHitTesting(!state.searchOpen && progress <= 0.01)
          .accessibilityHidden(state.searchOpen || progress > 0.01)
          .position(x: pad + button / 2, y: size.height / 2)
          .transition(.identity)
      }
      PanelNativeSearch(capsule: state.searchCapsule, fieldWidth: fieldWidth)
        .background {
          #if VPASTE_LIQUID_GLASS_SDK
            if #available(macOS 26.0, *), state.searchGlass {
              Color.clear.glassEffect(.regular, in: Capsule()).transition(.identity)
            }
          #endif
        }
        .frame(width: searchWidth, height: 30 * s)
        .opacity(searchOpacity)
        .allowsHitTesting(state.searchOpen && !state.navigationLocked)
        .accessibilityHidden(!state.searchOpen)
        .position(x: pad + searchWidth / 2, y: size.height / 2)
      PanelFilterViewport(state: state, width: viewportWidth, height: size.height,
        contentWidth: $filterContentWidth)
        .disabled(state.navigationLocked)
        .allowsHitTesting(!state.navigationLocked)
        .frame(width: viewportWidth, height: size.height)
        .position(x: left + viewportWidth / 2, y: size.height / 2)
      icon("plus", PanelLanguage.text("Add tab"), systemGlass: true) { state.addTab() }
        .disabled(!state.interactive)
        .position(x: left + viewportWidth + 22 * s, y: size.height / 2)
      if tools.enabled {
        PanelDeveloperToolsView(tools: tools, infoVisible: state.infoVisible,
          increasedContrast: state.displayOptions.increasedContrast)
          .frame(width: developerWidth, height: 32 * s)
          .position(x: developerX, y: size.height / 2)
      }
      if state.historyUndoAvailable {
        icon("arrow.uturn.backward", PanelLanguage.text("Undo history deletion")) {
          state.onUndoHistory?()
        }
        .disabled(!state.historyUndoEnabled || state.navigationLocked)
        .position(x: undoX, y: size.height / 2)
      }
      icon(PanelToolbarIcon.queueSymbol(active: state.queueActive), state.queueActive
        ? PanelLanguage.text("Close paste queue")
        : PanelLanguage.text("Open paste queue"), active: state.queueActive,
        onPress: { state.onPasteQueuePress?($0) }) { state.onPasteQueue?() }
        .position(x: queueX, y: size.height / 2)
      icon("gearshape", PanelLanguage.text("Settings")) { state.onSettings?() }
        .position(x: settingsX, y: size.height / 2)
      if let update = state.updateAction {
        icon(PanelToolbarIcon.updateSymbol, update.title, active: true) {
          state.onUpdate?(update)
        }
        .disabled(!state.updateEnabled || state.navigationLocked)
        .position(x: updateX, y: size.height / 2)
      }
    }
  }
  private func icon(_ symbol: String, _ label: String, active: Bool = false,
    systemGlass: Bool = false, onPress: ((Bool) -> Void)? = nil,
    action: @escaping () -> Void) -> some View {
    PanelSwiftUIIcon(symbol: symbol, label: label, scale: state.scale,
      dark: dark, active: active, liquidGlass: state.liquidGlass, displayOptions: state.displayOptions,
      systemGlass: systemGlass, onPress: onPress, action: action)
  }
}

// Drive both AppKit frames from one interpolated value so the search and tabs
// move together even when SwiftUI gives their native hosts the final geometry.
@available(macOS 12.0, *)
private struct PanelSearchExpansion<Content: View>: View, Animatable {
  var progress: CGFloat
  let content: (CGFloat) -> Content
  var animatableData: CGFloat {
    get { progress }
    set { progress = newValue }
  }
  var body: some View { content(progress).transaction { $0.animation = nil } }
}

@available(macOS 12.0, *)
@MainActor
private struct PanelButtonCursor: NSViewRepresentable {
  @Environment(\.isEnabled) private var isEnabled
  func makeNSView(context: Context) -> PanelCursorRegion { PanelCursorRegion(cursor: .pointingHand) }
  func updateNSView(_ view: PanelCursorRegion, context: Context) { view.isEnabled = isEnabled }
  static func dismantleNSView(_ view: PanelCursorRegion, coordinator: ()) { view.isEnabled = false }
}

@available(macOS 12.0, *)
@MainActor
private struct PanelSwiftUIIcon: View {
  let symbol: String
  let label: String
  let scale: CGFloat
  let dark: Bool
  let active: Bool
  let liquidGlass: Bool
  let displayOptions: PanelDisplayOptions
  let systemGlass: Bool
  let onPress: ((Bool) -> Void)?
  let action: () -> Void
  @State private var activation = 0
  @Environment(\.accessibilityReduceMotion) private var accessibilityReduceMotion

  private var reducedMotion: Bool {
    accessibilityReduceMotion || NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
  }
  private var isUndo: Bool { symbol == "arrow.uturn.backward" }

  @ViewBuilder private var icon: some View {
    let image = Image(systemName: symbol).font(.system(size: PanelToolbarIcon.pointSize(scale), weight: .medium))
    if #available(macOS 15.0, *), symbol == "gearshape" {
      image.symbolEffect(.rotate.byLayer, value: activation)
        .symbolEffectsRemoved(reducedMotion)
    } else if #available(macOS 14.0, *), isUndo {
      image.symbolEffect(.bounce, value: activation)
        .symbolEffectsRemoved(reducedMotion)
        .task {
          await Task.yield()
          if !Task.isCancelled && !reducedMotion { activation &+= 1 }
        }
    } else if #available(macOS 14.0, *), onPress != nil {
      image.contentTransition(reducedMotion ? .identity : .symbolEffect(.replace))
        .animation(reducedMotion ? nil : .default, value: symbol)
    } else {
      image
    }
  }

  private var button: some View {
    Button {
      if !reducedMotion && (isUndo || symbol == "gearshape") { activation &+= 1 }
      action()
    } label: {
      icon
    }
  }

  var body: some View {
    Group {
      #if VPASTE_LIQUID_GLASS_SDK
        if #available(macOS 26.0, *), liquidGlass, systemGlass, !displayOptions.reducedTransparency {
          Button(action: action) {
            icon.frame(width: 28 * scale, height: 28 * scale)
              .contentShape(Circle())
          }
          .buttonStyle(.glass)
          .buttonBorderShape(.circle)
          .overlay {
            if displayOptions.increasedContrast {
              Circle().strokeBorder(Color.primary.opacity(0.70), lineWidth: 1)
                .allowsHitTesting(false).accessibilityHidden(true)
            }
          }
          .background(PanelButtonCursor().accessibilityHidden(true))
        } else { styledButton }
      #else
        styledButton
      #endif
    }
    .focusable(false)
    .help(label)
    .accessibilityLabel(Text(label))
  }

  private var styledButton: some View {
    button.buttonStyle(PanelIconStyle(scale: scale, dark: dark, active: active,
      liquidGlass: liquidGlass, displayOptions: displayOptions, reducedMotion: reducedMotion, onPress: onPress))
  }
}

@available(macOS 12.0, *)
private struct PanelIconStyle: ButtonStyle {
  let scale: CGFloat
  let dark: Bool
  let active: Bool
  let liquidGlass: Bool
  let displayOptions: PanelDisplayOptions
  let reducedMotion: Bool
  let onPress: ((Bool) -> Void)?
  @State private var hovering = false
  @Environment(\.isEnabled) private var isEnabled

  private func iconScale(pressed: Bool) -> CGFloat {
    guard !reducedMotion, isEnabled else { return 1 }
    if pressed && !liquidGlass { return 0.92 }
    if #available(macOS 14.0, *) { return 1 }
    return hovering ? 1.06 : 1
  }
  func makeBody(configuration: Configuration) -> some View {
    let accent = Color(PanelToolbarIcon.accent(dark: dark))
    let color = displayOptions.increasedContrast ? Color.primary
      : Color(PanelStyle.rgb(dark ? 0xdde2eb : 0x2a3230, dark ? 0.68 : 0.62))
    let hover = isEnabled && hovering && !liquidGlass
    let fill = active ? accent.opacity(0.16)
      : Color(PanelToolbarIcon.hover(dark: dark)).opacity(hover ? 1 : 0)
    let motion = reducedMotion ? nil : Animation.easeOut(duration: PanelToolbarIcon.hoverDuration)
    return configuration.label
      .foregroundColor(active ? accent : color)
      .opacity(isEnabled ? 1 : 0.42)
      .scaleEffect(iconScale(pressed: configuration.isPressed))
      .animation(motion, value: configuration.isPressed)
      .animation(motion, value: hovering)
      .frame(width: 28 * scale, height: 28 * scale)
      .contentShape(Circle())
      .background(Circle().fill(fill).animation(motion, value: hover).allowsHitTesting(false))
      .modifier(PanelToolbarGlass(interactive: isEnabled, enabled: liquidGlass,
        options: displayOptions, reducedMotion: reducedMotion))
      .background(PanelButtonCursor().accessibilityHidden(true))
      .onHover { hovering = isEnabled && $0 }
      .onChange(of: configuration.isPressed) { onPress?($0) }
      .onDisappear { onPress?(false) }
  }
}

@available(macOS 12.0, *)
private struct PanelNativeSearch: NSViewRepresentable {
  let capsule: PanelSearchCapsule
  let fieldWidth: CGFloat
  func makeNSView(context: Context) -> PanelSearchCapsule { capsule }
  func updateNSView(_ view: PanelSearchCapsule, context: Context) { view.setFieldWidth(fieldWidth) }
}

// The buttons leave rendering and pointer feedback to AppKit.
@available(macOS 12.0, *)
@MainActor
final class PanelFilterButton: PanelPointerButton {
  var onContextMenu: ((NSPoint) -> Void)?
  var choice: PanelFilterChoice?
  var usesGlass = false
  var shortcutHint: String? {
    didSet { if shortcutHint != oldValue { needsDisplay = true } }
  }
  var increasedContrast = false {
    didSet { if increasedContrast != oldValue { needsDisplay = true } }
  }
  private var hovering = false
  private var tracking: NSTrackingArea?

  override func updateTrackingAreas() {
    super.updateTrackingAreas()
    if let tracking { removeTrackingArea(tracking) }
    let rect = visibleRect
    guard !rect.isNull, !rect.isEmpty else { tracking = nil; hovering = false; return }
    let area = NSTrackingArea(rect: rect, options: [.mouseEnteredAndExited, .activeInKeyWindow], owner: self)
    addTrackingArea(area)
    tracking = area
  }
  override func mouseEntered(with event: NSEvent) { hovering = true; needsDisplay = true }
  override func mouseExited(with event: NSEvent) { hovering = false; needsDisplay = true }
  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    needsDisplay = true
  }
  override func draw(_ dirtyRect: NSRect) {
    choice?.drawLabel(in: self, scale: 1, selected: state == .on,
      hovering: isEnabled && hovering, glass: usesGlass, image: image,
      shortcutHint: shortcutHint, increasedContrast: increasedContrast)
  }
  override var acceptsFirstResponder: Bool { false }
  override var canBecomeKeyView: Bool { false }
  override var visibleRect: NSRect {
    let visible = bounds.intersection(super.visibleRect)
    guard !visible.isNull else { return .zero }
    guard let scroll = enclosingScrollView, let document = scroll.documentView else { return visible }
    let rect = visible.intersection(convert(scroll.documentVisibleRect, from: document))
    return rect.isNull ? .zero : rect
  }
  override func rightMouseDown(with event: NSEvent) {
    if isEnabled { onContextMenu?(NSEvent.mouseLocation) }
  }
  override func mouseDown(with event: NSEvent) {
    if event.modifierFlags.contains(.control) { rightMouseDown(with: event) }
    else { super.mouseDown(with: event) }
  }
  func releaseContent() {
    isEnabled = false
    target = nil
    action = nil
    onContextMenu = nil
  }
}

@available(macOS 12.0, *)
@MainActor
final class PanelFilterControl: NSView {
  private weak var state: PanelToolbarState?
  private var choices: [PanelFilterChoice] = []
  private(set) var buttons: [PanelFilterButton] = []
  let underline = PanelTabUnderline()
  private(set) var glassSelection: NSView?
  private(set) var tabDivider: PanelTabDividerView?
  private(set) var dynamicScroll: PanelTabScroll?
  private(set) var dynamicSurface: PanelTabDragSurface?
  private weak var underlineHost: NSView?
  private var dynamicStartX: CGFloat = 0
  private var dynamicContentWidth: CGFloat = 0
  private(set) var naturalWidth: CGFloat = 0
  private var viewportLogicalWidth: CGFloat?
  private var indicatedIndex: Int?
  private var indicatorSuppressed = false
  private var revealRequest = 0
  override var acceptsFirstResponder: Bool { false }
  override var canBecomeKeyView: Bool { false }
  override var isFlipped: Bool { true }

  init(state: PanelToolbarState) {
    self.state = state
    super.init(frame: .zero)
    setAccessibilityElement(true)
    setAccessibilityRole(.radioGroup)
    setAccessibilityLabel(PanelLanguage.text("History filters"))
    update()
  }
  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

  func setViewportWidth(_ logicalWidth: CGFloat) {
    guard let state, !state.closed, !state.liquidGlass else { return }
    let clamped = max(0, logicalWidth)
    if viewportLogicalWidth != clamped {
      viewportLogicalWidth = clamped
      applyNonGlassViewport(scale: state.scale)
    }
  }

  private func applyNonGlassViewport(scale: CGFloat) {
    let width = viewportLogicalWidth ?? naturalWidth
    let size = NSSize(width: width, height: PanelStyle.headerHeight)
    setFrameSize(NSSize(width: size.width * scale, height: size.height * scale))
    setBoundsSize(size)
    if let dynamicScroll, let dynamicSurface {
      let scrollWidth = max(0, width - dynamicStartX)
      dynamicScroll.frame = NSRect(x: dynamicStartX, y: 0, width: scrollWidth, height: PanelStyle.headerHeight)
      dynamicSurface.setFrameSize(NSSize(width: max(scrollWidth, dynamicContentWidth), height: PanelStyle.headerHeight))
      dynamicScroll.updateFade()
    }
  }

  func update(alignImmediately: Bool = false) {
    guard let state, !state.closed else { return }
    let rebuilt = choices != state.choices
    if rebuilt {
      removeTabs()
      choices = state.choices
      naturalWidth = buildTabs(state: state)
      if state.liquidGlass {
        let size = NSSize(width: naturalWidth, height: PanelStyle.headerHeight)
        setFrameSize(NSSize(width: size.width * state.scale, height: size.height * state.scale))
        setBoundsSize(size)
      } else {
        applyNonGlassViewport(scale: state.scale)
      }
    }
    tabDivider?.increasedContrast = state.displayOptions.increasedContrast
    dynamicSurface?.interactionEnabled = !state.navigationLocked && !state.closed
    for (index, button) in buttons.enumerated() {
      let selected = index == state.selected
      let next: NSControl.StateValue = selected ? .on : .off
      if rebuilt || button.state != next || (indicatedIndex != state.selected && index == state.selected) {
        button.image = choices[index].icon(scale: 1, selected: selected)
        button.state = next
        button.needsDisplay = true
      }
      button.isEnabled = !state.navigationLocked
      button.shortcutHint = state.shortcutHintsVisible ? choices[index].shortcutHint : nil
      button.increasedContrast = state.displayOptions.increasedContrast
    }
    let suppressed = !state.draggingTabID.isEmpty
    if rebuilt || alignImmediately || indicatedIndex != state.selected || indicatorSuppressed != suppressed {
      let animated = !rebuilt && !alignImmediately && indicatedIndex != state.selected
        && !indicatorSuppressed && !suppressed && window?.isVisible == true
      indicatedIndex = state.selected
      indicatorSuppressed = suppressed
      updateIndicator(animated: animated)
    }
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    if let state, !state.liquidGlass { underline.backgroundColor = PanelStyle.accent(self).cgColor }
  }

  private func reparentUnderline(to targetView: NSView) {
    guard underlineHost !== targetView else { return }
    let previous = underline.presentation()?.frame ?? underline.frame
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    if let oldHost = underlineHost, !previous.isEmpty {
      underline.frame = targetView.convert(previous, from: oldHost)
    }
    underline.removeFromSuperlayer()
    targetView.wantsLayer = true
    targetView.layer?.addSublayer(underline)
    CATransaction.commit()
    underlineHost = targetView
  }

  private func updateIndicator(animated: Bool) {
    guard let index = indicatedIndex, buttons.indices.contains(index) else { return }
    let button = buttons[index]
    if let indicator = glassSelection {
      indicator.isHidden = indicatorSuppressed
      let target = button.frame.insetBy(dx: 2, dy: 2)
      if animated && !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
        NSAnimationContext.runAnimationGroup { context in
          context.duration = 0.26
          context.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
          indicator.animator().frame = target
        }
      } else {
        indicator.layer?.removeAllAnimations()
        indicator.frame = target
      }
    } else {
      let targetView: NSView = (index >= PanelFilterQuery.fixed ? dynamicSurface : nil) ?? self
      reparentUnderline(to: targetView)
      let targetFrame = targetView.convert(button.bounds, from: button)
      underline.isHidden = indicatorSuppressed
      underline.place(under: targetFrame, in: targetView, scale: 1, animated: animated)
    }
  }

  private func buildTabs(state: PanelToolbarState) -> CGFloat {
    buttons = choices.enumerated().map { index, choice in
      let button = PanelFilterButton(frame: .zero)
      button.title = choice.label
      button.toolTip = choice.title
      button.controlSize = .large
      button.choice = choice
      button.usesGlass = state.liquidGlass
      button.image = choice.icon(scale: 1, selected: index == state.selected)
      button.imagePosition = choice.isFixed ? .imageLeading : .noImage
      button.isBordered = state.liquidGlass
      #if VPASTE_LIQUID_GLASS_SDK
        if state.liquidGlass, #available(macOS 26.0, *) {
          // Accessory buttons leave unselected tabs flat without the system segment dividers.
          button.bezelStyle = .accessoryBar
          button.borderShape = .capsule
          button.showsBorderOnlyWhileMouseInside = true
          button.tintProminence = .none
        }
      #endif
      button.setButtonType(.pushOnPushOff)
      button.refusesFirstResponder = true
      button.focusRingType = .none
      button.tag = index
      button.target = self
      button.action = #selector(chooseFilter(_:))
      button.cell?.setAccessibilityRole(.radioButton)
      button.cell?.setAccessibilityLabel(choice.title)
      if !choice.isFixed {
        button.onContextMenu = { [weak state] point in state?.contextMenu(id: choice.id, at: point) }
      }
      if state.liquidGlass {
        button.sizeToFit()
      } else {
        button.setFrameSize(NSSize(width: choice.width(scale: 1, selected: true), height: PanelStyle.headerHeight))
      }
      return button
    }
    let usesGlass = state.liquidGlass
    let hasDynamic = buttons.count > PanelFilterQuery.fixed
    if usesGlass {
      let row = NSView()
      let height = buttons.map(\.frame.height).max() ?? 0
      let inset: CGFloat = 3
      var x = inset
      for (index, button) in buttons.enumerated() {
        if hasDynamic && index == PanelFilterQuery.fixed {
          // macOS 26 Liquid Glass 单胶囊内插入 1×16 细竖分割线，避免胶囊套胶囊。
          let divider = PanelTabDividerView(frame: NSRect(
            x: x + 6, y: (height - 16) / 2, width: 1, height: 16))
          divider.increasedContrast = state.displayOptions.increasedContrast
          divider.setAccessibilityElement(false)
          row.addSubview(divider)
          tabDivider = divider
          x += 13
        }
        button.setFrameOrigin(NSPoint(x: x, y: (height - button.frame.height) / 2))
        row.addSubview(button)
        x = button.frame.maxX
      }
      let width = x + inset
      #if VPASTE_LIQUID_GLASS_SDK
        if #available(macOS 26.0, *) {
          let glass = NSGlassEffectView(frame: NSRect(x: 4, y: (PanelStyle.headerHeight - height) / 2,
            width: width, height: height))
          glass.style = .regular
          glass.cornerRadius = height / 2
          row.frame = glass.bounds
          let indicator = PanelTabGlassSelection(frame: .zero)
          indicator.layer?.cornerRadius = max(0, (height - 4) / 2)
          indicator.setAccessibilityElement(false)
          row.addSubview(indicator, positioned: .below, relativeTo: nil)
          glassSelection = indicator
          glass.contentView = row
          addSubview(glass)
        }
      #endif
      setAccessibilityChildren(NSAccessibility.unignoredChildren(from: buttons))
      return width + 8
    }

    // macOS 11–15 兼容模式方案 1b：固定左侧「全部 / 收藏」+ 1×16 细竖分割线，右侧自定义标签独立横向滚动。
    wantsLayer = true
    let spacing: CGFloat = 8
    let inset: CGFloat = 4
    var x = inset
    let fixedCount = min(PanelFilterQuery.fixed, buttons.count)
    for index in 0..<fixedCount {
      let button = buttons[index]
      button.setFrameOrigin(NSPoint(x: x, y: 0))
      addSubview(button)
      x = button.frame.maxX + spacing
    }
    let fixedEnd = max(inset, x - spacing)
    dynamicStartX = fixedEnd + inset
    dynamicContentWidth = 0
    if hasDynamic {
      let divider = PanelTabDividerView(frame: NSRect(
        x: fixedEnd + spacing, y: (PanelStyle.headerHeight - 16) / 2, width: 1, height: 16))
      divider.increasedContrast = state.displayOptions.increasedContrast
      divider.setAccessibilityElement(false)
      addSubview(divider)
      tabDivider = divider
      dynamicStartX = divider.frame.maxX + spacing

      let surface = PanelTabDragSurface()
      surface.scale = 1
      surface.interactionEnabled = !state.navigationLocked && !state.closed
      surface.tabViews = { [weak self] in self?.draggableTabs ?? [] }
      surface.onMove = { [weak state] source, target, before, finish in
        guard let state, !state.closed, !state.navigationLocked, let move = state.onTabReorder
        else { finish(); return }
        move(source, target, before, finish)
      }
      surface.onDragChanged = { [weak state] id in state?.dragging(id) }
      var dynamicX: CGFloat = 0
      for index in fixedCount..<buttons.count {
        let button = buttons[index]
        button.setFrameOrigin(NSPoint(x: dynamicX, y: 0))
        surface.addSubview(button)
        dynamicX = button.frame.maxX + spacing
      }
      dynamicContentWidth = max(0, dynamicX - spacing) + inset
      surface.frame = NSRect(x: 0, y: 0, width: dynamicContentWidth, height: PanelStyle.headerHeight)

      let scroll = PanelTabScroll(frame: NSRect(
        x: dynamicStartX, y: 0, width: dynamicContentWidth, height: PanelStyle.headerHeight))
      scroll.drawsBackground = false
      scroll.configureFade(scale: 1)
      scroll.documentView = surface
      addSubview(scroll)
      dynamicSurface = surface
      dynamicScroll = scroll
    }
    reparentUnderline(to: self)
    setAccessibilityChildren(NSAccessibility.unignoredChildren(from: buttons))
    return hasDynamic ? (dynamicStartX + dynamicContentWidth) : (fixedEnd + inset)
  }

  var tabFrames: [NSRect] { buttons.map { convert($0.bounds, from: $0) } }
  var draggableTabs: [(id: String, view: NSView)] {
    zip(choices, buttons).compactMap { choice, button in choice.isFixed ? nil : (choice.id, button) }
  }
  func revealSelection() {
    guard let state, !state.closed else { return }
    guard buttons.indices.contains(state.selected) else { return }
    if let dynamicScroll {
      guard state.selected >= PanelFilterQuery.fixed else { return }
      let button = buttons[state.selected]
      if let document = dynamicScroll.documentView {
        let rect = document.convert(button.bounds, from: button)
        document.scrollToVisible(rect.insetBy(dx: -2, dy: 0))
        dynamicScroll.updateFade()
      }
      return
    }
    let frames = tabFrames
    guard frames.indices.contains(state.selected) else { return }
    scrollToVisible(frames[state.selected].insetBy(dx: -2, dy: 0))
  }
  func requestReveal() {
    revealRequest &+= 1
    let request = revealRequest
    DispatchQueue.main.async { [weak self] in
      guard let self, self.revealRequest == request, self.state?.closed == false else { return }
      self.revealSelection()
    }
  }
  override func viewDidMoveToWindow() {
    super.viewDidMoveToWindow()
    if window != nil { requestReveal() }
  }
  @objc private func chooseFilter(_ sender: PanelFilterButton) {
    guard let state, !state.closed, buttons.indices.contains(sender.tag), buttons[sender.tag] === sender else { return }
    state.choose(sender.tag)
    // A selected toggle can turn itself off; the query state remains single-select.
    update()
  }
  func cancelTabDrag(replacingTabs: Bool = false) {
    dynamicSurface?.cancelInteraction(replacingTabs: replacingTabs)
  }
  private func removeTabs() {
    dynamicSurface?.releaseContent()
    dynamicScroll?.documentView = nil
    dynamicSurface = nil
    dynamicScroll = nil
    tabDivider = nil
    buttons.forEach { $0.releaseContent() }
    buttons.removeAll()
    underline.removeFromSuperlayer()
    underlineHost = nil
    glassSelection = nil
    subviews.forEach { $0.removeFromSuperview() }
    setAccessibilityChildren([])
  }
  func releaseContent() {
    revealRequest &+= 1
    removeTabs()
    state = nil
  }
}

@MainActor
final class PanelTabScroll: PanelScroll {
  private let fade = CAGradientLayer()
  private var scale: CGFloat = 1
  private(set) var fadesLeft = false
  private(set) var fadesRight = false

  func configureFade(scale: CGFloat) {
    self.scale = scale
    contentView.clipsToBounds = false
    wantsLayer = true
    fade.startPoint = CGPoint(x: 0, y: 0.5)
    fade.endPoint = CGPoint(x: 1, y: 0.5)
  }

  override func reflectScrolledClipView(_ clipView: NSClipView) {
    super.reflectScrolledClipView(clipView)
    updateFade()
  }

  func updateFade() {
    guard let document = documentView, let layer, bounds.width > 0 else { return }
    let visible = documentVisibleRect
    let tolerance = 1 / (window?.backingScaleFactor ?? 1)
    let left = visible.minX - document.bounds.minX > tolerance
    let right = document.bounds.maxX - visible.maxX > tolerance
    let frame = bounds.insetBy(dx: 0, dy: -bounds.height)
    guard left != fadesLeft || right != fadesRight || frame != fade.frame else { return }
    fadesLeft = left
    fadesRight = right
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    let edge = Double(min(10 * scale / bounds.width, 0.5))
    fade.frame = frame
    fade.colors = [left ? NSColor.clear : .white, .white, .white, right ? .clear : .white].map(\.cgColor)
    fade.locations = [0, NSNumber(value: edge), NSNumber(value: 1 - edge), 1]
    // Keep the layer as a horizontal clip even at the ends, with fully opaque stops when there is no fade.
    if layer.mask !== fade { layer.mask = fade }
    CATransaction.commit()
  }
}

@available(macOS 12.0, *)
@MainActor
private final class PanelFilterHostView: NSView {
  override var acceptsFirstResponder: Bool { false }
  override var canBecomeKeyView: Bool { false }
  override var isFlipped: Bool { true }
}

// Retain the existing wheel mapping and private tab-drag session around the
// native control. This surface does not add another background or indicator.
@available(macOS 12.0, *)
@MainActor
private struct PanelFilterViewport: NSViewRepresentable {
  @ObservedObject var state: PanelToolbarState
  let width: CGFloat
  let height: CGFloat
  @Binding var contentWidth: CGFloat?
  final class Coordinator {
    var control: PanelFilterControl?
    var scroll: PanelTabScroll?
    var surface: PanelTabDragSurface?
    var selection: Int?
    var choices: [PanelFilterChoice] = []
    var width: CGFloat = 0
    var contentWidth: CGFloat = 0
  }
  func makeCoordinator() -> Coordinator { Coordinator() }
  func makeNSView(context: Context) -> PanelFilterHostView {
    let host = PanelFilterHostView()
    let control = PanelFilterControl(state: state)
    context.coordinator.control = control
    if state.liquidGlass {
      let scroll = PanelTabScroll()
      scroll.drawsBackground = false
      scroll.configureFade(scale: state.scale)
      let surface = PanelTabDragSurface()
      surface.scale = state.scale
      surface.addSubview(control)
      surface.tabViews = { [weak control] in control?.draggableTabs ?? [] }
      surface.onMove = { [weak state] source, target, before, finish in
        guard let state, !state.closed, !state.navigationLocked, let move = state.onTabReorder
        else { finish(); return }
        move(source, target, before, finish)
      }
      surface.onDragChanged = { [weak state] id in state?.dragging(id) }
      state.cancelTabDrag = { [weak surface] replacingTabs in
        surface?.cancelInteraction(replacingTabs: replacingTabs)
      }
      state.releaseTabDrag = { [weak surface, weak control] in
        surface?.releaseContent()
        control?.releaseContent()
      }
      context.coordinator.scroll = scroll
      context.coordinator.surface = surface
      scroll.documentView = surface
      host.addSubview(scroll)
    } else {
      state.cancelTabDrag = { [weak control] replacingTabs in
        control?.cancelTabDrag(replacingTabs: replacingTabs)
      }
      state.releaseTabDrag = { [weak control] in
        control?.releaseContent()
      }
      host.addSubview(control)
    }
    return host
  }
  func updateNSView(_ host: PanelFilterHostView, context: Context) {
    guard let control = context.coordinator.control else { return }
    host.setFrameSize(NSSize(width: width, height: height))
    let naturalWidth: CGFloat
    if let scroll = context.coordinator.scroll, let surface = context.coordinator.surface {
      // SwiftUI applies its frame later. Reveal must use the new search viewport.
      scroll.frame = NSRect(x: 0, y: 0, width: width, height: height)
      surface.interactionEnabled = !state.navigationLocked && !state.closed
      control.update(alignImmediately: context.coordinator.width != width)
      naturalWidth = control.frame.width + 4 * state.scale
      surface.setFrameSize(NSSize(width: max(width, naturalWidth), height: height))
      scroll.updateFade()
      control.setFrameOrigin(NSPoint(x: 2 * state.scale, y: (height - control.frame.height) / 2))
    } else {
      let availableLogical = max(0, (width - 4 * state.scale) / max(0.01, state.scale))
      control.setViewportWidth(availableLogical)
      control.update(alignImmediately: context.coordinator.width != width)
      naturalWidth = control.naturalWidth * state.scale + 4 * state.scale
      control.setFrameOrigin(NSPoint(x: 2 * state.scale, y: (height - control.frame.height) / 2))
    }
    if context.coordinator.contentWidth != naturalWidth {
      context.coordinator.contentWidth = naturalWidth
      let coordinator = context.coordinator
      let measuredWidth = $contentWidth
      // Report native fitting size after SwiftUI's update, discarding obsolete or detached measurements.
      DispatchQueue.main.async { [weak coordinator, weak state] in
        guard let coordinator, coordinator.control != nil, coordinator.contentWidth == naturalWidth,
          let state, !state.closed else { return }
        measuredWidth.wrappedValue = naturalWidth
      }
    }
    if context.coordinator.selection != state.selected || context.coordinator.choices != state.choices
      || context.coordinator.width != width {
      context.coordinator.selection = state.selected
      context.coordinator.choices = state.choices
      context.coordinator.width = width
      control.requestReveal()
    }
  }
  static func dismantleNSView(_ host: PanelFilterHostView, coordinator: Coordinator) {
    coordinator.surface?.releaseContent()
    coordinator.control?.releaseContent()
    coordinator.scroll?.documentView = nil
    coordinator.scroll = nil
    coordinator.surface = nil
    coordinator.control = nil
  }
}

// The system owns the material, its edge lighting and interactive deformation.
// Gate SDK symbols independently of runtime availability for older SDKs.
@available(macOS 12.0, *)
private struct PanelToolbarGlass: ViewModifier {
  let interactive: Bool
  let enabled: Bool
  let options: PanelDisplayOptions
  let reducedMotion: Bool
  func body(content: Content) -> some View {
    Group {
      #if VPASTE_LIQUID_GLASS_SDK
        if #available(macOS 26.0, *), enabled, !options.reducedTransparency {
          content.glassEffect(.regular.interactive(interactive && !reducedMotion), in: Capsule())
        } else { fallback(content) }
      #else
        fallback(content)
      #endif
    }
    .overlay(Capsule().strokeBorder(Color.primary.opacity(options.increasedContrast ? (interactive ? 0.70 : 0.35) : 0), lineWidth: 1)
      .allowsHitTesting(false).accessibilityHidden(true))
  }
  private func fallback(_ content: Content) -> some View {
    content.background { if enabled { Capsule().fill(Color(NSColor.controlBackgroundColor)) } }
  }
}
