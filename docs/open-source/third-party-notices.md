# Third-Party Notices and Attribution

vPaste Desktop is licensed under GPL-3.0-only. It also uses third-party open-source packages from the JavaScript and Rust ecosystems.

This document records public attribution notes for the clean repository. The lockfiles remain the source of truth for exact package versions:

- `package-lock.json` for npm packages.
- `src-tauri/Cargo.lock` for Rust crates.

The Release workflow runs `npm run check:licenses` and publishes `THIRD_PARTY_LICENSES.json`, generated from both lockfiles, inside `vPaste_<version>_release-metadata.zip` with every binary release. The ZIP also includes this notice, `LICENSE`, and the SBOM. A custom, missing, or denied third-party license fails the workflow and requires explicit review.

macOS DMG creation also uses the build-only Python packages `dmgbuild` 1.6.7, `ds_store` 1.3.3, and `mac_alias` 2.2.3 (all MIT). Their versions are pinned in `scripts/requirements-macos-dmg.txt`; they are not bundled into the app or installer.

## Microsoft Windows App SDK

Windows x64 WinUI Setup and Portable packages include `Microsoft.WindowsAppRuntime.Bootstrap.dll` from `runtimes/win-x64/native/` in the `Microsoft.WindowsAppSDK.Foundation` NuGet package, version `2.6.5`. Copyright © Microsoft Corporation. All rights reserved.

The bundles include Microsoft's Windows App SDK license terms and third-party notices as `winui-licenses/license.txt` and `winui-licenses/NOTICE.txt` from `Microsoft.WindowsAppSDK.WinUI` version `2.6.5`. The Foundation and WinUI NuGet packages contain identical `license.txt` files.

## Native Icon Artwork

The WinUI native menus and toolbar (`src-tauri/native-demo/windows/winui/icons/card-icons.json` and generated `src-tauri/native-demo/windows/winui/WinUiCardArtwork.h`) embed 24 Regular SVG paths from [Microsoft Fluent UI System Icons](https://github.com/microsoft/fluentui-system-icons/tree/a3de63245b4fa49c30e20d9838593a105affe774/assets) (MIT), including Clipboard (for Paste and Paste as Plain Text), Folder Link, Pin (`ic_fluent_pin_24_regular`), Pin Off (`ic_fluent_pin_off_24_regular`), Star Add (`ic_fluent_star_add_24_regular`), Star Off, Delete, Eye, Edit, [Scan Text 24 Regular](https://github.com/microsoft/fluentui-system-icons/blob/main/assets/Scan%20Text/SVG/ic_fluent_scan_text_24_regular.svg), Tag, Folder Open, Arrow Download, Color, Add, Filter, Arrow Circle Down, Panel Bottom, Settings, and Power.

> Copyright (c) 2020 Microsoft Corporation
>
> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

## Direct npm Dependencies

The current lockfile resolves these direct npm dependencies:

| Package | Version | License | Scope |
|---|---:|---|---|
| `@emotion/react` | 11.14.0 | MIT | runtime |
| `@emotion/styled` | 11.14.1 | MIT | runtime |
| `@mui/icons-material` | 5.18.0 | MIT | runtime |
| `@mui/material` | 5.18.0 | MIT | runtime |
| `@tauri-apps/api` | 2.11.0 | Apache-2.0 OR MIT | runtime |
| `@tauri-apps/plugin-cli` | 2.4.1 | MIT OR Apache-2.0 | runtime |
| `@tauri-apps/plugin-dialog` | 2.7.1 | MIT OR Apache-2.0 | runtime |
| `@tauri-apps/plugin-global-shortcut` | 2.3.1 | MIT OR Apache-2.0 | runtime |
| `@tauri-apps/plugin-log` | 2.8.0 | MIT OR Apache-2.0 | runtime |
| `@tauri-apps/plugin-notification` | 2.3.3 | MIT OR Apache-2.0 | runtime |
| `@tauri-apps/plugin-process` | 2.3.1 | MIT OR Apache-2.0 | runtime |
| `material-icon-theme` | 5.37.0 | MIT | runtime |
| `motion` | 13.1.0 | MIT | runtime |
| `react` | 18.3.1 | MIT | runtime |
| `react-dom` | 18.3.1 | MIT | runtime |
| `react-router-dom` | 6.30.4 | MIT | runtime |
| `@tauri-apps/cli` | 2.11.2 | Apache-2.0 OR MIT | development |
| `@types/react` | 18.3.27 | MIT | development |
| `@types/react-dom` | 18.3.7 | MIT | development |
| `@vitejs/plugin-react` | 6.0.3 | MIT | development |
| `typescript` | 5.9.3 | Apache-2.0 | development |
| `vite` | 8.1.4 | MIT | development |

## npm Attribution Notes

The current npm graph uses 0BSD, Apache-2.0, BSD-3-Clause, ISC, MIT, and MPL-2.0 license expressions. The generated Release inventory records the exact package, version, scope, and expression from the lockfile.

## Rust Dependency Notes

The Rust/Tauri side uses direct crates listed in `src-tauri/Cargo.toml`, with resolved versions in `src-tauri/Cargo.lock`. Most direct Rust dependencies are MIT, Apache-2.0, MIT/Apache dual licensed, ISC, or similarly permissive licenses.

Notable attribution or license-selection items from the current locked dependency graph:

| Crate(s) | License | Notice |
|---|---|---|
| `cssparser`, `selectors`, `cssparser-macros`, `dtoa-short`, `option-ext` | MPL-2.0 | Keep MPL-2.0 notices and source-file license obligations in release attribution. |
| `r-efi` | MIT OR Apache-2.0 OR LGPL-2.1-or-later | vPaste selects the MIT/Apache-2.0 licensing path for distribution notices. |
| ICU crates, including `icu_collections`, `icu_locale_core`, `icu_normalizer`, `icu_properties`, `icu_provider`, and data crates | Unicode-3.0 | Include Unicode license attribution in binary-release notices when these crates are present. |
| `unicode-ident` | (MIT OR Apache-2.0) AND Unicode-3.0 | Include Unicode license attribution. |
| `webpki-root-certs` | CDLA-Permissive-2.0 | Include CDLA-Permissive-2.0 attribution. |
| `clipboard-win` | BSL-1.0 | Windows clipboard dependency; include Boost Software License attribution. |
| `libfuzzer-sys` | (MIT OR Apache-2.0) AND NCSA | Include NCSA attribution if the crate remains in the locked graph. |

## Installer Tooling

Windows packages are compiled with Inno Setup 6.7.3. Its bundled `license.txt` grants use for any purpose, including commercial applications, subject to preservation and origin requirements. The official project also requests commercial users to purchase a commercial license, and the unregistered compiler identifies builds as non-commercial; commercial vPaste releases must clear that gate before publishing.

The Simplified Chinese Inno messages are downloaded from the official `jrsoftware/issrc` `is-6_7_3` tag during the build and accepted only when SHA-256 equals `7d544b9bb1d142cfa11f2e5d3cc8abe2e55f8e066c5124e3772675aa236e1278`. The translation file credits its maintainer in the source comments retained by the build cache.

## Release Maintainer Checklist

Before publishing official binary artifacts:

1. Run `npm run check:licenses` and review the generated Release inventory.
2. Confirm this document still covers all non-MIT/Apache/ISC/BSD attribution items.
3. Include the applicable third-party notices with release artifacts or link to this document from the release notes.
4. Review every newly introduced custom or reciprocal license before merging the dependency change.
