import AppKit

struct PanelDisplayOptions: Equatable {
  var reducedTransparency: Bool
  var increasedContrast: Bool

  @MainActor static var system: Self {
    let workspace = NSWorkspace.shared
    return Self(reducedTransparency: workspace.accessibilityDisplayShouldReduceTransparency,
      increasedContrast: workspace.accessibilityDisplayShouldIncreaseContrast)
  }
}

// One system glass surface for the panel. Cards and controls stay in contentView,
// the documented embedding point for NSGlassEffectView (not arbitrary subviews).
@MainActor
final class PanelBackdrop: NSView {
  let contentView: NSView
  private(set) var materialName = "frosted-glass"
  private let tint: PanelBackdropContent
  private let edge: PanelBackdropEdge
  private weak var toolbar: PanelToolbar?
  private let workspaceCenter = NSWorkspace.shared.notificationCenter
  private var displayObserver: NSObjectProtocol?
  var onDisplayOptionsChanged: ((PanelDisplayOptions) -> Void)?
  private var displayOptions: PanelDisplayOptions?
  private var liquidGlass = false

  init(scale: CGFloat, onboarding: Bool = false, liquidGlass: Bool = PanelToolbarMaterial.liquidGlass,
    readDisplayOptions: @escaping @MainActor () -> PanelDisplayOptions = { .system }) {
    tint = PanelBackdropContent(onboarding: onboarding)
    contentView = tint
    edge = PanelBackdropEdge(radius: 18 * scale)
    super.init(frame: .zero)
    contentView.autoresizingMask = [.width, .height]
    let effect = makeEffect(radius: edge.radius, liquidGlass: liquidGlass)
    effect.frame = bounds
    effect.autoresizingMask = [.width, .height]
    addSubview(effect)
    edge.frame = bounds
    edge.autoresizingMask = [.width, .height]
    addSubview(edge)
    displayObserver = workspaceCenter.addObserver(
      forName: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification,
      object: NSWorkspace.shared, queue: .main
    ) { [weak self] _ in
      MainActor.assumeIsolated {
        guard let self else { return }
        let options = readDisplayOptions()
        self.updateDisplayOptions(options)
        self.onDisplayOptionsChanged?(options)
      }
    }
    updateDisplayOptions(readDisplayOptions())
  }

  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

  deinit {
    if let displayObserver { workspaceCenter.removeObserver(displayObserver) }
  }

  func installToolbar(_ toolbar: PanelToolbar) {
    self.toolbar = toolbar
    addSubview(toolbar, positioned: .below, relativeTo: edge)
    toolbar.usesLiquidGlass = liquidGlass
    toolbar.surfaceRadius = edge.radius
    if let displayOptions { toolbar.displayOptions = displayOptions }
  }

  override func accessibilityChildren() -> [Any]? {
    // Navigation is above the window material and should be read before history.
    NSAccessibility.unignoredChildren(from: Array(subviews.reversed()))
  }

  private func updateDisplayOptions(_ options: PanelDisplayOptions) {
    guard displayOptions != options else { return }
    displayOptions = options
    tint.reducedTransparency = options.reducedTransparency
    edge.isHidden = liquidGlass && !options.increasedContrast
    edge.increasedContrast = options.increasedContrast
    toolbar?.displayOptions = options
  }

  private func makeEffect(radius: CGFloat, liquidGlass: Bool) -> NSView {
    #if VPASTE_LIQUID_GLASS_SDK
      if liquidGlass, #available(macOS 26.0, *) {
        let glass = NSGlassEffectView()
        glass.style = .clear
        glass.cornerRadius = radius
        glass.contentView = contentView
        self.liquidGlass = true
        materialName = "liquid-glass (NSGlassEffectView)"
        return glass
      }
    #endif
    let glass = NSVisualEffectView()
    glass.material = .hudWindow
    glass.blendingMode = .behindWindow
    glass.state = .active
    glass.wantsLayer = true
    glass.layer?.cornerRadius = radius
    glass.layer?.maskedCorners = [.layerMinXMaxYCorner, .layerMaxXMaxYCorner]
    glass.layer?.masksToBounds = true
    glass.addSubview(contentView)
    return glass
  }
}

// Tint above the system glass, below cards and toolbar.
@MainActor
private final class PanelBackdropContent: NSView {
  private let onboarding: Bool
  var reducedTransparency = false {
    didSet { if oldValue != reducedTransparency { needsDisplay = true } }
  }
  override var isOpaque: Bool { reducedTransparency }

  init(onboarding: Bool) {
    self.onboarding = onboarding
    super.init(frame: .zero)
  }

  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    needsDisplay = true
  }

  override func draw(_ dirtyRect: NSRect) {
    let tint = reducedTransparency ? NSColor.windowBackgroundColor : PanelStyle.dark(self)
      ? PanelStyle.rgb(0x161b22, onboarding ? 0.90 : 0.36)
      : PanelStyle.rgb(0xf2f5f2, onboarding ? 0.88 : 0.30)
    tint.setFill()
    bounds.fill(using: .sourceOver)
  }
}

@MainActor
private final class PanelBackdropEdge: NSView {
  let radius: CGFloat
  var increasedContrast = false {
    didSet { if oldValue != increasedContrast { needsDisplay = true } }
  }

  init(radius: CGFloat) {
    self.radius = radius
    super.init(frame: .zero)
    setAccessibilityElement(false)
  }

  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
  override func hitTest(_ point: NSPoint) -> NSView? { nil }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    needsDisplay = true
  }

  override func draw(_ dirtyRect: NSRect) {
    guard let context = NSGraphicsContext.current?.cgContext else { return }
    let dark = PanelStyle.dark(self)
    let outer = increasedContrast
      ? (dark ? NSColor.white : NSColor.black).withAlphaComponent(0.45)
      : NSColor.black.withAlphaComponent(dark ? 0.35 : 0.10)
    context.setStrokeColor(outer.cgColor)
    context.setLineWidth(0.5)
    context.addPath(panelTopRoundedPath(bounds.insetBy(dx: 0.25, dy: 0.25), radius: radius - 0.25))
    context.strokePath()
    context.setStrokeColor(NSColor.white.withAlphaComponent(dark ? 0.12 : 0.65).cgColor)
    context.setLineWidth(1)
    context.addPath(panelTopRoundedPath(bounds.insetBy(dx: 1, dy: 1), radius: radius - 1, topOnly: true))
    context.strokePath()
  }
}

func panelTopRoundedPath(_ rect: NSRect, radius: CGFloat, topOnly: Bool = false) -> CGPath {
  let radius = max(0, min(radius, rect.width / 2, rect.height))
  guard radius > 0 else { return CGPath(rect: rect, transform: nil) }
  let path = CGMutablePath()
  path.move(to: CGPoint(x: rect.minX, y: topOnly ? rect.maxY - radius : rect.minY))
  path.addArc(tangent1End: CGPoint(x: rect.minX, y: rect.maxY),
    tangent2End: CGPoint(x: rect.midX, y: rect.maxY), radius: radius)
  path.addArc(tangent1End: CGPoint(x: rect.maxX, y: rect.maxY),
    tangent2End: CGPoint(x: rect.maxX, y: rect.minY), radius: radius)
  if !topOnly {
    path.addLine(to: CGPoint(x: rect.maxX, y: rect.minY))
    path.closeSubpath()
  }
  return path
}
