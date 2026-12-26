//! Resolve system preferences for new configs and explicit follow-system mode.

pub const CHINESE: &str = "Chinese";
pub const ENGLISH: &str = "English";

/// Default UI language derived from the system's ordered language preferences.
/// Falls back to English when nothing supported is found.
pub fn default_language() -> String {
    language_for_locales(preferred_locales())
        .unwrap_or(ENGLISH)
        .to_string()
}

/// Returns the first supported language in preference order.
///
/// Matching uses the primary language subtag (`ja-JP`, `pt_BR.UTF-8` ...).
/// Chinese honors an explicit `Hant`/`Hans` script first, then treats TW/HK/MO
/// regions as Traditional. Unsupported entries are skipped so that, for example,
/// `["it-IT", "zh-Hans-CN"]` selects Chinese rather than English.
/// Keep in sync with `localeCode` in `src/lang/index.ts`.
pub fn language_for_locales<I, S>(locales: I) -> Option<&'static str>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    locales.into_iter().find_map(|locale| {
        let locale = locale.as_ref().trim().to_ascii_lowercase();
        let mut parts = locale.split(['.', '@']).next()?.split(['-', '_']);
        match parts.next()? {
            "zh" => {
                let region = parts.clone().any(|part| matches!(part, "tw" | "hk" | "mo"));
                let script = parts.find(|part| matches!(*part, "hant" | "hans"));
                Some(if script == Some("hant") || (script.is_none() && region) {
                    "zh-Hant"
                } else {
                    CHINESE
                })
            }
            "ja" => Some("ja"),
            "es" => Some("es"),
            "pt" => Some("pt"),
            "ko" => Some("ko"),
            "fr" => Some("fr"),
            "de" => Some("de"),
            "en" => Some(ENGLISH),
            _ => None,
        }
    })
}

/// POSIX locale precedence: the first non-empty of `LC_ALL`, `LC_MESSAGES`,
/// `LANG`. An empty variable counts as unset, so it does not hide later ones.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn first_env_locale(get: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|name| get(name))
        .find(|value| !value.trim().is_empty())
}

#[cfg(not(target_os = "windows"))]
fn env_locale() -> Option<String> {
    first_env_locale(|name| std::env::var(name).ok())
}

#[cfg(target_os = "macos")]
fn preferred_locales() -> Vec<String> {
    // Apps launched from Finder/Launchpad usually receive no LANG/LC_* at all,
    // so the Mac's ordered "Preferred Languages" list is the reliable source.
    let preferred = mac_preferred_languages();
    if !preferred.is_empty() {
        return preferred;
    }
    env_locale().into_iter().collect()
}

#[cfg(target_os = "macos")]
fn mac_preferred_languages() -> Vec<String> {
    use cocoa::base::{id, nil};
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::CStr;

    unsafe {
        let languages: id = msg_send![class!(NSLocale), preferredLanguages];
        if languages == nil {
            return Vec::new();
        }
        let count: usize = msg_send![languages, count];
        (0..count)
            .filter_map(|index| {
                let language: id = msg_send![languages, objectAtIndex: index];
                if language == nil {
                    return None;
                }
                let bytes: *const std::ffi::c_char = msg_send![language, UTF8String];
                if bytes.is_null() {
                    return None;
                }
                Some(CStr::from_ptr(bytes).to_string_lossy().into_owned())
            })
            .collect()
    }
}

#[cfg(target_os = "windows")]
fn preferred_locales() -> Vec<String> {
    use windows::core::PWSTR;
    use windows::Win32::Globalization::{
        GetUserDefaultLocaleName, GetUserPreferredUILanguages, MUI_LANGUAGE_NAME,
    };

    let (mut count, mut size) = (0_u32, 0_u32);
    let mut ui = Vec::new();
    // SAFETY: the first call only reports the size; the second writes at most `size` u16s.
    if unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, PWSTR::null(), &mut size)
    }
    .is_ok()
    {
        ui.resize(size as usize, 0);
        let buffer = PWSTR(ui.as_mut_ptr());
        if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buffer, &mut size) }
            .is_err()
        {
            ui.clear();
        }
    }
    let mut buffer = [0_u16; 85];
    let len = unsafe { GetUserDefaultLocaleName(&mut buffer) };
    let format = (len > 1).then(|| String::from_utf16_lossy(&buffer[..(len as usize - 1)]));
    windows_locales(&ui, format)
}

/// Windows display languages (a double-NUL list) first, then the regional format
/// as the previous, still reliable fallback.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn windows_locales(ui: &[u16], format: Option<String>) -> Vec<String> {
    String::from_utf16_lossy(ui)
        .split('\0')
        .filter(|language| !language.is_empty())
        .map(str::to_owned)
        .chain(format)
        .collect()
}

/// 解析非 Windows/macOS 环境的 POSIX 语言偏好：
/// 优先使用冒号分隔的 `LANGUAGE` 列表（忽略空项与 `C`/`POSIX`），
/// 再回退到 `LC_ALL`、`LC_MESSAGES`、`LANG` 中首个非空项。
#[cfg_attr(any(target_os = "windows", target_os = "macos"), allow(dead_code))]
pub fn env_preferred_locales(get: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let mut locales = Vec::new();
    if let Some(list) = get("LANGUAGE") {
        for entry in list.split(':') {
            let trimmed = entry.trim();
            if trimmed.is_empty()
                || trimmed.eq_ignore_ascii_case("c")
                || trimmed.eq_ignore_ascii_case("posix")
            {
                continue;
            }
            locales.push(trimmed.to_string());
        }
    }
    if let Some(fallback) = first_env_locale(get) {
        locales.push(fallback);
    }
    locales
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn preferred_locales() -> Vec<String> {
    env_preferred_locales(|name| std::env::var(name).ok())
}

#[cfg(test)]
mod tests {
    use super::{
        env_preferred_locales, first_env_locale, language_for_locales, windows_locales, CHINESE,
    };

    #[test]
    fn windows_prefers_display_languages_over_regional_format() {
        let ui: Vec<u16> = "ja-JP\0it-IT\0\0".encode_utf16().collect();
        let locales = windows_locales(&ui, Some("en-US".into()));
        assert_eq!(locales, ["ja-JP", "it-IT", "en-US"]);
        assert_eq!(language_for_locales(&locales), Some("ja"));
        // Unsupported display languages still fall back to the regional format.
        let ui: Vec<u16> = "it-IT\0\0".encode_utf16().collect();
        assert_eq!(
            language_for_locales(windows_locales(&ui, Some("zh-TW".into()))),
            Some("zh-Hant")
        );
        assert_eq!(windows_locales(&[], None), Vec::<String>::new());
    }

    #[test]
    fn follows_first_supported_preferred_language() {
        assert_eq!(
            language_for_locales(["zh-Hans-CN", "en-CN"]),
            Some("Chinese")
        );
        assert_eq!(
            language_for_locales(["en-US", "zh-Hans-CN"]),
            Some("English")
        );
        assert_eq!(language_for_locales(["zh-Hans-HK"]), Some(CHINESE));
        assert_eq!(language_for_locales(["zh-MO"]), Some("zh-Hant"));
        assert_eq!(language_for_locales(["it", "pt_BR"]), Some("pt"));
        assert_eq!(language_for_locales(["es-MX"]), Some("es"));
        assert_eq!(language_for_locales(["zh_TW.UTF-8"]), Some("zh-Hant"));
        assert_eq!(
            language_for_locales(["it-IT", "zh-Hant-TW", "en"]),
            Some("zh-Hant")
        );
        assert_eq!(language_for_locales(["ja-JP", "en-JP"]), Some("ja"));
    }

    #[test]
    fn new_language_regions_follow_preference_order() {
        for (code, locales) in [
            ("ko", ["ko-KR", "ko_KR.UTF-8", "KO"]),
            ("fr", ["fr-FR", "fr-CA", "fr_CH.UTF-8"]),
            ("de", ["de-DE", "de-AT", "de_CH.UTF-8@euro"]),
        ] {
            for locale in locales {
                assert_eq!(language_for_locales(["it-IT", locale, "en-US"]), Some(code));
                assert_eq!(language_for_locales(["ja-JP", locale]), Some("ja"));
                let posix = env_preferred_locales(|name| {
                    (name == "LANGUAGE").then(|| format!("C:it_IT:{locale}:en_US"))
                });
                assert_eq!(language_for_locales(posix), Some(code));
                let ui: Vec<u16> = format!("{locale}\0\0").encode_utf16().collect();
                assert_eq!(
                    language_for_locales(windows_locales(&ui, Some("en-US".into()))),
                    Some(code)
                );
            }
        }
    }

    #[test]
    fn unsupported_or_empty_preferences_make_no_decision() {
        assert_eq!(language_for_locales(["zha", "eng"]), None);
        assert_eq!(language_for_locales(["it-IT", "", "C.UTF-8"]), None);
        assert_eq!(language_for_locales(Vec::<String>::new()), None);
    }

    fn lookup(vars: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    }

    #[test]
    fn empty_env_variable_does_not_hide_later_ones() {
        assert_eq!(
            first_env_locale(lookup(&[("LC_ALL", ""), ("LANG", "zh_CN.UTF-8")])),
            Some("zh_CN.UTF-8".to_string())
        );
        assert_eq!(
            first_env_locale(lookup(&[
                ("LC_ALL", "  "),
                ("LC_MESSAGES", "en_US.UTF-8"),
                ("LANG", "zh_CN.UTF-8"),
            ])),
            Some("en_US.UTF-8".to_string())
        );
        assert_eq!(first_env_locale(lookup(&[("LANG", "")])), None);
    }

    #[test]
    fn env_precedence_is_not_a_preference_list() {
        // LC_ALL overrides LANG even when only LANG names a supported language.
        assert_eq!(
            first_env_locale(lookup(&[
                ("LC_ALL", "it_IT.UTF-8"),
                ("LANG", "zh_CN.UTF-8")
            ])),
            Some("it_IT.UTF-8".to_string())
        );
    }

    #[test]
    fn posix_language_list_takes_priority_and_skips_c_and_empty_entries() {
        let locales = env_preferred_locales(lookup(&[
            ("LANGUAGE", ":C:POSIX:it_IT:zh_TW:en_US"),
            ("LANG", "zh_CN.UTF-8"),
        ]));
        assert_eq!(locales, ["it_IT", "zh_TW", "en_US", "zh_CN.UTF-8"]);
        assert_eq!(language_for_locales(&locales), Some("zh-Hant"));

        let fallback = env_preferred_locales(lookup(&[
            ("LANGUAGE", "  :C:POSIX"),
            ("LC_MESSAGES", "ja_JP.UTF-8"),
        ]));
        assert_eq!(fallback, ["ja_JP.UTF-8"]);
        assert_eq!(language_for_locales(&fallback), Some("ja"));
    }
}
