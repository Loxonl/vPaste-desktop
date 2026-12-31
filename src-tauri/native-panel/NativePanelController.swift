import AppKit

private let panelDiagnosticsEnabled: Bool = {
  #if VPASTE_NATIVE_DEBUG
  return ProcessInfo.processInfo.arguments.contains("--native-panel-check")
  #else
  return false
  #endif
}()
import ObjectiveC
import QuartzCore

enum PanelLocalAction: Equatable {
  case plain, quick(Int), filter(Int)

  // Carbon virtual key codes follow physical positions even under another input source.
  private static let keys: [UInt16: String] = [
    0:"a", 1:"s", 2:"d", 3:"f", 4:"h", 5:"g", 6:"z", 7:"x", 8:"c", 9:"v", 11:"b",
    12:"q", 13:"w", 14:"e", 15:"r", 16:"y", 17:"t", 18:"1", 19:"2", 20:"3", 21:"4",
    22:"6", 23:"5", 24:"=", 25:"9", 26:"7", 27:"-", 28:"8", 29:"0", 30:"]", 31:"o",
    32:"u", 33:"[", 34:"i", 35:"p", 36:"\r", 37:"l", 38:"j", 39:"'", 40:"k", 41:";",
    42:"\\", 43:",", 44:"/", 45:"n", 46:"m", 47:".", 50:"`", 76:"\r",
  ]

  static func resolve(_ code: UInt16, _ flags: NSEvent.ModifierFlags, character: String?,
    repeated: Bool, quickInput: Bool, plain: PanelMenuShortcut?) -> Self? {
    let modifiers = flags.intersection([.command, .control, .option, .shift])
    if quickInput, modifiers.subtracting(.shift) == .option, let key = keys[code] {
      if key == "a" || key == "f" { return .filter(key == "a" ? 0 : 1) }
      if let digit = Int(key), digit > 0 { return repeated ? nil : .quick(digit - 1) }
    }
    guard let plain, modifiers == plain.modifiers,
      (keys[code] ?? character?.lowercased()) == plain.key || (code == 76 && plain.key == "\u{3}")
    else { return nil }
    return .plain
  }
}

final class NativeHistoryPanel: NSPanel {
  var optionChanged: ((Bool) -> Void)?
  var localKeyHandler: ((NSEvent) -> Bool)?
  var keyHandler: ((NSEvent) -> Bool)?
  var pointerHandler: (() -> Void)?
  var interceptEditorInput: (() -> Bool)?
  var sizePreview = false { didSet { updateGlassAppearance() } }
  private let liquidGlass: Bool
  init(dockedFrame: NSRect, liquidGlass: Bool = PanelToolbarMaterial.liquidGlass) {
    self.liquidGlass = liquidGlass
    super.init(
      contentRect: dockedFrame,
      styleMask: [.borderless, .nonactivatingPanel],
      backing: .buffered,
      defer: false
    )
    isFloatingPanel = true
    becomesKeyOnlyIfNeeded = false
    hidesOnDeactivate = false
    isMovable = false
    isMovableByWindowBackground = false
    isReleasedWhenClosed = false
    animationBehavior = .none
    level = NSWindow.Level(rawValue: 103)
    collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
    setFrame(dockedFrame, display: false)
    updateGlassAppearance()
  }
  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
  // The main panel deliberately extends below the Dock and past both screen
  // edges. AppKit's visible-frame constraint must not pull this panel upward.
  override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect {
    frameRect
  }
  override var canBecomeKey: Bool { !sizePreview }
  override var canBecomeMain: Bool { !sizePreview }
  func retainMainAppearanceForPreview() {
    guard !sizePreview, isVisible, !isMainWindow else { return }
    // A utility preview owns keyboard input; this panel remains the main surface.
    // makeMain changes the main role without ordering the panel or taking key focus.
    makeMain()
  }
  private func updateGlassAppearance() {
    #if VPASTE_LIQUID_GLASS_SDK
      guard liquidGlass, #available(macOS 26.0, *) else { return }
      // Liquid Glass has no public equivalent of NSVisualEffectView.state.
      // Keep only this DEV panel's appearance active through focus loss and the
      // closing slide. This does not change actual key/main status or activation.
      let selector = NSSelectorFromString("_setForceMainAppearance:")
      guard responds(to: selector),
        let method = class_getInstanceMethod(type(of: self), selector),
        method_getNumberOfArguments(method) == 3 else { return }
      let resultType = method_copyReturnType(method)
      defer { free(resultType) }
      guard let valueType = method_copyArgumentType(method, 2) else { return }
      defer { free(valueType) }
      guard String(cString: resultType) == "v",
        ["B", "c"].contains(String(cString: valueType)) else { return }
      typealias SetAppearance = @convention(c) (AnyObject, Selector, ObjCBool) -> Void
      let setAppearance = unsafeBitCast(method_getImplementation(method), to: SetAppearance.self)
      setAppearance(self, selector, ObjCBool(!sizePreview))
      if panelDiagnosticsEnabled {
        NSLog("[native-panel] keep-glass-appearance=%d sizePreview=%d", !sizePreview, sizePreview)
      }
      // Do not reset this in windowWillClose: that notification precedes orderOut
      // and would let an inactive final frame reach the compositor.
    #endif
  }
  override func sendEvent(_ event: NSEvent) {
    if [.leftMouseDown, .rightMouseDown, .otherMouseDown, .scrollWheel, .keyDown].contains(event.type),
      interceptEditorInput?() == true { return }
    if [.leftMouseDown, .rightMouseDown, .otherMouseDown, .scrollWheel].contains(event.type) {
      pointerHandler?()
    }
    if event.type == .flagsChanged {
      optionChanged?(event.modifierFlags.intersection([.option, .command, .control]) == .option)
    }
    if event.type == .keyDown, localKeyHandler?(event) == true { return }
    super.sendEvent(event)
  }
  static func forwardStandardTextEditShortcut(_ event: NSEvent, to editor: NSTextView, sender: Any?) -> Bool {
    guard !editor.hasMarkedText() else { return false }
    let modifiers = event.modifierFlags.intersection([.command, .option, .control, .shift])
    guard modifiers.contains(.command), !modifiers.contains(.option), !modifiers.contains(.control),
      let character = event.charactersIgnoringModifiers?.lowercased() else { return false }
    if modifiers == .command {
      switch character {
      case "a": return NSApp.sendAction(#selector(NSText.selectAll(_:)), to: editor, from: sender)
      case "c": return NSApp.sendAction(#selector(NSText.copy(_:)), to: editor, from: sender)
      case "x": return NSApp.sendAction(#selector(NSText.cut(_:)), to: editor, from: sender)
      case "v": return NSApp.sendAction(#selector(NSText.paste(_:)), to: editor, from: sender)
      case "z":
        guard let undoManager = editor.undoManager, undoManager.canUndo else { return false }
        undoManager.undo()
        return true
      default: return false
      }
    }
    if modifiers == [.command, .shift], character == "z" {
      guard let undoManager = editor.undoManager, undoManager.canRedo else { return false }
      undoManager.redo()
      return true
    }
    return false
  }
  override func performKeyEquivalent(with event: NSEvent) -> Bool {
    if interceptEditorInput?() == true { return true }
    if localKeyHandler?(event) == true { return true }
    let editor = firstResponder as? NSTextView
    let composing = editor?.hasMarkedText() == true
    let command = event.modifierFlags.contains(.command)
    let character = event.charactersIgnoringModifiers?.lowercased()
    // SwiftUI buttons and a collapsed search can leave focus on the toolbar or
    // window. Keep main commands available without stealing text-copy, cursor
    // movement or Escape from an active input-method composition.
    let toolbarCommand = !composing && ((command && character == "r")
      || (character == "f" && (command || event.modifierFlags.contains(.control))))
    let historyUndo = isKeyWindow && event.window === self && editor == nil && character == "z"
      && event.modifierFlags.intersection([.command, .shift, .option, .control]) == .command
    let dismissCommand = event.keyCode == 53 && editor == nil
    let categoryCommand = !composing && event.keyCode == 48 && event.modifierFlags.contains(.control)
      && !event.modifierFlags.contains(.command) && !event.modifierFlags.contains(.option)
    if (firstResponder is PanelList || historyUndo || toolbarCommand || dismissCommand || categoryCommand),
      keyHandler?(event) == true { return true }
    if let editor, Self.forwardStandardTextEditShortcut(event, to: editor, sender: self) {
      return true
    }
    return super.performKeyEquivalent(with: event)
  }
}

@MainActor
enum PanelSlide {
  static func prepare(_ surface: NSView, hidden: Bool) {
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    surface.layer?.removeAnimation(forKey: "position")
    surface.setFrameOrigin(NSPoint(x: 0, y: hidden ? -surface.bounds.height : 0))
    CATransaction.commit()
  }

  static func animate(
    _ surface: NSView, show: Bool, duration: Double, curve: [Double], reduced: Bool,
    completion: @escaping () -> Void
  ) {
    guard !reduced, let layer = surface.layer else {
      prepare(surface, hidden: !show)
      completion()
      return
    }
    // Match panel_animation/macos.rs: the host frame is fixed and one child
    // containing the glass and controls moves. Retarget an interrupted opening
    // from its presentation position, rather than jumping to the model endpoint.
    let start = show ? layer.position : (layer.presentation()?.position ?? layer.position)
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    CATransaction.setCompletionBlock {
      MainActor.assumeIsolated { completion() }
    }
    surface.setFrameOrigin(NSPoint(x: 0, y: show ? 0 : -surface.bounds.height))
    let animation = CABasicAnimation(keyPath: "position")
    animation.fromValue = NSValue(point: start)
    animation.toValue = NSValue(point: layer.position)
    animation.duration = duration
    if curve.count == 4 {
      animation.timingFunction = CAMediaTimingFunction(
        controlPoints: Float(curve[0]), Float(curve[1]), Float(curve[2]), Float(curve[3]))
    }
    layer.add(animation, forKey: "position")
    CATransaction.commit()
  }
}

@MainActor
final class NativePanelController: NSObject, NSWindowDelegate, NSSearchFieldDelegate,
  NSCollectionViewDataSource, NSCollectionViewDelegate
{
  let bridge: PanelBridge
  private let config: PanelConfiguration
  private let window: NativeHistoryPanel
  private let root = NSView()
  private let backdrop: PanelBackdrop
  private var surface: NSView { backdrop.contentView }
  private let search = PanelSearchField()
  private let toolbar = PanelToolbar()
  private var removalUndo: UInt64?
  private var removalQueue: [PanelHistoryRemovalTarget] = []
  private var committedRemovals: [PanelHistoryRemovalTarget] = []
  private var removalRequestId: UInt64?
  private var undoRemovalRequestId: UInt64?
  private var removalGeneration: UInt64 = 0
  private var removalStateAfter: UInt64 = 0
  private var removalRefreshWork: DispatchWorkItem?
  private var removalPendingUndo = false
  private var removalNeedsReconcile = false
  private var removalMotionSequence: UInt64 = 0
  private var pointerRemovalState: (hash: String, sequence: UInt64)?
  private var removalGhostLayers: [CALayer] = []
  private let removalRefreshDelay: TimeInterval = 0.15
  private var historyActionError: String?
  private var hasInFlightRemovalWork: Bool {
    removalRequestId != nil || !removalQueue.isEmpty || undoRemovalRequestId != nil
  }
  private var hasPendingHistoryRemoval: Bool {
    hasInFlightRemovalWork || removalRefreshWork != nil
  }
  private var onboarding: PanelOnboardingHost?
  private var pasteQueue = PanelPasteQueueIndicator()
  private let queueBar: PanelPasteQueueBar
  private var queueRequestPending = false
  private var updateAction: PanelUpdateAction?
  private var updateRevision: UInt64 = 0
  private var requestedUpdateRevision: UInt64?
  private var updateRequestPending = false
  private var queueKeyboardTarget: String?
  private let infoBar = PanelInfoBar()
  private let emptyState = PanelEmptyState()
  private var infoHeight: NSLayoutConstraint!
  private var footer: NSTextField { infoBar.label }
  // Only the developer toggle shows diagnostics; messages are transient like WebView toasts.
  private var diagnosticsVisible = false
  private var messageExpiry: DispatchWorkItem?
  private var showingError = false
  private let list = PanelList()
  private let layout = PanelListLayout()
  private let scroll = PanelScroll()
  // 全主面板唯一的单活跃 GIF 焦点播放协调器及输入/阻断状态。
  private let gifCoordinator = PanelGifCoordinator()
  private var gifFocusArbiter = PanelGifFocusArbiter()
  private var gifScrolling = false
  private var gifScrollIdleWork: DispatchWorkItem?
  // 菜单打开深度引用计数：同时覆盖卡片右键菜单、添加标签菜单与标签右键菜单，全周期持续阻断。
  private var gifMenuDepth = 0
  // 覆盖全部独立预览窗（含不抢焦悬浮/Space/PDF 预览）从打开到关闭的全生命周期阻断真相源。
  private var gifPreviewGate = PanelGifPreviewVisibilityGate()
  private var accessibilityOptionsObserver: NSObjectProtocol?
  private let media = PanelMedia()
  private var filter = ""
  private var filterIndex = 0
  private var filterEntryPending = false
  private var filterEntryPreviousHashes: [String] = []
  private var filterEntrySequence = 0
  private var filterEntryHashes: Set<String> = []
  private var filterEntryAnimated: Set<String> = []
  private var pendingPreviewSelection: (index: Int, direction: Int)?
  private var pendingPinHash: String? = nil
  private var previewRequestId: UInt64?
  private var previewError: String?
  private lazy var previews = PanelPreviewDriver(hoverEnabled: config.hoverPreviewEnabled) {
    [weak self] operation, args in
    guard let self, !self.closed else { return }
    // 绝不因 selection 猜测打开预览窗，也绝不因 hover-dismiss 误清手动/固定预览窗；以真实 preview-visibility 为唯一真相源。
    self.gifPreviewGate.notePreviewDriverSend(operation: operation, mode: args["mode"] as? String)
    if operation == "preview-close" { self.clearPreviewFeedback() }
    if operation == "hover-dismiss" || operation == "preview-close" {
      self.bridge.send(operation, args)
      return
    }
    guard !self.hiding, self.window.attachedSheet == nil, !self.dragging else { return }
    if args["mode"] as? String == "hover" {
      if self.window.isKeyWindow { self.bridge.send(operation, args) }
      return
    }
    self.clearPreviewFeedback()
    self.bridge.send(operation, args, onAssigned: { self.previewRequestId = $0 }) { [weak self] result in
      guard let self, !self.closed, !self.hiding else { return }
      self.previewRequestId = nil
      if case .failure(let error) = result {
        let message = PanelLanguage.text("Could not preview this item. {error}").replacingOccurrences(of: "{error}", with: error.localizedDescription)
        self.previewError = message
        self.showMessage(message)
        self.syncActiveGifPlayback()
      }
    }
  }
  private var token: PanelToken?
  private var historyDirty = false
  private var historySyncing = false
  private var historySyncRequestId: UInt64 = 0
  private var pendingResumePaste: (index: Int?, changeCount: Int)?
  private var resumeRequestId: UInt64 = 0
  private var historyRecovery = false
  private var viewportRevision: UInt64 = 0
  private var lastCheckpointKey = ""
  private var applyingHistory = false
  private var pages: [Int: [PanelRef]] = [:]
  private var cards: [String: PanelCard] = [:]
  private let renderedViews = NSHashTable<PanelCardView>.weakObjects()
  private var missingCards = Set<String>()
  private var pendingPages = Set<Int>()
  private var cardRequest = false
  private var count = 0
  private var hasMore = false
  private var terminalCount: Int?
  private var selected = 0
  private var generation = 0
  private var pageEpoch = 0
  private var closed = false
  private var dragging = false
  private var heldHash: String?
  private struct Query: Equatable {
    let keywords: String
    let label: String
    let tabId: String
  }
  private var debounce: DispatchWorkItem?
  private var queryTimeout: DispatchWorkItem?
  private var queryRequestId: UInt64?
  private var loadingQuery: Query?
  private var readyQuery: Query?
  private var showingQuickHints = false
  private var pendingSubmit: (query: Query, operation: String, quickIndex: Int?, editing: Bool)?
  private var searchEditor: NSTextView? { search.currentEditor() as? NSTextView }
  private var currentQuery: Query {
    Query(keywords: searchEditor?.string ?? search.stringValue, label: filter, tabId: activeTabId)
  }
  private var hasCurrentResults: Bool {
    !closed && !hiding && searchEditor?.hasMarkedText() != true && readyQuery == currentQuery
  }
  private var boundsObserver: NSObjectProtocol?
  private var applicationFocus: PanelApplicationFocus?
  private var workspaceActivationObserver: NSObjectProtocol?
  private var globalMouseMonitor: Any?
  private var mainRoleObserver: NSObjectProtocol?
  private let previewWindows = NSHashTable<NSWindow>.weakObjects()
  private var pdfWindowNumber: Int?
  private var previewEscapeMonitor: Any?
  private var transition = 0
  private var starting = true
  private var queueButtonPressed = false
  private var blurAfterQueuePress = false
  private var hiding = false
  private var hiddenForCardDrag = false
  private var viewportScheduled = false
  private var lastViewport = ""
  private var busyAction = false
  private var lastDiagnostic = ""
  private let compatibilityMaterial: Bool

  init(callbacks: VPastePanelCallbacks, config: PanelConfiguration) {
    self.config = config
    PanelLanguage.labels = config.labels ?? [:]
    PanelLanguage.code = config.language
    #if VPASTE_NATIVE_DEBUG
      compatibilityMaterial = config.developerTools == true && config.developerCompatibilityMaterial == true
    #else
      compatibilityMaterial = false
    #endif
    let liquidGlass = PanelToolbarMaterial.liquidGlass && !compatibilityMaterial
    queueBar = PanelPasteQueueBar(scale: config.scale, liquidGlass: liquidGlass)
    backdrop = PanelBackdrop(scale: config.scale, onboarding: config.onboarding != nil, liquidGlass: liquidGlass)
    bridge = PanelBridge(callbacks, session: config.session)
    let screen =
      NSScreen.screens.first(where: { NSMouseInRect(NSEvent.mouseLocation, $0.frame, false) })
      ?? NSScreen.main
    let bounds = screen?.frame ?? NSRect(x: 0, y: 0, width: 1280, height: 800)
    let fallback = NSRect(
      x: bounds.minX - config.horizontalBleed, y: bounds.minY,
      width: bounds.width + config.horizontalBleed * 2, height: config.panelHeight)
    window = NativeHistoryPanel(dockedFrame: config.dockedFrame?.rect ?? fallback, liquidGlass: liquidGlass)
    super.init()
    if let initial = config.pasteQueue { _ = pasteQueue.apply(initial) }
    updateAction = config.updateAction
    updateRevision = config.updateRevision ?? 0
    build()
  }
  private func build() {
    #if VPASTE_NATIVE_DEBUG
      window.title = "vPaste · Native panel (DEV)"
    #else
      window.title = "vPaste"
    #endif
    if !config.sizePreview {
      PanelCapturePrivacy.follow(window)
    }
    window.sizePreview = config.sizePreview
    window.ignoresMouseEvents = config.sizePreview
    window.isOpaque = false
    window.backgroundColor = .clear
    window.hasShadow = false
    window.isReleasedWhenClosed = false
    window.hidesOnDeactivate = false
    window.acceptsMouseMovedEvents = true
    // Keep the docked panel above the Dock and leave room for the queue below the menu bar.
    window.level = NSWindow.Level(rawValue: NSWindow.Level.mainMenu.rawValue - 2)
    window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
    window.delegate = self
    window.optionChanged = { [weak self] held in self?.showQuickHints(held) }
    window.localKeyHandler = { [weak self] event in self?.localKey(event) ?? false }
    window.keyHandler = { [weak self] event in self?.key(event) ?? false }
    window.pointerHandler = { [weak self] in self?.previews.cancelHover() }
    window.interceptEditorInput = { [weak self] in
      guard let editor = self?.tabEditor else { return false }
      editor.activate()
      return true
    }
    previewEscapeMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
      let handled = MainActor.assumeIsolated {
        guard let self, !self.closed, !self.hiding, event.keyCode == 53,
          event.windowNumber == self.pdfWindowNumber,
          event.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty
        else { return false }
        if !event.isARepeat {
          self.previews.clear()
          self.focus()
        }
        return true
      }
      return handled ? nil : event
    }
    applicationFocus = PanelApplicationFocus { [weak self] active in
      guard let self, !self.closed, !self.config.sizePreview else { return }
      if active {
        self.bridge.setKey(self.window.isKeyWindow || self.tabEditor?.isKeyWindow == true)
      } else {
        self.pendingSubmit = nil
        if self.tabEditor == nil && self.window.attachedSheet == nil && !self.dragging {
          self.window.resignKey()
        }
        self.bridge.setKey(false)
        self.scheduleFocusLoss(forceDuringStart: true)
      }
    }
    if !config.sizePreview {
      // Non-activating panels keep the underlying app frontmost, so watch external
      // clicks and app switches directly to dismiss cleanly without breaking IME.
      globalMouseMonitor = NSEvent.addGlobalMonitorForEvents(
        matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown]
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          guard let self, !self.closed, !self.hiding, self.onboarding == nil,
            self.window.attachedSheet == nil, !self.dragging, self.tabEditor == nil,
            self.searchEditor?.hasMarkedText() != true,
            !self.window.frame.contains(NSEvent.mouseLocation)
          else { return }
          self.pendingSubmit = nil
          self.window.resignKey()
          self.bridge.setKey(false)
          self.scheduleFocusLoss(forceDuringStart: true)
        }
      }
      workspaceActivationObserver = NSWorkspace.shared.notificationCenter.addObserver(
        forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
      ) { [weak self] notification in
        MainActor.assumeIsolated {
          guard let self, !self.closed, !self.hiding, self.onboarding == nil,
            self.window.attachedSheet == nil, !self.dragging, self.tabEditor == nil,
            let activated = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication,
            activated.processIdentifier != ProcessInfo.processInfo.processIdentifier
          else { return }
          self.pendingSubmit = nil
          self.window.resignKey()
          self.bridge.setKey(false)
          self.scheduleFocusLoss(forceDuringStart: true)
        }
      }
    }
    mainRoleObserver = NotificationCenter.default.addObserver(
      forName: NSWindow.didBecomeMainNotification, object: nil, queue: .main
    ) { [weak self] notification in
      MainActor.assumeIsolated {
        guard let self, let preview = notification.object as? NSWindow,
          (self.previewWindows.contains(preview) || (self.onboarding != nil && preview !== self.window)) else { return }
        self.retainMainAppearanceForPreview(windowNumber: preview.windowNumber)
      }
    }
    switch config.theme {
    case "dark": window.appearance = NSAppearance(named: .darkAqua)
    case "light": window.appearance = NSAppearance(named: .aqua)
    default: window.appearance = nil
    }
    root.frame = NSRect(origin: .zero, size: window.frame.size)
    root.wantsLayer = true
    root.layer?.masksToBounds = true
    window.contentView = root
    backdrop.frame = root.bounds
    backdrop.wantsLayer = true
    backdrop.autoresizingMask = [.width, .height]
    root.addSubview(backdrop)
    toolbar.configure(scale: config.scale, search: search,
      developerTools: config.developerTools == true, compatibilityMaterial: compatibilityMaterial)
    toolbar.translatesAutoresizingMaskIntoConstraints = false
    // Keep control glass outside the window material while sharing its slide surface.
    backdrop.installToolbar(toolbar)
    backdrop.onDisplayOptionsChanged = { [weak self] options in
      guard let self, !self.closed else { return }
      self.queueBar.reducedTransparency = options.reducedTransparency
      self.handleAccessibilityDisplayOptionsChanged()
    }
    // 监听系统运行期“减弱动态效果”变更，开启瞬间 0ms 立即停播全部动图。
    accessibilityOptionsObserver = NSWorkspace.shared.notificationCenter.addObserver(
      forName: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification,
      object: nil,
      queue: .main
    ) { [weak self] _ in
      MainActor.assumeIsolated {
        guard let self, !self.closed else { return }
        self.handleAccessibilityDisplayOptionsChanged()
      }
    }
    search.placeholderString = PanelLanguage.text("Search clipboard history")
    search.delegate = self
    search.sendsSearchStringImmediately = true
    search.setAccessibilityLabel(search.placeholderString)
    toolbar.onFilter = { [weak self] index in self?.changeFilter(index) }
    toolbar.onAddTab = { [weak self] in self?.openAddTabMenu() }
    toolbar.onTabContextMenu = { [weak self] in self?.openTabContextMenu(id: $0, at: $1) }
    toolbar.onTabDragging = { [weak self] active in
      guard let self, !self.closed else { return }
      self.dragging = active
      if active {
        self.removalPendingUndo = false
        self.previews.clear()
      } else {
        self.refreshTabs()
        self.synchronizeHistoryIfNeeded()
      }
    }
    toolbar.onTabReorder = { [weak self] source, target, before, finish in
      guard let self else { finish(); return }
      self.menuRun("tab-reorder", ["tabId": source, "targetId": target, "before": before],
        success: nil, reload: false, failed: finish) { [weak self] in
          guard let self, !self.closed else { finish(); return }
          self.finishTabReorder = finish
          self.refreshTabs()
        }
    }
    toolbar.onRefresh = { [weak self] in self?.reload() }
    toolbar.onClose = { [weak self] in
      if let intro = self?.onboarding { intro.model.perform("cancel") }
      else { self?.dismiss() }
    }
    toolbar.onPasteQueuePress = { [weak self] pressed in
      guard let self else { return }
      self.queueButtonPressed = pressed
      guard !pressed, self.blurAfterQueuePress else { return }
      self.blurAfterQueuePress = false
      // SwiftUI may report the release before it dispatches the button action.
      DispatchQueue.main.async { [weak self] in self?.reportFocusLoss() }
    }
    toolbar.onPasteQueue = { [weak self] in
      guard let self, !self.closed, !self.hiding else { return }
      self.previews.clear()
      self.bridge.send("paste-queue-toggle") { [weak self] result in
        guard let self, !self.closed, case .failure(let error) = result else { return }
        self.showMessage(PanelLanguage.text("Action failed: {error}").replacingOccurrences(of: "{error}", with: error.localizedDescription))
      }
    }
    toolbar.onSettings = { [weak self] in self?.bridge.send("settings") }
    toolbar.onUpdate = { [weak self] action in self?.requestUpdate(action) }
    refreshUpdateButton()
    toolbar.onUndoHistory = { [weak self] in _ = self?.undoHistoryDeletion() }
    toolbar.onDiagnostics = { [weak self] in
      guard let self else { return }
      self.diagnosticsVisible.toggle()
      self.endMessage()
      self.setInfoVisible(self.diagnosticsVisible)
      self.status()
    }
    toolbar.onDeveloper = { [weak self] action in
      guard let self, !self.closed else { return }
      self.previews.clear()
      self.bridge.send("developer", ["target": action, "language": self.config.language,
        "theme": PanelStyle.dark(self.root) ? "dark" : "light"]) { [weak self] result in
          if case .failure(let error) = result { self?.showMessage(error.localizedDescription) }
        }
    }
    layout.cardWidth = PanelStyle.cardWidth * config.scale
    layout.gap = PanelStyle.cardGap * config.scale
    layout.inset = PanelStyle.cardInset * config.scale
    layout.verticalInset = PanelStyle.cardPadding * config.scale
    layout.maximumCardHeight = PanelStyle.cardHeight * config.scale
    list.collectionViewLayout = layout
    list.autoresizingMask = []
    list.backgroundColors = [.clear]
    list.isSelectable = true
    list.allowsMultipleSelection = false
    list.dataSource = self
    list.delegate = self
    list.register(PanelCardItem.self, forItemWithIdentifier: NSUserInterfaceItemIdentifier("card"))
    list.keyHandler = { [weak self] event in self?.key(event) ?? false }
    scroll.documentView = list
    scroll.drawsBackground = false
    scroll.translatesAutoresizingMaskIntoConstraints = false
    surface.addSubview(scroll)
    infoBar.scale = config.scale
    infoBar.isHidden = true
    infoBar.translatesAutoresizingMaskIntoConstraints = false
    surface.addSubview(infoBar)
    emptyState.scale = config.scale
    emptyState.translatesAutoresizingMaskIntoConstraints = false
    surface.addSubview(emptyState)
    queueBar.translatesAutoresizingMaskIntoConstraints = false
    queueBar.onAdd = { [weak self] in self?.addQueueSelection() }
    surface.addSubview(queueBar)
    infoHeight = infoBar.heightAnchor.constraint(equalToConstant: 0)
    NSLayoutConstraint.activate([
      toolbar.leadingAnchor.constraint(equalTo: surface.leadingAnchor),
      toolbar.trailingAnchor.constraint(equalTo: surface.trailingAnchor),
      toolbar.topAnchor.constraint(equalTo: surface.topAnchor),
      toolbar.heightAnchor.constraint(equalToConstant: PanelStyle.headerHeight * config.scale),
      scroll.topAnchor.constraint(equalTo: toolbar.bottomAnchor),
      scroll.leadingAnchor.constraint(equalTo: surface.leadingAnchor),
      scroll.trailingAnchor.constraint(equalTo: surface.trailingAnchor),
      scroll.bottomAnchor.constraint(equalTo: infoBar.topAnchor),
      infoBar.leadingAnchor.constraint(equalTo: surface.leadingAnchor),
      infoBar.trailingAnchor.constraint(equalTo: surface.trailingAnchor),
      infoBar.bottomAnchor.constraint(equalTo: surface.bottomAnchor), infoHeight,
      emptyState.leadingAnchor.constraint(equalTo: scroll.leadingAnchor),
      emptyState.trailingAnchor.constraint(equalTo: scroll.trailingAnchor),
      emptyState.topAnchor.constraint(equalTo: scroll.topAnchor),
      emptyState.bottomAnchor.constraint(equalTo: scroll.bottomAnchor),
      queueBar.centerXAnchor.constraint(equalTo: surface.centerXAnchor),
      queueBar.widthAnchor.constraint(lessThanOrEqualTo: surface.widthAnchor, constant: -16 * config.scale),
      queueBar.bottomAnchor.constraint(equalTo: infoBar.topAnchor, constant: -12 * config.scale),
    ])
    scroll.contentView.postsBoundsChangedNotifications = true
    boundsObserver = NotificationCenter.default.addObserver(
      forName: NSView.boundsDidChangeNotification, object: scroll.contentView, queue: .main
    ) { [weak self] _ in
      MainActor.assumeIsolated {
        self?.handleScrollBoundsChanged()
        self?.scheduleViewport()
      }
    }
    bridge.changed = { [weak self] in self?.requestHistorySync() }
    bridge.event = { [weak self] name, value in
      guard let self, !self.closed else { return }
      if let intro = self.onboarding {
        if name == "onboarding-state", let data = value["data"],
          let state = try? panelDecode(PanelOnboardingState.self, data) {
          intro.model.apply(state)
          self.refreshOnboardingTabs()
        }
        return
      }
      if name == "history-dirty" {
        self.requestHistorySync()
      } else if name == "history-removal-discarded" {
        self.handleHistoryRemovalDiscarded()
      } else if name == "tabs-changed" {
        if let error = value["assignmentError"] as? String {
          self.pendingTabSelection = nil
          let message = PanelLanguage.text("Tag created, but assignment failed. Add it from the original card’s Tags menu. ({error})").replacingOccurrences(of: "{error}", with: error)
          self.tagActionError = message
          self.showMessage(message)
        } else if let id = value["activeId"] as? String {
          self.pendingTabSelection = id
        }
        self.refreshMenuTags()
        self.refreshTabs()
        self.requestHistorySync()
      } else if name == "paste-queue-state" {
        if self.applyPasteQueueState(value), let error = value["error"] as? String {
          self.pasteQueue.reportError(error)
          self.showMessage(error)
        }
      } else if name == "update-state", let revision = (value["updateRevision"] as? NSNumber)?.uint64Value,
        revision >= self.updateRevision {
        self.updateRevision = revision
        self.updateAction = (value["updateAction"] as? String).flatMap(PanelUpdateAction.init(rawValue:))
        self.refreshUpdateButton()
      } else if name == "tab-order-changed" {
        if !self.dragging { self.refreshTabs() }
      } else if name == "preview-focused", let number = value["windowNumber"] as? Int {
        self.gifPreviewGate.applyPreviewFocused()
        self.gifCoordinator.stop(bumpEpoch: true)
        self.retainMainAppearanceForPreview(windowNumber: number)
      } else if name == "preview-visibility", let visible = value["visible"] as? Bool {
        // 统一追踪所有预览窗（含不抢焦悬浮/Space/PDF 预览）从打开到关闭的全生命周期阻断真相源。
        self.gifPreviewGate.applyPreviewVisibility(visible)
        if visible {
          self.gifCoordinator.stop(bumpEpoch: true)
        } else {
          self.syncActiveGifPlayback()
        }
      } else if name == "preview-pdf" {
        self.pdfWindowNumber = value["windowNumber"] as? Int
        self.gifPreviewGate.applyPdfWindow(self.pdfWindowNumber != nil)
        if self.pdfWindowNumber != nil {
          self.gifCoordinator.stop(bumpEpoch: true)
        } else {
          self.syncActiveGifPlayback()
        }
      } else if name == "preview-hover", let inside = value["inside"] as? Bool {
        self.previews.pointerInPreview(inside)
      } else if name == "preview-navigation" {
        let direction = (value["direction"] as? Int) == -1 ? -1 : 1
        self.previews.cancelHover()
        if value["ctrlKey"] as? Bool == true {
          let tabs = PanelFilterQuery.count(tabs: self.tabs)
          self.changeFilter((self.filterIndex + direction + tabs) % tabs)
        } else if value["key"] as? String != "Tab" || self.config.tabQuickSelectEnabled {
          self.select(max(0, min(self.count - 1, self.selected + direction)), scroll: true)
        }
      }
    }
    media.changed = { [weak self] in self?.status() }
    if let state = config.onboarding { installOnboarding(state) }
    refreshQueueSelectionUI()
  }
  private func installOnboarding(_ state: PanelOnboardingState) {
    let intro = PanelOnboardingHost(state: state, scale: config.scale)
    onboarding = intro
    intro.translatesAutoresizingMaskIntoConstraints = false
    surface.addSubview(intro)
    NSLayoutConstraint.activate([
      intro.topAnchor.constraint(equalTo: toolbar.bottomAnchor),
      intro.bottomAnchor.constraint(equalTo: surface.bottomAnchor),
      intro.leadingAnchor.constraint(equalTo: surface.leadingAnchor),
      intro.trailingAnchor.constraint(equalTo: surface.trailingAnchor),
    ])
    scroll.isHidden = true; emptyState.isHidden = true; infoBar.isHidden = true
    toolbar.setNavigationLocked(true)
    refreshOnboardingTabs()
    let blocked: () -> Void = { [weak intro] in
      intro?.model.message = PanelLanguage.text("Please finish the tutorial first")
    }
    toolbar.onFilter = { _ in blocked() }; toolbar.onAddTab = blocked
    toolbar.onTabContextMenu = { _, _ in blocked() }
    toolbar.onTabReorder = { _, _, _, finish in blocked(); finish() }; toolbar.onTabDragging = nil
    toolbar.onRefresh = blocked; toolbar.onPasteQueue = blocked
    toolbar.onSettings = blocked; toolbar.onDiagnostics = blocked
    intro.model.onAction = { [weak self] _, args in
      guard let self, !self.closed else { return }
      var payload = args
      payload["language"] = self.config.language
      payload["theme"] = PanelStyle.dark(self.root) ? "dark" : "light"
      self.bridge.send("onboarding", payload) { [weak self, weak intro] result in
        intro?.model.complete(result)
        self?.refreshOnboardingTabs()
      }
    }
  }
  private func refreshOnboardingTabs() {
    guard let model = onboarding?.model else { return }
    toolbar.setTabs(model.toolbarTabs)
  }
  @discardableResult
  private func applyPasteQueueState(_ value: [String: Any]) -> Bool {
    let wasActive = pasteQueue.active
    let epoch = pasteQueue.activationEpoch
    guard let status = try? panelDecode(PanelPasteQueueStatus.self, value), pasteQueue.apply(status) else { return false }
    if wasActive != pasteQueue.active || epoch != status.activationEpoch { queueKeyboardTarget = nil }
    if !wasActive && pasteQueue.active {
      previews.clear()
      // 进入粘贴队列多选模式时一律 0ms 全停主卡动图。
      gifCoordinator.stop(bumpEpoch: true)
    }
    refreshQueueSelectionUI()
    return true
  }
  private func refreshQueueSelectionUI() {
    toolbar.setQueueActive(pasteQueue.active)
    queueBar.isHidden = onboarding != nil || !pasteQueue.active
    queueBar.update(count: pasteQueue.selectedHashes.count,
      busy: queueRequestPending || pasteQueue.selectionBusy)
    updateVisibleSelection()
    status()
  }
  private func updateVisibleSelection() {
    let focus = queueKeyboardIndex
    for path in list.indexPathsForVisibleItems() {
      guard let view = (list.item(at: path) as? PanelCardItem)?.cardView else { continue }
      view.queueSelectionMode = pasteQueue.active
      view.queueKeyboardFocused = path.item == focus
      view.selected = pasteQueue.active
        ? ref(path.item).map { pasteQueue.selectedHashes.contains($0.hash) } ?? false
        : path.item == selected
    }
    syncActiveGifPlayback()
  }
  private func toggleQueueSelection(at index: Int) {
    guard !queueRequestPending, !pasteQueue.selectionBusy, let entry = ref(index) else { return }
    pasteQueue.clearError()
    previews.cancelHover()
    bridge.send("paste-queue-select", ["hash": entry.hash, "activationEpoch": pasteQueue.activationEpoch]) {
      [weak self] result in
      guard let self, !self.closed else { return }
      switch result {
      case .success(let data):
        if let value = data as? [String: Any] { self.applyPasteQueueState(value) }
      case .failure(let error): self.showMessage(error.localizedDescription)
      }
    }
  }
  private func addQueueSelection() {
    guard pasteQueue.active, !pasteQueue.selectedHashes.isEmpty, !queueRequestPending,
      !pasteQueue.selectionBusy, !busyAction else { return }
    pasteQueue.clearError()
    queueRequestPending = true
    refreshQueueSelectionUI()
    bridge.send("paste-queue-add", ["activationEpoch": pasteQueue.activationEpoch]) { [weak self] result in
      guard let self, !self.closed else { return }
      self.queueRequestPending = false
      var message: String?
      switch result {
      case .success(let data):
        if let value = data as? [String: Any] {
          self.applyPasteQueueState(value)
          message = value["error"] as? String
        }
      case .failure(let error): message = error.localizedDescription
      }
      self.refreshQueueSelectionUI()
      if let message {
        self.pasteQueue.reportError(message)
        self.showMessage(message)
      }
    }
  }
  private func refreshUpdateButton() {
    toolbar.setUpdateAction(updateAction,
      enabled: !updateRequestPending && requestedUpdateRevision != updateRevision)
  }
  private func requestUpdate(_ action: PanelUpdateAction) {
    guard !closed, !hiding, window.isVisible, action == updateAction,
      window.attachedSheet == nil, !updateRequestPending, requestedUpdateRevision != updateRevision
    else { return }
    guard action == .restart else { sendUpdate(action); return }
    let revision = updateRevision
    let alert = NSAlert()
    alert.alertStyle = .informational
    alert.messageText = PanelLanguage.text("Update and restart")
    alert.informativeText = PanelLanguage.text("An update is ready. Install it and restart vPaste now?")
    alert.addButton(withTitle: PanelLanguage.text("Update and restart now", english: "Update and restart"))
    alert.addButton(withTitle: PanelLanguage.text("Cancel")).keyEquivalent = "\u{1b}"
    alert.beginSheetModal(for: window) { [weak self] response in
      guard let self, !self.closed, !self.hiding, self.window.isVisible else { return }
      if response == .alertFirstButtonReturn, self.updateAction == .restart,
        self.updateRevision == revision {
        self.sendUpdate(.restart)
      } else {
        self.focus()
      }
    }
  }
  private func sendUpdate(_ action: PanelUpdateAction) {
    updateRequestPending = true
    requestedUpdateRevision = updateRevision
    refreshUpdateButton()
    if bridge.send("update-action", ["updateAction": action.rawValue, "revision": updateRevision],
      completion: { [weak self] result in
        guard let self, !self.closed else { return }
        self.updateRequestPending = false
        if case .failure(let error) = result {
          self.requestedUpdateRevision = nil
          if !self.hiding {
            self.showMessage(PanelLanguage.text("Action failed: {error}").replacingOccurrences(of: "{error}", with: error.localizedDescription))
          }
        } else if action == .appStore {
          self.requestedUpdateRevision = nil
        }
        self.refreshUpdateButton()
      }) == nil {
      updateRequestPending = false
      requestedUpdateRevision = nil
      refreshUpdateButton()
    }
  }
  func present() {
    bridge.send("paste-queue-status") { [weak self] result in
      guard let self, !self.closed, case .success(let data) = result,
        let value = data as? [String: Any] else { return }
      self.applyPasteQueueState(value)
    }
    root.layoutSubtreeIfNeeded()
    if let screen = window.screen {
      let frame = window.frame
      bridge.send("surface", ["frame": [frame.minX - screen.frame.minX,
        screen.frame.maxY - frame.maxY, frame.width, frame.height]])
    }
    // Prepare before ordering the host front, so the first composited frame is
    // already below the clipped surface, just like the existing main panel.
    PanelSlide.prepare(
      backdrop, hidden: !config.sizePreview && config.developerReconfigure != true && !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion)
    if panelDiagnosticsEnabled {
      NSLog("[native-panel] toolbar=%@", toolbar.rendererName)
      NSLog(
        "[native-panel] backdrop=%@ host=%@ expected=%@ movable=%d backgroundMovable=%d scrollers=%d/%d",
        backdrop.materialName, NSStringFromRect(window.frame),
        config.dockedFrame.map { NSStringFromRect($0.rect) } ?? "screen fallback",
        window.isMovable, window.isMovableByWindowBackground,
        scroll.hasHorizontalScroller, scroll.hasVerticalScroller)
    }
    if config.sizePreview {
      window.orderFrontRegardless()
      starting = false
    } else {
      focus()
      if config.developerReconfigure == true { starting = false }
      else { animate(show: true) { [weak self] in self?.starting = false } }
    }
    if onboarding == nil {
      resumeHistory()
      refreshMenuTags()
    }
  }
  private func focus() {
    guard !hiddenForCardDrag else { return }
    // Non-activating ordering keeps the active Space intact (including native
    // fullscreen Spaces) while still granting key focus for keyboard & IME input.
    window.orderFrontRegardless()
    window.makeKeyAndOrderFront(nil)
    if NSApp.isActive {
      // Borderless panels do not automatically become the app's main window.
      window.makeMain()
    }
    window.makeFirstResponder(onboarding == nil ? list : nil)
    synchronizeHistoryIfNeeded()
  }
  func activate(toggle: Bool) -> Bool {
    // Claim the wake so its caller cannot replace the retained drag source.
    if hiddenForCardDrag { return true }
    guard !closed, !hiding, !config.sizePreview else { return false }
    if toggle { dismiss() }
    else if let tabEditor { tabEditor.activate() }
    else { focus() }
    return true
  }
  private func animate(show: Bool, completion: @escaping () -> Void) {
    transition &+= 1
    let id = transition
    let reduced = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    let duration = (show ? config.showDuration : config.hideDuration) / 1000
    let check = panelDiagnosticsEnabled
    if check {
      NSLog(
        "[native-panel] slide=%@ duration=%.3f reduced=%d startY=%.1f host=%@",
        show ? "show" : "hide", duration, reduced,
        backdrop.layer?.presentation()?.frame.origin.y ?? backdrop.frame.origin.y,
        NSStringFromRect(window.frame))
      if !reduced {
        DispatchQueue.main.asyncAfter(deadline: .now() + duration / 2) { [weak self] in
          guard let self, !self.closed, self.transition == id else { return }
          NSLog(
            "[native-panel] slide-mid=%@ contentY=%.1f host=%@",
            show ? "show" : "hide",
            self.backdrop.layer?.presentation()?.frame.origin.y ?? self.backdrop.frame.origin.y,
            NSStringFromRect(self.window.frame))
        }
      }
    }
    PanelSlide.animate(
      backdrop, show: show, duration: duration, curve: show ? config.showCurve : config.hideCurve,
      reduced: reduced
    ) { [weak self] in
      guard let self, !self.closed, self.transition == id else { return }
      if check {
        NSLog(
          "[native-panel] slide-end=%@ contentY=%.1f host=%@", show ? "show" : "hide",
          self.backdrop.frame.origin.y, NSStringFromRect(self.window.frame))
      }
      completion()
    }
  }
  func dismiss(animated: Bool = true) {
    guard !closed, !hiddenForCardDrag else { return }
    gifCoordinator.stop(bumpEpoch: true)
    gifFocusArbiter.resetPointer(clearBaseline: true)
    gifPreviewGate.reset()
    gifScrollIdleWork?.cancel()
    gifScrollIdleWork = nil
    gifScrolling = false
    pendingResumePaste = nil
    pendingSubmit = nil
    removalPendingUndo = false
    pointerRemovalState = nil
    closeTabEditor()
    toolbar.cancelInteraction()
    for view in renderedViews.allObjects { view.stopHoverScroll() }
    if animated {
      guard !hiding else { return }
      hiding = true
      if window.isKeyWindow {
        window.resignKey()
      }
      bridge.setKey(false)
      bridge.send("preview-cancel-pending")
      animate(show: false) { [weak self] in self?.window.close() }
    } else {
      transition &+= 1
      if window.isKeyWindow {
        window.resignKey()
      }
      bridge.setKey(false)
      window.close()
    }
  }
  func windowWillClose(_ notification: Notification) {
    guard !closed else { return }
    gifCoordinator.stop(bumpEpoch: true)
    gifScrollIdleWork?.cancel()
    gifScrollIdleWork = nil
    saveCheckpoint(force: true)
    closed = true
    bridge.setKey(false)
    closeTabEditor()
    generation &+= 1
    removalGeneration &+= 1
    removalRefreshWork?.cancel()
    removalRefreshWork = nil
    removalQueue.removeAll()
    committedRemovals.removeAll()
    removalRequestId = nil
    undoRemovalRequestId = nil
    resumeRequestId = 0
    removalPendingUndo = false
    removalNeedsReconcile = false
    pointerRemovalState = nil
    clearRemovalGhostLayers()
    abandonQuery()
    if let boundsObserver { NotificationCenter.default.removeObserver(boundsObserver) }
    boundsObserver = nil
    applicationFocus?.close()
    applicationFocus = nil
    if let workspaceActivationObserver {
      NSWorkspace.shared.notificationCenter.removeObserver(workspaceActivationObserver)
    }
    workspaceActivationObserver = nil
    if let accessibilityOptionsObserver {
      NSWorkspace.shared.notificationCenter.removeObserver(accessibilityOptionsObserver)
    }
    accessibilityOptionsObserver = nil
    gifPreviewGate.reset()
    gifMenuDepth = 0
    gifFocusArbiter.resetPointer(clearBaseline: true)
    if let globalMouseMonitor { NSEvent.removeMonitor(globalMouseMonitor) }
    globalMouseMonitor = nil
    if let mainRoleObserver { NotificationCenter.default.removeObserver(mainRoleObserver) }
    mainRoleObserver = nil
    if let previewEscapeMonitor { NSEvent.removeMonitor(previewEscapeMonitor) }
    previewEscapeMonitor = nil
    previewWindows.removeAllObjects()
    previews.close()
    pendingPreviewSelection = nil
    pendingPinHash = nil
    onboarding?.model.close()
    onboarding?.removeFromSuperview()
    onboarding = nil
    toolbar.releaseContent()
    finishTabReorder = nil
    queueBar.releaseContent()
    search.delegate = nil
    for view in renderedViews.allObjects { view.releaseContent() }
    renderedViews.removeAllObjects()
    missingCards.removeAll()
    bridge.close()
    media.changed = nil
    media.clear()
    pages.removeAll()
    cards.removeAll()
    pendingPages.removeAll()
    token = nil
    list.dataSource = nil
    list.delegate = nil
    window.delegate = nil
    window.optionChanged = nil
    window.localKeyHandler = nil
    window.keyHandler = nil
    window.pointerHandler = nil
    window.interceptEditorInput = nil
    if panelDiagnosticsEnabled {
      NSLog(
        "[native-panel] closed cards=%d pages=%d decodedBytes=%d", cards.count, pages.count,
        media.decodedBytes)
    }
    if panelController === self { panelController = nil }
  }
  func windowDidBecomeKey(_ notification: Notification) {
    bridge.setKey(window.isKeyWindow)
    if onboarding?.model.state.step == 1 { onboarding?.model.perform("status") }
    syncActiveGifPlayback()
  }
  func windowDidResignKey(_ notification: Notification) {
    gifCoordinator.stop(bumpEpoch: true)
    gifFocusArbiter.resetPointer()
    showQuickHints(false)
    for view in renderedViews.allObjects {
      view.clearQueueHover()
      view.stopHoverScroll()
    }
    pointerRemovalState = nil
    removalPendingUndo = false
    bridge.setKey(false)
    pendingResumePaste = nil
    pendingSubmit = nil
    scheduleFocusLoss()
  }
  private func retainMainAppearanceForPreview(windowNumber number: Int) {
    // AppKit may finish assigning the main role after its key notification.
    // Defer until that event unwinds, and ignore superseded focus handoffs.
    DispatchQueue.main.async { [weak self] in
      guard let self, !self.closed, !self.hiding, NSApp.isActive,
        let preview = NSApp.keyWindow, preview.windowNumber == number else { return }
      self.previewWindows.add(preview)
      self.window.retainMainAppearanceForPreview()
      if panelDiagnosticsEnabled {
        NSLog("[native-panel] preview-focus main=%d key=%d alpha=%.2f",
          self.window.isMainWindow, self.window.isKeyWindow, self.window.alphaValue)
      }
    }
  }
  private func scheduleFocusLoss(forceDuringStart: Bool = false) {
    guard onboarding == nil else { return }
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.08) { [weak self] in
      self?.reportFocusLoss(forceDuringStart: forceDuringStart)
    }
  }
  private func reportFocusLoss(forceDuringStart: Bool = false) {
    guard !closed, !hiding, onboarding == nil, (!starting || forceDuringStart || !NSApp.isActive),
      window.attachedSheet == nil, !dragging,
      PanelTabEditorWindow.allowsParentBlur(editorOpen: tabEditor != nil,
        applicationActive: NSApp.isActive, parentKey: window.isKeyWindow,
        nonActivating: window.styleMask.contains(.nonactivatingPanel))
    else { return }
    if queueButtonPressed {
      blurAfterQueuePress = true
    } else {
      bridge.send("blur")
    }
  }
  private func changeFilter(_ index: Int, revalidatePreview: Bool = false) {
    guard let label = PanelFilterQuery.label(index: index, tabs: tabs) else { return }
    pendingTabSelection = nil
    removalPendingUndo = false
    if !revalidatePreview { previews.clear() }
    pendingPreviewSelection = nil
    filterIndex = index
    filter = label
    let previousHashes = (0..<min(count, 36)).compactMap { ref($0)?.hash }
    toolbar.setSelection(index)
    reload(revalidatePreview: revalidatePreview)
    // WebView animates the new result cards when the filter actually changes
    // them; compare against the first page captured before this reload.
    filterEntryPreviousHashes = previousHashes
    filterEntryPending = !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    if searchEditor == nil { window.makeFirstResponder(list) }
  }
  private func setInfoVisible(_ visible: Bool) {
    infoBar.isHidden = !visible
    infoHeight.constant = visible ? 28 * config.scale : 0
    toolbar.setInfoVisible(diagnosticsVisible)
    root.layoutSubtreeIfNeeded()
    syncListSize()
    scheduleViewport()
  }
  private func showMessage(_ message: String) {
    footer.stringValue = message
    setInfoVisible(true)
    if count == 0 { emptyState.show(title: message, detail: "") }
    endMessage()
    let expiry = DispatchWorkItem { [weak self] in
      guard let self, !self.closed else { return }
      self.messageExpiry = nil
      self.status()
    }
    messageExpiry = expiry
    DispatchQueue.main.asyncAfter(deadline: .now() + 2.5, execute: expiry)
  }
  private func endMessage() {
    messageExpiry?.cancel()
    messageExpiry = nil
  }
  func controlTextDidEndEditing(_ obj: Notification) {
    pendingSubmit = nil
    toolbar.endEmptySearch()
  }
  func controlTextDidChange(_ obj: Notification) {
    gifCoordinator.stop(bumpEpoch: true)
    removalPendingUndo = false
    abandonQuery()
    generation &+= 1
    readyQuery = nil
    previews.clear()
    pendingPreviewSelection = nil
    showQueryLoading()
    if searchEditor?.hasMarkedText() != true { scheduleReload() }
  }
  func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
    if textView.hasMarkedText() { return false }
    if selector == #selector(NSResponder.insertNewline(_:)) {
      submitResult()
      return true
    }
    if selector == #selector(NSResponder.cancelOperation(_:)) {
      escapeSearch()
      return true
    }
    return false
  }
  private func escapeSearch() {
    pendingSubmit = nil
    if !currentQuery.keywords.isEmpty {
      if let editor = searchEditor { editor.string = "" }
      else { search.stringValue = "" }
      reload()
    } else if !search.isHiddenOrHasHiddenAncestor {
      window.makeFirstResponder(list)
      toolbar.endEmptySearch()
    } else { dismiss() }
  }
  private func abandonQuery() {
    menuRequest &+= 1
    if queueKeyboardTarget != nil {
      queueKeyboardTarget = nil
      updateVisibleSelection()
    }
    debounce?.cancel()
    debounce = nil
    queryTimeout?.cancel()
    queryTimeout = nil
    if let queryRequestId { bridge.abandon(queryRequestId) }
    queryRequestId = nil
    loadingQuery = nil
    pendingSubmit = nil
  }
  static func isRepeatedSubmit(_ event: NSEvent?) -> Bool {
    guard let event, event.type == .keyDown else { return false }
    return event.isARepeat
  }
  private func submitResult(_ operation: String = "paste", quickIndex: Int? = nil) {
    guard !busyAction, !hiding, !dragging, searchEditor?.hasMarkedText() != true,
      !Self.isRepeatedSubmit(NSApp.currentEvent) else { return }
    let query = currentQuery
    if !hasCurrentResults, loadingQuery != query { reload() }
    if loadingQuery == query {
      pendingSubmit = (query, operation, quickIndex, searchEditor != nil)
    } else if hasCurrentResults {
      if let quickIndex { select(quickIndex, scroll: true) }
      action(operation, at: quickIndex ?? 0)
    }
  }
  private func showQueryLoading() {
    let title = PanelLanguage.text("Loading history…")
    let detail = count > 0 ? PanelLanguage.text("Previous results are unavailable while searching") : ""
    emptyState.show(title: title, detail: detail, loading: true)
    footer.stringValue = title
  }
  private func queryFailed(_ message: String) {
    abandonQuery()
    readyQuery = nil
    let title = PanelLanguage.text("Could not load history")
    footer.stringValue = title
    emptyState.show(title: title, detail: message, symbol: .failure,
      actionTitle: PanelLanguage.text("Retry")) { [weak self] in
      self?.reload()
    }
  }
  private func scheduleReload() {
    debounce?.cancel()
    let work = DispatchWorkItem { [weak self] in self?.reload() }
    debounce = work
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.18, execute: work)
  }
  private func reload(revalidatePreview: Bool = false) {
    guard !closed, !hiding, onboarding == nil, searchEditor?.hasMarkedText() != true else { return }
    gifCoordinator.stop(bumpEpoch: true)
    gifFocusArbiter.resetPointer()
    gifFocusArbiter.setKeyboardSelection(nil, suppressPointer: false)
    pointerRemovalState = nil
    removalPendingUndo = false
    clearRemovalGhostLayers()
    abandonQuery()
    clearPreviewFeedback()
    tagActionError = nil
    historyActionError = nil
    readyQuery = nil
    let query = currentQuery
    loadingQuery = query
    refreshTabs()
    filterEntryPending = false
    filterEntryPreviousHashes = []
    filterEntryHashes.removeAll()
    filterEntryAnimated.removeAll()
    previews.cancelHover()
    pendingPreviewSelection = nil
    generation &+= 1
    let epoch = generation
    token = nil
    historySyncing = false
    historySyncRequestId = 0
    pendingPinHash = nil
    resumeRequestId = 0
    historyRecovery = false
    lastCheckpointKey = ""
    for view in renderedViews.allObjects { view.releaseContent() }
    renderedViews.removeAllObjects()
    missingCards.removeAll()
    pages.removeAll()
    cards.removeAll()
    pendingPages.removeAll()
    cardRequest = false
    count = 0
    hasMore = false
    terminalCount = nil
    selected = 0
    lastViewport = ""
    media.clear()
    let previousCount = layout.itemCount
    layout.itemCount = 0
    if previousCount > 0 {
      list.deleteItems(at: Set((0..<previousCount).map { IndexPath(item: $0, section: 0) }))
    }
    syncListSize()
    scroll.contentView.scroll(to: .zero)
    showQueryLoading()
    let sentId = bridge.send("open", ["keywords": query.keywords, "label": query.label, "tabId": query.tabId,
      "revalidatePreview": revalidatePreview], onAssigned: { self.queryRequestId = $0 }) { [weak self] result in
      guard let self, self.generation == epoch, !self.closed, !self.hiding,
        self.currentQuery == query, self.searchEditor?.hasMarkedText() != true else { return }
      let openRequestId = self.queryRequestId ?? 0
      let enter = self.pendingSubmit
      self.abandonQuery()
      do {
        var page = try panelDecode(PanelPage.self, result.get())
        if openRequestId > self.removalStateAfter && !self.hasInFlightRemovalWork {
          self.committedRemovals.removeAll()
        } else if !self.removalQueue.isEmpty || !self.committedRemovals.isEmpty {
          page = self.filteringPendingRemovals(from: page)
        }
        self.readyQuery = query
        self.token = page.token
        self.accept(page)
        self.scheduleViewport()
        if let enter, enter.query == query, enter.editing == (self.searchEditor != nil) {
          self.submitResult(enter.operation, quickIndex: enter.quickIndex)
        }
        self.synchronizeHistoryIfNeeded()
      } catch {
        self.filterEntryPending = false
        if revalidatePreview { self.previews.clear() }
        self.queryFailed(error.localizedDescription)
      }
    }
    guard sentId != nil else {
      if revalidatePreview { previews.clear() }
      queryFailed(PanelLanguage.text("The search request could not be sent."))
      return
    }
    guard generation == epoch, loadingQuery == query else { return }
    let timeout = DispatchWorkItem { [weak self] in
      guard let self, self.generation == epoch, self.loadingQuery == query, !self.hiding else { return }
      if revalidatePreview { self.previews.clear() }
      self.queryFailed(PanelLanguage.text("The history request timed out."))
    }
    queryTimeout = timeout
    DispatchQueue.main.asyncAfter(deadline: .now() + 8, execute: timeout)
  }
  private var activeTabId: String {
    if filterIndex == 0 { return "all" }
    if filterIndex == 1 { return "favorite" }
    return tabs.indices.contains(filterIndex - 2) ? tabs[filterIndex - 2].id : "all"
  }
  private func historyCheckpoint() -> [String: Any] {
    let stride = max(1, layout.cardWidth + layout.gap)
    let x = max(0, scroll.contentView.bounds.minX)
    let index = min(max(0, count - 1), Int(floor(x / stride)))
    let desired = range()
    var value: [String: Any] = [
      "tabId": activeTabId, "keywords": currentQuery.keywords, "viewRevision": token?.revision ?? 1,
      "anchorHash": ref(index)?.hash ?? "", "anchorIndex": index,
      "offset": Double(min(0.999999, max(0, (x - CGFloat(index) * stride) / stride))),
      "selectedHash": ref(selected)?.hash ?? "", "start": desired.lowerBound, "end": desired.upperBound,
    ]
    let key = (try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]))
      .flatMap { String(data: $0, encoding: .utf8) } ?? ""
    if key != lastCheckpointKey {
      viewportRevision &+= 1
      lastCheckpointKey = key
    }
    value["viewportRevision"] = viewportRevision
    return value
  }
  private func saveCheckpoint(force: Bool = false) {
    guard !closed, readyQuery == currentQuery, searchEditor?.hasMarkedText() != true,
      !applyingHistory, let token else { return }
    let previous = viewportRevision
    let value = historyCheckpoint()
    if force || previous != viewportRevision {
      bridge.send("history-checkpoint", ["viewId": token.viewId, "checkpoint": value])
    }
  }
  private func resumeHistory() {
    generation &+= 1
    let epoch = generation
    let args: [String: Any] = ["preserveHistory": config.developerReconfigure == true,
      "hash": config.editorReturnHash ?? ""]
    let sentId = bridge.send("history-resume", args, onAssigned: { self.resumeRequestId = $0 }) { [weak self] result in
      guard let self, !self.closed, self.generation == epoch else { return }
      let pending = self.pendingResumePaste
      self.pendingResumePaste = nil
      let resumeId = self.resumeRequestId
      self.resumeRequestId = 0
      do {
        let value = try panelDecode(PanelHistoryPresentation.self, result.get())
        self.tabs = value.tabs
        self.toolbar.setTabs(value.tabs)
        self.filterIndex = value.tabId == "favorite" ? 1 :
          PanelFilterQuery.index(id: value.tabId, tabs: value.tabs) ?? 0
        self.filter = value.label
        self.search.stringValue = value.keywords
        self.toolbar.setSelection(self.filterIndex)
        if !value.keywords.isEmpty { self.toolbar.showSearch() }
        let staleOrDraining = self.hasInFlightRemovalWork || resumeId <= self.removalStateAfter
        if !staleOrDraining {
          self.committedRemovals.removeAll()
          self.removalRefreshWork?.cancel()
          self.removalRefreshWork = nil
          try self.applyHistoryDelta(value.delta)
        } else {
          let filtered = self.filteringPendingRemovals(from: value.delta)
          try self.applyHistoryDelta(filtered, preserveRemovalUndo: true)
          self.historyDirty = true
        }
        self.readyQuery = self.currentQuery
        if let pending, !staleOrDraining, !self.hiding, !self.pasteQueue.active,
          self.window.isKeyWindow, self.searchEditor == nil,
          pending.changeCount == NSPasteboard.general.changeCount {
          self.action("paste", at: pending.index ?? self.selected)
        }
        self.synchronizeHistoryIfNeeded()
      } catch { self.queryFailed(error.localizedDescription) }
    }
    if sentId == nil { resumeRequestId = 0 }
  }
  private func requestHistorySync() {
    guard onboarding == nil else { return }
    historyDirty = true
    synchronizeHistoryIfNeeded()
  }
  private func synchronizeHistoryIfNeeded() {
    guard onboarding == nil, hasCurrentResults, historyDirty, !historySyncing, !dragging, !busyAction,
      !hasInFlightRemovalWork, window.attachedSheet == nil, let token else { return }
    historyDirty = false
    historySyncing = true
    var checkpoint = historyCheckpoint()
    if count > 0, checkpoint["anchorHash"] as? String == "" {
      if !pendingPages.isEmpty {
        historyDirty = true
        historySyncing = false
        return
      }
      // After optimistic deletions near an unloaded page boundary, rebase from head safely.
      checkpoint["anchorIndex"] = 0
      checkpoint["offset"] = 0.0
      checkpoint["anchorHash"] = ref(0)?.hash ?? ""
    }
    let requestedViewport = viewportRevision
    let followPin = pendingPinHash
    let epoch = generation
    let sentId = bridge.send("history-sync", ["viewId": token.viewId, "revision": token.revision,
      "checkpoint": checkpoint, "hash": followPin ?? "", "hashes": historyRecovery ? [] : Array(Set(pages.values.flatMap { $0.map(\.hash) }))],
      onAssigned: { self.historySyncRequestId = $0 }) { [weak self] result in
      guard let self, !self.closed, self.generation == epoch else { return }
      let syncId = self.historySyncRequestId
      self.historySyncing = false
      self.historySyncRequestId = 0
      guard !self.hasInFlightRemovalWork else {
        self.historyDirty = true
        return
      }
      guard syncId > self.removalStateAfter else {
        self.requestHistorySync()
        return
      }
      do {
        let delta = try panelDecode(PanelHistoryDelta.self, result.get())
        _ = self.historyCheckpoint()
        guard self.pendingPinHash == followPin, self.viewportRevision == requestedViewport,
          delta.viewportRevision == requestedViewport else {
          self.requestHistorySync()
          return
        }
        self.committedRemovals.removeAll()
        try self.applyHistoryDelta(delta)
        self.historyRecovery = false
      } catch {
        if !self.historyRecovery {
          self.historyRecovery = true
          self.historyDirty = true
        } else { self.showMessage(error.localizedDescription) }
      }
      self.synchronizeHistoryIfNeeded()
    }
    if sentId == nil {
      historySyncing = false
      historySyncRequestId = 0
    }
  }
  private func applyHistoryDelta(
    _ delta: PanelHistoryDelta, preserveRemovalUndo: Bool = false
  ) throws {
    let next = try delta.merging(pages, token: token)
    let previousSelection = ref(selected)?.hash
    let previousIndex = selected
    let targetX = (CGFloat(delta.anchorIndex) + CGFloat(delta.offset)) * (layout.cardWidth + layout.gap)
    let nextCount = delta.knownCount + (delta.hasMore ? 1 : 0)
    let edits = PanelHistoryEdits(old: pages, new: next, oldCount: layout.itemCount, newCount: nextCount)
    let directRemoval = !preserveRemovalUndo && !delta.full && delta.removalUndo != nil
      && delta.removalUndo != removalUndo
    let duration = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion ? 0 : 0.18
    let oldClipX = scroll.contentView.bounds.minX
    var originalX: [String: CGFloat] = [:]
    var fading: CALayer?
    if directRemoval, duration > 0 {
      // Collection relayout can snap its implicit animations when the extent shrinks.
      for item in list.visibleItems().compactMap({ $0 as? PanelCardItem }) {
        guard let hash = item.cardView.card?.hash, let layer = item.view.layer else { continue }
        let presented = layer.presentation() ?? layer
        originalX[hash] = presented.position.x
        if hash == delta.removedHash, let path = list.indexPath(for: item),
          edits.removed.contains(path), let parent = layer.superlayer,
          let image = item.cardView.dragPreviewImage()?.representations.first as? NSBitmapImageRep {
          let ghost = CALayer()
          ghost.frame = presented.frame
          ghost.contents = image.cgImage
          ghost.name = "history-removal"
          parent.addSublayer(ghost)
          fading = ghost
        }
      }
    }
    applyingHistory = true
    defer { applyingHistory = false }
    generation &+= 1
    pageEpoch &+= 1
    pendingPages.removeAll()
    cardRequest = false
    pages = next
    token = delta.token
    count = delta.knownCount
    hasMore = delta.hasMore
    terminalCount = hasMore ? nil : count
    selected = delta.selectedIndex
    if directRemoval, let previousSelection, previousSelection == delta.removedHash,
      !containsRecord(previousSelection) {
      selected = min(previousIndex, max(0, count - 1))
    }
    var scrollTargetX = targetX
    if let pinHash = pendingPinHash {
      pendingPinHash = nil
      if let pinIndex = PanelHistoryPages.index(of: pinHash, in: next, count: nextCount) {
        selected = pinIndex
        let frame =
          layout.layoutAttributesForItem(at: IndexPath(item: pinIndex, section: 0))?.frame ?? .zero
        let viewportWidth = scroll.contentView.bounds.width
        if frame.minX < scrollTargetX {
          scrollTargetX = frame.minX - layout.inset
        } else if frame.maxX > scrollTargetX + viewportWidth {
          scrollTargetX = frame.maxX - viewportWidth + layout.inset
        }
      }
    }
    if !preserveRemovalUndo {
      removalUndo = delta.removalUndo
    }
    updateHistoryRemovalUndoUI()
    for hash in delta.invalidated {
      cards.removeValue(forKey: hash)
      missingCards.remove(hash)
    }
    if delta.resourcesChanged { media.clear() }
    if previousSelection != ref(selected)?.hash {
      clearPreviewFeedback()
      pendingPreviewSelection = (selected, 0)
    } else if let pending = pendingPreviewSelection {
      pendingPreviewSelection = (selected, pending.direction)
    }
    if !edits.removed.isEmpty || !edits.inserted.isEmpty {
      NSAnimationContext.runAnimationGroup { context in
        context.duration = directRemoval ? 0 : duration
        list.performBatchUpdates {
          layout.itemCount = nextCount
          list.deleteItems(at: edits.removed)
          list.insertItems(at: edits.inserted)
        }
      }
      syncListSize()
    }
    let x = min(max(0, scrollTargetX), max(0, list.bounds.width - scroll.contentView.bounds.width))
    if abs(x - scroll.contentView.bounds.minX) >= 0.5 {
      scroll.contentView.scroll(to: NSPoint(x: x, y: 0))
      scroll.reflectScrolledClipView(scroll.contentView)
    }
    for path in list.indexPathsForVisibleItems() {
      if let item = list.item(at: path) as? PanelCardItem,
        let shown = item.cardView.card?.hash, shown != ref(path.item)?.hash
      {
        configure(item, index: path.item)
      }
    }
    let removedHash = delta.removedHash
    let pointerState = pointerRemovalState
    let settlePointer = { [weak self] in
      if let removedHash, let pointerState, pointerState.hash == removedHash {
        self?.settleRemovalPointer(hash: removedHash, sequence: pointerState.sequence)
      }
    }
    if directRemoval, duration > 0 {
      animateHistoryRemoval(from: originalX, offset: x - oldClipX, fading: fading, duration: duration,
        completion: settlePointer)
    }
    updateVisibleSelection()
    showResultState()
    lastViewport = ""
    lastCheckpointKey = ""
    viewportRevision = max(viewportRevision, delta.viewportRevision)
    refreshSelectedPreview()
    status()
    scheduleViewport()
    if directRemoval, duration == 0 { settlePointer() }
  }
  private func settleRemovalPointer(hash: String, sequence: UInt64) {
    guard let state = pointerRemovalState, state.hash == hash, state.sequence == sequence else { return }
    pointerRemovalState = nil
    guard !closed, !hiding, hasCurrentResults, !dragging, !pasteQueue.active, window.isKeyWindow,
      window.attachedSheet == nil, !(window.firstResponder is NSTextView) else { return }
    let point = list.convert(window.mouseLocationOutsideOfEventStream, from: nil)
    guard list.visibleRect.contains(point), let path = list.indexPathForItem(at: point),
      let item = list.item(at: path) as? PanelCardItem, let visibleHash = item.cardView.card?.hash,
      visibleHash == ref(path.item)?.hash else { return }
    select(path.item, scroll: false)
  }
  private func clearRemovalGhostLayers() {
    for ghost in removalGhostLayers { ghost.removeFromSuperlayer() }
    removalGhostLayers.removeAll()
  }
  private func animateHistoryRemoval(
    from positions: [String: CGFloat], offset: CGFloat, fading: CALayer?, duration: TimeInterval,
    completion: @escaping @MainActor () -> Void
  ) {
    if let fading { removalGhostLayers.append(fading) }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    CATransaction.setCompletionBlock { [weak self] in
      MainActor.assumeIsolated {
        if let fading {
          fading.removeFromSuperlayer()
          self?.removalGhostLayers.removeAll { $0 === fading }
        }
        completion()
      }
    }
    if let fading {
      fading.position.x += offset
      fading.opacity = 0
      let fade = CABasicAnimation(keyPath: "opacity")
      fade.fromValue = 1
      fade.toValue = 0
      fade.duration = duration
      fading.add(fade, forKey: "opacity")
    }
    for item in list.visibleItems().compactMap({ $0 as? PanelCardItem }) {
      guard let hash = item.cardView.card?.hash, let start = positions[hash],
        let layer = item.view.layer, abs(start + offset - layer.position.x) > 0.5 else { continue }
      let motion = CABasicAnimation(keyPath: "position.x")
      motion.fromValue = start + offset
      motion.toValue = layer.position.x
      motion.duration = duration
      motion.timingFunction = CAMediaTimingFunction(name: .easeOut)
      layer.add(motion, forKey: PanelCardItem.removalMotionKey)
    }
    CATransaction.commit()
  }
  private func accept(_ page: PanelPage) {
    if filterEntryPending, page.pageIndex == 0 {
      filterEntryPending = false
      let hashes = page.items.map(\.hash)
      if hashes != filterEntryPreviousHashes {
        filterEntrySequence &+= 1
        filterEntryHashes = Set(hashes)
        filterEntryAnimated.removeAll()
      }
    }
    let previousTrack = count + (hasMore ? 1 : 0)
    let previousPage = pages.updateValue(page.items, forKey: page.pageIndex)
    count = max(count, page.startIndex + page.items.count)
    if !page.hasMore { terminalCount = page.knownCount }
    if let terminalCount {
      count = terminalCount
      hasMore = false
    } else {
      hasMore = true
    }
    layout.itemCount = count + (hasMore ? 1 : 0)
    if layout.itemCount > previousTrack {
      list.insertItems(at: Set((previousTrack..<layout.itemCount).map { IndexPath(item: $0, section: 0) }))
    } else if layout.itemCount < previousTrack {
      list.deleteItems(at: Set((layout.itemCount..<previousTrack).map { IndexPath(item: $0, section: 0) }))
    }
    syncListSize()
    for path in list.indexPathsForVisibleItems() {
      let slot = path.item % 36
      let previousHash = previousPage.flatMap { $0.indices.contains(slot) ? $0[slot].hash : nil }
      if path.item / 36 == page.pageIndex, previousHash != ref(path.item)?.hash,
        let item = list.item(at: path) as? PanelCardItem
      {
        configure(item, index: path.item)
      }
    }
    showResultState()
    refreshSelectedPreview()
    status()
  }
  private func showResultState() {
    guard count == 0 else { emptyState.hide(); return }
    if currentQuery.keywords.isEmpty && activeTabId == "all" {
      emptyState.show(title: PanelLanguage.text("No clipboard history yet"),
        detail: PanelLanguage.text("Copy something in another app to get started."))
      return
    }
    emptyState.show(title: PanelLanguage.text("No matching history"),
      detail: PanelLanguage.text("Try another search or filter."),
      symbol: currentQuery.keywords.isEmpty && activeTabId == "favorite" ? .favorites : .search,
      actionTitle: PanelLanguage.text("Clear search and filters")) { [weak self] in
        guard let self else { return }
        self.searchEditor?.string = ""
        self.search.stringValue = ""
        self.changeFilter(0)
      }
  }
  private func syncListSize() {
    let viewport = scroll.contentView.bounds.size
    guard viewport.width > 0, viewport.height > 0 else { return }
    layout.viewportSize = viewport
    layout.invalidateLayout()
    // AppKit must know the full document extent, independently of its item cache.
    // The layout still creates attributes and views only around the visible rect.
    let extent = layout.collectionViewContentSize
    if list.frame.size != extent { list.setFrameSize(extent) }
    scroll.reflectScrolledClipView(scroll.contentView)
  }
  private func ref(_ index: Int) -> PanelRef? {
    guard index >= 0, let page = pages[index / 36], index % 36 < page.count else { return nil }
    return page[index % 36]
  }
  func collectionView(_ collectionView: NSCollectionView, numberOfItemsInSection section: Int)
    -> Int
  { count + (hasMore ? 1 : 0) }
  func numberOfSections(in collectionView: NSCollectionView) -> Int { 1 }
  func collectionView(
    _ collectionView: NSCollectionView, itemForRepresentedObjectAt indexPath: IndexPath
  ) -> NSCollectionViewItem {
    let item =
      collectionView.makeItem(withIdentifier: NSUserInterfaceItemIdentifier("card"), for: indexPath)
      as! PanelCardItem
    configure(item, index: indexPath.item)
    scheduleViewport()
    return item
  }
  private func configure(_ item: PanelCardItem, index: Int) {
    let entry = ref(index)
    let card = entry.flatMap { cards[$0.hash] }
    let view = item.cardView
    renderedViews.add(view)
    view.configure(
      card, placeholder: PanelLanguage.text("Loading…"), media: media, scale: config.scale,
      query: search.stringValue, selected: pasteQueue.active
        ? entry.map { pasteQueue.selectedHashes.contains($0.hash) } ?? false : index == selected,
      linkAutoPreview: config.isLinkAutoPreviewEnabled)
    view.setQuickHint(showingQuickHints ? index : nil)
    view.queueSelectionMode = pasteQueue.active
    view.queueKeyboardFocused = index == queueKeyboardIndex
    if let hash = entry?.hash, filterEntryHashes.contains(hash), !filterEntryAnimated.contains(hash) {
      filterEntryAnimated.insert(hash)
      view.playFilterEntry(sequence: filterEntrySequence, hash: hash, index: index)
    }
    view.singleClick = config.mousePasteMode == "single"
    // Incremental layout can move an existing card without configuring it again.
    let liveIndex = { [weak self, weak item] () -> Int? in
      guard let self, let item, let entry, let path = self.list.indexPath(for: item),
        self.ref(path.item)?.hash == entry.hash else { return nil }
      return path.item
    }
    view.select = { [weak self] in
      if let index = liveIndex() { self?.select(index, scroll: false) }
    }
    view.togglePin = { [weak self] in
      if let index = liveIndex() { self?.togglePin(at: index) }
    }
    let previewItem = entry.map { PanelPreviewItem(hash: $0.hash, itemType: $0.itemType) }
    view.hoverEntered = { [weak self] in
      guard let self else { return }
      // 仅记录当前指针基线，严禁在 mouseEntered / 列表重挂 / 静止光标下解除键盘抑制或抢夺焦点。
      self.gifFocusArbiter.notePointerEntered(at: self.window.mouseLocationOutsideOfEventStream)
    }
    view.pointerMoved = { [weak self] location in
      guard let self, let index = liveIndex(), let previewItem, !self.pasteQueue.active,
        !self.dragging, !self.busyAction, self.gifMenuDepth == 0,
        self.window.attachedSheet == nil else { return }
      // 必须先通过 >= 2pt 真实位移滤抖才解除键盘抑制并更新悬停播放目标，绝不覆盖独立键盘选中。
      guard self.gifFocusArbiter.notePointerMoved(to: previewItem.hash, at: location) else { return }
      self.select(index, scroll: false)
      self.previews.enter(previewItem)
      self.syncActiveGifPlayback()
    }
    view.hoverLeft = { [weak self] in
      if let previewItem {
        self?.previews.leave(previewItem)
        self?.gifFocusArbiter.notePointerExited(hash: previewItem.hash)
        self?.syncActiveGifPlayback()
      }
    }
    view.activate = { [weak self] in
      guard let index = liveIndex() else { return }
      self?.action("paste", at: index)
    }
    view.requestMenu = { [weak self] point in
      guard let index = liveIndex() else { return }
      self?.openContextMenu(at: index, point: point)
    }
    view.prepareDrag = { [weak self] completion in
      guard let self, !self.pasteQueue.active, let index = liveIndex(),
        let hash = self.ref(index)?.hash else { return }
      self.gifCoordinator.stop(bumpEpoch: true)
      self.dragging = true
      self.removalPendingUndo = false
      self.heldHash = hash
      self.bridge.send("drag", ["hash": hash]) { [weak self] result in
        guard let self, !self.closed else { return }
        if case .success(let value) = result, let value = value as? [String: Any] {
          completion(value)
        } else {
          self.finishDragging()
          self.showMessage(PanelLanguage.text("Drag could not start"))
        }
      }
    }
    view.dragMoved = { [weak self] in self?.hideForCardDrag(at: $0) }
    view.dragEnded = { [weak self] in self?.finishDragging() }
  }
  private func hideForCardDrag(at screenPoint: NSPoint) {
    guard !closed, !hiding, window.isVisible, !window.frame.contains(screenPoint) else { return }
    gifCoordinator.stop(bumpEpoch: true)
    gifFocusArbiter.resetPointer()
    hiddenForCardDrag = true
    hiding = true
    removalPendingUndo = false
    pointerRemovalState = nil
    // Closing now would release the source view while AppKit is still dragging it.
    window.orderOut(nil)
    bridge.setKey(false)
  }
  private func finishDragging() {
    dragging = false
    heldHash = nil
    if hiddenForCardDrag {
      hiddenForCardDrag = false
      dismiss(animated: false)
      return
    }
    scheduleViewport()
    synchronizeHistoryIfNeeded()
  }
  func collectionView(
    _ collectionView: NSCollectionView, willDisplay item: NSCollectionViewItem,
    forRepresentedObjectAt indexPath: IndexPath
  ) {
    if let item = item as? PanelCardItem { configure(item, index: indexPath.item) }
    scheduleViewport()
  }
  func collectionView(
    _ collectionView: NSCollectionView, didEndDisplaying item: NSCollectionViewItem,
    forRepresentedObjectAt indexPath: IndexPath
  ) {
    let view = (item as? PanelCardItem)?.cardView
    if let hash = view?.card?.hash {
      gifCoordinator.stopIfOwning(hash: hash)
      gifFocusArbiter.notePointerExited(hash: hash)
    }
    if view?.card?.hash != heldHash { view?.releaseContent() }
  }

  private func handleAccessibilityDisplayOptionsChanged() {
    let increasedContrast = NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast
    let reduceMotion = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    for view in renderedViews.allObjects {
      view.updateDisplayOptions(increasedContrast: increasedContrast, reduceMotion: reduceMotion)
    }
    if reduceMotion {
      gifCoordinator.stop(bumpEpoch: true)
    }
    syncActiveGifPlayback()
  }

  private func handleScrollBoundsChanged() {
    gifScrolling = true
    gifCoordinator.stop(bumpEpoch: false)
    gifScrollIdleWork?.cancel()
    let work = DispatchWorkItem { [weak self] in
      MainActor.assumeIsolated {
        guard let self, !self.closed else { return }
        self.gifScrolling = false
        self.syncActiveGifPlayback()
      }
    }
    gifScrollIdleWork = work
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.14, execute: work)
  }

  private var hasVisiblePreviewWindow: Bool {
    gifPreviewGate.isBlocked || pdfWindowNumber != nil || previewWindows.allObjects.contains { $0.isVisible }
  }

  private var canPlayGifNow: Bool {
    guard !closed, !hiding, !hiddenForCardDrag else { return false }
    guard window.isVisible, window.isKeyWindow else { return false }
    guard !pasteQueue.active else { return false }
    guard onboarding == nil, !dragging, !busyAction, window.attachedSheet == nil, tabEditor == nil else {
      return false
    }
    guard !gifScrolling, gifMenuDepth == 0, !hasVisiblePreviewWindow else { return false }
    guard hasCurrentResults, !applyingHistory, searchEditor == nil else { return false }
    guard !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion else { return false }
    return true
  }

  // 全主面板单活跃 GIF 焦点同步：严格校验真实可视区相交、后端 allowsGifAutoPlay 与全部阻断守卫。
  private func syncActiveGifPlayback() {
    guard canPlayGifNow else {
      gifCoordinator.stop(bumpEpoch: false)
      return
    }
    // 若尚未记录独立键选（如刚打开面板尚未按键）则以当前 selected 补齐基线，不覆盖已有独立键选。
    if gifFocusArbiter.keyboardSelectedHash == nil {
      gifFocusArbiter.setKeyboardSelection(ref(selected)?.hash, suppressPointer: false)
    }
    let candidateHash = gifFocusArbiter.resolvedHash
    guard let candidateHash, let card = cards[candidateHash], card.allowsGifAutoPlay else {
      gifCoordinator.stop(bumpEpoch: false)
      return
    }
    let visibleBounds = scroll.contentView.bounds
    for path in list.indexPathsForVisibleItems() {
      guard ref(path.item)?.hash == candidateHash,
        let item = list.item(at: path) as? PanelCardItem
      else { continue }
      let view = item.cardView
      guard view.card?.hash == candidateHash else { continue }
      let itemFrame = layout.layoutAttributesForItem(at: path)?.frame ?? view.frame
      // 必须与真实可视区相交，排除仅处于预取区内的卡片。
      guard itemFrame.intersects(visibleBounds) else {
        gifCoordinator.stop(bumpEpoch: false)
        return
      }
      gifCoordinator.update(
        target: PanelGifCoordinator.Target(hash: candidateHash, path: card.animationPath, pixels: 480),
        view: view,
        allowed: true)
      return
    }
    gifCoordinator.stop(bumpEpoch: false)
  }
  private func scheduleViewport() {
    guard !viewportScheduled, !closed else { return }
    viewportScheduled = true
    DispatchQueue.main.async { [weak self] in
      self?.viewportScheduled = false
      self?.updateViewport()
    }
  }
  private func range() -> Range<Int> {
    let x = scroll.contentView.bounds.minX
    let start = min(
      count, max(0, Int(floor((x - layout.inset) / (layout.cardWidth + layout.gap))) - 2))
    let end = min(
      count, Int(ceil((x + scroll.contentView.bounds.width) / (layout.cardWidth + layout.gap))) + 2)
    return start..<max(start, end)
  }
  private func updateViewport() {
    guard hasCurrentResults, !applyingHistory, let token, count > 0 else { return }
    if layout.viewportSize != scroll.contentView.bounds.size { syncListSize() }
    let desired = range()
    let epoch = generation
    let requestEpoch = pageEpoch
    let first = desired.lowerBound / 36
    let last = max(desired.lowerBound, desired.upperBound - 1) / 36
    var needed = Set(first...last)
    if hasMore && desired.upperBound >= count - 4 { needed.insert(count / 36) }
    if !hasPendingHistoryRemoval {
      for page in needed.sorted() where pages[page] == nil && !pendingPages.contains(page) {
        if pendingPages.count >= 2 { break }
        pendingPages.insert(page)
        bridge.send("page", ["viewId": token.viewId, "revision": token.revision, "page": page]) {
          [weak self] result in
          guard let self, self.generation == epoch, self.pageEpoch == requestEpoch,
            !self.closed
          else { return }
          self.pendingPages.remove(page)
          do {
            self.accept(try panelDecode(PanelPage.self, result.get()))
            self.scheduleViewport()
            self.synchronizeHistoryIfNeeded()
          } catch { self.handleHistoryReadError(error) }
        }
      }
    }
    let keepPages = Set(max(0, first - 1)...last + 1)
    pages = pages.filter { keepPages.contains($0.key) }
    var hashes = Set(desired.compactMap { ref($0)?.hash })
    if let heldHash { hashes.insert(heldHash) }
    cards = cards.filter { hashes.contains($0.key) }
    missingCards.formIntersection(hashes)
    for view in renderedViews.allObjects {
      if let hash = view.card?.hash, !hashes.contains(hash) { view.releaseContent() }
    }
    let viewport = "\(desired.lowerBound):\(desired.upperBound)"
    saveCheckpoint()
    if viewport != lastViewport {
      lastViewport = viewport
      bridge.send(
        "viewport",
        [
          "viewId": token.viewId, "revision": token.revision, "start": desired.lowerBound,
          "end": desired.upperBound,
        ])
    }
    guard !cardRequest else {
      status()
      return
    }
    let missing = desired.compactMap { ref($0)?.hash }.filter {
      cards[$0] == nil && !missingCards.contains($0)
    }
    guard !missing.isEmpty else {
      status()
      return
    }
    cardRequest = true
    let pixels = layout.cardWidth * (window.screen?.backingScaleFactor ?? 2)
    let width = pixels <= 240 ? 240 : pixels <= 480 ? 480 : 720
    let requested = Array(missing.prefix(24))
    bridge.send(
      "cards",
      [
        "viewId": token.viewId, "revision": token.revision, "hashes": requested,
        "width": width,
      ]
    ) { [weak self] result in
      guard let self, self.generation == epoch, !self.closed else { return }
      self.cardRequest = false
      do {
        let response = try panelDecode(PanelCards.self, result.get())
        let wanted = Set(self.range().compactMap { self.ref($0)?.hash })
        let returned = Set(response.cards.map(\.hash))
        for hash in requested where wanted.contains(hash) && !returned.contains(hash) {
          self.missingCards.insert(hash)
        }
        for card in response.cards where wanted.contains(card.hash) { self.cards[card.hash] = card }
        for index in self.list.indexPathsForVisibleItems() {
          if let hash = self.ref(index.item)?.hash, returned.contains(hash),
            let item = self.list.item(at: index) as? PanelCardItem
          {
            self.configure(item, index: index.item)
          }
        }
        self.syncActiveGifPlayback()
        // A vanished record must not cause an endless payload-request loop.
        if response.cards.isEmpty && requested.contains(where: { wanted.contains($0) }) {
          self.showMessage(PanelLanguage.text("History changed. Refresh to reload."))
        } else {
          self.scheduleViewport()
        }
      } catch { self.handleHistoryReadError(error) }
    }
  }
  private func handleHistoryReadError(_ error: Error) {
    if error.localizedDescription.contains("history view expired") { requestHistorySync() }
    else { showMessage(error.localizedDescription) }
  }
  private func status() {
    if panelDiagnosticsEnabled {
      let diagnostic =
        "items=\(count) selected=\(selected) frame=\(list.frame) bounds=\(list.bounds) clip=\(scroll.contentView.bounds) extent=\(layout.collectionViewContentSize)"
      if diagnostic != lastDiagnostic {
        NSLog("[native-panel] %@", diagnostic)
        lastDiagnostic = diagnostic
      }
    }

    if let error = pasteQueue.error ?? historyActionError ?? tagActionError ?? previewError {
      footer.stringValue = error
      showingError = true
      return
    }
    if showingError { showingError = false; endMessage() }
    if !diagnosticsVisible {
      if messageExpiry == nil, !infoBar.isHidden { setInfoVisible(false) }
      if !infoBar.isHidden { return }
    }
    if count == 0 {
      footer.stringValue = PanelLanguage.text("No matching history")
      return
    }
    footer.stringValue =
      PanelLanguage.text("Native preview · ") + "\(count)\(hasMore ? "+" : "") · "
      + PanelLanguage.text("resident cards: ") + "\(cards.count) · "
      + PanelLanguage.text("decoded images: ")
      + String(format: "%.1f MiB", Double(media.decodedBytes) / 1_048_576)
      + (pasteQueue.active
        ? PanelLanguage.text(" · Enter select · Space preview · Esc close")
        : PanelLanguage.text(" · Enter paste · ⌘C copy · Space preview · Esc close"))
  }
  private func clearPreviewFeedback() {
    if let previewRequestId { bridge.abandon(previewRequestId) }
    previewRequestId = nil
    guard previewError != nil else { return }
    previewError = nil
    status()
  }
  private func refreshSelectedPreview() {
    if pasteQueue.active { pendingPreviewSelection = nil; return }
    guard let pending = pendingPreviewSelection, pending.index == selected,
      let entry = ref(selected) else { return }
    pendingPreviewSelection = nil
    previews.selection(PanelPreviewItem(hash: entry.hash, itemType: entry.itemType), direction: pending.direction)
  }
  private var queueKeyboardIndex: Int? {
    guard pasteQueue.active, let queueKeyboardTarget, ref(selected)?.hash == queueKeyboardTarget else { return nil }
    return selected
  }
  private func select(_ index: Int, scroll shouldScroll: Bool) {
    if shouldScroll {
      pointerRemovalState = nil
    }
    guard index >= 0, index < count else { return }
    let previous = selected
    selected = index
    if shouldScroll {
      // 键盘方向键切换：独立更新键选卡并开启指针静止抑制态，静止光标不抢回播放权。
      gifFocusArbiter.setKeyboardSelection(ref(index)?.hash, suppressPointer: true)
    }
    if pasteQueue.active { queueKeyboardTarget = hasCurrentResults ? ref(index)?.hash : nil }
    if index != previous {
      clearPreviewFeedback()
      pendingPreviewSelection = (index, shouldScroll ? (index > previous ? 1 : -1) : 0)
      refreshSelectedPreview()
    }
    updateVisibleSelection()
    if shouldScroll {
      let frame =
        layout.layoutAttributesForItem(at: IndexPath(item: index, section: 0))?.frame ?? .zero
      var point = scroll.contentView.bounds.origin
      if frame.minX < point.x {
        point.x = frame.minX - layout.inset
      } else if frame.maxX > point.x + scroll.contentView.bounds.width {
        point.x = frame.maxX - scroll.contentView.bounds.width + layout.inset
      }
      point.x = max(0, min(point.x, max(0, list.bounds.width - scroll.contentView.bounds.width)))
      scroll.contentView.scroll(to: point)
      scroll.reflectScrolledClipView(scroll.contentView)
    }
    scheduleViewport()
  }
  private func showQuickHints(_ held: Bool) {
    let show = held && (config.quickInputEnabled ?? true) && onboarding == nil && window.attachedSheet == nil
    guard showingQuickHints != show else { return }
    showingQuickHints = show
    toolbar.setShortcutHintsVisible(show)
    for path in list.indexPathsForVisibleItems() {
      (list.item(at: path) as? PanelCardItem)?.cardView.setQuickHint(show ? path.item : nil)
    }
  }
  private func localKey(_ event: NSEvent) -> Bool {
    guard onboarding == nil, !dragging, window.attachedSheet == nil, !hiding, !closed,
      !(window.firstResponder is NSTextView) || searchEditor != nil,
      searchEditor?.hasMarkedText() != true else { return false }
    let flags = event.modifierFlags.intersection([.command, .option, .control, .shift])
    let character = event.charactersIgnoringModifiers?.lowercased()
    if character == "f", flags == .control || flags == .command { return key(event) }
    if flags == .command, let character,
      (searchEditor != nil ? ["a", "c", "v", "x", "z"] : ["c", "z"]).contains(character) {
      return false
    }
    if searchEditor != nil, flags == [.command, .shift], character == "z" { return false }
    guard let local = PanelLocalAction.resolve(event.keyCode, event.modifierFlags,
      character: character, repeated: event.isARepeat,
      quickInput: config.quickInputEnabled ?? true, plain: config.plainTextShortcut) else {
      // A collapsed toolbar can leave the window itself as the list's responder.
      return [36, 76].contains(event.keyCode) && (window.firstResponder === window
        || window.firstResponder === list) && key(event)
    }
    switch local {
    case .filter(let index):
      if index != filterIndex { changeFilter(index) }
    case .quick(let index):
      if resumeRequestId != 0 { return deferResumePaste(index) }
      guard !historySyncing, !busyAction else { return false }
      submitResult(quickIndex: index)
    case .plain:
      if searchEditor != nil { submitResult("paste-plain") }
      else if !pasteQueue.active || queueKeyboardIndex != nil { action("paste-plain", at: selected) }
    }
    return true
  }
  private func deferResumePaste(_ index: Int?) -> Bool {
    guard !pasteQueue.active, searchEditor == nil, !busyAction, !hiding else { return false }
    pendingResumePaste = (index, NSPasteboard.general.changeCount)
    return true
  }
  private func key(_ event: NSEvent) -> Bool {
    if let intro = onboarding {
      if event.keyCode == 53 { intro.model.perform("cancel"); return true }
      if [36, 76].contains(event.keyCode), intro.model.state.step > 0 {
        intro.model.perform(intro.model.state.step == 3 ? "finish" : "next"); return true
      }
      return event.modifierFlags.intersection([.command, .option, .control]).isEmpty
    }
    guard !dragging, window.attachedSheet == nil, searchEditor?.hasMarkedText() != true else { return false }
    if event.keyCode == 48 && event.modifierFlags.contains(.control)
      && !event.modifierFlags.contains(.command) && !event.modifierFlags.contains(.option) {
      let total = PanelFilterQuery.count(tabs: tabs)
      changeFilter((filterIndex + (event.modifierFlags.contains(.shift) ? -1 : 1) + total) % total)
      return true
    }
    if event.modifierFlags.contains(.command) || event.modifierFlags.contains(.control),
      event.charactersIgnoringModifiers?.lowercased() == "f" {
      toolbar.beginSearch()
      return true
    }
    if event.modifierFlags.contains(.command) {
      if event.charactersIgnoringModifiers?.lowercased() == "z",
        window.isKeyWindow, event.window === window, !(window.firstResponder is NSTextView),
        !event.isARepeat, event.modifierFlags.intersection([.shift, .option, .control]).isEmpty {
        return undoHistoryDeletion()
      }
      if event.charactersIgnoringModifiers?.lowercased() == "c" {
        guard event.modifierFlags.intersection([.shift, .option, .control]).isEmpty
        else { return false }
        action("copy", at: selected)
        return true
      }
      if event.charactersIgnoringModifiers?.lowercased() == "r" {
        reload()
        return true
      }
    }
    switch event.keyCode {
    case 53:
      escapeSearch()
      return true
    case 123:
      select(max(0, selected - 1), scroll: true)
      return true
    case 124:
      select(min(count - 1, selected + 1), scroll: true)
      return true
    case 125:
      openContextMenu(at: selected, point: nil)
      return true
    case 36, 76:
      if resumeRequestId != 0 { return deferResumePaste(nil) }
      if !pasteQueue.active || queueKeyboardIndex != nil { action("paste", at: selected) }
      return true
    case 48 where config.tabQuickSelectEnabled:
      select(max(0, min(count - 1, selected + (event.modifierFlags.contains(.shift) ? -1 : 1))), scroll: true)
      return true
    case 49:
      if !event.isARepeat, let entry = ref(selected) {
        previews.toggle(PanelPreviewItem(hash: entry.hash, itemType: entry.itemType))
      }
      return true
    case 51, 117, 120:
      guard !(window.firstResponder is NSTextView), !event.isARepeat,
        event.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty,
        let entry = ref(selected) else { return false }
      if event.keyCode == 120 {
        guard hasCurrentResults, PanelContextMenu.isEditableText(entry.itemType) else { return false }
        menuRun("edit", ["hash": entry.hash], success: nil, reload: false)
      } else {
        deleteRecord(entry.hash, preferredIndex: selected)
      }
      return true
    default:
      if window.isKeyWindow, event.window === window, !(window.firstResponder is NSTextView),
        (window.firstResponder as? NSTextInputClient)?.hasMarkedText() != true,
        searchEditor == nil, !pasteQueue.active, hasCurrentResults,
        !event.isARepeat,
        event.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty,
        event.charactersIgnoringModifiers?.lowercased() == "p" {
        togglePin(at: selected)
        return true
      }
      return false
    }
  }
  private func action(_ operation: String, at index: Int) {
    guard !busyAction, let entry = ref(index) else { return }
    let paste = operation == "paste" || operation == "paste-plain"
    if paste, !hasCurrentResults { return }
    let hash = entry.hash
    if paste && pasteQueue.active {
      toggleQueueSelection(at: index)
      return
    }
    perform(operation, hash: hash)
  }
  private func perform(_ operation: String, hash: String) {
    busyAction = true
    updateHistoryRemovalUndoUI()
    let plain = operation == "paste-plain"
    let op = plain ? "paste" : operation
    if bridge.send(op, ["hash": hash, "plain": plain], completion: { [weak self] result in
      guard let self, !self.closed else { return }
      self.busyAction = false
      self.updateHistoryRemovalUndoUI()
      defer { self.synchronizeHistoryIfNeeded() }
      switch result {
      case .failure(let error): self.showMessage(error.localizedDescription)
      case .success(let data):
        if let value = data as? [String: Any], value["selectedHashes"] != nil {
          self.applyPasteQueueState(value)
          return
        }
        self.showMessage(PanelLanguage.text("Copied to clipboard"))
      }
    }) == nil {
      busyAction = false
      updateHistoryRemovalUndoUI()
      showMessage(PanelLanguage.text("Could not send the clipboard action."))
    }
  }

  private func updateHistoryRemovalUndoUI() {
    let available = removalUndo != nil
    let enabled = available && !hasInFlightRemovalWork && !busyAction
    toolbar.setHistoryUndoAvailable(available, enabled: enabled)
  }

  private func filteringPendingRemovals(from page: PanelPage) -> PanelPage {
    let excluded = removalQueue + committedRemovals
    guard !excluded.isEmpty else { return page }
    let filtered = page.items.filter { entry in !excluded.contains(where: { $0.matches(entry) }) }
    let dropped = page.items.count - filtered.count
    guard dropped > 0 else { return page }
    let clampedCount = page.startIndex + filtered.count
    let hasTrailingSlots = page.hasMore || page.knownCount > clampedCount
    return PanelPage(
      token: page.token, pageIndex: page.pageIndex, startIndex: page.startIndex,
      items: filtered,
      knownCount: hasTrailingSlots ? clampedCount : max(clampedCount, page.knownCount - dropped),
      hasMore: hasTrailingSlots ? false : page.hasMore)
  }

  private func filteringPendingRemovals(from delta: PanelHistoryDelta) -> PanelHistoryDelta {
    let excluded = removalQueue + committedRemovals
    guard !excluded.isEmpty else { return delta }
    var known: [String: PanelRef] = [:]
    if !delta.full {
      for item in pages.values.flatMap({ $0 }) { known[item.hash] = item }
    }
    for item in delta.refs { known[item.hash] = item }
    let isExcluded: (String) -> Bool = { hash in
      if let ref = known[hash] {
        return excluded.contains { $0.matches(ref) }
      }
      return excluded.contains { $0.hash == hash }
    }
    let sortedPages = delta.pages.sorted { $0.pageIndex < $1.pageIndex }
    guard let firstPageIndex = sortedPages.first?.pageIndex else { return delta }
    let originalHashes = sortedPages.flatMap(\.hashes)
    let filteredHashes = originalHashes.filter { !isExcluded($0) }
    let dropped = originalHashes.count - filteredHashes.count
    guard dropped > 0 else { return delta }
    var rechunked: [PanelHistoryRefs] = []
    var offset = 0
    var pageIndex = firstPageIndex
    while offset < filteredHashes.count {
      let end = min(filteredHashes.count, offset + 36)
      rechunked.append(PanelHistoryRefs(pageIndex: pageIndex, hashes: Array(filteredHashes[offset..<end])))
      offset = end
      pageIndex += 1
    }
    let filteredRefs = delta.refs.filter { entry in !excluded.contains { $0.matches(entry) } }
    let clampedCount = firstPageIndex * 36 + filteredHashes.count
    let hasTrailingSlots = delta.hasMore || delta.knownCount > clampedCount
    let nextCount = hasTrailingSlots ? clampedCount : max(0, delta.knownCount - dropped)
    let nextHasMore = hasTrailingSlots ? false : delta.hasMore
    let nextAnchor = nextCount > 0 ? min(delta.anchorIndex, nextCount - 1) : 0
    let nextSelected = nextCount > 0 ? min(delta.selectedIndex, nextCount - 1) : 0
    return PanelHistoryDelta(
      token: delta.token, baseRevision: delta.baseRevision, full: delta.full,
      pages: rechunked, refs: filteredRefs, knownCount: nextCount, hasMore: nextHasMore,
      anchorIndex: nextAnchor, selectedIndex: nextSelected, offset: delta.offset,
      viewportRevision: delta.viewportRevision, invalidated: delta.invalidated,
      resourcesChanged: delta.resourcesChanged,
      removalUndo: delta.removalUndo, removedHash: delta.removedHash)
  }

  private func handleHistoryRemovalDiscarded() {
    let hadPending = hasPendingHistoryRemoval
    removalGeneration &+= 1
    removalRefreshWork?.cancel()
    removalRefreshWork = nil
    removalQueue.removeAll()
    committedRemovals.removeAll()
    removalRequestId = nil
    undoRemovalRequestId = nil
    resumeRequestId = 0
    removalPendingUndo = false
    removalNeedsReconcile = false
    removalUndo = nil
    pointerRemovalState = nil
    removalStateAfter = bridge.lastRequestId
    updateHistoryRemovalUndoUI()
    if hadPending { requestHistorySync() }
  }

  private func deleteRecord(_ hash: String, preferredIndex: Int? = nil, fromPointer: Bool = false) {
    guard !closed, !hiding, !busyAction, undoRemovalRequestId == nil, hasCurrentResults,
      window.attachedSheet == nil, !dragging
    else { return }
    gifCoordinator.stopIfOwning(hash: hash)
    gifFocusArbiter.notePointerExited(hash: hash)
    if gifFocusArbiter.keyboardSelectedHash == hash {
      gifFocusArbiter.setKeyboardSelection(nil, suppressPointer: false)
    }
    let index: Int?
    if let preferredIndex, ref(preferredIndex)?.hash == hash {
      index = preferredIndex
    } else {
      index = PanelHistoryPages.index(of: hash, in: pages, count: count)
    }
    guard let index, let entry = ref(index) else { return }
    let target = PanelHistoryRemovalTarget(hash: entry.hash, id: entry.id)
    guard !removalQueue.contains(target), !committedRemovals.contains(target) else { return }
    removalRefreshWork?.cancel()
    removalRefreshWork = nil
    removalPendingUndo = false
    historyActionError = nil
    removalQueue.append(target)
    removeHistoryItemLocally(at: index, hash: entry.hash, fromPointer: fromPointer)
    sendNextHistoryRemoval()
  }

  private func removeHistoryItemLocally(at index: Int, hash: String, fromPointer: Bool) {
    guard let updated = PanelHistoryPages.removeItem(at: index, from: pages, count: count) else { return }
    let previousSelection = ref(selected)?.hash
    let hadListFocus = window.isKeyWindow && !(window.firstResponder is NSTextView)
    let duration: TimeInterval = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion ? 0 : 0.18
    let oldClipX = scroll.contentView.bounds.minX
    var originalX: [String: CGFloat] = [:]
    var fading: CALayer?
    if duration > 0 {
      for item in list.visibleItems().compactMap({ $0 as? PanelCardItem }) {
        guard let itemHash = item.cardView.card?.hash, let layer = item.view.layer else { continue }
        let presented = layer.presentation() ?? layer
        originalX[itemHash] = presented.position.x
        if itemHash == hash, let path = list.indexPath(for: item), path.item == index,
          let parent = layer.superlayer,
          let image = item.cardView.dragPreviewImage()?.representations.first as? NSBitmapImageRep {
          let ghost = CALayer()
          ghost.frame = presented.frame
          ghost.contents = image.cgImage
          ghost.name = "history-removal"
          parent.addSublayer(ghost)
          fading = ghost
        }
      }
    }
    removalMotionSequence &+= 1
    let sequence = removalMotionSequence
    pointerRemovalState = fromPointer ? (hash, sequence) : nil
    applyingHistory = true
    defer { applyingHistory = false }
    pageEpoch &+= 1
    pendingPages.removeAll()
    pages = updated.pages
    count = updated.count
    if terminalCount != nil { terminalCount = count }
    cards.removeValue(forKey: hash)
    missingCards.remove(hash)
    if count == 0 {
      selected = 0
    } else if index < selected {
      selected = max(0, selected - 1)
    } else if index == selected {
      selected = min(index, count - 1)
    }
    if pasteQueue.active, queueKeyboardTarget == hash { queueKeyboardTarget = nil }
    let nextCount = count + (hasMore ? 1 : 0)
    NSAnimationContext.runAnimationGroup { context in
      context.duration = 0
      list.performBatchUpdates {
        layout.itemCount = nextCount
        list.deleteItems(at: [IndexPath(item: index, section: 0)])
      }
    }
    syncListSize()
    let clampedX = min(oldClipX, max(0, list.bounds.width - scroll.contentView.bounds.width))
    if abs(clampedX - scroll.contentView.bounds.minX) >= 0.5 {
      scroll.contentView.scroll(to: NSPoint(x: clampedX, y: 0))
      scroll.reflectScrolledClipView(scroll.contentView)
    }
    for path in list.indexPathsForVisibleItems() {
      if let item = list.item(at: path) as? PanelCardItem,
        let shown = item.cardView.card?.hash, shown != ref(path.item)?.hash
      {
        configure(item, index: path.item)
      }
    }
    let settlePointer: @MainActor () -> Void = { [weak self] in
      if fromPointer {
        self?.settleRemovalPointer(hash: hash, sequence: sequence)
      }
    }
    if duration > 0 {
      animateHistoryRemoval(from: originalX, offset: clampedX - oldClipX, fading: fading,
        duration: duration, completion: settlePointer)
    }
    previews.cancelHover()
    if count == 0 {
      previews.clear()
      clearPreviewFeedback()
    } else if previousSelection != ref(selected)?.hash {
      clearPreviewFeedback()
      pendingPreviewSelection = (selected, 0)
      refreshSelectedPreview()
    }
    updateVisibleSelection()
    showResultState()
    lastViewport = ""
    lastCheckpointKey = ""
    if hadListFocus, window.firstResponder !== list {
      window.makeFirstResponder(list)
    }
    status()
    scheduleViewport()
    if duration == 0 { settlePointer() }
  }

  private func sendNextHistoryRemoval() {
    let expectedGeneration = removalGeneration
    while removalRequestId == nil, let target = removalQueue.first {
      var args: [String: Any] = ["hash": target.hash]
      if let id = target.id { args["recordId"] = id }
      let sent = bridge.send("delete", args, onAssigned: { self.removalRequestId = $0 }) { [weak self] result in
        self?.handleHistoryRemovalReply(
          target: target, generation: expectedGeneration, result: result)
      }
      if sent != nil {
        updateHistoryRemovalUndoUI()
        return
      }
      removalQueue.removeFirst()
      removalPendingUndo = false
      removalNeedsReconcile = true
      let message = PanelLanguage.text("Could not send the action.")
      historyActionError = message
      showMessage(message)
    }
    updateHistoryRemovalUndoUI()
    if removalRequestId == nil && removalQueue.isEmpty {
      finishHistoryRemovalDrain()
    }
  }

  private func handleHistoryRemovalReply(
    target: PanelHistoryRemovalTarget, generation expectedGeneration: UInt64,
    result: Result<Any, Error>
  ) {
    guard !closed, removalGeneration == expectedGeneration else { return }
    removalRequestId = nil
    if removalQueue.first == target {
      removalQueue.removeFirst()
    }
    removalStateAfter = bridge.lastRequestId
    switch result {
    case .failure(let error):
      removalPendingUndo = false
      removalNeedsReconcile = true
      if pointerRemovalState?.hash == target.hash { pointerRemovalState = nil }
      let message = PanelLanguage.text("Action failed: {error}").replacingOccurrences(of: "{error}", with: error.localizedDescription)
      historyActionError = message
      showMessage(message)
    case .success(let data):
      committedRemovals.append(target)
      if let value = data as? [String: Any],
        let token = (value["removalUndo"] as? NSNumber)?.uint64Value {
        removalUndo = token
      }
    }
    sendNextHistoryRemoval()
  }

  private func finishHistoryRemovalDrain() {
    guard !closed, removalRequestId == nil, removalQueue.isEmpty, undoRemovalRequestId == nil else { return }
    updateHistoryRemovalUndoUI()
    if removalPendingUndo {
      removalPendingUndo = false
      if !hiding, !busyAction, !dragging, window.attachedSheet == nil,
        !(window.firstResponder is NSTextView), removalUndo != nil {
        dispatchUndoHistoryDeletion()
        return
      }
    }
    if removalNeedsReconcile {
      removalNeedsReconcile = false
      requestHistorySync()
    } else {
      scheduleHistoryRemovalRefresh()
    }
  }

  private func scheduleHistoryRemovalRefresh() {
    guard !closed, !hasInFlightRemovalWork else { return }
    removalRefreshWork?.cancel()
    let work = DispatchWorkItem { [weak self] in
      guard let self, !self.closed else { return }
      self.removalRefreshWork = nil
      self.requestHistorySync()
    }
    removalRefreshWork = work
    DispatchQueue.main.asyncAfter(deadline: .now() + removalRefreshDelay, execute: work)
  }

  private func undoHistoryDeletion() -> Bool {
    guard onboarding == nil, !closed, !hiding, !busyAction, !dragging,
      window.attachedSheet == nil, undoRemovalRequestId == nil else { return false }
    if removalRequestId != nil || !removalQueue.isEmpty {
      removalPendingUndo = true
      updateHistoryRemovalUndoUI()
      return true
    }
    guard removalUndo != nil else { return false }
    dispatchUndoHistoryDeletion()
    return true
  }

  private func dispatchUndoHistoryDeletion() {
    guard let token = removalUndo, undoRemovalRequestId == nil else { return }
    pointerRemovalState = nil
    removalPendingUndo = false
    removalNeedsReconcile = false
    removalRefreshWork?.cancel()
    removalRefreshWork = nil
    historyActionError = nil
    let expectedGeneration = removalGeneration
    let sent = bridge.send("undo-delete", ["removalUndo": token],
      onAssigned: { self.undoRemovalRequestId = $0 }) { [weak self] result in
      guard let self, !self.closed, self.removalGeneration == expectedGeneration else { return }
      self.undoRemovalRequestId = nil
      self.removalStateAfter = self.bridge.lastRequestId
      switch result {
      case .failure(let error):
        let message = PanelLanguage.text("Action failed: {error}").replacingOccurrences(of: "{error}", with: error.localizedDescription)
        self.historyActionError = message
        self.showMessage(message)
        self.updateHistoryRemovalUndoUI()
        self.requestHistorySync()
      case .success(let data):
        self.committedRemovals.removeAll()
        if let value = data as? [String: Any] {
          if let nextToken = (value["removalUndo"] as? NSNumber)?.uint64Value {
            self.removalUndo = nextToken
          } else {
            self.removalUndo = nil
          }
        } else {
          self.removalUndo = nil
        }
        self.updateHistoryRemovalUndoUI()
        self.requestHistorySync()
      }
    }
    if sent != nil {
      updateHistoryRemovalUndoUI()
    } else {
      let message = PanelLanguage.text("Could not send the action.")
      historyActionError = message
      showMessage(message)
      updateHistoryRemovalUndoUI()
    }
  }

  // MARK: Card context menu

  private var menuTags: PanelMenuTags = .loading
  private var tagsRequest = 0
  private var tagActionError: String?
  private var menuColors: (hash: String, options: [PanelColorOption]?)?
  // The user's filter tabs and record tags, in their stored order.
  private var tabs: [PanelTab] = []
  private var tabsRequest = 0
  private var finishTabReorder: (() -> Void)?
  private var pendingTabSelection: String?
  private var tabEditor: PanelTabEditor?
  private var tabEditorLoading = false
  private var tabEditorGeneration = 0

  private func openAddTabMenu() {
    guard canOpenTabEditor else { return }
    previews.cancelHover()
    let mouse = NSEvent.mouseLocation
    let handler = PanelTabKindHandler { [weak self] record in
      self?.openTabEditor(record: record, anchor: mouse)
    }
    let menu = PanelContextMenu.tabKindMenu(handler: handler)
    // Associate the menu with the elevated panel, as the card context menu does.
    guard let event = NSEvent.mouseEvent(with: .rightMouseDown,
      location: window.convertPoint(fromScreen: mouse), modifierFlags: [],
      timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
      context: nil, eventNumber: 0, clickCount: 1, pressure: 1) else { return }
    gifMenuDepth += 1
    gifCoordinator.stop(bumpEpoch: false)
    withExtendedLifetime(handler) { NSMenu.popUpContextMenu(menu, with: event, for: toolbar) }
    gifMenuDepth = max(0, gifMenuDepth - 1)
    syncActiveGifPlayback()
  }
  private var canOpenTabEditor: Bool {
    !closed && !hiding && !busyAction && !tabEditorLoading && tabEditor == nil
      && window.attachedSheet == nil
  }

  private func openTabEditor(record: Bool, anchor: NSPoint, tabID: String = "") {
    guard canOpenTabEditor else { return }
    tabEditorLoading = true
    tabEditorGeneration &+= 1
    let generation = tabEditorGeneration
    let target = ["kind": record ? "record" : "filter", "tabId": tabID]
    bridge.send("tab-editor-data", target) { [weak self] result in
      guard let self, !self.closed, !self.hiding, self.tabEditorGeneration == generation else { return }
      self.tabEditorLoading = false
      guard self.window.isKeyWindow else { return }
      do {
        let data = try panelDecode(PanelTabEditorData.self, result.get())
        guard self.canOpenTabEditor else { return }
        self.previews.clear()
        let editor = PanelTabEditor(data: data, onSave: { [weak self] draft in
          self?.saveTabEditor(target: target, draft: draft, generation: generation)
        }, onCancel: { [weak self] in
          guard let self, self.tabEditorGeneration == generation else { return }
          let shouldRefocus = self.tabEditor?.isKeyWindow == true || NSApp.isActive
          self.closeTabEditor()
          if shouldRefocus { self.focus() }
        })
        editor.onKeyChange = { [weak self] key in
          guard let self, !self.closed else { return }
          self.bridge.setKey(self.window.isKeyWindow || key)
        }
        self.tabEditor = editor
        editor.show(parent: self.window, anchor: anchor)
      } catch {
        self.showMessage(PanelLanguage.text("Could not open tab editor: {error}").replacingOccurrences(of: "{error}", with: error.localizedDescription))
      }
    }
  }

  private func saveTabEditor(target: [String: String], draft: [String: Any], generation: Int) {
    var args: [String: Any] = target
    args["draft"] = draft
    bridge.send("tab-editor-save", args) { [weak self] result in
      guard let self, !self.closed, !self.hiding, self.tabEditorGeneration == generation,
        let editor = self.tabEditor else { return }
      switch result {
      case .failure(let error): editor.reportError(error.localizedDescription)
      case .success(let raw):
        let saved = raw as? [String: Any]
        let shouldRefocus = editor.isKeyWindow || NSApp.isActive
        self.closeTabEditor()
        self.pendingTabSelection = saved?["activeId"] as? String
        self.refreshTabs()
        self.requestHistorySync()
        if shouldRefocus { self.focus() }
        if saved?["orderWarning"] as? Bool == true {
          self.showMessage(PanelLanguage.text("Tab saved, but its order could not be saved."))
        }
      }
    }
  }

  private func closeTabEditor() {
    tabEditorGeneration &+= 1
    tabEditorLoading = false
    let editor = tabEditor
    tabEditor = nil
    editor?.close()
  }

  private func openTabContextMenu(id: String, at mouse: NSPoint) {
    guard canOpenTabEditor, tabs.contains(where: { $0.id == id }) else { return }
    previews.cancelHover()
    let handler = PanelTabMenuHandler { [weak self] action in
      guard let self, !self.closed, !self.hiding,
        let tab = self.tabs.first(where: { $0.id == id }) else { return }
      switch action {
      case .edit: self.openTabEditor(record: tab.record, anchor: mouse, tabID: id)
      case .delete: self.confirmDeleteTab(tab)
      }
    }
    let menu = PanelContextMenu.tabMenu(handler: handler)
    guard let event = NSEvent.mouseEvent(with: .rightMouseDown,
      location: window.convertPoint(fromScreen: mouse), modifierFlags: [],
      timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
      context: nil, eventNumber: 0, clickCount: 1, pressure: 1) else { return }
    gifMenuDepth += 1
    gifCoordinator.stop(bumpEpoch: false)
    withExtendedLifetime(handler) { NSMenu.popUpContextMenu(menu, with: event, for: toolbar) }
    gifMenuDepth = max(0, gifMenuDepth - 1)
    syncActiveGifPlayback()
  }

  private func confirmDeleteTab(_ tab: PanelTab) {
    guard !busyAction, window.attachedSheet == nil else { return }
    let alert = NSAlert()
    alert.alertStyle = .warning
    alert.messageText = PanelLanguage.text("Delete Tab")
    alert.informativeText = tab.record
      ? PanelLanguage.text("Remove tag “{name}” from all records? History records will be kept.").replacingOccurrences(of: "{name}", with: tab.name)
      : PanelLanguage.text("Delete “{name}”? History records will be kept.").replacingOccurrences(of: "{name}", with: tab.name)
    alert.addButton(withTitle: PanelLanguage.text("Delete"))
    alert.addButton(withTitle: PanelLanguage.text("Cancel"))
    alert.buttons.first?.hasDestructiveAction = true
    alert.beginSheetModal(for: window) { [weak self] response in
      guard let self, !self.closed, !self.hiding else { return }
      if response == .alertFirstButtonReturn {
        self.menuRun("tab-delete", ["tabId": tab.id], success: nil, completed: { [weak self] in self?.focus() })
      } else { self.focus() }
    }
  }

  private func refreshTabs() {
    tabsRequest &+= 1
    let request = tabsRequest
    bridge.send("tabs") { [weak self] result in
      guard let self, !self.closed, self.tabsRequest == request else { return }
      let finish = self.finishTabReorder
      self.finishTabReorder = nil
      defer { finish?() }
      guard case .success(let value) = result,
        let tabs = try? panelDecode([PanelTab].self, value) else { return }
      let selection = self.pendingTabSelection
      self.pendingTabSelection = nil
      self.applyTabs(tabs, selecting: selection)
    }
  }
  private func applyTabs(_ next: [PanelTab], selecting id: String? = nil) {
    guard next != tabs || id != nil else { return }
    let fixed = PanelFilterQuery.fixed
    let active = tabs.indices.contains(filterIndex - fixed) ? tabs[filterIndex - fixed] : nil
    let revalidatePreview = hasCurrentResults
    tabs = next
    toolbar.setTabs(next)
    if let id, let index = PanelFilterQuery.index(id: id, tabs: next) {
      changeFilter(index)
      return
    }
    guard let active else { return }
    if let position = next.firstIndex(where: { $0.id == active.id }) {
      filterIndex = fixed + position
      toolbar.setSelection(filterIndex)
      // An edited filter tab keeps its id but queries differently.
      if next[position].label != active.label { changeFilter(filterIndex) }
    } else {
      // Like the WebView, fall back to All when the active tab is gone.
      changeFilter(0, revalidatePreview: revalidatePreview)
    }
  }
  private var menuRequest = 0

  // `point` is in the card view's flipped coordinates; nil opens it from the
  // keyboard at the WebView's offset (card left + 14, top + 40).
  private func openContextMenu(at index: Int, point: NSPoint?) {
    guard !busyAction, hasCurrentResults, window.attachedSheet == nil, let entry = ref(index),
      let card = cards[entry.hash] else { return }
    if point == nil { select(index, scroll: true) }
    guard let view = (list.item(at: IndexPath(item: index, section: 0)) as? PanelCardItem)?.cardView,
      view.card?.hash == card.hash else { return }
    pointerRemovalState = nil
    removalPendingUndo = false
    menuRequest &+= 1
    let request = menuRequest
    pendingSubmit = nil
    previews.cancelHover()
    if card.itemType == "Color" { loadMenuColors(card.hash) }
    var chosen: PanelMenuAction?
    let handler = PanelMenuHandler { chosen = $0 }
    let menu = PanelContextMenu.menu(PanelContextMenu.options(card: card, tags: menuTags,
      colors: menuColors?.options, queueActive: pasteQueue.active), handler: handler,
      plainTextShortcut: config.plainTextShortcut, shortcutsEnabled: !(window.firstResponder is NSTextView))
    let scale = CGFloat(config.scale)
    let location = view.convert(point ?? NSPoint(x: 14 * scale, y: 40 * scale), to: nil)
    gifMenuDepth += 1
    gifCoordinator.stop(bumpEpoch: false)
    withExtendedLifetime(handler) {
      PanelContextMenu.popUp(menu, for: view, location: location, fromPointer: point != nil)
    }
    gifMenuDepth = max(0, gifMenuDepth - 1)
    syncActiveGifPlayback()
    guard let chosen, request == menuRequest else { return }
    performMenu(chosen, card: card, fromPointer: point != nil)
  }

  private func refreshMenuTags() {
    tagsRequest &+= 1
    let request = tagsRequest
    menuTags = .loading
    if bridge.send("tags", completion: { [weak self] result in
      guard let self, !self.closed, self.tagsRequest == request else { return }
      if let value = try? result.get(), let tags = try? panelDecode([PanelTag].self, value) {
        self.menuTags = .loaded(tags)
      } else { self.menuTags = .failed }
    }) == nil { menuTags = .failed }
  }

  private func loadMenuColors(_ hash: String) {
    guard menuColors?.hash != hash else { return }
    menuColors = (hash, nil)
    // The menu keeps its initial contents while it is tracking the pointer.
    if bridge.send("color-options", ["hash": hash], completion: { [weak self] result in
      guard let self, !self.closed, self.menuColors?.hash == hash else { return }
      if let value = try? result.get() {
        self.menuColors = (hash, (try? panelDecode([PanelColorOption].self, value)) ?? [])
      } else {
        self.menuColors = nil
      }
    }) == nil { menuColors = nil }
  }

  private func containsRecord(_ hash: String) -> Bool {
    pages.values.contains { $0.contains { $0.hash == hash } }
  }

  func performMenu(_ menuAction: PanelMenuAction, card: PanelCard, fromPointer: Bool = false) {
    let hash = card.hash
    guard !busyAction, hasCurrentResults, window.attachedSheet == nil, containsRecord(hash) else { return }
    switch menuAction {
    case .copyAndPaste:
      if !pasteQueue.active { perform("paste", hash: hash) }
    case .preview: previews.open(PanelPreviewItem(hash: hash, itemType: card.itemType))
    case .editText: menuRun("edit", ["hash": hash], success: nil, reload: false)
    case .viewImageText: menuRun("ocr", ["hash": hash], success: nil, reload: false)
    case .pin(let pinned):
      applyPinChange(hash: hash, pinned: pinned)
    case .favorite(let favorite):
      menuRun("favorite", ["hash": hash, "favorite": favorite], success: nil)
    case .pastePlainText:
      if !pasteQueue.active { perform("paste-plain", hash: hash) }
    case .delete: deleteRecord(hash, fromPointer: fromPointer)
    case .retryTags:
      refreshMenuTags()
    case .createTag:
      let anchor = PanelContextMenu.editorAnchor(mouse: NSEvent.mouseLocation,
        primaryHeight: NSScreen.screens.first?.frame.maxY ?? 0)
      menuRun("tab-editor", ["kind": "record", "point": anchor, "hash": hash],
        success: nil, reload: false)
    case .assignTag(let tag):
      menuRun("tag-assign", ["hash": hash, "tagId": tag.id],
        success: PanelLanguage.text("Added tag {name}").replacingOccurrences(of: "{name}", with: tag.name), reloadAfterFailure: true)
    case .removeTag(let tag):
      menuRun("tag-remove", ["hash": hash, "tagIds": [tag.id]],
        success: PanelLanguage.text("Removed tag {name}").replacingOccurrences(of: "{name}", with: tag.name), reloadAfterFailure: true)
    case .removeAllTags:
      menuRun("tag-remove", ["hash": hash, "tagIds": card.tags.map(\.id)],
        success: PanelLanguage.text("Removed all record tags"), reloadAfterFailure: true)
    case .exportImage:
      PanelMenuSheets.chooseExportTarget(window: window) { [weak self] url in
        guard let self, self.hasCurrentResults, self.containsRecord(hash) else { return }
        self.menuRun("export-image", ["hash": hash, "target": url.path], success: nil, completed: {
          PanelMenuSheets.rememberExportDirectory(of: url)
        })
      }
    case .openFolder:
      menuRun("open-folder", ["hash": hash], success: nil, reload: false)
    case .copyFolder:
      menuRun("copy-folder", ["hash": hash],
        success: PanelLanguage.text("Containing folder copied"))
    case .copyColor(let value):
      menuRun("copy-text", ["text": value], success: PanelLanguage.text("Copied {value}").replacingOccurrences(of: "{value}", with: value))
    }
  }

  private func togglePin(at index: Int) {
    guard !busyAction, hasCurrentResults, window.attachedSheet == nil, !pasteQueue.active,
      let entry = ref(index) else { return }
    let nextPinned = !(cards[entry.hash]?.isPinned ?? entry.isPinned)
    applyPinChange(hash: entry.hash, pinned: nextPinned)
  }

  private func applyPinChange(hash: String, pinned: Bool) {
    guard !busyAction else { return }
    let view = renderedViews.allObjects.first { $0.card?.hash == hash }
    let previous = view?.card?.isPinned
    view?.showPin(pinned, animated: true)
    menuRun("pin", ["hash": hash, "pinned": pinned],
      success: PanelLanguage.text(pinned ? "Pinned" : "Unpinned"),
      failed: { [weak view] in
        if let previous, view?.card?.hash == hash { view?.showPin(previous, animated: false) }
      }, completed: { [weak self] in
        self?.cards[hash]?.pinned = pinned
        self?.pendingPinHash = hash
      })
  }

  private func menuRun(
    _ op: String, _ args: [String: Any], success: String?, reload: Bool = true,
    reloadAfterFailure: Bool = false, failed: (() -> Void)? = nil, completed: (() -> Void)? = nil
  ) {
    guard !busyAction else { failed?(); return }
    busyAction = true
    updateHistoryRemovalUndoUI()
    if reloadAfterFailure { tagActionError = nil }
    if bridge.send(op, args, completion: { [weak self] result in
      guard let self, !self.closed else {
        if case .success = result { completed?() } else { failed?() }
        return
      }
      self.busyAction = false
      self.updateHistoryRemovalUndoUI()
      defer { self.synchronizeHistoryIfNeeded() }
      switch result {
      case .failure(let error):
        if op == "edit", !self.hiding, self.window.attachedSheet == nil {
          let alert = NSAlert()
          alert.messageText = PanelLanguage.text("Could not open the text editor")
          alert.informativeText = error.localizedDescription
          alert.addButton(withTitle: PanelLanguage.text("OK"))
          alert.beginSheetModal(for: self.window)
          failed?()
          return
        }
        let message = PanelLanguage.text("Action failed: {error}").replacingOccurrences(of: "{error}", with: error.localizedDescription)
        if reloadAfterFailure, self.hasCurrentResults {
          self.reload()
          self.tagActionError = message
        }
        self.showMessage(message)
        failed?()
      case .success:
        completed?()
        if reload { self.requestHistorySync() }
        if let success { self.showMessage(success) }
      }
    }) == nil {
      busyAction = false
      updateHistoryRemovalUndoUI()
      showMessage(PanelLanguage.text("Could not send the action."))
      failed?()
    }
  }
}

// AX identity only. Never read document names or field values.
@_cdecl("vpaste_native_paste_focus")
public func vpasteNativePasteFocus(_ pid: Int32, _ result: UnsafeMutablePointer<UInt>) {
  let app = AXUIElementCreateApplication(pid)
  AXUIElementSetMessagingTimeout(app, 0.1)
  for (index, attribute) in [kAXFocusedWindowAttribute, kAXFocusedUIElementAttribute].enumerated() {
    var value: CFTypeRef?
    if AXUIElementCopyAttributeValue(app, attribute as CFString, &value) == .success, let value {
      result[index] = CFHash(value)
    }
  }
}

@MainActor private var panelController: NativePanelController?
@_cdecl("vpaste_native_panel_show")
public func vpasteNativePanelShow(
  _ callbacks: UnsafePointer<VPastePanelCallbacks>, _ bytes: UnsafePointer<UInt8>, _ length: Int
) {
  let data = Data(bytes: bytes, count: length)
  let table = callbacks.pointee
  guard table.abi_version == 1,
    let config = try? JSONDecoder().decode(PanelConfiguration.self, from: data)
  else { return }
  MainActor.assumeIsolated {
    panelController?.dismiss(animated: false)
    let controller = NativePanelController(callbacks: table, config: config)
    panelController = controller
    controller.present()
  }
}
@_cdecl("vpaste_native_panel_receive")
public func vpasteNativePanelReceive(_ bytes: UnsafePointer<UInt8>, _ length: Int) {
  guard
    let value = try? JSONSerialization.jsonObject(with: Data(bytes: bytes, count: length))
      as? [String: Any]
  else { return }
  MainActor.assumeIsolated { panelController?.bridge.receive(value) }
}
@_cdecl("vpaste_native_panel_close")
public func vpasteNativePanelClose(_ animated: Bool) {
  MainActor.assumeIsolated { panelController?.dismiss(animated: animated) }
}
@_cdecl("vpaste_native_panel_activate")
public func vpasteNativePanelActivate(_ toggle: Bool) -> Bool {
  MainActor.assumeIsolated { panelController?.activate(toggle: toggle) ?? false }
}
@_cdecl("vpaste_native_panel_order_queue")
public func vpasteNativePanelOrderQueue(
  _ pointer: UnsafeMutableRawPointer, _ x: Double, _ y: Double, _ width: Double, _ height: Double
) {
  MainActor.assumeIsolated {
    let window = Unmanaged<NSWindow>.fromOpaque(pointer).takeUnretainedValue()
    window.setContentSize(NSSize(width: width, height: height))
    let desktopTop = CGFloat(CGDisplayPixelsHigh(CGMainDisplayID()))
    window.setFrameTopLeftPoint(NSPoint(x: x, y: desktopTop - y))
    window.level = NSWindow.Level(rawValue: NSWindow.Level.mainMenu.rawValue - 1)
    window.orderFrontRegardless()
  }
}
