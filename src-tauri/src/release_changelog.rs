use std::cmp::Ordering;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use chrono::DateTime;
use semver::Version;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, WebviewWindow};

use crate::app_updater::{self, UpdateSource};
use crate::auxiliary_windows::{self, WindowKind};

const MAX_FEED_BYTES: usize = 512 * 1024;
const MAX_RELEASES: usize = 20;
const SNAPSHOT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/changelog-snapshot.json"));
const LABEL: &str = "changelog";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Channel {
    Stable,
    Rc,
}

impl Channel {
    fn current() -> Self {
        if option_env!("VPASTE_UPDATE_CHANNEL") == Some("rc") {
            Self::Rc
        } else {
            Self::Stable
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Rc => "rc",
        }
    }

    fn accepts(self, version: &Version) -> bool {
        if !version.build.is_empty() {
            return false;
        }
        match self {
            Self::Stable => version.pre.is_empty(),
            Self::Rc => version
                .pre
                .as_str()
                .strip_prefix("rc.")
                .is_some_and(|number| {
                    !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
                }),
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum NoteType {
    Note,
    Feature,
    Improvement,
    Fix,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Platform {
    Windows,
    Macos,
    Linux,
}

#[derive(Clone, Deserialize, Serialize)]
struct Note {
    #[serde(rename = "type")]
    kind: NoteType,
    title: String,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    platform: Option<Platform>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Notes {
    en: Vec<Note>,
    zh: Vec<Note>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Release {
    version: String,
    published_at: String,
    notes: Notes,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Feed {
    schema_version: u8,
    channel: Channel,
    releases: Vec<Release>,
}

impl Feed {
    fn decode(bytes: &[u8], channel: Channel) -> Option<Self> {
        if bytes.len() > MAX_FEED_BYTES {
            return None;
        }
        let feed: Self = serde_json::from_slice(bytes).ok()?;
        if feed.schema_version != 1
            || feed.channel != channel
            || !(1..=MAX_RELEASES).contains(&feed.releases.len())
        {
            return None;
        }
        let mut previous: Option<Version> = None;
        for release in &feed.releases {
            let version = Version::parse(&release.version).ok()?;
            if !channel.accepts(&version)
                || previous.is_some_and(|prior| prior <= version)
                || DateTime::parse_from_rfc3339(&release.published_at).is_err()
                || [&release.notes.en, &release.notes.zh].iter().any(|notes| {
                    notes.is_empty()
                        || notes
                            .iter()
                            .any(|note| note.title.trim().is_empty() || note.text.trim().is_empty())
                })
            {
                return None;
            }
            previous = Some(version);
        }
        Some(feed)
    }

    fn latest(&self) -> Version {
        Version::parse(&self.releases[0].version).expect("validated changelog feed")
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChangelogPayload {
    current_version: String,
    previous_version: Option<String>,
    platform: &'static str,
    source: UpdateSource,
    releases: Vec<Release>,
}

#[derive(Default)]
pub(crate) struct ChangelogWindow {
    open: tokio::sync::Mutex<()>,
    payload: Mutex<Option<ChangelogPayload>>,
}

#[derive(Debug, PartialEq, Eq)]
enum StartupDecision {
    Seed,
    Upgrade(Version),
    Skip,
}

fn startup_decision(current: &Version, seen: Option<&str>) -> StartupDecision {
    match seen.and_then(|value| Version::parse(value).ok()) {
        None => StartupDecision::Seed,
        Some(previous) if current.cmp_precedence(&previous) == Ordering::Greater => {
            StartupDecision::Upgrade(previous)
        }
        Some(_) => StartupDecision::Skip,
    }
}

fn mark_seen(current: &Version) -> Result<(), String> {
    let seen = config_seen();
    if startup_decision(current, seen.as_deref()) == StartupDecision::Skip {
        return Ok(());
    }
    crate::config::try_update(|config| {
        if startup_decision(current, config.last_seen_changelog_version.as_deref())
            != StartupDecision::Skip
        {
            config.last_seen_changelog_version = Some(current.to_string());
        }
    })?;
    Ok(())
}

fn config_seen() -> Option<String> {
    crate::config::get().last_seen_changelog_version
}

fn endpoint(
    channel: Channel,
    public_feed: bool,
    debug_changelog: Option<&str>,
    debug_update: Option<&str>,
) -> Option<reqwest::Url> {
    let url = if let Some(value) = debug_changelog {
        reqwest::Url::parse(value.trim()).ok()?
    } else if let Some(value) = debug_update {
        reqwest::Url::parse(value)
            .ok()?
            .join("changelog.json")
            .ok()?
    } else if public_feed {
        reqwest::Url::parse(&format!(
            "https://vpaste.app/download/{}/changelog.json",
            channel.as_str()
        ))
        .ok()?
    } else {
        return None;
    };
    (matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

async fn fetch_feed(url: reqwest::Url) -> Option<Vec<u8>> {
    let mut response = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?
        .get(url)
        .send()
        .await
        .ok()?;
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|length| length > MAX_FEED_BYTES as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > MAX_FEED_BYTES - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

fn read_cached_feed(path: &Path, channel: Channel) -> Option<Feed> {
    let reader = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    reader
        .take((MAX_FEED_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    Feed::decode(&bytes, channel)
}

fn cache_feed(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().expect("changelog cache path has a parent");
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.persist(path)?;
    Ok(())
}

fn with_snapshot(feed: Option<Feed>, snapshot: Option<Feed>, current: &Version) -> Vec<Release> {
    let mut releases = feed.map(|feed| feed.releases).unwrap_or_default();
    let version = current.to_string();
    if !releases.iter().any(|release| release.version == version) {
        if let Some(release) = snapshot.and_then(|snapshot| {
            snapshot
                .releases
                .into_iter()
                .find(|release| release.version == version)
        }) {
            releases.push(release);
        }
    }
    releases
}

async fn load_releases(current: &Version) -> Vec<Release> {
    let channel = Channel::current();
    let debug_changelog = if cfg!(debug_assertions) {
        std::env::var("VPASTE_DEBUG_CHANGELOG_ENDPOINT").ok()
    } else {
        None
    };
    let debug_update = app_updater::debug_update_endpoint();
    let cache_scope = if debug_changelog.is_some() || debug_update.is_some() {
        format!("debug-{}", channel.as_str())
    } else {
        channel.as_str().to_owned()
    };
    let cache = PathBuf::from(crate::app_runtime_dir(&[
        "changelog",
        &cache_scope,
        "changelog.json",
    ]));
    let read_path = cache.clone();
    let mut feed =
        tauri::async_runtime::spawn_blocking(move || read_cached_feed(&read_path, channel))
            .await
            .ok()
            .flatten();
    if let Some(url) = endpoint(
        channel,
        app_updater::public_update_feed_enabled(),
        debug_changelog.as_deref(),
        debug_update.as_deref(),
    ) {
        if let Some(bytes) = fetch_feed(url).await {
            if let Some(fresh) = Feed::decode(&bytes, channel) {
                if feed
                    .as_ref()
                    .is_none_or(|cached| fresh.latest() >= cached.latest())
                {
                    feed = Some(fresh);
                    let _ = tauri::async_runtime::spawn_blocking(move || {
                        if let Err(error) = cache_feed(&cache, &bytes) {
                            log::warn!("Could not cache release notes: {error}");
                        }
                    })
                    .await;
                }
            }
        }
    }
    with_snapshot(feed, Feed::decode(SNAPSHOT, channel), current)
}

pub(crate) fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Err(error) = show(app, None).await {
            log::warn!("Could not show startup release notes: {error}");
        }
    });
}

async fn show(app: AppHandle, source: Option<WebviewWindow>) -> Result<(), String> {
    let state = app.state::<ChangelogWindow>();
    let _open = state.open.lock().await;
    let current = app.package_info().version.clone();
    let previous_version = if source.is_none() {
        match startup_decision(&current, config_seen().as_deref()) {
            StartupDecision::Seed => return mark_seen(&current),
            StartupDecision::Skip => return Ok(()),
            StartupDecision::Upgrade(previous) => Some(previous.to_string()),
        }
    } else {
        None
    };

    if let Some(window) = app.get_webview_window(LABEL) {
        if auxiliary_windows::is_open(&window) && window.is_visible().unwrap_or(false) {
            return window.set_focus().map_err(|error| error.to_string());
        }
    }
    let releases = load_releases(&current).await;
    *state.payload.lock().unwrap() = Some(ChangelogPayload {
        current_version: current.to_string(),
        previous_version,
        platform: std::env::consts::OS,
        source: app_updater::update_source(),
        releases,
    });

    let result = async {
        let window = auxiliary_windows::ensure(&app, WindowKind::Changelog).await?;
        let owner = app.clone();
        auxiliary_windows::on_main_thread(app.clone(), move || {
            if !auxiliary_windows::is_open(&window) {
                return Err("Release notes window closed before reveal".into());
            }
            if let Some(source) = source.filter(|source| auxiliary_windows::is_open(source)) {
                crate::center_window_on_source_monitor(&window, &source)?;
            } else {
                let monitor = owner
                    .cursor_position()
                    .ok()
                    .and_then(|cursor| owner.monitor_from_point(cursor.x, cursor.y).ok().flatten())
                    .or_else(|| crate::target_main_monitor(&owner));
                crate::center_window_on_monitor(&window, monitor)?;
            }
            window.show().map_err(|error| error.to_string())?;
            if let Err(error) = window.set_focus() {
                log::warn!("Could not focus release notes: {error}");
            }
            let _ = AsRef::<tauri::Webview>::as_ref(&window).set_focus();
            Ok(())
        })
        .await
    }
    .await;
    if result.is_err() {
        *state.payload.lock().unwrap() = None;
        if let Some(window) = app.get_webview_window(LABEL) {
            let _ = auxiliary_windows::destroy(&window);
        }
    }
    result
}

#[tauri::command]
pub(crate) async fn open_changelog_window(window: WebviewWindow) -> Result<(), String> {
    if window.label() != "config" {
        return Err("Release notes must be opened from Settings".into());
    }
    show(window.app_handle().clone(), Some(window)).await
}

#[tauri::command]
pub(crate) fn get_changelog(window: WebviewWindow) -> Result<ChangelogPayload, String> {
    if window.label() != LABEL {
        return Err("Invalid release notes window".into());
    }
    window
        .state::<ChangelogWindow>()
        .payload
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| "Release notes window is no longer open".into())
}

pub(crate) fn close_requested(window: &tauri::Window) -> Result<(), String> {
    let state = window.state::<ChangelogWindow>();
    let mut payload = state.payload.lock().unwrap();
    if payload.is_some() && window.is_visible().unwrap_or(false) {
        if let Err(error) = mark_seen(&window.app_handle().package_info().version) {
            log::warn!("Could not save the last seen release notes version: {error}");
        }
    }
    auxiliary_windows::destroy_native(window)?;
    *payload = None;
    Ok(())
}

#[tauri::command]
pub(crate) fn close_changelog_window(window: tauri::Window) -> Result<(), String> {
    if window.label() != LABEL {
        return Err("Invalid release notes window".into());
    }
    close_requested(&window)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn version(value: &str) -> Version {
        Version::parse(value).unwrap()
    }

    fn feed_json(version: &str) -> Value {
        json!({
            "schemaVersion": 1,
            "channel": "stable",
            "releases": [{
                "version": version,
                "publishedAt": "2026-12-01T00:00:00Z",
                "notes": {
                    "en": [{ "type": "fix", "title": "Search", "text": "Fixed a focus issue" }],
                    "zh": [{ "type": "fix", "title": "搜索", "text": "修复焦点问题" }]
                }
            }]
        })
    }

    fn decode(value: &Value) -> Option<Feed> {
        Feed::decode(&serde_json::to_vec(value).unwrap(), Channel::Stable)
    }

    #[test]
    fn startup_seeds_fresh_and_legacy_profiles_and_only_upgrades_unseen_versions() {
        let rc2 = version("2.0.0-rc.2");
        let rc10 = version("2.0.0-rc.10");
        let stable = version("2.0.0");
        assert_eq!(startup_decision(&rc2, None), StartupDecision::Seed);
        assert_eq!(
            startup_decision(&rc2, Some("invalid")),
            StartupDecision::Seed
        );
        assert_eq!(
            startup_decision(&rc2, Some("2.0.0-rc.2")),
            StartupDecision::Skip
        );
        assert_eq!(
            startup_decision(&rc2, Some("2.0.0-rc.10")),
            StartupDecision::Skip
        );
        assert_eq!(
            startup_decision(&rc10, Some("2.0.0-rc.2")),
            StartupDecision::Upgrade(rc2)
        );
        assert_eq!(
            startup_decision(&stable, Some("2.0.0-rc.10")),
            StartupDecision::Upgrade(rc10)
        );
        assert_eq!(
            startup_decision(&stable, Some("2.0.0+first")),
            StartupDecision::Skip
        );
    }

    #[test]
    fn last_seen_survives_restarts_settings_updates_and_downgrades() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(dir.path().to_string_lossy().into_owned());
        let mut legacy = serde_json::to_value(crate::config::Config::default()).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("last_seen_changelog_version");
        let stale_config: crate::config::Config = serde_json::from_value(legacy).unwrap();
        assert_eq!(stale_config.last_seen_changelog_version, None);
        crate::config::save(stale_config.clone());

        mark_seen(&version("1.5.0")).unwrap();
        assert_eq!(
            startup_decision(&version("1.6.0"), config_seen().as_deref()),
            StartupDecision::Upgrade(version("1.5.0"))
        );
        assert_eq!(config_seen().as_deref(), Some("1.5.0"));
        mark_seen(&version("1.6.0")).unwrap();
        crate::persist_settings_config(stale_config).unwrap();
        mark_seen(&version("1.5.0")).unwrap();

        let bytes = std::fs::read(dir.path().join("config.json")).unwrap();
        let disk_config: crate::config::Config = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            disk_config.last_seen_changelog_version.as_deref(),
            Some("1.6.0")
        );
        assert_eq!(
            startup_decision(
                &version("1.6.0"),
                disk_config.last_seen_changelog_version.as_deref()
            ),
            StartupDecision::Skip
        );
        crate::config::save(crate::config::Config::default());
    }

    #[test]
    fn validates_the_feed_and_combines_cached_releases_with_the_current_snapshot() {
        let older = feed_json("1.5.1");
        let current = feed_json("1.6.0");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stable/changelog.json");
        cache_feed(&path, &serde_json::to_vec(&older).unwrap()).unwrap();
        let releases = with_snapshot(
            read_cached_feed(&path, Channel::Stable),
            decode(&current),
            &version("1.6.0"),
        );
        assert_eq!(
            releases
                .iter()
                .map(|release| release.version.as_str())
                .collect::<Vec<_>>(),
            ["1.5.1", "1.6.0"]
        );
        assert_eq!(
            with_snapshot(decode(&current), decode(&current), &version("1.6.0")).len(),
            1
        );
        assert!(with_snapshot(None, decode(&older), &version("1.6.0")).is_empty());
        assert!(read_cached_feed(&path, Channel::Rc).is_none());
        cache_feed(&path, &vec![b' '; MAX_FEED_BYTES + 1]).unwrap();
        assert!(read_cached_feed(&path, Channel::Stable).is_none());

        let mut duplicate = current.clone();
        duplicate["releases"]
            .as_array_mut()
            .unwrap()
            .push(current["releases"][0].clone());
        assert!(decode(&duplicate).is_none());
        let mut bad_note = current;
        bad_note["releases"][0]["notes"]["en"][0]["platform"] = json!("invalid");
        assert!(decode(&bad_note).is_none());
    }

    #[test]
    fn production_is_opt_in_and_debug_can_use_a_local_sibling_or_explicit_endpoint() {
        assert!(endpoint(Channel::Stable, false, None, None).is_none());
        assert_eq!(
            endpoint(Channel::Rc, true, None, None).unwrap().as_str(),
            "https://vpaste.app/download/rc/changelog.json"
        );
        assert_eq!(
            endpoint(
                Channel::Stable,
                false,
                None,
                Some("http://localhost:1423/mock/latest.json")
            )
            .unwrap()
            .as_str(),
            "http://localhost:1423/mock/changelog.json"
        );
        assert_eq!(
            endpoint(
                Channel::Stable,
                true,
                Some("http://localhost:1423/fixture"),
                None
            )
            .unwrap()
            .as_str(),
            "http://localhost:1423/fixture"
        );
        assert!(endpoint(Channel::Stable, true, Some("file:///private/fixture"), None).is_none());
    }
}
