import AppKit
import CoreText
import XCTest

@MainActor private var updateRequests: [[String: Any]] = []

@MainActor
final class NativePanelToolbarTests: XCTestCase {
  func testDeveloperToolsKeepMacTutorialAndExistingDiagnostics() throws {
    let tools = PanelDeveloperTools(scale: 1)
    XCTAssertEqual(Set(tools.actions.map { $0.id }), Set([
      "tutorial-mac", "language", "theme", "test-room", "memory",
      "native-panel", "ui-lab", "refresh", "diagnostics", "compatibility-material",
    ]))
    var received: [String] = []
    tools.onAction = { received.append($0) }
    tools.perform("memory")
    tools.perform("compatibility-material")
    tools.perform("unknown")
    tools.perform("tutorial-windows")
    XCTAssertEqual(received, ["memory", "compatibility-material"])
    tools.releaseContent()
    tools.perform("test-room")
    XCTAssertEqual(received, ["memory", "compatibility-material"], "Closing the panel releases action callbacks")
    let hiddenTools = PanelDeveloperTools(scale: 1, enabled: false)
    hiddenTools.onAction = { _ in XCTFail("Ordinary mode must reject the DEV action") }
    hiddenTools.perform("compatibility-material")
    XCTAssertEqual(hiddenTools.width(toolbarWidth: 1440, searching: false), 0)
    let selectedTools = try withLanguage("Chinese") { PanelDeveloperTools(scale: 1, compatibilityMaterial: true) }
    XCTAssertEqual(selectedTools.actions.first { $0.id == "compatibility-material" }?.title, "强制使用兼容材质")
    XCTAssertTrue(selectedTools.isActive("compatibility-material", infoVisible: false))
    XCTAssertFalse(tools.isActive("compatibility-material", infoVisible: false))
  }

  func testDeveloperToolsCollapseAndOverflowLeaveSpaceForSearchAndTabs() {
    let tools = PanelDeveloperTools(scale: 1)
    tools.expanded = true
    XCTAssertEqual(tools.width(toolbarWidth: 1440, searching: true), PanelDeveloperTools.fullWidth)
    XCTAssertEqual(tools.width(toolbarWidth: 720, searching: true), PanelDeveloperTools.menuWidth)
    tools.expanded = false
    XCTAssertEqual(tools.width(toolbarWidth: 1440, searching: false), 28)
    tools.expanded = true
    let view = PanelDeveloperToolbar(tools: tools)
    view.frame = NSRect(x: 0, y: 0, width: PanelDeveloperTools.fullWidth, height: 32)
    view.layoutSubtreeIfNeeded()
    let buttons = view.subviews.flatMap { [$0] + $0.subviews }.compactMap { $0 as? NSButton }
    XCTAssertEqual(buttons.count, 12)
    XCTAssertTrue(buttons.allSatisfy { !$0.acceptsFirstResponder }, "DEV buttons must not join Tab focus navigation")
  }

  func testMaterialToggleIsInlineBetweenThemeAndTestRoomAtExistingWidths() throws {
    let tools = PanelDeveloperTools(scale: 1)
    tools.expanded = true
    let view = PanelDeveloperToolbar(tools: tools)
    let material = "Force compatibility material"
    func visibleButtons(at width: CGFloat) -> [NSButton] {
      view.frame = NSRect(x: 0, y: 0, width: width, height: 32)
      view.needsLayout = true
      view.layoutSubtreeIfNeeded()
      return view.subviews.flatMap { [$0] + $0.subviews }.compactMap { $0 as? NSButton }
        .filter { !$0.isHiddenOrHasHiddenAncestor }
    }
    for (toolbarWidth, searching) in [(920.0, false), (1120.0, true)] {
      let buttons = visibleButtons(at: tools.width(toolbarWidth: toolbarWidth, searching: searching))
      let toggle = try XCTUnwrap(buttons.first { $0.toolTip == material })
      let theme = try XCTUnwrap(buttons.first { $0.toolTip == "Toggle theme preview" })
      let testRoom = try XCTUnwrap(buttons.first { $0.toolTip == "Test room" })
      XCTAssertGreaterThanOrEqual(toggle.frame.minX, theme.frame.maxX)
      XCTAssertLessThanOrEqual(toggle.frame.maxX, testRoom.frame.minX)
      XCTAssertLessThanOrEqual(toggle.frame.maxX, toggle.superview?.bounds.maxX ?? 0)
      XCTAssertEqual(toggle.accessibilityRole(), .checkBox)
      XCTAssertEqual((toggle.accessibilityValue() as? NSNumber)?.boolValue, false)
      XCTAssertNotNil(toggle.image)
      var received: String?
      tools.onAction = { received = $0 }
      toggle.performClick(nil)
      XCTAssertEqual(received, "compatibility-material")
    }
    let activeTools = PanelDeveloperTools(scale: 1, compatibilityMaterial: true)
    let activeView = PanelDeveloperToolbar(tools: activeTools)
    activeView.frame = NSRect(x: 0, y: 0, width: PanelDeveloperTools.fullWidth, height: 32)
    activeView.layoutSubtreeIfNeeded()
    let activeToggle = try XCTUnwrap(activeView.subviews.flatMap { [$0] + $0.subviews }
      .compactMap { $0 as? NSButton }.first { $0.toolTip == material })
    XCTAssertEqual(activeToggle.accessibilityRole(), .checkBox)
    XCTAssertEqual((activeToggle.accessibilityValue() as? NSNumber)?.boolValue, true)
    let narrow = visibleButtons(at: tools.width(toolbarWidth: 719, searching: false))
    XCTAssertFalse(narrow.contains { $0.toolTip == material })
    XCTAssertTrue(narrow.contains { $0.toolTip == "More DEV tools" })
  }

  func testButtonCursorOnlyCoversEnabledControlsWithoutInterceptingClicks() {
    let region = RecordingCursorRegion(cursor: .pointingHand)
    region.frame = NSRect(x: 0, y: 0, width: 28, height: 28)
    region.resetCursorRects()
    XCTAssertTrue(region.registered.contains { $0.0 == region.bounds && $0.1 === NSCursor.pointingHand })
    XCTAssertNil(region.hitTest(NSPoint(x: 14, y: 14)), "The SwiftUI button must receive the click")
    XCTAssertFalse(region.acceptsFirstResponder)
    region.isEnabled = false
    region.registered.removeAll()
    region.resetCursorRects()
    XCTAssertFalse(region.registered.contains { $0.1 === NSCursor.pointingHand })

    let button = RecordingPointerButton(frame: NSRect(x: 0, y: 0, width: 78, height: 48))
    button.resetCursorRects()
    XCTAssertTrue(button.registered.contains { $0.1 === NSCursor.pointingHand })
    button.isEnabled = false
    button.registered.removeAll()
    button.resetCursorRects()
    XCTAssertFalse(button.registered.contains { $0.1 === NSCursor.pointingHand })
  }

  func testPassThroughCursorRegionDeliversPointerThroughHoverTracking() throws {
    // hitTest must stay nil so SwiftUI receives clicks. AppKit then skips this
    // view for cursor rects and cursorUpdate, so the tracking area's entered
    // message is the path that still shows the pointing hand.
    let cursor = RecordingCursor(
      image: NSImage(size: NSSize(width: 1, height: 1)), hotSpot: .zero)
    let region = PanelCursorRegion(cursor: cursor)
    region.frame = NSRect(x: 0, y: 0, width: 28, height: 28)
    region.updateTrackingAreas()
    let tracking = try XCTUnwrap(region.trackingAreas.first { $0.options.contains(.mouseEnteredAndExited) })
    XCTAssertTrue(tracking.options.contains(.cursorUpdate))
    XCTAssertNil(region.hitTest(NSPoint(x: 14, y: 14)), "The SwiftUI button must receive the click")

    let event = try XCTUnwrap(NSEvent.mouseEvent(
      with: .mouseMoved, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: 0,
      context: nil, eventNumber: 0, clickCount: 0, pressure: 0))
    region.mouseEntered(with: event)
    XCTAssertEqual(cursor.setCount, 1)
    region.cursorUpdate(with: event)
    XCTAssertEqual(cursor.setCount, 2)
    region.isEnabled = false
    region.mouseEntered(with: event)
    region.cursorUpdate(with: event)
    XCTAssertEqual(cursor.setCount, 2, "Disabled regions must not change the pointer")
  }

  func testFullyClippedCursorRegionDoesNotRegisterAnInfiniteRectangle() {
    let region = RecordingCursorRegion(cursor: .pointingHand)
    region.frame = NSRect(x: 0, y: 0, width: 28, height: 28)
    region.clippedRect = NSRect(x: 100, y: 100, width: 28, height: 28)
    region.resetCursorRects()
    XCTAssertTrue(region.registered.isEmpty)
    region.updateTrackingAreas()
    XCTAssertTrue(region.trackingAreas.isEmpty)
  }

  func testClippedNativeButtonsDoNotRegisterPointerRegionsOutsideTheirBounds() {
    let button = RecordingPointerButton(frame: NSRect(x: 0, y: 0, width: 80, height: 28))
    button.clippedRect = NSRect(x: 100, y: 0, width: 80, height: 28)
    button.resetCursorRects()
    XCTAssertTrue(button.registered.isEmpty)
    button.clippedRect = .null
    button.resetCursorRects()
    XCTAssertTrue(button.registered.isEmpty)
    button.clippedRect = NSRect(x: 50, y: 0, width: 80, height: 28)
    button.registered.removeAll()
    button.resetCursorRects()
    XCTAssertEqual(button.registered.first?.0, NSRect(x: 50, y: 0, width: 30, height: 28))
  }

  private final class RecordingCursor: NSCursor {
    private(set) var setCount = 0
    override func set() { setCount += 1 }
  }
  private final class RecordingCursorRegion: PanelCursorRegion {
    var registered: [(NSRect, NSCursor)] = []
    var clippedRect: NSRect?
    override var visibleRect: NSRect { clippedRect ?? super.visibleRect }
    override func addCursorRect(_ rect: NSRect, cursor: NSCursor) { registered.append((rect, cursor)) }
  }
  private final class RecordingPointerButton: PanelPointerButton {
    var registered: [(NSRect, NSCursor)] = []
    var clippedRect: NSRect?
    override var visibleRect: NSRect { clippedRect ?? super.visibleRect }
    override func addCursorRect(_ rect: NSRect, cursor: NSCursor) { registered.append((rect, cursor)) }
  }

  func testNativeToolbarChoosesTheAvailableRenderer() {
    let toolbar = PanelToolbar(frame: NSRect(x: 0, y: 0, width: 1000, height: 48))
    toolbar.configure(scale: 1, search: NSSearchField())
    if #available(macOS 12.0, *) {
      XCTAssertEqual(toolbar.rendererName, "SwiftUI")
    } else {
      XCTAssertEqual(toolbar.rendererName, "AppKit fallback")
    }
    toolbar.releaseContent()
    XCTAssertTrue(toolbar.subviews.isEmpty)
  }

  func testFiltersUseNativeToggleButtonsOnOneSharedGlassSurface() throws {
    guard #available(macOS 12.0, *) else { throw XCTSkip("SwiftUI toolbar needs macOS 12") }
    let toolbar = PanelToolbar(frame: NSRect(x: 0, y: 0, width: 1000, height: 48))
    toolbar.configure(scale: 1, search: NSSearchField())
    toolbar.setTabs([
      PanelTab(id: "text", name: "📝 Text", label: "Text", record: false),
      PanelTab(id: "record:9", name: "Home", label: "record", record: true),
    ])
    defer { toolbar.releaseContent() }
    toolbar.layoutSubtreeIfNeeded()
    let control = try XCTUnwrap(descendants(of: toolbar).compactMap { $0 as? PanelFilterControl }.first)
    XCTAssertEqual(tabTitles(in: control), ["All", "Favorites", "📝 Text", "Home"])
    XCTAssertEqual(selectedIndices(in: control), [0])
    XCTAssertEqual(control.buttons[0].image?.accessibilityDescription, "square.grid.3x3.fill")
    XCTAssertEqual(control.buttons[1].image?.accessibilityDescription, "star")
    sendFilterAction(1, in: control)
    XCTAssertEqual(control.buttons[0].image?.accessibilityDescription, "square.grid.3x3")
    XCTAssertEqual(control.buttons[1].image?.accessibilityDescription, "star.fill")
    sendFilterAction(0, in: control)
    #if VPASTE_LIQUID_GLASS_SDK
      if #available(macOS 26.0, *) {
        let glass = try XCTUnwrap(control.subviews.first as? NSGlassEffectView)
        XCTAssertEqual(glass.style, .regular)
        let row = try XCTUnwrap(glass.contentView)
        XCTAssertEqual(control.buttons.count, 4)
        for button in control.buttons {
          XCTAssertTrue(button.superview === row)
          XCTAssertEqual(button.bezelStyle, .accessoryBar)
          XCTAssertTrue(button.isBordered)
          XCTAssertTrue(button.showsBorderOnlyWhileMouseInside)
          XCTAssertEqual(button.tintProminence, .none)
        }
        let indicator = try XCTUnwrap(control.glassSelection)
        XCTAssertFalse(indicator is NSGlassEffectView)
        XCTAssertTrue(indicator.superview === row)
        XCTAssertEqual(indicator.frame, control.buttons[0].frame.insetBy(dx: 2, dy: 2))
        XCTAssertEqual(indicator.layer?.cornerRadius ?? -1, indicator.bounds.height / 2, accuracy: 0.01)
        XCTAssertNil(control.buttons[0].bezelColor)
        sendFilterAction(1, in: control)
        XCTAssertTrue(control.glassSelection === indicator)
        XCTAssertEqual(indicator.frame, control.buttons[1].frame.insetBy(dx: 2, dy: 2))
        XCTAssertNil(indicator.hitTest(NSPoint(x: indicator.frame.midX, y: indicator.frame.midY)))
        return
      }
    #endif
    XCTAssertEqual(control.buttons.count, 4)
  }

  @available(macOS 12.0, *)
  func testNativeAccessibilityExposesOneRadioPerCategory() throws {
    let state = PanelToolbarState(scale: 1, search: NSSearchField())
    state.setTabs([PanelTab(id: "a", name: "📝 Text", label: "Text", record: false)])
    let control = PanelFilterControl(state: state)
    let window = NSWindow(contentRect: control.frame, styleMask: .borderless, backing: .buffered, defer: false)
    window.contentView = control
    defer { control.releaseContent(); state.close(); window.contentView = nil }
    func checkSelection(_ selected: Int) throws {
      XCTAssertEqual(control.accessibilityRole(), .radioGroup)
      XCTAssertEqual(control.accessibilityLabel(), "History filters")
      let children = try XCTUnwrap(control.accessibilityChildren())
      XCTAssertEqual(children.count, 3)
      for (index, child) in children.enumerated() {
        let element = try XCTUnwrap(child as? NSAccessibilityProtocol)
        XCTAssertEqual(element.accessibilityRole(), .radioButton)
        XCTAssertEqual(element.accessibilityLabel(), state.choices[index].title)
        XCTAssertEqual((element.accessibilityValue() as? NSNumber)?.intValue, index == selected ? 1 : 0)
        XCTAssertFalse((element.accessibilityChildren() ?? []).contains {
          ($0 as? NSAccessibilityProtocol)?.accessibilityRole() == .radioButton
        }, "Each category must be exposed only once")
      }
    }
    try checkSelection(0)
    sendFilterAction(2, in: control)
    try checkSelection(2)
  }

  func testDeveloperMaterialPreviewUsesCompatibilityViewsAndRestoresGlass() throws {
    guard #available(macOS 12.0, *) else { throw XCTSkip("SwiftUI toolbar needs macOS 12") }
    _ = NSApplication.shared
    let normalOptions = PanelDisplayOptions(reducedTransparency: false, increasedContrast: false)
    for compatibility in [false, true, false] {
      let liquidGlass = PanelToolbarMaterial.liquidGlass && !compatibility
      let backdrop = PanelBackdrop(scale: 1, liquidGlass: liquidGlass, readDisplayOptions: { normalOptions })
      let queueBar = PanelPasteQueueBar(scale: 1, liquidGlass: liquidGlass)
      queueBar.reducedTransparency = false
      let search = NSSearchField()
      let toolbar = PanelToolbar(frame: NSRect(x: 0, y: 0, width: 1000, height: 48))
      toolbar.configure(scale: 1, search: search,
        developerTools: true, compatibilityMaterial: compatibility)
      defer { toolbar.releaseContent() }
      backdrop.installToolbar(toolbar)
      toolbar.setTabs([PanelTab(id: "tag-1", name: "Work", label: "Work", record: false)])
      toolbar.setSelection(1)
      toolbar.setHistoryUndoAvailable(true, enabled: true)
      toolbar.setQueueActive(true)
      toolbar.setUpdateAction(.restart, enabled: true)
      toolbar.layoutSubtreeIfNeeded()
      let control = try XCTUnwrap(descendants(of: toolbar).compactMap { $0 as? PanelFilterControl }.first)
      XCTAssertEqual(selectedIndices(in: control), [1])
      XCTAssertEqual(toolbar.usesLiquidGlass, liquidGlass)
      XCTAssertEqual(backdrop.subviews.first is NSVisualEffectView, !liquidGlass)
      XCTAssertEqual(queueBar.subviews.first is NSVisualEffectView, !liquidGlass)
      if !liquidGlass {
        XCTAssertEqual((backdrop.subviews.first as? NSVisualEffectView)?.material, .hudWindow)
        XCTAssertEqual((queueBar.subviews.first as? NSVisualEffectView)?.material, .popover)
        XCTAssertTrue(control.buttons.allSatisfy { $0.isDescendant(of: control) && !$0.isBordered })
        XCTAssertNotNil(control.tabDivider)
      }
      #if VPASTE_LIQUID_GLASS_SDK
        if #available(macOS 26.0, *) {
          XCTAssertEqual(backdrop.subviews.first is NSGlassEffectView, liquidGlass)
          XCTAssertEqual(queueBar.subviews.first is NSGlassEffectView, liquidGlass)
          XCTAssertEqual(control.subviews.first is NSGlassEffectView, liquidGlass)
        }
      #endif
      queueBar.reducedTransparency = true
      XCTAssertFalse(queueBar.subviews.first is NSVisualEffectView)
      XCTAssertEqual(queueBar.subviews.first?.layer?.borderWidth, 1)
    }

    for (developerTools, requested) in [(true, true), (true, false), (false, true)] {
      let config = try JSONDecoder().decode(PanelConfiguration.self, from: Data("""
        {"session":1,"sizePreview":false,"language":"English","theme":"light","scale":1,
         "developerTools":\(developerTools),"developerCompatibilityMaterial":\(requested),
         "mousePasteMode":"double","hoverPreviewEnabled":false,"tabQuickSelectEnabled":true,
         "panelHeight":302,"horizontalBleed":0,"showDuration":0,"hideDuration":0,
         "showCurve":[],"hideCurve":[]}
        """.utf8))
      let callbacks = VPastePanelCallbacks(abi_version: 1, request: { _, _ in }, set_key: { _ in })
      let controller = NativePanelController(callbacks: callbacks, config: config)
      defer { controller.dismiss(animated: false) }
      let window = try XCTUnwrap(NSApp.windows.first { $0.delegate === controller })
      let root = try XCTUnwrap(window.contentView)
      let backdrop = try XCTUnwrap(descendants(of: root).compactMap { $0 as? PanelBackdrop }.first)
      let toolbar = try XCTUnwrap(descendants(of: root).compactMap { $0 as? PanelToolbar }.first)
      #if VPASTE_NATIVE_DEBUG
        let expectedCompatibility = developerTools && requested
      #else
        let expectedCompatibility = false
      #endif
      let expectedGlass = PanelToolbarMaterial.liquidGlass && !expectedCompatibility
      XCTAssertEqual(toolbar.usesLiquidGlass, expectedGlass)
      XCTAssertEqual(backdrop.subviews.first is NSVisualEffectView, !expectedGlass)
    }
  }

  func testToolbarGlassStaysOutsideTheBackdropMaterialOnTheSameAnimationSurface() throws {
    _ = NSApplication.shared
    for scale in [0.8, 0.9, 1.0] {
      let config = try JSONDecoder().decode(PanelConfiguration.self, from: Data("""
        {"session":1,"sizePreview":false,"language":"English","theme":"light","scale":\(scale),
         "mousePasteMode":"double","hoverPreviewEnabled":false,"tabQuickSelectEnabled":true,
         "panelHeight":302,"horizontalBleed":0,"showDuration":0.15,"hideDuration":0.2,
         "showCurve":[0.2,0.8,0.2,1],"hideCurve":[0.2,0.8,0.2,1]}
        """.utf8))
      let callbacks = VPastePanelCallbacks(abi_version: 1, request: { _, _ in }, set_key: { _ in })
      let controller = NativePanelController(callbacks: callbacks, config: config)
      defer { controller.dismiss(animated: false) }
      let window = try XCTUnwrap(NSApp.windows.first { $0.delegate === controller })
      let root = try XCTUnwrap(window.contentView)
      root.layoutSubtreeIfNeeded()
      let backdrop = try XCTUnwrap(descendants(of: root).compactMap { $0 as? PanelBackdrop }.first)
      let toolbar = try XCTUnwrap(descendants(of: root).compactMap { $0 as? PanelToolbar }.first)
      XCTAssertTrue(toolbar.superview === backdrop,
        "Native control glass must not be flattened inside the window's glass contentView")
      XCTAssertFalse(toolbar.isDescendant(of: backdrop.contentView))
      let height = (48 * scale * window.backingScaleFactor).rounded() / window.backingScaleFactor
      XCTAssertEqual(toolbar.frame.height, height, accuracy: 0.01)
      XCTAssertEqual(toolbar.convert(toolbar.bounds, to: backdrop).maxY, backdrop.bounds.maxY, accuracy: 0.01)
      XCTAssertEqual(toolbar.frame.width, backdrop.bounds.width, accuracy: 0.01)
      let material = try XCTUnwrap(backdrop.subviews.first)
      XCTAssertEqual(material.frame, backdrop.bounds,
        "The shared page background must remain intact beneath the toolbar")
      XCTAssertEqual(backdrop.contentView.convert(backdrop.contentView.bounds, to: backdrop), backdrop.bounds,
        "Removing a toolbar backplate must not crop the main page tint")
    }
  }

  func testUpdateBridgeConfirmsRestartAndAllowsAppStoreRetry() throws {
    _ = NSApplication.shared
    updateRequests = []
    let callbacks = VPastePanelCallbacks(abi_version: 1, request: { bytes, count in
      guard let bytes, let value = try? JSONSerialization.jsonObject(with: Data(bytes: bytes, count: count))
        as? [String: Any], value["op"] as? String == "update-action" else { return }
      MainActor.assumeIsolated { updateRequests.append(value) }
    }, set_key: { _ in })
    func open(_ session: UInt64, update: String = "") throws -> (NativePanelController, NSWindow, PanelToolbar) {
      let config = try JSONDecoder().decode(PanelConfiguration.self, from: Data("""
        {"session":\(session),"sizePreview":false,"language":"English","theme":"light","scale":1,
         "mousePasteMode":"double","hoverPreviewEnabled":false,"tabQuickSelectEnabled":true,
         "panelHeight":302,"horizontalBleed":0,"showDuration":0,"hideDuration":0,
         "showCurve":[],"hideCurve":[],"developerReconfigure":true\(update)}
        """.utf8))
      if update.isEmpty {
        XCTAssertNil(config.updateAction)
        XCTAssertNil(config.updateRevision)
      }
      let controller = NativePanelController(callbacks: callbacks, config: config)
      controller.present()
      let window = try XCTUnwrap(NSApp.windows.first { $0.delegate === controller })
      let toolbar = try XCTUnwrap(descendants(of: try XCTUnwrap(window.contentView))
        .compactMap { $0 as? PanelToolbar }.first)
      return (controller, window, toolbar)
    }
    func event(_ session: UInt64, _ revision: UInt64, _ action: String?) -> [String: Any] {
      ["session": session, "event": "update-state", "updateRevision": revision,
       "updateAction": action.map { $0 as Any } ?? NSNull()]
    }
    let (first, window, toolbar) = try open(77)
    defer { first.dismiss(animated: false) }
    func respond(to sheet: NSWindow, with response: NSApplication.ModalResponse) {
      let dismissed = expectation(forNotification: NSWindow.didEndSheetNotification, object: window)
      window.endSheet(sheet, returnCode: response)
      wait(for: [dismissed], timeout: 2)
    }
    #if VPASTE_NATIVE_DEBUG
      XCTAssertEqual(window.title, "vPaste · Native panel (DEV)")
    #else
      XCTAssertEqual(window.title, "vPaste")
    #endif
    toolbar.onUpdate?(.restart)
    XCTAssertTrue(updateRequests.isEmpty)
    first.bridge.receive(event(77, 2, "restart"))
    first.bridge.receive(event(77, 1, "app-store"))
    first.bridge.receive(event(76, 10, "app-store"))
    toolbar.onUpdate?(.appStore)
    XCTAssertTrue(updateRequests.isEmpty)
    XCTAssertTrue(window.isVisible)
    toolbar.onUpdate?(.restart)
    let canceled = try XCTUnwrap(window.attachedSheet)
    toolbar.onUpdate?(.restart)
    XCTAssertTrue(window.attachedSheet === canceled)
    XCTAssertTrue(updateRequests.isEmpty)
    let cancel = try XCTUnwrap(descendants(of: try XCTUnwrap(canceled.contentView))
      .compactMap { $0 as? NSButton }.first { $0.title == "Cancel" })
    XCTAssertEqual(cancel.keyEquivalent, "\u{1b}")
    respond(to: canceled, with: .alertSecondButtonReturn)
    XCTAssertTrue(updateRequests.isEmpty)
    XCTAssertTrue(window.firstResponder is PanelList)

    toolbar.onUpdate?(.restart)
    let stale = try XCTUnwrap(window.attachedSheet)
    first.bridge.receive(event(77, 3, "restart"))
    respond(to: stale, with: .alertFirstButtonReturn)
    XCTAssertTrue(updateRequests.isEmpty)

    toolbar.onUpdate?(.restart)
    respond(to: try XCTUnwrap(window.attachedSheet), with: .alertFirstButtonReturn)
    XCTAssertEqual(updateRequests.count, 1)
    let restart = try XCTUnwrap(updateRequests.last)
    XCTAssertEqual(restart["revision"] as? UInt64, 3)
    XCTAssertEqual(restart["updateAction"] as? String, "restart")
    first.bridge.receive(["session": 77, "id": try XCTUnwrap(restart["id"]), "data": NSNull()])
    toolbar.onUpdate?(.restart)
    XCTAssertNil(window.attachedSheet)
    XCTAssertEqual(updateRequests.count, 1)

    first.bridge.receive(event(77, 4, nil))
    toolbar.onUpdate?(.restart)
    XCTAssertEqual(updateRequests.count, 1)
    let oldAction = toolbar.onUpdate
    first.dismiss(animated: false)
    first.bridge.receive(event(77, 5, "app-store"))
    oldAction?(.appStore)
    XCTAssertFalse(window.isVisible)
    XCTAssertEqual(updateRequests.count, 1)

    let (second, secondWindow, reopened) = try open(78, update: ",\"updateAction\":\"app-store\",\"updateRevision\":4")
    defer { second.dismiss(animated: false) }
    second.bridge.receive(event(77, 9, "restart"))
    reopened.onUpdate?(.restart)
    reopened.onUpdate?(.appStore)
    reopened.onUpdate?(.appStore)
    XCTAssertNil(secondWindow.attachedSheet)
    XCTAssertEqual(updateRequests.count, 2)
    XCTAssertEqual(updateRequests.last?["session"] as? UInt64, 78)
    XCTAssertEqual(updateRequests.last?["revision"] as? UInt64, 4)
    XCTAssertEqual(updateRequests.last?["updateAction"] as? String, "app-store")
    let storeRequest = try XCTUnwrap(updateRequests.last?["id"])
    second.bridge.receive(["session": 78, "id": storeRequest, "data": NSNull()])
    reopened.onUpdate?(.appStore)
    XCTAssertEqual(updateRequests.count, 3)
    XCTAssertEqual(updateRequests.last?["revision"] as? UInt64, 4)
  }

  func testUpdateControlInLegacyToolbarOccupiesOneSlotRightOfSettings() throws {
    let width: CGFloat = 560
    let toolbar = PanelLegacyToolbar(frame: NSRect(x: 0, y: 0, width: width, height: 48))
    let search = NSSearchField()
    try useLanguage("Chinese")
    toolbar.configure(scale: 1, search: search)
    toolbar.setHistoryUndoAvailable(true)
    toolbar.layoutSubtreeIfNeeded()
    let buttons = toolbar.subviews.compactMap { $0 as? PanelIconButton }
    let settings = try XCTUnwrap(buttons.first { $0.symbol == "gearshape" })
    let queue = try XCTUnwrap(buttons.first { $0.symbol == PanelToolbarIcon.queueSymbol(active: false) })
    let undo = try XCTUnwrap(buttons.first { $0.symbol == "arrow.uturn.backward" })
    let update = try XCTUnwrap(buttons.first { $0.symbol == PanelToolbarIcon.updateSymbol })
    let developer = try XCTUnwrap(toolbar.subviews.compactMap { $0 as? PanelDeveloperToolbar }.first)
    let originalQueue = queue.frame
    let originalSettings = settings.frame
    let originalUndo = undo.frame
    let originalDeveloper = developer.frame
    let originalSearchWidth = search.frame.width
    XCTAssertEqual(originalSettings.maxX, width - 28)
    XCTAssertEqual(originalQueue.maxX + 8, originalSettings.minX)
    XCTAssertEqual(originalUndo.maxX + 8, originalQueue.minX)
    XCTAssertEqual(originalDeveloper.maxX + 8, originalUndo.minX)
    XCTAssertTrue(update.isHidden)
    toolbar.setUpdateAction(.restart, enabled: true)
    toolbar.layoutSubtreeIfNeeded()
    XCTAssertFalse(update.isHidden)
    XCTAssertTrue(update.isEnabled)
    XCTAssertEqual(update.accessibilityLabel(), "更新并重启")
    XCTAssertEqual(update.toolTip, update.accessibilityLabel())
    XCTAssertEqual(update.frame, originalSettings)
    XCTAssertEqual(settings.frame, originalSettings.offsetBy(dx: -36, dy: 0))
    XCTAssertEqual(queue.frame, originalQueue.offsetBy(dx: -36, dy: 0))
    XCTAssertEqual(undo.frame, originalUndo.offsetBy(dx: -36, dy: 0))
    XCTAssertEqual(developer.frame, originalDeveloper.offsetBy(dx: -36, dy: 0))
    XCTAssertEqual(search.frame.width, originalSearchWidth - 36)
    XCTAssertNotNil(update.image)
    var actions = 0
    toolbar.onUpdate = { _ in actions += 1 }
    update.performClick(nil)
    toolbar.setUpdateAction(.appStore, enabled: false)
    XCTAssertEqual(update.accessibilityLabel(), "前往 App Store 更新")
    update.performClick(nil)
    XCTAssertEqual(actions, 1)
    toolbar.setUpdateAction(nil, enabled: true)
    toolbar.layoutSubtreeIfNeeded()
    XCTAssertTrue(update.isHidden)
    XCTAssertEqual(settings.frame, originalSettings)
    XCTAssertEqual(queue.frame, originalQueue)
    XCTAssertEqual(undo.frame, originalUndo)
    XCTAssertEqual(developer.frame, originalDeveloper)
    XCTAssertEqual(search.frame.width, originalSearchWidth)
  }

  @available(macOS 12.0, *)
  func testGlassToolbarLeavesItsEmptyNavigationAreaTransparent() throws {
    guard PanelToolbarMaterial.liquidGlass else { throw XCTSkip("The older toolbar retains its fallback background") }
    _ = NSApplication.shared
    let toolbar = PanelToolbar(frame: NSRect(x: 0, y: 0, width: 1920, height: 48))
    let window = NSWindow(contentRect: toolbar.frame, styleMask: .borderless, backing: .buffered, defer: false)
    window.isOpaque = false
    window.backgroundColor = .clear
    window.contentView = toolbar
    toolbar.configure(scale: 1, search: NSSearchField())
    // Reduce Transparency correctly paints an opaque fallback; pin the setting so the
    // result does not depend on the host (hosted macOS runners enable it).
    toolbar.displayOptions = PanelDisplayOptions(reducedTransparency: false, increasedContrast: false)
    defer { toolbar.releaseContent(); window.contentView = nil }
    toolbar.layoutSubtreeIfNeeded()
    let bitmap = try XCTUnwrap(toolbar.bitmapImageRepForCachingDisplay(in: toolbar.bounds))
    toolbar.cacheDisplay(in: toolbar.bounds, to: bitmap)
    let emptyArea = try XCTUnwrap(bitmap.colorAt(x: bitmap.pixelsWide / 2, y: bitmap.pixelsHigh / 2))
    XCTAssertEqual(emptyArea.alphaComponent, 0, accuracy: 0.01,
      "With only the fixed tabs, the empty navigation area must not paint a separate backplate")
  }

  @available(macOS 12.0, *)
  func testTabViewportFadesOnlyOverflowingEdgesAndRetainsItsInputArea() throws {
    let toolbar = PanelToolbar(frame: NSRect(x: 0, y: 0, width: 1240, height: 48))
    let window = NSWindow(contentRect: toolbar.frame, styleMask: .borderless, backing: .buffered, defer: false)
    window.contentView = toolbar
    toolbar.configure(scale: 1, search: NSSearchField())
    toolbar.setTabs((1...12).map {
      PanelTab(id: "\($0)", name: "📌 Long category \($0)", label: "Text", record: false)
    })
    defer { toolbar.releaseContent(); window.contentView = nil }
    toolbar.layoutSubtreeIfNeeded()
    let scroll = try XCTUnwrap(filterScroll(in: toolbar))
    let surface = try XCTUnwrap(scroll.documentView as? PanelTabDragSurface)
    let control = try XCTUnwrap(descendants(of: surface).compactMap { $0 as? PanelFilterControl }.first)
    XCTAssertFalse(scroll.contentView.clipsToBounds, "Hard clipping cuts the native glass shadow at the viewport")
    let mask = try XCTUnwrap(scroll.layer?.mask as? CAGradientLayer)
    XCTAssertEqual(mask.frame.width, scroll.bounds.width)
    XCTAssertGreaterThan(mask.frame.height, scroll.bounds.height, "Leave room for native shadows above and below")

    let tabScroll = try XCTUnwrap(scroll as? PanelTabScroll)
    XCTAssertFalse(tabScroll.fadesLeft)
    XCTAssertTrue(tabScroll.fadesRight)
    let clippedButton = control.buttons[2]
    let tabRect = control.convert(control.tabFrames[2], to: surface)
    scroll.contentView.scroll(to: NSPoint(x: tabRect.midX.rounded(), y: 0))
    scroll.reflectScrolledClipView(scroll.contentView)
    let viewport = scroll.documentVisibleRect
    XCTAssertGreaterThan(viewport.minX, tabRect.minX)
    XCTAssertLessThan(viewport.minX, tabRect.maxX)
    XCTAssertEqual(surface.visibleRect, viewport, "Drag targets and edge scrolling must use the logical viewport")
    XCTAssertFalse(control.buttons[0].visibleRect.isNull)
    XCTAssertEqual(control.buttons[0].visibleRect, .zero)
    XCTAssertTrue(control.buttons[0].visibleRect.isEmpty)
    XCTAssertEqual(clippedButton.visibleRect,
      clippedButton.bounds.intersection(clippedButton.convert(viewport, from: surface)))
    let outside = NSPoint(x: viewport.minX - 2, y: tabRect.midY)
    let inside = NSPoint(x: viewport.minX + 12, y: tabRect.midY)
    XCTAssertNil(surface.hitTest(surface.convert(outside, to: scroll.contentView)))
    let hit = surface.hitTest(surface.convert(inside, to: scroll.contentView))
    XCTAssertEqual(hit, clippedButton)
    XCTAssertTrue(tabScroll.fadesLeft)
    XCTAssertTrue(tabScroll.fadesRight)
    scroll.contentView.scroll(to: NSPoint(x: surface.bounds.width - viewport.width, y: 0))
    scroll.reflectScrolledClipView(scroll.contentView)
    XCTAssertTrue(tabScroll.fadesLeft)
    XCTAssertFalse(tabScroll.fadesRight)

    toolbar.setTabs([])
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
    toolbar.layoutSubtreeIfNeeded()
    XCTAssertFalse(tabScroll.fadesLeft)
    XCTAssertFalse(tabScroll.fadesRight)
    XCTAssertEqual(mask.colors as? [CGColor], Array(repeating: NSColor.white.cgColor, count: 4))

  }

  @available(macOS 12.0, *)
  func testCompatibilitySelectionUsesOneUnderlineAndSnapsAfterTabsAreRebuilt() {
    let state = PanelToolbarState(scale: 0.8, search: NSSearchField(), compatibilityMaterial: true)
    let control = PanelFilterControl(state: state)
    XCTAssertFalse(control.buttons[0].isBordered)
    XCTAssertNil(control.glassSelection)
    let underline = control.underline
    XCTAssertEqual(underline.frame.height, 3)
    XCTAssertEqual(underline.frame.maxY, control.bounds.maxY)
    XCTAssertEqual(underline.frame.minX, control.tabFrames[0].minX + 10)
    XCTAssertFalse(underline.isHidden)
    state.select(1)
    control.update()
    XCTAssertEqual(underline.frame.midX, control.tabFrames[1].midX)
    XCTAssertTrue(control.underline === underline)
    XCTAssertNil(control.tabDivider, "Without dynamic tabs, no trailing divider should appear")
    state.setTabs([PanelTab(id: "new", name: "New", label: "Text", record: false)])
    control.update()
    XCTAssertEqual(underline.frame.midX, control.tabFrames[1].midX)
    XCTAssertNil(underline.animation(forKey: PanelTabUnderline.motionKey))
    XCTAssertNotNil(control.tabDivider, "Dynamic tabs must show the 1x16 divider after Favorites")
    XCTAssertEqual(control.tabDivider?.frame.size, NSSize(width: 1, height: 16))
  }

  func testUnderlineFrontLeadsInBothDirectionsAndReduceMotionSnaps() throws {
    let a = CGRect(x: 12, y: 0, width: 48, height: 3)
    let b = CGRect(x: 126, y: 0, width: 72, height: 3)
    XCTAssertEqual(PanelTabUnderline.horizontalFrame(from: a, to: b, progress: 0), a)
    XCTAssertEqual(PanelTabUnderline.horizontalFrame(from: a, to: b, progress: 1), b)
    let forwards = PanelTabUnderline.horizontalFrame(from: a, to: b, progress: 0.66)
    XCTAssertEqual(forwards.maxX, b.maxX, accuracy: 0.01)
    XCTAssertLessThan(forwards.minX, b.minX)
    let backwards = PanelTabUnderline.horizontalFrame(from: b, to: a, progress: 0.66)
    XCTAssertEqual(backwards.minX, a.minX, accuracy: 0.01)
    XCTAssertGreaterThan(backwards.maxX, a.maxX)

    let host = NSView(frame: NSRect(x: 0, y: 0, width: 400, height: 48))
    host.wantsLayer = true
    let underline = PanelTabUnderline()
    host.layer?.addSublayer(underline)
    underline.place(under: a, in: host, scale: 1, animated: false)
    underline.place(under: b, in: host, scale: 1, animated: true, reducedMotion: false)
    let motion = try XCTUnwrap(underline.animation(forKey: PanelTabUnderline.motionKey))
    XCTAssertEqual(motion.duration, 0.32)
    let c = b.offsetBy(dx: 96, dy: 0)
    underline.place(under: c, in: host, scale: 1, animated: true, reducedMotion: false)
    XCTAssertEqual(underline.frame.midX, c.midX)
    XCTAssertEqual(underline.animation(forKey: PanelTabUnderline.motionKey)?.duration, 0.32)
    underline.place(under: a, in: host, scale: 1, animated: true, reducedMotion: true)
    XCTAssertEqual(underline.frame.midX, a.midX)
    XCTAssertNil(underline.animation(forKey: PanelTabUnderline.motionKey))
  }

  func testCompatibilityToolbarPaintsOnlyALightTintUntilTransparencyIsReduced() throws {
    _ = NSApplication.shared
    let toolbar = PanelToolbar(frame: NSRect(x: 0, y: 0, width: 900, height: 48))
    toolbar.usesLiquidGlass = false
    toolbar.displayOptions = PanelDisplayOptions(reducedTransparency: false, increasedContrast: false)
    let window = NSWindow(contentRect: toolbar.frame, styleMask: .borderless, backing: .buffered, defer: false)
    window.isOpaque = false
    window.backgroundColor = .clear
    window.contentView = toolbar
    func alpha(_ appearance: NSAppearance.Name) throws -> Double {
      window.appearance = NSAppearance(named: appearance)
      let bitmap = try XCTUnwrap(toolbar.bitmapImageRepForCachingDisplay(in: toolbar.bounds))
      toolbar.cacheDisplay(in: toolbar.bounds, to: bitmap)
      return try XCTUnwrap(bitmap.colorAt(x: bitmap.pixelsWide / 2, y: bitmap.pixelsHigh / 2)).alphaComponent
    }
    XCTAssertEqual(try alpha(.aqua), 0.08, accuracy: 0.01)
    XCTAssertEqual(try alpha(.darkAqua), 0.03, accuracy: 0.01)

    toolbar.displayOptions = PanelDisplayOptions(reducedTransparency: true, increasedContrast: false)
    XCTAssertEqual(try alpha(.aqua), 1, accuracy: 0.01)
    XCTAssertEqual(try alpha(.darkAqua), 1, accuracy: 0.01)
  }

  func testCompatibilityBackdropRoundsOnlyTopCorners() throws {
    let backdrop = PanelBackdrop(scale: 0.8, liquidGlass: false)
    let effect = try XCTUnwrap(backdrop.subviews.first as? NSVisualEffectView)
    let layer = try XCTUnwrap(effect.layer)
    XCTAssertTrue(layer.masksToBounds)
    XCTAssertEqual(layer.cornerRadius, 14.4, accuracy: 0.001)
    XCTAssertEqual(layer.maskedCorners, [.layerMinXMaxYCorner, .layerMaxXMaxYCorner])
  }

  func testWorkspaceDisplayChangeKeepsToolbarAndMaterialInPlace() throws {
    _ = NSApplication.shared
    var options = PanelDisplayOptions(reducedTransparency: false, increasedContrast: false)
    let backdrop = PanelBackdrop(scale: 1, liquidGlass: false, readDisplayOptions: { options })
    backdrop.frame = NSRect(x: 0, y: 0, width: 900, height: 300)
    let toolbar = PanelToolbar(frame: NSRect(x: 0, y: 252, width: 900, height: 48))
    let search = NSSearchField()
    toolbar.configure(scale: 1, search: search)
    backdrop.installToolbar(toolbar)
    let window = NSWindow(contentRect: backdrop.frame, styleMask: .borderless, backing: .buffered, defer: false)
    window.contentView = backdrop
    toolbar.beginSearch()
    backdrop.layoutSubtreeIfNeeded()
    XCTAssertTrue(window.makeFirstResponder(search))
    let responder = try XCTUnwrap(window.firstResponder)
    let material = try XCTUnwrap(backdrop.subviews.first)
    let toolbarContent = try XCTUnwrap(toolbar.subviews.first)
    let workspace = NSWorkspace.shared
    options = PanelDisplayOptions(reducedTransparency: true, increasedContrast: true)
    NotificationCenter.default.post(name: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification,
      object: workspace)
    XCTAssertFalse(backdrop.contentView.isOpaque)
    workspace.notificationCenter.post(name: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification,
      object: workspace)
    XCTAssertTrue(backdrop.contentView.isOpaque)
    XCTAssertTrue(toolbar.displayOptions.reducedTransparency)
    XCTAssertTrue(window.firstResponder === responder)
    XCTAssertTrue(backdrop.subviews.first === material)
    XCTAssertTrue(toolbar.subviews.first === toolbarContent)
    options = PanelDisplayOptions(reducedTransparency: false, increasedContrast: false)
    workspace.notificationCenter.post(name: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification,
      object: workspace)
    XCTAssertFalse(backdrop.contentView.isOpaque)
    XCTAssertFalse(toolbar.displayOptions.reducedTransparency)
    XCTAssertTrue(window.firstResponder === responder)
  }

  func testBackdropReadsNavigationFirstAndIncludesNewHistoryAccessibilityChildren() {
    let backdrop = PanelBackdrop(scale: 1)
    let history = NSButton(title: "History", target: nil, action: nil)
    let navigation = NSButton(title: "Navigation", target: nil, action: nil)
    backdrop.contentView.addSubview(history)
    backdrop.addSubview(navigation)
    let labels = {
      (backdrop.accessibilityChildren() ?? []).compactMap { ($0 as? NSAccessibilityProtocol)?.accessibilityLabel() }
    }
    XCTAssertEqual(labels().first, "Navigation")
    XCTAssertTrue(labels().contains("History"))
    let added = NSButton(title: "New history", target: nil, action: nil)
    backdrop.contentView.addSubview(added)
    XCTAssertTrue(labels().contains("New history"),
      "The ordering must not cache a snapshot of history or queue accessibility elements")
  }

  func testQueueSymbolFallbackPairAndToolbarPointSize() {
    for usesList in [false, true] {
      for active in [false, true] {
        let symbol = PanelToolbarIcon.queueSymbol(active: active, usesList: usesList)
        XCTAssertEqual(symbol, (usesList ? "list.clipboard" : "doc.on.clipboard") + (active ? ".fill" : ""))
        if !usesList || PanelToolbarIcon.hasListClipboard {
          XCTAssertNotNil(PanelToolbarIcon.image(symbol, scale: 1))
        }
      }
    }
    for scale: CGFloat in [0.8, 0.9, 1] {
      XCTAssertEqual(PanelToolbarIcon.pointSize(scale), 14 * scale)
    }
  }

  func testAppKitToolbarButtonOnlyPaintsTheActiveAndHighContrastSurfaces() throws {
    _ = NSApplication.shared
    let button = PanelIconButton(symbol: "gearshape", label: "Settings")
    button.increasedContrast = false
    button.frame = NSRect(x: 0, y: 0, width: 28, height: 28)
    let window = NSWindow(contentRect: button.bounds, styleMask: .borderless, backing: .buffered, defer: false)
    window.appearance = NSAppearance(named: .aqua)
    window.isOpaque = false
    window.backgroundColor = .clear
    window.contentView = button
    func alpha(at fraction: CGFloat) throws -> CGFloat {
      let bitmap = try XCTUnwrap(button.bitmapImageRepForCachingDisplay(in: button.bounds))
      button.cacheDisplay(in: button.bounds, to: bitmap)
      return try XCTUnwrap(bitmap.colorAt(x: bitmap.pixelsWide / 2,
        y: Int(CGFloat(bitmap.pixelsHigh) * fraction))).alphaComponent
    }
    XCTAssertEqual(try alpha(at: 0.1), 0, accuracy: 0.01)
    button.active = true
    XCTAssertEqual(try alpha(at: 0.1), 0.16, accuracy: 0.02)
    button.active = false
    button.increasedContrast = true
    XCTAssertGreaterThan(try alpha(at: 0.035), 0.3)
    button.increasedContrast = false
    let pointer = try XCTUnwrap(NSEvent.mouseEvent(with: .mouseMoved, location: .zero, modifierFlags: [],
      timestamp: 0, windowNumber: window.windowNumber, context: nil, eventNumber: 1,
      clickCount: 0, pressure: 0))
    button.mouseEntered(with: pointer)
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.22))
    XCTAssertEqual(try alpha(at: 0.1), 0.06, accuracy: 0.02)
    button.mouseExited(with: pointer)
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.22))
    XCTAssertEqual(try alpha(at: 0.1), 0, accuracy: 0.01)
  }

  func testLegacyQueueButtonExposesDifferentOpenAndClosedClipboardSymbols() throws {
    _ = NSApplication.shared
    let toolbar = PanelLegacyToolbar(frame: NSRect(x: 0, y: 0, width: 900, height: 48))
    toolbar.configure(scale: 1, search: NSSearchField(), developerTools: false)
    toolbar.layoutSubtreeIfNeeded()
    defer { toolbar.releaseContent() }
    let queue = try XCTUnwrap(descendants(of: toolbar).compactMap { $0 as? PanelIconButton }
      .first { $0.toolTip == "Open paste queue" })
    let off = try XCTUnwrap(queue.image?.accessibilityDescription)
    XCTAssertTrue(["list.clipboard", "doc.on.clipboard"].contains(off))
    toolbar.setQueueActive(true)
    XCTAssertEqual(queue.image?.accessibilityDescription, off + ".fill")
    XCTAssertEqual(queue.accessibilityLabel(), "Close paste queue")
    XCTAssertEqual(queue.frame.size, NSSize(width: 28, height: 28))
    toolbar.setQueueActive(false)
    XCTAssertEqual(queue.image?.accessibilityDescription, off)
  }

  func testAppKitSearchKeepsOneIconAndAlignsWithSettingsAtEachScale() throws {
    _ = NSApplication.shared
    for scale: CGFloat in [0.8, 0.9, 1] {
      let toolbar = PanelLegacyToolbar(frame: NSRect(x: 0, y: 0, width: 1000, height: 48 * scale))
      let search = PanelSearchField()
      toolbar.configure(scale: scale, search: search, developerTools: false)
      toolbar.layoutSubtreeIfNeeded()
      let buttons = descendants(of: toolbar).compactMap { $0 as? PanelIconButton }
      let shortcut = try XCTUnwrap(buttons.first { $0.toolTip?.hasPrefix("Search") == true })
      let settings = try XCTUnwrap(buttons.first { $0.toolTip == "Settings" })
      XCTAssertEqual(shortcut.toolTip, "Search (⌘F)")
      XCTAssertEqual(shortcut.accessibilityLabel(), shortcut.toolTip)
      XCTAssertEqual(shortcut.frame.width, 28 * scale, accuracy: 0.01)
      XCTAssertTrue(search.isHiddenOrHasHiddenAncestor)
      toolbar.beginSearch()
      XCTAssertTrue(shortcut.isHidden)
      XCTAssertFalse(search.isHiddenOrHasHiddenAncestor)
      XCTAssertEqual(search.controlSize, .regular)
      XCTAssertFalse(search.isBezeled)
      XCTAssertFalse(search.drawsBackground)
      XCTAssertEqual(search.focusRingType, .none)
      XCTAssertEqual(search.bounds.height, 30 * scale, accuracy: 0.01)
      XCTAssertEqual(search.convert(search.bounds, to: toolbar).midY, settings.frame.midY, accuracy: 0.5)
      let cell = try XCTUnwrap(search.cell as? NSSearchFieldCell)
      XCTAssertEqual(cell.searchTextRect(forBounds: search.bounds).midY, search.bounds.midY, accuracy: 0.5)
      XCTAssertGreaterThan(cell.searchButtonRect(forBounds: search.bounds).width, 0)
      search.stringValue = "fixture"
      XCTAssertGreaterThan(cell.cancelButtonRect(forBounds: search.bounds).width, 0)
      toolbar.endEmptySearch()
      XCTAssertFalse(search.isHiddenOrHasHiddenAncestor)
      search.stringValue = ""
      toolbar.endEmptySearch()
      XCTAssertFalse(shortcut.isHidden)
      XCTAssertTrue(search.isHiddenOrHasHiddenAncestor)
    }
  }

  func testAppKitSearchRestoresTheShortcutAfterCollapseAndIgnoresAStaleCompletion() throws {
    try XCTSkipIf(NSWorkspace.shared.accessibilityDisplayShouldReduceMotion)
    _ = NSApplication.shared
    let toolbar = PanelLegacyToolbar(frame: NSRect(x: 0, y: 0, width: 1000, height: 48))
    let window = NSWindow(contentRect: toolbar.frame, styleMask: .borderless, backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    window.contentView = toolbar
    toolbar.configure(scale: 1, search: PanelSearchField(), developerTools: false)
    window.orderFrontRegardless()
    defer { toolbar.releaseContent(); window.close() }
    let shortcut = try XCTUnwrap(toolbar.subviews.compactMap { $0 as? PanelIconButton }
      .first { $0.symbol == "magnifyingglass" })
    toolbar.beginSearch()
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
    XCTAssertTrue(shortcut.isHidden)
    toolbar.endEmptySearch()
    XCTAssertTrue(shortcut.isHidden)
    toolbar.beginSearch()
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
    XCTAssertTrue(shortcut.isHidden)
    toolbar.endEmptySearch()
    XCTAssertTrue(shortcut.isHidden)
    runMainLoop(atLeast: 0.3) { !shortcut.isHidden }
    XCTAssertFalse(shortcut.isHidden)
  }

  func testLegacyFilterWidthsUseWebViewFontAndPaddingAtEveryPanelSize() {
    for scale: CGFloat in [0.8, 0.9, 1] {
      let font = PanelToolbarTypography.tabFont(scale: scale, selected: false)
      let all = PanelFilterChoice(title: "All", emoji: "", symbol: "square.grid.3x3.fill")
      let allText = (all.title as NSString).size(withAttributes: [.font: font]).width
      XCTAssertEqual(all.width(scale: scale), max(58 * scale, allText + 42 * scale), accuracy: 0.01)
      let favorite = PanelFilterChoice(title: "Favorites", emoji: "", symbol: "star")
      let text = (favorite.title as NSString).size(withAttributes: [.font: font]).width
      // Fixed tabs: 17px icon + 5px gap + symmetric 10px left / 10px right padding.
      XCTAssertEqual(favorite.width(scale: scale), max(58 * scale, text + 42 * scale), accuracy: 0.01)
      let image = PanelFilterChoice(title: "图片", emoji: "🖼️", symbol: "")
      let label = ("🖼️ 图片" as NSString).size(withAttributes: [.font: font]).width
      XCTAssertEqual(image.width(scale: scale), max(58 * scale, label + 20 * scale), accuracy: 0.01)
    }
  }

  @available(macOS 12.0, *)
  func testNativeHoverDoesNotSelectOrRequestHistory() throws {
    let state = PanelToolbarState(scale: 1, search: NSSearchField())
    let control = PanelFilterControl(state: state)
    defer { control.releaseContent(); state.close() }
    var calls: [Int] = []
    state.onFilter = { calls.append($0) }
    let event = try XCTUnwrap(NSEvent.mouseEvent(with: .mouseMoved, location: .zero,
      modifierFlags: [], timestamp: 0, windowNumber: 0, context: nil,
      eventNumber: 0, clickCount: 0, pressure: 0))
    let target = control.buttons[1]
    target.mouseEntered(with: event)
    target.mouseMoved(with: event)
    target.mouseExited(with: event)
    XCTAssertEqual(state.selected, 0)
    XCTAssertEqual(selectedIndices(in: control), [0])
    XCTAssertTrue(calls.isEmpty)
  }

  @available(macOS 12.0, *)
  func testNativeSelectionAndDynamicRefreshUseOneIdentityAndCallback() {
    let state = PanelToolbarState(scale: 1, search: NSSearchField())
    let a = PanelTab(id: "a", name: "🧪 A very long filter 标签", label: "a-query", record: false)
    let b = PanelTab(id: "record:2", name: "📌 收藏项目", label: "b-query", record: true)
    state.setTabs([a, b])
    let control = PanelFilterControl(state: state)
    defer { control.releaseContent(); state.close() }
    var calls: [Int] = []
    state.onFilter = { calls.append($0) }
    sendFilterAction(3, in: control)
    XCTAssertEqual(state.selected, 3)
    XCTAssertEqual(calls, [3])
    XCTAssertEqual(selectedIndices(in: control), [3])
    sendFilterAction(3, in: control)
    XCTAssertEqual(selectedIndices(in: control), [3], "Clicking the selected toggle must not deselect it")
    XCTAssertEqual(calls, [3, 3])
    let stale = control.buttons[3]
    state.setTabs([b, a]); control.update()
    assertReleased(stale)
    XCTAssertEqual(selectedIndices(in: control), [2])
    XCTAssertEqual(tabTitles(in: control)[2], b.name)
    XCTAssertEqual(state.choices[state.selected].id, b.id)
    state.select(1); control.update()
    XCTAssertEqual(selectedIndices(in: control), [1])
    XCTAssertEqual(calls, [3, 3], "Shortcut-driven state restoration must not issue a second query")
    state.select(2); state.setTabs([a]); control.update()
    XCTAssertEqual(control.tabFrames.count, 3)
    XCTAssertEqual(selectedIndices(in: control), [0], "Removing the selected tag falls back to All")
  }

  @available(macOS 12.0, *)
  func testNativeLockDragAndCloseBlockActionsAndReleaseCallbacks() {
    let state = PanelToolbarState(scale: 1, search: NSSearchField())
    state.setTabs([PanelTab(id: "custom", name: "📝 中文", label: "filter", record: false)])
    let control = PanelFilterControl(state: state)
    var actions = 0
    var cancelled = 0
    state.onFilter = { _ in actions += 1 }
    state.onAddTab = { actions += 1 }
    state.onTabContextMenu = { _, _ in actions += 1 }
    state.cancelTabDrag = { _ in cancelled += 1 }
    state.setNavigationLocked(true); control.update()
    XCTAssertTrue(control.buttons.allSatisfy { !$0.isEnabled })
    sendFilterAction(1, in: control)
    state.addTab(); state.contextMenu(id: "custom", at: .zero)
    XCTAssertEqual(selectedIndices(in: control), [0])
    XCTAssertEqual(actions, 0)
    XCTAssertEqual(cancelled, 1)
    state.setNavigationLocked(false); control.update()
    XCTAssertTrue(control.buttons.allSatisfy(\.isEnabled))
    state.dragging("custom")
    sendFilterAction(1, in: control)
    XCTAssertEqual(selectedIndices(in: control), [0])
    XCTAssertEqual(actions, 0)
    state.cancelInteraction()
    XCTAssertEqual(state.draggingTabID, "")
    let released = control.buttons
    state.releaseTabDrag = { control.releaseContent() }
    state.close()
    XCTAssertTrue(control.tabFrames.isEmpty)
    released.forEach { assertReleased($0) }
    state.choose(1); state.addTab()
    XCTAssertEqual(actions, 0)
  }

  @available(macOS 12.0, *)
  func testNativeTabBoundsDriveHitTestingDragAndScrollAtEveryScale() throws {
    for scale: CGFloat in [0.8, 0.9, 1] {
      let state = PanelToolbarState(scale: scale, search: NSSearchField())
      state.setTabs([
        PanelTab(id: "a", name: "🧪 Long 中文 filter that uses native sizing", label: "Text", record: false),
        PanelTab(id: "record:2", name: "📌 Home", label: "record", record: true),
      ])
      let control = PanelFilterControl(state: state)
      let surface = PanelTabDragSurface()
      surface.frame = NSRect(x: 0, y: 0, width: control.frame.width + 4 * scale, height: 48 * scale)
      surface.addSubview(control)
      surface.tabViews = { [weak control] in control?.draggableTabs ?? [] }
      control.setFrameOrigin(NSPoint(x: 2 * scale, y: (surface.bounds.height - control.frame.height) / 2))
      let scroll = PanelScroll(frame: NSRect(x: 0, y: 0, width: 240 * scale, height: 48 * scale))
      scroll.documentView = surface
      let window = NSWindow(contentRect: scroll.frame, styleMask: .borderless, backing: .buffered, defer: false)
      window.contentView = scroll
      defer { control.releaseContent(); surface.releaseContent(); state.close(); window.contentView = nil }
      control.layoutSubtreeIfNeeded()
      let frames = control.tabFrames
      XCTAssertEqual(frames.count, state.choices.count)
      let children = try XCTUnwrap(control.accessibilityChildren())
      XCTAssertEqual(children.count, frames.count)
      for index in frames.indices {
        let point = control.convert(NSPoint(x: frames[index].midX, y: frames[index].midY), to: surface)
        let hit = control.hitTest(point)
        let target = control.buttons[index]
        XCTAssertTrue(hit === target || hit?.isDescendant(of: target) == true)
        let radio = try XCTUnwrap(children[index] as? NSAccessibilityProtocol)
        let frame = window.convertToScreen(control.convert(frames[index], to: nil))
        XCTAssertEqual(radio.accessibilityFrame().midX, frame.midX, accuracy: 1.5)
        // AppKit can extend a button's accessibility frame by one point per side.
        XCTAssertEqual(radio.accessibilityFrame().width, frame.width, accuracy: 2.1)
        XCTAssertTrue(control.bounds.contains(frames[index]))
      }
      let dragFrames = surface.tabFrames
      XCTAssertEqual(dragFrames.map(\.id), ["a", "record:2"])
      for (dragged, frame) in zip(dragFrames, frames.dropFirst(2)) {
        let expected = control.convert(frame, to: surface)
        XCTAssertEqual(dragged.frame.minX, expected.minX, accuracy: 0.01)
        XCTAssertEqual(dragged.frame.minY, expected.minY, accuracy: 0.01)
        XCTAssertEqual(dragged.frame.width, expected.width, accuracy: 0.01)
        XCTAssertEqual(dragged.frame.height, expected.height, accuracy: 0.01)
      }
      XCTAssertGreaterThan(frames[2].width, frames[0].width, "Native sizing must accommodate the long label")
      state.select(3); control.update(); control.revealSelection()
      let selected = control.convert(control.tabFrames[3], to: surface)
      XCTAssertTrue(scroll.documentVisibleRect.insetBy(dx: -1, dy: -1).contains(selected))
    }
  }

  @available(macOS 12.0, *)
  func testNativeContextClicksKeepSelectionAndUseTheCurrentTabIdentity() throws {
    let state = PanelToolbarState(scale: 1, search: NSSearchField())
    let a = PanelTab(id: "a", name: "📝 Text", label: "text", record: false)
    let b = PanelTab(id: "record:9", name: "Home", label: "record", record: true)
    state.setTabs([a, b])
    let control = PanelFilterControl(state: state)
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1000, height: 48),
      styleMask: .borderless, backing: .buffered, defer: false)
    window.contentView?.addSubview(control)
    defer { control.releaseContent(); state.close(); control.removeFromSuperview() }
    var requests: [String] = []
    var queries = 0
    state.onTabContextMenu = { id, _ in requests.append(id) }
    state.onFilter = { _ in queries += 1 }
    func contextClick(_ index: Int, controlClick: Bool = false) throws {
      let rect = control.tabFrames[index]
      let point = control.convert(NSPoint(x: rect.midX, y: rect.midY), to: nil)
      let event = try XCTUnwrap(NSEvent.mouseEvent(with: controlClick ? .leftMouseDown : .rightMouseDown,
        location: point, modifierFlags: controlClick ? .control : [], timestamp: 0,
        windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
      let target = control.buttons[index]
      if controlClick { target.mouseDown(with: event) }
      else { target.rightMouseDown(with: event) }
    }
    try contextClick(0)
    try contextClick(3)
    try contextClick(2, controlClick: true)
    state.setTabs([b, a]); control.update()
    try contextClick(2, controlClick: true)
    XCTAssertEqual(requests, [b.id, a.id, b.id])
    XCTAssertEqual(selectedIndices(in: control), [0])
    XCTAssertEqual(queries, 0)
    state.setNavigationLocked(true); control.update()
    try contextClick(2)
    XCTAssertEqual(requests.count, 3)
  }

  @available(macOS 12.0, *)
  func testTabViewportFitsNativeTabsUntilTheAddButtonReachesItsLimit() throws {
    _ = NSApplication.shared
    for scale: CGFloat in [0.8, 0.9, 1] {
      for language in ["English", "Chinese"] {
        try useLanguage(language)
        let toolbar = PanelToolbar(frame: NSRect(x: 0, y: 0, width: 1920, height: 48 * scale))
        let window = NSWindow(contentRect: toolbar.frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.contentView = toolbar
        toolbar.configure(scale: scale, search: NSSearchField())
        defer { toolbar.releaseContent(); window.contentView = nil }
        func settle(searchTransition: Bool = false) {
          toolbar.layoutSubtreeIfNeeded()
          RunLoop.main.run(until: Date(timeIntervalSinceNow: searchTransition ? 0.45 : 0.02))
          toolbar.layoutSubtreeIfNeeded()
          // SwiftUI applies the measured tab width on a later main-queue turn. Wait until
          // the toolbar's layout stays unchanged for several turns before asserting it.
          var previous: [NSRect] = []
          var stableTurns = 0
          runMainLoop {
            toolbar.layoutSubtreeIfNeeded()
            let frames = descendants(of: toolbar).map { $0.frame }
            stableTurns = frames == previous ? stableTurns + 1 : 0
            previous = frames
            return stableTurns >= 5
          }
        }
        settle()
        let scroll = try XCTUnwrap(filterScroll(in: toolbar))
        let control = try XCTUnwrap(descendants(of: toolbar).compactMap { $0 as? PanelFilterControl }.first)
        let developer = try XCTUnwrap(descendants(of: toolbar).compactMap { $0 as? PanelDeveloperToolbar }.first)
        func naturalWidth() -> CGFloat { control.frame.width + 4 * scale }
        func limit() -> CGFloat {
          developer.convert(developer.bounds, to: toolbar).minX
            - scroll.convert(scroll.bounds, to: toolbar).minX - 54 * scale
        }
        // limit() subtracts two SwiftUI frames that are each snapped to the device pixel
        // grid, so it can differ from the laid-out width by one device pixel (1 pt at 1x).
        let limitAccuracy = max(0.5, 1 / window.backingScaleFactor) + 1e-9
        XCTAssertEqual(scroll.frame.width, naturalWidth(), accuracy: 0.5,
          "With few tabs, Add must follow the actual native tab extent")
        let fixedWidth = scroll.frame.width
        toolbar.setTabs([PanelTab(id: "a", name: "📝 Text", label: "Text", record: false)])
        settle()
        XCTAssertGreaterThan(scroll.frame.width, fixedWidth)
        XCTAssertEqual(scroll.frame.width, naturalWidth(), accuracy: 0.5)
        let shortWidth = scroll.frame.width
        toolbar.setTabs([PanelTab(id: "a", name: "📝 很长的标签 A much longer category", label: "Text", record: false)])
        settle()
        XCTAssertGreaterThan(scroll.frame.width, shortWidth, "Renaming must move Add using native fitting size")
        XCTAssertEqual(scroll.frame.width, naturalWidth(), accuracy: 0.5)
        toolbar.setTabs((0..<24).map {
          PanelTab(id: "overflow-\($0)", name: "📌 标签 Overflow \($0)", label: "Text", record: false)
        })
        toolbar.setSelection(25)
        settle()
        XCTAssertEqual(scroll.frame.width, limit(), accuracy: limitAccuracy,
          "Overflow must stop Add at its existing right limit (scale \(scale), \(language), backing \(window.backingScaleFactor)x)")
        XCTAssertGreaterThan(naturalWidth(), scroll.frame.width)
        toolbar.beginSearch()
        settle(searchTransition: true)
        XCTAssertEqual(scroll.frame.width, limit(), accuracy: limitAccuracy,
          "Search must preserve the right limit (scale \(scale), \(language), backing \(window.backingScaleFactor)x)")
        let selected = control.convert(try XCTUnwrap(control.tabFrames.last), to: scroll.documentView)
        XCTAssertTrue(scroll.documentVisibleRect.insetBy(dx: -1, dy: -1).contains(selected))
        toolbar.endEmptySearch()
        toolbar.setTabs([])
        settle(searchTransition: true)
        XCTAssertEqual(scroll.frame.width, fixedWidth, accuracy: 0.5, "Removing tabs must return Add to the last fixed tab")
        XCTAssertEqual(scroll.documentVisibleRect.minX, 0, accuracy: 0.5, "Shrinking must clear the old overflow offset")
      }
    }
  }

  @available(macOS 12.0, *)
  func testSearchResizeKeepsTheLastNativeTabVisible() throws {
    for scale: CGFloat in [0.8, 0.9, 1] {
      let state = PanelToolbarState(scale: scale, search: NSSearchField())
      state.setTabs((0..<22).map {
        PanelTab(id: "overflow-\($0)", name: "🧪 Overflow \($0) 中文", label: "Text", record: false)
      })
      state.select(state.choices.count - 1)
      let host = PanelToolbarHostingView(rootView: PanelToolbarView(state: state, tools: state.developer))
      host.frame = NSRect(x: 0, y: 0, width: 1920, height: 48 * scale)
      let window = NSWindow(contentRect: host.frame, styleMask: .borderless, backing: .buffered, defer: false)
      window.contentView = host
      defer { state.close(); window.contentView = nil }
      host.layoutSubtreeIfNeeded()
      let scroll = try XCTUnwrap(filterScroll(in: host))
      state.beginSearch()
      host.layoutSubtreeIfNeeded()
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.45))
      let control = try XCTUnwrap(descendants(of: host).compactMap { $0 as? PanelFilterControl }.first)
      control.requestReveal()
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
      let selected = control.convert(try XCTUnwrap(control.tabFrames.last), to: scroll.documentView)
      XCTAssertTrue(scroll.documentVisibleRect.insetBy(dx: -1, dy: -1).contains(selected),
        "Search at scale \(scale): selected \(selected), viewport \(scroll.documentVisibleRect)")
    }
  }

  @available(macOS 12.0, *)
  private func selectedIndices(in control: PanelFilterControl) -> [Int] {
    control.buttons.indices.filter { control.buttons[$0].state == .on }
  }

  @available(macOS 12.0, *)
  private func tabTitles(in control: PanelFilterControl) -> [String] {
    control.buttons.map(\.title)
  }

  @available(macOS 12.0, *)
  private func sendFilterAction(_ index: Int, in control: PanelFilterControl) {
    let button = control.buttons[index]
    button.state = button.state == .on ? .off : .on
    if let action = button.action { button.sendAction(action, to: button.target) }
  }

  @available(macOS 12.0, *)
  private func assertReleased(_ target: PanelFilterButton, file: StaticString = #filePath, line: UInt = #line) {
    XCTAssertFalse(target.isEnabled, file: file, line: line)
    XCTAssertNil(target.target, file: file, line: line)
    XCTAssertNil(target.action, file: file, line: line)
    XCTAssertNil(target.onContextMenu, file: file, line: line)
  }

  private func filterScroll(in view: NSView) -> PanelScroll? {
    if let scroll = view as? PanelScroll { return scroll }
    return view.subviews.lazy.compactMap { self.filterScroll(in: $0) }.first
  }

  @available(macOS 12.0, *)
  func testOptionHintsReplaceFixedTabIconsInPlaceForBothSwiftUIMaterials() throws {
    // compatibilityMaterial false is the macOS 26 Liquid Glass strip when the SDK and OS
    // provide it, and the macOS 12–15 strip otherwise; true forces the 12–15 strip.
    for compatibility in [false, true] {
      let state = PanelToolbarState(scale: 1, search: NSSearchField(), compatibilityMaterial: compatibility)
      state.setTabs([PanelTab(id: "a", name: "📝 Text", label: "Text", record: false)])
      let control = PanelFilterControl(state: state)
      defer { control.releaseContent(); state.close() }
      let frames = control.tabFrames
      let labels = control.buttons.map { $0.cell?.accessibilityLabel() }
      XCTAssertEqual(control.buttons.map(\.shortcutHint), [nil, nil, nil])

      state.shortcutHintsVisible = true
      control.update()
      XCTAssertEqual(control.buttons.map(\.shortcutHint), ["A", "F", nil], "glass=\(state.liquidGlass)")
      XCTAssertEqual(control.tabFrames, frames, "Hints must not change tab geometry")
      XCTAssertEqual(control.buttons.map { $0.cell?.accessibilityLabel() }, labels)
      XCTAssertEqual(control.buttons.map(\.title), ["All", "Favorites", "📝 Text"])

      var chosen: [Int] = []
      state.onFilter = { chosen.append($0) }
      sendFilterAction(1, in: control)
      XCTAssertEqual(chosen, [1], "Hints must not block clicks")
      control.update()
      XCTAssertEqual(control.buttons[1].shortcutHint, "F", "Selected tab keeps its hint")

      // Rebuilding the tabs keeps the current hint state on the new buttons.
      state.setTabs([PanelTab(id: "b", name: "Code", label: "Code", record: false)])
      control.update()
      XCTAssertEqual(control.buttons.map(\.shortcutHint), ["A", "F", nil])

      state.shortcutHintsVisible = false
      control.update()
      XCTAssertEqual(control.buttons.map(\.shortcutHint), [nil, nil, nil])
      state.setTabs([])
      control.update()
      XCTAssertEqual(control.buttons.map(\.shortcutHint), [nil, nil])
    }
  }

  func testLegacyToolbarOptionHintsReplaceOnlyFixedIconsAndSurviveTabRebuilds() throws {
    _ = NSApplication.shared
    let toolbar = PanelLegacyToolbar(frame: NSRect(x: 0, y: 0, width: 1000, height: 48))
    toolbar.configure(scale: 1, search: NSSearchField(), developerTools: false)
    defer { toolbar.releaseContent() }
    toolbar.setTabs([PanelTab(id: "a", name: "📝 Text", label: "Text", record: false)])
    toolbar.layoutSubtreeIfNeeded()
    func tabs() -> [PanelTabButton] {
      descendants(of: toolbar).compactMap { $0 as? PanelTabButton }.sorted { $0.tag < $1.tag }
    }
    let frames = tabs().map { toolbar.convert($0.bounds, from: $0) }
    let labels = tabs().map { $0.accessibilityLabel() }
    XCTAssertEqual(tabs().map(\.shortcutHint), [nil, nil, nil])

    toolbar.setShortcutHintsVisible(true)
    toolbar.layoutSubtreeIfNeeded()
    XCTAssertEqual(tabs().map(\.shortcutHint), ["A", "F", nil])
    XCTAssertEqual(tabs().map { toolbar.convert($0.bounds, from: $0) }, frames)
    XCTAssertEqual(tabs().map { $0.accessibilityLabel() }, labels)

    toolbar.setTabs([PanelTab(id: "b", name: "Code", label: "Code", record: false)])
    XCTAssertEqual(tabs().map(\.shortcutHint), ["A", "F", nil])
    toolbar.setShortcutHintsVisible(false)
    XCTAssertEqual(tabs().map(\.shortcutHint), [nil, nil, nil])
  }

  func testOptionHintPaintsOnlyTheIconSlotWithoutTheSelectionAccent() throws {
    for dark in [false, true] {
      let appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
      let button = PanelTabButton(frame: .zero)
      button.appearance = appearance
      button.title = "Favorites"
      button.symbol = "star"
      button.selected = true
      button.frame = NSRect(x: 0, y: 0, width: button.preferredWidth, height: 48)
      let plain = try pixels(of: button)
      button.showsShortcutHint = true
      let hinted = try pixels(of: button)
      var changed: [Int] = []
      for x in 0..<plain.width {
        for y in 0..<plain.height where plain.color(x, y) != hinted.color(x, y) {
          changed.append(x)
          break
        }
      }
      let first = try XCTUnwrap(changed.first, "The hint must be visible")
      let last = try XCTUnwrap(changed.last)
      // Only the 16 pt badge over the 12.5 pt icon slot changes; the label is untouched.
      XCTAssertLessThanOrEqual(last - first + 1, 17)
      let accent = try XCTUnwrap(PanelStyle.accent(button).usingColorSpace(.deviceRGB))
      let accented = (first...last).flatMap { x in (0..<hinted.height).map { (x, $0) } }.filter {
        let c = hinted.color($0.0, $0.1)
        return c.a > 0 && abs(c.r - Int(accent.redComponent * 255))
          + abs(c.g - Int(accent.greenComponent * 255)) + abs(c.b - Int(accent.blueComponent * 255)) < 90
      }
      XCTAssertTrue(accented.isEmpty, "Hint uses the selection accent (dark=\(dark)): \(accented.prefix(3))")
      for increased in [false, true] {
        let colors = PanelFilterChoice.shortcutHintColors(dark: dark, increasedContrast: increased)
        XCTAssertGreaterThan(colors.text.alphaComponent, increased ? 0.9 : 0.6)
      }
    }
  }

  private struct Pixels {
    let rep: NSBitmapImageRep
    var width: Int { rep.pixelsWide }
    var height: Int { rep.pixelsHigh }
    func color(_ x: Int, _ y: Int) -> (r: Int, g: Int, b: Int, a: Int) {
      var p = [Int](repeating: 0, count: 4)
      rep.getPixel(&p, atX: x, y: y)
      return (p[0], p[1], p[2], p[3])
    }
  }

  private func pixels(of view: NSView) throws -> Pixels {
    let rep = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil,
      pixelsWide: Int(view.bounds.width), pixelsHigh: Int(view.bounds.height), bitsPerSample: 8,
      samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
      bytesPerRow: 0, bitsPerPixel: 0))
    rep.size = view.bounds.size
    view.cacheDisplay(in: view.bounds, to: rep)
    return Pixels(rep: rep)
  }

  func testCJKFallbackUsesTheWebViewBaseWeight() {
    // PingFang ignores the CT variation axis, so the base weight decides the
    // CJK face: 590 must not fall back to PingFang Semibold.
    XCTAssertEqual(PanelToolbarTypography.baseWeight(for: 450), .regular)
    XCTAssertEqual(PanelToolbarTypography.baseWeight(for: 590), .medium)
    XCTAssertEqual(PanelToolbarTypography.baseWeight(for: 740), .bold)
  }

  func testLegacyToolbarFontsKeepWebViewPointSizesAndVariableWeights() throws {
    for scale: CGFloat in [0.8, 0.9, 1] {
      for selected in [false, true] {
        let font = PanelToolbarTypography.tabFont(scale: scale, selected: selected)
        XCTAssertEqual(font.pointSize, 14.5 * scale, accuracy: 0.001)
        let variation = try XCTUnwrap(CTFontCopyVariation(font as CTFont) as? [NSNumber: NSNumber])
        XCTAssertEqual(variation[NSNumber(value: 0x77676874)]?.doubleValue, selected ? 740 : 590)
      }
      XCTAssertEqual(PanelToolbarTypography.lineHeight * scale, 18 * scale)
    }
  }

  @available(macOS 12.0, *)
  func testSwiftUISearchCentersTheNativeCapsuleOnTheFilterButtons() throws {
    _ = NSApplication.shared
    for scale: CGFloat in [0.8, 0.9, 1] {
      let search = NSSearchField()
      let toolbar = PanelToolbar(frame: NSRect(x: 0, y: 0, width: 1000, height: 48 * scale))
      let window = NSWindow(contentRect: toolbar.bounds, styleMask: .borderless, backing: .buffered, defer: false)
      window.contentView = toolbar
      toolbar.configure(scale: scale, search: search, developerTools: false)
      defer { toolbar.releaseContent(); window.contentView = nil }
      toolbar.layoutSubtreeIfNeeded()
      XCTAssertTrue(search.isHiddenOrHasHiddenAncestor)
      toolbar.beginSearch()
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.45))
      let tab = try XCTUnwrap(descendants(of: toolbar).compactMap { $0 as? PanelFilterButton }.first)
      let capsule = try XCTUnwrap(search.superview as? PanelSearchCapsule)
      XCTAssertEqual(search.controlSize, .regular)
      XCTAssertFalse(search.isHiddenOrHasHiddenAncestor)
      XCTAssertEqual(capsule.bounds.height, 30 * scale, accuracy: 0.5)
      // At 1x backing AppKit snaps both controls to whole pixels, so an odd height leaves
      // exactly half a point; the epsilon only absorbs floating-point noise on that 0.5.
      XCTAssertEqual(search.convert(search.bounds, to: toolbar).midY,
        tab.convert(tab.bounds, to: toolbar).midY, accuracy: 0.5 + 1e-9)
    }
  }

  @available(macOS 12.0, *)
  func testToolbarButtonsStayOutOfTabFocusWhileSearchRemainsEditable() throws {
    _ = NSApplication.shared
    let search = NSSearchField()
    let toolbar = PanelToolbar(frame: NSRect(x: 0, y: 0, width: 1000, height: 48))
    toolbar.configure(scale: 1, search: search)
    defer { toolbar.releaseContent() }
    toolbar.layoutSubtreeIfNeeded()
    let content = try XCTUnwrap(toolbar.subviews.first)
    XCTAssertFalse(content.acceptsFirstResponder)
    XCTAssertFalse(content.canBecomeKeyView)
    for view in descendants(of: content) {
      if view is PanelIconButton || view is PanelTabButton || view is PanelFilterButton || view is PanelFilterControl {
        XCTAssertFalse(view.acceptsFirstResponder)
        XCTAssertFalse(view.canBecomeKeyView)
      }
      if let scroll = view as? NSScrollView, let document = scroll.documentView {
        XCTAssertFalse(document.acceptsFirstResponder)
        XCTAssertFalse(document.canBecomeKeyView)
      }
    }
    toolbar.beginSearch()
    XCTAssertFalse(search.isHidden)
    XCTAssertTrue(search.acceptsFirstResponder)
  }

  private func descendants(of view: NSView) -> [NSView] {
    view.subviews.flatMap { [$0] + descendants(of: $0) }
  }

  func testMainCommandsWorkAfterToolbarLeavesWindowFocused() throws {
    _ = NSApplication.shared
    let panel = NativeHistoryPanel(dockedFrame: NSRect(x: 0, y: 0, width: 1000, height: 302))
    defer { panel.close() }
    var received: [UInt16] = []
    panel.keyHandler = { received.append($0.keyCode); return true }
    XCTAssertTrue(panel.performKeyEquivalent(with: try key("f", code: 3, in: panel)))
    XCTAssertTrue(panel.performKeyEquivalent(with: try key("r", code: 15, in: panel)))
    XCTAssertTrue(panel.performKeyEquivalent(with: try key("\u{1b}", code: 53, flags: [], in: panel)))
    XCTAssertEqual(received, [3, 15, 53])
  }

  func testSearchEditorKeepsItsCopyAndArrowKeys() throws {
    _ = NSApplication.shared
    let panel = NativeHistoryPanel(dockedFrame: NSRect(x: 0, y: 0, width: 1000, height: 302))
    defer { panel.close() }
    let editor = NSTextView(frame: NSRect(x: 0, y: 0, width: 200, height: 32))
    panel.contentView?.addSubview(editor)
    XCTAssertTrue(panel.makeFirstResponder(editor))
    var received: [UInt16] = []
    panel.keyHandler = { received.append($0.keyCode); return true }
    _ = panel.performKeyEquivalent(with: try key("c", code: 8, in: panel))
    _ = panel.performKeyEquivalent(with: try key("\u{f702}", code: 123, flags: [], in: panel))
    _ = panel.performKeyEquivalent(with: try key("\u{1b}", code: 53, flags: [], in: panel))
    XCTAssertTrue(received.isEmpty)
    XCTAssertTrue(panel.performKeyEquivalent(with: try key("f", code: 3, in: panel)))
    XCTAssertEqual(received, [3])
  }

  private func key(_ text: String, code: UInt16, flags: NSEvent.ModifierFlags = .command,
    in window: NSWindow) throws -> NSEvent {
    try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags,
      timestamp: 0, windowNumber: window.windowNumber, context: nil, characters: text,
      charactersIgnoringModifiers: text, isARepeat: false, keyCode: code))
  }

  @available(macOS 12.0, *)
  func testFiltersKeepTheirMappingAndStopAfterClose() {
    let state = PanelToolbarState(scale: 1, search: NSSearchField())
    var received: [Int] = []
    state.onFilter = { received.append($0) }
    // All and Favorites are fixed; the remaining tabs come from the user's data.
    state.setTabs(["a", "b"].map { PanelTab(id: $0, name: $0, label: $0, record: false) })
    state.choose(3)
    XCTAssertEqual(state.selected, 3)
    XCTAssertEqual(received, [3])
    state.choose(99)
    XCTAssertEqual(received, [3])
    state.close()
    state.choose(1)
    XCTAssertEqual(received, [3])
  }

  @available(macOS 12.0, *)
  func testNonemptySearchDoesNotCollapseAndCloseCancelsActions() {
    let search = NSSearchField()
    let state = PanelToolbarState(scale: 1, search: search)
    state.beginSearch()
    XCTAssertTrue(state.searchOpen)
    search.stringValue = "中文搜索"
    state.endEmptySearch()
    XCTAssertTrue(state.searchOpen)
    search.stringValue = ""
    state.endEmptySearch()
    XCTAssertFalse(state.searchOpen)
    var calls = 0
    state.onRefresh = { calls += 1 }
    state.close()
    state.onRefresh?()
    state.beginSearch()
    XCTAssertEqual(calls, 0)
    XCTAssertFalse(state.searchOpen)
  }
}
