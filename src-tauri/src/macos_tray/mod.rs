use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconEvent};
use tauri::AppHandle;

use crate::{
    app_updater,
    history_pause::{self, PauseView},
    native_panel::{menu_shortcut, menu_shortcut_value},
    LanguagePackFile,
};

#[cfg(test)]
mod tests;

static TRACKING: AtomicBool = AtomicBool::new(false);

extern "C" {
    fn vpaste_show_macos_tray_menu(
        status_item: *const c_void,
        bytes: *const u8,
        length: usize,
        display_id: &mut u32,
    ) -> i32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
enum Action {
    Pause = 1,
    Restart,
    AppStore,
    ShowMain,
    Settings,
    Quit,
    TimedPause,
    PauseFor5Minutes,
    PauseFor15Minutes,
    PauseFor30Minutes,
    PauseFor1Hour,
    PauseUntilResumed,
}

impl Action {
    const TIMED_PAUSES: [Self; 4] = [
        Self::PauseFor5Minutes,
        Self::PauseFor15Minutes,
        Self::PauseFor30Minutes,
        Self::PauseFor1Hour,
    ];

    fn pause_minutes(self) -> Option<u64> {
        match self {
            Self::PauseFor5Minutes => Some(5),
            Self::PauseFor15Minutes => Some(15),
            Self::PauseFor30Minutes => Some(30),
            Self::PauseFor1Hour => Some(60),
            _ => None,
        }
    }
}

impl Serialize for Action {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i32(*self as i32)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum UpdateAction {
    Restart,
    AppStore,
}

impl UpdateAction {
    pub(crate) fn from_state(state: &app_updater::UpdateState) -> Option<Self> {
        if state.tray_restart_ready() {
            Some(Self::Restart)
        } else if state.tray_store_update_available() {
            Some(Self::AppStore)
        } else {
            None
        }
    }

    pub(crate) async fn perform(self, app: AppHandle, version: Option<&str>) -> Result<(), String> {
        match self {
            Self::Restart => app_updater::install_confirmed_update(app, version).await,
            Self::AppStore => app_updater::open_app_store_update(),
        }
    }
}

#[derive(Serialize)]
struct Menu {
    title: String,
    rows: Vec<Row>,
    /// The state the first row was labelled for. A timed pause can end while the menu is open,
    /// and the click must still do what the label said.
    #[serde(skip)]
    paused: bool,
}

#[derive(Serialize)]
struct Row {
    id: Action,
    title: String,
    recording: Option<RecordingStatus>,
    #[serde(rename = "separatorBefore")]
    separator_before: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    shortcut: Option<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    submenu: Vec<Row>,
}

#[derive(Serialize)]
struct RecordingStatus {
    paused: bool,
    label: String,
}

impl Menu {
    fn selection(&self, id: i32) -> Result<Option<Action>, String> {
        if id == 0 {
            return Ok(None);
        }
        self.rows
            .iter()
            .flat_map(|row| {
                // A row that opens a submenu is not a choice of its own.
                if row.submenu.is_empty() {
                    std::slice::from_ref(row)
                } else {
                    row.submenu.as_slice()
                }
            })
            .find(|row| row.id as i32 == id)
            .map(|row| Some(row.id))
            .ok_or_else(|| format!("Invalid native tray selection: {id}"))
    }
}

fn main_shortcut(configured: Option<&str>) -> Option<Value> {
    use tauri_plugin_global_shortcut::Code;

    let shortcut = crate::validate_main_window_shortcut(configured).ok()??;
    let native_key = match shortcut.key {
        Code::Space => " ",
        Code::Tab => "\t",
        Code::Escape => "\u{001b}",
        Code::ArrowUp => "\u{f700}",
        Code::ArrowDown => "\u{f701}",
        Code::ArrowLeft => "\u{f702}",
        Code::ArrowRight => "\u{f703}",
        Code::Home => "\u{f729}",
        Code::End => "\u{f72b}",
        Code::PageUp => "\u{f72c}",
        Code::PageDown => "\u{f72d}",
        // A native key equivalent cannot reliably distinguish these from the regular keys.
        key if key != Code::NumpadEnter && key.to_string().starts_with("Numpad") => return None,
        _ => return menu_shortcut(shortcut),
    };
    Some(menu_shortcut_value(native_key, shortcut.mods))
}

fn menu(
    pause: PauseView,
    update: Option<Action>,
    language: &str,
    default_language: &str,
    packs: &[LanguagePackFile],
    configured_shortcut: Option<&str>,
) -> Menu {
    use tauri_plugin_global_shortcut::Modifiers;

    let resolved = if packs.iter().any(|pack| pack.code == language) {
        language.to_owned()
    } else {
        crate::config::resolve_language(language)
    };
    let language = resolved.as_str();
    let language = if matches!(language, "Chinese" | "English")
        || !crate::language::labels(language).is_null()
        || packs.iter().any(|pack| pack.code == language)
    {
        language
    } else {
        default_language
    };
    let translate = |key, english: &str| {
        packs
            .iter()
            .rev()
            .filter(|pack| pack.code == language)
            .find_map(|pack| pack.translations.get(key))
            .map(|value| {
                value
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .unwrap_or(english)
            })
            .or_else(|| crate::language::labels(language)[english].as_str())
            .unwrap_or(english)
            .to_owned()
    };
    let (pause_title, label) = match pause {
        PauseView::Recording => (
            translate("tray.pauseHistory", "Pause Recording"),
            translate("tray.historyRecordingShort", "On"),
        ),
        PauseView::Paused { minutes_left } => (
            translate("tray.resumeHistory", "Resume Recording"),
            match minutes_left {
                Some(minutes) => {
                    translate("tray.historyPausedRemaining", "Paused · {minutes} min left")
                        .replace("{minutes}", &minutes.to_string())
                }
                None => translate("tray.historyPausedShort", "Paused"),
            },
        ),
    };
    let paused = pause != PauseView::Recording;
    let choice = |id: Action, title| Row {
        id,
        title,
        recording: None,
        separator_before: id == Action::PauseUntilResumed,
        shortcut: None,
        submenu: Vec::new(),
    };
    let timed_pauses = Action::TIMED_PAUSES
        .into_iter()
        .map(|action| {
            let title = match action.pause_minutes() {
                Some(minutes) if minutes < 60 => {
                    translate("tray.pauseForMinutes", "Pause for {minutes} minutes")
                        .replace("{minutes}", &minutes.to_string())
                }
                _ => translate("tray.pauseForHour", "Pause for 1 hour"),
            };
            choice(action, title)
        })
        .chain([choice(
            Action::PauseUntilResumed,
            translate("tray.pauseUntilResumed", "Pause until resumed manually"),
        )])
        .collect();
    // 与 WinUI 3 托盘分组保持双端一致：存在待安装更新时，更新项位于分隔线下方、「退出」正上方。
    let has_update = matches!(update, Some(Action::Restart | Action::AppStore));
    let mut rows = Vec::new();
    let mut row = |action: Action, title, recording| {
        rows.push(Row {
            id: action,
            title,
            recording,
            separator_before: match action {
                Action::ShowMain | Action::Restart | Action::AppStore => true,
                Action::Quit => !has_update,
                _ => false,
            },
            shortcut: match action {
                Action::ShowMain => main_shortcut(configured_shortcut),
                Action::Settings => Some(menu_shortcut_value(",", Modifiers::SUPER)),
                Action::Quit => Some(menu_shortcut_value("q", Modifiers::SUPER)),
                _ => None,
            },
            submenu: Vec::new(),
        });
    };
    row(
        Action::Pause,
        pause_title,
        Some(RecordingStatus { paused, label }),
    );
    row(
        Action::TimedPause,
        translate("tray.timedPause", "Timed Pause"),
        None,
    );
    row(
        Action::ShowMain,
        translate("tray.showMain", "Show Main Panel"),
        None,
    );
    row(
        Action::Settings,
        translate("tray.settings", "Settings"),
        None,
    );
    match update {
        Some(Action::Restart) => row(
            Action::Restart,
            translate("tray.updateRestart", "Update and restart"),
            None,
        ),
        Some(Action::AppStore) => row(
            Action::AppStore,
            translate("tray.updateOpenAppStore", "Update in App Store"),
            None,
        ),
        _ => {}
    }
    row(Action::Quit, translate("tray.quit", "Quit"), None);
    if let Some(parent) = rows.iter_mut().find(|row| row.id == Action::TimedPause) {
        parent.submenu = timed_pauses;
    }
    Menu {
        title: translate("tray.menu", "vPaste menu"),
        rows,
        paused,
    }
}

fn opens_on(button: MouseButton, state: MouseButtonState) -> bool {
    matches!(button, MouseButton::Left | MouseButton::Right) && state == MouseButtonState::Up
}

pub(super) fn handle_event(tray: &TrayIcon, event: TrayIconEvent) {
    let TrayIconEvent::Click {
        button,
        button_state,
        ..
    } = event
    else {
        return;
    };
    if !opens_on(button, button_state) || TRACKING.swap(true, Ordering::AcqRel) {
        return;
    }
    let tray = tray.clone();
    tauri::async_runtime::spawn(async move {
        let app = tray.app_handle().clone();
        // Tauri holds its tray listener lock during handle_event. Enter AppKit tracking
        // on a later main-thread turn, and dispatch actions only after tracking ends.
        let selection = tauri::async_runtime::spawn_blocking(move || show(&tray)).await;
        TRACKING.store(false, Ordering::Release);
        let result = match selection {
            Ok(Ok(Some(selection))) => dispatch(app, selection).await,
            Ok(Ok(None)) => Ok(()),
            Ok(Err(error)) => Err(error),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = result {
            log::error!("macOS tray menu: {error}");
        }
    });
}

fn current_menu(update: Option<Action>) -> Menu {
    let config = crate::config::get();
    let language = config.multilingual;
    #[cfg(debug_assertions)]
    let language = crate::native_panel::developer::preview_language().unwrap_or(language);
    let packs = crate::list_language_packs().unwrap_or_else(|error| {
        log::warn!("Failed to load tray translations: {error}");
        Vec::new()
    });
    menu(
        history_pause::view(),
        update,
        &language,
        &crate::config::default_language(),
        &packs,
        config.shortcut_keys.main_window.as_deref(),
    )
}

struct Selection {
    action: Action,
    display_id: u32,
    shown_paused: bool,
}

fn show(tray: &TrayIcon) -> Result<Option<Selection>, String> {
    let state = app_updater::get_update_state(tray.app_handle().clone());
    let update = UpdateAction::from_state(&state).map(|action| match action {
        UpdateAction::Restart => Action::Restart,
        UpdateAction::AppStore => Action::AppStore,
    });
    let menu = current_menu(update);
    let data = serde_json::to_vec(&menu).map_err(|error| error.to_string())?;
    let (id, display_id) = tray
        .with_inner_tray_icon(move |inner| {
            let mut display_id = 0;
            let Some(item) = inner.ns_status_item() else {
                return (0, 0);
            };
            // with_inner_tray_icon runs on AppKit's main thread and retains the status
            // item and the encoded menu until Swift's synchronous tracking returns.
            let id = unsafe {
                vpaste_show_macos_tray_menu(
                    std::ptr::from_ref(&*item).cast(),
                    data.as_ptr(),
                    data.len(),
                    &mut display_id,
                )
            };
            (id, display_id)
        })
        .map_err(|error| error.to_string())?;
    Ok(menu.selection(id)?.map(|action| Selection {
        action,
        display_id,
        shown_paused: menu.paused,
    }))
}

async fn dispatch(app: AppHandle, selection: Selection) -> Result<(), String> {
    let Selection {
        action,
        display_id,
        shown_paused,
    } = selection;
    if let Some(minutes) = action.pause_minutes() {
        history_pause::pause_for(&app, Duration::from_secs(minutes * 60));
        return Ok(());
    }
    match action {
        Action::Pause => {
            history_pause::set_paused(&app, !shown_paused);
            Ok(())
        }
        Action::PauseUntilResumed => {
            history_pause::set_paused(&app, true);
            Ok(())
        }
        Action::Restart => UpdateAction::Restart.perform(app, None).await,
        Action::AppStore => UpdateAction::AppStore.perform(app, None).await,
        Action::ShowMain => crate::show_main_panel_for_app(&app),
        Action::Settings => {
            let monitor = if display_id == 0 {
                app.primary_monitor().ok().flatten()
            } else {
                let bounds = core_graphics::display::CGDisplay::new(display_id).bounds();
                app.monitor_from_point(
                    bounds.origin.x + bounds.size.width / 2.0,
                    bounds.origin.y + bounds.size.height / 2.0,
                )
                .ok()
                .flatten()
            };
            crate::open_config_window_from_source_monitor(app, None, None, monitor).await
        }
        Action::Quit => {
            crate::quit_app(app);
            Ok(())
        }
        Action::TimedPause
        | Action::PauseFor5Minutes
        | Action::PauseFor15Minutes
        | Action::PauseFor30Minutes
        | Action::PauseFor1Hour => Ok(()),
    }
}
