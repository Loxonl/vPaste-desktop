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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_labels_reuse_webview_translations() {
        for code in ["Chinese", "zh-Hant", "ja", "es", "pt"] {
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
        // macOS keeps its platform wording on top of the shared table.
        let all = if cfg!(target_os = "macos") {
            "全部"
        } else {
            "所有"
        };
        assert_eq!(labels("Chinese")["All"], all);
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
            for code in ["Chinese", "zh-Hant", "ja", "es", "pt"] {
                if code == "Chinese" && !cfg!(target_os = "macos") {
                    continue;
                }
                assert!(labels(code)[english].is_string(), "{code}: {english}");
            }
        }
    }
}
