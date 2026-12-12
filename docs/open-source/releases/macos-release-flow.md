# macOS Release Flow

Official releases provide separate Apple silicon (`aarch64`) and Intel (`x86_64`) packages, plus a download-only universal DMG that runs natively on both. All target macOS 11 Big Sur or newer (`MACOSX_DEPLOYMENT_TARGET=11.0`). Starting with v2.0.0, packaged macOS builds default to the native AppKit main panel and native menu bar menu while retaining `--main-ui=webview` as a per-launch fallback.

Both platform maintainers use the shared [release checklist](release-checklist.md)
and [Release Notes Format and Template](release-notes-template.md) for the same
English-first bilingual Release, rather than publishing generated PR titles alone.

The universal DMG is meant for website downloads. It has no updater archive and is not in `latest.json`: each slice of the universal binary reports its own architecture, so the first update moves an installed universal app onto the matching `darwin-aarch64` or `darwin-x86_64` package.

## Local package

Run on macOS:

```bash
npm ci
npm run build:macos
```

The local configuration uses ad-hoc identity `-` and disables updater artifacts. It is suitable for development smoke tests only; downloads will not have Developer ID trust or notarization. The first build installs pinned `dmgbuild` into `src-tauri/target/.macos-dmg-venv` using Python 3.10 or newer.

The installer artwork lives in `src-tauri/macos/dmg/background.svg`. Run `npm run generate:macos-dmg-background` after editing it to refresh the 1× and 2× PNG files. `layout.json` is the single source for the 660 × 400 point window, 128 point icons, and icon positions. The packaging script checks both PNG sizes and mounts each generated DMG to verify the app signature, Applications link, two-resolution background, and Finder layout records. Signed releases also validate the stapled ticket on the app inside the DMG.

## Official packages

Publishing a GitHub Release with a matching `v<version>` tag starts `.github/workflows/tag-release.yml`, including the `aarch64`, `x86_64`, and `universal` macOS matrix jobs running on `macos-26` with Xcode 26.5 (macOS SDK 26.5). Each macOS job:

1. Sets up Node.js (`24.11.1`), Python 3.12, and the pinned Rust toolchain (`1.91.1`) and target(s), synchronizes the release version and changelog snapshot from the tag, installs npm dependencies (`npm ci`), and verifies Xcode 26.5 / macOS SDK 26.5 (`DEVELOPER_DIR` and `SDKROOT`).
2. Imports a `Developer ID Application` certificate into an ephemeral keychain.
3. Writes the App Store Connect API key to an ephemeral runner file.
4. Runs `npm run build:macos-release` to build the Tauri app and updater archive for one architecture (the universal job builds both architectures with `SKIP_UPDATER=1`), signs the app, submits it for notarization, and staples the notarization result.
5. Installs pinned `dmgbuild` into `src-tauri/target/.macos-dmg-venv` if needed, builds the DMG from the notarized app with the shared Finder layout, signs the DMG with the same Developer ID identity, and verifies the mounted contents.
6. Verifies the Mach-O slice(s) with `lipo` and `vtool` (`minos 11.0` and `sdk 26.5`), then validates the app and DMG with `codesign`, Gatekeeper `spctl`, and `xcrun stapler validate`.
7. Stages the DMG (plus the `.app.tar.gz`, `.app.tar.gz.sig`, and `latest.macos-<arch>.json` updater manifest fragment for `aarch64` and `x86_64`), generates `SHA256SUMS.txt`, and uploads the job artifact.
8. Removes the temporary keychain and key files even if the build fails.

## Expected assets

For both `aarch64` and `x86_64`:

- Signed and notarized `.dmg`
- `.app.tar.gz` updater package
- Matching `.app.tar.gz.sig`

For `universal`: a signed and notarized `.dmg` only.

Detached `.sig` files are build outputs archived in the shared release-metadata ZIP, not separate public download entries. The shared Release also contains `SHA256SUMS.txt`, `vPaste_<version>_release-metadata.zip` (licenses, SBOM, dependency inventory, updater signatures and manifest snapshot), and GitHub-generated source archives. See the [Windows Packaging Runbook](windows-packaging-runbook.md#draft-release-and-publication) for the complete cross-platform asset list.

The workflow merges and validates the Windows and macOS manifest fragments locally, then attaches packages to the already published Release. After anonymous package verification, it publishes the channel's website `latest.json` and `changelog.json` (Stable or RC, from the tag); see [update-feed-publication.md](update-feed-publication.md). Keep GitHub's immutable Release setting disabled while attaching assets after publication.

Do not publish a package that requires users to remove quarantine or bypass Gatekeeper. Those commands are only useful when testing a package built locally from trusted source.
