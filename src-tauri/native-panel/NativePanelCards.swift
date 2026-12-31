import AppKit
import QuartzCore
import UniformTypeIdentifiers

final class PanelListLayout: NSCollectionViewFlowLayout {
  override init() {
    super.init()
    // NSCollectionView uses the flow direction to permit horizontal resizing.
    scrollDirection = .horizontal
  }
  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
  var cardWidth: CGFloat = 220
  var gap: CGFloat = 16
  var inset: CGFloat = 16
  var itemCount = 0
  var viewportSize = NSSize(width: 1, height: 240)
  var verticalInset: CGFloat = 12
  var maximumCardHeight: CGFloat = 230
  private var inserted = Set<IndexPath>()
  private var removed = Set<IndexPath>()
  var cardHeight: CGFloat {
    min(maximumCardHeight, max(100, viewportSize.height - verticalInset * 2))
  }
  override var collectionViewContentSize: NSSize {
    NSSize(
      width: max(
        viewportSize.width,
        CGFloat(itemCount) * (cardWidth + gap) + inset * 2
          - gap),
      height: viewportSize.height)
  }
  override func layoutAttributesForItem(at indexPath: IndexPath)
    -> NSCollectionViewLayoutAttributes?
  {
    guard indexPath.item >= 0, indexPath.item < itemCount else { return nil }
    return cardAttributes(at: indexPath)
  }
  private func cardAttributes(at indexPath: IndexPath) -> NSCollectionViewLayoutAttributes {
    let value = NSCollectionViewLayoutAttributes(forItemWith: indexPath)
    value.frame = NSRect(
      x: inset + CGFloat(indexPath.item) * (cardWidth + gap), y: verticalInset,
      width: cardWidth, height: cardHeight)
    return value
  }
  override func layoutAttributesForElements(in rect: NSRect) -> [NSCollectionViewLayoutAttributes] {
    let count = itemCount
    let first = min(count, max(0, Int(floor((rect.minX - inset) / (cardWidth + gap)))))
    let last = min(count, max(first, Int(ceil((rect.maxX - inset) / (cardWidth + gap))) + 1))
    return (first..<last).compactMap {
      layoutAttributesForItem(at: IndexPath(item: $0, section: 0))
    }
  }
  override func prepare(forCollectionViewUpdates updateItems: [NSCollectionViewUpdateItem]) {
    super.prepare(forCollectionViewUpdates: updateItems)
    inserted = Set(updateItems.filter { $0.updateAction == .insert }.compactMap(\.indexPathAfterUpdate))
    removed = Set(updateItems.filter { $0.updateAction == .delete }.compactMap(\.indexPathBeforeUpdate))
  }
  override func initialLayoutAttributesForAppearingItem(at indexPath: IndexPath)
    -> NSCollectionViewLayoutAttributes?
  {
    guard inserted.contains(indexPath) else {
      return super.initialLayoutAttributesForAppearingItem(at: indexPath)
    }
    let value = cardAttributes(at: indexPath)
    value.alpha = 0
    return value
  }
  override func finalLayoutAttributesForDisappearingItem(at indexPath: IndexPath)
    -> NSCollectionViewLayoutAttributes?
  {
    guard removed.contains(indexPath) else {
      return super.finalLayoutAttributesForDisappearingItem(at: indexPath)
    }
    let value = cardAttributes(at: indexPath)
    value.alpha = 0
    return value
  }
  override func finalizeCollectionViewUpdates() {
    super.finalizeCollectionViewUpdates()
    inserted.removeAll()
    removed.removeAll()
  }
  override func shouldInvalidateLayout(forBoundsChange newBounds: NSRect) -> Bool {
    newBounds.size != collectionView?.bounds.size
  }
}
final class PanelList: NSCollectionView {
  var keyHandler: ((NSEvent) -> Bool)?
  override func keyDown(with event: NSEvent) {
    if keyHandler?(event) != true { super.keyDown(with: event) }
  }
  override var acceptsFirstResponder: Bool { true }
}
class PanelScroll: NSScrollView {
  // NSCollectionView updates these again during layout, after documentView's
  // setter returns. Reject that automatic opt-in while retaining the document's
  // full horizontal extent for wheel/keyboard scrolling.
  override var hasHorizontalScroller: Bool {
    get { super.hasHorizontalScroller }
    set { super.hasHorizontalScroller = false }
  }
  override var hasVerticalScroller: Bool {
    get { super.hasVerticalScroller }
    set { super.hasVerticalScroller = false }
  }
  override init(frame: NSRect) {
    super.init(frame: frame)
    hasHorizontalScroller = false
    hasVerticalScroller = false
    horizontalScrollElasticity = .none
    verticalScrollElasticity = .none
  }
  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

  // Use the dominant axis, as the main panel does. A mostly vertical trackpad
  // gesture often contains a small X delta; it must still browse the row.
  static func targetOffset(
    current: CGFloat, maximum: CGFloat, deltaX: CGFloat, deltaY: CGFloat, precise: Bool
  ) -> CGFloat {
    let delta = abs(deltaY) > abs(deltaX) ? deltaY : deltaX
    return max(0, min(max(0, maximum), current - delta * (precise ? 1 : 12)))
  }
  override func scrollWheel(with event: NSEvent) {
    var point = contentView.bounds.origin
    point.x = Self.targetOffset(
      current: point.x, maximum: (documentView?.bounds.width ?? 0) - contentView.bounds.width,
      deltaX: event.scrollingDeltaX, deltaY: event.scrollingDeltaY,
      precise: event.hasPreciseScrollingDeltas)
    point.y = 0
    contentView.scroll(to: point)
    reflectScrolledClipView(contentView)
  }
}

@MainActor
final class PanelCardItem: NSCollectionViewItem {
  static let removalMotionKey = "history-removal-position"
  var cardView: PanelCardView { view as! PanelCardView }
  override func loadView() { view = PanelCardView(frame: .zero) }
  override func prepareForReuse() {
    super.prepareForReuse()
    cardView.layer?.removeAnimation(forKey: Self.removalMotionKey)
    cardView.releaseContent()
  }
}

enum PanelFileIcons {
  private static let queue = DispatchQueue(label: "vPaste.file-icons", qos: .userInitiated)
  private static let cache: NSCache<NSString, NSImage> = {
    let cache = NSCache<NSString, NSImage>()
    cache.countLimit = 64
    return cache
  }()

  static func contentType(directory: Bool, extension suffix: String) -> UTType {
    if directory { return .folder }
    guard !suffix.isEmpty, let type = UTType(filenameExtension: suffix.lowercased()),
      !type.isDynamic else { return .data }
    return type
  }

  @MainActor
  static func load(directory: Bool, extension suffix: String, completion: @escaping (NSImage) -> Void) {
    let key = directory ? "folder" : "." + suffix.lowercased()
    if let icon = cache.object(forKey: key as NSString) {
      completion(icon)
      return
    }
    queue.async {
      let type = contentType(directory: directory, extension: suffix)
      let icon = cache.object(forKey: key as NSString) ?? NSWorkspace.shared.icon(for: type)
      cache.setObject(icon, forKey: key as NSString)
      DispatchQueue.main.async { completion(icon) }
    }
  }
}

@MainActor
private final class PanelCardContent: NSView {
  override var isFlipped: Bool { true }
}

@MainActor
final class PanelCardView: NSView, NSDraggingSource {
  override var isFlipped: Bool { true }
  private let content = PanelCardContent()
  private let title = NSTextField(labelWithString: "")
  private let age = NSTextField(labelWithString: "")
  private var relativeAge = ""
  func setQuickHint(_ index: Int?) {
    if let index, index < 9 { age.stringValue = "⌥\(index + 1)" }
    else { age.stringValue = relativeAge }
  }
  private let icon = NSImageView()
  private let image = NSImageView()
  private let dimensions = NSTextField(labelWithString: "")
  private let text = NSTextView()
  private let textScroll = NSScrollView()
  private let textFade = CAGradientLayer()
  private var plainTextEnd = 0
  private let formatTag = NSTextField(labelWithString: "")
  private let pinMark = PanelPinBadge()
  var togglePin: (() -> Void)?
  private var pinHovered = false {
    didSet { if pinHovered != oldValue { updatePinVisibility() } }
  }
  private func updatePinVisibility() {
    pinMark.pin.isEnabled = !queueSelectionMode
    if !queueSelectionMode, let hash = card?.hash, let label = pinMark.pin.toolTip {
      setAccessibilityCustomActions([NSAccessibilityCustomAction(name: label) { [weak self] in
        guard let self, self.card?.hash == hash, !self.queueSelectionMode,
          let toggle = self.togglePin else { return false }
        toggle()
        return true
      }])
    } else { setAccessibilityCustomActions([]) }
    let hidden = card == nil || (card?.isPinned != true && (!pinHovered || queueSelectionMode))
    if pinMark.isHidden != hidden {
      pinMark.isHidden = hidden
      needsLayout = true
      window?.invalidateCursorRects(for: self)
    }
  }
  @objc private func clickPin() {
    guard card != nil, !queueSelectionMode else { return }
    togglePin?()
  }
  func showPin(_ pinned: Bool, animated: Bool) {
    card?.pinned = pinned
    pinMark.configure(pinned: pinned)
    updatePinVisibility()
    pinMark.layer?.removeAnimation(forKey: "pin")
    if animated && !reduceMotion {
      let bounce = CASpringAnimation(keyPath: "transform.scale")
      bounce.fromValue = 0.84
      bounce.toValue = 1
      bounce.stiffness = 320
      bounce.damping = 18
      bounce.duration = bounce.settlingDuration
      pinMark.layer?.add(bounce, forKey: "pin")
    }
  }
  private let favoriteMark = PanelFavoriteBadge()
  private let iconCrop = NSView()
  private let kindIcon = NSImageView()
  private let fileFormat = NSTextField(labelWithString: "")
  private let detailTitle = NSTextField(labelWithString: "")
  private let detailSubtitle = NSTextField(labelWithString: "")
  private var tagBadges: [NSTextField] = []
  private let selectionOutline = CAShapeLayer()
  private var queueHovered = false
  private var increasedContrast = NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast
  private var reduceMotion = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
  private let queueCheck = NSImageView()
  private var headerGradientEnd: NSColor?
  private var richDark = false
  private var tracking: NSTrackingArea?
  private var hoverTimer: Timer?
  private static let ageFormatter: RelativeDateTimeFormatter = {
    let formatter = RelativeDateTimeFormatter()
    formatter.unitsStyle = .abbreviated
    return formatter
  }()
  // 废除每张卡片自持 PanelGIF，改为缓存静态首帧 posterImage 并由全局 PanelGifCoordinator 单活跃托管。
  // 当动画首帧先于静态 PNG 到达时，暂存首个 GIF 帧作为 fallbackGifPoster，防止未等静帧回包就失焦产生白卡。
  private var posterImage: NSImage?
  private var fallbackGifPoster: NSImage?
  private(set) var isPlayingGif = false
  private var staticPosterLoadFailed = false
  var cardDisplayedImage: NSImage? { image.image }
  var cardPosterImage: NSImage? { posterImage }
  var cardFallbackPosterImage: NSImage? { fallbackGifPoster }
  var canDisplayGifPlayback: Bool {
    guard let card else { return false }
    return !showsMediaPlaceholder && !card.assetPath.isEmpty && card.allowsGifAutoPlay
  }
  private var down: (event: NSEvent, grab: NSPoint)?
  private var dragging = false
  private var tint = NSColor.systemGreen
  private var scale: CGFloat = 1
  private var query = ""
  private var linkAutoPreview = true
  private var mediaLoadFailed = false
  private(set) var card: PanelCard?
  var select: (() -> Void)?
  var hoverEntered: (() -> Void)?
  var pointerMoved: ((NSPoint) -> Void)?
  var hoverLeft: (() -> Void)?
  var activate: (() -> Void)?
  // Point in this view's (flipped) coordinates where the menu should open.
  var requestMenu: ((NSPoint) -> Void)?
  var prepareDrag: ((@escaping ([String: Any]) -> Void) -> Void)?
  var dragMoved: ((NSPoint) -> Void)?
  var dragEnded: (() -> Void)?
  var singleClick = false
  var queueSelectionMode = false {
    didSet {
      if oldValue != queueSelectionMode {
        pinHovered = false
        updatePinVisibility()
        window?.invalidateCursorRects(for: self)
        queueHovered = queueSelectionMode && window?.isKeyWindow == true
          && visibleRect.contains(convert(window?.mouseLocationOutsideOfEventStream ?? .zero, from: nil))
        updateQueueCheck()
      }
    }
  }
  var queueCheckVisible: Bool { !queueCheck.isHidden }
  private var showsLinkMedia: Bool { card?.itemType == "Link" && linkAutoPreview }
  // 优先拦截 Level 2（previewTier == metadataPlaceholderOnly 或 previewLimited）：
  // 即使脏数据残留旧 assetPath 也一律进入原生轻量占位视图，绝不加载残留旧图或回落至 textScroll 暴露内部路径。
  private var showsMediaPlaceholder: Bool {
    guard let card else { return false }
    if card.isPreviewLimited && (card.itemType == "Image" || card.itemType == "File") {
      return true
    }
    if mediaLoadFailed && (card.itemType == "Image" || card.itemType == "File") {
      return true
    }
    let hasVisibleAsset = !card.assetPath.isEmpty && (card.itemType != "Link" || linkAutoPreview)
    if hasVisibleAsset { return false }
    return card.itemType == "Image"
  }
  var linkMediaVisible: Bool { showsLinkMedia }
  var linkTitleFrame: NSRect { detailTitle.frame }
  var linkSubtitleFrame: NSRect { detailSubtitle.frame }
  var linkKindIconHidden: Bool { kindIcon.isHidden }
  var linkImageHidden: Bool { image.isHidden }
  var cardImageHidden: Bool { image.isHidden }
  var cardTextScrollHidden: Bool { textScroll.isHidden }
  var cardKindIconHidden: Bool { kindIcon.isHidden }
  var cardDetailTitleHidden: Bool { detailTitle.isHidden }
  var cardDetailSubtitleHidden: Bool { detailSubtitle.isHidden }
  var cardDetailTitleText: String { detailTitle.stringValue }
  var cardDetailSubtitleText: String { detailSubtitle.stringValue }
  var cardDimensionsText: String { dimensions.stringValue }
  var cardDimensionsHidden: Bool { dimensions.isHidden }
  private static func degradeReasonLabel(_ reason: String?) -> String? {
    switch reason {
    case "fileTooLarge": return PanelLanguage.text("File too large")
    case "resolutionTooLarge": return PanelLanguage.text("Resolution too large")
    case "tooManyFrames": return PanelLanguage.text("Too many frames")
    case "decodedMemoryTooLarge": return PanelLanguage.text("Decoded memory too large")
    case "sourceMissing": return PanelLanguage.text("Source file missing")
    case "decodeFailed": return PanelLanguage.text("Preview unavailable")
    default: return nil
    }
  }
  private func applyMediaPlaceholder(for card: PanelCard) {
    // 统一渲染空路径/受限/解码失败的原生 AppKit 占位视图，并同步安全无障碍标签（零路径泄漏）。
    isPlayingGif = false
    posterImage = nil
    fallbackGifPoster = nil
    image.image = nil
    image.isHidden = true
    textScroll.isHidden = true
    text.string = ""
    dimensions.isHidden = true
    fileFormat.isHidden = true
    kindIcon.isHidden = false
    kindIcon.imageScaling = .scaleProportionallyDown
    let symbol = card.isPreviewLimited ? "photo.badge.exclamationmark" : "photo"
    kindIcon.image = PanelSymbol.image(symbol, fallback: "photo", pointSize: 34 * scale)
    kindIcon.contentTintColor = PanelStyle.rgb(PanelStyle.dark(self) ? 0xd7deea : 0x7b8794)
    let fileBaseName = card.itemType == "File"
      ? (card.displayTitle.isEmpty ? (card.displaySubtitle as NSString).lastPathComponent : card.displayTitle)
      : ""
    detailTitle.stringValue = fileBaseName.isEmpty ? PanelLanguage.text("Image") : fileBaseName
    var details: [String] = []
    if card.isGif || card.fileFormat.caseInsensitiveCompare("GIF") == .orderedSame {
      details.append("GIF")
    }
    if !card.dimensions.isEmpty { details.append(card.dimensions) }
    if let bytes = card.sourceBytes, bytes > 0 {
      let formatted = Self.formatByteSize(bytes)
      if !formatted.isEmpty { details.append(formatted) }
    }
    if card.isPreviewLimited {
      details.append(PanelLanguage.text("Reduced preview"))
      if let reason = Self.degradeReasonLabel(card.degradeReason) {
        details.append(reason)
      }
    } else {
      details.append(PanelLanguage.text("Preview unavailable"))
    }
    detailSubtitle.stringValue = details.joined(separator: " · ")
    detailTitle.usesSingleLineMode = true
    detailTitle.cell?.wraps = false
    detailTitle.cell?.truncatesLastVisibleLine = true
    detailTitle.maximumNumberOfLines = 1
    detailTitle.lineBreakMode = .byTruncatingMiddle
    detailSubtitle.usesSingleLineMode = false
    detailSubtitle.cell?.wraps = true
    detailSubtitle.cell?.truncatesLastVisibleLine = true
    detailSubtitle.maximumNumberOfLines = 2
    detailSubtitle.lineBreakMode = .byWordWrapping
    detailTitle.isHidden = false
    detailSubtitle.isHidden = false
    setAccessibilityLabel("\(title.stringValue), \(card.source), \(detailTitle.stringValue), \(detailSubtitle.stringValue)")
    needsLayout = true
    needsDisplay = true
  }
  private static func formatByteSize(_ bytes: UInt64) -> String {
    guard bytes > 0 else { return "" }
    let units = ["B", "KB", "MB", "GB", "TB"]
    var value = Double(bytes)
    var unit = 0
    while value >= 1024 && unit < units.count - 1 {
      value /= 1024
      unit += 1
    }
    if value >= 10 || unit == 0 {
      return String(format: "%.0f %@", value, units[unit])
    }
    return String(format: "%.1f %@", value, units[unit])
  }
  var queueKeyboardFocused = false {
    didSet {
      if oldValue != queueKeyboardFocused { updateSelectionOutline() }
    }
  }
  private func updateSelectionOutline(animated: Bool = true) {
    let full = selected || (queueSelectionMode && queueKeyboardFocused)
    let opacity: Float = full ? 1 : queueSelectionMode && queueHovered ? 0.35 : 0
    let previous = selectionOutline.opacity
    guard previous != opacity || !animated else { return }
    let from = selectionOutline.presentation()?.opacity ?? previous
    selectionOutline.removeAnimation(forKey: "card-selection")
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    selectionOutline.opacity = opacity
    CATransaction.commit()
    if animated, opacity == 1, from < 1, !reduceMotion, window?.isVisible == true {
      let fade = CABasicAnimation(keyPath: "opacity")
      fade.fromValue = from
      fade.toValue = opacity
      fade.duration = 0.11
      fade.timingFunction = CAMediaTimingFunction(name: .easeOut)
      selectionOutline.add(fade, forKey: "card-selection")
    }
  }
  private func updateQueueCheck() {
    updateSelectionOutline()
    queueCheck.isHidden = !queueSelectionMode || !selected
    setAccessibilityValue(queueSelectionMode ? NSNumber(value: selected) : nil)
  }
  var selected = false {
    didSet {
      if oldValue != selected {
        needsDisplay = true
        updateQueueCheck()
      }
    }
  }
  private var media: PanelMedia?
  private var filterEntryToken: (sequence: Int, hash: String)?

  override init(frame: NSRect) {
    super.init(frame: frame)
    wantsLayer = true
    layer?.cornerRadius = PanelStyle.cardRadius
    layer?.masksToBounds = false
    selectionOutline.fillColor = NSColor.clear.cgColor
    selectionOutline.opacity = 0
    layer?.addSublayer(selectionOutline)
    // Match WebView overflow:hidden for all content, while the outer layer
    // retains the selection outline and shadow beyond the rounded card bounds.
    content.wantsLayer = true
    content.layer?.masksToBounds = true
    content.layer?.cornerRadius = PanelStyle.cardRadius
    addSubview(content)
    queueCheck.image = PanelSymbol.image("checkmark.circle.fill", pointSize: 24 * scale)
    queueCheck.imageScaling = .scaleProportionallyDown
    queueCheck.isHidden = true
    queueCheck.wantsLayer = true
    addSubview(queueCheck)
    title.textColor = .white
    title.font = .boldSystemFont(ofSize: 16)
    age.textColor = .white
    age.font = .systemFont(ofSize: 12)
    dimensions.font = .systemFont(ofSize: 12)
    dimensions.alignment = .center
    dimensions.textColor = .secondaryLabelColor
    icon.imageScaling = .scaleProportionallyUpOrDown
    image.imageScaling = .scaleProportionallyDown
    image.wantsLayer = true
    image.layer?.masksToBounds = true
    text.isEditable = false
    text.isSelectable = false
    text.drawsBackground = false
    text.textContainerInset = NSSize(width: 0, height: 4)
    text.textContainer?.lineFragmentPadding = 0
    text.isVerticallyResizable = true
    text.isHorizontallyResizable = false
    text.autoresizingMask = [.width]
    textScroll.drawsBackground = false
    textScroll.hasVerticalScroller = false
    textScroll.documentView = text
    iconCrop.wantsLayer = true
    iconCrop.layer?.masksToBounds = true
    iconCrop.addSubview(icon)
    for view in [
      title, age, iconCrop, textScroll, image, dimensions, formatTag, pinMark, favoriteMark, kindIcon,
      fileFormat, detailTitle, detailSubtitle,
    ] { content.addSubview(view) }
    for field in [formatTag, dimensions, fileFormat] {
      field.alignment = .center
      field.wantsLayer = true
      field.layer?.masksToBounds = true
    }
    title.lineBreakMode = .byTruncatingTail
    age.lineBreakMode = .byTruncatingTail
    detailTitle.lineBreakMode = .byTruncatingMiddle
    detailSubtitle.lineBreakMode = .byTruncatingMiddle
    kindIcon.imageScaling = .scaleProportionallyDown
    textScroll.wantsLayer = true
    textScroll.layer?.cornerRadius = 7
    textScroll.layer?.masksToBounds = true
    textFade.colors = [NSColor.black.cgColor, NSColor.clear.cgColor]
    setAccessibilityElement(true)
    setAccessibilityRole(.button)
    pinMark.pin.target = self
    pinMark.pin.action = #selector(clickPin)
  }
  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
  override func hitTest(_ point: NSPoint) -> NSView? {
    let local = convert(point, from: superview)
    guard bounds.contains(local) else { return nil }
    if !queueSelectionMode, !pinMark.isHidden, NSApp.currentEvent?.type != .rightMouseDown,
      pinMark.frame.contains(convert(local, to: content)) {
      return pinMark.pin
    }
    return self
  }
  override func resetCursorRects() {
    super.resetCursorRects()
    guard card != nil else { return }
    let cardRect = bounds.intersection(visibleRect)
    guard !cardRect.isNull, !cardRect.isEmpty else { return }
    let cursor: NSCursor = queueSelectionMode ? .pointingHand
      : dragging && NSEvent.pressedMouseButtons & 1 != 0 ? .closedHand : .openHand
    addCursorRect(cardRect, cursor: cursor)
    if !pinMark.isHidden, !queueSelectionMode {
      let pinRect = convert(pinMark.frame, from: content).intersection(cardRect)
      if !pinRect.isNull, !pinRect.isEmpty {
        addCursorRect(pinRect, cursor: .pointingHand)
      }
    }
  }
  private func restoreDragCursor() {
    window?.invalidateCursorRects(for: self)
    guard let window, window.isKeyWindow,
      visibleRect.contains(convert(window.mouseLocationOutsideOfEventStream, from: nil)) else { return }
    (card == nil ? NSCursor.arrow : queueSelectionMode ? .pointingHand : .openHand).set()
  }
  private var bodyRect: NSRect {
    NSRect(
      x: 8 * scale, y: 56 * scale, width: bounds.width - 16 * scale,
      height: max(1, bounds.height - 64 * scale))
  }
  private var mediaRect: NSRect {
    var rect = bodyRect
    if showsLinkMedia { rect.size.height = max(1, rect.height - 46 * scale) }
    if card?.itemType == "File" { rect.size.height = max(1, rect.height - 24 * scale) }
    return rect
  }
  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    needsLayout = true
    needsDisplay = true
    updateBadgeColors()
  }

  func updateDisplayOptions(increasedContrast: Bool, reduceMotion: Bool) {
    if self.increasedContrast != increasedContrast {
      self.increasedContrast = increasedContrast
      needsLayout = true
    }
    self.reduceMotion = reduceMotion
    if reduceMotion {
      pinMark.layer?.removeAnimation(forKey: "pin")
      selectionOutline.removeAnimation(forKey: "card-selection")
      stopHoverScroll()
    }
  }

  func clearQueueHover() {
    pinHovered = false
    guard queueHovered else { return }
    queueHovered = false
    updateSelectionOutline()
  }

  private func updateBadgeColors() {
    let dark = PanelStyle.dark(self)
    formatTag.textColor = dark ? .white : tint
    formatTag.layer?.backgroundColor = (dark ? NSColor.black.withAlphaComponent(0.42)
      : NSColor.white.withAlphaComponent(0.82)).cgColor
    let tagText = PanelStyle.rgb(dark ? 0x93c5fd : 0x114f9e)
    let tagBackground = (dark ? PanelStyle.rgb(0x161b22, 0.88)
      : NSColor.white.withAlphaComponent(0.9)).cgColor
    let tagBorder = dark ? NSColor.white.withAlphaComponent(0.14).cgColor : nil
    for badge in tagBadges {
      badge.textColor = tagText
      badge.layer?.backgroundColor = tagBackground
      badge.layer?.borderColor = tagBorder
      badge.layer?.borderWidth = dark ? 0.5 * scale : 0
    }
  }

  private func updateTextFade() {
    guard plainTextEnd > 0, !textScroll.isHidden, let layout = text.layoutManager,
      let container = text.textContainer, let layer = textScroll.layer else { return }
    let storageLength = text.textStorage?.length ?? 0
    guard plainTextEnd <= storageLength else { layer.mask = nil; return }
    let visible = textScroll.contentView.bounds
    guard visible.width > 0, visible.height > 0 else { return }
    layout.ensureLayout(for: container)
    let glyphs = layout.glyphRange(forBoundingRect: visible, in: container)
    let characters = layout.characterRange(forGlyphRange: glyphs, actualGlyphRange: nil)
    let lastGlyph = layout.glyphIndexForCharacter(at: plainTextEnd - 1)
    // Keep the last readable line intact even when the text ends with blank lines.
    let overflow = NSMaxRange(characters) < plainTextEnd
      || (lastGlyph < layout.numberOfGlyphs
        && layout.lineFragmentUsedRect(forGlyphAt: lastGlyph, effectiveRange: nil).maxY > visible.maxY)
    if overflow {
      if layer.mask !== textFade { layer.mask = textFade }
    } else if layer.mask != nil {
      layer.mask = nil
    }
  }

  override func layout() {
    super.layout()
    let radius = PanelStyle.cardRadius * scale
    content.frame = bounds
    content.layer?.cornerRadius = radius
    content.layer?.borderWidth = (increasedContrast ? 1 : 0.5) * scale
    content.layer?.borderColor = (PanelStyle.dark(self)
      ? NSColor.white.withAlphaComponent(increasedContrast ? 0.35 : 0.12)
      : NSColor.black.withAlphaComponent(increasedContrast ? 0.25 : 0.07)).cgColor
    layer?.cornerRadius = radius
    // AppKit can restore outer clipping while laying out a scaled card.
    if #available(macOS 14.0, *) { clipsToBounds = false }
    layer?.masksToBounds = false
    layer?.shadowColor = NSColor.black.cgColor
    layer?.shadowOpacity = PanelStyle.dark(self) ? 0.18 : 0.06
    layer?.shadowRadius = 3 * scale
    layer?.shadowOffset = NSSize(width: 0, height: -2 * scale)
    layer?.shadowPath = CGPath(
      roundedRect: bounds, cornerWidth: radius, cornerHeight: radius, transform: nil)
    selectionOutline.frame = bounds
    selectionOutline.path = CGPath(
      roundedRect: bounds.insetBy(dx: -3 * scale, dy: -3 * scale), cornerWidth: radius + 3 * scale,
      cornerHeight: radius + 3 * scale, transform: nil)
    selectionOutline.lineWidth = 2 * scale
    selectionOutline.strokeColor = PanelStyle.accent(self).cgColor
    queueCheck.frame = NSRect(x: bounds.width - 34 * scale, y: bounds.height - 34 * scale,
      width: 24 * scale, height: 24 * scale)
    queueCheck.layer?.cornerRadius = 12 * scale
    queueCheck.layer?.backgroundColor = PanelStyle.control(self, hover: false).cgColor
    queueCheck.contentTintColor = PanelStyle.accent(self)
    updateQueueCheck()
    let hasIcon = card.map { !$0.sourceIcon.isEmpty || $0.remote } ?? false
    let showPin = !pinMark.isHidden
    let showFavorite = card?.favorite == true
    let available =
      bounds.width - 24 * scale - (hasIcon ? 48 * scale : 0)
      - (showPin ? 20 * scale : 0)
      - (showFavorite ? 20 * scale : 0)
    let titleWidth = min(
      max(20 * scale, available),
      (title.stringValue as NSString).size(withAttributes: [.font: title.font!]).width + 6 * scale)
    title.frame = NSRect(x: 12 * scale, y: 7 * scale, width: titleWidth, height: 18 * scale)
    age.frame = NSRect(x: 12 * scale, y: 25 * scale, width: max(1, available), height: 16 * scale)
    formatTag.frame = NSRect(
      x: title.frame.maxX + 5 * scale, y: 8 * scale,
      width: min(
        56 * scale,
        (formatTag.stringValue as NSString).size(withAttributes: [.font: formatTag.font!]).width
          + 14 * scale, max(0, available - titleWidth - 5 * scale)), height: 16 * scale)
    iconCrop.frame = NSRect(
      x: bounds.width - 56 * scale, y: 0, width: 56 * scale, height: 48 * scale)
    icon.frame = NSRect(x: -5 * scale, y: -12 * scale, width: 72 * scale, height: 72 * scale)
    let trailingX = bounds.width - (hasIcon ? 76 : 28) * scale
    favoriteMark.frame = NSRect(
      x: trailingX, y: 16 * scale, width: 18 * scale,
      height: 18 * scale)
    // 未收藏时直接占据最右槽位，已收藏时紧邻收藏星左侧且保持 2pt 间距。
    pinMark.frame = NSRect(
      x: trailingX - (showFavorite ? 20 * scale : 0), y: 16 * scale, width: 18 * scale,
      height: 18 * scale)
    image.frame = mediaRect
    let intrinsic = image.image?.size ?? .zero
    if let card, card.mediaWidth > 0 || intrinsic.width > 0 {
      let width = card.mediaWidth > 0 ? CGFloat(card.mediaWidth) * scale : intrinsic.width
      let height = card.mediaHeight > 0 ? CGFloat(card.mediaHeight) * scale : intrinsic.height
      if width > 0, height > 0 {
        let ratio = intrinsic.width > 0 && intrinsic.height > 0 ? intrinsic.height / intrinsic.width : height / width
        let fittingWidth = min(width, height / ratio, mediaRect.width, mediaRect.height / ratio)
        image.frame = NSRect(x: mediaRect.midX - fittingWidth / 2,
          y: mediaRect.midY - fittingWidth * ratio / 2, width: fittingWidth, height: fittingWidth * ratio)
      }
    }
    image.layer?.cornerRadius = 6 * scale
    image.layer?.borderWidth = image.image == nil ? 0 : 0.5
    image.layer?.borderColor = (PanelStyle.dark(self) ? NSColor.white.withAlphaComponent(0.10)
      : NSColor.black.withAlphaComponent(0.07)).cgColor
    textScroll.frame = bodyRect
    text.frame = NSRect(origin: .zero, size: bodyRect.size)
    text.textContainer?.containerSize = NSSize(
      width: bodyRect.width - (card?.rich.isEmpty == false ? 16 * scale : 0),
      height: .greatestFiniteMagnitude)
    let textHeight = textScroll.bounds.height
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    textFade.frame = textScroll.bounds
    textFade.startPoint = CGPoint(x: 0.5, y: textScroll.isFlipped ? 0 : 1)
    textFade.endPoint = CGPoint(x: 0.5, y: textScroll.isFlipped ? 1 : 0)
    if textHeight > 0 {
      let fadeStart: CGFloat = max(0, 1 - 18 * scale / textHeight)
      textFade.locations = [NSNumber(value: Double(fadeStart)), 1]
    }
    updateTextFade()
    CATransaction.commit()
    let dimensionWidth = min(
      bodyRect.width - 16 * scale,
      (dimensions.stringValue as NSString).size(withAttributes: [.font: dimensions.font!]).width
        + 14 * scale)
    dimensions.frame = NSRect(
      x: (bounds.width - dimensionWidth) / 2, y: mediaRect.maxY - 26 * scale, width: dimensionWidth,
      height: 18 * scale)
    let link = card?.itemType == "Link"
    let compactLink = link && !linkAutoPreview
    let mediaPlaceholder = showsMediaPlaceholder
    let kindSize: CGFloat = (mediaPlaceholder ? 36 : (link ? 42 : 54)) * scale
    if mediaPlaceholder {
      let textWidth = max(1, bounds.width - 24 * scale)
      let iconY = bodyRect.minY + 18 * scale
      kindIcon.frame = NSRect(
        x: (bounds.width - kindSize) / 2, y: iconY, width: kindSize, height: kindSize)
      let titleY = kindIcon.frame.maxY + 8 * scale
      detailTitle.frame = NSRect(x: 12 * scale, y: titleY, width: textWidth, height: 18 * scale)
      let subtitleY = detailTitle.frame.maxY + 4 * scale
      detailSubtitle.frame = NSRect(
        x: 12 * scale, y: subtitleY, width: textWidth,
        height: max(18 * scale, bodyRect.maxY - subtitleY - 4 * scale))
    } else {
      kindIcon.frame = NSRect(
        x: (bounds.width - kindSize) / 2,
        y: mediaRect.midY - kindSize / 2, width: kindSize,
        height: kindSize)
      if compactLink {
        let textWidth = max(1, bounds.width - 24 * scale)
        let topY = bodyRect.minY + (tagBadges.isEmpty ? 2 : 6) * scale
        let fittedTitle = detailTitle.sizeThatFits(NSSize(width: textWidth, height: 40 * scale))
        let titleHeight = max(18 * scale, min(ceil(fittedTitle.height), 40 * scale))
        detailTitle.frame = NSRect(x: 12 * scale, y: topY, width: textWidth, height: titleHeight)
        let subtitleY = detailTitle.frame.maxY + 4 * scale
        detailSubtitle.frame = NSRect(
          x: 12 * scale, y: subtitleY, width: textWidth,
          height: max(16 * scale, bodyRect.maxY - subtitleY))
      } else {
        detailTitle.frame = NSRect(
          x: 12 * scale, y: link ? mediaRect.maxY + 8 * scale : bodyRect.midY + 10 * scale,
          width: bounds.width - 24 * scale, height: 20 * scale)
        detailSubtitle.frame = detailTitle.frame.offsetBy(dx: 0, dy: 21 * scale)
      }
      if card?.itemType == "File" {
        detailSubtitle.frame = NSRect(
          x: 10 * scale, y: bodyRect.maxY - 18 * scale, width: bounds.width - 20 * scale,
          height: 18 * scale)
      }
    }
    fileFormat.frame = NSRect(
      x: bounds.midX - 18 * scale, y: kindIcon.frame.maxY + 4 * scale, width: 36 * scale,
      height: 16 * scale)
    if card?.itemType == "Color" {
      detailTitle.frame = bodyRect.insetBy(dx: 8 * scale, dy: bodyRect.height / 2 - 12 * scale)
    }
    var tagX: CGFloat = 10 * scale
    for badge in tagBadges {
      let width = min(
        76 * scale,
        (badge.stringValue as NSString).size(withAttributes: [.font: badge.font!]).width + 14
          * scale)
      badge.frame = NSRect(x: tagX, y: 38 * scale, width: width, height: 19 * scale)
      badge.isHidden = badge.frame.maxX > bounds.width - 10 * scale
      tagX += width + 4 * scale
    }
  }
  override func draw(_ dirtyRect: NSRect) {
    super.draw(dirtyRect)
    let radius = PanelStyle.cardRadius * scale
    let rounded = NSBezierPath(roundedRect: bounds, xRadius: radius, yRadius: radius)
    NSGraphicsContext.saveGraphicsState()
    rounded.addClip()
    // Paint the card surface below the header first, then the opaque header on
    // top. Keeping the light surface out from under the header's rounded top
    // edge prevents it bleeding through the antialiased curve as a pale fringe;
    // the one-point overlap below the header avoids a seam at the join.
    let header = NSRect(x: 0, y: 0, width: bounds.width, height: 48 * scale)
    let surfaceTop = max(0, header.height - scale)
    PanelStyle.cardSurface(PanelStyle.dark(self)).setFill()
    NSRect(
      x: 0, y: surfaceTop, width: bounds.width, height: max(0, bounds.height - surfaceTop)
    ).fill()
    if let end = headerGradientEnd {
      NSGradient(starting: tint, ending: end)?.draw(in: header, angle: -45)
    } else {
      tint.setFill()
      header.fill()
    }
    NSGraphicsContext.restoreGraphicsState()
    if card?.itemType == "Color", let color = panelColor(card?.text ?? "") {
      let rect = bodyRect
      let swatch = NSBezierPath(roundedRect: rect, xRadius: 6 * scale, yRadius: 6 * scale)
      if color.alphaComponent < 0.99 {
        NSGraphicsContext.saveGraphicsState()
        swatch.addClip()
        let dark = PanelStyle.dark(self)
        PanelStyle.rgb(dark ? 0x343840 : 0xf5f5f5).setFill()
        rect.fill()
        let side = 6 * scale
        let checks = NSBezierPath()
        for (row, y) in stride(from: rect.minY, to: rect.maxY, by: side).enumerated() {
          for x in stride(from: rect.minX + CGFloat(row % 2) * side, to: rect.maxX, by: 2 * side) {
            checks.appendRect(NSRect(x: x, y: y, width: side, height: side))
          }
        }
        PanelStyle.rgb(dark ? 0x292d34 : 0xe7e9ec).setFill()
        checks.fill()
        NSGraphicsContext.restoreGraphicsState()
      }
      color.setFill()
      swatch.fill()
    } else if card?.itemType == "File", card?.assetPath.isEmpty == true {
      (PanelStyle.dark(self) ? PanelStyle.rgb(0x0f1217, 0.72) : NSColor.white).setFill()
      NSBezierPath(roundedRect: mediaRect, xRadius: 8 * scale, yRadius: 8 * scale).fill()
    } else if showsLinkMedia {
      let color = PanelStyle.accent(self).withAlphaComponent(0.12)
      NSGradient(
        starting: color,
        ending: PanelStyle.dark(self)
          ? PanelStyle.rgb(0x1c2026, 0.88) : .white.withAlphaComponent(0.94))?.draw(
          in: NSBezierPath(roundedRect: mediaRect, xRadius: 8 * scale, yRadius: 8 * scale),
          angle: -45)
    }
  }
  func configure(
    _ card: PanelCard?, placeholder: String, media: PanelMedia, scale: CGFloat,
    query: String, selected: Bool, linkAutoPreview: Bool = true
  ) {
    stopHoverScroll()
    let previous = self.card?.hash
    if previous != card?.hash { releaseContent() }
    self.mediaLoadFailed = false
    self.staticPosterLoadFailed = false
    self.card = card
    if previous != card?.hash { window?.invalidateCursorRects(for: self) }
    if self.scale != scale {
      queueCheck.image = PanelSymbol.image("checkmark.circle.fill", pointSize: 24 * scale)
    }
    self.scale = scale
    self.media = media
    self.query = query
    self.linkAutoPreview = linkAutoPreview
    layer?.cornerRadius = PanelStyle.cardRadius * scale
    title.font = .systemFont(ofSize: 13 * scale, weight: .bold)
    age.font = .systemFont(ofSize: 11 * scale, weight: .medium)
    formatTag.font = .systemFont(ofSize: 10 * scale, weight: .semibold)
    formatTag.layer?.cornerRadius = 8 * scale
    pinMark.scale = scale
    favoriteMark.scale = scale
    dimensions.font = .systemFont(ofSize: 11 * scale)
    dimensions.textColor =
      PanelStyle.dark(self) ? PanelStyle.rgb(0xdce7f7) : PanelStyle.rgb(0x1e2228, 0.88)
    dimensions.layer?.cornerRadius = 8 * scale
    dimensions.layer?.masksToBounds = false
    dimensions.layer?.shadowColor = NSColor.black.cgColor
    dimensions.layer?.shadowOpacity = 0.08
    dimensions.layer?.shadowRadius = scale
    dimensions.layer?.shadowOffset = NSSize(width: 0, height: -scale)
    dimensions.layer?.backgroundColor =
      (PanelStyle.dark(self) ? PanelStyle.rgb(0x0c0e12, 0.72) : PanelStyle.rgb(0xf8fafc, 0.68))
      .cgColor
    detailTitle.font = .systemFont(ofSize: 13 * scale, weight: .semibold)
    detailSubtitle.font = .systemFont(ofSize: 11 * scale)
    detailTitle.textColor = PanelStyle.text(self)
    detailSubtitle.textColor = PanelStyle.secondary(self)
    detailTitle.alignment = card?.itemType == "Link" ? .left : .center
    detailSubtitle.alignment = detailTitle.alignment
    fileFormat.font = .systemFont(ofSize: 10 * scale)
    fileFormat.textColor = PanelStyle.secondary(self)
    fileFormat.layer?.cornerRadius = 8 * scale
    fileFormat.layer?.backgroundColor =
      (PanelStyle.dark(self) ? PanelStyle.rgb(0x0c0e12, 0.72) : PanelStyle.rgb(0xf8fafc, 0.68))
      .cgColor
    for badge in tagBadges { badge.removeFromSuperview() }
    tagBadges.removeAll()
    self.selected = selected
    if previous != card?.hash { updateSelectionOutline(animated: false) }
    guard let card else {
      title.stringValue = placeholder
      relativeAge = ""
      age.stringValue = ""
      tint = .systemGray
      text.string = ""
      image.image = nil
      icon.image = nil
      dimensions.stringValue = ""
      for view in [
        formatTag, pinMark, favoriteMark, kindIcon, fileFormat, detailTitle, detailSubtitle, dimensions,
      ] { view.isHidden = true }
      headerGradientEnd = nil
      needsDisplay = true
      return
    }
    let visualType = card.itemType == "File" && !card.assetPath.isEmpty ? "Image" : card.itemType
    title.stringValue = PanelLanguage.text(visualType == "TextFile" ? "Text" : visualType)
    formatTag.stringValue = !card.rich.isEmpty ? PanelLanguage.text("Rich") : card.isGif ? "GIF" : ""
    formatTag.isHidden = formatTag.stringValue.isEmpty
    pinMark.configure(pinned: card.isPinned)
    updatePinVisibility()
    favoriteMark.isHidden = !card.favorite
    let date = Date(
      timeIntervalSince1970: Double(card.time) / (card.time > 100_000_000_000 ? 1000 : 1))
    Self.ageFormatter.locale = PanelLanguage.locale
    relativeAge = Self.ageFormatter
      .localizedString(for: date, relativeTo: Date())
    age.stringValue = relativeAge
    let defaults: [String: UInt32] = [
      "Image": 0xff9800, "Text": 0x4caf50, "TextFile": 0x4caf50, "Link": 0x2f6fed, "File": 0x00bcd4,
      "Color": 0x2196f3,
    ]
    headerGradientEnd = nil
    let hasSourceIcon = !card.sourceIcon.isEmpty || card.remote
    if let color = panelColor(card.color) {
      tint = PanelStyle.headerContrast(color)
    } else if hasSourceIcon {
      tint = PanelStyle.rgb(0x747c87)
      headerGradientEnd = PanelStyle.rgb(0x565e68)
    } else {
      tint = PanelStyle.headerContrast(PanelStyle.rgb(defaults[card.itemType] ?? 0x4caf50))
      if card.itemType == "Link" {
        headerGradientEnd = PanelStyle.headerContrast(PanelStyle.rgb(0x66c2ff))
      }
    }
    // 优先拦截 Level 2：一旦后端判定 metadataPlaceholderOnly / previewLimited，绝不加载任何残留旧 assetPath。
    let forceLimitedPlaceholder =
      card.isPreviewLimited && (card.itemType == "Image" || card.itemType == "File")
    let hasVisibleAsset =
      !forceLimitedPlaceholder && !card.assetPath.isEmpty && (card.itemType != "Link" || linkAutoPreview)
    let compactLink = card.itemType == "Link" && !linkAutoPreview
    let mediaPlaceholder = forceLimitedPlaceholder || (!hasVisibleAsset && card.itemType == "Image")
    // Level 1（staticPosterOnly）在尺寸胶囊追加轻量 Still preview 提示。
    let dimensionBadgeText: String = {
      if card.isStaticPosterOnly {
        let still = PanelLanguage.text("Still preview")
        return card.dimensions.isEmpty ? still : "\(card.dimensions) · \(still)"
      }
      return card.dimensions
    }()
    dimensions.stringValue = dimensionBadgeText
    dimensions.isHidden = dimensionBadgeText.isEmpty || card.itemType == "Link" || mediaPlaceholder
    let finderIcon = !mediaPlaceholder && card.itemType == "File" && card.displaySymbol != "doc.on.doc"
    kindIcon.isHidden = !(mediaPlaceholder || card.itemType == "File" || showsLinkMedia) || hasVisibleAsset
    kindIcon.imageScaling = finderIcon ? .scaleProportionallyUpOrDown : .scaleProportionallyDown
    if mediaPlaceholder {
      applyMediaPlaceholder(for: card)
    } else if finderIcon && !kindIcon.isHidden {
      let suffix = (card.displayTitle as NSString).pathExtension
      kindIcon.contentTintColor = nil
      if previous != card.hash { kindIcon.image = nil }
      PanelFileIcons.load(directory: card.displaySymbol == "folder.fill",
        extension: suffix.isEmpty ? card.fileFormat : suffix) { [weak self] image in
        guard let self, self.card?.hash == card.hash, self.card?.displaySymbol == card.displaySymbol,
          !self.kindIcon.isHidden else { return }
        self.kindIcon.image = image
      }
    } else {
      let kindSymbol = card.displaySymbol.isEmpty ? "doc.fill" : card.displaySymbol
      kindIcon.image = PanelSymbol.image(kindSymbol, fallback: "doc.fill",
        pointSize: (card.itemType == "Link" ? 42 : 54) * scale)
      kindIcon.contentTintColor = card.itemType == "Link" ? PanelStyle.accent(self)
        : PanelStyle.rgb(PanelStyle.dark(self) ? 0xd7deea : 0x7b8794)
    }
    if !mediaPlaceholder {
      detailTitle.stringValue = card.displayTitle
      detailSubtitle.stringValue = card.displaySubtitle
      detailTitle.usesSingleLineMode = !compactLink
      detailTitle.cell?.wraps = compactLink
      detailTitle.cell?.truncatesLastVisibleLine = compactLink
      detailTitle.maximumNumberOfLines = compactLink ? 2 : 1
      detailTitle.lineBreakMode = compactLink ? .byWordWrapping : .byTruncatingTail
      detailSubtitle.usesSingleLineMode = !compactLink
      detailSubtitle.cell?.wraps = compactLink
      detailSubtitle.cell?.truncatesLastVisibleLine = compactLink
      detailSubtitle.maximumNumberOfLines = compactLink ? 6 : 1
      detailSubtitle.lineBreakMode =
        compactLink ? .byCharWrapping : (card.itemType == "File" ? .byTruncatingHead : .byTruncatingTail)
      detailTitle.isHidden = !["Link", "Color"].contains(card.itemType)
      detailSubtitle.isHidden = !["File", "Link"].contains(card.itemType)
    }
    fileFormat.stringValue = card.fileFormat
    fileFormat.isHidden =
      mediaPlaceholder || card.itemType != "File" || !card.assetPath.isEmpty || card.fileFormat.isEmpty
    if card.itemType == "Color", let color = panelColor(card.text) {
      detailTitle.stringValue = card.text
      detailTitle.textColor = PanelStyle.luminance(color) > 0.4 ? .black : .white
    }
    let tagNames =
      Array(card.tags.prefix(2)).map(\.name)
      + (card.tags.count > 2 ? ["+\(card.tags.count-2)"] : [])
    for name in tagNames {
      let badge = NSTextField(labelWithString: name)
      badge.font = .systemFont(ofSize: 11 * scale, weight: .semibold)
      badge.alignment = .center
      badge.lineBreakMode = .byTruncatingTail
      badge.wantsLayer = true
      badge.layer?.cornerRadius = 9 * scale
      badge.toolTip = card.tags.map(\.name).joined(separator: ", ")
      content.addSubview(badge)
      tagBadges.append(badge)
    }
    updateBadgeColors()
    toolTip = card.source.isEmpty ? nil : card.source
    let accessibleSummary = mediaPlaceholder
      ? "\(detailTitle.stringValue), \(detailSubtitle.stringValue)"
      : (card.itemType == "Image" ? card.dimensions : String(card.text.prefix(180)))
    setAccessibilityLabel("\(title.stringValue), \(card.source), \(accessibleSummary)")
    let hash = card.hash
    icon.imageScaling = card.remote ? .scaleProportionallyDown : .scaleProportionallyUpOrDown
    icon.image = card.remote ? PanelSymbol.image("laptopcomputer.and.iphone",
      fallback: "laptopcomputer", pointSize: 72 * scale) : nil
    icon.image?.accessibilityDescription = PanelLanguage.text("Remote clipboard")
    if !card.sourceIcon.isEmpty {
      media.load(card.sourceIcon, pixels: 96) { [weak self] value in
        guard self?.card?.hash == hash else { return }
        if let value {
          self?.icon.imageScaling = .scaleProportionallyUpOrDown
          self?.icon.image = value
        }
      }
    }
    image.isHidden = !hasVisibleAsset
    if !hasVisibleAsset {
      isPlayingGif = false
      posterImage = nil
      fallbackGifPoster = nil
      image.image = nil
    }
    // 图片、文件、颜色、链接卡片均严禁回退到 textScroll，杜绝空图/受限时把内部文件路径当作文本展示。
    textScroll.isHidden =
      hasVisibleAsset || ["Color", "File", "Link", "Image"].contains(card.itemType)
    plainTextEnd = 0
    if !textScroll.isHidden && card.rich.isEmpty {
      let last = (card.text as NSString).rangeOfCharacter(
        from: .whitespacesAndNewlines.inverted, options: .backwards)
      if last.location != NSNotFound { plainTextEnd = NSMaxRange(last) }
    }
    if plainTextEnd == 0 { textScroll.layer?.mask = nil }
    let runs = card.rich.flatMap { $0.runs + $0.rows.flatMap { $0.flatMap { $0 } } }
    richDark = runs.contains { run in
      (!run.color.isEmpty && run.background.isEmpty
        && panelColor(run.color).map { PanelStyle.luminance($0) > 0.65 } == true)
        || (run.color.isEmpty
          && panelColor(run.background).map { PanelStyle.luminance($0) < 0.15 } == true)
    }
    // AppKit reapplies the clip-view background when accessibility display options change.
    textScroll.backgroundColor = PanelStyle.previewCanvas(richDark)
    textScroll.drawsBackground = !card.rich.isEmpty
    text.textContainerInset =
      card.rich.isEmpty ? .zero : NSSize(width: 8 * scale, height: 8 * scale)
    if hasVisibleAsset {
      media.load(card.assetPath, pixels: 720) { [weak self] value in
        guard let self, self.card?.hash == hash, self.card?.assetPath == card.assetPath,
          card.itemType != "Link" || self.linkAutoPreview
        else { return }
        if let value {
          self.mediaLoadFailed = false
          self.staticPosterLoadFailed = false
          self.posterImage = value
          self.fallbackGifPoster = nil
          // 静态海报迟到回包仅更新 posterImage；若当前卡片正由全局协调器播放动图，绝不覆盖正在播放的帧。
          if !self.isPlayingGif {
            self.image.image = value
          }
          self.image.isHidden = false
          self.needsLayout = true
        } else if card.itemType == "Image" || card.itemType == "File" {
          // 静态海报异步解码失败：若有效动图正在播放，严禁清空/覆盖当前播放帧，仅记录静帧缺失待停播时切换占位。
          self.staticPosterLoadFailed = true
          self.posterImage = nil
          if !self.isPlayingGif {
            self.fallbackGifPoster = nil
            self.mediaLoadFailed = true
            self.applyMediaPlaceholder(for: card)
          }
        } else {
          self.isPlayingGif = false
          self.posterImage = nil
          self.fallbackGifPoster = nil
          self.image.image = nil
          self.image.isHidden = true
          self.needsLayout = true
        }
      }
    } else if !textScroll.isHidden {
      text.textStorage?.setAttributedString(attributed(card, media: media))
    } else {
      text.string = ""
    }
    needsLayout = true
    needsDisplay = true
  }
  private func attributed(_ card: PanelCard, media: PanelMedia) -> NSAttributedString {
    let result = NSMutableAttributedString(string: "")
    let append: ([PanelRun], NSParagraphStyle?) -> Void = { [weak self] runs, paragraph in
      guard let self else { return }
      for run in runs {
        let size = CGFloat(run.size > 0 ? run.size : 13) * self.scale
        var font =
          run.mono
          ? NSFont.monospacedSystemFont(ofSize: size, weight: .regular)
          : NSFont.systemFont(ofSize: size)
        if run.bold { font = NSFontManager.shared.convert(font, toHaveTrait: .boldFontMask) }
        if run.italic { font = NSFontManager.shared.convert(font, toHaveTrait: .italicFontMask) }
        var attributes: [NSAttributedString.Key: Any] = [
          .font: font,
          .foregroundColor: panelColor(run.color)
            ?? (self.richDark
              || panelColor(run.background).map { PanelStyle.luminance($0) < 0.15 } == true
              ? NSColor.white : PanelStyle.rgb(0x222222))
            ,
        ]
        if run.underline { attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue }
        if let bg = panelColor(run.background) { attributes[.backgroundColor] = bg }
        if let paragraph { attributes[.paragraphStyle] = paragraph }
        if !run.image.isEmpty {
          let attachment = NSTextAttachment()
          attachment.bounds = NSRect(x: 0, y: 0, width: 160 * self.scale, height: 100 * self.scale)
          let string = NSMutableAttributedString(attachment: attachment)
          string.addAttributes(attributes, range: NSRange(location: 0, length: string.length))
          result.append(string)
          media.load(run.image, pixels: 480) { [weak self, weak attachment] image in
            guard let self, self.card?.hash == card.hash, let attachment else { return }
            attachment.image = image
            self.text.layoutManager?.invalidateDisplay(
              forCharacterRange: NSRange(location: 0, length: self.text.textStorage?.length ?? 0))
          }
        } else {
          result.append(NSAttributedString(string: run.text, attributes: attributes))
        }
      }
    }
    if card.rich.isEmpty {
      result.append(
        NSAttributedString(
          string: card.text,
          attributes: [
            .font: NSFont.systemFont(ofSize: 13 * scale), .foregroundColor: PanelStyle.text(self),
            .paragraphStyle: {
              let style = NSMutableParagraphStyle()
              style.minimumLineHeight = 19.5 * scale
              style.maximumLineHeight = 19.5 * scale
              return style
            }(),
          ]))
    } else {
      for block in card.rich {
        append(block.runs, nil)
        if !block.rows.isEmpty {
          let table = NSTextTable()
          table.numberOfColumns = block.rows.map(\.count).max() ?? 1
          table.collapsesBorders = true
          for (rowIndex, row) in block.rows.enumerated() {
            for (colIndex, runs) in row.enumerated() {
              let cell = NSTextTableBlock(
                table: table, startingRow: rowIndex, rowSpan: 1, startingColumn: colIndex,
                columnSpan: 1)
              cell.setWidth(0.5, type: .absoluteValueType, for: .border)
              cell.setBorderColor(richDark ? NSColor.white.withAlphaComponent(0.18)
                : NSColor.black.withAlphaComponent(0.12))
              cell.setWidth(5, type: .absoluteValueType, for: .padding)
              let paragraph = NSMutableParagraphStyle()
              paragraph.textBlocks = [cell]
              append(runs, paragraph)
              result.append(
                NSAttributedString(string: "\n", attributes: [.paragraphStyle: paragraph]))
            }
          }
        }
      }
    }
    if !query.isEmpty {
      let plain = result.string as NSString
      var range = NSRange(location: 0, length: plain.length)
      while range.length > 0 {
        let hit = plain.range(
          of: query, options: [.caseInsensitive, .diacriticInsensitive], range: range)
        if hit.location == NSNotFound || hit.length == 0 { break }
        result.addAttribute(
          .backgroundColor, value: NSColor.systemYellow.withAlphaComponent(0.4), range: hit)
        range = NSRange(location: NSMaxRange(hit), length: plain.length - NSMaxRange(hit))
      }
    }
    return result
  }
  // 由全局单活跃 PanelGifCoordinator 调用：仅在首帧真正送达时置入 isPlayingGif = true，停播 0ms 还原静态首帧或后备首帧。
  func applyGifFrame(_ frame: NSImage, forHash hash: String) {
    guard card?.hash == hash, canDisplayGifPlayback else { return }
    if posterImage == nil && fallbackGifPoster == nil {
      fallbackGifPoster = frame
    }
    isPlayingGif = true
    image.image = frame
    image.isHidden = false
  }

  func endGifPlayback() {
    isPlayingGif = false
    if staticPosterLoadFailed, let card, card.itemType == "Image" || card.itemType == "File" {
      // 若静帧此前已加载失败，动图停播/失败后立即回落到原生失败占位。
      fallbackGifPoster = nil
      mediaLoadFailed = true
      applyMediaPlaceholder(for: card)
    } else if let restored = posterImage ?? fallbackGifPoster, !showsMediaPlaceholder {
      // 停播时 0ms 同步还原静态首帧；若静帧尚在排队，使用暂存的首个 GIF 帧兜底绝不白卡。
      image.image = restored
      image.isHidden = false
    }
  }
  // WebView filter results fade in over 180 ms while sliding 16pt with Motion's
  // gentle spring; cards are staggered in groups of 12 by 18 ms.
  func playFilterEntry(sequence: Int, hash: String, index: Int) {
    guard !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion,
      filterEntryToken?.sequence != sequence || filterEntryToken?.hash != hash
    else { return }
    filterEntryToken = (sequence, hash)
    layer?.removeAnimation(forKey: "filterEntry.slide")
    layer?.removeAnimation(forKey: "filterEntry.fade")
    guard let layer else { return }
    let delay = Double(index % 12) * 0.018
    let slide = CASpringAnimation(keyPath: "transform.translation.x")
    slide.fromValue = 16 * scale
    slide.toValue = 0
    slide.mass = 1
    slide.stiffness = 220
    slide.damping = 28
    slide.initialVelocity = 0
    slide.duration = slide.settlingDuration
    slide.beginTime = CACurrentMediaTime() + delay
    slide.fillMode = .backwards
    layer.add(slide, forKey: "filterEntry.slide")
    let fade = CABasicAnimation(keyPath: "opacity")
    fade.fromValue = 0
    fade.toValue = 1
    fade.duration = 0.18
    fade.timingFunction = CAMediaTimingFunction(controlPoints: 0.22, 1, 0.36, 1)
    fade.fillMode = .backwards
    layer.add(fade, forKey: "filterEntry.fade")
  }
  private func resetFilterEntryAnimation() {
    layer?.removeAnimation(forKey: "filterEntry.slide")
    layer?.removeAnimation(forKey: "filterEntry.fade")
    filterEntryToken = nil
  }
  func releaseContent() {
    resetFilterEntryAnimation()
    mediaLoadFailed = false
    staticPosterLoadFailed = false
    queueHovered = false
    pinHovered = false
    togglePin = nil
    pinMark.layer?.removeAnimation(forKey: "pin")
    selected = false
    queueSelectionMode = false
    queueKeyboardFocused = false
    updateSelectionOutline(animated: false)
    plainTextEnd = 0
    textScroll.layer?.mask = nil
    hoverLeft?()
    hoverEntered = nil
    pointerMoved = nil
    hoverLeft = nil
    isPlayingGif = false
    posterImage = nil
    fallbackGifPoster = nil
    stopHoverScroll()
    card = nil
    setAccessibilityCustomActions([])
    window?.invalidateCursorRects(for: self)
    image.image = nil
    icon.image = nil
    text.string = ""
    textScroll.drawsBackground = false
    dimensions.stringValue = ""
    for badge in tagBadges { badge.removeFromSuperview() }
    tagBadges.removeAll()
    for view in [
      formatTag, pinMark, favoriteMark, kindIcon, fileFormat, detailTitle, detailSubtitle, dimensions,
    ] { view.isHidden = true }
    media = nil
    textScroll.contentView.scroll(to: .zero)
    down = nil
  }
  override func updateTrackingAreas() {
    if let tracking { removeTrackingArea(tracking) }
    tracking = NSTrackingArea(
      rect: .zero,
      options: [.mouseEnteredAndExited, .mouseMoved, .activeInKeyWindow, .inVisibleRect],
      owner: self)
    addTrackingArea(tracking!)
    super.updateTrackingAreas()
  }
  override func mouseMoved(with event: NSEvent) {
    if queueSelectionMode {
      if !queueHovered {
        queueHovered = true
        updateSelectionOutline()
      }
      return
    }
    pinHovered = true
    // 真实位移滤抖由 NativePanelController 统一仲裁：只有超过 2pt 位移才改权并解除键盘静止抑制。
    pointerMoved?(event.locationInWindow)
  }
  override func mouseEntered(with event: NSEvent) {
    if queueSelectionMode {
      queueHovered = true
      updateSelectionOutline()
    } else {
      pinHovered = true
      // mouseEntered（含列表重挂或静止鼠标）仅记录基线，绝不解除键盘抑制或抢夺焦点。
      hoverEntered?()
    }
    stopHoverScroll()
    guard !reduceMotion, let card, !textScroll.isHidden else { return }
    let timer = Timer(timeInterval: 0.06, repeats: true) { [weak self] _ in
      MainActor.assumeIsolated {
        guard let self, !self.textScroll.isHidden, let layout = self.text.layoutManager,
          let container = self.text.textContainer
        else { return }
        layout.ensureLayout(for: container)
        let height = layout.usedRect(for: container).height + 8
        self.text.setFrameSize(
          NSSize(
            width: self.textScroll.bounds.width, height: max(height, self.textScroll.bounds.height))
        )
        let maxY = max(0, height - self.textScroll.contentView.bounds.height)
        let y = min(maxY, self.textScroll.contentView.bounds.minY + 0.7)
        self.textScroll.contentView.scroll(to: NSPoint(x: 0, y: y))
        self.updateTextFade()
        if y >= maxY { self.stopHoverScroll() }
      }
    }
    timer.fireDate = Date(timeIntervalSinceNow: card.rich.isEmpty ? 0.35 : 0.06)
    hoverTimer = timer
    RunLoop.main.add(timer, forMode: .default)
  }

  func stopHoverScroll() {
    hoverTimer?.invalidate()
    hoverTimer = nil
  }

  override func mouseExited(with event: NSEvent) {
    clearQueueHover()
    hoverLeft?()
    stopHoverScroll()
    textScroll.contentView.scroll(to: .zero)
    updateTextFade()
  }
  override func mouseDown(with event: NSEvent) {
    down = (event, convert(event.locationInWindow, from: nil))
    dragging = false
    select?()
  }
  override func mouseUp(with event: NSEvent) {
    let inside = bounds.contains(convert(event.locationInWindow, from: nil))
    window?.invalidateCursorRects(for: self)
    if inside, card != nil { (queueSelectionMode ? NSCursor.pointingHand : .openHand).set() }
    guard !dragging, inside else { return }
    if queueSelectionMode || singleClick || event.clickCount >= 2 { activate?() }
  }
  override func rightMouseDown(with event: NSEvent) {
    select?()
    guard card != nil else { return }
    requestMenu?(convert(event.locationInWindow, from: nil))
  }
  // The WebView drag image is the whole card cloned and scaled to 60%
  // (132x138 for a 220x230 card), without its selection outline.
  func dragPreviewImage() -> NSImage? {
    guard bounds.width > 0, bounds.height > 0,
      let rep = bitmapImageRepForCachingDisplay(in: bounds) else { return nil }
    let outlineHidden = selectionOutline.isHidden
    selectionOutline.isHidden = true
    cacheDisplay(in: bounds, to: rep)
    selectionOutline.isHidden = outlineHidden
    let image = NSImage(
      size: NSSize(width: bounds.width * 0.6, height: bounds.height * 0.6))
    image.addRepresentation(rep)
    return image
  }
  func dragPreviewFrame(size: NSSize, grab: NSPoint, at pointer: NSPoint) -> NSRect {
    let location = convert(pointer, from: nil)
    return NSRect(
      x: location.x - (grab.x - bounds.minX) / bounds.width * size.width,
      y: location.y - (grab.y - bounds.minY) / bounds.height * size.height,
      width: size.width, height: size.height)
  }
  override func mouseDragged(with event: NSEvent) {
    guard !dragging, let down,
      hypot(
        event.locationInWindow.x - down.event.locationInWindow.x,
        event.locationInWindow.y - down.event.locationInWindow.y) > 5
    else { return }
    dragging = true
    if queueSelectionMode { return }
    window?.invalidateCursorRects(for: self)
    NSCursor.closedHand.set()
    prepareDrag? { [weak self] payload in
      guard let self else { return }
      guard let window = self.window, NSEvent.pressedMouseButtons & 1 != 0 else {
        self.dragging = false
        self.restoreDragCursor()
        self.dragEnded?()
        return
      }
      var items: [NSDraggingItem] = []
      for path in payload["paths"] as? [String] ?? [] {
        items.append(NSDraggingItem(pasteboardWriter: NSURL(fileURLWithPath: path)))
      }
      if items.isEmpty {
        let item = NSPasteboardItem()
        item.setString(payload["text"] as? String ?? "", forType: .string)
        if let url = payload["url"] as? String, !url.isEmpty {
          item.setString(url, forType: .URL)
        }
        if let html = payload["html"] as? String, !html.isEmpty {
          item.setString(html, forType: .html)
        }
        items.append(NSDraggingItem(pasteboardWriter: item))
      }
      let preview = self.dragPreviewImage()
      // AppKit uses the initiating event's location even if the pointer moved while preparing the payload.
      let start = NSEvent.mouseEvent(
        with: .leftMouseDown, location: window.mouseLocationOutsideOfEventStream,
        modifierFlags: down.event.modifierFlags, timestamp: down.event.timestamp,
        windowNumber: down.event.windowNumber, context: nil, eventNumber: down.event.eventNumber,
        clickCount: down.event.clickCount, pressure: down.event.pressure) ?? down.event
      for (index, item) in items.enumerated() {
        if index == 0, let preview {
          item.setDraggingFrame(
            self.dragPreviewFrame(size: preview.size, grab: down.grab, at: start.locationInWindow),
            contents: preview)
        } else {
          // One card thumbnail represents the whole drag, as in the WebView.
          item.setDraggingFrame(
            NSRect(x: 0, y: 0, width: 1, height: 1),
            contents: NSImage(size: NSSize(width: 1, height: 1)))
        }
      }
      self.beginDraggingSession(with: items, event: start, source: self)
    }
  }
  func draggingSession(
    _ session: NSDraggingSession, sourceOperationMaskFor context: NSDraggingContext
  ) -> NSDragOperation { .copy }
  func draggingSession(_ session: NSDraggingSession, willBeginAt screenPoint: NSPoint) {
    dragMoved?(screenPoint)
  }
  func draggingSession(_ session: NSDraggingSession, movedTo screenPoint: NSPoint) {
    dragMoved?(screenPoint)
  }
  func draggingSession(
    _ session: NSDraggingSession, endedAt screenPoint: NSPoint, operation: NSDragOperation
  ) {
    dragging = false
    down = nil
    restoreDragCursor()
    dragEnded?()
  }
}
