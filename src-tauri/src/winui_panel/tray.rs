//! Projection for the Windows native tray view. The Tauri tray icon and all
//! commands keep their shared owners in main.rs and app_updater.rs.
use serde_json::{json, Value};
use tauri::{AppHandle, PhysicalPosition, PhysicalSize, Rect};

enum Action {
    Pause,
    PauseFor,
    PauseUntilResumed,
    ShowMain,
    Settings,
    Update,
    Quit,
}

impl Action {
    fn parse(name: &str) -> Result<Self, String> {
        match name {
            "pause" => Ok(Self::Pause),
            "pauseFor" => Ok(Self::PauseFor),
            "pauseUntilResumed" => Ok(Self::PauseUntilResumed),
            "showMain" => Ok(Self::ShowMain),
            "settings" => Ok(Self::Settings),
            "update" => Ok(Self::Update),
            "quit" => Ok(Self::Quit),
            _ => Err("Unknown tray action".into()),
        }
    }
}

/// 将配置中的全局快捷键格式化为托盘菜单右侧展示的简洁提示（如 "Alt+V"），无配置返回空串。
fn format_tray_shortcut(raw: Option<&str>) -> String {
    let Some(text) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return String::new();
    };
    text.split('+')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            let trimmed = part
                .strip_prefix("Key")
                .or_else(|| part.strip_prefix("Digit"))
                .unwrap_or(part);
            match trimmed.to_ascii_lowercase().as_str() {
                "commandorcontrol" | "cmdorctrl" | "control" | "ctrl" => "Ctrl".to_string(),
                "super" | "meta" | "win" | "windows" | "command" | "cmd" => "Win".to_string(),
                "alt" | "option" => "Alt".to_string(),
                "shift" => "Shift".to_string(),
                "space" => "Space".to_string(),
                "return" | "enter" => "Enter".to_string(),
                _ if trimmed.len() == 1 => trimmed.to_ascii_uppercase(),
                _ => {
                    let mut chars = trimmed.chars();
                    match chars.next() {
                        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                        None => String::new(),
                    }
                }
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn snapshot(app: &AppHandle) -> Value {
    let config = crate::config::get();
    let pause = crate::get_clipboard_history_pause();
    json!({
        "paused": pause.paused,
        // Null while recording and while the pause has no end.
        "remainingMinutes": pause.remaining_minutes,
        "updateReady": crate::app_updater::get_update_state(app.clone()).tray_restart_ready(),
        "theme": config.theme_mode,
        "textScale": crate::ui_text_scale::current(),
        "mainShortcut": format_tray_shortcut(config.shortcut_keys.main_window.as_deref()),
    })
}

pub(super) fn refresh(app: &AppHandle) {
    super::send_response(0, "nativeTrayState", Ok(snapshot(app)));
}

fn bounds(position: PhysicalPosition<i32>, size: PhysicalSize<u32>) -> [i64; 4] {
    let (x, y) = (i64::from(position.x), i64::from(position.y));
    [x, y, x + i64::from(size.width), y + i64::from(size.height)]
}

fn clicked_icon_bounds(icon: Rect, click: PhysicalPosition<i32>, scale: f64) -> [i64; 4] {
    let position = icon.position.to_physical(scale);
    let [left, top, right, bottom] = bounds(position, icon.size.to_physical(scale));
    let (x, y) = (i64::from(click.x), i64::from(click.y));
    // 折叠托盘可能报告另一个位置。使用与这次点击一致的图标矩形，否则贴住点击点。
    if left < right && top < bottom && (left..right).contains(&x) && (top..bottom).contains(&y) {
        [left, top, right, bottom]
    } else {
        [x, y, x, y]
    }
}

pub(crate) async fn open(
    app: &AppHandle,
    icon: Rect,
    click: PhysicalPosition<i32>,
) -> Result<(), String> {
    let owner = app.clone();
    crate::auxiliary_windows::on_main_thread(app.clone(), move || {
        let monitor = owner
            .monitor_from_point(f64::from(click.x), f64::from(click.y))
            .ok()
            .flatten()
            .or_else(|| owner.primary_monitor().ok().flatten())
            .ok_or("The tray monitor is unavailable")?;
        let scale = monitor.scale_factor();
        let work = monitor.work_area();
        let mut data = snapshot(&owner);
        data["anchor"] = json!(clicked_icon_bounds(icon, click, scale));
        data["workArea"] = json!(bounds(work.position, work.size));
        data["monitorArea"] = json!(bounds(*monitor.position(), *monitor.size()));
        data["dpiScale"] = json!(scale);
        super::api()?;
        super::send_response(0, "nativeTrayShow", Ok(data));
        Ok(())
    })
    .await
}

#[derive(Debug, PartialEq, Eq)]
enum PauseChange {
    Set(bool),
    For(std::time::Duration),
}

fn pause_change(action: Action, payload: &Value) -> Result<PauseChange, String> {
    match action {
        // The switch does what the menu showed. A timed pause that ends between the menu
        // and the click must not turn "resume" into a new pause.
        Action::Pause => payload["paused"]
            .as_bool()
            .map(|shown| PauseChange::Set(!shown))
            .ok_or_else(|| "Unknown tray action".into()),
        Action::PauseFor => payload["minutes"]
            .as_f64()
            // Checked against the offered lengths below, so the cast only has to be exact.
            .filter(|minutes| minutes.fract() == 0.0 && (0.0..=60.0).contains(minutes))
            .ok_or_else(|| "Unknown tray action".to_string())
            .and_then(|minutes| crate::history_pause::offered_duration(minutes as u64))
            .map(PauseChange::For),
        Action::PauseUntilResumed => Ok(PauseChange::Set(true)),
        _ => Err("Unknown tray action".into()),
    }
}

pub(super) async fn dispatch(app: AppHandle, name: &str, payload: &Value) -> Result<Value, String> {
    match Action::parse(name)? {
        action @ (Action::Pause | Action::PauseFor | Action::PauseUntilResumed) => {
            let change = pause_change(action, payload)?;
            let owner = app.clone();
            crate::auxiliary_windows::on_main_thread(app, move || {
                match change {
                    PauseChange::Set(paused) => {
                        crate::history_pause::set_paused(&owner, paused);
                    }
                    PauseChange::For(duration) => {
                        crate::history_pause::pause_for(&owner, duration);
                    }
                }
                Ok(())
            })
            .await?;
        }
        Action::ShowMain => crate::show_main_panel_for_app(&app)?,
        Action::Settings => {
            // Use the popup's position, not the main panel's last monitor or
            // the current cursor, which may have moved during keyboard input.
            let monitor = payload["x"]
                .as_f64()
                .zip(payload["y"].as_f64())
                .and_then(|(x, y)| app.monitor_from_point(x, y).ok().flatten());
            crate::open_config_window_from_source_monitor(app, None, None, monitor).await?;
        }
        Action::Update => crate::app_updater::restart_and_install_app_update(app).await?,
        Action::Quit => crate::quit_app(app),
    }
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_click_uses_physical_icon_bounds_or_overflow_click() {
        let icon = Rect {
            position: PhysicalPosition::new(-42, 1006).into(),
            size: PhysicalSize::new(24, 24).into(),
        };
        let bounds = [-42, 1006, -18, 1030];
        for scale in [1.0, 1.25, 1.5, 2.0] {
            assert_eq!(
                clicked_icon_bounds(icon, PhysicalPosition::new(-30, 1016), scale),
                bounds
            );
            assert_eq!(
                clicked_icon_bounds(icon, PhysicalPosition::new(-100, 980), scale),
                [-100, 980, -100, 980]
            );
        }
    }

    #[test]
    fn pause_actions_follow_the_menu_and_reject_other_lengths() {
        let change = |name: &str, payload| pause_change(Action::parse(name).unwrap(), &payload);
        assert_eq!(
            change("pause", json!({ "paused": true })),
            Ok(PauseChange::Set(false))
        );
        assert_eq!(
            change("pause", json!({ "paused": false })),
            Ok(PauseChange::Set(true))
        );
        assert!(change("pause", json!({})).is_err());
        assert_eq!(
            change("pauseUntilResumed", json!({ "paused": true })),
            Ok(PauseChange::Set(true))
        );
        for minutes in [5, 15, 30, 60] {
            let expected = PauseChange::For(std::time::Duration::from_secs(minutes * 60));
            assert_eq!(
                change("pauseFor", json!({ "minutes": minutes as f64 })),
                Ok(expected)
            );
        }
        for payload in [
            json!({}),
            json!({ "minutes": 0 }),
            json!({ "minutes": 5.5 }),
            json!({ "minutes": -5 }),
            json!({ "minutes": 61 }),
            json!({ "minutes": "5" }),
        ] {
            assert!(change("pauseFor", payload).is_err());
        }
    }

    #[test]
    fn formats_main_window_shortcut_for_tray_menu() {
        assert_eq!(format_tray_shortcut(Some("Alt+V")), "Alt+V");
        assert_eq!(
            format_tray_shortcut(Some("CommandOrControl+Shift+KeyV")),
            "Ctrl+Shift+V"
        );
        assert_eq!(format_tray_shortcut(Some("Super+Alt+v")), "Win+Alt+V");
        assert_eq!(format_tray_shortcut(Some("   ")), "");
        assert_eq!(format_tray_shortcut(None), "");
    }
}
