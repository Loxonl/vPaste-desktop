pub mod shortcuts;
mod system_language;

use lazy_static::lazy_static;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

use crate::{runtime_mode, splicing_with_app_data_dir};

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(tag = "mode", content = "value", rename_all = "snake_case")]
pub enum AutoCleanupPolicy {
    #[default]
    Disabled,
    Days(u32),
    Count(u32),
}

impl AutoCleanupPolicy {
    pub fn validate(self) -> Result<(), String> {
        match self {
            Self::Disabled | Self::Days(1..=36_500) | Self::Count(1..=1_000_000) => Ok(()),
            _ => Err("Invalid automatic cleanup limit".to_string()),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MousePasteMode {
    #[default]
    Single,
    Double,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImageOcrEngine {
    #[default]
    System,
    #[serde(rename = "local_ppocr_v5")]
    LocalPpocrV5,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Config {
    pub startup: bool,
    pub display_tray_icon: bool,
    #[serde(default = "default_multilingual")]
    pub multilingual: String,
    #[serde(default = "default_theme_mode")]
    pub theme_mode: String,
    pub storage_history: u8,
    #[serde(default)]
    pub auto_cleanup: AutoCleanupPolicy,
    #[serde(default)]
    pub storage_dir: String,
    #[serde(default)]
    pub retain_search_history: bool,
    #[serde(default)]
    pub retain_last_position: bool,
    #[serde(default)]
    pub retain_tab_position: bool,
    #[serde(default = "default_true")]
    pub link_auto_preview: bool,
    #[serde(default = "default_true")]
    pub image_ocr_enabled: bool,
    #[serde(default)]
    pub image_ocr_engine: ImageOcrEngine,
    #[serde(default)]
    pub ocr_upgrade_hint_dismissed: bool,
    #[serde(default)]
    pub mouse_paste_mode: MousePasteMode,
    // None follows the target screen; Some is a manual override, including Large.
    #[serde(default)]
    pub clipboard_panel_size: Option<crate::panel_size::PanelSize>,
    // None uses the default 50% transparency; valid range is 0..=100 (Windows WinUI 3 only).
    #[serde(default)]
    pub winui_panel_transparency: Option<u8>,
    #[serde(default)]
    pub hover_preview_enabled: bool,
    #[serde(default = "default_true")]
    pub sensitive_content_protection: bool,
    // Best effort, see capture_privacy.rs. Applied on macOS only for now.
    #[serde(default = "default_hide_in_screen_capture")]
    pub hide_in_screen_capture: bool,
    #[serde(default = "default_true")]
    pub quick_input_enabled: bool,
    #[serde(default = "default_true")]
    pub tab_quick_select_enabled: bool,
    #[serde(default)]
    pub onboarding_completed: bool,
    #[serde(default = "default_true")]
    pub update_check_enabled: bool,
    #[serde(default)]
    pub last_update_check_at: String,
    #[serde(default)]
    pub ignored_update_version: String,
    #[serde(default)]
    pub last_seen_changelog_version: Option<String>,
    #[serde(default)]
    pub ignored_app_sources: Vec<String>,
    pub shortcut_keys: Shortcutkey,
}
impl Default for Config {
    fn default() -> Self {
        Config {
            startup: true,
            display_tray_icon: true,
            multilingual: default_multilingual(),
            theme_mode: default_theme_mode(),
            storage_history: 0b0,
            auto_cleanup: AutoCleanupPolicy::Disabled,
            storage_dir: String::new(),
            retain_search_history: false,
            retain_last_position: false,
            retain_tab_position: false,
            link_auto_preview: true,
            image_ocr_enabled: true,
            image_ocr_engine: ImageOcrEngine::System,
            ocr_upgrade_hint_dismissed: false,
            mouse_paste_mode: MousePasteMode::Single,
            clipboard_panel_size: None,
            winui_panel_transparency: None,
            hover_preview_enabled: false,
            sensitive_content_protection: true,
            hide_in_screen_capture: default_hide_in_screen_capture(),
            quick_input_enabled: true,
            tab_quick_select_enabled: true,
            onboarding_completed: false,
            update_check_enabled: true,
            last_update_check_at: String::new(),
            ignored_update_version: String::new(),
            last_seen_changelog_version: None,
            ignored_app_sources: Vec::new(),
            shortcut_keys: Shortcutkey::default(),
        }
    }
}

impl Config {
    pub fn for_runtime(portable: bool) -> Self {
        let mut config = Self::default();
        if portable {
            config.startup = false;
        }
        config
    }
}

fn default_true() -> bool {
    true
}

/// Used by new installs and by configs saved before the setting existed. Keep it equal to
/// `DEFAULT_CONFIG` in src/config/settingsTypes.ts.
fn default_hide_in_screen_capture() -> bool {
    false
}

fn default_theme_mode() -> String {
    "system".to_string()
}

/// 新安装或缺失语言配置时默认跟随系统，与主题模式保持一致。
fn default_multilingual() -> String {
    "system".to_string()
}

pub(crate) fn resolve_language(code: &str) -> String {
    match code {
        "system" | "" => default_language(),
        _ => system_language::language_for_locales([code])
            .unwrap_or(code)
            .to_owned(),
    }
}

pub(crate) fn default_language() -> String {
    system_language::default_language()
}

/// 仅从内存缓存读取当前语言偏好；缓存尚未初始化时安全回退 `"system"`，避免在早期错误路径触发目录或磁盘依赖。
pub(crate) fn current_language_preference() -> String {
    if let Ok(cache) = CACHE.read() {
        if let Some(config) = cache.as_ref() {
            return config.multilingual.clone();
        }
    }
    "system".to_string()
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Shortcutkey {
    pub main_window: Option<String>,
    pub paste_queue_toggle: Option<String>,
    pub copy_and_show_shortcut: Option<String>,
    pub copy_and_exec_shortcut: Option<String>,
    pub translate: Option<String>,
    pub preview: Option<String>,
    pub paste_into_plain_text: Option<String>,
    #[serde(default)]
    pub plain_text_migrated: bool,
    pub quick_selection: Option<String>,
}

impl Default for Shortcutkey {
    fn default() -> Self {
        Shortcutkey {
            main_window: Some("Alt+V".to_string()),
            paste_queue_toggle: Some("Alt+Shift+V".to_string()),
            copy_and_show_shortcut: None,
            copy_and_exec_shortcut: None,
            translate: None,
            preview: None,
            paste_into_plain_text: Some("Shift+Enter".to_string()),
            plain_text_migrated: true,
            quick_selection: None,
        }
    }
}
use std::sync::RwLock;

lazy_static! {
    static ref CACHE: RwLock<Option<Config>> = RwLock::new(None);
}

#[cfg(all(test, target_os = "macos", debug_assertions))]
pub(crate) fn replace_test_cache(config: Option<Config>) -> Option<Config> {
    std::mem::replace(&mut *CACHE.write().unwrap(), config)
}

/// Windows 杀软或同步工具扫描文件时常见的瞬时共享锁退避间隔。
const CONFIG_IO_RETRY_DELAYS_MS: [u64; 4] = [15, 30, 60, 120];

fn is_transient_config_lock_error(err: &io::Error, target_path: &Path) -> bool {
    #[cfg(windows)]
    {
        // 若目标路径本身是一个目录（例如异常占位或权限测试），属于确定失败而非瞬时共享锁。
        if target_path.is_dir() {
            return false;
        }
        matches!(err.raw_os_error(), Some(5 | 32 | 33))
    }
    #[cfg(not(windows))]
    {
        let _ = (err, target_path);
        false
    }
}

fn read_config_file_with_retry(config_path: &Path) -> io::Result<String> {
    let mut attempt = 0;
    loop {
        let result = File::open(config_path).and_then(|mut file| {
            let mut content = String::new();
            file.read_to_string(&mut content)?;
            Ok(content)
        });
        match result {
            Ok(content) => return Ok(content),
            Err(err)
                if attempt < CONFIG_IO_RETRY_DELAYS_MS.len()
                    && is_transient_config_lock_error(&err, config_path) =>
            {
                thread::sleep(Duration::from_millis(CONFIG_IO_RETRY_DELAYS_MS[attempt]));
                attempt += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

pub fn init() -> Config {
    let config = Config::for_runtime(runtime_mode::is_portable());
    save(config.clone());
    config
}

pub fn get() -> Config {
    // Try to read from cache first
    if let Ok(cache) = CACHE.read() {
        if let Some(c) = cache.as_ref() {
            return c.clone();
        }
    }

    let config_path_str = path();
    let config_path = Path::new(config_path_str.as_str());
    if !config_path.exists() {
        return init();
    }

    let mut config = match read_config_file_with_retry(config_path) {
        Ok(config_content) => match serde_json::from_str::<Config>(config_content.as_str()) {
            Ok(parsed) => parsed,
            Err(err) => {
                log::error!(
                    "Failed to parse config file {}: {err}; restoring default config",
                    config_path_str
                );
                let default_config = Config::for_runtime(runtime_mode::is_portable());
                save(default_config.clone());
                default_config
            }
        },
        Err(err) => {
            // 读取失败（如文件被安全软件独占或目录占位）时绝不覆盖原配置文件，仅在内存中回退默认配置。
            log::error!(
                "Failed to read config file {}: {err}; falling back to default config in memory",
                config_path_str
            );
            Config::for_runtime(runtime_mode::is_portable())
        }
    };
    if config.shortcut_keys.paste_into_plain_text.is_none() {
        config.shortcut_keys.paste_into_plain_text = Shortcutkey::default().paste_into_plain_text;
    }
    if !config.shortcut_keys.plain_text_migrated {
        config.shortcut_keys.plain_text_migrated = true;
        if config.shortcut_keys.paste_into_plain_text.as_deref() == Some("Control+Enter") {
            config.shortcut_keys.paste_into_plain_text =
                Shortcutkey::default().paste_into_plain_text;
        }
        if let Err(err) = persist_atomic(&config) {
            log::error!("Failed to persist shortcut migration: {err}");
        }
    }
    if config.shortcut_keys.main_window.is_none() {
        config.shortcut_keys.main_window = Shortcutkey::default().main_window;
    }
    if config.shortcut_keys.paste_queue_toggle.is_none() {
        config.shortcut_keys.paste_queue_toggle = Shortcutkey::default().paste_queue_toggle;
    }

    // Update cache
    if let Ok(mut cache) = CACHE.write() {
        *cache = Some(config.clone());
    }

    config
}

fn path() -> String {
    splicing_with_app_data_dir(&["config.json"])
}

pub fn save(config: Config) {
    let mut cache = CACHE.write().unwrap_or_else(|err| err.into_inner());
    *cache = Some(config.clone());
    write_to_disk(&config);
}

pub fn update<F>(mutate: F) -> Config
where
    F: FnOnce(&mut Config),
{
    let initialized = CACHE
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .is_some();
    if !initialized {
        get();
    }
    let mut cache = CACHE.write().unwrap_or_else(|err| err.into_inner());
    let config = cache.get_or_insert_with(|| Config::for_runtime(runtime_mode::is_portable()));
    mutate(config);
    write_to_disk(config);
    config.clone()
}

fn write_to_disk(config: &Config) {
    if let Err(err) = persist_atomic(config) {
        log::error!("Failed to persist config atomically: {err}");
    }
}

// A destructive retention policy must not become active if persistence fails.
pub fn try_update<F>(mutate: F) -> Result<Config, String>
where
    F: FnOnce(&mut Config),
{
    get();
    let mut cache = CACHE.write().map_err(|err| err.to_string())?;
    let mut next = cache
        .as_ref()
        .ok_or("Configuration is unavailable")?
        .clone();
    mutate(&mut next);
    persist_atomic(&next)?;
    *cache = Some(next.clone());
    Ok(next)
}

fn persist_atomic(next: &Config) -> Result<(), String> {
    let config_path = path();
    let target_path = Path::new(&config_path);
    let parent = target_path.parent().ok_or("Invalid configuration path")?;
    if !parent.exists() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|err| err.to_string())?;
    let bytes = serde_json::to_vec_pretty(next).map_err(|err| err.to_string())?;
    file.write_all(&bytes).map_err(|err| err.to_string())?;
    file.as_file().sync_all().map_err(|err| err.to_string())?;
    let mut attempt = 0;
    loop {
        match file.persist(target_path) {
            Ok(_) => return Ok(()),
            Err(err)
                if attempt < CONFIG_IO_RETRY_DELAYS_MS.len()
                    && is_transient_config_lock_error(&err.error, target_path) =>
            {
                file = err.file;
                thread::sleep(Duration::from_millis(CONFIG_IO_RETRY_DELAYS_MS[attempt]));
                attempt += 1;
            }
            Err(err) => return Err(err.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AutoCleanupPolicy, Config, MousePasteMode};

    #[test]
    fn language_preference_round_trips_without_resolving_system_or_custom_codes() {
        for code in [
            "Chinese", "English", "system", "zh-Hant", "ja", "es", "pt", "ko", "fr", "de", "custom",
        ] {
            let config = Config {
                multilingual: code.into(),
                ..Config::default()
            };
            let saved = serde_json::to_string(&config).unwrap();
            assert_eq!(
                serde_json::from_str::<Config>(&saved).unwrap().multilingual,
                code
            );
        }
        assert_eq!(Config::default().multilingual, "system");
        assert_eq!(super::resolve_language("system"), super::default_language());
        let mut legacy = serde_json::to_value(Config::default()).unwrap();
        legacy.as_object_mut().unwrap().remove("multilingual");
        assert_eq!(
            serde_json::from_value::<Config>(legacy)
                .unwrap()
                .multilingual,
            "system"
        );
    }

    #[test]
    fn mouse_preferences_preserve_legacy_behavior_and_round_trip() {
        let mut old = serde_json::to_value(Config::default()).unwrap();
        old.as_object_mut().unwrap().remove("mouse_paste_mode");
        old.as_object_mut().unwrap().remove("hover_preview_enabled");
        let mut restored: Config = serde_json::from_value(old).unwrap();
        assert_eq!(restored.mouse_paste_mode, MousePasteMode::Single);
        assert!(!restored.hover_preview_enabled);
        restored.mouse_paste_mode = MousePasteMode::Double;
        restored.hover_preview_enabled = true;
        let saved = serde_json::to_value(restored).unwrap();
        assert_eq!(saved["mouse_paste_mode"], "double");
        assert_eq!(saved["hover_preview_enabled"], true);
    }

    #[test]
    fn capture_hiding_is_opt_in_for_new_and_legacy_configs_and_round_trips() {
        assert!(!Config::default().hide_in_screen_capture);
        let mut old = serde_json::to_value(Config::default()).unwrap();
        old.as_object_mut()
            .unwrap()
            .remove("hide_in_screen_capture");
        let mut restored: Config = serde_json::from_value(old).unwrap();
        assert!(!restored.hide_in_screen_capture);
        restored.hide_in_screen_capture = true;
        let saved = serde_json::to_string(&restored).unwrap();
        assert!(
            serde_json::from_str::<Config>(&saved)
                .unwrap()
                .hide_in_screen_capture
        );
    }

    #[test]
    fn auto_cleanup_is_disabled_for_new_and_legacy_configs() {
        assert_eq!(Config::default().auto_cleanup, AutoCleanupPolicy::Disabled);
        let mut old = serde_json::to_value(Config::default()).unwrap();
        old.as_object_mut().unwrap().remove("auto_cleanup");
        let restored: Config = serde_json::from_value(old).unwrap();
        assert_eq!(restored.auto_cleanup, AutoCleanupPolicy::Disabled);
    }

    #[test]
    fn auto_cleanup_validates_limits_and_round_trips_settings_payload() {
        for policy in [
            AutoCleanupPolicy::Days(0),
            AutoCleanupPolicy::Count(0),
            AutoCleanupPolicy::Days(36_501),
            AutoCleanupPolicy::Count(1_000_001),
        ] {
            assert!(policy.validate().is_err());
        }
        let policy: AutoCleanupPolicy =
            serde_json::from_str(r#"{"mode":"count","value":5000}"#).unwrap();
        assert_eq!(policy, AutoCleanupPolicy::Count(5000));
        assert!(policy.validate().is_ok());
        assert_eq!(
            serde_json::to_string(&policy).unwrap(),
            r#"{"mode":"count","value":5000}"#
        );
    }

    #[test]
    fn auto_cleanup_persistence_failure_does_not_activate_new_policy() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(dir.path().to_string_lossy().to_string());
        super::save(Config::default());
        let config_path = dir.path().join("config.json");
        std::fs::remove_file(&config_path).unwrap();
        std::fs::create_dir(&config_path).unwrap();
        let result = super::try_update(|c| c.auto_cleanup = AutoCleanupPolicy::Count(10));
        assert!(result.is_err());
        assert_eq!(super::get().auto_cleanup, AutoCleanupPolicy::Disabled);
        std::fs::remove_dir(&config_path).unwrap();
        let saved = super::try_update(|c| c.auto_cleanup = AutoCleanupPolicy::Days(45)).unwrap();
        assert_eq!(saved.auto_cleanup, AutoCleanupPolicy::Days(45));
        let disk: Config = serde_json::from_slice(&std::fs::read(config_path).unwrap()).unwrap();
        assert_eq!(disk.auto_cleanup, saved.auto_cleanup);
        super::save(Config::default());
    }

    #[test]
    fn shortcut_migration_survives_cold_load_and_respects_later_choice() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(dir.path().to_string_lossy().into());
        let mut legacy = serde_json::to_value(Config::default()).unwrap();
        legacy["shortcut_keys"]["paste_into_plain_text"] = "Control+Enter".into();
        legacy["shortcut_keys"]
            .as_object_mut()
            .unwrap()
            .remove("plain_text_migrated");
        std::fs::write(super::path(), legacy.to_string()).unwrap();
        *super::CACHE.write().unwrap() = None;
        assert_eq!(
            super::get().shortcut_keys.paste_into_plain_text.as_deref(),
            Some("Shift+Enter")
        );
        let mut saved: Config =
            serde_json::from_slice(&std::fs::read(super::path()).unwrap()).unwrap();
        assert_eq!(
            saved.shortcut_keys.paste_into_plain_text.as_deref(),
            Some("Shift+Enter")
        );
        saved.shortcut_keys.paste_into_plain_text = Some("Control+Enter".into());
        super::save(saved);
        *super::CACHE.write().unwrap() = None;
        assert_eq!(
            super::get().shortcut_keys.paste_into_plain_text.as_deref(),
            Some("Control+Enter")
        );
        super::save(Config::default());
    }

    #[test]
    fn startup_is_enabled_by_default() {
        assert!(Config::default().startup);
    }

    #[test]
    fn fresh_portable_config_requires_opt_in_for_startup() {
        assert!(!Config::for_runtime(true).startup);
        assert!(Config::for_runtime(false).startup);
    }

    #[test]
    fn winui_panel_transparency_preserves_legacy_configs_and_round_trips() {
        let mut legacy = serde_json::to_value(Config::default()).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("winui_panel_transparency");
        let mut restored: Config = serde_json::from_value(legacy).unwrap();
        assert_eq!(restored.winui_panel_transparency, None);

        restored.winui_panel_transparency = Some(75);
        let saved = serde_json::to_value(&restored).unwrap();
        assert_eq!(saved["winui_panel_transparency"], 75);
        let round_trip: Config = serde_json::from_value(saved).unwrap();
        assert_eq!(round_trip.winui_panel_transparency, Some(75));
    }

    #[test]
    fn ocr_upgrade_hint_dismissed_preserves_legacy_configs_and_round_trips() {
        assert!(!Config::default().ocr_upgrade_hint_dismissed);
        let mut legacy = serde_json::to_value(Config::default()).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("ocr_upgrade_hint_dismissed");
        let mut restored: Config = serde_json::from_value(legacy).unwrap();
        assert!(!restored.ocr_upgrade_hint_dismissed);

        restored.ocr_upgrade_hint_dismissed = true;
        let saved = serde_json::to_value(&restored).unwrap();
        assert_eq!(saved["ocr_upgrade_hint_dismissed"], true);
        let round_trip: Config = serde_json::from_value(saved).unwrap();
        assert!(round_trip.ocr_upgrade_hint_dismissed);
    }

    #[test]
    fn config_read_and_write_do_not_panic_when_config_path_is_unreadable_or_blocked() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let dir = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = Some(dir.path().to_string_lossy().into());

        // 用同名目录占位 config.json，验证冷加载与 save/update 均不会 panic。
        let config_path = dir.path().join("config.json");
        std::fs::create_dir(&config_path).unwrap();
        *super::CACHE.write().unwrap_or_else(|err| err.into_inner()) = None;

        let loaded = super::get();
        assert_eq!(loaded.storage_dir, "");

        let mut custom = loaded.clone();
        custom.hover_preview_enabled = true;
        super::save(custom);
        let updated = super::update(|cfg| cfg.image_ocr_enabled = !cfg.image_ocr_enabled);
        assert!(updated.hover_preview_enabled);

        std::fs::remove_dir(&config_path).unwrap();
        super::save(Config::default());
    }

    #[cfg(windows)]
    #[test]
    fn persist_atomic_retries_transient_windows_sharing_violation() {
        use std::os::windows::fs::OpenOptionsExt;

        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let dir = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = Some(dir.path().to_string_lossy().into());
        *super::CACHE.write().unwrap_or_else(|err| err.into_inner()) = None;

        super::save(Config::default());
        let config_path = dir.path().join("config.json");

        // 以 share_mode(0) 模拟杀软/同步软件短暂独占锁定 config.json，40ms 后释放。
        let locked_handle = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&config_path)
            .unwrap();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(40));
            drop(locked_handle);
        });

        let updated = super::try_update(|cfg| cfg.hover_preview_enabled = true).unwrap();
        releaser.join().unwrap();
        assert!(updated.hover_preview_enabled);

        let disk: Config = serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert!(disk.hover_preview_enabled);

        super::save(Config::default());
    }
}
