//! macOS 隐私忽略应用匹配的跨平台纯逻辑（供 macOS 运行时与 Windows/macOS 单元测试共用）。
use std::sync::OnceLock;

use super::AppSourceOption;

/// 供 `.app` 文件选择归一化时使用的运行中应用候选项。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunningAppCandidate {
    pub bundle_id: String,
    pub bundle_path: String,
    pub is_regular: bool,
    pub option: AppSourceOption,
}

/// 去除应用名称首尾空白、空字符以及不区分大小写的 `.app` 后缀。
pub(crate) fn clean_app_source(name: &str) -> String {
    let mut value = name.trim_matches(|ch: char| ch.is_whitespace() || ch == '\0');
    while value.len() >= 4 && value.as_bytes()[value.len() - 4..].eq_ignore_ascii_case(b".app") {
        value = value[..value.len() - 4].trim_matches(|ch: char| ch.is_whitespace() || ch == '\0');
    }
    value.to_string()
}

/// 从 `NSURL.lastPathComponent` 提取并清洗兜底的 `.app` 文件名。
pub(crate) fn clean_app_bundle_filename(component: &str) -> Option<String> {
    let cleaned = clean_app_source(component);
    (!cleaned.is_empty()).then_some(cleaned)
}

/// 优先根据运行中进程自带的 `bundle_path` 解析 Bundle 名称，缺失或解析失败时回退到 `bundle_id`。
pub(crate) fn resolve_bundle_name_with(
    bundle_path: &str,
    bundle_id: &str,
    from_path: impl FnOnce(&str) -> Option<String>,
    from_bundle_id: impl FnOnce(&str) -> Option<String>,
) -> Option<String> {
    (!bundle_path.is_empty())
        .then(|| from_path(bundle_path))
        .flatten()
        .or_else(|| {
            (!bundle_id.is_empty())
                .then(|| from_bundle_id(bundle_id))
                .flatten()
        })
}

/// 判断指定应用是否命中忽略列表：先比对上报名称，再延迟查询并缓存 Bundle 名称。
pub(crate) fn ignores_app_with_cache(
    ignored: &[String],
    reported_name: &str,
    bundle_name_cache: &OnceLock<Option<String>>,
    bundle_name: impl FnOnce() -> Option<String>,
) -> bool {
    let listed = |name: &str| !name.is_empty() && ignored.iter().any(|source| source == name);
    !ignored.is_empty()
        && (listed(reported_name)
            || bundle_name_cache
                .get_or_init(bundle_name)
                .as_deref()
                .is_some_and(listed))
}

/// 选择磁盘 `.app` 时，优先复用同 `bundle_id` 运行中应用的名称与图标，消除中英文双条目。
pub(crate) fn select_file_app_option(
    bundle_id: &str,
    expected_path: &str,
    running: &[RunningAppCandidate],
    fallback_icon: impl FnOnce() -> String,
    bundle_fallback: impl FnOnce() -> Option<AppSourceOption>,
) -> Option<AppSourceOption> {
    let best_running = running
        .iter()
        .filter(|candidate| candidate.bundle_id == bundle_id && !candidate.option.source.is_empty())
        .max_by_key(|candidate| {
            let path_matches = !expected_path.is_empty() && candidate.bundle_path == expected_path;
            (path_matches, candidate.is_regular)
        });

    if let Some(candidate) = best_running {
        let icon_path = if candidate.option.icon_path.is_empty() {
            fallback_icon()
        } else {
            candidate.option.icon_path.clone()
        };
        return Some(AppSourceOption {
            source: candidate.option.source.clone(),
            icon_path,
        });
    }

    bundle_fallback()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_app_bundle_filename_strips_case_insensitive_suffix_and_whitespace() {
        assert_eq!(
            clean_app_bundle_filename("MyApp.app").as_deref(),
            Some("MyApp")
        );
        assert_eq!(
            clean_app_bundle_filename("MyApp.APP").as_deref(),
            Some("MyApp")
        );
        assert_eq!(
            clean_app_bundle_filename("  微信.App \0").as_deref(),
            Some("微信")
        );
        assert_eq!(
            clean_app_bundle_filename("Archive.app.APP").as_deref(),
            Some("Archive")
        );
        assert_eq!(clean_app_bundle_filename(".app"), None);
        assert_eq!(clean_app_bundle_filename("  .APP\0 "), None);
        assert_eq!(clean_app_bundle_filename("   "), None);
    }

    #[test]
    fn resolve_bundle_name_prefers_bundle_path_and_falls_back_to_bundle_id() {
        let resolved = resolve_bundle_name_with(
            "/Applications/WeChat-Beta.app",
            "com.tencent.xinWeChat",
            |path| {
                assert_eq!(path, "/Applications/WeChat-Beta.app");
                Some("微信 Beta".into())
            },
            |_| panic!("bundle_id 回退不应在 bundle_path 命中时被调用"),
        );
        assert_eq!(resolved.as_deref(), Some("微信 Beta"));

        let fallback_on_miss = resolve_bundle_name_with(
            "/Applications/Missing.app",
            "com.tencent.xinWeChat",
            |_| None,
            |bundle_id| {
                assert_eq!(bundle_id, "com.tencent.xinWeChat");
                Some("微信".into())
            },
        );
        assert_eq!(fallback_on_miss.as_deref(), Some("微信"));

        let fallback_on_empty_path = resolve_bundle_name_with(
            "",
            "com.apple.finder",
            |_| panic!("空的 bundle_path 不应触发路径解析"),
            |_| Some("Finder".into()),
        );
        assert_eq!(fallback_on_empty_path.as_deref(), Some("Finder"));

        let none_when_both_empty = resolve_bundle_name_with(
            "",
            "",
            |_| panic!("不应调用路径解析"),
            |_| panic!("不应调用 bundle_id 解析"),
        );
        assert_eq!(none_when_both_empty, None);
    }

    #[test]
    fn select_file_app_option_prefers_running_instance_to_avoid_duplicate_entries() {
        let running = vec![
            RunningAppCandidate {
                bundle_id: "com.tencent.xinWeChat".into(),
                bundle_path: "/Applications/WeChat.app".into(),
                is_regular: true,
                option: AppSourceOption {
                    source: "WeChat".into(),
                    icon_path: "/icons/wechat-running.png".into(),
                },
            },
            RunningAppCandidate {
                bundle_id: "com.other.app".into(),
                bundle_path: "/Applications/Other.app".into(),
                is_regular: true,
                option: AppSourceOption {
                    source: "Other".into(),
                    icon_path: "/icons/other.png".into(),
                },
            },
        ];

        // 即使 .app 的 Info.plist 叫 "微信"，也优先复用运行中应用上报的 "WeChat" 与图标。
        let picked = select_file_app_option(
            "com.tencent.xinWeChat",
            "/Applications/WeChat.app",
            &running,
            || panic!("运行中应用已有图标时不应回退提取文件图标"),
            || panic!("命中运行中应用时不应回退到 Bundle 名称"),
        );
        assert_eq!(
            picked,
            Some(AppSourceOption {
                source: "WeChat".into(),
                icon_path: "/icons/wechat-running.png".into(),
            })
        );

        // 同 bundle_id 存在多实例时，优先匹配相同路径与常规桌面进程。
        let multi = vec![
            RunningAppCandidate {
                bundle_id: "com.example.tool".into(),
                bundle_path: "/Users/demo/ToolCopy.app".into(),
                is_regular: false,
                option: AppSourceOption {
                    source: "Tool Helper".into(),
                    icon_path: "/icons/helper.png".into(),
                },
            },
            RunningAppCandidate {
                bundle_id: "com.example.tool".into(),
                bundle_path: "/Applications/Tool.app".into(),
                is_regular: true,
                option: AppSourceOption {
                    source: "Tool".into(),
                    icon_path: String::new(),
                },
            },
        ];
        let matched = select_file_app_option(
            "com.example.tool",
            "/Applications/Tool.app",
            &multi,
            || "/icons/file-fallback.png".into(),
            || panic!("不应回退到 Bundle 名称"),
        );
        assert_eq!(
            matched,
            Some(AppSourceOption {
                source: "Tool".into(),
                icon_path: "/icons/file-fallback.png".into(),
            })
        );

        // 应用未运行时回退到磁盘 Bundle 名称。
        let offline = select_file_app_option(
            "com.example.offline",
            "/Applications/Offline.app",
            &running,
            || "/icons/unused.png".into(),
            || {
                Some(AppSourceOption {
                    source: "Offline".into(),
                    icon_path: "/icons/offline.png".into(),
                })
            },
        );
        assert_eq!(
            offline,
            Some(AppSourceOption {
                source: "Offline".into(),
                icon_path: "/icons/offline.png".into(),
            })
        );
    }

    #[test]
    fn ignores_app_with_cache_matches_reported_and_cached_bundle_names() {
        let ignored = vec!["Secret".to_string(), "微信".to_string()];
        let cache = OnceLock::new();
        assert!(ignores_app_with_cache(&ignored, "Secret", &cache, || {
            panic!("直接命中上报名称时不应查 Bundle")
        }));
        assert!(!ignores_app_with_cache(
            &ignored[..1],
            "WeChat",
            &cache,
            || { Some("微信".into()) }
        ));
        // 第二次复用缓存，不再重复触发回查。
        assert!(ignores_app_with_cache(&ignored, "WeChat", &cache, || {
            panic!("缓存命中后不应再次查 Bundle")
        }));
    }
}
