# Windows Packaging Runbook

This runbook is the maintainer procedure for producing, validating, and
publishing vPaste Windows artifacts. Follow it for release candidates and
stable releases. Do not reconstruct the process from shell history.

## Release contract

Windows x64 publishes two application packages:

- `vPaste_<version>_windows_x64_setup.exe`: current-user Inno Setup installer
- `vPaste_<version>_windows_x64_portable.zip`: self-contained Portable package

The installer must install without elevation under
`%LOCALAPPDATA%\Programs\vPaste` by default. The Portable package must keep its
configuration, database, cache, and WebView2 data under its own `data`
directory. Both packages are built from the same reviewed source commit.

The following files define the packaging contract:

| File | Responsibility |
| --- | --- |
| `installer/windows/vpaste.iss` | Install, repair, legacy migration, shortcuts, WebView2, and uninstall behavior |
| `scripts/build-windows-release.ps1` | Application build, Portable staging, Inno compilation, hashes, and size policy |
| `scripts/generate-inno-assets.ps1` | Installer and uninstaller image assets |
| `scripts/generate-winget-manifest.mjs` | Local WinGet singleton manifest |
| `scripts/generate-updater-manifest.mjs` | Platform updater manifest |
| `.github/workflows/tag-release.yml` | Published-release cross-platform build (`windows-2022` WinUI + `macos-26`), asset upload, and updater-feed publication |
| `.github/workflows/release.yml` | Manually dispatched cross-platform Draft Release |
| `src-tauri/src/runtime_mode.rs` | Installed versus Portable runtime behavior |
| `src-tauri/src/app_updater.rs` | Update state, download, verification, cached recovery, and restart installation |

Do not hand-edit generated files under
`src-tauri/target/release/bundle/windows/`.

## Supported environment

The application installation target is Windows 10 1709 (build 16299) or later,
including Windows 10 21H2 / LTSC 2021, and Windows 11, with an x64-compatible
environment and WebView2. This is separate from the build-machine requirement
below and from the OS versions actually smoke-tested for a release. See
[Windows version compatibility](../platform/windows.md#windows-version-compatibility).

Use a Windows 10 22H2 or Windows 11 x64 build machine with:

- Node.js 24.11.1 and npm 11
- Rust 1.91.1 with the repository lockfile
- Visual Studio 2022 with the C++ v143 toolset and an installed x64 Windows SDK
  10.0.22000.0 or newer
- access to NuGet or a complete local cache for the pinned Windows App SDK
  dependencies
- WebView2 for local application smoke tests
- Inno Setup 6.7.3

The Windows release script locates an already installed copy of the pinned
Inno version and verifies the downloaded Simplified Chinese message file. The
GitHub workflow downloads the immutable official installer, verifies its
SHA-256, installs it, and exports the compiler path. A different compiler
version is a release-process change and requires its own review.

Start from a clean checkout of the exact commit intended for release:

```powershell
git fetch origin --prune
git switch main
git pull --ff-only origin main
git status --short
npm ci
```

Stop if the working tree is dirty or if dependency installation changes a
lockfile unexpectedly.

## Prepare the version

Keep these version sources aligned:

- `package.json`
- `package-lock.json`
- `src-tauri/Cargo.toml`
- `src-tauri/Cargo.lock`
- `src-tauri/tauri.conf.json`
- `CHANGELOG.md`

Verify them before compiling:

```powershell
npm run check:release
npm run check:licenses
```

Build and validate an RC such as `X.Y.Z-rc.1` before the final stable version.
Never replace artifacts attached to an already published version.

## Quality gate

Run the complete quality gate from the repository root:

```powershell
npm run build
npm run check:release
npm run check:licenses
cargo fmt --all --check --manifest-path src-tauri/Cargo.toml
cargo test --locked --all-targets --manifest-path src-tauri/Cargo.toml
cargo check --locked --manifest-path src-tauri/Cargo.toml
cargo check --release --locked --features winui --bin vPaste --manifest-path src-tauri/Cargo.toml
npm run build:windows
```

`npm run build:windows` is the official local packaging entry point. It:

1. Builds the Tauri release binary and native panel with `--features winui`.
2. Creates a clean Portable staging directory.
3. Stages the executable, portable marker, product license, both WinUI DLLs
   and the Windows App SDK license and notice.
4. Creates the Portable ZIP.
5. Generates the Inno visual assets.
6. Compiles the Inno installer with the same WinUI payload and a SHA-256 receipt.
7. Creates SHA-256 checksums.
8. Creates and validates the WinGet manifest.
9. Rejects installer overhead greater than 2 MiB relative to the Portable ZIP.

Use a fresh output directory for local comparison builds so each package keeps
its own Setup, ZIP, and checksums. The WebView-only comparison retains normal
updater configuration and omits the WinUI payload.

```powershell
./scripts/build-windows-release.ps1 -OutputDirectory tmp/windows-winui
./scripts/build-windows-release.ps1 -WebViewOnly -OutputDirectory tmp/windows-webview
```

During installer UI development only, the existing release binary can be
repackaged without rebuilding the application:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass `
  -File .\scripts\build-windows-release.ps1 -SkipAppBuild
```

`-SkipAppBuild` is not a release command. Never publish its output unless the
existing `src-tauri/target/release/vPaste.exe` was independently proven to come
from the exact reviewed source commit.

## Expected outputs

Inspect `src-tauri/target/release/bundle/windows/`:

```text
vPaste_<version>_windows_x64_setup.exe
vPaste_<version>_windows_x64_portable.zip
SHA256SUMS.txt
winget/Loxonl.vPaste.yaml
```

Confirm the hashes against the final bytes:

```powershell
Get-FileHash -Algorithm SHA256 `
  .\src-tauri\target\release\bundle\windows\vPaste_<version>_windows_x64_setup.exe
Get-FileHash -Algorithm SHA256 `
  .\src-tauri\target\release\bundle\windows\vPaste_<version>_windows_x64_portable.zip
Get-Content `
  .\src-tauri\target\release\bundle\windows\SHA256SUMS.txt
```

The official Portable ZIP contains these entries.

```text
vPaste.exe
LICENSE
portable.flag
VPasteWinUiPanel.dll
Microsoft.WindowsAppRuntime.Bootstrap.dll
winui-licenses/license.txt
winui-licenses/NOTICE.txt
```

The package uses the installed Windows App Runtime 2.6.5 (x64) or a compatible
2.6 update. Validate default WinUI startup on a compatible device, automatic
WebView fallback without that Runtime, and `--main-ui=webview` in both cases.

Do not accept application data, logs, WebView2 data, or developer files in the
ZIP.

## Manual Windows validation

Test both Windows 10 22H2 and Windows 11 where release risk warrants it. Cover
Simplified Chinese and English, light and dark themes, and 100%, 150%, and
200% display scaling.

For compatibility changes, also test the oldest installation target and Windows
10 21H2 / LTSC 2021. Check both interactive installation and `/VERYSILENT`
update installation, then startup, panel display, text/image capture and paste,
global shortcuts, preview, and update handoff. A version-policy unit test or a
successful build on Windows 11 does not count as a Windows 10 runtime test.

### Installer

- Fresh install to the default directory
- Fresh install to a selected parent directory; the picker must append
  `vPaste`
- Install with and without the optional desktop shortcut
- Start menu shortcut and launch-after-install behavior
- Missing WebView2 download, Microsoft signature verification, retry, and
  failure guidance
- Same-version repair with vPaste running and already closed
- Upgrade while the tray process is running
- Default downgrade block and explicit development-only downgrade confirmation
- Keyboard navigation, close actions, progress state, and completion action

For installer preparation changes, run the isolated native regression on Windows
after populating the Inno asset cache with a local Windows build:

```powershell
./scripts/test-windows-installer-update.ps1 -OfficialWinUi -Scenario running
./scripts/test-windows-installer-update.ps1 -OfficialWinUi -Scenario fresh
./scripts/test-windows-installer-update.ps1 -OfficialWinUi -Scenario repair -Fault skip-winui-dll
./scripts/test-windows-installer-update.ps1 -Scenario downgrade
./scripts/test-windows-installer-update.ps1 -Scenario downgrade -Fault skip-exe
./scripts/test-windows-installer-update.ps1 -OfficialWinUi -Scenario fresh -Fault reparse-parent
```

The test compiles the real installer script against a synthetic executable,
disables real installation discovery, registration, shortcuts and app launch,
and uses a unique temporary destination. It checks occupied-file shutdown,
replacement, unrelated-file preservation and a bounded completion time; its
external-shutdown stall injection reproduces the previous unbounded wait.
It also checks the occupied-file prompt's native control bounds and that error
messages retain their separate fallback layout. Both modes roll back if the
replacement executable is skipped, and reject junctions in the destination's
directory chain. The fixture does not install vPaste or
verify the interactive appearance. Also manually check
that the occupied-application prompt is readable and operable. Keep process
shutdown in native Restart Manager handling, outside `NextButtonClick`; do not
restore a synchronous global `taskkill /IM vPaste.exe` call.

### Legacy migration

Install the local 1.5.0 NSIS package, create representative data, and then run
the Inno package. Confirm that it:

- reuses the previous installation directory;
- preserves history, settings, shortcuts, startup preference, and custom data
  locations;
- does not launch the legacy uninstaller;
- removes the legacy uninstall registration only after success; and
- restores the previous executable and WinUI payload if replacement fails.

### Uninstall

- Default uninstall preserves history and settings
- Interactive data removal deletes the default managed data
- A custom history root requires path confirmation and deletes only
  vPaste-managed entries, never the selected root recursively
- Silent uninstall preserves all user data
- Program files, shortcuts, startup registration, update cache, and uninstall
  registration are removed

### Portable

- Move the extracted folder and run it again
- Confirm all data follows the folder under `data`
- Confirm an unwritable folder produces a clear error instead of falling back
  to AppData
- Confirm the default run leaves no uninstall registration, startup
  registration, or vPaste-specific AppData residue
- Enable Portable launch at startup, confirm its separate current-user entry
  targets this EXE, move the folder and launch it once to refresh the path,
  then disable startup and confirm only the Portable entry is removed
- With another vPaste instance already open, move the opted-in Portable folder
  and launch it once; confirm the Portable entry points to the new EXE path
- Run an unconfigured second Portable copy; confirm it does not remove the
  first copy's startup entry. When both installed and Portable startup are
  enabled, confirm only the first instance stays running
- Confirm automatic self-update is disabled and the Release link is offered

Record the tested OS version, language, theme, DPI, old version, new version,
artifact SHA-256, result, and any retained logs in the release notes or QA
record.

## Update validation

Private Draft Releases keep public update delivery disabled. Publishing a new Release triggers `.github/workflows/tag-release.yml`, which builds signed updater payloads and attaches them to the existing Release. After every package passes an anonymous download check, the workflow publishes the channel's website `latest.json` (Stable or RC, from the tag). See [update-feed-publication.md](update-feed-publication.md). Public updater delivery requires anonymously downloadable packages. Never embed a GitHub token in the client.

For a debug-only local signed feed:

```powershell
npm run build:windows:signed-updater
```

Set `VPASTE_DEBUG_UPDATE_ENDPOINT` only in a debug build. Validate:

- RC1 to RC2 and RC to stable version ordering
- valid minisign download and install
- bad signature and corrupted bytes
- interrupted download and retry
- low disk space and locked executable
- background download followed by restart-to-update from settings, the main panel, and the tray
- recovery of the ready state after restarting with a fully downloaded installer
- rejection of a cached installer with an invalid signature or a non-newer version
- installer launch failure and recovery

A failed download, signature check, or installer launch must leave the existing
version runnable.

## Signing order for a public release

Unsigned private-stage packages must clearly state `Unknown publisher`. Do not
use a self-signed certificate to imitate publisher trust.

If Authenticode signing is enabled in the future, preserve this order:

1. Build `vPaste.exe` and `VPasteWinUiPanel.dll`.
2. Authenticode-sign both vPaste binaries with timestamping.
3. Compile the Inno installer.
4. Authenticode-sign the final installer with timestamping.
5. Generate the updater/minisign signature from the final installer bytes.
6. Generate SHA-256 checksums from those same final bytes.
7. Create `latest.json` with the final immutable asset URLs.

Changing a signed artifact after step 4 invalidates the downstream signature,
checksum, and manifest. Rebuild the entire chain instead of patching an asset.

The current Release workflow intentionally skips steps 2 and 4. It verifies
that both Windows artifacts are unsigned, then generates the updater signature
and checksums from the final installer bytes. GitHub Release pages must retain
the Unknown publisher and SmartScreen warning in the standalone
`## Install & compatibility notes / 安装与兼容说明` section (excluded from the
in-app changelog) while this policy is active.

## Draft Release and publication

Run the staging workflow manually from `main`.

1. Open **Actions → Build draft release**.
2. Enter the exact version and full reviewed source commit SHA.
3. Wait for all Windows and macOS jobs.
4. Confirm the Draft Release is still unpublished.
5. Download and smoke-test the actual attached artifacts.
6. Compare every artifact with `SHA256SUMS.txt`.
7. Review the SBOM, dependency inventory, licenses, and release notes.
8. Keep this staging Release separate from the public Release. Publishing it also triggers the package workflow and may encounter same-name assets from the staging build.

For the public flow, confirm the `release` Environment allows the target tag and the nine [repository Actions secrets](release-checklist.md#one-time-repository-setup) are configured. Verify that the Release notes footer `[Source / 源码]` SHA and `[Full changelog / 完整变更]` `<new-tag>` match the exact release tag being published. A maintainer with release permissions can then create and publish a new Release with the reviewed tag, title, and notes. The `release` Environment applies its deployment rules with **Required reviewers** disabled.

The `release.published` event starts `.github/workflows/tag-release.yml` (Windows x64 WinUI on `windows-2022` and macOS `aarch64`/`x86_64`/`universal` on `macos-26` with Xcode 26.5). Pushing the tag alone does not start it. The workflow must not use `workflow_run` or `pull_request_target`, create Bot pull requests, or update the website manifest outside the verified publish step. Build jobs are read-only. Only the final asset-upload job receives `contents: write`.

The release should contain:

- Windows installer and Portable ZIP
- Apple silicon, Intel, and Universal macOS DMGs
- the two per-architecture macOS updater archives
- `SHA256SUMS.txt`
- `vPaste_<version>_release-metadata.zip` containing the SBOM,
  dependency/license inventory, third-party notices, GPL license, updater
  signatures, and the merged `latest.json` snapshot; that manifest is also
  published to the channel's website after verification
- GitHub source archives

This gives nine uploaded assets plus GitHub's two source archives. The workflow
appends an English-first bilingual direct-download table at the end of the Release notes,
above Assets, after verifying that all five manual-install packages are
uploaded. Re-running the helper replaces only its marked table and preserves
handwritten content, normalizing the language sections to English before Chinese.
Use the shared [Release Notes Format and Template](release-notes-template.md)
for both platform maintainers. English comes before Chinese; changes use
emoji-prefixed categories, bold feature names, and one-sentence descriptions.
Do not repeat the product/version in the body or add a Packages section. Put
`### ⚠️ Notes` / `### ⚠️ 注意事项` inside `## English` / `## 中文` only for
release-specific warnings or required actions, and keep standing notices
(unsigned Windows SmartScreen warning, Windows App Runtime 2.6.5+ /
`--main-ui=webview`, macOS compatibility, and rollback steps) in the separate
`## Install & compatibility notes / 安装与兼容说明` section after `## 中文` so
they do not repeat in the in-app changelog. Run
`npm run check:release-notes -- <path-to-notes.md>` before publishing.
The final download block is only a table, with no heading, explanatory text,
checksum links, or metadata links; those files remain in Assets.

Use punctuation outside bold labels, for example `**Windows fixes**: details`
and `**Windows 修复**：说明`. Do not write `**中文标题：**正文`: the punctuation
before the closing delimiter and adjacent body text prevent GitHub from treating
it as bold. The download-table helper normalizes unsafe list labels, while
preserving fenced/inline examples and already valid prose. Preview notes through
GitHub's Markdown renderer, for example:

```powershell
gh api markdown -f mode=gfm -f "text=**鼠标操作**：支持单击或双击粘贴"
```

Write actual English and Chinese user-facing changes rather than publishing only
generated PR titles. Original references may remain in a collapsed details block.
When repairing historical notes, preserve maintenance warnings and lifecycle
metadata; never rebuild, replace, or compact already published assets to change
the appearance of a Release page.

The helper recognizes the exact `## English` and `## 中文` headings, keeps
subsections within their language, and preserves shared notes and source links.
It does not translate single-language or unstructured notes. The managed download
table always comes last, after all handwritten sections.

To refresh the table and language order on an existing release, preview first:

```powershell
node scripts/update-release-downloads.mjs --repo Loxonl/vPaste-desktop --tag v<version>
node scripts/update-release-downloads.mjs --repo Loxonl/vPaste-desktop --tag v<version> --publish
```

For historical releases, the helper omits the Universal DMG row when that asset
does not exist. Both release workflows pass `--require-universal` so new releases
must provide all five manual-download packages before publishing the table.

Apply asset compaction only to new releases. The table can be added to older
releases without changing their packages, signatures, or checksums. WinGet
YAML remains in the Windows Actions artifact and local packaging output.

Submit WinGet metadata manually only after the corresponding Stable GitHub
Release packages have been attached and verified.

## Failure handling

If any quality gate or manual test fails:

1. record whether the failing Release is a private-stage Draft or an already published public Release;
2. preserve the failing installer log and exact artifact hash;
3. fix the source or packaging definition;
4. create a new RC version;
5. rebuild every affected artifact; and
6. repeat the full validation matrix.

Do not overwrite a public Release asset, retag a published version, or update
the website `latest.json` to an unverified package.

For installer diagnosis, use the Inno-generated setup log. Common checks are:

- confirm `package.json` and Tauri versions match;
- confirm `src-tauri/target/release/vPaste.exe` exists before using
  `-SkipAppBuild`;
- confirm the selected install directory is writable by the current user;
- confirm old vPaste tray processes have exited;
- confirm `SHA256SUMS.txt` was regenerated after the final package bytes; and
- confirm the build script used the pinned Inno compiler and translation.

If an update reaches users and installation fails, stop publishing the updater
manifest, keep the previous verified Release available, and ship a new patch
version. Never force-install or silently downgrade users.
