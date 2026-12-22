# Update Feed Publication and Client Update Behavior

This page covers how a published Release reaches the website and how the
desktop client installs updates and displays release notes.

## Channels

| Tag | Channel | Updater manifest | Release notes feed |
| --- | --- | --- | --- |
| `vX.Y.Z` | Stable | [stable/latest.json](https://vpaste.app/download/stable/latest.json) | [stable/changelog.json](https://vpaste.app/download/stable/changelog.json) |
| `vX.Y.Z-rc.N` | RC (testing) | [rc/latest.json](https://vpaste.app/download/rc/latest.json) | [rc/changelog.json](https://vpaste.app/download/rc/changelog.json) |

The channel comes from the tag, and the client built from that tag checks the
same channel (`VPASTE_UPDATE_CHANNEL`). A successful published-release workflow
updates both files under `download/<channel>/` after building, uploading and
verifying the packages. The Release page can appear before the workflow finishes.

`VPASTE_PUBLIC_UPDATE_FEED=1` is a compile-time env set by `tag-release.yml`
for published Releases so the built client checks the public feed. Private
Draft and normal local builds leave it unset, so the client reports "online
updates are not enabled" and never contacts production.

Debug builds keep using `VPASTE_DEBUG_UPDATE_ENDPOINT` for a locally signed
test feed. Do not point it at, or modify, the production manifests to simulate
an upgrade.

## Publication flow

`tag-release.yml` (job "Upload packages to published release") runs, in order:

1. Build, sign and notarize the platform packages; merge and validate the
   updater manifest fragments; verify every package signature locally.
2. Archive licenses, SBOM, detached signatures, and a manifest snapshot in
   `vPaste_<version>_release-metadata.zip`; keep the installer and updater
   packages directly downloadable. Generate checksums for the final public
   assets, upload them, and confirm the Release lists every package the manifest
   references. Normalize bilingual notes to `## English` before `## 中文`, then
   append or refresh the English-first table-only download block at the end of
   the Release notes, following the [shared format](release-notes-template.md).
   Existing handwritten content is preserved.
3. Read the current published Release body and its publication date. The
   website script uses the bilingual Markdown structure described below.
4. `scripts/publish-updater-manifest.mjs` runs these checks before publication.
   - rejects channel mismatches (Stable never publishes `-rc` versions, RC only
     publishes `-rc` versions);
   - compares each manifest entry with the staged package and its `.sig`;
   - downloads every referenced package **without credentials** and requires
     the exact staged size and SHA-256 (a 200 or HEAD response is not enough);
   - reads both channel files from the same commit of `Loxonl/vPaste-website@main`;
     rejects a newer remote version or a same-version package or signature swap;
   - creates one commit with the changed files and advances the branch by
     fast-forward only, so a concurrent publication fails with a conflict;
   - polls both public URLs anonymously for about 10 minutes, comparing the
     updater's version, URLs and signatures and the full structured changelog.

An identical rerun skips the commit and verifies both public files. An existing
manifest can receive its missing changelog or corrected notes in a changelog-only
commit. Validation failures and branch conflicts leave the branch unchanged.
A public verification timeout after a successful branch update leaves the commit
in place for a deployment check and rerun.

## Changelog format

`scripts/release-changelog.mjs` reads only the `## English` and `## 中文`
sections of the [release notes template](release-notes-template.md), discards
any subsequent top-level `##` section (including the standing
`## Install & compatibility notes / 安装与兼容说明` block), the managed download
table, `<!-- vpaste-changelog:ignore-start -->...<!-- vpaste-changelog:ignore-end -->`
blocks, collapsed `<details>` references, and footer links, and emits plain text
items. Each channel keeps up to 20 versions, deduplicated and sorted newest
first. The feed starts with the first publication using this workflow and grows
with subsequent releases. Each language needs at least one structured item per
release.

```json
{
  "schemaVersion": 1,
  "channel": "stable",
  "releases": [
    {
      "version": "2.0.0",
      "publishedAt": "2026-12-01T00:00:00Z",
      "preserveNoteOrder": true,
      "notes": {
        "en": [{ "type": "feature", "title": "Release notes", "text": "Read recent changes in vPaste" }],
        "zh": [{ "type": "feature", "title": "更新日志", "text": "在 vPaste 内查看近期版本变更" }]
      }
    }
  ]
}
```

The generator sets `preserveNoteOrder: true` on each new release in both the
snapshot and the channel feed. Each language keeps GitHub section and bullet
order, normally New features → Improvements → Fixes (plus `Notes` only when the
release has a specific breaking change or required upgrade action). A major
upgrade warning can lead under its own Notes heading. Standing notices (Windows
App Runtime, unsigned Windows SmartScreen warning, macOS compatibility, and
generic rollback steps) belong in `## Install & compatibility notes / 安装与兼容说明`
after `## 中文` and are excluded from `changelog.json`. Merging leaves older
releases untouched, so schema version 1 can contain both formats.

Item types are `note`, `feature`, `improvement`, and `fix`. The optional
`platform` value is `windows`, `macos`, or `linux`. A clearly scoped label
such as `WinUI 3 panel transparency` or `Windows installer` produces a
Windows-only item. Published Windows and macOS builds also embed a snapshot of
their own version from the Release event for offline use.

Before publishing a Release, run `npm run check:release-notes -- <notes-file>`
(`node scripts/release-changelog.mjs --check <notes-file>`). The pre-flight
check validates bilingual structure and fails if recurring standing notices are
placed under `## English` or `## 中文` `Notes`. During `tag-release.yml`
execution, the parser keeps strict structural boundaries without silently
deleting entries or aborting builds on heuristic matches—it logs a warning if a
standing notice is detected inside `Notes`.

## One-time setup

The workflow's own `GITHUB_TOKEN` cannot write to another repository, so the
website write needs its own credential. Without it, the publish step fails and
the website manifest stays unchanged.

1. Create a fine-grained token limited to `Loxonl/vPaste-website` with
   **Contents: read and write** and nothing else. Store it as the repository
   Actions secret `VPASTE_WEBSITE_RELEASE_TOKEN` under **Settings → Secrets and
   variables → Actions → Repository secrets**. It is passed only to the publish
   step and only sent to `api.github.com`. Never place it in source, artifacts,
   or logs. Replace it before it expires.
2. The token's owner must be allowed to push directly to the website's `main`
   branch (no rule that requires a pull request for that path).
3. Confirm how `Loxonl/vPaste-website` is deployed (it previously served
   GitHub Pages from the root of `main`). If the branch or folder changes,
   update `--branch` in `tag-release.yml`.
4. Release assets must be anonymously downloadable; otherwise the anonymous
   download check fails and nothing is published.

Because the successful published-release workflow updates its channel automatically, run the
manual validation in [release-checklist.md](release-checklist.md) on RC builds
before publishing a Stable Release.

## Recovering from a failed publication

- **Anonymous download mismatch or HTTP error:** fix the Release asset
  visibility or contents; never edit the manifest to point elsewhere. Re-run
  the job once the assets are correct.
- **"already points to newer":** a newer release is live. Do not force an older
  manifest; publish a new version instead.
- **"references different packages or signatures":** the same version was
  rebuilt. Bump to a new version rather than swapping packages under a
  published version.
- **"changed while publishing":** another publication won the race. Re-run
  after checking what the remote manifest now contains.
- **Public files did not update in time:** check website deployment and rerun.
- **Invalid changelog or missing bilingual entries:** correct the structured
  Release body or repair the existing website feed before retrying.

## Client behavior

- The first automatic check runs about 60 seconds after launch, then once 24
  hours after the last **successful** check. A failed check never records a
  successful check time; retries back off 15 minutes → 1 hour → 6 hours and
  reset after a success. A system clock moved backwards does not stop checks.
- Manifest checks time out after 20 seconds (10 seconds to connect). Package
  downloads may take up to 30 minutes but fail after 60 seconds without data.
- The internal `update_check_enabled` setting still gates automatic checks and
  cancels an automatic download when turned off; manual checks still work.
- Updates download silently. A package becomes **ready** only after it is fully
  downloaded, its minisign signature verifies, and it is written to the update
  cache and verified again from disk. Downloads, partial files, signature or
  disk failures never show the ready entry.
- The cache lives in `<app local data>/updates/`: `<version>/<package>` plus
  `pending.json` (version, signature, platform target, file name, size, date,
  notes). `pending.json` is replaced only after the package is complete, so an
  interrupted write keeps the previous valid cache. Older caches are removed
  once a newer one is committed or the app already runs that version.
- When ready, a round blue sync icon appears right of the settings button in
  the main panel; clicking it asks for confirmation before installing. Settings
  and the tray offer the same "Update and restart" action. All three use one backend operation lock, so only one check,
  download, or install runs at a time.
- Installing re-verifies the cached package first. Windows launches the cached
  Inno Setup installer with the existing silent arguments and exits only after
  it starts; macOS installs through the Tauri updater and restarts. If the
  installer cannot start, the verified package stays ready to retry; if the
  cache is missing or modified, it is discarded and the user is asked to check
  again.
- Windows restores a valid cache offline at launch. macOS needs one manifest
  check to rebuild the Tauri install object (a limitation of
  `tauri-plugin-updater` 2.10.1), so the ready icon returns after the first
  successful check; that check is not delayed by the 24-hour interval. While
  offline the cache is kept but not offered.
- Windows shows its existing "update ready" notification at most once per
  version, including across restarts. macOS adds no notification.
- Portable builds only report the new version and link to the Release page.

## Release notes in the client

- A profile without `last_seen_changelog_version` in `config.json` records its
  running version silently. On a later launch with a newer semantic version,
  vPaste prepares the notes asynchronously and opens a separate centered window.
  Dismissing it records the version and destroys the webview. Downgrades keep
  the newest acknowledged version.
- Settings → About → Release notes opens recent releases up to the running
  version. Startup shows the versions after the saved version through the
  running version. Both views start with the newest three and
  hide other platforms' items. Mac App Store builds hide GitHub release links.
- Older generators moved all Notes to the front. For an unmarked release that
  starts with Notes, the client moves them to the end in display order only,
  preserving relative order within Notes and among the remaining items. The
  original placement of an intentional warning cannot be inferred from those
  feeds. Already installed clients with the old sort still show Notes first
  until upgraded, even if the website feed is corrected.
- The client requests the channel changelog only with
  `VPASTE_PUBLIC_UPDATE_FEED=1` or a Debug endpoint. The request times out after
  five seconds. A validated response is cached in the local runtime data under
  `changelog/<channel>/changelog.json`. On failure, vPaste can use its cache and
  the embedded current-version snapshot. An empty history shows a local message
  and, where available, the Releases link.
- Debug builds accept `VPASTE_DEBUG_CHANGELOG_ENDPOINT` and can also use
  `changelog.json` beside `VPASTE_DEBUG_UPDATE_ENDPOINT`. With neither set,
  ordinary local builds make no changelog request. `npm run dev` exposes the
  synthetic scenarios through the Changelog card in `/__ui-lab` and at
  `/changelog` for standalone browser preview.
