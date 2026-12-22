import AppKit
import XCTest

@MainActor
final class NativePanelContextMenuTests: XCTestCase {
  private let types = ["Text", "TextFile", "Color", "Image", "Link", "File"]

  private func card(
    _ type: String, favorite: Bool = false, tags: [PanelTag] = [], exportImage: Bool = false,
    rich: [PanelBlock] = []
  ) -> PanelCard {
    PanelCard(
      hash: "hash-\(type)", itemType: type, text: "", source: "", sourceIcon: "", remote: false,
      time: 0, color: "", favorite: favorite, tags: tags, assetPath: "", animationPath: "",
      dimensions: "", mediaWidth: 0, mediaHeight: 0, displayTitle: "", displaySubtitle: "",
      displaySymbol: "", fileFormat: "", isGif: false, rich: rich, exportImage: exportImage)
  }

  private func options(
    _ card: PanelCard, tags: [PanelTag] = [], colors: [PanelColorOption] = [], chinese: Bool = false
  ) -> [PanelMenuOption] {
    PanelContextMenu.options(card: card, tags: .loaded(tags), colors: colors, chinese: chinese)
  }

  func testTextScriptsAreOptInAndPreserveAllExistingActions() {
    for type in types {
      let original = options(card(type))
      let enabled = PanelContextMenu.options(card: card(type), tags: .loaded([]), colors: [],
        chinese: false, textScripts: true)
      XCTAssertFalse(original.contains { $0.action == .runScript })
      XCTAssertEqual(enabled.filter { $0.action != .runScript }, original)
      XCTAssertEqual(enabled.filter { $0.action == .runScript }.count,
        ["Text", "TextFile", "Link"].contains(type) ? 1 : 0)
    }
  }

  func testOffersImageTextOnlyForImagesAfterPreview() {
    for type in types {
      let menu = options(card(type))
      let preview = menu.firstIndex { $0.action == .preview }!
      let index = menu.firstIndex { $0.action == .viewImageText }
      XCTAssertEqual(index, type == "Image" ? preview + 1 : nil, type)
    }
  }

  func testBaseActionsKeepExplicitFavoriteIntentAndSeparateDelete() {
    let menu = options(card("Text", favorite: true))
    XCTAssertEqual(menu.map(\.title), [
      "Copy and paste", "Paste as plain text", "", "Preview", "Edit text", "", "Pin", "Remove favorite", "Tags", "", "Delete record",
    ])
    XCTAssertEqual(menu.map(\.action), [
      .copyAndPaste, .pastePlainText, nil, .preview, .editText, nil, .pin(true), .favorite(false), nil, nil, .delete,
    ])
    XCTAssertTrue(options(card("Text")).contains { $0.action == .favorite(true) })
    XCTAssertTrue(menu.dropLast().last?.isSeparator == true)
    XCTAssertFalse(menu.map(\.title).contains("Copy as plain text"))
  }

  func testUnpinMenuPreservesFavoriteAndUsesTemplateSymbol() throws {
    var pinned = card("Text", favorite: true)
    pinned.pinned = true
    XCTAssertEqual(options(pinned, chinese: true).first { $0.action == .pin(false) }?.title, "取消置顶")
    let menu = PanelContextMenu.menu(options(pinned), handler: PanelMenuHandler { _ in })
    let item = try XCTUnwrap(menu.item(withTitle: "Unpin"))
    XCTAssertEqual(item.keyEquivalent, "p")
    XCTAssertTrue(item.image?.isTemplate == true)
    XCTAssertNotNil(menu.item(withTitle: "Remove favorite"))
  }

  func testUsesNativeParityChineseLabels() {
    let menu = options(card("Text"), chinese: true)
    XCTAssertEqual(menu.filter { !$0.isSeparator }.map(\.title), [
      "复制并粘贴", "粘贴为纯文本", "预览", "编辑文本", "置顶", "收藏", "标签", "删除记录",
    ])
    XCTAssertEqual(options(card("Image"), chinese: true).first { $0.action == .viewImageText }?.title, "识别图片文字")
    XCTAssertEqual(options(card("Image")).first { $0.action == .viewImageText }?.title, "Recognize text in image")
  }

  func testOffersEditingOnlyForTextBackedItems() {
    for type in types {
      XCTAssertEqual(
        options(card(type)).contains { $0.action == .editText },
        ["Text", "TextFile", "Link", "Color"].contains(type), type)
    }
  }

  func testOffersPlainTextPasteOnlyForTextLikeItems() {
    for type in types {
      XCTAssertEqual(
        options(card(type)).contains { $0.action == .pastePlainText },
        ["Text", "TextFile", "Link"].contains(type), type)
    }
  }

  func testQueueMenuKeepsPlainTextVisibleButDisabledWithoutOfferingCopyAndPaste() {
    let menu = PanelContextMenu.options(card: card("Text"), tags: .loaded([]), colors: nil,
      chinese: false, queueActive: true)
    XCTAssertEqual(menu.first?.action, .pastePlainText)
    let handler = PanelMenuHandler { _ in XCTFail("Disabled Queue paste ran") }
    let item = PanelContextMenu.menu(menu, handler: handler).items[0]
    XCTAssertFalse(item.isEnabled)
    XCTAssertEqual(item.keyEquivalent, "")
    XCTAssertFalse(menu.contains { $0.action == .copyAndPaste })
  }

  func testNativeSectionsAndSymbolsForAllRecordTypes() throws {
    let handler = PanelMenuHandler { _ in }
    let rich = card("Text", rich: [PanelBlock(runs: [], rows: [])])
    let cards = types.map { card($0, exportImage: $0 == "Image") } + [rich]
    let tag = PanelTag(id: 1, name: "Available")

    for card in cards {
      for queue in [false, true] {
        let options = PanelContextMenu.options(card: card, tags: .loaded([tag]), colors: nil,
          chinese: false, queueActive: queue)
        let menu = PanelContextMenu.menu(options, handler: handler)
        let sections = menu.items.split(omittingEmptySubsequences: false, whereSeparator: \.isSeparatorItem)
        XCTAssertEqual(sections.count, queue && !PanelContextMenu.isTextLike(card.itemType) ? 3 : 4)
        XCTAssertTrue(sections.allSatisfy { !$0.isEmpty })
        XCTAssertEqual(sections.dropLast(2).last?.first?.title, "Preview")
        XCTAssertEqual(sections.dropLast().last?.prefix(2).map(\.title), ["Pin", "Add favorite"])
        XCTAssertEqual(sections.last?.map(\.title), ["Delete record"])
        XCTAssertTrue(menu.items.filter { !$0.isSeparatorItem }.allSatisfy { $0.image?.isTemplate == true })
        XCTAssertEqual(menu.item(withTitle: "Tags")?.submenu?.items.map { $0.image?.isTemplate }, [true, true])
      }
    }

    let menus = [card("Text"), card("File"), card("Color")].map {
      PanelContextMenu.menu(options($0), handler: handler)
    }
    let images = try [(0, "Copy and paste"), (0, "Paste as plain text"), (1, "Copy containing folder"),
      (2, "Copy color as")].map { index, title in
      try XCTUnwrap(menus[index].item(withTitle: title)?.image?.tiffRepresentation)
    }
    XCTAssertEqual(Set(images).count, images.count)
    let delete = try XCTUnwrap(menus[0].items.last?.attributedTitle)
    XCTAssertEqual(delete.attribute(.foregroundColor, at: 0, effectiveRange: nil) as? NSColor, .systemRed)
  }

  func testMenuSymbolKeepsSmallMetricsAndTemplateTint() throws {
    let symbol = try XCTUnwrap(NSImage(systemSymbolName: "eye", accessibilityDescription: "Preview"))
    let light = try XCTUnwrap(symbol.withSymbolConfiguration(.init(pointSize: 13, weight: .light, scale: .small)))
    let icon = try XCTUnwrap(PanelContextMenu.symbolImage("eye", description: "Preview"))
    XCTAssertEqual(icon.size, light.size)
    XCTAssertEqual(icon.alignmentRect, light.alignmentRect)
    XCTAssertEqual(icon.accessibilityDescription, "Preview")
    XCTAssertTrue(icon.isTemplate)
    if #available(macOS 12.0, *) { XCTAssertEqual(icon.symbolConfiguration, symbol.symbolConfiguration) }
  }

  func testSymbolFallbackAndTabIcons() throws {
    let fallback = try XCTUnwrap(PanelContextMenu.symbolImage("vpaste.nonexistent", fallback: "tag", description: "Tag"))
    let tag = try XCTUnwrap(PanelContextMenu.symbolImage("tag", description: "Tag"))
    XCTAssertTrue(fallback.isTemplate)
    XCTAssertEqual(fallback.tiffRepresentation, tag.tiffRepresentation)
    let fallbackFilter = try XCTUnwrap(PanelContextMenu.symbolImage(
      "vpaste.nonexistent", fallback: "line.horizontal.3.decrease.circle", description: "Filter Tag"))
    XCTAssertTrue(fallbackFilter.isTemplate)
    XCTAssertNotEqual(fallbackFilter.tiffRepresentation, tag.tiffRepresentation)
    let tab = PanelTabMenuHandler { _ in }
    let kind = PanelTabKindHandler { _ in }
    for menu in [PanelContextMenu.tabMenu(chinese: false, handler: tab),
      PanelContextMenu.tabKindMenu(chinese: false, handler: kind)] {
      let actions = menu.items.filter { !$0.isSeparatorItem }
      XCTAssertEqual(actions.count, 2)
      XCTAssertTrue(actions.allSatisfy { $0.image?.isTemplate == true })
      XCTAssertNotEqual(actions.first?.image?.tiffRepresentation, actions.last?.image?.tiffRepresentation)
    }
  }

  func testMenuShortcutBindingsAndConflicts() throws {
    let handler = PanelMenuHandler { _ in }
    let options = options(card("Text"))
    let menu = PanelContextMenu.menu(options, handler: handler,
      plainTextShortcut: PanelMenuShortcut(key: "\r", shift: true))
    for (title, key, modifiers): (String, String, NSEvent.ModifierFlags) in [
      ("Copy and paste", "\r", []), ("Paste as plain text", "\r", [.shift]),
      ("Preview", " ", []), ("Pin", "p", []), ("Delete record", "\u{8}", []), ("Edit text", "", []),
    ] {
      let item = try XCTUnwrap(menu.item(withTitle: title))
      XCTAssertEqual(item.keyEquivalent, key)
      if !key.isEmpty { XCTAssertEqual(item.keyEquivalentModifierMask, modifiers) }
    }
    let custom = PanelContextMenu.menu(options, handler: handler,
      plainTextShortcut: PanelMenuShortcut(key: "j", command: true, control: true, option: true, shift: true))
    let item = try XCTUnwrap(custom.item(withTitle: "Paste as plain text"))
    XCTAssertEqual(item.keyEquivalent, "j")
    XCTAssertEqual(item.keyEquivalentModifierMask, [.command, .control, .option, .shift])
    for shortcut in [nil, PanelMenuShortcut(key: "\r"), PanelMenuShortcut(key: "p"), PanelMenuShortcut(key: "c", command: true)] {
      let menu = PanelContextMenu.menu(options, handler: handler, plainTextShortcut: shortcut)
      XCTAssertEqual(menu.item(withTitle: "Paste as plain text")?.keyEquivalent, "")
    }
    for shortcut in [PanelMenuShortcut(key: "c", command: true, shift: true),
      PanelMenuShortcut(key: "f", command: true, option: true)] {
      let menu = PanelContextMenu.menu(options, handler: handler, plainTextShortcut: shortcut)
      let item = try XCTUnwrap(menu.item(withTitle: "Paste as plain text"))
      XCTAssertEqual(item.keyEquivalent, shortcut.key)
      XCTAssertEqual(item.keyEquivalentModifierMask, shortcut.modifiers)
    }
    let editing = PanelContextMenu.menu(options, handler: handler,
      plainTextShortcut: PanelMenuShortcut(key: "\r", shift: true), shortcutsEnabled: false)
    XCTAssertTrue(editing.items.allSatisfy { $0.keyEquivalent.isEmpty })
    XCTAssertTrue(editing.item(withTitle: "Copy and paste")?.isEnabled == true)
  }

  func testReturnYieldsToNativeHighlightedRowsAndSubmenus() throws {
    let handler = PanelMenuHandler { _ in }
    let menu = PanelContextMenu.menu(options(card("Text")), handler: handler)
    let paste = try XCTUnwrap(menu.item(withTitle: "Copy and paste"))
    let tags = try XCTUnwrap(menu.item(withTitle: "Tags"))
    XCTAssertEqual(paste.keyEquivalent, "\r")
    menu.delegate?.menu?(menu, willHighlight: tags)
    XCTAssertEqual(paste.keyEquivalent, "")
    menu.delegate?.menu?(menu, willHighlight: nil)
    XCTAssertEqual(paste.keyEquivalent, "\r")
    menu.delegate?.menu?(menu, willHighlight: tags)
    menu.delegate?.menu?(menu, willHighlight: paste)
    XCTAssertEqual(paste.keyEquivalent, "\r")
    menu.delegate?.menu?(menu, willHighlight: tags)
    paste.isEnabled = false
    menu.delegate?.menu?(menu, willHighlight: nil)
    XCTAssertEqual(paste.keyEquivalent, "")
  }

  func testMouseMenuCanAnchorFullyAboveThePointerWhenItCannotFitBelow() {
    let display = NSRect(x: -800, y: -200, width: 800, height: 600)
    XCTAssertEqual(PanelContextMenu.upwardOrigin(at: NSPoint(x: -50, y: -175), menuHeight: 140,
      screen: display), NSPoint(x: -50, y: -31))
    XCTAssertEqual(PanelContextMenu.upwardOrigin(at: NSPoint(x: -50, y: -225), menuHeight: 140,
      screen: display), NSPoint(x: -50, y: -56))
    XCTAssertNil(PanelContextMenu.upwardOrigin(at: NSPoint(x: -50, y: 30), menuHeight: 140, screen: display))
    XCTAssertNil(PanelContextMenu.upwardOrigin(at: NSPoint(x: -50, y: -20), menuHeight: 500, screen: display))
  }

  func testIgnoresStaleAssignmentsAndKeepsCreateAndAssign() throws {
    let assigned = PanelTag(id: 1, name: "Assigned")
    let stale = PanelTag(id: 99, name: "Stale")
    let available = PanelTag(id: 2, name: "Available")
    let menu = options(card("Text", tags: [assigned, stale]), tags: [assigned, available])
    let tags = try XCTUnwrap(menu.first { $0.title == "Tags" })
    XCTAssertNil(tags.action)
    XCTAssertEqual(tags.children.map(\.action), [
      .createTag, .removeTag(assigned), .assignTag(available), nil, .removeAllTags,
    ])
    XCTAssertFalse(tags.children.map(\.title).contains("Stale"))
  }

  func testAssignedAndUnassignedTagsShareOneCheckableMenu() throws {
    let assigned = PanelTag(id: 1, name: "Assigned")
    let available = PanelTag(id: 2, name: "Available")
    let handler = PanelMenuHandler { _ in }
    let menu = PanelContextMenu.menu(
      options(card("Text", tags: [assigned]), tags: [assigned, available]), handler: handler)
    let tags = try XCTUnwrap(menu.item(withTitle: "Tags")?.submenu)
    XCTAssertEqual(tags.item(withTitle: "Assigned")?.state, .on)
    XCTAssertEqual(tags.item(withTitle: "Available")?.state, .off)
    XCTAssertTrue(tags.items.dropLast().last?.isSeparatorItem == true)
    XCTAssertEqual(tags.items.last?.title, "Remove all assigned tags")
  }

  func testLoadingFailureAndKnownEmptyDoNotDelayBasicActions() throws {
    let handler = PanelMenuHandler { _ in }
    for (availability, expected) in [
      (PanelMenuTags.loading, ["Loading tags… Reopen the menu."]),
      (.failed, ["Tags unavailable", "Retry loading tags"]),
      (.loaded([]), ["Create and assign tag…", "No record tags"]),
    ] {
      let options = PanelContextMenu.options(card: card("Color"), tags: availability, colors: nil, chinese: false)
      let menu = PanelContextMenu.menu(options, handler: handler)
      XCTAssertTrue(menu.item(withTitle: "Preview")?.isEnabled == true)
      XCTAssertTrue(menu.item(withTitle: "Add favorite")?.isEnabled == true)
      let tags = try XCTUnwrap(menu.item(withTitle: "Tags")?.submenu)
      XCTAssertEqual(tags.items.map(\.title), expected)
      for item in tags.items {
        XCTAssertEqual(item.isEnabled, ["Retry loading tags", "Create and assign tag…"].contains(item.title))
      }
      let colorLoading = try XCTUnwrap(menu.item(withTitle: "Copy color as")?.submenu?.items.first)
      XCTAssertEqual(colorLoading.title, "Loading color formats… Reopen the menu.")
      XCTAssertFalse(colorLoading.isEnabled)
      XCTAssertTrue(menu.items.dropLast().last?.isSeparatorItem == true)
    }
  }

  func testAddsExportAndFolderActionsForASingleImageFile() {
    XCTAssertEqual(options(card("File", exportImage: true)).map(\.action), [
      .copyAndPaste, nil, .preview, nil, .pin(true), .favorite(true), nil, .exportImage, .copyFolder, .openFolder, nil, .delete,
    ])
    XCTAssertFalse(options(card("File")).contains { $0.action == .exportImage })
    XCTAssertTrue(options(card("Image", exportImage: true)).contains { $0.action == .exportImage })
  }

  func testColorVariantsKeepCopiedValuesAndRenderSolidTwelvePointSwatches() throws {
    let colors = [
      PanelColorOption(format: "HEX", value: "#3366FF40"),
      PanelColorOption(format: "RGB", value: "rgba(51, 102, 255, 0.251)"),
      PanelColorOption(format: "HSL", value: "hsla(225, 100%, 60%, 0.251)"),
      PanelColorOption(format: "CMYK", value: "cmyk(80%, 60%, 0%, 0%)"),
    ]
    var chosen: [PanelMenuAction] = []
    let handler = PanelMenuHandler { chosen.append($0) }
    let menu = PanelContextMenu.menu(options(card("Color"), colors: colors), handler: handler)
    let items = try XCTUnwrap(menu.item(withTitle: "Copy color as")?.submenu?.items)
    XCTAssertEqual(items.map(\.title), colors.map { "\($0.format) \($0.value)" })
    for item in items {
      let image = try XCTUnwrap(item.image)
      XCTAssertFalse(image.isTemplate)
      XCTAssertEqual(image.size, NSSize(width: 12, height: 12))
      let space = try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB))
      let context = try XCTUnwrap(CGContext(data: nil, width: 12, height: 12, bitsPerComponent: 8,
        bytesPerRow: 48, space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
      NSGraphicsContext.saveGraphicsState()
      NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
      image.draw(in: NSRect(origin: .zero, size: image.size))
      NSGraphicsContext.restoreGraphicsState()
      let pixels = try XCTUnwrap(context.data).assumingMemoryBound(to: UInt8.self)
      let center = 6 * 48 + 6 * 4
      XCTAssertEqual(Array(UnsafeBufferPointer(start: pixels + center, count: 4)), [51, 102, 255, 255])
      XCTAssertLessThan(pixels[3], 255, "The corner is rounded")
      handler.select(item)
    }
    XCTAssertEqual(chosen, colors.map { .copyColor($0.value) })
  }

  func testShowsUnsupportedColorEntryWhenConversionsAreUnavailable() throws {
    let menu = options(card("Color"))
    let conversions = try XCTUnwrap(menu.first { $0.title == "Copy color as" }).children
    XCTAssertEqual(conversions.map(\.title), ["This color format cannot be converted yet"])
    XCTAssertNil(conversions[0].action)
  }

  func testNSMenuKeepsSubmenusDangerAndDisabledPlaceholders() throws {
    var chosen: [PanelMenuAction] = []
    let handler = PanelMenuHandler { chosen.append($0) }
    let tag = PanelTag(id: 1, name: "Only")
    let menu = PanelContextMenu.menu(
      options(card("Text", tags: [tag]), tags: [tag]), handler: handler)
    let tags = try XCTUnwrap(menu.item(withTitle: "Tags"))
    XCTAssertNotNil(tags.submenu)
    XCTAssertNil(tags.representedObject, "A submenu parent must not run an action")
    XCTAssertFalse(tags.target === handler)
    let placeholder = try XCTUnwrap(tags.submenu?.item(withTitle: "All tags are assigned"))
    XCTAssertFalse(placeholder.isEnabled)
    let removeAll = try XCTUnwrap(tags.submenu?.items.last)
    let color = removeAll.attributedTitle?.attribute(.foregroundColor, at: 0, effectiveRange: nil)
    XCTAssertEqual(color as? NSColor, .systemRed)
    let delete = try XCTUnwrap(menu.items.last)
    XCTAssertTrue(menu.autoenablesItems == false)
    handler.select(delete)
    XCTAssertEqual(chosen, [.delete])
  }
}
