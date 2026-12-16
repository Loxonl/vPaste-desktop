//! DEV actions reuse app services; none creates the clipboard WebView.
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use tauri::{AppHandle, Emitter, Manager};

static PREVIEW: Mutex<(Option<String>, Option<String>)> = Mutex::new((None, None));
static COMPATIBILITY_MATERIAL: AtomicBool = AtomicBool::new(false);

fn compatibility_material_for(developer: bool) -> bool {
    developer && COMPATIBILITY_MATERIAL.load(Ordering::Relaxed)
}

pub(super) fn compatibility_material() -> bool {
    compatibility_material_for(crate::get_developer_mode())
}

fn toggle_compatibility_material() -> bool {
    !COMPATIBILITY_MATERIAL.fetch_xor(true, Ordering::Relaxed)
}

pub(super) fn appearance(language: String, theme: String) -> (String, String) {
    let preview = PREVIEW.lock().unwrap_or_else(|err| err.into_inner());
    (
        preview.0.clone().unwrap_or(language),
        preview.1.clone().unwrap_or(theme),
    )
}

pub(crate) fn preview_language() -> Option<String> {
    PREVIEW
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .0
        .clone()
}

pub(crate) fn set_language_preview(language: Option<String>) {
    PREVIEW.lock().unwrap_or_else(|err| err.into_inner()).0 = language;
}

fn validate(action: &str, developer: bool, language: &str, theme: &str) -> Result<(), String> {
    if !developer {
        return Err("Developer tools require Debug + --dev-mode".into());
    }
    if !matches!(
        action,
        "tutorial-windows"
            | "tutorial-mac"
            | "language"
            | "theme"
            | "compatibility-material"
            | "test-room"
            | "memory"
            | "native-panel"
            | "ui-lab"
    ) {
        return Err("Unknown developer tool".into());
    }
    if language.is_empty() || language.len() > 128 || !matches!(theme, "light" | "dark") {
        return Err("Unsupported developer preview appearance".into());
    }
    Ok(())
}

pub(super) async fn open(
    app: AppHandle,
    session: u64,
    action: &str,
    language: &str,
    theme: &str,
) -> Result<Value, String> {
    validate(action, crate::get_developer_mode(), language, theme)?;
    match action {
        "language" | "theme" => {
            let next_language = if action == "language" {
                if language == "Chinese" || language.starts_with("zh") {
                    "English"
                } else {
                    "Chinese"
                }
            } else {
                language
            };
            let next_theme = if action == "theme" {
                if theme == "dark" {
                    "light"
                } else {
                    "dark"
                }
            } else {
                theme
            };
            if action == "language" {
                set_language_preview(Some(next_language.into()));
            } else {
                PREVIEW.lock().unwrap_or_else(|err| err.into_inner()).1 = Some(next_theme.into());
            }
            if let Some(memory) = app.get_webview_window("devMemory") {
                let _ = memory.emit(
                    "dev-memory-open",
                    json!({"languageCode":next_language,"themePreview":next_theme}),
                );
            }
            super::present(
                app,
                next_language.into(),
                next_theme.into(),
                false,
                true,
                None,
            )?;
        }
        "compatibility-material" => {
            toggle_compatibility_material();
            if let Ok(state) = crate::paste_queue::state() {
                if state.active {
                    super::queue_window::publish(&app, &state);
                }
            }
            super::present(app, language.into(), theme.into(), false, true, None)?;
        }
        "memory" => {
            crate::open_dev_memory_window_from_source(app, None, language.into(), theme.into())
                .await?
        }
        "test-room" => crate::open_test_room_window_from_source(app, None).await?,
        "native-panel" => super::show(app, language.into(), theme.into())?,
        "ui-lab" => {
            let url = app
                .config()
                .build
                .dev_url
                .as_ref()
                .filter(|origin| matches!(origin.scheme(), "http" | "https"))
                .ok_or("UI Lab requires the Vite development server: npm run dev")?
                .join("/__ui-lab")
                .map_err(|err| err.to_string())?;
            reqwest::Client::new()
                .get(url.clone())
                .timeout(std::time::Duration::from_secs(2))
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|_| {
                    "UI Lab requires the Vite development server: npm run dev".to_string()
                })?;
            crate::open_url_in_browser(url.into())?;
        }
        "tutorial-mac" => {
            super::onboarding::start_preview(&app, language)?;
            if let Err(err) = super::present(app, language.into(), theme.into(), false, true, None)
            {
                let _ = super::onboarding::close();
                return Err(err);
            }
        }
        "tutorial-windows" => {
            let window = crate::auxiliary_windows::ensure(
                &app,
                crate::auxiliary_windows::WindowKind::DevTutorial,
            )
            .await?;
            let platform = if action == "tutorial-mac" {
                "mac"
            } else {
                "windows"
            };
            let payload = json!({"platform":platform,"languageCode":language,"themePreview":theme,
                "shortcut": crate::config::get().shortcut_keys.main_window.unwrap_or_else(|| "Alt+V".into())});
            // The real tutorial requires a main WebView. Preview only its existing
            // component here; filter/onboarding preferences remain untouched.
            super::close_for_action(&app, session).await?;
            crate::auxiliary_windows::on_main_thread(app.clone(), move || {
                if !crate::auxiliary_windows::is_open(&window) {
                    return Err("Tutorial preview closed while opening".into());
                }
                crate::center_window_on_monitor(&window, crate::main_panel_monitor(&app))?;
                crate::set_macos_window_level(&window, 103);
                window
                    .emit("dev-tutorial-open", payload)
                    .map_err(|err| err.to_string())?;
                window.show().map_err(|err| err.to_string())?;
                crate::activate_native_window(&window, "developer tutorial preview");
                window.set_focus().map_err(|err| err.to_string())
            })
            .await?;
        }
        _ => unreachable!("validated developer action"),
    }
    Ok(json!(null))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn developer_tools_validate_mode_action_and_preview_without_main_webview() {
        for action in [
            "tutorial-windows",
            "tutorial-mac",
            "language",
            "theme",
            "compatibility-material",
            "test-room",
            "memory",
            "native-panel",
            "ui-lab",
        ] {
            assert!(validate(action, true, "Chinese", "light").is_ok());
            assert!(validate(action, false, "Chinese", "light").is_err());
        }
        assert!(validate("unknown", true, "Chinese", "light").is_err());
        assert!(validate("native-window", true, "Chinese", "light").is_err());
        assert!(validate("memory", true, "Chinese", "system").is_err());
        assert_ne!(
            crate::auxiliary_windows::WindowKind::DevTutorial.label(),
            "clipboard"
        );
    }

    #[test]
    fn compatibility_material_toggle_is_gated_to_developer_mode() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                COMPATIBILITY_MATERIAL.store(false, Ordering::Relaxed);
            }
        }
        let _reset = Reset;
        COMPATIBILITY_MATERIAL.store(false, Ordering::Relaxed);
        assert!(!compatibility_material_for(true));
        assert!(!compatibility_material_for(false));

        assert!(toggle_compatibility_material());
        assert!(compatibility_material_for(true));
        assert!(!compatibility_material_for(false));

        assert!(!toggle_compatibility_material());
        assert!(!compatibility_material_for(true));
        assert!(!compatibility_material_for(false));
    }
}
