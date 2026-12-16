use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

use crate::{auxiliary_windows, config};

pub const DEFAULT_TRANSPARENCY: u8 = 50;

pub fn clamp_transparency(value: u8) -> u8 {
    value.min(100)
}

pub fn effective_transparency(configured: Option<u8>) -> u8 {
    configured.map_or(DEFAULT_TRANSPARENCY, clamp_transparency)
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransparencyDisabledReason {
    HighContrast,
    TransparencyOff,
    Unsupported,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PanelTransparencyState {
    pub value: u8,
    pub supported: bool,
    pub enabled: bool,
    pub disabled_reason: Option<TransparencyDisabledReason>,
}

pub fn resolve_state(
    configured: Option<u8>,
    supported: bool,
    capabilities: Option<(bool, bool)>,
) -> PanelTransparencyState {
    let value = effective_transparency(configured);
    if !supported {
        return PanelTransparencyState {
            value,
            supported: false,
            enabled: false,
            disabled_reason: Some(TransparencyDisabledReason::Unsupported),
        };
    }
    match capabilities {
        Some((true, _)) => PanelTransparencyState {
            value,
            supported: true,
            enabled: false,
            disabled_reason: Some(TransparencyDisabledReason::HighContrast),
        },
        Some((false, false)) => PanelTransparencyState {
            value,
            supported: true,
            enabled: false,
            disabled_reason: Some(TransparencyDisabledReason::TransparencyOff),
        },
        Some((false, true)) => PanelTransparencyState {
            value,
            supported: true,
            enabled: true,
            disabled_reason: None,
        },
        None => PanelTransparencyState {
            value,
            supported: false,
            enabled: false,
            disabled_reason: Some(TransparencyDisabledReason::Unsupported),
        },
    }
}

fn current_state() -> PanelTransparencyState {
    let configured = config::get().winui_panel_transparency;
    #[cfg(all(target_os = "windows", feature = "winui"))]
    {
        if !crate::main_panel_mode::winui() {
            return resolve_state(configured, false, None);
        }
        let capabilities = crate::winui_panel::transparency_capabilities().ok();
        resolve_state(configured, capabilities.is_some(), capabilities)
    }
    #[cfg(not(all(target_os = "windows", feature = "winui")))]
    {
        resolve_state(configured, false, None)
    }
}

struct PreviewCoordinator {
    preview_value: AtomicU8,
    previewing: AtomicBool,
    next_session: AtomicU64,
    session: Mutex<Option<u64>>,
}

impl PreviewCoordinator {
    const fn new() -> Self {
        Self {
            preview_value: AtomicU8::new(DEFAULT_TRANSPARENCY),
            previewing: AtomicBool::new(false),
            next_session: AtomicU64::new(0),
            session: Mutex::new(None),
        }
    }

    fn is_previewing(&self) -> bool {
        self.previewing.load(Ordering::SeqCst)
    }

    fn begin_with<F>(&self, transparency: u8, apply: F) -> Result<u64, String>
    where
        F: FnOnce(u8) -> Result<(), String>,
    {
        let clamped = clamp_transparency(transparency);
        let mut session = self
            .session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if session.is_some() {
            return Err("A panel transparency preview is already active".into());
        }
        let id = self.next_session.fetch_add(1, Ordering::SeqCst) + 1;
        *session = Some(id);
        self.preview_value.store(clamped, Ordering::SeqCst);
        self.previewing.store(true, Ordering::SeqCst);
        drop(session);

        if let Err(err) = apply(clamped) {
            return Err(err);
        }
        Ok(id)
    }

    fn update_with<F>(&self, session_id: u64, transparency: u8, apply: F) -> Result<(), String>
    where
        F: FnOnce(u8) -> Result<(), String>,
    {
        if *self
            .session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            != Some(session_id)
        {
            return Err("Panel transparency preview has ended".into());
        }
        let clamped = clamp_transparency(transparency);
        self.preview_value.store(clamped, Ordering::SeqCst);
        apply(clamped)
    }

    fn finish_with<CloseFn, PersistFn, EmitFn, StateFn>(
        &self,
        expected_session: Option<u64>,
        commit: Option<u8>,
        close_preview: CloseFn,
        persist: PersistFn,
        emit_changed: EmitFn,
        read_state: StateFn,
    ) -> Result<PanelTransparencyState, String>
    where
        CloseFn: FnOnce(u8) -> Result<(), String>,
        PersistFn: FnOnce(u8) -> Result<config::Config, String>,
        EmitFn: FnOnce(config::Config),
        StateFn: FnOnce() -> PanelTransparencyState,
    {
        let mut session = self
            .session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if session.is_none() {
            return Ok(read_state());
        }
        if expected_session.is_some_and(|expected| Some(expected) != *session) {
            return Err("Panel transparency preview was superseded".into());
        }
        *session = None;
        self.previewing.store(false, Ordering::SeqCst);
        drop(session);

        let configured = effective_transparency(config::get().winui_panel_transparency);
        let close_result = close_preview(configured);
        let saved = match commit {
            Some(value) if close_result.is_ok() => {
                let clamped = clamp_transparency(value);
                persist(clamped).map(Some)
            }
            _ => Ok(None),
        };
        close_result?;
        if let Some(saved) = saved? {
            emit_changed(saved);
        }
        Ok(read_state())
    }
}

static COORDINATOR: PreviewCoordinator = PreviewCoordinator::new();

pub fn is_previewing() -> bool {
    COORDINATOR.is_previewing()
}

fn validate_source(source: &tauri::WebviewWindow) -> Result<(), String> {
    if source.label() != "config" || !auxiliary_windows::is_open(source) {
        return Err("Panel transparency previews require the open settings window".into());
    }
    Ok(())
}

#[cfg(all(target_os = "windows", feature = "winui"))]
fn preview_panel_scale(source: &tauri::WebviewWindow) -> f64 {
    let monitor =
        crate::source_window_monitor(source).or_else(|| source.current_monitor().ok().flatten());
    crate::panel_size::use_configured_size(monitor.as_ref()).scale()
}

fn apply_preview_begin(
    app: &tauri::AppHandle,
    source: &tauri::WebviewWindow,
    transparency: u8,
) -> Result<(), String> {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if crate::main_panel_mode::winui() {
        let scale = preview_panel_scale(source);
        crate::CLIPBOARD_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst);
        crate::CLIPBOARD_HIDING.store(false, Ordering::SeqCst);
        crate::winui_panel::show_transparency_preview(source, scale, transparency)?;
        crate::CLIPBOARD_VISIBLE.store(true, Ordering::SeqCst);
        crate::background_resources::set_visible(app, true);
        return Ok(());
    }
    let _ = (app, source, transparency);
    Err("Panel transparency preview is only available in Windows WinUI 3 mode".into())
}

fn apply_preview_update(transparency: u8) -> Result<(), String> {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if crate::main_panel_mode::winui() {
        return crate::winui_panel::update_transparency_preview(transparency);
    }
    let _ = transparency;
    Err("Panel transparency preview is only available in Windows WinUI 3 mode".into())
}

fn finish_preview(
    app: &tauri::AppHandle,
    expected_session: Option<u64>,
    commit: Option<u8>,
) -> Result<PanelTransparencyState, String> {
    let _transition = crate::CLIPBOARD_WINDOW_TRANSITION_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    COORDINATOR.finish_with(
        expected_session,
        commit,
        |configured| {
            #[cfg(all(target_os = "windows", feature = "winui"))]
            if crate::main_panel_mode::winui() {
                let was_visible = crate::winui_panel::finish_transparency_preview(configured)?;
                crate::CLIPBOARD_VISIBLE.store(was_visible, Ordering::SeqCst);
                crate::background_resources::set_visible(app, was_visible);
                return Ok(());
            }
            let _ = configured;
            Ok(())
        },
        |clamped| {
            let saved = config::try_update(|cfg| {
                cfg.winui_panel_transparency = Some(clamped);
            })?;
            #[cfg(all(target_os = "windows", feature = "winui"))]
            if crate::main_panel_mode::winui() {
                let _ = crate::winui_panel::apply_transparency();
            }
            Ok(saved)
        },
        |saved| {
            let _ = app.emit("clipboard-behavior-config-changed", saved);
        },
        current_state,
    )
}

pub fn cancel(app: &tauri::AppHandle) {
    if is_previewing() {
        if let Err(err) = finish_preview(app, None, None) {
            log::error!("Failed to cancel panel transparency preview: {err}");
        }
    }
}

#[cfg(all(target_os = "windows", feature = "winui"))]
pub(crate) fn handle_capabilities_changed(app: &tauri::AppHandle) {
    let state = current_state();
    if !state.enabled {
        cancel(app);
    }
    if let Some(window) = app.get_webview_window("config") {
        let _ = window.emit("winui-panel-transparency-capabilities-changed", state);
    }
}

#[tauri::command]
pub async fn get_winui_panel_transparency_state(
    source_window: tauri::WebviewWindow,
) -> Result<PanelTransparencyState, String> {
    validate_source(&source_window)?;
    let app = source_window.app_handle().clone();
    auxiliary_windows::on_main_thread(app, move || {
        validate_source(&source_window)?;
        Ok(current_state())
    })
    .await
}

#[tauri::command]
pub async fn begin_winui_panel_transparency_preview(
    source_window: tauri::WebviewWindow,
    transparency: u8,
) -> Result<u64, String> {
    validate_source(&source_window)?;
    let app = source_window.app_handle().clone();
    auxiliary_windows::on_main_thread(app.clone(), move || {
        validate_source(&source_window)?;
        if crate::ONBOARDING_ACTIVE.load(Ordering::SeqCst) {
            return Err("Finish onboarding before previewing panel transparency".into());
        }
        if !source_window.is_focused().unwrap_or(false) {
            return Err("Focus the settings window before previewing panel transparency".into());
        }
        let state = current_state();
        if !state.supported || !state.enabled {
            return Err("Panel transparency adjustment is unavailable right now".into());
        }
        // Coordinate shared preview ownership cleanly when switching from height slider.
        crate::panel_size::cancel(&app);
        let result = {
            let _transition = crate::CLIPBOARD_WINDOW_TRANSITION_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            COORDINATOR.begin_with(transparency, |clamped| {
                apply_preview_begin(&app, &source_window, clamped)
            })
        };
        match result {
            Ok(id) => Ok(id),
            Err(err) => {
                cancel(&app);
                Err(err)
            }
        }
    })
    .await
}

#[tauri::command]
pub async fn update_winui_panel_transparency_preview(
    source_window: tauri::WebviewWindow,
    session_id: u64,
    transparency: u8,
) -> Result<(), String> {
    validate_source(&source_window)?;
    let app = source_window.app_handle().clone();
    auxiliary_windows::on_main_thread(app, move || {
        validate_source(&source_window)?;
        let _transition = crate::CLIPBOARD_WINDOW_TRANSITION_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        COORDINATOR.update_with(session_id, transparency, apply_preview_update)
    })
    .await
}

#[tauri::command]
pub async fn finish_winui_panel_transparency_preview(
    source_window: tauri::WebviewWindow,
    session_id: u64,
    transparency: Option<u8>,
) -> Result<PanelTransparencyState, String> {
    validate_source(&source_window)?;
    let app = source_window.app_handle().clone();
    auxiliary_windows::on_main_thread(app.clone(), move || {
        finish_preview(&app, Some(session_id), transparency)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn clamp_and_default_transparency_follow_bounds() {
        assert_eq!(effective_transparency(None), 50);
        assert_eq!(effective_transparency(Some(0)), 0);
        assert_eq!(effective_transparency(Some(50)), 50);
        assert_eq!(effective_transparency(Some(100)), 100);
        assert_eq!(effective_transparency(Some(180)), 100);
        assert_eq!(clamp_transparency(255), 100);
    }

    #[test]
    fn resolve_state_maps_capabilities_and_serializes_expected_contract() {
        let unsupported = resolve_state(Some(80), false, None);
        assert_eq!(
            serde_json::to_value(&unsupported).unwrap(),
            serde_json::json!({
                "value": 80,
                "supported": false,
                "enabled": false,
                "disabledReason": "unsupported",
            })
        );

        let high_contrast = resolve_state(None, true, Some((true, true)));
        assert_eq!(
            serde_json::to_value(&high_contrast).unwrap(),
            serde_json::json!({
                "value": 50,
                "supported": true,
                "enabled": false,
                "disabledReason": "high_contrast",
            })
        );

        let transparency_off = resolve_state(Some(30), true, Some((false, false)));
        assert_eq!(
            serde_json::to_value(&transparency_off).unwrap(),
            serde_json::json!({
                "value": 30,
                "supported": true,
                "enabled": false,
                "disabledReason": "transparency_off",
            })
        );

        let enabled = resolve_state(Some(120), true, Some((false, true)));
        assert_eq!(
            serde_json::to_value(&enabled).unwrap(),
            serde_json::json!({
                "value": 100,
                "supported": true,
                "enabled": true,
                "disabledReason": serde_json::Value::Null,
            })
        );
    }

    #[test]
    fn preview_coordinator_commits_clamped_value_and_clears_previewing_state() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(dir.path().to_string_lossy().to_string());
        config::save(config::Config::default());

        let coordinator = PreviewCoordinator::new();
        let applied = RefCell::new(Vec::<u8>::new());
        let closed_with = RefCell::new(None::<u8>);

        let session = coordinator
            .begin_with(60, |value| {
                applied.borrow_mut().push(value);
                Ok(())
            })
            .unwrap();
        assert!(coordinator.is_previewing());
        assert!(coordinator.begin_with(70, |_| Ok(())).is_err());

        coordinator
            .update_with(session, 130, |value| {
                applied.borrow_mut().push(value);
                Ok(())
            })
            .unwrap();
        assert_eq!(*applied.borrow(), vec![60, 100]);

        let state = coordinator
            .finish_with(
                Some(session),
                Some(130),
                |configured| {
                    *closed_with.borrow_mut() = Some(configured);
                    Ok(())
                },
                |clamped| config::try_update(|cfg| cfg.winui_panel_transparency = Some(clamped)),
                |_| {},
                || {
                    resolve_state(
                        config::get().winui_panel_transparency,
                        true,
                        Some((false, true)),
                    )
                },
            )
            .unwrap();

        assert!(!coordinator.is_previewing());
        assert_eq!(*closed_with.borrow(), Some(50));
        assert_eq!(config::get().winui_panel_transparency, Some(100));
        assert_eq!(state.value, 100);
        assert!(state.enabled);

        // Stale update or superseded finish after completion is rejected or returns steady state.
        assert!(coordinator.update_with(session, 20, |_| Ok(())).is_err());
        let repeated = coordinator
            .finish_with(
                Some(session),
                Some(20),
                |_| Ok(()),
                |_| unreachable!("no-op finish must not persist"),
                |_| {},
                || {
                    resolve_state(
                        config::get().winui_panel_transparency,
                        true,
                        Some((false, true)),
                    )
                },
            )
            .unwrap();
        assert_eq!(repeated.value, 100);

        config::save(config::Config::default());
    }

    #[test]
    fn preview_coordinator_rolls_back_on_cancel_and_preserves_saved_value() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(dir.path().to_string_lossy().to_string());
        config::save(config::Config {
            winui_panel_transparency: Some(35),
            ..Default::default()
        });

        let coordinator = PreviewCoordinator::new();
        let session = coordinator.begin_with(85, |_| Ok(())).unwrap();
        assert!(coordinator.is_previewing());

        // Mismatched session cannot finish/steal the active session.
        assert!(coordinator
            .finish_with(
                Some(session + 1),
                Some(90),
                |_| Ok(()),
                |_| unreachable!(),
                |_| {},
                || resolve_state(
                    config::get().winui_panel_transparency,
                    true,
                    Some((false, true))
                ),
            )
            .is_err());
        assert!(coordinator.is_previewing());

        // Cancel rolls back without persisting 85.
        let closed_with = RefCell::new(None::<u8>);
        let state = coordinator
            .finish_with(
                None,
                None,
                |configured| {
                    *closed_with.borrow_mut() = Some(configured);
                    Ok(())
                },
                |_| unreachable!("cancel must not persist"),
                |_| {},
                || {
                    resolve_state(
                        config::get().winui_panel_transparency,
                        true,
                        Some((false, true)),
                    )
                },
            )
            .unwrap();
        assert!(!coordinator.is_previewing());
        assert_eq!(*closed_with.borrow(), Some(35));
        assert_eq!(config::get().winui_panel_transparency, Some(35));
        assert_eq!(state.value, 35);

        config::save(config::Config::default());
    }
}
