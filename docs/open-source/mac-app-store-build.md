# Mac App Store build

The Mac App Store edition is a separate compile time variant of vPaste. It checks the public App Store listing for Apple ID `6824847075` and sends the user to the App Store application to install an update. The direct DMG edition keeps its signed in-app updater. The build command creates a signed `.pkg` for App Store Connect; it does not upload it.

The App Store edition requires macOS 13 or later because its sandboxed background service and login item use `SMAppService`. The direct DMG edition continues to support macOS 11 or later.

The App Store sandbox uses a separate application data container. When moving from the DMG edition, export history in the old app and import it in the App Store edition; the build does not migrate history automatically.

## Prerequisites

- macOS with Xcode command line tools, Node 24, npm 11, Rust 1.91.1, and both `aarch64-apple-darwin` and `x86_64-apple-darwin` targets.
- An **Apple Distribution** signing certificate and a **Mac Installer Distribution** signing certificate in the build keychain. The installer identity may appear as `3rd Party Mac Developer Installer:` in Keychain Access.
- A **Mac App Store** provisioning profile for bundle ID `com.loxonl.vpaste` and the same Apple Team ID as the signing certificate.
- The App Store Connect listing with Apple ID `6824847075`. The listing must be publicly available before the in-app lookup can report a newer version.

## Build

Set these variables in the build shell (keep the profile and signing keys outside the repository):

```sh
export APP_STORE_TEAM_ID='YOURTEAMID'
export APP_STORE_PROFILE='/absolute/path/to/vPaste_App_Store.provisionprofile'
export APP_STORE_APP_SIGNING_IDENTITY='Apple Distribution: Your Name (YOURTEAMID)'
export APP_STORE_INSTALLER_SIGNING_IDENTITY='Mac Installer Distribution: Your Name (YOURTEAMID)'
export APP_STORE_COPYRIGHT='Copyright 2026 Your Name'
export APP_STORE_USES_NON_EXEMPT_ENCRYPTION=false
npm ci
npm run build:macos-app-store
```

`VPASTE_APP_STORE_ID` defaults to `6824847075`; set it explicitly only if the App Store Connect item changes. Set `APP_STORE_USES_NON_EXEMPT_ENCRYPTION` to the value appropriate for the app's actual export-compliance declaration. The signed result is `src-tauri/target/app-store-build/vPaste_<version>_mac_app_store.pkg`, or the path in `OUTPUT_PATH`.

Before packaging, match the marketing version to the macOS version record in App Store Connect and check the last uploaded build number. Tauri defaults both `CFBundleShortVersionString` and `CFBundleVersion` to the release version. Set `APP_STORE_BUNDLE_VERSION` (one to three dot-separated integers, such as a monotonically increasing build number) before running `npm run build:macos-app-store` so `scripts/prepare-macos-app-store.mjs` writes `bundle.macOS.bundleVersion` prior to signing. Re-running with the same build number will be rejected by App Store Connect.

The command checks the provisioning profile, signs the sandboxed app and installer, verifies both signatures, and ensures the background service LaunchAgent remains bundled for onboarding. It disables updater archives, the direct feed, and the Tauri updater plugin for this edition. The app uses a separate `mac-app-store` Cargo feature and temporarily removes the macOS private API feature from its build manifest, then restores the direct edition's manifest. The App Store listing lookup uses the Mac's region and treats a missing or unavailable listing as a check error.

## GitHub Actions

The [Build Mac App Store package](../../.github/workflows/mac-app-store.yml) workflow supports two triggers:

- **Manual (`workflow_dispatch`, `main` only)**: restricted at both the job `if:` condition (`github.ref == 'refs/heads/main'`) and checkout verification (`HEAD` must be an ancestor of `origin/main`) so arbitrary branches cannot access signing secrets. Optionally specify `version` (`X.Y.Z`, defaults to `package.json`), `build_number` (`CFBundleVersion`, defaults to `github.run_number`), and `delivery_mode` (`package_only`, `validate_only`, or `upload`; defaults to `package_only`).
- **Tag push (`v*`, excluding `-rc.*`)**: runs for stable `vX.Y.Z` tags on `main` in `package_only` mode (never auto-uploads to App Store Connect).

Both paths use the `release` environment, build the universal app on `macos-26`, verify `Info.plist`, provisioning profile, entitlements, architectures, and binary markers, and save the signed `.pkg` as the `mac-app-store-vX.Y.Z-build-<build_number>` GitHub Actions artifact for seven days. When `delivery_mode` is `validate_only` or `upload`, the workflow runs `scripts/upload-macos-app-store.sh` (`xcrun altool --validate-app` and, for `upload`, `--upload-app`) and deletes the temporary API key file in `if: always()`. The existing Developer ID DMG workflow is separate.

Configure these five signing secrets under **Settings → Environments → release** (or repository secrets, if shared) in the target repository. Restrict access to approved release tags and reviewers.

| Name | Value |
| --- | --- |
| `APP_STORE_APP_CERTIFICATE_BASE64` | Base64 contents of the `.p12` containing the **Apple Distribution** certificate and private key. |
| `APP_STORE_APP_CERTIFICATE_PASSWORD` | Password used when exporting that `.p12`. |
| `APP_STORE_INSTALLER_CERTIFICATE_BASE64` | Base64 contents of the `.p12` containing the **Mac Installer Distribution** certificate and private key. |
| `APP_STORE_INSTALLER_CERTIFICATE_PASSWORD` | Password used when exporting that `.p12`. |
| `APP_STORE_PROFILE_BASE64` | Base64 contents of the Mac App Store distribution `.provisionprofile` for `com.loxonl.vpaste`. |

If you want to use `delivery_mode: validate_only` or `upload` (instead of downloading the `.pkg` artifact and uploading manually with Apple Transporter), also configure these three App Store Connect API Key secrets in the `release` environment:

| Name | Value |
| --- | --- |
| `APP_STORE_CONNECT_API_KEY_ID` | App Store Connect API Key ID (8-20 ASCII alphanumeric characters). |
| `APP_STORE_CONNECT_API_ISSUER_ID` | App Store Connect API Issuer ID (UUID). |
| `APP_STORE_CONNECT_API_KEY_BASE64` | Base64 contents of the `AuthKey_<KEY_ID>.p8` private key file. |

Use protected files and pipe single-line Base64 directly into `gh secret set NAME --env release --repo OWNER/REPO` on standard input. Supply the two passwords separately using secure input without Base64 encoding. Keep values out of clipboard history, logs, shell arguments and the repository. The workflow currently passes passwords to macOS security tools through process arguments on the temporary runner. Review this exposure before enabling signing.

Configure these three settings as **Actions variables** in the `release` environment (the workflow reads `vars.<NAME> || secrets.<NAME>`, so existing values stored in `secrets.*` are also accepted):

| Name | Value |
| --- | --- |
| `APP_STORE_TEAM_ID` | The ten-character Apple Developer Team ID used by both certificates and the profile. |
| `APP_STORE_COPYRIGHT` | The copyright notice to put in the app's About panel, for example `2026 罗翔`. |
| `APP_STORE_USES_NON_EXEMPT_ENCRYPTION` | `true` or `false`, matching the app's export-compliance declaration. |

`VPASTE_APP_STORE_ID` is optional (`vars.VPASTE_APP_STORE_ID || secrets.VPASTE_APP_STORE_ID`) and defaults to `6824847075`.

The workflow discovers the signing identity names from the imported certificates. Existing `APPLE_CERTIFICATE` / Developer ID secrets are for the direct DMG build and cannot sign the App Store package. A successful run produces the `mac-app-store-vX.Y.Z-build-<build_number>` artifact. A successful local build or Actions artifact still needs signed sandbox testing before submission.

Install and exercise the signed build on a clean test Mac before submission, including clipboard capture, paste Accessibility permission, global shortcuts, background service approval, file import/export, and App Store handoff. App Store review and release availability cannot be verified by local packaging alone.
