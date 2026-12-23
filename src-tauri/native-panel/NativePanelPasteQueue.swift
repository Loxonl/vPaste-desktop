import AppKit

@MainActor
private final class PasteQueueBadge: NSView {
  let label = NSTextField(labelWithString: "")
  var reducedTransparency = false {
    didSet {
      guard oldValue != reducedTransparency else { return }
      updateColor()
      needsDisplay = true
    }
  }
  private let followsSystemTransparency: Bool
  private let workspaceCenter = NSWorkspace.shared.notificationCenter
  private var displayObserver: NSObjectProtocol?

  init(followsSystemTransparency: Bool = false) {
    self.followsSystemTransparency = followsSystemTransparency
    super.init(frame: .zero)
    label.alignment = .center
    label.font = .systemFont(ofSize: 10, weight: .semibold)
    addSubview(label)
    if followsSystemTransparency {
      reducedTransparency = PanelDisplayOptions.system.reducedTransparency
      displayObserver = workspaceCenter.addObserver(
        forName: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification,
        object: NSWorkspace.shared, queue: .main
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          self?.reducedTransparency = PanelDisplayOptions.system.reducedTransparency
        }
      }
    }
  }
  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
  deinit {
    if let displayObserver { workspaceCenter.removeObserver(displayObserver) }
  }

  override var intrinsicContentSize: NSSize {
    let size = label.fittingSize
    return NSSize(width: ceil(size.width) + 12, height: ceil(size.height) + 4)
  }

  override func layout() {
    super.layout()
    let height = label.fittingSize.height
    label.frame = NSRect(x: 0, y: bounds.midY - height / 2, width: bounds.width, height: height)
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    updateColor()
    needsDisplay = true
  }

  override func draw(_ dirtyRect: NSRect) {
    let accent = PanelStyle.accent(self)
    let inset: CGFloat = reducedTransparency ? 0.5 : 0
    let radius = bounds.height / 2 - inset
    let capsule = NSBezierPath(roundedRect: bounds.insetBy(dx: inset, dy: inset),
      xRadius: radius, yRadius: radius)
    (reducedTransparency ? NSColor.windowBackgroundColor : accent.withAlphaComponent(0.16)).setFill()
    capsule.fill()
    if reducedTransparency {
      PanelStyle.secondary(self).setStroke()
      capsule.lineWidth = 1
      capsule.stroke()
    }
  }

  func updateColor() {
    // 「下一项」标签在降低透明度时用原生实底及文字色，提升浅色外观下的对比度。
    label.textColor = followsSystemTransparency && reducedTransparency ? .labelColor : PanelStyle.accent(self)
  }
}

// A floating action row using Liquid Glass where available. It does not
// resize the list or keep any history/card objects alive.
@MainActor
final class PanelPasteQueueBar: NSView {
  override var isFlipped: Bool { true }
  var onAdd: (() -> Void)?
  private let content = NSView()
  private var backdrop: NSView!
  private let prompt = NSTextField(labelWithString: "")
  private let countBadge = PasteQueueBadge()
  var reducedTransparency: Bool {
    get { countBadge.reducedTransparency }
    set {
      guard reducedTransparency != newValue else { return }
      countBadge.reducedTransparency = newValue
      replaceBackdrop()
    }
  }
  private let add = PanelPointerButton()
  private let scale: CGFloat
  private let chinese: Bool
  private let liquidGlass: Bool
  init(scale: CGFloat, chinese: Bool, liquidGlass: Bool = PanelToolbarMaterial.liquidGlass) {
    self.scale = scale
    self.chinese = chinese
    self.liquidGlass = liquidGlass
    super.init(frame: .zero)
    wantsLayer = true
    content.autoresizingMask = [.width, .height]
    countBadge.reducedTransparency = PanelDisplayOptions.system.reducedTransparency
    replaceBackdrop()
    prompt.stringValue = chinese ? "选择要加入队列的项目" : PanelLanguage.text("Select items to add to the queue")
    prompt.font = .systemFont(ofSize: 12 * scale, weight: .semibold)
    prompt.lineBreakMode = .byTruncatingTail
    countBadge.label.font = .systemFont(ofSize: 11 * scale, weight: .semibold)
    add.font = .systemFont(ofSize: 11.5 * scale, weight: .semibold)
    add.isBordered = true
    add.bezelStyle = .rounded
    add.refusesFirstResponder = true
    add.focusRingType = .none
    add.target = self
    add.action = #selector(submit)
    for view in [prompt, countBadge, add] { content.addSubview(view) }
    update(count: 0, busy: false)
  }
  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
  private func replaceBackdrop() {
    content.removeFromSuperview()
    backdrop?.removeFromSuperview()
    backdrop = makeBackdrop()
    addSubview(backdrop)
    needsLayout = true
  }
  private func makeBackdrop() -> NSView {
    if reducedTransparency {
      let solid = NSView()
      solid.wantsLayer = true
      solid.layer?.cornerRadius = 12 * scale
      // 实底与主面板同色时，用 1pt 描边区分两者。
      solid.layer?.borderWidth = 1
      solid.addSubview(content)
      return solid
    }
    #if VPASTE_LIQUID_GLASS_SDK
      if liquidGlass, #available(macOS 26.0, *) {
        let glass = NSGlassEffectView()
        glass.style = .regular
        glass.cornerRadius = 12 * scale
        glass.contentView = content
        return glass
      }
    #endif
    let glass = NSVisualEffectView()
    glass.material = .popover
    glass.blendingMode = .withinWindow
    glass.state = .active
    glass.wantsLayer = true
    glass.layer?.cornerRadius = 12 * scale
    glass.layer?.masksToBounds = true
    glass.addSubview(content)
    return glass
  }
  func update(count: Int, busy: Bool) {
    countBadge.label.stringValue = String(count)
    add.title = chinese ? "加入 \(count) 项" : PanelLanguage.text("Add {count} items").replacingOccurrences(of: "{count}", with: String(count))
    add.setAccessibilityLabel(add.title)
    add.isEnabled = count > 0 && !busy
    add.attributedTitle = NSAttributedString(string: add.title, attributes: [
      .font: add.font!, .foregroundColor: add.isEnabled ? NSColor.white : .disabledControlTextColor,
    ])
    setAccessibilityLabel(prompt.stringValue)
    invalidateIntrinsicContentSize()
    needsLayout = true
  }
  private var countWidth: CGFloat { max(24 * scale, countBadge.intrinsicContentSize.width) }
  private var buttonSize: NSSize {
    let size = add.fittingSize
    return NSSize(width: ceil(size.width), height: max(30 * scale, ceil(size.height)))
  }
  override var intrinsicContentSize: NSSize {
    NSSize(width: ceil(prompt.fittingSize.width + countWidth + buttonSize.width + 58 * scale),
      height: ceil(buttonSize.height + 12 * scale))
  }
  override func layout() {
    super.layout()
    backdrop.frame = bounds
    content.frame = bounds
    // AppKit stack alignment rects can leave a text field narrower than its fitting frame.
    let padding = 20 * scale
    let spacing = 9 * scale
    let button = buttonSize
    let countHeight = countBadge.intrinsicContentSize.height
    add.frame = NSRect(x: bounds.width - padding - button.width,
      y: bounds.midY - button.height / 2, width: button.width, height: button.height)
    countBadge.frame = NSRect(x: add.frame.minX - spacing - countWidth,
      y: bounds.midY - countHeight / 2, width: countWidth, height: countHeight)
    let promptHeight = prompt.fittingSize.height
    prompt.frame = NSRect(x: padding, y: bounds.midY - promptHeight / 2,
      width: max(0, countBadge.frame.minX - spacing - padding), height: promptHeight)
    updateBackdropAppearance()
    layer?.cornerRadius = 12 * scale
    layer?.shadowColor = NSColor.black.cgColor
    layer?.shadowOpacity = PanelStyle.dark(self) ? 0.28 : 0.12
    layer?.shadowRadius = 10 * scale
    layer?.shadowOffset = NSSize(width: 0, height: -3 * scale)
    prompt.textColor = PanelStyle.text(self)
    countBadge.updateColor()
    add.bezelColor = PanelStyle.accent(self)
    add.contentTintColor = .white
  }
  private func updateBackdropAppearance() {
    guard let backdrop else { return }
    #if VPASTE_LIQUID_GLASS_SDK
      if #available(macOS 26.0, *), let glass = backdrop as? NSGlassEffectView {
        glass.tintColor = PanelStyle.dark(self) ? nil : NSColor.white.withAlphaComponent(0.18)
      }
    #endif
    if reducedTransparency {
      effectiveAppearance.performAsCurrentDrawingAppearance {
        backdrop.layer?.backgroundColor = NSColor.windowBackgroundColor.cgColor
        backdrop.layer?.borderColor = NSColor.separatorColor.cgColor
      }
    }
  }
  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    updateBackdropAppearance()
    needsLayout = true
  }
  @objc private func submit() { onAdd?() }
  func releaseContent() { onAdd = nil; add.target = nil }
}

struct NativePasteQueueItem: Decodable, Equatable {
  let hash: String
  let kind: String
  let title: String
  let color: [Double]?
  let image: String?
  let source: String?
}

struct NativePasteQueueSnapshot: Decodable {
  struct Failure: Decodable {
    let hash: String?
    let message: String
  }
  let active: Bool
  let busy: Bool
  let capacity: Int
  let epoch: UInt64
  var revision: UInt64
  let language: String
  var labels: [String: String]? = nil
  let theme: String
  var items: [NativePasteQueueItem]
  let error: Failure?
  let undoExpiresAt: Double?
  var removalUndo: UInt64? = nil
  var developerCompatibilityMaterial: Bool? = nil
}

@MainActor
private final class PasteQueuePanel: NSPanel {
  var confirming = false
  var undoRemoval: (() -> Bool)?
  override var canBecomeKey: Bool { confirming || undoRemoval != nil || firstResponder is PasteQueueHandle }

  override func performKeyEquivalent(with event: NSEvent) -> Bool {
    if isKeyWindow, event.window === self, !confirming, attachedSheet == nil,
      !(firstResponder is NSTextView), !event.isARepeat,
      event.modifierFlags.intersection([.command, .shift, .option, .control]) == .command,
      event.charactersIgnoringModifiers?.lowercased() == "z", undoRemoval?() == true {
      return true
    }
    return super.performKeyEquivalent(with: event)
  }
  override var canBecomeMain: Bool { false }
}

@MainActor
private enum PasteQueueStyle {
  static let border = adaptive(0x1a232e, 0xffffff, lightAlpha: 0.09, darkAlpha: 0.11)
  static let text = adaptive(0x1f242b, 0xf2f3f5)
  static let muted = adaptive(0x7f7f7f, 0xa9adb3)
  static let disabled = adaptive(0x000000, 0xffffff, lightAlpha: 0.078, darkAlpha: 0.09)
  static let rowHover = adaptive(0x1f2a36, 0x000000, lightAlpha: 0.075, darkAlpha: 0.24)
  static let buttonHover = adaptive(0x1f2a36, 0xffffff, lightAlpha: 0.075, darkAlpha: 0.10)

  static func adaptive(_ light: UInt32, _ dark: UInt32,
    lightAlpha: CGFloat = 1, darkAlpha: CGFloat = 1) -> NSColor {
    NSColor(name: nil) { appearance in
      let isDark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
      let hex = isDark ? dark : light
      return NSColor(srgbRed: CGFloat((hex >> 16) & 255) / 255,
        green: CGFloat((hex >> 8) & 255) / 255, blue: CGFloat(hex & 255) / 255,
        alpha: isDark ? darkAlpha : lightAlpha)
    }
  }

  static func separator(in bounds: NSRect) {
    border.setFill()
    NSRect(x: 0, y: 0, width: bounds.width, height: 1).fill()
  }
}

@MainActor
private final class PasteQueueSurface: NSView {
  let content = NSView()
  private(set) var material: NSView!
  private var liquidGlass: Bool
  private let windowMask = CALayer()

  init(frame: NSRect = .zero, liquidGlass: Bool = PanelToolbarMaterial.liquidGlass) {
    self.liquidGlass = liquidGlass
    super.init(frame: frame)
    windowMask.backgroundColor = NSColor.black.cgColor
    wantsLayer = true
    layer?.cornerRadius = 14
    layer?.borderWidth = 1
    layer?.masksToBounds = true
    content.autoresizingMask = [.width, .height]
    replaceMaterial()
  }
  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

  func setLiquidGlass(_ next: Bool) {
    guard liquidGlass != next else { return }
    liquidGlass = next
    replaceMaterial()
  }

  private func replaceMaterial() {
    content.removeFromSuperview()
    material?.removeFromSuperview()
    #if VPASTE_LIQUID_GLASS_SDK
      if liquidGlass, #available(macOS 26.0, *) {
        let glass = NSGlassEffectView()
        glass.style = .regular
        glass.cornerRadius = 14
        glass.contentView = content
        material = glass
      } else {
        material = Self.frosted(content)
      }
    #else
      material = Self.frosted(content)
    #endif
    material.frame = bounds
    material.autoresizingMask = [.width, .height]
    content.frame = material.bounds
    addSubview(material)
    updateMaterial()
    needsLayout = true
  }

  override func layout() {
    super.layout()
    guard let frame = window?.contentView?.superview, let layer else { return }
    frame.wantsLayer = true
    guard let host = frame.layer, host.mask == nil || host.mask === windowMask else { return }
    // AppKit animates the frame's dimming outside both sheet callbacks.
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    windowMask.frame = convert(bounds, to: frame)
    windowMask.cornerRadius = layer.cornerRadius
    windowMask.cornerCurve = layer.cornerCurve
    if host.mask == nil { host.mask = windowMask }
    CATransaction.commit()
  }

  private static func frosted(_ content: NSView) -> NSVisualEffectView {
    let effect = NSVisualEffectView()
    effect.material = .popover
    effect.blendingMode = .behindWindow
    effect.state = .active
    effect.addSubview(content)
    return effect
  }
  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    updateMaterial()
  }
  private func updateMaterial() {
    let dark = PanelStyle.dark(self)
    effectiveAppearance.performAsCurrentDrawingAppearance {
      layer?.borderColor = PasteQueueStyle.border.cgColor
    }
    var surface = dark ? UInt32(0x1b1e24) : 0xf8f8f6
    // The reference uses an opaque fill. Tint the content above the system glass
    // so a non-key window keeps the same text contrast against its backdrop.
    #if VPASTE_LIQUID_GLASS_SDK
      if #available(macOS 26.0, *), let glass = material as? NSGlassEffectView {
        glass.tintColor = PanelStyle.rgb(surface, 0.58)
        if !dark { surface = 0xfdfdfb }
      }
    #endif
    content.wantsLayer = true
    content.layer?.backgroundColor = PanelStyle.rgb(surface, dark ? 0.88 : 0.94).cgColor
  }
}

enum PasteQueueGlyph: String, CaseIterable {
  case close = "xmark"
  case reverse = "arrow.up.arrow.down"
  case more = "ellipsis"
  case grip = "line.3.horizontal"
  case remove = "trash"
  case undo = "arrow.uturn.backward"

  private static let images: [Self: NSImage] = Dictionary(uniqueKeysWithValues: allCases.compactMap { glyph in
    PanelSymbol.image(glyph.rawValue, fallback: glyph == .grip ? "line.horizontal.3" : nil,
      pointSize: 13.5, weight: .medium).map { (glyph, $0) }
  })
  var image: NSImage? { Self.images[self] }
}

@MainActor
private final class PasteQueueRow: NSView {
  weak var remove: PasteQueueButton?
  weak var handle: PasteQueueHandle?
  var hovered = false {
    didSet {
      guard oldValue != hovered else { return }
      remove?.glyphVisible = hovered
      needsDisplay = true
    }
  }
  var itemHash = ""
  var updatePosition: ((Bool) -> Void)?

  override func draw(_ dirtyRect: NSRect) {
    if hovered {
      PasteQueueStyle.rowHover.setFill()
      bounds.fill()
    }
    PasteQueueStyle.separator(in: bounds)
  }
}

@MainActor
private final class PasteQueueThumbnail: NSView {
  var image: NSImage? { didSet { needsDisplay = true } }
  var swatch: NSColor?

  override func draw(_ dirtyRect: NSRect) {
    NSGraphicsContext.saveGraphicsState()
    defer { NSGraphicsContext.restoreGraphicsState() }
    let shape = NSBezierPath(roundedRect: bounds, xRadius: 8, yRadius: 8)
    shape.addClip()
    if let swatch {
      swatch.setFill()
      bounds.fill()
    } else {
      NSColor(white: 0.5, alpha: 0.08).setFill()
      bounds.fill()
      NSColor(white: 0.5, alpha: 0.10).setFill()
      for y in stride(from: 0, to: Int(bounds.height), by: 4) {
        for x in stride(from: y % 8, to: Int(bounds.width), by: 8) {
          NSRect(x: x, y: y, width: 4, height: 4).fill()
        }
      }
      if let image, image.size.width > 0, image.size.height > 0 {
        let scale = max(bounds.width / image.size.width, bounds.height / image.size.height)
        let size = NSSize(width: image.size.width * scale, height: image.size.height * scale)
        image.draw(in: NSRect(x: bounds.midX - size.width / 2, y: bounds.midY - size.height / 2,
          width: size.width, height: size.height), from: .zero, operation: .sourceOver, fraction: 1)
      }
    }
    let edge = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 7.5, yRadius: 7.5)
    PasteQueueStyle.border.setStroke()
    edge.lineWidth = 1
    edge.stroke()
  }
}

@MainActor
private class PasteQueueButton: PanelPointerButton {
  var glyph: PasteQueueGlyph?
  var glyphVisible = true { didSet { needsDisplay = true } }
  var hovered = false { didSet { if oldValue != hovered { needsDisplay = true } } }

  override func highlight(_ flag: Bool) {
    super.highlight(flag)
    needsDisplay = true
  }
  override func draw(_ dirtyRect: NSRect) {
    if glyph == nil { super.draw(dirtyRect) }
    let isRemove = glyph == .remove
    let active = isEnabled && (isRemove ? hovered : !(superview is PasteQueueRow) && (hovered || isHighlighted))
    let shape = NSBezierPath(roundedRect: bounds, xRadius: 8, yRadius: 8)
    if active, glyph != .close {
      (isRemove ? PasteQueueStyle.rowHover : PasteQueueStyle.buttonHover).setFill()
      shape.fill()
    }
    guard let glyph else { return }
    let focused = window?.isKeyWindow == true && window?.firstResponder === self
    guard glyphVisible || focused else { return }
    var color = glyph == .grip ? PasteQueueStyle.muted : PasteQueueStyle.text
    if active, glyph == .close { color = PanelStyle.accent(self) }
    if active, glyph == .close, isHighlighted { color = PasteQueueStyle.muted }
    if let image = glyph.image, let context = NSGraphicsContext.current?.cgContext {
      let rect = NSRect(x: bounds.midX - image.size.width / 2, y: bounds.midY - image.size.height / 2,
        width: image.size.width, height: image.size.height)
      context.beginTransparencyLayer(auxiliaryInfo: nil)
      image.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
      (isEnabled ? color : PasteQueueStyle.disabled).setFill()
      rect.fill(using: .sourceIn)
      context.endTransparencyLayer()
    }
    if focused {
      PanelStyle.accent(self).setStroke()
      shape.lineWidth = 2
      shape.stroke()
    }
  }
  override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
  override func hitTest(_ point: NSPoint) -> NSView? {
    super.hitTest(point) == nil ? nil : self
  }
}

@MainActor
private final class PasteQueueHeader: NSView {
  private var dragCursorTimer: Timer?
  var isDragging: Bool { dragCursorTimer != nil }

  override func draw(_ dirtyRect: NSRect) { PasteQueueStyle.separator(in: bounds) }
  override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
  override func hitTest(_ point: NSPoint) -> NSView? {
    guard let hit = super.hitTest(point) else { return nil }
    return hit is NSButton ? hit : self
  }
  override func mouseDown(with event: NSEvent) {
    guard let window else { return }
    NSCursor.closedHand.set()
    window.performDrag(with: event)
    // WindowServer can consume mouseUp when it owns the window drag.
    dragCursorTimer?.invalidate()
    let timer = Timer(timeInterval: 1 / 30, repeats: true) { [weak self] timer in
      MainActor.assumeIsolated {
        guard let self else { timer.invalidate(); return }
        if NSEvent.pressedMouseButtons & 1 == 0 || self.window?.isVisible != true {
          self.finishDrag()
        }
      }
    }
    dragCursorTimer = timer
    RunLoop.main.add(timer, forMode: .common)
    (window.contentView as? PasteQueueRoot)?.updatePointer(at: event.locationInWindow)
  }

  override func mouseUp(with event: NSEvent) { finishDrag() }

  func finishDrag() {
    guard let dragCursorTimer else { return }
    dragCursorTimer.invalidate()
    self.dragCursorTimer = nil
    (window?.contentView as? PasteQueueRoot)?.updatePointer()
  }
}

@MainActor
private final class PasteQueueHandle: PasteQueueButton {
  var onPress: ((NSEvent) -> Void)?
  var canDrag = false
  override var acceptsFirstResponder: Bool { isEnabled && canDrag }
  override func mouseDown(with event: NSEvent) {
    if isEnabled, canDrag, let onPress {
      window?.makeFirstResponder(self)
      window?.makeKey()
      onPress(event)
    } else { super.mouseDown(with: event) }
  }
  var move: ((Int) -> Bool)?
  override func resetCursorRects() {
    super.resetCursorRects()
    let rect = bounds.intersection(visibleRect)
    if isEnabled, canDrag, !rect.isNull, !rect.isEmpty {
      addCursorRect(rect, cursor: .openHand)
    }
  }
  override func keyDown(with event: NSEvent) {
    if event.keyCode == 126, move?(-1) == true { return }
    if event.keyCode == 125, move?(1) == true { return }
    super.keyDown(with: event)
  }
}

@MainActor
private final class PasteQueueRoot: NSView {
  var locksCursor: (() -> Bool)?
  private var cursorTracking: NSTrackingArea?
  private weak var hoveredButton: PasteQueueButton?
  private weak var hoveredRow: PasteQueueRow?

  override func updateTrackingAreas() {
    super.updateTrackingAreas()
    if let cursorTracking { removeTrackingArea(cursorTracking) }
    // Keep pointer feedback when the floating panel has no key focus.
    let tracking = NSTrackingArea(rect: .zero,
      options: [.mouseEnteredAndExited, .mouseMoved, .activeAlways, .inVisibleRect], owner: self)
    addTrackingArea(tracking)
    cursorTracking = tracking
  }
  override func mouseEntered(with event: NSEvent) { updatePointer(at: event.locationInWindow) }
  override func mouseMoved(with event: NSEvent) { updatePointer(at: event.locationInWindow) }
  override func mouseExited(with event: NSEvent) { clearPointerFeedback() }

  func clearPointerFeedback() {
    updateHover(button: nil, row: nil)
    if locksCursor?() != true { NSCursor.arrow.set() }
  }

  func updatePointer(at point: NSPoint? = nil) {
    guard let window, window.isVisible else { clearPointerFeedback(); return }
    if locksCursor?() == true {
      updateHover(button: nil, row: nil)
      NSCursor.closedHand.set()
      return
    }
    let hit = hitTest(convert(point ?? window.mouseLocationOutsideOfEventStream, from: nil))
    let button = hit as? PasteQueueButton
    let handle = button as? PasteQueueHandle
    let enabled = button?.isEnabled == true && (handle == nil || handle?.canDrag == true)
    let row = hit as? PasteQueueRow ?? hit?.superview as? PasteQueueRow
    let highlightsButton = row == nil || button === row?.remove
    updateHover(button: enabled && highlightsButton ? button : nil, row: row?.remove?.isEnabled == true ? row : nil)
    if hit is PasteQueueHeader || (enabled && handle != nil) {
      NSCursor.openHand.set()
    } else {
      (enabled ? NSCursor.pointingHand : .arrow).set()
    }
  }

  private func updateHover(button: PasteQueueButton?, row: PasteQueueRow?) {
    if hoveredButton !== button {
      hoveredButton?.hovered = false
      hoveredButton = button
      button?.hovered = true
    }
    if hoveredRow !== row {
      hoveredRow?.hovered = false
      hoveredRow = row
      row?.hovered = true
    }
  }
}

@MainActor
private final class PasteQueueDragPreview: NSImageView {
  override func hitTest(_ point: NSPoint) -> NSView? { nil }

  override func draw(_ dirtyRect: NSRect) {
    NSGraphicsContext.saveGraphicsState()
    NSBezierPath(roundedRect: bounds, xRadius: 8, yRadius: 8).addClip()
    super.draw(dirtyRect)
    NSGraphicsContext.restoreGraphicsState()
  }
}

@MainActor
final class NativePasteQueueWindow: NSObject, NSWindowDelegate, NSTableViewDataSource, NSTableViewDelegate {
  private let panel = PasteQueuePanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel],
    backing: .buffered, defer: false)
  var window: NSWindow { panel }
  let table = NSTableView()
  private let header = PasteQueueHeader()
  private let surface = PasteQueueSurface()
  private var draggingHash: String?
  private var dragPreview: (view: PasteQueueDragPreview, offset: NSPoint)?
  private var pendingReorder: String?
  private var displayedItems: [NativePasteQueueItem] = []
  private let visibleCells = NSHashTable<PasteQueueRow>.weakObjects()
  private var dragMonitor: Any?
  private let scroll = NSScrollView()
  private let title = NSTextField(labelWithString: "")
  private let count = NSTextField(labelWithString: "")
  private let exit = PasteQueueButton()
  private let reverse = PasteQueueButton()
  private let more = PasteQueueButton()
  private let emptyTitle = NSTextField(labelWithString: "")
  private let emptyHint = NSTextField(wrappingLabelWithString: "")
  private let empty = NSStackView()
  private let errorText = NSTextField(wrappingLabelWithString: "")
  private let errorBox = NSStackView()
  private let retry = PasteQueueButton()
  private let deleteFailed = PasteQueueButton()
  private let undo = PasteQueueButton()
  private let removalUndo = PasteQueueButton()
  private let media = PanelMedia()
  private let send: ([String: Any]) -> Void
  private var state: NativePasteQueueSnapshot?
  private var observer: NSObjectProtocol?
  private var undoTimer: Timer?
  private var alert: NSAlert?

  init(send: @escaping ([String: Any]) -> Void) {
    self.send = send
    super.init()
    panel.delegate = self
    panel.isReleasedWhenClosed = false
    panel.isFloatingPanel = true
    panel.hidesOnDeactivate = false
    panel.isOpaque = false
    panel.backgroundColor = .clear
    panel.hasShadow = true
    panel.animationBehavior = .none
    panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
    panel.level = NSWindow.Level(rawValue: NSWindow.Level.mainMenu.rawValue - 1)
    panel.title = "Paste Queue"

    panel.acceptsMouseMovedEvents = true
    let root = PasteQueueRoot()
    root.locksCursor = { [weak self] in self?.draggingHash != nil || self?.header.isDragging == true }
    panel.contentView = root
    root.addSubview(surface)
    pin(surface, to: root, inset: 10)
    #if VPASTE_NATIVE_DEBUG
      if ProcessInfo.processInfo.arguments.contains("--native-panel-check") {
        NSLog("[native-queue] material=%@", String(describing: type(of: surface.material)))
      }
    #endif

    header.heightAnchor.constraint(equalToConstant: 55).isActive = true
    let heading = stack([title, count])
    heading.alignment = .centerX
    heading.spacing = 0
    title.font = .systemFont(ofSize: 14, weight: .bold)
    title.textColor = PasteQueueStyle.text
    title.heightAnchor.constraint(equalToConstant: 19).isActive = true
    count.font = .systemFont(ofSize: 10.5)
    count.textColor = PasteQueueStyle.muted
    configure(exit, action: #selector(closeQueue), glyph: .close)
    configure(reverse, action: #selector(reverseQueue), glyph: .reverse)
    configure(more, action: #selector(showMenu), glyph: .more)
    configure(removalUndo, action: #selector(undoRemovedItem), glyph: .undo)
    removalUndo.isHidden = true
    let right = stack([removalUndo, reverse, more], vertical: false)
    right.spacing = 0
    for view in [exit, heading, right] {
      view.translatesAutoresizingMaskIntoConstraints = false
      header.addSubview(view)
    }
    NSLayoutConstraint.activate([
      exit.leadingAnchor.constraint(equalTo: header.leadingAnchor, constant: 8),
      exit.centerYAnchor.constraint(equalTo: header.centerYAnchor, constant: 0.5),
      heading.centerXAnchor.constraint(equalTo: header.centerXAnchor),
      heading.centerYAnchor.constraint(equalTo: header.centerYAnchor, constant: 0.5),
      right.trailingAnchor.constraint(equalTo: header.trailingAnchor, constant: -8),
      right.centerYAnchor.constraint(equalTo: header.centerYAnchor, constant: 0.5),
    ])

    let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("queue"))
    column.resizingMask = .autoresizingMask
    table.addTableColumn(column)
    table.columnAutoresizingStyle = .lastColumnOnlyAutoresizingStyle
    table.headerView = nil
    table.backgroundColor = .clear
    table.style = .plain
    table.rowHeight = 67
    table.intercellSpacing = .zero
    table.selectionHighlightStyle = .none
    table.allowsEmptySelection = true
    table.dataSource = self
    table.delegate = self
    scroll.documentView = table
    scroll.contentView.postsBoundsChangedNotifications = true
    NotificationCenter.default.addObserver(self, selector: #selector(updateHoverAfterScroll),
      name: NSView.boundsDidChangeNotification, object: scroll.contentView)
    scroll.drawsBackground = false
    scroll.hasVerticalScroller = true
    scroll.autohidesScrollers = true
    scroll.scrollerStyle = .overlay

    let body = NSView()
    body.addSubview(scroll)
    pin(scroll, to: body)
    empty.orientation = .vertical
    empty.alignment = .centerX
    empty.spacing = 8
    emptyTitle.font = .systemFont(ofSize: 15, weight: .bold)
    emptyTitle.textColor = PasteQueueStyle.text
    emptyHint.font = .systemFont(ofSize: 12)
    emptyHint.alignment = .center
    emptyHint.textColor = PasteQueueStyle.muted
    empty.addArrangedSubview(emptyTitle)
    empty.addArrangedSubview(emptyHint)
    empty.translatesAutoresizingMaskIntoConstraints = false
    body.addSubview(empty)
    NSLayoutConstraint.activate([
      empty.centerXAnchor.constraint(equalTo: body.centerXAnchor),
      empty.centerYAnchor.constraint(equalTo: body.centerYAnchor),
      empty.widthAnchor.constraint(lessThanOrEqualTo: body.widthAnchor, constant: -60),
    ])
    body.setContentHuggingPriority(.defaultLow, for: .vertical)
    body.heightAnchor.constraint(greaterThanOrEqualToConstant: 56).isActive = true

    configure(retry, action: #selector(retryPaste))
    configure(deleteFailed, action: #selector(removeFailed))
    configure(undo, action: #selector(undoPaste))
    errorText.textColor = .systemRed
    errorText.maximumNumberOfLines = 3
    errorBox.orientation = .vertical
    errorBox.alignment = .leading
    errorBox.addArrangedSubview(errorText)
    errorBox.addArrangedSubview(stack([retry, deleteFailed], vertical: false))
    let content = stack([header, body, errorBox, undo])
    content.spacing = 0
    surface.content.addSubview(content)
    pin(content, to: surface.content, inset: 1)
    for view in content.arrangedSubviews {
      view.widthAnchor.constraint(equalTo: content.widthAnchor).isActive = true
    }
  }

  private var chinese: Bool {
    guard let language = state?.language else { return false }
    return language == "Chinese" || (language.hasPrefix("zh") && language != "zh-Hant")
  }
  private func local(_ english: String, _ chinese: String) -> String { self.chinese ? chinese : (state?.labels?[english] ?? english) }
  private func stack(_ views: [NSView], vertical: Bool = true) -> NSStackView {
    let view = NSStackView(views: views)
    view.orientation = vertical ? .vertical : .horizontal
    view.alignment = vertical ? .leading : .centerY
    view.spacing = 4
    return view
  }
  private func pin(_ child: NSView, to parent: NSView, inset: CGFloat = 0) {
    child.translatesAutoresizingMaskIntoConstraints = false
    NSLayoutConstraint.activate([
      child.leadingAnchor.constraint(equalTo: parent.leadingAnchor, constant: inset),
      child.trailingAnchor.constraint(equalTo: parent.trailingAnchor, constant: -inset),
      child.topAnchor.constraint(equalTo: parent.topAnchor, constant: inset),
      child.bottomAnchor.constraint(equalTo: parent.bottomAnchor, constant: -inset),
    ])
  }
  private func configure(_ button: PasteQueueButton, action: Selector?, glyph: PasteQueueGlyph? = nil) {
    button.target = self
    button.action = action
    button.bezelStyle = .rounded
    if let glyph {
      button.glyph = glyph
      button.title = ""
      button.isBordered = false
      button.focusRingType = .none
      button.widthAnchor.constraint(equalToConstant: glyph == .grip ? 34 : 32).isActive = true
      if glyph != .grip { button.heightAnchor.constraint(equalToConstant: 32).isActive = true }
    }
  }
  private func name(_ button: NSButton, _ label: String) {
    button.setAccessibilityLabel(label)
    button.toolTip = label
  }

  func apply(_ next: NativePasteQueueSnapshot) {
    if let state,
      next.epoch < state.epoch || (next.epoch == state.epoch && next.revision < state.revision) { return }
    let reload = state?.items != next.items || state?.busy != next.busy || state?.language != next.language
    let newSession = state?.epoch != next.epoch
    if reload || newSession || !next.active {
      finishRowDrag(at: nil, restoring: !reload && !newSession)
      pendingReorder = nil
    }
    let rebuild = newSession || state?.busy != next.busy || state?.language != next.language
    let focusForUndo = next.removalUndo != nil && next.removalUndo != state?.removalUndo
    state = next
    #if VPASTE_NATIVE_DEBUG
      let compatibilityMaterial = next.developerCompatibilityMaterial == true
    #else
      let compatibilityMaterial = false
    #endif
    surface.setLiquidGlass(PanelToolbarMaterial.liquidGlass && !compatibilityMaterial)
    panel.appearance = next.theme == "dark" ? NSAppearance(named: .darkAqua)
      : next.theme == "light" ? NSAppearance(named: .aqua) : nil
    panel.title = local("Paste Queue", "粘贴队列")
    title.stringValue = panel.title
    count.stringValue = "\(next.items.count) / \(next.capacity)"
    name(exit, local("Exit Paste Queue", "退出粘贴队列"))
    name(reverse, local("Reverse order", "反转顺序"))
    name(more, local("More queue actions", "更多队列操作"))
    table.setAccessibilityLabel(local("Items to paste", "待粘贴项目"))
    emptyTitle.stringValue = local("Queue is empty", "队列为空")
    emptyHint.stringValue = local("Copy new content, then press ⌘ + V to paste from the queue.",
      "复制新内容后，按 ⌘ + V 从队列粘贴。")
    empty.isHidden = !next.items.isEmpty
    reverse.isEnabled = !next.busy && next.items.count > 1
    more.isEnabled = !next.busy
    alert?.buttons.first?.isEnabled = !next.busy
    showError(next.error?.message, hash: next.error?.hash)
    updateUndo()
    if rebuild {
      displayedItems = next.items
      table.reloadData()
    } else if reload, displayedItems != next.items {
      updateRows(next.items)
    }
    let canUndo = next.active && !next.busy && next.removalUndo != nil
    removalUndo.isHidden = next.removalUndo == nil
    removalUndo.isEnabled = canUndo
    name(removalUndo, local("Restore to queue", "恢复到队列"))
    panel.undoRemoval = canUndo ? { [weak self] in
      guard let self else { return false }
      self.undoRemovedItem()
      return true
    } : nil
    if focusForUndo, canUndo, panel.isVisible, !panel.confirming {
      panel.makeKey()
    } else if !canUndo, !panel.confirming, panel.isKeyWindow, !(panel.firstResponder is PasteQueueHandle) {
      panel.resignKey()
    }
    if newSession { scroll.contentView.scroll(to: .zero) }
    if !next.active { hide() }
    else if reload { (panel.contentView as? PasteQueueRoot)?.updatePointer() }
  }

  private var rowAnimationDuration: TimeInterval {
    NSWorkspace.shared.accessibilityDisplayShouldReduceMotion ? 0 : 0.14
  }

  private func updateRows(_ next: [NativePasteQueueItem]) {
    let oldHashes = Set(displayedItems.map(\.hash))
    let newHashes = Set(next.map(\.hash))
    guard displayedItems.filter({ newHashes.contains($0.hash) }) == next.filter({ oldHashes.contains($0.hash) }) else {
      displayedItems = next
      table.reloadData()
      return
    }
    let vanished = IndexSet(displayedItems.indices.filter { !newHashes.contains(displayedItems[$0].hash) })
    let inserted = IndexSet(next.indices.filter { !oldHashes.contains(next[$0].hash) })
    let clip = scroll.contentView
    let origin = clip.bounds.origin
    let firstVisible = table.row(at: NSPoint(x: 1, y: table.visibleRect.minY))
    let anchor = origin.y > 0 && displayedItems.indices.contains(firstVisible)
      ? next.firstIndex(where: { $0.hash == displayedItems[firstVisible].hash }) : nil
    let anchorDelta = anchor.map { CGFloat($0 - firstVisible) * table.rowHeight } ?? 0
    NSAnimationContext.runAnimationGroup { context in
      context.duration = rowAnimationDuration
      let fade: NSTableView.AnimationOptions = context.duration > 0 ? .effectFade : []
      table.beginUpdates()
      displayedItems = next
      if !vanished.isEmpty { table.removeRows(at: vanished, withAnimation: fade) }
      if !inserted.isEmpty { table.insertRows(at: inserted, withAnimation: fade) }
      table.endUpdates()
    }
    let target = NSPoint(x: origin.x, y: origin.y + anchorDelta)
    if clip.bounds.origin != target {
      clip.scroll(to: target)
      scroll.reflectScrolledClipView(clip)
    }
    for cell in visibleCells.allObjects {
      cell.updatePosition?(cell.itemHash == next.first?.hash)
      cell.handle?.canDrag = next.count > 1
    }
    panel.invalidateCursorRects(for: table)
  }

  func showActionError(_ message: String, epoch: UInt64) {
    guard let state, state.epoch == epoch else { return }
    if let hash = pendingReorder, let target = state.items.firstIndex(where: { $0.hash == hash }) {
      pendingReorder = nil
      previewMove(hash, to: target)
    }
    showError(message)
  }

  private func showError(_ message: String?, hash: String? = nil) {
    errorBox.isHidden = message == nil
    errorText.stringValue = message ?? ""
    retry.title = local("Retry", "重试")
    deleteFailed.title = local("Delete", "删除")
    retry.isHidden = hash == nil
    deleteFailed.isHidden = hash == nil
    retry.isEnabled = state?.busy == false
    deleteFailed.isEnabled = retry.isEnabled
  }

  private func updateUndo() {
    undoTimer?.invalidate()
    let remaining = (state?.undoExpiresAt ?? 0) / 1000 - Date().timeIntervalSince1970
    undo.isHidden = remaining <= 0
    undo.title = local("Pasted from queue · Restore to queue", "已从队列粘贴 · 恢复到队列")
    undo.isEnabled = state?.busy == false
    if remaining > 0 {
      undoTimer = Timer.scheduledTimer(withTimeInterval: remaining, repeats: false) { [weak self] _ in
        MainActor.assumeIsolated { self?.undo.isHidden = true }
      }
    }
  }

  func order(x: Double, y: Double, width: Double, height: Double) {
    panel.setContentSize(NSSize(width: width, height: height))
    let desktopTop = CGFloat(CGDisplayPixelsHigh(CGMainDisplayID()))
    panel.setFrameTopLeftPoint(NSPoint(x: x, y: desktopTop - y))
    panel.contentView?.layoutSubtreeIfNeeded()
    panel.orderFrontRegardless()
    publishFrame()
    if observer == nil {
      observer = NSWorkspace.shared.notificationCenter.addObserver(
        forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
      ) { [weak self] notification in
        MainActor.assumeIsolated {
          guard let self else { return }
          if let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication,
            app.processIdentifier != ProcessInfo.processInfo.processIdentifier {
            self.finishRowDrag(at: nil)
            self.header.finishDrag()
            (self.panel.contentView as? PasteQueueRoot)?.clearPointerFeedback()
          }
          self.send(["op": "foreground"])
        }
      }
    }
  }
  func hide() {
    panel.undoRemoval = nil
    if let observer {
      NSWorkspace.shared.notificationCenter.removeObserver(observer)
      self.observer = nil
    }
    finishRowDrag(at: nil)
    if let alert {
      self.alert = nil
      panel.endSheet(alert.window, returnCode: .abort)
    }
    panel.confirming = false
    send(["op": "confirming", "value": false])
    panel.orderOut(nil)
    header.finishDrag()
    (panel.contentView as? PasteQueueRoot)?.clearPointerFeedback()
    send(["op": "frame"])
    undoTimer?.invalidate()
    media.clear()
  }
  @objc private func updateHoverAfterScroll() {
    if panel.isVisible { (panel.contentView as? PasteQueueRoot)?.updatePointer() }
  }

  func windowDidMove(_ notification: Notification) { if panel.isVisible { publishFrame() } }
  func windowShouldClose(_ sender: NSWindow) -> Bool { closeQueue(); return false }
  private func publishFrame() {
    let frame = panel.frame
    send(["op": "frame", "frame": [frame.minX, frame.minY, frame.width, frame.height]])
  }
  private func action(_ op: String, _ fields: [String: Any] = [:]) {
    guard let state, state.active else { return }
    if op == "paste", !panel.confirming, panel.isKeyWindow {
      panel.resignKey()
    }
    var payload = fields
    payload["op"] = op
    payload["epoch"] = state.epoch
    send(payload)
  }

  @objc private func clearQueue() {
    guard let epoch = state?.epoch, alert == nil else { return }
    let sheet = NSAlert()
    alert = sheet
    sheet.messageText = local("Clear queue", "清空队列")
    sheet.informativeText = local("Clear every queued item? Queue mode will remain active.", "清空全部待粘贴项目？队列模式会保持激活。")
    let commit = sheet.addButton(withTitle: sheet.messageText)
    commit.hasDestructiveAction = true
    commit.isEnabled = state?.busy == false
    sheet.addButton(withTitle: local("Keep", "保留")).keyEquivalent = "\u{1b}"
    send(["op": "foreground"])
    send(["op": "confirming", "value": true])
    panel.confirming = true
    NSApp.activate(ignoringOtherApps: true)
    panel.makeKeyAndOrderFront(nil)
    sheet.beginSheetModal(for: panel) { [weak self, weak sheet] result in
      guard let self, let sheet, self.alert === sheet else { return }
      let restore = NSApp.isActive
      self.alert = nil
      self.panel.confirming = false
      self.send(["op": "confirming", "value": false])
      guard result != .abort, self.state?.epoch == epoch else { return }
      let confirmed = result == .alertFirstButtonReturn
      self.action(confirmed ? "clear" : "cancel", ["restore": restore])
    }
  }
  @objc private func closeQueue() { action("close") }
  @objc private func reverseQueue() { action("reverse") }
  @objc private func undoRemovedItem() {
    guard state?.busy == false, let id = state?.removalUndo else { return }
    action("undo-remove", ["removalUndo": id])
  }
  @objc private func undoPaste() { action("undo") }
  @objc private func retryPaste() { if let hash = state?.error?.hash { action("paste", ["hash": hash]) } }
  @objc private func removeFailed() { if let hash = state?.error?.hash { action("remove", ["hash": hash]) } }
  @objc private func showMenu() {
    let menu = NSMenu()
    menu.autoenablesItems = false
    let clear = menu.addItem(withTitle: local("Clear queue", "清空队列"),
      action: #selector(clearQueue), keyEquivalent: "")
    clear.target = self
    clear.isEnabled = state?.busy == false && state?.items.isEmpty == false
    let button = more.convert(more.bounds, to: nil)
    // Leave room for the menu chrome above AppKit's content anchor.
    let topLeft = NSPoint(x: button.midX - menu.size.width / 2, y: button.minY - 8)
    menu.popUp(positioning: nil, at: more.convert(topLeft, from: nil), in: more)
  }

  func numberOfRows(in tableView: NSTableView) -> Int { displayedItems.count }
  func tableView(_ tableView: NSTableView, shouldSelectRow row: Int) -> Bool { false }
  func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
    guard let state, displayedItems.indices.contains(row) else { return nil }
    let item = displayedItems[row]
    let cell = PasteQueueRow()
    cell.itemHash = item.hash
    if dragPreview != nil, draggingHash == item.hash { cell.alphaValue = 0 }
    visibleCells.add(cell)
    let handle = PasteQueueHandle()
    configure(handle, action: nil, glyph: .grip)
    cell.handle = handle
    handle.canDrag = displayedItems.count > 1
    handle.onPress = { [weak self, weak cell] event in
      if let cell { self?.trackRowDrag(cell, from: event) }
    }
    handle.move = { [weak self] delta in self?.move(item.hash, by: delta) == true }
    handle.isEnabled = !state.busy
    name(handle, local("Drag to reorder", "拖动调整顺序"))
    handle.setAccessibilityCustomActions([
      NSAccessibilityCustomAction(name: local("Move up", "上移")) { [weak self] in
        self?.move(item.hash, by: -1) == true
      },
      NSAccessibilityCustomAction(name: local("Move down", "下移")) { [weak self] in
        self?.move(item.hash, by: 1) == true
      },
    ])
    let paste = PasteQueueButton()
    paste.isBordered = false
    paste.title = ""
    paste.target = self
    paste.action = #selector(pasteRow(_:))
    paste.identifier = NSUserInterfaceItemIdentifier(item.hash)
    paste.isEnabled = !state.busy
    let title = NSTextField(labelWithString: item.title.replacingOccurrences(of: "\n", with: " "))
    title.lineBreakMode = .byTruncatingTail
    title.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    title.font = .systemFont(ofSize: 12.5)
    title.textColor = PasteQueueStyle.text
    title.heightAnchor.constraint(equalToConstant: 18).isActive = true
    let type = NSTextField(labelWithString: "")
    type.font = .systemFont(ofSize: 10.5)
    type.textColor = PasteQueueStyle.muted
    let next = PasteQueueBadge(followsSystemTransparency: true)
    next.label.stringValue = local("Next", "下一项")
    next.updateColor()
    let labels = stack([title, type, next])
    labels.spacing = 3
    let preview = PasteQueueThumbnail()
    preview.widthAnchor.constraint(equalToConstant: 38).isActive = true
    preview.heightAnchor.constraint(equalToConstant: 38).isActive = true
    if let color = item.color, color.count == 4 {
      preview.swatch = NSColor(srgbRed: color[0] / 255, green: color[1] / 255,
        blue: color[2] / 255, alpha: color[3])
    } else if let image = item.image {
      media.load(image, pixels: 96) { [weak self, weak preview] result in
        guard let self, let preview else { return }
        if let result { preview.image = result }
        else if let source = item.source, source != image {
          self.media.load(source, pixels: 96) { [weak preview] in preview?.image = $0 }
        }
      }
    }
    let rowContent = stack(item.color != nil || item.image != nil ? [preview, labels] : [labels], vertical: false)
    rowContent.spacing = 10
    paste.addSubview(rowContent)
    pin(rowContent, to: paste, inset: 4)
    type.stringValue = item.kind
    cell.updatePosition = { isFirst in
      type.isHidden = isFirst
      next.isHidden = !isFirst
      paste.setAccessibilityLabel("\(title.stringValue), \(isFirst ? next.label.stringValue : item.kind)")
    }
    cell.updatePosition?(row == 0)
    let remove = PasteQueueButton()
    configure(remove, action: #selector(removeRow(_:)), glyph: .remove)
    name(remove, local("Remove from queue", "从队列移除"))
    remove.identifier = NSUserInterfaceItemIdentifier(item.hash)
    remove.isEnabled = !state.busy
    remove.glyphVisible = false
    cell.remove = remove
    for control in [handle, paste, remove] {
      control.translatesAutoresizingMaskIntoConstraints = false
      cell.addSubview(control)
    }
    NSLayoutConstraint.activate([
      handle.leadingAnchor.constraint(equalTo: cell.leadingAnchor),
      handle.topAnchor.constraint(equalTo: cell.topAnchor),
      handle.bottomAnchor.constraint(equalTo: cell.bottomAnchor, constant: 1),
      paste.leadingAnchor.constraint(equalTo: handle.trailingAnchor),
      paste.trailingAnchor.constraint(equalTo: remove.leadingAnchor),
      paste.topAnchor.constraint(equalTo: handle.topAnchor),
      paste.bottomAnchor.constraint(equalTo: handle.bottomAnchor),
      remove.trailingAnchor.constraint(equalTo: cell.trailingAnchor, constant: -8),
      remove.centerYAnchor.constraint(equalTo: handle.centerYAnchor),
    ])
    return cell
  }

  @objc private func pasteRow(_ sender: NSButton) {
    if let hash = sender.identifier?.rawValue { action("paste", ["hash": hash]) }
  }
  @objc private func removeRow(_ sender: NSButton) {
    if let hash = sender.identifier?.rawValue { action("remove", ["hash": hash]) }
  }
  private func move(_ hash: String, by delta: Int) -> Bool {
    let items = state?.items ?? []
    guard let index = items.firstIndex(where: { $0.hash == hash }) else { return false }
    return move(hash, to: index + delta)
  }
  private func move(_ hash: String, to target: Int) -> Bool {
    guard let state, !state.busy, state.items.indices.contains(target) else { return false }
    var hashes = state.items.map(\.hash)
    guard let source = hashes.firstIndex(of: hash), source != target else { return false }
    hashes.insert(hashes.remove(at: source), at: target)
    action("reorder", ["hashes": hashes])
    return true
  }
  private func trackRowDrag(_ row: PasteQueueRow, from down: NSEvent) {
    guard dragMonitor == nil, pendingReorder == nil, displayedItems.count > 1 else { return }
    let hash = row.itemHash
    let origin = down.locationInWindow
    // The original grip can scroll out of view as the table moves.
    dragMonitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDragged, .leftMouseUp, .keyDown]) {
      [weak self, weak row] event in
      guard let self else { return event }
      if event.type == .keyDown {
        guard event.keyCode == 53, self.draggingHash != nil else { return event }
        self.finishRowDrag(at: nil)
        return nil
      }
      let location = event.locationInWindow
      if event.type == .leftMouseUp {
        self.finishRowDrag(at: event.window === self.panel ? self.table.convert(location, from: nil) : nil)
        return event
      } else if event.window === self.panel,
        self.draggingHash != nil || hypot(location.x - origin.x, location.y - origin.y) >= 3 {
        if self.draggingHash == nil {
          self.draggingHash = hash
          if let row { self.beginDragPreview(for: row, at: origin) }
        }
        if let preview = self.dragPreview, let root = self.panel.contentView {
          let pointer = root.convert(location, from: nil)
          preview.view.setFrameOrigin(NSPoint(x: pointer.x - preview.offset.x, y: pointer.y - preview.offset.y))
        }
        (self.panel.contentView as? PasteQueueRoot)?.updatePointer(at: location)
        _ = self.table.autoscroll(with: event)
        if let target = self.dragTarget(for: hash, at: self.table.convert(location, from: nil)) {
          self.previewMove(hash, to: target)
        }
      }
      return nil
    }
  }

  private func beginDragPreview(for row: PasteQueueRow, at origin: NSPoint) {
    guard let root = panel.contentView, row.window === panel, !row.bounds.isEmpty,
      let bitmap = row.bitmapImageRepForCachingDisplay(in: row.bounds) else { return }
    row.cacheDisplay(in: row.bounds, to: bitmap)
    let image = NSImage(size: row.bounds.size)
    image.addRepresentation(bitmap)
    let frame = row.convert(row.bounds, to: root)
    let view = PasteQueueDragPreview(frame: frame)
    view.image = image
    view.imageScaling = .scaleNone
    view.identifier = NSUserInterfaceItemIdentifier(row.itemHash)
    view.setAccessibilityElement(false)
    view.wantsLayer = true
    panel.effectiveAppearance.performAsCurrentDrawingAppearance {
      view.layer?.backgroundColor = NSColor.controlBackgroundColor.cgColor
    }
    let shadow = NSShadow()
    shadow.shadowColor = NSColor.black.withAlphaComponent(PanelStyle.dark(row) ? 0.36 : 0.22)
    shadow.shadowBlurRadius = 7
    shadow.shadowOffset = NSSize(width: 0, height: -2)
    view.shadow = shadow
    view.alphaValue = 0.75
    root.addSubview(view, positioned: .above, relativeTo: nil)
    view.layer?.masksToBounds = false
    view.layer?.cornerRadius = 8
    view.layer?.shadowPath = CGPath(roundedRect: view.bounds, cornerWidth: 8, cornerHeight: 8, transform: nil)
    let pointer = root.convert(origin, from: nil)
    dragPreview = (view, NSPoint(x: pointer.x - frame.minX, y: pointer.y - frame.minY))
    row.alphaValue = 0
  }

  private func dragTarget(for hash: String, at point: NSPoint) -> Int? {
    guard table.visibleRect.contains(point),
      let source = displayedItems.firstIndex(where: { $0.hash == hash }) else { return nil }
    let slot = Self.insertionSlot(y: point.y, rows: displayedItems.indices.map { table.rect(ofRow: $0) })
    return slot > source ? slot - 1 : slot
  }

  private func previewMove(_ hash: String, to target: Int) {
    guard let source = displayedItems.firstIndex(where: { $0.hash == hash }), source != target else { return }
    displayedItems.insert(displayedItems.remove(at: source), at: target)
    NSAnimationContext.runAnimationGroup { context in
      context.duration = rowAnimationDuration
      table.beginUpdates()
      table.moveRow(at: source, to: target)
      table.endUpdates()
    }
    if source == 0 || target == 0 {
      let first = displayedItems.first?.hash
      for cell in visibleCells.allObjects {
        cell.updatePosition?(cell.itemHash == first)
      }
    }
  }

  private func finishRowDrag(at point: NSPoint?, restoring: Bool = true) {
    if let dragMonitor {
      NSEvent.removeMonitor(dragMonitor)
      self.dragMonitor = nil
    }
    guard let hash = draggingHash else { return }
    draggingHash = nil
    if let dragPreview {
      dragPreview.view.removeFromSuperview()
      self.dragPreview = nil
      for cell in visibleCells.allObjects where cell.itemHash == hash { cell.alphaValue = 1 }
    }
    let root = panel.contentView as? PasteQueueRoot
    defer { root?.updatePointer(at: point.map { table.convert($0, to: nil) }) }
    guard restoring, let state, let original = state.items.firstIndex(where: { $0.hash == hash }) else { return }
    let target = point.flatMap { dragTarget(for: hash, at: $0) }
    previewMove(hash, to: target ?? original)
    if let target, target != original {
      pendingReorder = hash
      action("reorder", ["hashes": displayedItems.map(\.hash)])
    }
  }
  static func insertionSlot(y: CGFloat, rows: [NSRect]) -> Int {
    rows.firstIndex { y < $0.midY } ?? rows.count
  }
}

typealias PasteQueueRequest = @convention(c) (UnsafePointer<UInt8>?, Int) -> Void
@MainActor private var nativePasteQueue: NativePasteQueueWindow?

@_cdecl("vpaste_native_queue_update")
func vpasteNativeQueueUpdate(_ callback: PasteQueueRequest, _ bytes: UnsafePointer<UInt8>, _ length: Int) {
  let data = Data(bytes: bytes, count: length)
  MainActor.assumeIsolated {
    if let state = try? JSONDecoder().decode(NativePasteQueueSnapshot.self, from: data) {
      if nativePasteQueue == nil, state.active {
        nativePasteQueue = NativePasteQueueWindow { request in
          guard let data = try? JSONSerialization.data(withJSONObject: request) else { return }
          data.withUnsafeBytes { callback($0.bindMemory(to: UInt8.self).baseAddress, data.count) }
        }
      }
      nativePasteQueue?.apply(state)
    } else if let value = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
      let epoch = (value["epoch"] as? NSNumber)?.uint64Value,
      let message = value["actionError"] as? String {
      nativePasteQueue?.showActionError(message, epoch: epoch)
    }
  }
}

@_cdecl("vpaste_native_queue_order")
func vpasteNativeQueueOrder(_ x: Double, _ y: Double, _ width: Double, _ height: Double) -> Bool {
  MainActor.assumeIsolated {
    guard let nativePasteQueue else { return false }
    nativePasteQueue.order(x: x, y: y, width: width, height: height)
    return true
  }
}

@_cdecl("vpaste_native_queue_hide")
func vpasteNativeQueueHide() {
  MainActor.assumeIsolated { nativePasteQueue?.hide() }
}
