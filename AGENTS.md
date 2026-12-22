# Repository change guardrails

## Before editing

- Write concrete acceptance criteria and map every planned behavior change to one.
- Do not remove, weaken, or replace existing user-visible behavior unless the request requires it. If it becomes necessary, explain the impact before editing.
- Performance work requires evidence from profiling, logs, or a reproducible benchmark. Keep unrelated optimization in a separate change.
- When replacing an existing mechanism, verify the replacement in the actual runtime path and add regression coverage for the preserved behavior.

## Before committing

- Review every changed line and deletion; each must trace to the request or its required verification.
- For bug fixes, first add a test that fails for the reported behavior, then make it pass.
- List user-visible behavior changes and removed mechanisms explicitly in the pull request description.
- Do not mix unrelated cleanup, refactoring, or formatting into the same pull request.

## Release notes

- When preparing or editing a Release, follow the shared [Release Notes Format and Template](docs/open-source/releases/release-notes-template.md) and [release checklist](docs/open-source/releases/release-checklist.md). Use the same format for Windows, macOS, Stable, and RC releases; do not reconstruct it from previous chat history or generated PR titles.
- Keep `## English` and `## 中文` strictly for changes in this release. Put `### ⚠️ Notes` / `### ⚠️ 注意事项` inside those language sections **only** for release-specific breaking changes or required upgrade actions, and omit it for routine releases. Put standing notices (Windows App Runtime 2.6.5+ / `--main-ui=webview`, unsigned Windows SmartScreen warnings, macOS 11+ / Liquid Glass fallback, and rollback instructions) in the separate `## Install & compatibility notes / 安装与兼容说明` section after `## 中文` so they appear on GitHub Releases without repeating in the in-app changelog. Before publishing, validate the draft with `npm run check:release-notes -- <notes-file>`.

## UI Governance (React/MUI/Motion)

These rules apply to every React UI change, including auxiliary Tauri windows. The detailed reference is [docs/open-source/frontend-ui-guidelines.md](docs/open-source/frontend-ui-guidelines.md).

- Keep the UI stack as React 18 + MUI 5 + Motion + CSS Modules. Do not add Tailwind or a second component/animation system.
- Use MUI for standard buttons, icon buttons, text fields, selects, switches, tabs, menus, dialogs, and progress controls. Reuse shared primitives from `src/ui/` before creating a new product pattern.
- Put shared MUI appearance in `src/ui/appTheme.ts`, design tokens in `src/ui/tokens.css`, and feature/window layout in colocated `*.module.css` files. Do not target `.Mui...` from page CSS or put visual tokens in `sx`.
- Import Motion only from `src/ui/motion`; use its named presets and tokens. Do not import `motion/*` or `framer-motion` directly, invent animation timings, or let CSS, Motion, manual dragging, and Tauri animate the same transform.
- Do not add raw `button`, `input`, or `select` elements unless the element is a documented special surface. If a special exception is necessary, reduce or update `scripts/ui-governance-baseline.json` in the same change and explain why.
- Preserve Tauri window geometry, transparent gutters, native window motion, commands, configuration formats, database behavior, and installer/release files unless the task explicitly requires otherwise.
- Before opening a UI PR, run `npm run check:styles`; for a complete local UI verification run `npm run check:ui`. Visual tests are local-only for this workstream because GitHub Actions quota is limited.
- For UI changes, record user-visible behavior changes, removed mechanisms, platforms checked, and local verification results in the PR. Check normal and reduced-motion behavior when Motion is involved.

## Native UI migration parity

- Both Windows x64 (`--features winui`) and macOS now default to native main panels (WinUI 3 on Windows with automatic WebView fallback; AppKit/SwiftUI on macOS), while preserving `--main-ui=webview` as the explicit fallback and product reference.
- Treat the shipping React WebView as the product reference. Before changing WinUI or macOS native behavior, trace the matching reference UI and shared Rust path using [the Windows acceptance matrix](docs/open-source/testing/windows-winui-acceptance-matrix.md) and [the macOS native panel notes](docs/open-source/testing/native-main-panel.md).
- Compare complete scenarios: triggering conditions, event order, geometry, content readiness, window/control lifetime, cancellation and rapid repeated input. Native control defaults are not automatically equivalent to the reference interaction.
- Add regression coverage for the reported difference and preserved neighboring behavior. A connected command, source assertion, unchanged HWND or resting screenshot alone does not establish interaction parity.
- Record source (S), unit (U), native-XAML (X), actual-App (A) and physical/manual (M) evidence separately in the matrix and PR description. Document intentional differences; do not mark physical motion, DPI or focus as passed from synthetic tests. Keep visual checks local.
- Follow the WinUI 3 / macOS icon policy and Plan C duotone card-icon rules in [docs/open-source/development/windows-winui-bridge.md](docs/open-source/development/windows-winui-bridge.md#native-icon-policy-and-plan-c-duotone-card-icons). Never hand-edit `WinUiCardArtwork.h`; edit `src-tauri/native-demo/windows/winui/icons/card-icons.json`, regenerate with `npm run generate:winui-card-artwork`, and verify sync with `npm run check:winui-card-artwork`.
