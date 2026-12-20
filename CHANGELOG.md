# Changelog

All notable public changes to vPaste Desktop will be documented in this file.

## 2.1.1 - 2026-12-20

### Fixed

- **macOS native panel scrolling crash (`#524`)**: guarded `PanelCardView` and `PasteQueueHandle` cursor rects and toolbar/tab-drag `visibleRect` intersections against `CGRect.null` so fast horizontal scrolling of clipboard history cards no longer crashes the macOS app with `NSInternalInconsistencyException` (`SIGABRT`).
- **WinUI 3 empty-history dismissal (`#521`)**: separated passive cleanup from explicit preview focus return, prevented queued focus work from reactivating the dock, and detected external foreground switches while inactive so clicking outside reliably dismisses the WinUI 3 panel even when clipboard history is empty.

## 2.1.0 - 2026-12-18

### Added

- **Pinned cards (`#504`, `#513`)**: pin or unpin a single history card from its menu or with `P` outside text entry on Windows, macOS and the WebView fallback; pinned cards lead history and filtered search, survive repeat copies and are exempt from retention limits, and macOS history cards show a native pin button on hover.
- **Windows high-accuracy image OCR (`#502`, `#508`)**: added an optional, on-demand local PP-OCRv5 engine next to the default system OCR in Windows General Settings with on-demand download, progress, cancel/retry, and a **Recognize again** action in the image text view.
- **WinUI 3 panel transparency (`#500`)**: added a Panel transparency slider under Settings → General → Personalization for the Windows WinUI 3 main panel, with a live preview while adjusting.

### Changed

- **In-app release notes order (`#497`)**: the upgrade window and Settings → About → Release notes now keep the section and bullet order written on GitHub.
- **macOS app icon (`#515`)**: the macOS app icon now has standard margins and continuous rounded corners so it matches system icons in the Dock and Finder.
- **macOS panel keyboard access (`#509`, `#511`)**: added ⌘F for search, Option-A/F for All/Favorites, F2 to edit a card, temporary ⌥1–9 hints with quick input, and keyboard reordering in the paste queue.

### Fixed

- **macOS image OCR (`#505`, `#507`)**: raised the Vision OCR time limit and warmed it up after startup so first-time recognition no longer times out repeatedly.
- **macOS paste delivery (`#506`, `#507`)**: fixed auto-paste into sandboxed apps such as WeChat from the native panel and stopped a stale paste from firing after a new copy or a reopened panel.
- **Global shortcuts (`#509`, `#511`)**: fixed shortcut changes that could drop existing shortcuts on conflict or failure, kept editor undo/redo and Return paste working in the macOS panel, and stopped modified Backspace/Delete from removing cards.
- **Windows stability (`#512`)**: WinUI 3 and shared Rust startup, resize, teardown, database, OCR and settings paths now fail safely or fall back to WebView instead of crashing.
- **Windows OCR window (`#508`)**: the WinUI image text window now opens on the first click, and results cached by a different engine are recognized again automatically.
- **WinUI 3 hotkey focus & click-outside dismissal (`#517`)**: preserved synchronous hotkey foreground permission and upgraded WinUI 3 background activation with an inactive outside-click fallback so summoning the main panel reliably receives keyboard focus and closes on the first outside click without affecting auto-paste back to the previous app.
- **Windows `Win+V` shortcut reliability**: restricted the `Win+V` helper's tracked chord keys to real keyboard keys and added stale pressed-key recovery against live key state so stuck multimedia/IME keys or missed key-up events no longer block `Win+V` recording or toggling.

## 2.0.1 - 2026-12-10

> Note: Because `2.0.0` did not automatically show the in-app release notes dialog when upgrading from `v1.7.0` and earlier profiles, `2.0.1` fixes that upgrade detection and also carries forward the `2.0.0` major release highlights below so users upgrading directly from `v1.x` can see all `v2.0` changes in one place.

### Fixed

- **Upgrade release notes from `v1.7.0` and earlier (`#493`)**: fixed upgrades from legacy `v1.7.0` and earlier profiles (with `onboarding_completed: true` and no `last_seen_changelog_version`) skipping the post-upgrade in-app release notes dialog on first launch, and ensured the dialog displays the `"Updated to vX.Y.Z"` upgrade heading while preserving fresh-install and Settings → About → Changelog behavior.
- **macOS native panel onboarding (`#494`)**: wired production native SwiftUI onboarding on macOS so both Settings → General → User guide and first-run startup open the native onboarding flow with real custom-tab persistence, completion tracking, and focus restoration instead of failing in default native mode.
- **WinUI 3 startup `appState` initialization race (`#487`)**: fixed a startup ordering race where the initial WinUI `appState` snapshot could be dropped before Tauri app state was ready, ensuring initial update status and developer toolbar state arrive reliably on launch.

### Changed

- **WinUI 3 light-mode acrylic defaults & card borders (`#487`, `#489`)**: refined the default Windows WinUI 3 light-mode frosted acrylic backdrop, translucent white header gradient with hairline dividers, and 90%-opacity cards using `SystemDefault` card borders while keeping Dark and High Contrast themes native; also added a Debug-only (`--dev-mode`) WinUI material tuner and updated the bilingual README banners to dual-native artwork (`#491`).

### Included from 2.0.0 (Major Release Highlights)

- **macOS native AppKit / SwiftUI main panel & Liquid Glass**: native `NSPanel` / `NSCollectionView` main panel, menu bar menu, native paste queue, and native tab editor with Liquid Glass and pill toolbar styling on macOS 26+ (falling back to `NSVisualEffectView` frosted glass on macOS 11–15), fullscreen Space activation without switching desktops, Reduce Transparency support, rapid sequential deletion with undo, and drag-out panel hiding.
- **Windows native WinUI 3 main panel**: native Windows x64 WinUI 3 main dock, Fluent tray popup menu, native paste queue, image zoom and OCR reader, plain-text editor, tag/filter editors, onboarding pager, dual-layer card context-menu icons, rapid sequential deletion with undo, hide-on-card-drag-out, and non-blocking link preview scheduling (with automatic WebView fallback and `--main-ui=webview` override).
- **Local image OCR**: on-device text recognition for clipboard images with side-by-side editable OCR comparison and full-text search across recognized image text in history.
- **In-app bilingual changelog**: post-update bilingual release notes and an in-app version history viewer under Settings → About → Changelog.
- **Significantly lower everyday memory usage**: replacing the resident WebView main panel with native WinUI 3 and AppKit/SwiftUI panels reduces typical idle and active memory usage from often exceeding 1 GB down to roughly ~100 MB, loading WebView strictly on demand (and destroying it on close) for Settings and rich-text/PDF/webpage previews.
- **Packaging, compatibility & core fixes**: built macOS releases on `macos-26` (Xcode 26.5 / SDK 26.5) with `MACOSX_DEPLOYMENT_TARGET=11.0`, added WinUI payload staging and rollback in the Windows installer, kept history storage backward-compatible with `v1.7.0`, and fixed WinUI previews/queue/mixed-DPI scaling, macOS clipboard source attribution/Option shortcut recording/PDF Escape dismissal, HTTP/2 link preview negotiation, and corrupt PNG rejection.

## 2.0.0 - 2026-12-08

### Added

- **Windows native WinUI 3 main panel**: introduced a native Windows x64 WinUI 3 experience covering the bottom main dock, acrylic reveal and Omnibar search, native tray popup menu, native paste queue, native image zoom and OCR reader, native plain-text editor, native tag/filter editors and onboarding pager, dual-layer card context-menu icons, rapid sequential deletion with single-item undo, hide-on-card-drag-out, and non-blocking link preview scheduling.
- **macOS native AppKit / SwiftUI main panel**: introduced a native macOS `NSPanel` / `NSCollectionView` main panel with Liquid Glass and pill toolbar styling on macOS 26+ (automatically falling back to `NSVisualEffectView` frosted glass and compatibility toolbar styling on macOS 11–15), native menu bar menu, native paste queue window, native tab editor, fullscreen Space activation without switching desktops, rapid sequential deletion with undo, and drag-out panel hiding.
- **Local image OCR**: added on-device image text recognition with side-by-side editable OCR comparison and full-text search across recognized clipboard image text.
- **In-app bilingual changelog**: added post-update release notes presentation and an in-app changelog viewer under Settings → About → Changelog powered by per-channel `changelog.json` feeds.

### Changed

- **Significantly lower everyday memory usage**: replacing the resident WebView main panel with native WinUI 3 and AppKit/SwiftUI panels reduces typical idle and active memory usage from often exceeding 1 GB down to roughly ~100 MB; WebView is now loaded strictly on demand and destroyed on close for Settings and rich-text/PDF/webpage auxiliary previews.
- **Default native main panels with safe fallback**: official Windows x64 Release builds (`--features winui`) default to WinUI 3 when x64 Windows App Runtime 2.6.5+ is available on Windows 10 1809+ and automatically fall back to WebView on older supported Windows 10 systems (1709+) or missing runtime; macOS builds default to the native AppKit/SwiftUI panel on macOS 11+; both platforms keep `--main-ui=webview` as an explicit per-launch escape hatch.
- **Packaging and compatibility baseline**: upgraded macOS release packaging to `macos-26` with Xcode 26.5 / SDK 26.5 while preserving `MACOSX_DEPLOYMENT_TARGET=11.0` across Apple silicon, Intel, and Universal DMGs; integrated WinUI payload staging, checksum receipts, and rollback protection into the Windows Inno Setup installer and Portable ZIP; preserved seamless, backward-compatible history data upgrades from `v1.7.0`.

### Fixed

- Fixed WinUI link preview scheduling so slow or unresponsive URLs no longer block neighboring previews, and fixed WinUI preview window closing, paste queue thumbnail display, and tag emoji picker scrolling.
- Fixed macOS clipboard source attribution when copying while vPaste is frontmost, physical key-code resolution when recording Option shortcuts, and native panel focus/preview/drag edge cases.
- Stabilized mixed-DPI and multi-monitor positioning, rapid sequential deletion, link preview HTTP/2 negotiation, and corrupt PNG rejection across Windows and macOS.

## 2.0.0-rc.8 - 2026-12-07 (Pre-release)

### Added

- Added the native macOS paste queue window, single-item removal with undo, direct paste queue exit, and rapid sequential history deletion.
- Added in-app bilingual release notes shown after updates and accessible from Settings → About → Changelog.
- Added WinUI 3 acrylic reveal and Omnibar search polish, animated tab indicator transitions, dual-layer accent card context-menu icons, hide-on-first-card-drag-out, direct paste queue exit with non-empty confirmation, and single-item removal undo.

### Changed

- Refined the macOS native history panel, card context menus, sheet transitions, and drag-out anchor preservation.
- Removed the docked WinUI side and bottom DWM borders in favor of a subtle top divider and polished the WinUI tray menu, paste queue, image/OCR reader, tag manager, filter/record tag editors, and onboarding pager.
- Synchronized public READMEs, architecture and platform notes, native parity documentation, release checklists, and GitHub issue/PR templates with the v2.0.0 RC state.

### Fixed

- Showed the macOS native panel over fullscreen Spaces without switching desktops and resolved physical key codes when recording Option shortcuts.
- Hid the link preview placeholder when link previews are disabled, restored color emojis in WinUI onboarding and filter chips, aligned WebView editor/preview chrome, and improved WinUI rapid history deletion, edge hover stability, and tray menu placement.
- Synchronized WinUI link previews, rich reader handoff, editor focus, and paste queue cursor guards.

## 2.0.0-rc.7 - 2026-11-29 (Pre-release)

### Changed

- Pinned published macOS releases to `macos-26` with Xcode 26.5 / SDK 26.5 while retaining the `minos 11.0` deployment baseline across all architectures.
- Eliminated WinUI tab-switch loading flashes and key main-panel latency bottlenecks.

### Fixed

- Prevented WinUI main-panel and auxiliary-window drift across mixed-DPI and multi-monitor setups.
- Eliminated WinUI context menu busy cursors and stale loading hints, and added sleep diagnostics, log retention, background erase handling, and exception guards.

## 2.0.0-rc.6 - 2026-11-27 (Pre-release)

### Added

- Added image OCR to recognize text in clipboard images, edit recognized text alongside the source image, and search recognized text in clipboard history.
- Added a native macOS tab editor directly accessible from the native main panel.
- Added a Windows x64 WinUI 3 native main panel, native tray menu, native preview reader (plain text, images, colors, and common files), and native paste queue.
- Added a native macOS AppKit / SwiftUI main panel (with Liquid Glass on macOS 26+ and frosted-glass fallback on earlier macOS versions) and native menu bar menu.

### Changed

- Switched official Windows x64 Release packages (`--features winui`) to default to WinUI 3 when x64 Windows App Runtime 2.6.5+ is available, with automatic fallback to WebView and per-launch `--main-ui=webview` override.
- Switched macOS builds to default to the native AppKit main panel and native menu bar menu, while keeping `--main-ui=webview` available as a fallback.
- Integrated WinUI payload staging, checksum receipts, and rollback protection into the Windows Inno Setup installer and Portable ZIP.
- Updated native main panels to apply incremental history updates without reloading the full list and to preserve completed link previews as additional previews arrive.
- Upgraded macOS release packaging in `.github/workflows/tag-release.yml` to `macos-15`.

### Fixed

- Prevented native search actions from operating on stale search results and kept queued pastes tied to the intended destination application.
- Fixed HTTP/2 negotiation for link previews on Windows and macOS and rejected corrupt PNG pixels before publishing previews.
- Fixed macOS native card clipping, PDF Escape dismissal, OCR draft editor pinning, and pending preview cancellation when closing the main panel.

## 1.7.0 - 2026-11-04

### Added

- Added single-click and double-click paste options and an optional hover preview.
- Added a three-step main-panel height slider with live preview.

### Changed

- Kept Space previews ready when switching between clipboard records.
- Set default panel height based on screen size and used native Windows/macOS show and hide animations.
- Enabled Text, Image, Link, and File filters by default while keeping Color optional and preserving existing user selections.
- Loaded auxiliary windows on demand and bounded clipboard, history, and preview caches.
- Followed system language preferences on first launch on macOS and showed the main panel in the active Space, including fullscreen apps.
- Refined English settings layouts, cleanup confirmations, and update feedback.

### Fixed

- Fixed blank cards during scrolling and kept arrow-key navigation aligned with visible cards.
- Restored keyboard focus when returning the pointer to the main panel and aligned Space/pinned preview pointer focus without interrupting settings or editor windows.
- Fixed a Windows bitmap-capture deadlock, restored destination editing focus before pasting, and fixed interface clipping under increased Windows text scaling.
- Removed blocking process-shutdown waits in the Windows installer and fit the file-in-use prompt to the compact installer.
- Kept the first visible record after reopening aligned with the Enter-to-paste target.
- Preserved supported rich-content images when exporting and importing history backups.
- Fixed missing link-preview images and inline icons, followed system proxies, and retained completed results during refreshes.

## 1.6.5 - 2026-10-23

### Fixed

- Removed the overly strict Windows 10 22H2 installer gate that blocked installation on Windows 10 21H2 / LTSC 2021, unifying the minimum installation target at Windows 10 1709 (build 16299) x64 with WebView2 across interactive install, silent update, and WinGet metadata.

## 1.6.4 - 2026-10-23

### Added

- Added optional automatic history cleanup by age or item count (disabled by default, with preview confirmation, preserving favorites, tagged records, and original user files).
- Added editing for saved plain and basic rich clipboard text via the context menu or `F2`.
- Added keyboard record deletion (`Delete` on Windows, `Backspace` on macOS) in the focused main panel.
- Added a separate Mac App Store packaging and update-handoff build path.

### Changed

- Improved rich-text card and Space preview contrast across light and dark themes while preserving copied text colors, backgrounds, and highlights.

### Fixed

- Improved Windows Excel clipboard capture recovery for delayed data and transient native read errors.
- Fixed Windows Word image capture, mixed text-and-picture records, thumbnail visibility, and consecutive picture deduplication.

## 1.6.3 - 2026-10-20

### Added

- Allowed recording `Win + V` as the main-window shortcut on Windows to take over Windows clipboard history while vPaste is running, restoring the system shortcut when changed or exited.
- Added optional launch-at-sign-in support for the Windows Portable edition via a separate current-user startup entry.

### Fixed

- Displayed the Windows key as `Win` instead of `Command` in recorded shortcuts on Windows and fixed `Win + V` recording and recovery edge cases.

## 1.6.2 - 2026-10-15

### Changed

- Redesigned Settings → About with a compact header card and a single unified check/download/install update button.
- Consolidated release metadata (licenses, SBOM, updater signatures, and `latest.json` snapshot) into one ZIP and added an English-first bilingual download table at the end of release notes.

## 1.6.1 - 2026-10-13

### Added

- Added a download-only Universal macOS DMG (Apple silicon and Intel) alongside per-architecture DMGs and updater packages.

### Changed

- Refined update entry points and Settings → About update presentation.
- Allowed public Windows tag releases without an Authenticode certificate while retaining updater signatures, artifact-integrity checks, and an explicit publisher warning.

### Fixed

- Removed the unused MQTT dependency and updated updater TLS dependencies to patched releases.
- Fixed macOS rich-content previews failing to cache images referenced by local `file:` URLs, including paths with spaces or non-ASCII characters.
- Derived application version sources from the release tag and hardened macOS signing/notarization and Windows updater signing pipelines.

## 1.6.0 - 2026-07-24

### Added

- Added an in-window cross-platform tutorial with clearer Windows and macOS permission guidance.
- Added a development-only tutorial preview mode for platform, language, and theme testing.
- Added a compact Inno Setup installer, a true Portable ZIP, and session-aware update controls for Windows.

### Changed

- Refined onboarding timing, permission visuals, tray menus, native panel animation, and clipboard history scrolling.
- Refreshed the desktop logo and tray assets.
- Replaced the GSAP tutorial animation dependency with the browser-native Web Animations API.
- Moved the frontend build toolchain to Vite 7 for compatibility with the current MUI integration.
- Added a manual, source-pinned Draft Release workflow for unsigned private-stage Windows and macOS packages.

### Fixed

- Fixed Windows clipboard image restoration, stale text during image paste, and the settings close button.
- Fixed search pagination so older matching clipboard records remain discoverable.
- Fixed cleanup of shared clipboard preview assets.
- Fixed macOS background authorization, autostart state, tray placement, panel behavior, and paste fallback notices.

## Initial clean open-source baseline

- Created the clean GPL-3.0-only public baseline with fresh Git history.
- Included the core desktop app source, required build metadata, Tauri source/configuration, minimal GitHub Check workflow, and public security/contribution materials.
- Excluded old Git history, local AI/tooling state, private/team materials, generated build outputs, release artifacts, signing/updater secrets, and unreviewed release automation.
