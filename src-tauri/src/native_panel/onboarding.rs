//! Native macOS onboarding state machine supporting both production onboarding
//! (persisted custom filter tabs, `onboarding_completed`, `ONBOARDING_ACTIVE`)
//! and isolated Debug DEV previews. Window destruction during step 3 shortcut
//! practice retains this small session only.
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::Write,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};
use tauri::{AppHandle, Emitter, Manager};

static NEXT: AtomicU64 = AtomicU64::new(0);
static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static STORE_ACCESS: Mutex<()> = Mutex::new(());

struct Filter {
    id: &'static str,
    item_type: &'static str,
    emoji: &'static str,
    zh: &'static str,
    en: &'static str,
}

// Keep in sync with clipboardTutorial.ts and winui_panel/onboarding.rs; the
// existing IDs and tab schema are shared across WebView, WinUI, and macOS.
const FILTERS: [Filter; 5] = [
    Filter {
        id: "text",
        item_type: "Text",
        emoji: "📝",
        zh: "文本",
        en: "Text",
    },
    Filter {
        id: "image",
        item_type: "Image",
        emoji: "🖼️",
        zh: "图片",
        en: "Image",
    },
    Filter {
        id: "link",
        item_type: "Link",
        emoji: "🔗",
        zh: "链接",
        en: "Link",
    },
    Filter {
        id: "file",
        item_type: "File",
        emoji: "📁",
        zh: "文件",
        en: "File",
    },
    Filter {
        id: "color",
        item_type: "Color",
        emoji: "🎨",
        zh: "颜色",
        en: "Color",
    },
];

impl Filter {
    fn tab_id(&self) -> String {
        format!("tutorial-filter-{}", self.id)
    }

    fn name(&self, language: &'static str) -> String {
        let label = if language == "Chinese" {
            self.zh
        } else {
            crate::language::labels(language)[self.en]
                .as_str()
                .unwrap_or(self.en)
        };
        format!("{} {}", self.emoji, label)
    }

    fn apply(&self, tabs: &mut Vec<Value>, enabled: bool, language: &'static str) {
        let id = self.tab_id();
        match (enabled, tabs.iter().any(|tab| tab["id"] == id)) {
            (true, false) => tabs.push(json!({
                "id": id,
                "name": self.name(language),
                "filter": {
                    "itemType": self.item_type,
                    "appSource": "",
                    "appSources": [],
                    "favorite": "any",
                    "relativeAmount": "",
                    "relativeUnit": "day"
                }
            })),
            (false, true) => tabs.retain(|tab| tab["id"] != id),
            _ => {}
        }
    }
}

fn shortcut_from_config(config: &crate::config::Config) -> String {
    config
        .shortcut_keys
        .main_window
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("Alt+V")
        .to_string()
}

fn filter_flags(tabs: &[Value]) -> [bool; 5] {
    std::array::from_fn(|index| {
        let id = FILTERS[index].tab_id();
        tabs.iter().any(|tab| tab["id"] == id)
    })
}

fn initial_tabs(
    mut tabs: Vec<Value>,
    first_run: bool,
    already_saved: bool,
    language: &'static str,
) -> (Vec<Value>, bool) {
    let initialize = first_run && !already_saved && tabs.is_empty();
    if initialize {
        for filter in FILTERS.iter().filter(|filter| filter.id != "color") {
            filter.apply(&mut tabs, true, language);
        }
    }
    (tabs, initialize)
}

fn update_tutorial_tab_names(tabs: &mut [Value], language: &'static str) -> bool {
    let mut changed = false;
    for tab in tabs.iter_mut() {
        if let Some(filter) = FILTERS.iter().find(|f| tab["id"] == f.tab_id()) {
            let expected = filter.name(language);
            if tab["name"].as_str() != Some(expected.as_str()) {
                tab["name"] = json!(expected);
                changed = true;
            }
        }
    }
    changed
}

fn read_tabs() -> Result<Vec<Value>, String> {
    crate::get_custom_tabs().map(|tabs| tabs.as_array().cloned().unwrap_or_default())
}

fn load_panel_tabs(custom_tabs: &[Value]) -> Vec<super::PanelTab> {
    let custom = Value::Array(custom_tabs.to_vec());
    let tags = crate::clipboard::list_tags().unwrap_or_default();
    let order =
        crate::clipboard::db::read_tab_order(&crate::clipboard::db::db()).unwrap_or_default();
    super::dynamic_tabs(&custom, &tags, &order)
}

#[derive(Debug, PartialEq, Eq)]
enum StepOutcome {
    Continue,
    Finish { complete_onboarding: bool },
    Cancel,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    id: u64,
    revision: u64,
    step: u8,
    filters: [bool; 5],
    shortcut: String,
    assets: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tabs: Option<Vec<super::PanelTab>>,
    #[serde(skip)]
    preview: bool,
    #[serde(skip)]
    language: &'static str,
}

impl Session {
    fn update(
        &mut self,
        step: u8,
        action: &str,
        index: usize,
        enabled: bool,
    ) -> Result<StepOutcome, String> {
        if step != self.step {
            return Err("The tutorial step changed".into());
        }
        match action {
            "next" if self.step < 3 => self.step += 1,
            "back" if self.step > 1 => self.step -= 1,
            "toggle" if self.step == 2 && index < self.filters.len() => {
                self.filters[index] = enabled
            }
            "finish" if self.step == 3 => {
                return Ok(StepOutcome::Finish {
                    complete_onboarding: !self.preview,
                });
            }
            "cancel" => return Ok(StepOutcome::Cancel),
            _ => return Err("Unsupported tutorial action".into()),
        }
        self.revision += 1;
        Ok(StepOutcome::Continue)
    }
}

fn sync_runtime_flags(active: bool, shortcut_demo: bool) {
    crate::ONBOARDING_ACTIVE.store(active, Ordering::SeqCst);
    crate::ONBOARDING_SHORTCUT_DEMO_ENABLED.store(active && shortcut_demo, Ordering::SeqCst);
}

fn prepare_assets(app: &AppHandle) -> Result<BTreeMap<String, String>, String> {
    let directory = app
        .path()
        .app_cache_dir()
        .map_err(|err| err.to_string())?
        .join("native-onboarding");
    std::fs::create_dir_all(&directory).map_err(|err| err.to_string())?;
    let mut assets = BTreeMap::new();
    for (name, bytes) in [
        (
            "background",
            include_bytes!(concat!(env!("OUT_DIR"), "/permission-background.png")).as_slice(),
        ),
        (
            "paste",
            include_bytes!(concat!(env!("OUT_DIR"), "/permission-paste.png")).as_slice(),
        ),
        (
            "shortcut",
            include_bytes!(concat!(env!("OUT_DIR"), "/shortcut-popover.png")).as_slice(),
        ),
        (
            "logo",
            include_bytes!("../../icons/source/vpaste-app-icon-1024.png").as_slice(),
        ),
    ] {
        let version = hex::encode(&Sha256::digest(bytes)[..8]);
        let path = directory.join(format!("{name}-{version}.png"));
        if !path.is_file() {
            let mut file =
                tempfile::NamedTempFile::new_in(&directory).map_err(|err| err.to_string())?;
            file.write_all(bytes).map_err(|err| err.to_string())?;
            file.persist(&path).map_err(|err| err.to_string())?;
        }
        assets.insert(name.into(), path.to_string_lossy().into_owned());
    }
    Ok(assets)
}

fn build_production_session(
    assets: BTreeMap<String, String>,
    config: &crate::config::Config,
) -> Result<(Session, Option<Vec<Value>>), String> {
    let _store = STORE_ACCESS.lock().unwrap_or_else(|err| err.into_inner());
    let language = crate::language::native_code(&config.multilingual);
    let (tabs, initialized) = initial_tabs(
        read_tabs()?,
        !config.onboarding_completed,
        crate::custom_tabs_path().exists(),
        language,
    );
    if initialized {
        crate::save_custom_tabs(json!(tabs))?;
    }
    let filters = filter_flags(&tabs);
    let panel_tabs = load_panel_tabs(&tabs);
    let session = Session {
        id: NEXT.fetch_add(1, Ordering::AcqRel) + 1,
        revision: 1,
        step: 0,
        filters,
        shortcut: shortcut_from_config(config),
        assets,
        tabs: Some(panel_tabs),
        preview: false,
        language,
    };
    Ok((session, initialized.then_some(tabs)))
}

fn toggle_production_filter(
    index: usize,
    enabled: bool,
    language: &'static str,
) -> Result<(Vec<Value>, [bool; 5], Vec<super::PanelTab>), String> {
    let filter = FILTERS
        .get(index)
        .ok_or_else(|| "Unsupported tutorial action".to_string())?;
    let _store = STORE_ACCESS.lock().unwrap_or_else(|err| err.into_inner());
    let mut tabs = read_tabs()?;
    filter.apply(&mut tabs, enabled, language);
    crate::save_custom_tabs(json!(tabs))?;
    let flags = filter_flags(&tabs);
    let panel_tabs = load_panel_tabs(&tabs);
    Ok((tabs, flags, panel_tabs))
}

fn install_production_session(
    assets: BTreeMap<String, String>,
    config: &crate::config::Config,
) -> Result<(bool, Option<Vec<Value>>), String> {
    {
        let active = SESSION.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(state) = active.as_ref().filter(|state| !state.preview) {
            sync_runtime_flags(true, state.step == 3);
            return Ok((false, None));
        }
    }
    let (session, initialized_tabs) = build_production_session(assets, config)?;
    let mut active = SESSION.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(state) = active.as_ref().filter(|state| !state.preview) {
        sync_runtime_flags(true, state.step == 3);
        return Ok((false, initialized_tabs));
    }
    *active = Some(session);
    sync_runtime_flags(true, false);
    Ok((true, initialized_tabs))
}

#[cfg(any(debug_assertions, test))]
fn install_preview_session(
    assets: BTreeMap<String, String>,
    shortcut: String,
    language: &str,
) -> Result<(), String> {
    let mut active = SESSION.lock().unwrap_or_else(|err| err.into_inner());
    if active.as_ref().is_some_and(|state| !state.preview) {
        return Err("Finish the active tutorial before opening a Debug preview".into());
    }
    *active = Some(Session {
        id: NEXT.fetch_add(1, Ordering::AcqRel) + 1,
        revision: 1,
        step: 0,
        filters: [true, true, true, true, false],
        shortcut,
        assets,
        tabs: None,
        preview: true,
        language: crate::language::native_code(language),
    });
    sync_runtime_flags(true, false);
    Ok(())
}

pub(crate) fn active() -> bool {
    SESSION
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .is_some()
}

pub(crate) fn is_production() -> bool {
    SESSION
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .as_ref()
        .is_some_and(|state| !state.preview)
}

pub(super) fn blocks_toggle() -> bool {
    SESSION
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .as_ref()
        .is_some_and(|state| state.step != 3)
}

fn encode(state: Session) -> Value {
    let mut value = serde_json::to_value(state).expect("tutorial session");
    value["permissions"] = json!(crate::get_onboarding_permission_status());
    value["motion"] = serde_json::from_str(include_str!("../../../src/ui/motion/tokens.json"))
        .expect("motion tokens");
    value
}

pub(super) fn snapshot() -> Option<Value> {
    let state = SESSION
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .clone();
    state.map(encode)
}

/// Start production onboarding or reuse an already-active production session.
/// Returns `Ok(true)` when a new session was initialized (caller should present
/// with `reconfigure = true`), or `Ok(false)` when an existing production
/// session is already active (caller should focus/show it without resetting).
pub(super) fn open(app: &AppHandle) -> Result<bool, String> {
    if is_production() {
        let step_is_shortcut = SESSION
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            .is_some_and(|state| state.step == 3);
        sync_runtime_flags(true, step_is_shortcut);
        return Ok(false);
    }
    let config = crate::config::get();
    let assets = prepare_assets(app)?;
    let (created, initialized_tabs) = install_production_session(assets, &config)?;
    if let Some(tabs) = initialized_tabs {
        let _ = app.emit("custom-tabs-changed", json!({ "tabs": tabs }));
    }
    Ok(created)
}

#[cfg(debug_assertions)]
pub(super) fn start_preview(app: &AppHandle, language: &str) -> Result<(), String> {
    if is_production() {
        return Err("Finish the active tutorial before opening a Debug preview".into());
    }
    let assets = prepare_assets(app)?;
    let shortcut = shortcut_from_config(&crate::config::get());
    install_preview_session(assets, shortcut, language)
}

pub(super) fn close() -> bool {
    let cleared = SESSION
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .take()
        .is_some();
    sync_runtime_flags(false, false);
    cleared
}

pub(super) fn clear_on_unexpected_close() {
    if blocks_toggle() {
        let _ = close();
    }
}

fn apply_config_refresh(
    language_changed: bool,
    saved: &crate::config::Config,
) -> Option<(bool, Option<Vec<Value>>)> {
    let language = crate::language::native_code(&saved.multilingual);
    let shortcut = shortcut_from_config(saved);
    if !is_production() {
        return None;
    }
    let updated_tabs = if language_changed {
        let _store = STORE_ACCESS.lock().unwrap_or_else(|err| err.into_inner());
        read_tabs().ok().map(|mut tabs| {
            let changed = update_tutorial_tab_names(&mut tabs, language);
            let persisted = changed && crate::save_custom_tabs(json!(tabs)).is_ok();
            let flags = filter_flags(&tabs);
            let panel_tabs = load_panel_tabs(&tabs);
            (flags, panel_tabs, persisted.then_some(tabs))
        })
    } else {
        None
    };

    let mut active = SESSION.lock().unwrap_or_else(|err| err.into_inner());
    let state = active.as_mut().filter(|state| !state.preview)?;
    state.language = language;
    state.shortcut = shortcut;
    let emitted = if let Some((flags, panel_tabs, persisted_tabs)) = updated_tabs {
        state.filters = flags;
        state.tabs = Some(panel_tabs);
        persisted_tabs
    } else {
        None
    };
    state.revision += 1;
    Some((true, emitted))
}

pub(crate) fn refresh_from_config(
    app: &AppHandle,
    previous: &crate::config::Config,
    saved: &crate::config::Config,
) {
    let language_changed = previous.multilingual != saved.multilingual;
    let theme_changed = previous.theme_mode != saved.theme_mode;
    let shortcut_changed = previous.shortcut_keys.main_window != saved.shortcut_keys.main_window;
    if !language_changed && !theme_changed && !shortcut_changed {
        return;
    }
    let Some((_, emitted_tabs)) = apply_config_refresh(language_changed, saved) else {
        return;
    };
    if let Some(tabs) = emitted_tabs {
        let _ = app.emit("custom-tabs-changed", json!({ "tabs": tabs }));
    }
    let _ = super::present(
        app.clone(),
        saved.multilingual.clone(),
        saved.theme_mode.clone(),
        false,
        true,
        None,
    );
}

fn commit_exit_in_session(
    onboarding_id: u64,
    step: u8,
    action: &str,
) -> Result<StepOutcome, String> {
    let mut session = SESSION.lock().unwrap_or_else(|err| err.into_inner());
    let state = session
        .as_mut()
        .filter(|state| state.id == onboarding_id)
        .ok_or("The tutorial is no longer active")?;
    let outcome = state.update(step, action, 0, false)?;
    match outcome {
        StepOutcome::Continue => {
            sync_runtime_flags(true, state.step == 3);
        }
        StepOutcome::Finish { .. } | StepOutcome::Cancel => {
            *session = None;
            sync_runtime_flags(false, false);
        }
    }
    Ok(outcome)
}

pub(super) async fn handle(app: AppHandle, request: &super::Request) -> Result<Value, String> {
    if request.target == "status" {
        let session = SESSION.lock().unwrap_or_else(|err| err.into_inner());
        let state = session
            .as_ref()
            .filter(|state| state.id == request.onboarding_id)
            .ok_or("The tutorial is no longer active")?;
        return Ok(encode(state.clone()));
    }

    if request.target == "permission" {
        let preview = {
            let session = SESSION.lock().unwrap_or_else(|err| err.into_inner());
            let state = session
                .as_ref()
                .filter(|state| state.id == request.onboarding_id)
                .ok_or("The tutorial is no longer active")?;
            if state.step != 1
                || request.step != 1
                || !matches!(request.kind.as_str(), "background" | "paste")
            {
                return Err("Permission is unavailable at this tutorial step".into());
            }
            state.preview
        };
        let (language, theme) = if preview {
            (Some(request.language.clone()), Some(request.theme.clone()))
        } else {
            (Some(crate::config::get().multilingual), None)
        };
        crate::open_onboarding_permission_window_from_source(
            app,
            None,
            request.kind.clone(),
            language,
            theme,
        )
        .await?;
        return Ok(snapshot().unwrap_or(Value::Null));
    }

    if request.target == "toggle" {
        let toggle_context = {
            let mut session = SESSION.lock().unwrap_or_else(|err| err.into_inner());
            let state = session
                .as_mut()
                .filter(|state| state.id == request.onboarding_id)
                .ok_or("The tutorial is no longer active")?;
            if state.step != request.step {
                return Err("The tutorial step changed".into());
            }
            if state.step != 2 || request.start >= FILTERS.len() {
                return Err("Unsupported tutorial action".into());
            }
            if state.preview {
                state.filters[request.start] = request.enabled;
                state.revision += 1;
                return Ok(encode(state.clone()));
            }
            (state.id, state.language)
        };

        let (saved_tabs, flags, panel_tabs) =
            toggle_production_filter(request.start, request.enabled, toggle_context.1)?;
        let _ = app.emit("custom-tabs-changed", json!({ "tabs": saved_tabs }));

        let updated = {
            let mut session = SESSION.lock().unwrap_or_else(|err| err.into_inner());
            let state = session
                .as_mut()
                .filter(|state| state.id == toggle_context.0)
                .ok_or("The tutorial is no longer active")?;
            state.filters = flags;
            state.tabs = Some(panel_tabs);
            state.revision += 1;
            encode(state.clone())
        };
        return Ok(updated);
    }

    let outcome = commit_exit_in_session(request.onboarding_id, request.step, &request.target)?;
    match outcome {
        StepOutcome::Continue => Ok(snapshot().unwrap_or(Value::Null)),
        StepOutcome::Finish {
            complete_onboarding,
        } => {
            if complete_onboarding {
                crate::mark_onboarding_completed(&app);
            }
            let config = crate::config::get();
            super::present(
                app,
                config.multilingual,
                config.theme_mode,
                false,
                true,
                None,
            )?;
            Ok(Value::Null)
        }
        StepOutcome::Cancel => {
            let config = crate::config::get();
            super::present(
                app,
                config.multilingual,
                config.theme_mode,
                false,
                true,
                None,
            )?;
            Ok(Value::Null)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session {
            id: 1,
            revision: 1,
            step: 0,
            filters: [true, true, true, true, false],
            shortcut: "Alt+V".into(),
            assets: BTreeMap::new(),
            tabs: None,
            preview: true,
            language: "Chinese",
        }
    }

    struct SessionReset;
    impl Drop for SessionReset {
        fn drop(&mut self) {
            let _ = close();
        }
    }

    #[test]
    fn preview_keeps_filter_drafts_and_requires_the_current_step() {
        let mut state = session();
        assert!(state.update(0, "toggle", 0, false).is_err());
        assert_eq!(
            state.update(0, "next", 0, false).unwrap(),
            StepOutcome::Continue
        );
        assert!(state.update(0, "next", 0, false).is_err());
        assert_eq!(
            state.update(1, "next", 0, false).unwrap(),
            StepOutcome::Continue
        );
        assert_eq!(
            state.update(2, "toggle", 4, true).unwrap(),
            StepOutcome::Continue
        );
        assert!(state.filters[4]);
        assert!(state.update(2, "toggle", 5, true).is_err());
        assert!(state.update(2, "finish", 0, false).is_err());
        assert_eq!(
            state.update(2, "next", 0, false).unwrap(),
            StepOutcome::Continue
        );
        let restored = state.clone();
        assert_eq!(restored.step, 3);
        assert_eq!(
            state.update(3, "finish", 0, false).unwrap(),
            StepOutcome::Finish {
                complete_onboarding: false
            }
        );
    }

    #[test]
    fn permissions_are_optional_and_cancel_does_not_complete_formal_onboarding() {
        let mut state = session();
        state.preview = false;
        assert_eq!(
            state.update(0, "next", 0, false).unwrap(),
            StepOutcome::Continue
        );
        assert_eq!(
            state.update(1, "next", 0, false).unwrap(),
            StepOutcome::Continue
        );
        assert_eq!(
            state.update(2, "back", 0, false).unwrap(),
            StepOutcome::Continue
        );
        assert_eq!(state.step, 1);
        assert_eq!(
            state.update(1, "cancel", 0, false).unwrap(),
            StepOutcome::Cancel
        );
        assert!(state.update(1, "unknown", 0, false).is_err());
    }

    #[test]
    fn first_run_defaults_match_shipping_and_do_not_replace_saved_empty_filters() {
        let (localized, _) = initial_tabs(vec![], true, false, "ja");
        assert_eq!(localized[0]["name"], "📝 テキスト");
        let (tabs, initialize) = initial_tabs(vec![], true, false, "English");
        assert!(initialize);
        let ids: Vec<_> = tabs.iter().map(|tab| tab["id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            [
                "tutorial-filter-text",
                "tutorial-filter-image",
                "tutorial-filter-link",
                "tutorial-filter-file"
            ]
        );
        assert_eq!(filter_flags(&tabs), [true, true, true, true, false]);
        assert!(initial_tabs(vec![], true, true, "English").0.is_empty());
        assert!(initial_tabs(vec![], false, false, "English").0.is_empty());
    }

    #[cfg(debug_assertions)]
    struct TestEnv {
        _lock: std::sync::MutexGuard<'static, ()>,
        _root: tempfile::TempDir,
        previous_dir: Option<String>,
        previous_config: Option<crate::config::Config>,
    }

    #[cfg(debug_assertions)]
    impl TestEnv {
        fn new(onboarding_completed: bool, multilingual: &str) -> Self {
            let lock = crate::TEST_APP_DATA_LOCK
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            let _ = close();
            let root = tempfile::tempdir().unwrap();
            let storage_dir = root.path().to_string_lossy().into_owned();
            let previous_dir = crate::GLOBAL_APP_DATA_DIR
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .replace(storage_dir.clone());
            let mut config = crate::config::Config {
                storage_dir,
                multilingual: multilingual.to_string(),
                onboarding_completed,
                ..Default::default()
            };
            config.shortcut_keys.main_window = Some("Alt+V".into());
            let previous_config = crate::config::replace_test_cache(Some(config));
            crate::invalidate_custom_tabs_cache_for(&crate::custom_tabs_path());
            crate::clipboard::db::init();
            Self {
                _lock: lock,
                _root: root,
                previous_dir,
                previous_config,
            }
        }
    }

    #[cfg(debug_assertions)]
    impl Drop for TestEnv {
        fn drop(&mut self) {
            let _ = close();
            crate::invalidate_custom_tabs_cache_for(&crate::custom_tabs_path());
            *crate::GLOBAL_APP_DATA_DIR
                .lock()
                .unwrap_or_else(|err| err.into_inner()) = self.previous_dir.take();
            crate::config::replace_test_cache(self.previous_config.take());
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn production_open_and_toggle_persist_custom_tabs_and_preserve_user_tabs() {
        let _env = TestEnv::new(true, "Chinese");
        let existing = json!([
            {
                "id": "user-custom-1",
                "name": "⭐ 工作",
                "filter": {
                    "itemType": "Text",
                    "appSource": "Xcode",
                    "appSources": ["Xcode"],
                    "favorite": "any",
                    "relativeAmount": "",
                    "relativeUnit": "day"
                }
            },
            {
                "id": "tutorial-filter-text",
                "name": "📝 文本",
                "filter": {
                    "itemType": "Text",
                    "appSource": "",
                    "appSources": [],
                    "favorite": "any",
                    "relativeAmount": "",
                    "relativeUnit": "day"
                }
            }
        ]);
        crate::save_custom_tabs(existing).unwrap();

        let config = crate::config::get();
        let (created, initialized) = install_production_session(BTreeMap::new(), &config).unwrap();
        assert!(created);
        assert!(initialized.is_none());
        assert!(active());
        assert!(is_production());
        assert!(crate::ONBOARDING_ACTIVE.load(Ordering::SeqCst));

        let snap = snapshot().unwrap();
        assert_eq!(snap["filters"], json!([true, false, false, false, false]));
        let tab_ids: Vec<_> = snap["tabs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tab| tab["id"].as_str().unwrap())
            .collect();
        assert_eq!(tab_ids, ["user-custom-1", "tutorial-filter-text"]);

        let (saved, flags, panel_tabs) = toggle_production_filter(4, true, "Chinese").unwrap();
        assert_eq!(flags, [true, false, false, false, true]);
        assert_eq!(saved.len(), 3);
        assert_eq!(saved[0]["id"], "user-custom-1");
        assert_eq!(saved[2]["id"], "tutorial-filter-color");
        assert_eq!(saved[2]["name"], "🎨 颜色");
        assert_eq!(
            panel_tabs.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            [
                "user-custom-1",
                "tutorial-filter-text",
                "tutorial-filter-color"
            ]
        );

        // Removing a tutorial filter must leave user custom tabs intact.
        let (saved_after, flags_after, _) = toggle_production_filter(0, false, "Chinese").unwrap();
        assert_eq!(flags_after, [false, false, false, false, true]);
        assert_eq!(
            saved_after
                .iter()
                .map(|tab| tab["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["user-custom-1", "tutorial-filter-color"]
        );

        let on_disk = read_tabs().unwrap();
        assert_eq!(on_disk, saved_after);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn production_first_run_seeds_default_filters_and_finish_vs_cancel_semantics() {
        let _env = TestEnv::new(false, "English");
        let config = crate::config::get();
        assert!(!config.onboarding_completed);
        assert!(!crate::custom_tabs_path().exists());

        let (created, initialized) = install_production_session(BTreeMap::new(), &config).unwrap();
        assert!(created);
        assert_eq!(initialized.as_ref().unwrap().len(), 4);
        assert!(crate::custom_tabs_path().exists());
        assert_eq!(read_tabs().unwrap().len(), 4);

        let id = snapshot().unwrap()["id"].as_u64().unwrap();
        assert_eq!(
            commit_exit_in_session(id, 0, "next").unwrap(),
            StepOutcome::Continue
        );
        assert!(!crate::ONBOARDING_SHORTCUT_DEMO_ENABLED.load(Ordering::SeqCst));
        // Cancel clears ONBOARDING_ACTIVE without marking onboarding_completed.
        assert_eq!(
            commit_exit_in_session(id, 1, "cancel").unwrap(),
            StepOutcome::Cancel
        );
        assert!(!active());
        assert!(!crate::ONBOARDING_ACTIVE.load(Ordering::SeqCst));
        assert!(!crate::config::get().onboarding_completed);

        // Re-opening after cancel does NOT re-seed defaults (custom_tabs_path exists).
        let (created_again, initialized_again) =
            install_production_session(BTreeMap::new(), &crate::config::get()).unwrap();
        assert!(created_again);
        assert!(initialized_again.is_none());

        let id2 = snapshot().unwrap()["id"].as_u64().unwrap();
        commit_exit_in_session(id2, 0, "next").unwrap();
        commit_exit_in_session(id2, 1, "next").unwrap();
        commit_exit_in_session(id2, 2, "next").unwrap();
        assert!(crate::ONBOARDING_SHORTCUT_DEMO_ENABLED.load(Ordering::SeqCst));
        assert!(!blocks_toggle());

        // Unexpected close during step 3 shortcut practice preserves the session.
        clear_on_unexpected_close();
        assert!(active());
        assert!(crate::ONBOARDING_ACTIVE.load(Ordering::SeqCst));

        // Finish on step 3 returns complete_onboarding = true and clears active flags.
        let outcome = commit_exit_in_session(id2, 3, "finish").unwrap();
        assert_eq!(
            outcome,
            StepOutcome::Finish {
                complete_onboarding: true
            }
        );
        assert!(crate::mark_onboarding_completed_in_config());
        assert!(crate::config::get().onboarding_completed);
        assert!(!crate::mark_onboarding_completed_in_config());
        assert!(!active());
        assert!(!crate::ONBOARDING_ACTIVE.load(Ordering::SeqCst));
        assert!(!crate::ONBOARDING_SHORTCUT_DEMO_ENABLED.load(Ordering::SeqCst));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn preview_mode_is_isolated_and_cannot_clobber_active_production_onboarding() {
        let _env = TestEnv::new(false, "Chinese");
        assert!(!crate::custom_tabs_path().exists());

        install_preview_session(BTreeMap::new(), "Alt+V".into(), "English").unwrap();
        assert!(active());
        assert!(!is_production());
        assert!(crate::ONBOARDING_ACTIVE.load(Ordering::SeqCst));
        let snap = snapshot().unwrap();
        assert!(snap.get("tabs").is_none());
        // Preview must not create or touch custom_tabs.json.
        assert!(!crate::custom_tabs_path().exists());

        let preview_id = snap["id"].as_u64().unwrap();
        commit_exit_in_session(preview_id, 0, "next").unwrap();
        commit_exit_in_session(preview_id, 1, "next").unwrap();
        commit_exit_in_session(preview_id, 2, "next").unwrap();
        assert_eq!(
            commit_exit_in_session(preview_id, 3, "finish").unwrap(),
            StepOutcome::Finish {
                complete_onboarding: false
            }
        );
        assert!(!crate::custom_tabs_path().exists());
        assert!(!crate::config::get().onboarding_completed);

        // Starting production onboarding prevents Debug preview from replacing it.
        let config = crate::config::get();
        let (created, _) = install_production_session(BTreeMap::new(), &config).unwrap();
        assert!(created);
        assert!(install_preview_session(BTreeMap::new(), "Alt+V".into(), "English").is_err());

        // Re-opening production onboarding preserves the active step instead of resetting it.
        let prod_id = snapshot().unwrap()["id"].as_u64().unwrap();
        commit_exit_in_session(prod_id, 0, "next").unwrap();
        commit_exit_in_session(prod_id, 1, "next").unwrap();
        let (recreated, _) = install_production_session(BTreeMap::new(), &config).unwrap();
        assert!(!recreated);
        let reused = snapshot().unwrap();
        assert_eq!(reused["id"].as_u64().unwrap(), prod_id);
        assert_eq!(reused["step"].as_u64().unwrap(), 2);

        // Unexpected close during step 2 clears session and ONBOARDING_ACTIVE.
        clear_on_unexpected_close();
        assert!(!active());
        assert!(!crate::ONBOARDING_ACTIVE.load(Ordering::SeqCst));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn config_language_change_updates_production_tutorial_tab_names_only() {
        let _env = TestEnv::new(true, "Chinese");
        crate::save_custom_tabs(json!([
            {"id": "mine", "name": "My Tab", "filter": {"itemType": "Text"}},
            {"id": "tutorial-filter-text", "name": "📝 文本", "filter": {"itemType": "Text"}}
        ]))
        .unwrap();
        let mut config = crate::config::get();
        install_production_session(BTreeMap::new(), &config).unwrap();

        config.multilingual = "English".into();
        config.shortcut_keys.main_window = Some("Command+Shift+V".into());
        let (updated, emitted) = apply_config_refresh(true, &config).unwrap();
        assert!(updated);
        let emitted = emitted.unwrap();
        assert_eq!(emitted[0]["name"], "My Tab");
        assert_eq!(emitted[1]["name"], "📝 Text");
        let snap = snapshot().unwrap();
        assert_eq!(snap["shortcut"], "Command+Shift+V");
        assert_eq!(snap["tabs"][0]["name"], "My Tab");
        assert_eq!(snap["tabs"][1]["name"], "📝 Text");
    }

    #[test]
    fn unexpected_close_guard_only_preserves_step_3() {
        let _reset = SessionReset;
        let _lock = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        install_preview_session(BTreeMap::new(), "Alt+V".into(), "Chinese").unwrap();
        assert!(blocks_toggle());
        clear_on_unexpected_close();
        assert!(!active());
        assert!(!crate::ONBOARDING_ACTIVE.load(Ordering::SeqCst));
    }
}
