//! Reuse the WebView packs in native controls. Existing bilingual controls supply
//! their own English fallback and simplified Chinese labels.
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
    ]
    .into_iter()
    .map(|source| {
        let mut pack: Value = serde_json::from_str(source).unwrap();
        for (label, key) in &keys {
            pack["native"][label] = pack["translations"][key].clone();
        }
        (pack["code"].as_str().unwrap().to_owned(), pack)
    })
    .collect()
});

pub fn native_code(preference: &str) -> &'static str {
    let code = crate::config::resolve_language(preference);
    if code == "Chinese" {
        return "Chinese";
    }
    PACKS.get_key_value(&code).map_or("English", |(key, _)| key)
}

pub fn labels(code: &str) -> &'static Value {
    PACKS
        .get(code)
        .map(|pack| &pack["native"])
        .unwrap_or(&Value::Null)
}

pub fn translation(code: &str, key: &str) -> Option<&'static str> {
    PACKS.get(code)?["translations"][key]
        .as_str()
        .filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_labels_reuse_webview_translations() {
        for code in ["zh-Hant", "ja", "es", "pt"] {
            assert_eq!(
                labels(code)["Settings"].as_str(),
                translation(code, "tray.settings")
            );
            assert_ne!(labels(code)["Pin"], labels(code)["Add favorite"]);
            assert!(labels(code)
                .as_object()
                .unwrap()
                .values()
                .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())));
        }
        assert!(labels("Unknown").is_null());
    }

    #[test]
    fn native_singular_ages_and_original_english_messages() {
        assert_eq!(labels("es")["1mo ago"], "hace 1 mes");
        assert_eq!(labels("pt")["1y ago"], "há 1 ano");
        let swift = include_str!("../native-panel/NativePanelController.swift");
        for english in [
            "Could not preview this item. {error}",
            "Could not open tab editor: {error}",
        ] {
            assert!(swift.contains(&format!("\"{english}\"")), "{english}");
            for code in ["zh-Hant", "ja", "es", "pt"] {
                assert!(labels(code)[english].is_string(), "{code}: {english}");
            }
        }
    }
}
