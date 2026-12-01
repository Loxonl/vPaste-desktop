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
  var onDiagnostics: (() -> Void)? { get set }
  var onDeveloper: ((String) -> Void)? { get set }
  func beginSearch()
  func endEmptySearch()
  func setSelection(_ index: Int)
  func setTabs(_ tabs: [PanelTab])
  func setInfoVisible(_ visible: Bool)
  func setHistoryUndoAvailable(_ available: Bool)
  func setQueueActive(_ active: Bool)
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
  var onDiagnostics: (() -> Void)?
  var onDeveloper: ((String) -> Void)?
  private var content: (NSView & PanelToolbarContent)?
  private(set) var rendererName = "unconfigured"

  func configure(scale: CGFloat, chinese: Bool, search: NSSearchField, developerTools: Bool = true) {
    guard content == nil else { return }
    let view: NSView & PanelToolbarContent
    if #available(macOS 12.0, *) {
      let host = PanelSwiftUIToolbarHost(scale: scale, chinese: chinese, search: search, developerTools: developerTools)
      host.onPasteQueuePress = { [weak self] in self?.onPasteQueuePress?($0) }
      view = host
      rendererName = "SwiftUI"
    } else {
      let fallback = PanelLegacyToolbar()
      fallback.configure(scale: scale, chinese: chinese, search: search, developerTools: developerTools)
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
    view.onDiagnostics = { [weak self] in self?.onDiagnostics?() }
    view.onDeveloper = { [weak self] in self?.onDeveloper?($0) }
    view.frame = bounds
    view.autoresizingMask = [.width, .height]
    addSubview(view)
    content = view
  }
  func beginSearch() { content?.beginSearch() }
  func endEmptySearch() { content?.endEmptySearch() }
  func setSelection(_ index: Int) { content?.setSelection(index) }
  func setTabs(_ tabs: [PanelTab]) { content?.setTabs(tabs) }
  func setInfoVisible(_ visible: Bool) { content?.setInfoVisible(visible) }
  func setHistoryUndoAvailable(_ available: Bool) { content?.setHistoryUndoAvailable(available) }
  func setQueueActive(_ active: Bool) { content?.setQueueActive(active) }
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
  // Only the macOS 11 button strip retains WebView-compatible sizing.
  func width(scale: CGFloat, selected: Bool = false) -> CGFloat {
    let text = (label as NSString).size(withAttributes: [
      .font: PanelToolbarTypography.tabFont(scale: scale, selected: selected)
    ]).width
    // Fixed tabs include the 17px icon, 5px gap and asymmetric 10/23px padding.
    // Dynamic tabs render the same single label as the WebView.
    let extra: CGFloat = (isFixed ? 55 : 20) * scale
    // .tab-item.record has a 74px minimum width in the WebView.
    let minimum: CGFloat = isFixed ? 78 : record ? 74 : 58
    return min(128 * scale, max(minimum * scale, text + extra))
  }
}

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
  @Published var queueActive = false
  @Published private(set) var navigationLocked = false
  @Published private(set) var searchOpen = false
  let scale: CGFloat
  let chinese: Bool
  let search: NSSearchField
  let developer: PanelDeveloperTools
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
  var onDiagnostics: (() -> Void)?
  var onDeveloper: ((String) -> Void)?

  init(scale: CGFloat, chinese: Bool, search: NSSearchField, developerTools: Bool = true) {
    self.scale = scale
    self.chinese = chinese
    self.search = search
    developer = PanelDeveloperTools(scale: scale, chinese: chinese, enabled: developerTools)
    fixedChoices = [
      ("All", "全部", "", "square.grid.3x3.fill"), ("Favorites", "收藏", "", "star"),
    ].map { PanelFilterChoice(title: chinese ? $0.1 : $0.0, emoji: $0.2, symbol: $0.3) }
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
    search.font = PanelToolbarTypography.font(size: 13 * scale, cssWeight: 450)
    search.controlSize = .small
    search.focusRingType = .exterior
  }
  func local(_ en: String, _ zh: String) -> String { chinese ? zh : en }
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
    searchOpen = true
    search.isHidden = false
  }
  func endEmptySearch() {
    guard search.stringValue.isEmpty else { return }
    searchOpen = false
    search.isHidden = true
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
    onDiagnostics = nil
    onDeveloper = nil
    searchOpen = false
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
  init(scale: CGFloat, chinese: Bool, search: NSSearchField, developerTools: Bool = true) {
    state = PanelToolbarState(scale: scale, chinese: chinese, search: search, developerTools: developerTools)
    super.init(rootView: PanelToolbarView(state: state, tools: state.developer))
    rootView.onSearch = { [weak self] in self?.toggleSearch() }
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
  var onDiagnostics: (() -> Void)? { get { state.onDiagnostics } set { state.onDiagnostics = newValue } }
  var onDeveloper: ((String) -> Void)? { get { state.onDeveloper } set { state.onDeveloper = newValue } }
  func beginSearch() {
    state.beginSearch()
    focusRequest &+= 1
    let request = focusRequest
    DispatchQueue.main.async { [weak self] in
      guard let self, !self.state.closed, self.state.searchOpen, self.focusRequest == request else { return }
      self.layoutSubtreeIfNeeded()
      self.window?.makeFirstResponder(self.state.search)
    }
  }
  private func toggleSearch() {
    if state.searchOpen {
      window?.makeFirstResponder(nil)
      state.endEmptySearch()
    } else {
      beginSearch()
    }
  }
  func endEmptySearch() { state.endEmptySearch() }
  func setSelection(_ index: Int) {
    state.select(index)
  }
  func setInfoVisible(_ visible: Bool) { state.infoVisible = visible }
  func setHistoryUndoAvailable(_ available: Bool) { state.historyUndoAvailable = available }
  func setQueueActive(_ active: Bool) { state.queueActive = active }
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
  var onSearch: (() -> Void)?
  private var dark: Bool { scheme == .dark }
  var body: some View { toolbar }
  private var toolbar: some View {
    GeometryReader { geometry in
      let s = state.scale
      let button = 28 * s
      let pad = 28 * s
      let gap = 8 * s
      let developerWidth = tools.width(toolbarWidth: geometry.size.width, searching: state.searchOpen)
      let settingsX = geometry.size.width - pad - button / 2
      let queueX = settingsX - button - gap
      let undoX = queueX - button - gap
      let undoWidth = state.historyUndoAvailable ? button + gap : 0
      let developerX = queueX - undoWidth - button / 2 - gap - developerWidth / 2
      let fieldWidth = min(276 * s, max(100 * s,
        geometry.size.width - 2 * pad - developerWidth - undoWidth - 3 * button - 4 * gap - 68 * s))
      let left = pad + button + 15 * s + (state.searchOpen ? fieldWidth + 12 * s : 0)
      let tabsWidth = max(50 * s, developerX - developerWidth / 2 - left - 10 * s)
      let liquidGlass = PanelToolbarMaterial.liquidGlass
      let viewportWidth = min(filterContentWidth ?? .greatestFiniteMagnitude, max(6 * s, tabsWidth - 44 * s))
      ZStack(alignment: .topLeading) {
        if !liquidGlass {
          LinearGradient(
            colors: [Color(PanelStyle.rgb(dark ? 0x252b33 : 0xffffff, dark ? 0.92 : 0.90)),
              Color(PanelStyle.rgb(dark ? 0x161b22 : 0xf2f5f2, dark ? 0.86 : 0.82))],
            startPoint: .top, endPoint: .bottom)
          VStack(spacing: 0) {
            (dark ? Color.white.opacity(0.08) : Color.white.opacity(0.58)).frame(height: s)
            Spacer(minLength: 0)
            Color(PanelStyle.rgb(dark ? 0xffffff : 0x747e7a, dark ? 0.08 : 0.14)).frame(height: s)
          }
        }
        icon("magnifyingglass", state.local("Search", "搜索"), active: state.searchOpen) { onSearch?() }
          .disabled(state.navigationLocked)
          .position(x: pad + button / 2, y: geometry.size.height / 2)
        PanelNativeSearch(search: state.search, open: state.searchOpen)
          .frame(width: fieldWidth, height: 32 * s)
          .opacity(state.searchOpen ? 1 : 0)
          .allowsHitTesting(state.searchOpen && !state.navigationLocked)
          .accessibilityHidden(!state.searchOpen)
          .position(x: pad + button + 7 * s + fieldWidth / 2, y: geometry.size.height / 2)
        PanelFilterViewport(state: state, width: viewportWidth, height: geometry.size.height,
          contentWidth: $filterContentWidth)
          .disabled(state.navigationLocked)
          .allowsHitTesting(!state.navigationLocked)
          .frame(width: viewportWidth, height: geometry.size.height)
          .position(x: left + viewportWidth / 2, y: geometry.size.height / 2)
        icon("plus", state.local("Add tab", "添加标签"), systemGlass: true) { state.addTab() }
          .disabled(!state.interactive)
          .position(x: left + viewportWidth + 22 * s, y: geometry.size.height / 2)
        if tools.enabled {
          PanelDeveloperToolsView(tools: tools, infoVisible: state.infoVisible)
            .frame(width: developerWidth, height: 32 * s)
            .position(x: developerX, y: geometry.size.height / 2)
        }
        if state.historyUndoAvailable {
          icon("arrow.uturn.backward", state.local("Undo history deletion", "撤销删除历史记录")) {
            state.onUndoHistory?()
          }
          .disabled(state.navigationLocked)
          .position(x: undoX, y: geometry.size.height / 2)
        }
        icon("list.bullet", state.queueActive
          ? state.local("Close paste queue", "关闭粘贴队列")
          : state.local("Open paste queue", "开启粘贴队列"), active: state.queueActive,
          onPress: { state.onPasteQueuePress?($0) }) { state.onPasteQueue?() }
          .position(x: queueX, y: geometry.size.height / 2)
        icon("gearshape", state.local("Settings", "设置")) { state.onSettings?() }
          .position(x: settingsX, y: geometry.size.height / 2)
      }
    }
  }
  private func icon(_ symbol: String, _ label: String, active: Bool = false,
    systemGlass: Bool = false, onPress: ((Bool) -> Void)? = nil,
    action: @escaping () -> Void) -> some View {
    PanelSwiftUIIcon(symbol: symbol, label: label, scale: state.scale,
      dark: dark, active: active, systemGlass: systemGlass, onPress: onPress, action: action)
  }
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
  let systemGlass: Bool
  let onPress: ((Bool) -> Void)?
  let action: () -> Void
  private var symbolSize: CGFloat {
    // SF Symbols have no SVG viewBox padding. Match the visible glyph size of
    // the WebView's 16px MUI search/settings icons inside the same 28pt button.
    switch symbol {
    case "magnifyingglass": return 12
    case "gearshape": return 13.5
    default: return 16
    }
  }
  private var button: some View {
    Button(action: action) {
      Image(systemName: symbol).font(.system(size: symbolSize * scale))
        .frame(width: 28 * scale, height: 28 * scale)
    }
  }
  var body: some View {
    Group {
      #if VPASTE_LIQUID_GLASS_SDK
        if systemGlass, #available(macOS 26.0, *) {
          button
            .buttonStyle(.glass)
            .buttonBorderShape(.circle)
            .background(PanelButtonCursor().accessibilityHidden(true))
        } else {
          button.buttonStyle(PanelIconStyle(scale: scale, dark: dark, active: active, onPress: onPress))
        }
      #else
        button.buttonStyle(PanelIconStyle(scale: scale, dark: dark, active: active, onPress: onPress))
      #endif
    }
    .focusable(false)
    .help(label)
    .accessibilityLabel(Text(label))
  }
}

@available(macOS 12.0, *)
private struct PanelIconStyle: ButtonStyle {
  let scale: CGFloat
  let dark: Bool
  let active: Bool
  let onPress: ((Bool) -> Void)?
  @State private var hovering = false
  @Environment(\.isEnabled) private var isEnabled
  func makeBody(configuration: Configuration) -> some View {
    let accent = Color(PanelStyle.rgb(dark ? 0x8ab7ff : 0x2466d8))
    let color = Color(PanelStyle.rgb(dark ? 0xdde2eb : 0x2a3230, dark ? 0.68 : 0.62))
    let fill = active ? accent.opacity(0.16)
      : Color(PanelStyle.rgb(dark ? (hovering ? 0x2d333c : 0x21262d) : 0xffffff,
        dark ? (hovering ? 0.82 : 0.64) : (hovering ? 0.92 : 0.72)))
    let label = Group {
      if onPress != nil {
        configuration.label.contentShape(Circle().inset(by: PanelToolbarMaterial.liquidGlass ? 0 : scale / 2))
      } else {
        configuration.label
      }
    }
    return label.foregroundColor(active ? accent : color)
      .background(Circle().fill(PanelToolbarMaterial.liquidGlass
        ? (active ? accent.opacity(0.16) : Color.clear) : fill).padding(scale))
      .modifier(PanelToolbarGlass(interactive: isEnabled, enabled: PanelToolbarMaterial.liquidGlass))
      .overlay(Circle().stroke(Color(PanelStyle.rgb(dark ? 0xdde2eb : 0x2a3230, 0.08)),
        lineWidth: scale).padding(scale).opacity(PanelToolbarMaterial.liquidGlass ? 0 : 1))
      .shadow(color: .black.opacity(PanelToolbarMaterial.liquidGlass ? 0 : dark ? 0.24 : 0.09),
        radius: 3 * scale, x: 0, y: scale)
      .opacity(configuration.isPressed ? 0.72 : 1)
      .background(PanelButtonCursor().accessibilityHidden(true))
      .onHover { hovering = isEnabled && $0 }
      .onChange(of: configuration.isPressed) { onPress?($0) }
      .onDisappear { onPress?(false) }
  }
}

@available(macOS 12.0, *)
private struct PanelNativeSearch: NSViewRepresentable {
  let search: NSSearchField
  let open: Bool
  func makeNSView(context: Context) -> NSSearchField { search }
  func updateNSView(_ view: NSSearchField, context: Context) { view.isHidden = !open }
}

// The buttons leave rendering and pointer feedback to AppKit.
@available(macOS 12.0, *)
@MainActor
final class PanelFilterButton: PanelPointerButton {
  var onContextMenu: ((NSPoint) -> Void)?
  override var acceptsFirstResponder: Bool { false }
  override var canBecomeKeyView: Bool { false }
  override var visibleRect: NSRect {
    let visible = bounds.intersection(super.visibleRect)
    guard let scroll = enclosingScrollView, let document = scroll.documentView else { return visible }
    return visible.intersection(convert(scroll.documentVisibleRect, from: document))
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
  private var revealRequest = 0
  override var acceptsFirstResponder: Bool { false }
  override var canBecomeKeyView: Bool { false }
  override var isFlipped: Bool { true }

  init(state: PanelToolbarState) {
    self.state = state
    super.init(frame: .zero)
    setAccessibilityElement(true)
    setAccessibilityRole(.radioGroup)
    setAccessibilityLabel(state.local("History filters", "历史记录筛选"))
    update()
  }
  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

  func update() {
    guard let state, !state.closed else { return }
    if choices != state.choices {
      removeTabs()
      choices = state.choices
      let size = NSSize(width: buildTabs(state: state), height: PanelStyle.headerHeight)
      setFrameSize(NSSize(width: size.width * state.scale, height: size.height * state.scale))
      setBoundsSize(size)
    }
    for (index, button) in buttons.enumerated() {
      let selected = index == state.selected
      #if VPASTE_LIQUID_GLASS_SDK
        if #available(macOS 26.0, *) {
          button.bezelColor = selected ? NSColor(white: 0.5, alpha: 0.4) : nil
        }
      #endif
      button.state = selected ? .on : .off
      button.isEnabled = !state.navigationLocked
    }
  }

  private func buildTabs(state: PanelToolbarState) -> CGFloat {
    buttons = choices.enumerated().map { index, choice in
      let button = PanelFilterButton(frame: .zero)
      button.title = choice.label
      button.toolTip = choice.title
      button.controlSize = .large
      button.bezelStyle = .rounded
      #if VPASTE_LIQUID_GLASS_SDK
        if #available(macOS 26.0, *) {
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
      button.sizeToFit()
      return button
    }
    let usesGlass = PanelToolbarMaterial.liquidGlass
    let row = usesGlass ? NSView() : self
    let height = usesGlass ? (buttons.map(\.frame.height).max() ?? 0) : PanelStyle.headerHeight
    let spacing: CGFloat = usesGlass ? 0 : 8
    let inset: CGFloat = usesGlass ? 3 : 4
    var x = inset
    for button in buttons {
      button.setFrameOrigin(NSPoint(x: x, y: (height - button.frame.height) / 2))
      row.addSubview(button)
      x = button.frame.maxX + spacing
    }
    let width = x - spacing + inset
    #if VPASTE_LIQUID_GLASS_SDK
      if #available(macOS 26.0, *) {
        let glass = NSGlassEffectView(frame: NSRect(x: 4, y: (PanelStyle.headerHeight - height) / 2,
          width: width, height: height))
        glass.style = .regular
        glass.cornerRadius = height / 2
        row.frame = glass.bounds
        glass.contentView = row
        addSubview(glass)
      }
    #endif
    setAccessibilityChildren(NSAccessibility.unignoredChildren(from: buttons))
    return width + (usesGlass ? 8 : 0)
  }

  var tabFrames: [NSRect] { buttons.map { convert($0.bounds, from: $0) } }
  var draggableTabs: [(id: String, view: NSView)] {
    zip(choices, buttons).compactMap { choice, button in choice.isFixed ? nil : (choice.id, button) }
  }
  func revealSelection() {
    guard let state, !state.closed else { return }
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
  private func removeTabs() {
    buttons.forEach { $0.releaseContent() }
    buttons.removeAll()
    subviews.forEach { $0.removeFromSuperview() }
    setAccessibilityChildren([])
  }
  func releaseContent() {
    revealRequest &+= 1
    removeTabs()
    state = nil
  }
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
    var surface: PanelTabDragSurface?
    var selection: Int?
    var choices: [PanelFilterChoice] = []
    var width: CGFloat = 0
    var contentWidth: CGFloat = 0
  }
  func makeCoordinator() -> Coordinator { Coordinator() }
  func makeNSView(context: Context) -> PanelScroll {
    let scroll = PanelScroll()
    scroll.drawsBackground = false
    if PanelToolbarMaterial.liquidGlass {
      // The clip view cuts native glass shadows into a rectangle. Fade only the horizontal edges.
      scroll.contentView.clipsToBounds = false
      scroll.wantsLayer = true
      let mask = CAGradientLayer()
      mask.colors = [NSColor.clear, .white, .white, .clear].map(\.cgColor)
      mask.startPoint = CGPoint(x: 0, y: 0.5)
      mask.endPoint = CGPoint(x: 1, y: 0.5)
      scroll.layer?.mask = mask
    }
    let control = PanelFilterControl(state: state)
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
    context.coordinator.control = control
    context.coordinator.surface = surface
    scroll.documentView = surface
    return scroll
  }
  func updateNSView(_ scroll: PanelScroll, context: Context) {
    guard let control = context.coordinator.control, let surface = context.coordinator.surface else { return }
    // SwiftUI applies its frame later. Reveal must use the new search viewport.
    scroll.setFrameSize(NSSize(width: width, height: height))
    if let mask = scroll.layer?.mask as? CAGradientLayer {
      let frame = scroll.bounds.insetBy(dx: 0, dy: -height)
      if mask.frame != frame {
        let edge = min(10 * state.scale / width, 0.5)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        mask.frame = frame
        mask.locations = [0, NSNumber(value: Double(edge)), NSNumber(value: Double(1 - edge)), 1]
        CATransaction.commit()
      }
    }
    surface.interactionEnabled = !state.navigationLocked && !state.closed
    control.update()
    let naturalWidth = control.frame.width + 4 * state.scale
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
    surface.setFrameSize(NSSize(width: max(width, naturalWidth), height: height))
    control.setFrameOrigin(NSPoint(x: 2 * state.scale, y: (height - control.frame.height) / 2))
    if context.coordinator.selection != state.selected || context.coordinator.choices != state.choices
      || context.coordinator.width != width {
      context.coordinator.selection = state.selected
      context.coordinator.choices = state.choices
      context.coordinator.width = width
      control.requestReveal()
    }
  }
  static func dismantleNSView(_ scroll: PanelScroll, coordinator: Coordinator) {
    coordinator.surface?.releaseContent()
    coordinator.control?.releaseContent()
    scroll.documentView = nil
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
  @Environment(\.accessibilityReduceMotion) private var reducedMotion
  @Environment(\.accessibilityReduceTransparency) private var reducedTransparency
  @Environment(\.colorSchemeContrast) private var contrast
  func body(content: Content) -> some View {
    Group {
      #if VPASTE_LIQUID_GLASS_SDK
        if #available(macOS 26.0, *), enabled, !reducedTransparency {
          content.glassEffect(.regular.interactive(interactive && !reducedMotion), in: Capsule())
        } else { fallback(content) }
      #else
        fallback(content)
      #endif
    }
    .overlay(Capsule().strokeBorder(Color.primary.opacity(enabled && contrast == .increased ? 0.7 : 0), lineWidth: 1)
      .allowsHitTesting(false).accessibilityHidden(true))
  }
  private func fallback(_ content: Content) -> some View {
    content.background { if enabled { Capsule().fill(Color(NSColor.controlBackgroundColor)) } }
  }
}
