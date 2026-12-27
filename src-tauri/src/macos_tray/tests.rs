use super::*;
use serde_json::json;

const PAUSED: PauseView = PauseView::Paused { minutes_left: None };

#[test]
fn only_left_and_right_releases_open_the_menu() {
    for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
        assert!(!opens_on(button, MouseButtonState::Down));
        assert_eq!(
            opens_on(button, MouseButtonState::Up),
            button != MouseButton::Middle
        );
    }
}

#[test]
fn menu_order_state_and_update_actions_match_the_tray() {
    let recording = menu(PauseView::Recording, None, "English", "English", &[], None);
    assert_eq!(
        recording.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
        [
            Action::Pause,
            Action::TimedPause,
            Action::ShowMain,
            Action::Settings,
            Action::Quit
        ]
    );
    assert_eq!(recording.rows[0].title, "Pause Recording");
    let status = recording.rows[0].recording.as_ref().unwrap();
    assert!(!status.paused);
    assert_eq!(status.label, "On");
    assert!(recording.rows[1..]
        .iter()
        .all(|row| row.recording.is_none()));
    assert_eq!(
        recording
            .rows
            .iter()
            .filter(|row| row.separator_before)
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        [Action::ShowMain, Action::Quit]
    );
    assert!(recording.selection(Action::Restart as i32).is_err());
    assert!(recording.selection(-1).is_err());
    assert_eq!(recording.selection(0).unwrap(), None);

    for update in [Action::Restart, Action::AppStore] {
        let paused = menu(PAUSED, Some(update), "Chinese", "English", &[], None);
        assert_eq!(paused.rows[0].title, "恢复记录");
        let status = paused.rows[0].recording.as_ref().unwrap();
        assert!(status.paused);
        assert_eq!(status.label, "已暂停");
        assert!(paused.rows[1..].iter().all(|row| row.recording.is_none()));
        assert_eq!(
            paused.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [
                Action::Pause,
                Action::TimedPause,
                Action::ShowMain,
                Action::Settings,
                update,
                Action::Quit
            ]
        );
        assert_eq!(
            paused
                .rows
                .iter()
                .filter(|row| row.separator_before)
                .map(|row| row.id)
                .collect::<Vec<_>>(),
            [Action::ShowMain, update]
        );
        assert_eq!(paused.selection(update as i32).unwrap(), Some(update));
    }
}

#[test]
fn timed_pause_choices_live_in_a_submenu_in_every_state() {
    let choices = [
        Action::PauseFor5Minutes,
        Action::PauseFor15Minutes,
        Action::PauseFor30Minutes,
        Action::PauseFor1Hour,
        Action::PauseUntilResumed,
    ];
    for pause in [
        PauseView::Recording,
        PAUSED,
        PauseView::Paused {
            minutes_left: Some(14),
        },
    ] {
        let menu = menu(pause, None, "Chinese", "English", &[], None);
        assert_eq!(menu.paused, pause != PauseView::Recording);
        let parent = &menu.rows[1];
        assert_eq!(parent.title, "定时暂停");
        assert_eq!(
            parent
                .submenu
                .iter()
                .map(|row| (row.id, row.title.as_str()))
                .collect::<Vec<_>>(),
            choices
                .into_iter()
                .zip([
                    "暂停 5 分钟",
                    "暂停 15 分钟",
                    "暂停 30 分钟",
                    "暂停 1 小时",
                    "暂停直到手动恢复"
                ])
                .collect::<Vec<_>>()
        );
        // Opening the submenu is not a choice, and its entries are selectable.
        assert!(menu.selection(Action::TimedPause as i32).is_err());
        for choice in choices {
            assert_eq!(menu.selection(choice as i32).unwrap(), Some(choice));
        }
    }
    assert_eq!(
        choices.map(Action::pause_minutes),
        [Some(5), Some(15), Some(30), Some(60), None]
    );

    let json = serde_json::to_value(menu(PAUSED, None, "English", "English", &[], None)).unwrap();
    assert!(json.get("paused").is_none());
    assert_eq!(json["rows"][1]["id"], 7);
    assert_eq!(json["rows"][1]["submenu"][0]["id"], 8);
    assert_eq!(json["rows"][1]["submenu"][4]["id"], 12);
    assert_eq!(json["rows"][1]["submenu"][3]["title"], "Pause for 1 hour");
    assert!(json["rows"][0].get("submenu").is_none());
}

#[test]
fn a_running_timed_pause_shows_the_remaining_minutes_in_every_language() {
    for (language, expected) in [
        ("English", "Paused · 14 min left"),
        ("Chinese", "已暂停 · 剩 14 分钟"),
        ("zh-Hant", "已暫停 · 剩 14 分鐘"),
        ("ja", "一時停止中 · 残り 14 分"),
        ("ko", "일시 정지됨 · 14분 남음"),
        ("fr", "En pause · 14 min restantes"),
        ("de", "Pausiert · noch 14 Min."),
        ("es", "En pausa · quedan 14 min"),
        ("pt", "Em pausa · faltam 14 min"),
    ] {
        let pause = PauseView::Paused {
            minutes_left: Some(14),
        };
        let menu = menu(pause, None, language, "English", &[], None);
        let status = menu.rows[0].recording.as_ref().unwrap();
        assert!(status.paused);
        assert_eq!(status.label, expected);
        for row in &menu.rows[1].submenu {
            assert!(!row.title.contains('{'), "{language}: {}", row.title);
        }
    }
}

#[test]
fn tray_serializes_native_equivalents_without_inventing_a_global_shortcut() {
    let menu = |shortcut| {
        serde_json::to_value(menu(
            PauseView::Recording,
            None,
            "English",
            "English",
            &[],
            shortcut,
        ))
        .unwrap()
    };
    let configured = menu(Some("CmdOrCtrl+Shift+Space"));
    let rows = configured["rows"].as_array().unwrap();
    assert_eq!(rows[0]["separatorBefore"], false);
    assert_eq!(rows[2]["separatorBefore"], true);
    assert_eq!(rows[2]["shortcut"]["key"], " ");
    assert_eq!(rows[2]["shortcut"]["command"], true);
    assert_eq!(rows[2]["shortcut"]["shift"], true);
    assert_eq!(rows[3]["separatorBefore"], false);
    assert_eq!(
        rows[3]["shortcut"],
        menu_shortcut_value(",", tauri_plugin_global_shortcut::Modifiers::SUPER)
    );
    assert_eq!(rows[4]["separatorBefore"], true);
    assert_eq!(
        rows[4]["shortcut"],
        menu_shortcut_value("q", tauri_plugin_global_shortcut::Modifiers::SUPER)
    );
    assert_eq!(menu(Some("Alt+V"))["rows"][2]["shortcut"]["option"], true);
    assert_eq!(menu(Some("Alt+V"))["rows"][2]["shortcut"]["key"], "v");
    assert_eq!(
        menu(Some("Ctrl+ArrowRight"))["rows"][2]["shortcut"]["key"],
        "\u{f703}"
    );
    for (shortcut, expected) in [("Ctrl+Delete", "\u{f728}"), ("Ctrl+Backspace", "\u{007f}")] {
        let configured = menu(Some(shortcut));
        assert_eq!(configured["rows"][2]["shortcut"]["key"], expected);
        assert_eq!(configured["rows"][2]["shortcut"]["control"], true);
    }
    for unsupported in [
        None,
        Some(" "),
        Some("does-not-exist"),
        Some("Super+V"),
        Some("Ctrl+Numpad1"),
    ] {
        assert!(menu(unsupported)["rows"][2].get("shortcut").is_none());
    }
}

#[test]
fn external_language_and_english_fallback_follow_the_existing_menu() {
    let pack = |code: &str, translations| LanguagePackFile {
        code: code.into(),
        name: code.into(),
        native_name: code.into(),
        translations,
    };
    let packs = [
        pack("Chinese", json!({"tray.settings":"自定义设置"})),
        pack(
            "Custom",
            json!({
                "tray.showMain": "Open history",
                "tray.quit": "",
                "tray.pauseHistory": "Hold clip history",
                "tray.historyPausedShort": "Held"
            }),
        ),
    ];
    let external = menu(
        PauseView::Recording,
        None,
        "Custom",
        "Chinese",
        &packs,
        None,
    );
    assert_eq!(external.rows[0].title, "Hold clip history");
    assert_eq!(external.rows[0].recording.as_ref().unwrap().label, "On");
    let external_paused = menu(PAUSED, None, "Custom", "Chinese", &packs, None);
    assert_eq!(external_paused.rows[0].title, "Resume Recording");
    assert_eq!(
        external_paused.rows[0].recording.as_ref().unwrap().label,
        "Held"
    );
    assert_eq!(external.rows[2].title, "Open history");
    assert_eq!(external.rows[3].title, "Settings");
    assert_eq!(external.rows[4].title, "Quit");

    let fallback = menu(
        PauseView::Recording,
        None,
        "Missing",
        "Chinese",
        &packs,
        None,
    );
    assert_eq!(fallback.rows[2].title, "显示主面板");
    assert_eq!(fallback.rows[3].title, "自定义设置");
}

#[cfg(debug_assertions)]
#[test]
fn tray_language_follows_preview_settings_and_reloaded_config() {
    use crate::config::{self, Config};
    use crate::native_panel::developer::{preview_language, set_language_preview};

    struct Restore(Option<String>, Option<Config>, Option<String>);
    impl Drop for Restore {
        fn drop(&mut self) {
            *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = self.0.take();
            config::replace_test_cache(self.1.take());
            set_language_preview(self.2.take());
        }
    }

    let _lock = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let previous_dir = crate::GLOBAL_APP_DATA_DIR
        .lock()
        .unwrap()
        .replace(dir.path().to_string_lossy().into_owned());
    let _restore = Restore(
        previous_dir,
        config::replace_test_cache(None),
        preview_language(),
    );
    set_language_preview(None);
    config::save(Config {
        multilingual: "English".into(),
        ..Config::default()
    });
    let lang_dir = dir.path().join("lang");
    std::fs::create_dir(&lang_dir).unwrap();
    std::fs::write(
        lang_dir.join("fixture.json"),
        json!({
            "code": "fixture",
            "nativeName": "Display name",
            "translations": {"tray.showMain": "Fixture history"}
        })
        .to_string(),
    )
    .unwrap();

    let show_main = || current_menu(None).rows[2].title.clone();
    let shortcut = || current_menu(None).rows[2].shortcut.clone();
    assert_eq!(shortcut().unwrap()["key"], "v");
    assert_eq!(show_main(), "Show Main Panel");
    set_language_preview(Some("Chinese".into()));
    assert_eq!(show_main(), "显示主面板");
    assert_eq!(config::get().multilingual, "English");

    let mut settings = config::get();
    settings.multilingual = "fixture".into();
    settings.shortcut_keys.main_window = Some("Ctrl+Shift+K".into());
    let saved = crate::persist_settings_config(settings).unwrap();
    assert_eq!(saved.multilingual, "fixture");
    assert_eq!(preview_language(), None);
    assert_eq!(show_main(), "Fixture history");
    assert_eq!(shortcut().unwrap()["key"], "k");
    assert_eq!(current_menu(None).rows[3].title, "Settings");
    config::replace_test_cache(None);
    assert_eq!(show_main(), "Fixture history");

    for (language, expected) in [
        ("Chinese", "显示主面板"),
        ("zh-Hant", "顯示主面板"),
        ("ja", "メインパネルを表示"),
        ("es", "Mostrar panel principal"),
        ("pt", "Mostrar painel principal"),
        ("ko", "메인 패널 표시"),
        ("fr", "Afficher le panneau principal"),
        ("de", "Hauptfenster anzeigen"),
        ("English", "Show Main Panel"),
    ] {
        let mut settings = config::get();
        settings.multilingual = language.into();
        crate::persist_settings_config(settings).unwrap();
        config::replace_test_cache(None);
        assert_eq!(show_main(), expected);
    }
    let mut settings = config::get();
    settings.shortcut_keys.main_window = Some(String::new());
    crate::persist_settings_config(settings).unwrap();
    config::replace_test_cache(None);
    assert_eq!(show_main(), "Show Main Panel");
    assert!(shortcut().is_none());
}
