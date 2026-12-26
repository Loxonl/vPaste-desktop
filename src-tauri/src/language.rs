//! Reuse the WebView packs in native controls. English source text is the key;
//! simplified Chinese keeps its own native wording in nativeChinese.json, and
//! macOS adds its own labels and platform wording from nativeChineseMac.json.
use serde_json::Value;
use std::{collections::HashMap, sync::LazyLock};

static PACKS: LazyLock<HashMap<String, Value>> = LazyLock::new(|| {
    let keys: HashMap<String, String> =
        serde_json::from_str(include_str!("../../src/lang/nativeKeys.json")).unwrap();
    [
        include_str!("../../src/lang/locales/zh-Hant.json"),
        include_str!("../../src/lang/locales/ja.json"),
        include_str!("../../src/lang/locales/es.json"),
        include_str!("../../src/lang/locales/pt.json"),
        include_str!("../../src/lang/locales/ko.json"),
        include_str!("../../src/lang/locales/fr.json"),
        include_str!("../../src/lang/locales/de.json"),
    ]
    .into_iter()
    .map(|source| {
        let mut pack: Value = serde_json::from_str(source).unwrap();
        for (label, key) in &keys {
            pack["native"][label] = pack["translations"][key].clone();
        }
        (pack["code"].as_str().unwrap().to_owned(), pack)
    })
    .chain([(
        "Chinese".to_owned(),
        serde_json::json!({"native": chinese_labels()}),
    )])
    .collect()
});

fn chinese_labels() -> HashMap<String, String> {
    let sources = [
        include_str!("../../src/lang/nativeChinese.json"),
        #[cfg(target_os = "macos")]
        include_str!("../../src/lang/nativeChineseMac.json"),
    ];
    sources
        .into_iter()
        .flat_map(|source| serde_json::from_str::<HashMap<String, String>>(source).unwrap())
        .collect()
}

pub fn native_code(preference: &str) -> &'static str {
    let code = crate::config::resolve_language(preference);
    PACKS.get_key_value(&code).map_or("English", |(key, _)| key)
}

pub fn labels(code: &str) -> &'static Value {
    PACKS
        .get(code)
        .map(|pack| &pack["native"])
        .unwrap_or(&Value::Null)
}

/// 按指定语言偏好（支持 `"system"`）查找英文 key 对应的多语言文案，未命中时回退英文原文。
pub fn translate(preference: &str, english: &str) -> String {
    let code = native_code(preference);
    labels(code)[english].as_str().unwrap_or(english).to_owned()
}

/// 按指定语言偏好查找模板文案并替换 `{placeholder}` 占位符。
pub fn translate_with(preference: &str, english: &str, replacements: &[(&str, &str)]) -> String {
    let mut text = translate(preference, english);
    for (token, value) in replacements {
        text = text.replace(token, value);
    }
    text
}

/// 按当前已保存的语言偏好查找多语言文案。
pub fn translate_current(english: &str) -> String {
    translate(&crate::config::current_language_preference(), english)
}

/// 按当前已保存的语言偏好查找模板文案并替换占位符。
pub fn translate_current_with(english: &str, replacements: &[(&str, &str)]) -> String {
    translate_with(
        &crate::config::current_language_preference(),
        english,
        replacements,
    )
}

/// 判断给定文本是否命中某英文 key 在任意内置语言中的译文（含英文原文）。
pub fn matches_any_translation(text: &str, english: &str) -> bool {
    if text.contains(english) {
        return true;
    }
    PACKS
        .values()
        .filter_map(|pack| pack["native"][english].as_str())
        .any(|translated| !translated.is_empty() && text.contains(translated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_labels_reuse_webview_translations() {
        for code in ["Chinese", "zh-Hant", "ja", "es", "pt", "ko", "fr", "de"] {
            if code != "Chinese" {
                assert_eq!(
                    labels(code)["Settings"],
                    PACKS[code]["translations"]["tray.settings"]
                );
            }
            assert_ne!(labels(code)["Pin"], labels(code)["Add favorite"]);
            assert!(labels(code)
                .as_object()
                .unwrap()
                .values()
                .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())));
        }
        assert_eq!(labels("Chinese")["Settings"], "设置");
        assert!(labels("Unknown").is_null());
        assert!(labels("English").is_null());
        assert!(labels("Chinese")["Missing"].is_null());
        // WinUI 与 macOS 简中统一使用「全部」，与 WebView 保持三端一致。
        assert_eq!(labels("Chinese")["All"], "全部");
        assert_eq!(translate("English", "vPaste Settings"), "vPaste Settings");
        assert_eq!(translate("Chinese", "vPaste Settings"), "vPaste 设置");
        assert_eq!(translate("zh-Hant", "vPaste Settings"), "vPaste 設定");
        assert_eq!(translate("ja", "vPaste Settings"), "vPaste 設定");
        assert_eq!(translate("es", "vPaste Settings"), "Ajustes de vPaste");
        assert_eq!(translate("pt", "vPaste Settings"), "Ajustes do vPaste");
        assert_eq!(
            translate_with(
                "ja",
                "Paste queue holds up to {capacity} items",
                &[("{capacity}", "20")]
            ),
            "貼り付けキューの上限は 20 件です"
        );
        assert!(matches_any_translation(
            "O conteúdo excede o limite seguro de tamanho e não pode ser processado",
            "Content exceeds the safe size limit and cannot be processed"
        ));
    }

    #[test]
    fn native_singular_ages_use_pack_wording() {
        assert_eq!(labels("es")["1mo ago"], "hace 1 mes");
        assert_eq!(labels("pt")["1y ago"], "há 1 ano");
        assert_eq!(labels("ko")["1mo ago"], "1개월 전");
        assert_eq!(labels("fr")["1y ago"], "Il y a 1 an");
        assert_eq!(labels("de")["1y ago"], "Vor 1 J.");
    }

    #[test]
    fn new_languages_resolve_regions_and_keep_native_fallbacks() {
        for (locale, code, settings) in [
            ("ko-KR", "ko", "vPaste 설정"),
            ("fr-CA", "fr", "Paramètres de vPaste"),
            ("de_CH.UTF-8", "de", "vPaste-Einstellungen"),
        ] {
            assert_eq!(native_code(locale), code);
            assert_eq!(translate(locale, "vPaste Settings"), settings);
            assert_eq!(
                translate(locale, "Unlisted runtime error"),
                "Unlisted runtime error"
            );
            let formatted = translate_with(
                locale,
                "Paste queue holds up to {capacity} items",
                &[("{capacity}", "20")],
            );
            assert!(formatted.contains("20"));
            assert!(!formatted.contains("{capacity}"));
        }
        assert_eq!(translate("it-IT", "vPaste Settings"), "vPaste Settings");
    }
}
