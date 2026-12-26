# Language packs

In Settings → General → Language, choose **Follow system** or a language by its own name.

| Display name | Saved code |
| --- | --- |
| English | `English` |
| 简体中文 | `Chinese` |
| 繁體中文 | `zh-Hant` |
| 日本語 | `ja` |
| 한국어 | `ko` |
| Français | `fr` |
| Deutsch | `de` |
| Español | `es` |
| Português | `pt` |

New installations default to **Follow system** (`system`), matching theme mode. With **Follow system**, vPaste checks the system language preferences at startup.
For Chinese, an explicit script tag takes priority. `zh-Hans` selects 简体中文 and `zh-Hant` selects 繁體中文.
The first supported system preference wins. Unsupported system preferences and missing WebView strings fall back to English.
Korean, French and German match their primary language subtag, including regional preferences
such as `ko-KR`, `fr-CA`, `fr-CH`, `de-AT` and `de-CH`, and POSIX forms such as `de_CH.UTF-8`.
Previously saved choices stay selected. Release descriptions use the published Chinese or English notes.

## Update a translation

1. Start a focused branch from `main`. Find the key in [en-US.ts](../../src/lang/locales/en-US.ts).
   Edit the matching entry in [src/lang/locales](../../src/lang/locales). For example,
   `"menu.pastePlainText": "Pegar sin formato"` in `es.json` means paste without formatting.
   Keep copy, paste, pin and favorite distinct. Preserve names, shortcuts, newlines and every placeholder, including repeated parameters.
2. Check [nativeKeys.json](../../src/lang/nativeKeys.json). A native label listed there uses the same WebView key.
   For a native-only control, edit its English lookup string's value in the pack's `native` object.
   Simplified Chinese native text is in [nativeChinese.json](../../src/lang/nativeChinese.json); macOS-only labels and
   macOS wording are in [nativeChineseMac.json](../../src/lang/nativeChineseMac.json).
   Keep accessible names and tooltips in sync.
3. Run the checks below. Include the affected surfaces, examples, results and untested platforms in the PR.
   Use synthetic records and keep screenshots local.

## Add a native label

Write the English text once in the control: `Text(L"Pin")` in WinUI or `PanelLanguage.text("Pin")` on macOS.
Native Rust code returns the English text as its message. Then add the label to every table above.
When one English word needs two translations, use a distinct key and pass the visible English text as the second argument,
as in `Text(L"Next item", L"Next")`. Put changing values in placeholders such as `{count}`.
English uses an empty table, and a missing key shows its English text.
`npm run check:languages` fails when a label lacks a translation or a control picks between two languages itself.

## Add a built-in language

Copy `src/lang/locales/es.json` to a new stable language code such as `it.json`.
Set `code` to `it`, set `name` and `nativeName` to `Italiano`, then translate both dictionaries.
Keep the name free of flags and region suffixes. Distinguish scripts where needed.
Import the file in [src/lang/index.ts](../../src/lang/index.ts) and add it to `LANGUAGE_PACKS`.
Include the file in [language.rs](../../src-tauri/src/language.rs) and add its primary subtag to
[system_language.rs](../../src-tauri/src/config/system_language.rs).
Add locale cases, the expected name and a narrow-window sample in the language and copy-review tests.
When adding a feature key, update all built-in packs together.

## Verify locally

```sh
npm ci
npm run check:languages
npm run check:styles
npm run build
npm run test:unit
npx playwright test copy-review clipboard-delete settings.spec.ts english-layout
cargo test --manifest-path src-tauri/Cargo.toml language -- --test-threads=1
```

`npm run check:languages` checks missing and extra keys, empty strings, parameters, native labels in the C++, Swift and Rust sources, shared native references and locale matching.
It runs as part of `npm run check:ui`. For interactive review run `npm run dev` and open
`/__settings-preview?lang=zh-Hant&theme=light`. Check 640 × 520 and 720 × 700, light and dark,
normal and reduced motion, the language menu, long text and both cleanup dialogs.
In a disposable desktop profile also check card actions, tray, onboarding and the paste queue.
Switch twice, restart, verify the saved choice and try the native panel and `--main-ui=webview`.
Keep source, automated tests and real-device results separate.

## Local runtime overrides

The existing WebView loader scans `<app-runtime-dir>/lang/*.json` when a window loads.
The macOS tray also reads this directory. Invalid JSON is skipped and logged.
Use a distinct stable code for a separate option. An existing code overrides that pack's keys.
The native panels use compiled translations. No download or update service is required.

```json
{
  "code": "my-local-pack",
  "name": "My local pack",
  "nativeName": "My local pack",
  "translations": {
    "common.search": "Find",
    "settings.tabs.general": "General"
  }
}
```
