use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::{engine::general_purpose, Engine as _};
use chrono::{Local, Utc};
use lazy_static::lazy_static;
use log::{error, info};
use rusqlite::types::Value;
use rusqlite::{params_from_iter, Error, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::hash::Hasher;
use twox_hash::XxHash64;

use crate::clipboard::db::db;
use crate::clipboard::item::{
    convert_type, HistoryCursor, Item, ItemTag, ItemType, LinkContent, Page,
};
use crate::preview_behavior::PreviewMode;
pub(crate) use crate::preview_http::{is_previewable_domain_link, preview_http_client};
use crate::preview_http::{
    response_content_length, PreviewHttpClient, PreviewHttpError, PreviewRequestBudget,
    MAX_PREVIEW_CONTENT_LENGTH_BYTES, MAX_PREVIEW_HTML_BYTES,
};
use crate::{app_runtime_dir, history_storage_dir, history_store, search::engine};

pub(crate) mod native_removal;

pub mod color;
pub(crate) mod db;
pub(crate) mod editor;
mod excel;
mod rich_equivalence;

#[cfg(any(test, target_os = "macos"))]
fn select_file_paths(
    modern: Vec<Option<String>>,
    legacy: Vec<String>,
) -> Result<Vec<String>, String> {
    // A failed file declaration occupies one slot. Non-file items never enter this list.
    if legacy.len() > modern.len() || modern.iter().any(Option::is_none) {
        let mut remaining = legacy.iter();
        for path in modern {
            let found = match path {
                Some(path) => remaining.any(|candidate| candidate == &path),
                None => remaining.next().is_some(),
            };
            if !found {
                return Err("Incomplete or conflicting pasteboard file list".into());
            }
        }
        return Ok(legacy);
    }
    let paths: Vec<_> = modern.into_iter().flatten().collect();
    let mut remaining = paths.iter();
    if !legacy
        .iter()
        .all(|path| remaining.any(|candidate| candidate == path))
    {
        return Err("Conflicting pasteboard file list".into());
    }
    Ok(paths)
}

#[cfg(test)]
#[test]
fn mac_file_selection_preserves_complete_order() {
    let a = "/a/x %#".to_owned();
    let b = "/b/x %#".to_owned();
    let all = vec![a.clone(), b.clone(), a.clone()];
    for modern in [
        vec![Some(a.clone())],
        vec![Some(a.clone()), None, Some(a.clone())],
        vec![],
    ] {
        assert_eq!(select_file_paths(modern, all.clone()).unwrap(), all);
    }
    assert_eq!(
        select_file_paths(all.clone().into_iter().map(Some).collect(), vec![a.clone()]).unwrap(),
        all
    );
    assert!(select_file_paths(vec![Some(a.clone()), None], vec![b.clone(), a.clone()]).is_err());
    assert!(select_file_paths(vec![Some(a.clone()), None], vec![]).is_err());
    assert!(select_file_paths(
        vec![Some(a.clone()), Some(b.clone())],
        vec![b.clone(), a.clone()]
    )
    .is_err());
    assert_eq!(
        select_file_paths(vec![Some(a.clone()), None], vec![a.clone(), b.clone()]).unwrap(),
        vec![a, b]
    );
}

pub(crate) mod item;
mod link_preview;
pub(crate) use link_preview::*;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(any(test, target_os = "macos"))]
pub(crate) mod macos_app_source;
mod search_page;
pub(crate) mod source_metadata;
use source_metadata::SourceMetadata;
#[cfg(target_os = "windows")]
pub mod windows;
#[cfg(any(test, target_os = "windows"))]
pub(crate) mod windows_app_source;

#[derive(serde::Serialize, Debug, Clone)]
pub struct CleanupEstimate {
    pub bytes: u64,
    pub items: usize,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct AppSourceOption {
    pub source: String,
    pub icon_path: String,
}

#[derive(Serialize, Clone)]
pub struct LinkPreviewUpdate {
    pub url: String,
    pub title: String,
    pub image_path: String,
    pub image_kind: String,
}

struct CleanupCandidate {
    id: i64,
    hash: String,
    item_type: String,
    content: String,
    source: String,
}

const RICH_META_PREFIX: &str = "vpaste-rich:";

#[derive(Serialize, Deserialize, Debug, Default, Clone)]
pub struct RichClipboardMeta {
    pub version: u8,
    pub html_path: String,
    pub rtf_path: String,
    pub png_path: String,
}

#[derive(Deserialize, Debug, Default)]
struct SearchFilter {
    mode: Option<String>,
    item_type: Option<String>,
    app_source: Option<String>,
    app_sources: Option<Vec<String>>,
    favorite: Option<bool>,
    tag_name: Option<String>,
    tag_names: Option<Vec<String>>,
    record_tag_ids: Option<Vec<i64>>,
    relative_amount: Option<u64>,
    relative_unit: Option<String>,
}

lazy_static! {
    static ref APP_ICON_COLOR_CACHE: Mutex<HashMap<String, String>> = Mutex::new(HashMap::new());
    static ref LINK_PREVIEW_ATTEMPT_CACHE: Mutex<HashMap<String, LinkPreviewAttemptState>> =
        Mutex::new(HashMap::new());
    static ref RICH_HTML_CACHE: Mutex<HashMap<String, RichHtmlCacheEntry>> =
        Mutex::new(HashMap::new());
}

#[derive(Clone, Copy)]
struct LinkPreviewAttemptState {
    at: Instant,
    failed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RichHtmlFileStamp {
    len: u64,
    modified_nanos: u128,
}

struct RichHtmlCacheEntry {
    stamp: RichHtmlFileStamp,
    html: String,
}

const LINK_PREVIEW_SUCCESS_COOLDOWN_SECS: u64 = 12 * 60 * 60;
const LINK_PREVIEW_FAILURE_COOLDOWN_SECS: u64 = 72 * 60 * 60;
const LINK_PREVIEW_CACHE_RETENTION_SECS: u64 = 96 * 60 * 60;
const LINK_PREVIEW_HISTORY_WINDOW_MILLIS: u64 = 7 * 24 * 60 * 60 * 1000;
const LINK_PREVIEW_IMAGE_MAX_BYTES: u64 = 5 * 1024 * 1024;
const LINK_PREVIEW_CONCURRENCY: usize = 4;
const LINK_PREVIEW_TOTAL_BUDGET: Duration = Duration::from_secs(16);
const LINK_FALLBACK_ICON_PATHS: [&str; 5] = [
    "/favicon.ico",
    "/favicon.png",
    "/favicon.svg",
    "/apple-touch-icon.png",
    "/apple-touch-icon-precomposed.png",
];
const SEARCH_RESULT_DB_CHUNK_SIZE: usize = 400;
const RICH_HTML_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;
const CARD_TEXT_PREVIEW_CHARS: usize = 1_800;
const LARGE_TEXT_THRESHOLD_BYTES: usize = 10_000;
const RICH_CARD_SOURCE_MAX_BYTES: u64 = 256 * 1024;
const RICH_CARD_HTML_MAX_BYTES: usize = 256 * 1024;
const RICH_READER_HTML_MAX_BYTES: u64 = crate::clipboard_budget::MIB as u64;
const RICH_CARD_INLINE_IMAGE_MAX_BYTES: u64 = 1024 * 1024;
const RICH_CARD_INLINE_IMAGES_MAX_BYTES: u64 = 4 * RICH_CARD_INLINE_IMAGE_MAX_BYTES;
const MAX_EDITOR_CONTENT_BYTES: usize = crate::clipboard_budget::RICH_CAPTURE_BYTES;

pub fn try_get_by_hash(hash: &String) -> Option<Item> {
    let conn = match db::try_db() {
        Ok(conn) => conn,
        Err(err) => {
            error!("打开历史数据库失败（try_get_by_hash）: {err}");
            return None;
        }
    };
    let stored: rusqlite::Result<StoredItem> = conn.query_row(
        "select * from clipboard where hash = ?1",
        [hash],
        read_stored_item,
    );
    stored.ok().map(materialize_item)
}

fn try_count_by_hash(hash: &str) -> rusqlite::Result<i64> {
    db::try_db()?.query_row(
        "select count(*) from clipboard where hash = ?1",
        [hash],
        |row| row.get(0),
    )
}

pub fn count_by_hash(hash: &String) -> i64 {
    match try_count_by_hash(hash) {
        Ok(count) => count,
        Err(err) => {
            error!("查询剪贴板哈希记录数失败: {err}");
            0
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct StoredItem {
    pub(crate) id: usize,
    pub(crate) item_type: String,
    pub(crate) hash: String,
    pub(crate) content: String,
    pub(crate) preview_content: String,
    pub(crate) source: String,
    pub(crate) app_source: String,
    pub(crate) app_icon_path: String,
    pub(crate) source_metadata: SourceMetadata,
    pub(crate) title_color: String,
    pub(crate) time: u64,
    pub(crate) search_index: u8,
    pub(crate) label: u64,
    pub(crate) pinned: bool,
    pub(crate) pinned_at: u64,
}

impl StoredItem {
    pub(crate) fn sort_cursor(&self) -> HistoryCursor {
        HistoryCursor {
            pinned: self.pinned,
            pinned_at: if self.pinned { self.pinned_at } else { 0 },
            time: self.time,
            id: self.id as u64,
        }
    }
}

fn compare_stored_desc(a: &StoredItem, b: &StoredItem) -> std::cmp::Ordering {
    b.pinned
        .cmp(&a.pinned)
        .then_with(|| {
            let b_pin = if b.pinned { b.pinned_at } else { 0 };
            let a_pin = if a.pinned { a.pinned_at } else { 0 };
            b_pin.cmp(&a_pin)
        })
        .then_with(|| b.time.cmp(&a.time))
        .then_with(|| b.id.cmp(&a.id))
}

pub(crate) fn read_stored_item(row: &Row) -> Result<StoredItem, Error> {
    let pinned = row.get::<_, i64>("pinned").unwrap_or(0) != 0;
    let pinned_at = if pinned {
        row.get::<_, u64>("pinned_at").unwrap_or(0)
    } else {
        0
    };
    Ok(StoredItem {
        id: row.get("id")?,
        item_type: row.get("item_type")?,
        hash: row.get("hash")?,
        content: row.get::<_, Option<String>>("content")?.unwrap_or_default(),
        preview_content: row
            .get::<_, Option<String>>("preview_content")?
            .unwrap_or_default(),
        source: row.get::<_, Option<String>>("source")?.unwrap_or_default(),
        app_source: row.get("app_source").unwrap_or_default(),
        app_icon_path: row.get("app_icon_path").unwrap_or_default(),
        source_metadata: SourceMetadata::from_row(row),
        title_color: row.get("title_color")?,
        time: row.get("time")?,
        search_index: row.get("search_index")?,
        label: row.get("label")?,
        pinned,
        pinned_at,
    })
}

pub(crate) fn materialize_item(stored: StoredItem) -> Item {
    let tags = tags_for_clipboard_id(stored.id as i64).unwrap_or_default();
    materialize_item_with_tags(stored, tags)
}

fn materialize_items(stored_items: Vec<StoredItem>) -> Vec<Item> {
    let ids = stored_items
        .iter()
        .map(|stored| stored.id)
        .collect::<Vec<_>>();
    let mut tags_by_clipboard_id = tags_for_clipboard_ids(&ids).unwrap_or_default();
    stored_items
        .into_iter()
        .map(|stored| {
            let tags = tags_by_clipboard_id.remove(&stored.id).unwrap_or_default();
            materialize_item_with_tags(stored, tags)
        })
        .collect()
}

fn materialize_item_with_tags(stored: StoredItem, tags: Vec<ItemTag>) -> Item {
    let rich_html = rich_meta_from_source(&stored.source)
        .and_then(|meta| read_rich_html_fragment(&meta.html_path))
        .unwrap_or_default();
    materialize_item_with_rich(stored, tags, rich_html)
}

fn materialize_item_with_rich(stored: StoredItem, tags: Vec<ItemTag>, rich_html: String) -> Item {
    let id = stored.id;
    let hash = stored.hash;
    let mut item_type = ItemType::from_str(stored.item_type.as_str()).unwrap();
    let mut content = stored.content.clone();
    let mut preview_content = stored.preview_content.clone();
    let source = stored.source.clone();
    let rich_source = is_rich_meta_source(&source);
    if rich_source && item_type == ItemType::Text && content.len() > LARGE_TEXT_THRESHOLD_BYTES {
        content = preview_content.clone();
    }
    match &item_type {
        ItemType::Image => {
            let stored_preview = native_path_string(&data_dir().join(&hash));
            if !PathBuf::from(&stored_preview).exists() && PathBuf::from(&content).exists() {
                item_type = ItemType::File;
                content = serde_json::to_string(&vec![content]).unwrap_or_default();
                preview_content = content.clone();
            } else {
                preview_content = stored_preview;
            }
        }
        ItemType::TextFile => {
            content = native_path_string(Path::new(&content));
        }
        ItemType::Text | ItemType::Link => {
            preview_content = content.clone();
        }
        ItemType::File => {
            preview_content = content.clone();
        }
        _ => {}
    }
    let app_icon_path = resolve_app_icon_path(&stored.app_source, stored.app_icon_path);
    let title_color = app_icon_dominant_color(&app_icon_path).unwrap_or(stored.title_color);

    Item {
        id,
        content,
        preview_content,
        text_content: if is_rich_meta_source(&source) {
            String::new()
        } else {
            source
        },
        rich_html,
        app_source: stored.app_source,
        source_metadata: stored.source_metadata,
        app_icon_path,
        title_color,
        item_type,
        hash,
        time: stored.time,
        search_index: stored.search_index,
        label: stored.label,
        pinned: stored.pinned,
        pinned_at: if stored.pinned { stored.pinned_at } else { 0 },
        tags,
    }
}

fn is_displayable_history_item(item: &Item) -> bool {
    item.item_type != ItemType::Text
        || !is_semantically_blank_text(&item.content)
        || rich_html_has_renderable_image(&item.rich_html)
}

fn rich_html_has_renderable_image(html: &str) -> bool {
    let html = html.to_ascii_lowercase();
    html.contains("data:image/")
        || html.contains("src=\"http://")
        || html.contains("src=\"https://")
        || html.contains("src='http://")
        || html.contains("src='https://")
}

fn tags_for_clipboard_id(clipboard_id: i64) -> Result<Vec<ItemTag>, Error> {
    let conn = db();
    let mut statement = conn.prepare(
        "select t.id, t.name
         from tags t
         join clipboard_tags ct on ct.tag_id = t.id
         where ct.clipboard_id = ?1
         order by lower(t.name), t.id",
    )?;
    let tags = statement
        .query_map([clipboard_id], |row| {
            Ok(ItemTag {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        })?
        .collect();
    tags
}

fn tags_for_clipboard_ids(clipboard_ids: &[usize]) -> Result<HashMap<usize, Vec<ItemTag>>, Error> {
    if clipboard_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = format!(
        "select ct.clipboard_id, t.id, t.name
         from tags t
         join clipboard_tags ct on ct.tag_id = t.id
         where ct.clipboard_id in ({})
         order by ct.clipboard_id, lower(t.name), t.id",
        vec!["?"; clipboard_ids.len()].join(", ")
    );
    let params = clipboard_ids
        .iter()
        .map(|id| Value::Integer(*id as i64))
        .collect::<Vec<_>>();
    let conn = db();
    let mut statement = conn.prepare(&sql)?;
    let rows = statement.query_map(params_from_iter(params), |row| {
        Ok((
            row.get::<_, usize>(0)?,
            ItemTag {
                id: row.get(1)?,
                name: row.get(2)?,
            },
        ))
    })?;
    let mut tags_by_clipboard_id = HashMap::new();
    for row in rows {
        let (clipboard_id, tag) = row?;
        tags_by_clipboard_id
            .entry(clipboard_id)
            .or_insert_with(Vec::new)
            .push(tag);
    }
    Ok(tags_by_clipboard_id)
}

fn normalize_tag_name(name: &str) -> String {
    name.trim().chars().take(32).collect::<String>()
}

fn tag_names_from_filter(filter: &SearchFilter) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(tag_names) = filter.tag_names.as_ref() {
        names.extend(tag_names.iter().map(|name| normalize_tag_name(name)));
    }
    if let Some(tag_name) = filter.tag_name.as_ref() {
        names.push(normalize_tag_name(tag_name));
    }
    names
        .into_iter()
        .filter(|name| !name.is_empty())
        .fold(Vec::new(), |mut acc, name| {
            if !acc
                .iter()
                .any(|value: &String| value.eq_ignore_ascii_case(&name))
            {
                acc.push(name);
            }
            acc
        })
}

fn is_vpaste_source(app_source: &str) -> bool {
    app_source.to_ascii_lowercase().contains("vpaste")
}

fn bundled_app_source_icon(app_source: &str) -> Option<(&'static str, &'static [u8])> {
    let source = app_source.trim().to_ascii_lowercase();
    if source.contains("vpaste") {
        return Some((
            "vpaste-source-icon-v5.png",
            include_bytes!("../../icons/source/vpaste-app-icon-1024.png"),
        ));
    }
    let icon = match source.as_str() {
        "google chrome" | "chrome" => (
            "chrome.png",
            include_bytes!("../../icons/source/app-sources/chrome.png").as_slice(),
        ),
        "microsoft edge" | "edge" | "msedge" => (
            "edge.png",
            include_bytes!("../../icons/source/app-sources/edge.png").as_slice(),
        ),
        "microsoft word" | "word" | "winword" => (
            "word.png",
            include_bytes!("../../icons/source/app-sources/word.png").as_slice(),
        ),
        "microsoft excel" | "excel" => (
            "excel.png",
            include_bytes!("../../icons/source/app-sources/excel.png").as_slice(),
        ),
        "microsoft onenote" | "onenote" => (
            "onenote.png",
            include_bytes!("../../icons/source/app-sources/onenote.png").as_slice(),
        ),
        "figma" => (
            "figma.png",
            include_bytes!("../../icons/source/app-sources/figma.png").as_slice(),
        ),
        "notepad3" => (
            "notepad3.png",
            include_bytes!("../../icons/source/app-sources/notepad3.png").as_slice(),
        ),
        "pixpin" => (
            "pixpin.png",
            include_bytes!("../../icons/source/app-sources/pixpin.png").as_slice(),
        ),
        "obs studio" | "obs" | "obs64" => (
            "obs.png",
            include_bytes!("../../icons/source/app-sources/obs.png").as_slice(),
        ),
        "tabby" => (
            "tabby.png",
            include_bytes!("../../icons/source/app-sources/tabby.png").as_slice(),
        ),
        "qq" => (
            "qq.png",
            include_bytes!("../../icons/source/app-sources/qq.png").as_slice(),
        ),
        "wechat" | "weixin" | "wechatappex" => (
            "wechat.png",
            include_bytes!("../../icons/source/app-sources/wechat.png").as_slice(),
        ),
        "file explorer" | "explorer" => (
            "file-explorer.png",
            include_bytes!("../../icons/source/app-sources/file-explorer.png").as_slice(),
        ),
        _ => return None,
    };
    Some(icon)
}

fn bundled_app_source_icon_path(app_source: &str) -> Option<String> {
    let (file_name, bytes) = bundled_app_source_icon(app_source)?;
    let cache_dir = PathBuf::from(app_runtime_dir(&["app_icons"]));
    fs::create_dir_all(&cache_dir).ok()?;
    let icon_path = cache_dir.join(format!("bundled-{}", file_name));
    if !icon_path.exists() {
        fs::write(&icon_path, bytes).ok()?;
    }
    Some(icon_path.to_string_lossy().to_string())
}

fn resolve_app_icon_path(app_source: &str, stored_icon_path: String) -> String {
    if is_vpaste_source(app_source) {
        return vpaste_source_icon_path()
            .unwrap_or_else(|| prefer_jumbo_app_icon(stored_icon_path));
    }
    let stored_icon_path = prefer_jumbo_app_icon(stored_icon_path);
    let icon = if !stored_icon_path.is_empty() && Path::new(&stored_icon_path).is_file() {
        stored_icon_path
    } else {
        bundled_app_source_icon_path(app_source).unwrap_or(stored_icon_path)
    };
    #[cfg(target_os = "windows")]
    {
        windows::source_icons::for_history(app_source, icon)
    }
    #[cfg(not(target_os = "windows"))]
    {
        icon
    }
}

fn app_icon_dominant_color(icon_path: &str) -> Option<String> {
    if icon_path.is_empty() {
        return None;
    }

    if let Some(color) = APP_ICON_COLOR_CACHE.lock().ok()?.get(icon_path).cloned() {
        return if color.is_empty() { None } else { Some(color) };
    }

    let color = calculate_dominant_color(icon_path).unwrap_or_default();
    if let Ok(mut cache) = APP_ICON_COLOR_CACHE.lock() {
        cache.insert(icon_path.to_string(), color.clone());
    }
    if color.is_empty() {
        None
    } else {
        Some(color)
    }
}

fn calculate_dominant_color(icon_path: &str) -> Option<String> {
    const MIN_COLOR_SHARE: f64 = 0.05;
    const MIN_SATURATION: f64 = 0.16;
    const CLOSE_AREA_RATIO: f64 = 0.9;

    let image = image::open(icon_path).ok()?.to_rgba8();
    let mut buckets: HashMap<(u8, u8, u8), (f64, f64, f64, f64, f64)> = HashMap::new();
    let mut visible_weight = 0.0;
    let mut color_weight = 0.0;

    for pixel in image.pixels() {
        let [red, green, blue, alpha] = pixel.0;
        if alpha < 40 {
            continue;
        }
        let alpha_weight = alpha as f64 / 255.0;
        visible_weight += alpha_weight;
        if red > 245 && green > 245 && blue > 245 {
            continue;
        }
        if red < 18 && green < 18 && blue < 18 {
            continue;
        }

        let max = red.max(green).max(blue) as f64;
        let min = red.min(green).min(blue) as f64;
        let saturation = if max <= 0.0 { 0.0 } else { (max - min) / max };
        if saturation < MIN_SATURATION {
            continue;
        }

        color_weight += alpha_weight;
        let key = (red / 24, green / 24, blue / 24);
        let bucket = buckets.entry(key).or_insert((0.0, 0.0, 0.0, 0.0, 0.0));
        bucket.0 += red as f64 * alpha_weight;
        bucket.1 += green as f64 * alpha_weight;
        bucket.2 += blue as f64 * alpha_weight;
        bucket.3 += alpha_weight;
        bucket.4 += saturation * alpha_weight;
    }

    if visible_weight <= 0.0 || color_weight / visible_weight < MIN_COLOR_SHARE {
        return None;
    }

    let mut candidates: Vec<_> = buckets
        .into_iter()
        .filter(|(_, bucket)| bucket.3 > 0.0)
        .collect();
    candidates.sort_by(|(left_key, left), (right_key, right)| {
        let left_saturation = left.4 / left.3;
        let right_saturation = right.4 / right.3;
        right
            .3
            .total_cmp(&left.3)
            .then_with(|| right_saturation.total_cmp(&left_saturation))
            .then_with(|| left_key.cmp(right_key))
    });

    let (_, primary) = candidates.first()?;
    let selected = candidates
        .get(1)
        .map(|(_, bucket)| bucket)
        .filter(|secondary| {
            secondary.3 >= primary.3 * CLOSE_AREA_RATIO
                && secondary.4 / secondary.3 > primary.4 / primary.3
        })
        .unwrap_or(primary);
    let (red, green, blue, population, _) = *selected;

    Some(format!(
        "rgb({}, {}, {})",
        (red / population).round() as u8,
        (green / population).round() as u8,
        (blue / population).round() as u8
    ))
}

pub fn vpaste_source_icon_path() -> Option<String> {
    bundled_app_source_icon_path("vPaste")
}

fn prefer_jumbo_app_icon(icon_path: String) -> String {
    if icon_path.is_empty() {
        return icon_path;
    }

    let path = PathBuf::from(&icon_path);
    if path.exists() && icon_path.contains("-jumbo.") {
        return icon_path;
    }

    let mut candidates = Vec::new();
    if icon_path.contains("-jumbo.") {
        candidates.push(icon_path.replace("-jumbo.", "-large."));
        candidates.push(icon_path.replace("-jumbo.", "."));
    } else if icon_path.contains("-large.") {
        candidates.push(icon_path.replace("-large.", "-jumbo."));
        candidates.push(icon_path.clone());
        candidates.push(icon_path.replace("-large.", "."));
    } else {
        candidates.push(icon_path.replace(".png", "-jumbo.png"));
        candidates.push(icon_path.replace(".png", "-large.png"));
        candidates.push(icon_path.clone());
    }

    for candidate in candidates {
        if PathBuf::from(&candidate).exists() {
            return candidate;
        }
    }

    String::new()
}

#[test]
fn missing_app_icon_path_is_not_exposed() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("missing-macos.png");

    #[cfg(target_os = "windows")]
    {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let resolved = resolve_app_icon_path("Missing App", missing.to_string_lossy().to_string());
        assert_eq!(
            Path::new(&resolved).file_name().unwrap(),
            "neutral-source-v1.png"
        );
        assert!(Path::new(&resolved).is_file());
    }
    #[cfg(not(target_os = "windows"))]
    assert_eq!(
        resolve_app_icon_path("Missing App", missing.to_string_lossy().to_string()),
        ""
    );
}

#[test]
pub fn test_type() {
    let files: serde_json::Result<Vec<String>> =
        serde_json::from_str("[\"/Users/example/Downloads/image.jpg\"]");
    let files = files.unwrap();
    if files.len() == 1 {
        let mime_type = infer::get_from_path(files[0].as_str());
        if mime_type.is_ok() {
            let mime_type = mime_type.unwrap();
            if mime_type.is_some() && mime_type.unwrap().matcher_type() == infer::MatcherType::Image
            {
                println!("is image");
            }
        }
    }
}
pub fn search(
    keywords: &str,
    last_id: u64,
    last_time: u64,
    limit: usize,
    label: &str,
) -> Result<Page<Item>, String> {
    search_with_cancellation(keywords, last_id, last_time, limit, label, || true)?
        .ok_or_else(|| "search was unexpectedly cancelled".to_string())
}

pub fn search_with_cancellation(
    keywords: &str,
    last_id: u64,
    last_time: u64,
    limit: usize,
    label: &str,
    is_current: impl Fn() -> bool,
) -> Result<Option<Page<Item>>, String> {
    search_with_cursor_and_cancellation(
        keywords,
        HistoryCursor {
            pinned: false,
            pinned_at: 0,
            time: last_time,
            id: last_id,
        },
        limit,
        label,
        is_current,
    )
}

pub(crate) fn search_with_cursor_and_cancellation(
    keywords: &str,
    cursor: HistoryCursor,
    limit: usize,
    label: &str,
    is_current: impl Fn() -> bool,
) -> Result<Option<Page<Item>>, String> {
    search_page::collect(cursor, limit, &is_current, |current_cursor, remaining| {
        search_batch_with_cancellation(keywords, current_cursor, remaining, label, &is_current)
    })
}

fn search_batch_with_cancellation(
    keywords: &str,
    cursor: HistoryCursor,
    limit: usize,
    label: &str,
    is_current: impl Fn() -> bool,
) -> Result<Option<Page<Item>>, String> {
    let Some(page) =
        search_stored_batch_with_cancellation(keywords, cursor, limit, label, &is_current)?
    else {
        return Ok(None);
    };
    let mut list = materialize_items(page.list);
    list.retain(is_displayable_history_item);
    Ok(Some(Page {
        list,
        consumed: page.consumed,
        has_more: page.has_more,
        next_id: page.next_id,
        next_time: page.next_time,
        next_pinned: page.next_pinned,
        next_pinned_at: page.next_pinned_at,
    }))
}

pub(crate) fn history_ref_page(
    keywords: &str,
    cursor: HistoryCursor,
    limit: usize,
    label: &str,
    is_current: impl Fn() -> bool,
) -> Result<Option<Page<crate::history_views::HistoryRef>>, String> {
    collect_history_refs(
        cursor,
        limit,
        true,
        is_current,
        |current_cursor, limit, current| {
            search_stored_batch_with_cancellation(keywords, current_cursor, limit, label, current)
        },
    )
}

// WinUI 列表摘要不消费 app_icon_path 与 title_color（均在可视区 card 详情按需下发），
// 提供轻量投影跳过整页 36 次来源图标磁盘检查与主色计算。
#[cfg_attr(not(feature = "winui"), allow(dead_code))]
pub(crate) fn history_ref_page_for_winui(
    keywords: &str,
    cursor: HistoryCursor,
    limit: usize,
    label: &str,
    is_current: impl Fn() -> bool,
) -> Result<Option<Page<crate::history_views::HistoryRef>>, String> {
    collect_history_refs(
        cursor,
        limit,
        false,
        is_current,
        |current_cursor, limit, current| {
            search_stored_batch_with_cancellation(keywords, current_cursor, limit, label, current)
        },
    )
}

#[cfg(any(test, target_os = "macos"))]
pub(crate) fn native_history_ref_page(
    keywords: &str,
    cursor: HistoryCursor,
    limit: usize,
    label: &str,
    is_current: impl Fn() -> bool,
) -> Result<Option<Page<crate::history_views::HistoryRef>>, String> {
    collect_history_refs(
        cursor,
        limit,
        true,
        is_current,
        |current_cursor, limit, current| {
            native_search_stored_batch(keywords, current_cursor, limit, label, current)
        },
    )
}

fn collect_history_refs(
    cursor: HistoryCursor,
    limit: usize,
    include_source_artwork: bool,
    is_current: impl Fn() -> bool,
    fetch: impl Fn(HistoryCursor, usize, &dyn Fn() -> bool) -> Result<Option<Page<StoredItem>>, String>,
) -> Result<Option<Page<crate::history_views::HistoryRef>>, String> {
    search_page::collect(cursor, limit, &is_current, |current_cursor, remaining| {
        let Some(page) = fetch(current_cursor, remaining, &is_current)? else {
            return Ok(None);
        };
        let mut visible_stored = Vec::with_capacity(page.list.len());
        for stored in page.list {
            if !is_current() {
                return Ok(None);
            }
            if !history_text_visible(&stored.item_type, &stored.content, &stored.source) {
                continue;
            }
            visible_stored.push(stored);
        }
        // 批量查询当前页全部记录的标签，消除逐条 36×N+1 SQLite 往返。
        let ids = visible_stored
            .iter()
            .map(|stored| stored.id)
            .collect::<Vec<_>>();
        let mut tags_by_clipboard_id = tags_for_clipboard_ids(&ids).unwrap_or_default();
        let mut list = Vec::with_capacity(visible_stored.len());
        for stored in visible_stored {
            if !is_current() {
                return Ok(None);
            }
            let mut item_type =
                ItemType::from_str(&stored.item_type).map_err(|err| err.to_string())?;
            if item_type == ItemType::Image
                && !data_dir().join(&stored.hash).exists()
                && Path::new(&stored.content).exists()
            {
                item_type = ItemType::File;
            }
            let tags = tags_by_clipboard_id.remove(&stored.id).unwrap_or_default();
            let (app_icon_path, title_color) = if include_source_artwork {
                let icon_path = resolve_app_icon_path(&stored.app_source, stored.app_icon_path);
                let color = app_icon_dominant_color(&icon_path).unwrap_or(stored.title_color);
                (icon_path, color)
            } else {
                (stored.app_icon_path, stored.title_color)
            };
            let is_rich_text = rich_meta_from_source(&stored.source).is_some();
            let link_resource = if item_type == ItemType::Link {
                let link = LinkContent::parse(&stored.content);
                let (media, kind) = (link.image_path, link.image_kind);
                if media.is_empty() && kind.is_empty() {
                    String::new()
                } else {
                    format!("{media}:{kind}")
                }
            } else {
                String::new()
            };
            let preview_text =
                history_preview_text(&item_type, &stored.content, &stored.preview_content);
            list.push(crate::history_views::HistoryRef {
                id: stored.id,
                hash: stored.hash,
                item_type,
                time: stored.time,
                label: stored.label,
                pinned: stored.pinned,
                pinned_at: if stored.pinned { stored.pinned_at } else { 0 },
                tags,
                app_source: stored.app_source,
                source_metadata: stored.source_metadata,
                app_icon_path,
                title_color,
                preview_text,
                is_rich_text,
                link_resource,
                has_ocr_text: false,
            });
        }
        let ocr_completed = crate::image_ocr::completed_hashes(
            list.iter()
                .filter(|item| item.item_type == ItemType::Image)
                .map(|item| item.hash.as_str()),
        );
        if !ocr_completed.is_empty() {
            for item in &mut list {
                if item.item_type == ItemType::Image && ocr_completed.contains(&item.hash) {
                    item.has_ocr_text = true;
                }
            }
        }
        Ok(Some(Page {
            list,
            consumed: page.consumed,
            has_more: page.has_more,
            next_id: page.next_id,
            next_time: page.next_time,
            next_pinned: page.next_pinned,
            next_pinned_at: page.next_pinned_at,
        }))
    })
}

fn history_preview_text(item_type: &ItemType, content: &str, preview: &str) -> String {
    match item_type {
        ItemType::Text | ItemType::Color => preview.to_string(),
        ItemType::Link => LinkContent::parse(content).title_or_url().to_string(),
        ItemType::File => serde_json::from_str::<Vec<String>>(content)
            .ok()
            .and_then(|paths| paths.first().cloned())
            .and_then(|path| {
                Path::new(&path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "File".to_string()),
        ItemType::TextFile => Path::new(content)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Text file".to_string()),
        ItemType::Image => String::new(),
    }
}

fn history_text_visible(item_type: &str, content: &str, source: &str) -> bool {
    if item_type != "Text" || !is_semantically_blank_text(content) {
        return true;
    }
    rich_meta_from_source(source)
        .and_then(|meta| rich_render_from_path(&meta.html_path))
        .is_some_and(|rich| {
            rich.html.contains("vpaste-rich-image:") || rich_html_has_renderable_image(&rich.html)
        })
}

// Locate a retained viewport by sort key. Only metadata crosses this cursor;
// bodies/images and the full result hash list are never accumulated in memory.
#[cfg(any(test, target_os = "macos"))]
pub(crate) fn history_ref_seek(
    query: &crate::history_views::HistoryQuery,
    anchor: &crate::history_views::HistoryAnchor,
    is_current: impl Fn() -> bool,
) -> Result<(usize, usize, HistoryCursor), String> {
    use std::collections::BTreeSet;
    let started = Instant::now();
    let filter = parse_search_filter(&query.label);
    let mut position = 0usize;
    let mut preceding = BTreeSet::new();
    let anchor_pinned = i64::from(anchor.pinned);
    let anchor_pinned_at = if anchor.pinned {
        anchor.pinned_at as i64
    } else {
        0
    };
    let mut visit = |hashes: Option<&[String]>| -> Result<(), String> {
        let mut clauses = vec!["(pinned, pinned_at, time, id) >= (?, ?, ?, ?)".to_string()];
        let mut params = vec![
            Value::Integer(anchor_pinned),
            Value::Integer(anchor_pinned_at),
            Value::Integer(anchor.time as i64),
            Value::Integer(anchor.id as i64),
        ];
        apply_filter_clauses(&filter, &mut clauses, &mut params);
        if let Some(hashes) = hashes {
            clauses.push(format!("hash in ({})", vec!["?"; hashes.len()].join(",")));
            params.extend(hashes.iter().cloned().map(Value::Text));
        }
        // Nonblank bodies stay inside SQLite. Only potentially invisible legacy
        // text needs Rust's rich-text visibility check.
        params.insert(0, Value::Text(" \t\n\r\u{000b}\u{000c}\u{0085}\u{00a0}\u{1680}\u{2000}\u{2001}\u{2002}\u{2003}\u{2004}\u{2005}\u{2006}\u{2007}\u{2008}\u{2009}\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{200b}\u{feff}".into()));
        let sql = format!("select id,time,hash,item_type,case when item_type='Text' and length(trim(coalesce(content, ''), ?))=0 then coalesce(content, '') else 'visible' end,coalesce(source, ''),coalesce(pinned, 0),coalesce(pinned_at, 0) from clipboard where {}", clauses.join(" and "));
        let conn = db();
        let mut statement = conn.prepare(&sql).map_err(|err| err.to_string())?;
        let mut rows = statement
            .query(params_from_iter(params))
            .map_err(|err| err.to_string())?;
        while let Some(row) = rows.next().map_err(|err| err.to_string())? {
            if !is_current() {
                return Err("history view expired".into());
            }
            let id: u64 = row.get(0).map_err(|err| err.to_string())?;
            let time: u64 = row.get(1).map_err(|err| err.to_string())?;
            let hash: String = row.get(2).map_err(|err| err.to_string())?;
            let kind: String = row.get(3).map_err(|err| err.to_string())?;
            let content: String = row.get(4).map_err(|err| err.to_string())?;
            let source: String = row.get(5).map_err(|err| err.to_string())?;
            let pinned = row.get::<_, i64>(6).map_err(|err| err.to_string())? != 0;
            let pinned_at = if pinned {
                row.get::<_, u64>(7).map_err(|err| err.to_string())?
            } else {
                0
            };
            if !history_text_visible(&kind, &content, &source)
                || (hash == anchor.hash
                    && pinned == anchor.pinned
                    && pinned_at == (if anchor.pinned { anchor.pinned_at } else { 0 })
                    && time == anchor.time
                    && id == anchor.id as u64)
            {
                continue;
            }
            position += 1;
            preceding.insert((u8::from(pinned), pinned_at, time, id));
            // Keep only the nearby page boundaries, including the overscan at an edge.
            if preceding.len() > 108 {
                preceding.pop_last();
            }
        }
        Ok(())
    };
    if query.keywords.trim().is_empty() {
        visit(None)?;
    } else {
        let Some(session) = search_index_session_with_cancellation(&query.keywords, &is_current)?
        else {
            return Err("history view expired".into());
        };
        session.visit_hashes(SEARCH_RESULT_DB_CHUNK_SIZE, &is_current, |hashes| {
            visit(Some(hashes))
        })?;
    }
    let first = (position.saturating_sub(2) / 36).saturating_sub(1);
    let start = first * 36;
    let cursor = if start == 0 {
        HistoryCursor::default()
    } else {
        let (pinned, pinned_at, time, id) = preceding
            .iter()
            .nth(position - start)
            .copied()
            .ok_or("Retained history anchor is unavailable")?;
        HistoryCursor {
            pinned: pinned != 0,
            pinned_at,
            time,
            id,
        }
    };
    log::debug!(
        "native history seek position={} metadata_ms={}",
        position,
        started.elapsed().as_millis()
    );
    Ok((position, first, cursor))
}

#[cfg(target_os = "macos")]
pub(crate) fn history_filter_deadline(
    label: &str,
    times: impl Iterator<Item = u64>,
) -> Option<u64> {
    let filter = parse_search_filter(label);
    let duration = filter
        .relative_amount?
        .checked_mul(relative_unit_millis(filter.relative_unit.as_deref()?)?)?;
    if duration == 0 {
        return None;
    }
    times
        .map(|time| time.saturating_add(duration).saturating_add(1))
        .min()
}

pub(crate) fn restore_meta(source: &str, plain: bool) -> Result<Option<RichClipboardMeta>, String> {
    if plain || !is_rich_meta_source(source) {
        return Ok(None);
    }
    let meta = rich_meta_from_source(source)
        .filter(|m| m.version == 1)
        .ok_or("Invalid rich clipboard metadata")?;
    Ok(Some(meta))
}

pub(crate) fn copy_meta(hash: Option<&str>) -> Result<Option<RichClipboardMeta>, String> {
    let Some(hash) = hash.filter(|hash| !hash.is_empty()) else {
        return Ok(None);
    };
    let source: Option<Option<String>> = db::try_db()
        .map_err(|err| err.to_string())?
        .query_row(
            "SELECT source FROM clipboard WHERE hash=?1",
            [hash],
            |row| row.get(0),
        )
        .optional()
        .map_err(|err| err.to_string())?;
    // 若历史记录已被后台清理删除则返回 Ok(None)，仅当行存在且元数据损坏时返回 Err。
    let Some(source) = source else {
        return Ok(None);
    };
    restore_meta(source.as_deref().unwrap_or_default(), false)
}

pub(crate) fn stored_history_item(hash: &str) -> Result<StoredItem, String> {
    db::try_db()
        .map_err(|e| e.to_string())?
        .query_row(
            "select * from clipboard where hash = ?1",
            [hash],
            read_stored_item,
        )
        .map_err(|err| err.to_string())
}

pub(crate) fn restore_item(
    stored: StoredItem,
    plain: bool,
) -> Result<(Item, Option<RichClipboardMeta>), String> {
    let meta = restore_meta(&stored.source, plain)?;
    let text = if stored.item_type == "TextFile"
        || (stored.item_type == "Text"
            && is_rich_meta_source(&stored.source)
            && stored.content.len() > LARGE_TEXT_THRESHOLD_BYTES)
    {
        Some(plain_text_from_stored_item(&stored)?)
    } else {
        None
    };
    let mut item = materialize_item_with_rich(stored, Vec::new(), String::new());
    if let Some(text) = text {
        item.content = text;
    }
    Ok((item, meta))
}

pub(crate) fn history_action_item(hash: &str) -> Result<Item, String> {
    Ok(materialize_item_with_rich(
        stored_history_item(hash)?,
        Vec::new(),
        String::new(),
    ))
}

pub(crate) fn history_preview_payload(
    hash: &str,
    mode: PreviewMode,
) -> Result<
    (
        Item,
        Option<crate::rich_card_assets::RichRenderPayload>,
        bool,
    ),
    String,
> {
    let stored = stored_history_item(hash)?;
    let meta = rich_meta_from_source(&stored.source);
    let render = meta.as_ref().and_then(|meta| match mode {
        PreviewMode::Hover => rich_render_from_path(&meta.html_path),
        PreviewMode::Manual | PreviewMode::Selection => {
            rich_render_with_limit(&meta.html_path, RICH_READER_HTML_MAX_BYTES)
        }
    });
    let has_rich_format =
        meta.is_some_and(|meta| !meta.html_path.is_empty() || !meta.rtf_path.is_empty());
    let item = materialize_item_with_rich(stored, Vec::new(), String::new());
    Ok((item, render, has_rich_format))
}

#[cfg(target_os = "macos")]
fn excel_range_card(
    stored: &StoredItem,
    render: &crate::rich_card_assets::RichRenderPayload,
) -> Option<crate::rich_card_assets::RichRenderPayload> {
    if !stored
        .source_metadata
        .bundle_id
        .eq_ignore_ascii_case("com.microsoft.Excel")
        || !render.resources.is_empty()
        || !render.html.contains("src=\"\"")
    {
        return None;
    }
    let meta = rich_meta_from_source(&stored.source)?;
    if meta.png_path.is_empty() || !is_path_inside_history_storage(Path::new(&meta.png_path)) {
        return None;
    }
    let url = reqwest::Url::from_file_path(&meta.png_path).ok()?;
    let mut images = crate::rich_card_assets::Images::new(&meta.html_path);
    let token = images.resolve(url.as_str())?;
    images.finish(format!(r#"<img src="{token}">"#))
}

pub(crate) fn history_card_payload(
    hash: &str,
    include_drag: bool,
) -> Result<crate::history_views::HistoryCardPayload, String> {
    let stored = stored_history_item(hash)?;
    let render = rich_meta_from_source(&stored.source)
        .and_then(|meta| rich_render_from_path(&meta.html_path));
    let drag_html = if include_drag {
        render
            .as_ref()
            .map(|render| render.drag_html())
            .unwrap_or_default()
    } else {
        String::new()
    };
    // Keep the original table for dragging and pasting, even when its card needs a fallback.
    #[cfg(target_os = "macos")]
    let render = render
        .as_ref()
        .and_then(|r| excel_range_card(&stored, r))
        .or(render);
    let tags = tags_for_clipboard_id(stored.id as i64).unwrap_or_default();
    let item = materialize_item_with_rich(stored, tags, drag_html);
    let mime_bytes = item.content.len() + item.text_content.len() + item.rich_html.len();
    Ok(crate::history_views::HistoryCardPayload {
        item,
        rich_render: render,
        mime_bytes,
    })
}

fn search_stored_batch_with_cancellation(
    keywords: &str,
    cursor: HistoryCursor,
    limit: usize,
    label: &str,
    is_current: impl Fn() -> bool,
) -> Result<Option<Page<StoredItem>>, String> {
    if !is_current() {
        return Ok(None);
    }
    let filter = parse_search_filter(label);
    let mut items = Vec::new();
    let next_cursor;
    let has_more;

    if keywords.trim().is_empty() {
        let (search_sql, params) = build_filter_query(&filter, cursor, limit);
        let stored_items = {
            let conn = db();
            let mut statement = conn.prepare(&search_sql).map_err(|err| err.to_string())?;
            let collected = statement
                .query_map(params_from_iter(params), read_stored_item)
                .map_err(|err| err.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|err| err.to_string())?;
            collected
        };
        next_cursor = stored_items.last().map(StoredItem::sort_cursor);
        has_more = stored_items.len() == limit;
        items.extend(stored_items);
    } else {
        if !is_current() {
            return Ok(None);
        }
        if !engine::is_ready() && !ensure_search_index_ready(&is_current)? {
            return Ok(None);
        }
        if !is_current() {
            return Ok(None);
        }
        let mut stored_items = Vec::new();
        let query_limit = limit.saturating_add(1);
        let mut candidate_offset = 0;
        let mut candidate_count = 0;
        let mut database_elapsed = Duration::ZERO;
        let session_started = Instant::now();
        let Some(search_session) = search_index_session_with_cancellation(keywords, &is_current)?
        else {
            return Ok(None);
        };
        let mut index_elapsed = session_started.elapsed();
        loop {
            if !is_current() {
                return Ok(None);
            }
            let index_started = Instant::now();
            let candidate_page =
                search_session.search_page(candidate_offset, SEARCH_RESULT_DB_CHUNK_SIZE)?;
            index_elapsed += index_started.elapsed();
            if candidate_page.hashes.is_empty() {
                break;
            }
            candidate_count += candidate_page.hashes.len();
            candidate_offset += candidate_page.hashes.len();
            let (search_sql, params) =
                build_indexed_filter_query(&filter, &candidate_page.hashes, cursor, query_limit);
            let database_started = Instant::now();
            let chunk_items = {
                let conn = db();
                let mut statement = conn.prepare(&search_sql).map_err(|err| err.to_string())?;
                let collected = statement
                    .query_map(params_from_iter(params), read_stored_item)
                    .map_err(|err| err.to_string())?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|err| err.to_string())?;
                collected
            };
            database_elapsed += database_started.elapsed();
            stored_items.extend(chunk_items);
            if stored_items.len() >= query_limit || !candidate_page.has_more {
                break;
            }
        }
        drop(search_session);
        stored_items.sort_by(compare_stored_desc);
        stored_items.dedup_by(|left, right| left.hash == right.hash);
        has_more = stored_items.len() > limit;
        stored_items.truncate(limit);
        next_cursor = stored_items.last().map(StoredItem::sort_cursor);
        let materialize_started = Instant::now();
        items.extend(stored_items);
        info!(
            "clipboard search stages candidates={} index_ms={} database_ms={} materialize_ms={} results={}",
            candidate_count,
            index_elapsed.as_millis(),
            database_elapsed.as_millis(),
            materialize_started.elapsed().as_millis(),
            items.len()
        );
    }

    let next_cursor = next_cursor.unwrap_or_default();
    Ok(Some(Page {
        list: items,
        consumed: 0,
        has_more,
        next_id: next_cursor.id,
        next_time: next_cursor.time,
        next_pinned: next_cursor.pinned,
        next_pinned_at: next_cursor.pinned_at,
    }))
}

#[cfg(any(test, target_os = "macos"))]
fn native_search_stored_batch(
    keywords: &str,
    cursor: HistoryCursor,
    limit: usize,
    label: &str,
    is_current: impl Fn() -> bool,
) -> Result<Option<Page<StoredItem>>, String> {
    if keywords.trim().is_empty() {
        return search_stored_batch_with_cancellation(keywords, cursor, limit, label, is_current);
    }
    if !is_current() {
        return Ok(None);
    }
    if !engine::is_ready() && !ensure_search_index_ready(&is_current)? {
        return Ok(None);
    }
    if !is_current() {
        return Ok(None);
    }
    let filter = parse_search_filter(label);
    let mut index_cursor = cursor.to_sort_key();
    let Some(session) = search_index_session_with_cancellation(keywords, &is_current)? else {
        return Ok(None);
    };
    let mut items = Vec::new();
    loop {
        if !is_current() {
            return Ok(None);
        }
        let (page, next) =
            session.search_after(index_cursor, SEARCH_RESULT_DB_CHUNK_SIZE, &is_current)?;
        if page.hashes.is_empty() {
            break;
        }
        let (sql, params) = build_indexed_filter_query(&filter, &page.hashes, cursor, limit + 1);
        let conn = db();
        let mut statement = conn.prepare(&sql).map_err(|err| err.to_string())?;
        let batch = statement
            .query_map(params_from_iter(params), read_stored_item)
            .map_err(|err| err.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())?;
        items.extend(batch);
        items.sort_by(compare_stored_desc);
        items.dedup_by(|a, b| a.hash == b.hash);
        items.truncate(limit + 1);
        if items.len() > limit || !page.has_more {
            break;
        }
        index_cursor = next;
    }
    let has_more = items.len() > limit;
    items.truncate(limit);
    let next = items.last().map(StoredItem::sort_cursor).unwrap_or(cursor);
    Ok(Some(Page {
        consumed: 0,
        list: items,
        has_more,
        next_id: next.id,
        next_time: next.time,
        next_pinned: next.pinned,
        next_pinned_at: next.pinned_at,
    }))
}

fn search_index_session_with_cancellation(
    keywords: &str,
    is_current: impl Fn() -> bool,
) -> Result<Option<engine::SearchSession>, String> {
    if !is_current() {
        return Ok(None);
    }
    let attempted_dir = engine::current_active_dir();
    match engine::start_search(keywords) {
        Ok(session) => Ok(Some(session)),
        Err(_) => {
            if !is_current() {
                return Ok(None);
            }
            // 仅当活跃世代仍与本次失败时一致才触发失效，防止并发场景误推翻其他线程刚建好的新世代。
            if let Some(dir) = attempted_dir.as_deref() {
                engine::invalidate_if_active_dir(dir);
            }
            if !ensure_search_index_ready(&is_current)? {
                return Ok(None);
            }
            if !is_current() {
                return Ok(None);
            }
            engine::start_search(keywords).map(Some)
        }
    }
}

pub(crate) fn stored_item_search_content(stored: &StoredItem) -> String {
    let image_text = if stored.item_type == ItemType::Image.to_string() {
        crate::image_ocr::cached_text(&stored.hash)
    } else {
        String::new()
    };
    let content = if stored.item_type == ItemType::TextFile.to_string() {
        history_store::read_file(&stored.content)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .unwrap_or_else(|| stored.content.clone())
    } else {
        stored.content.clone()
    };
    [
        content.as_str(),
        stored.preview_content.as_str(),
        stored.source.as_str(),
        stored.app_source.as_str(),
        image_text.as_str(),
    ]
    .join("\n")
}

fn load_rebuild_documents() -> Result<Vec<engine::RebuildDocument>, String> {
    let stored_items = {
        let conn = db::try_db().map_err(|err| err.to_string())?;
        let mut statement = conn
            .prepare("select * from clipboard order by id")
            .map_err(|err| err.to_string())?;
        let collected = statement
            .query_map([], read_stored_item)
            .map_err(|err| err.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())?;
        collected
    };
    Ok(stored_items
        .iter()
        .map(|stored| engine::RebuildDocument {
            id: stored.id as u64,
            time: stored.time,
            pinned: stored.pinned,
            pinned_at: if stored.pinned { stored.pinned_at } else { 0 },
            content: stored_item_search_content(stored),
            hash: stored.hash.clone(),
        })
        .collect())
}

/// 按需自愈重建：仅在索引未就绪且当前请求仍有效时重建，配合 engine Double-Checked Locking 消除并发重建风暴。
pub(crate) fn ensure_search_index_ready(is_current: impl Fn() -> bool) -> Result<bool, String> {
    match engine::ensure_rebuilt_if_needed(load_rebuild_documents, &is_current)? {
        engine::EnsureReadyOutcome::Cancelled => Ok(false),
        engine::EnsureReadyOutcome::AlreadyReady => Ok(is_current()),
        engine::EnsureReadyOutcome::Rebuilt => {
            engine::resume_pending_updates()?;
            Ok(is_current())
        }
    }
}

pub(crate) fn rebuild_search_index() -> Result<(), String> {
    let documents = load_rebuild_documents()?;
    engine::rebuild_entries(documents)?;
    engine::resume_pending_updates()
}

fn parse_search_filter(label: &str) -> SearchFilter {
    if label == "个人收藏" || label == "__favorite" {
        return SearchFilter {
            mode: Some("favorite".to_string()),
            favorite: Some(true),
            ..Default::default()
        };
    }
    if let Some(json) = label.strip_prefix("__filter:") {
        return serde_json::from_str(json).unwrap_or_default();
    }
    SearchFilter {
        mode: Some("all".to_string()),
        ..Default::default()
    }
}

fn relative_unit_millis(unit: &str) -> Option<u64> {
    match unit {
        "minute" | "minutes" => Some(60 * 1000),
        "hour" | "hours" => Some(60 * 60 * 1000),
        "day" | "days" => Some(24 * 60 * 60 * 1000),
        "week" | "weeks" => Some(7 * 24 * 60 * 60 * 1000),
        "month" | "months" => Some(30 * 24 * 60 * 60 * 1000),
        _ => None,
    }
}

fn build_filter_query(
    filter: &SearchFilter,
    cursor: HistoryCursor,
    limit: usize,
) -> (String, Vec<Value>) {
    let (pinned, pinned_at, time, id) = cursor.to_sql_bounds();
    // 使用四维行值比较 (pinned, pinned_at, time, id) < (?, ?, ?, ?) 直接命中置顶优先复合索引。
    let mut clauses = vec!["(pinned, pinned_at, time, id) < (?, ?, ?, ?)".to_string()];
    let mut params = vec![
        Value::Integer(pinned),
        Value::Integer(pinned_at),
        Value::Integer(time),
        Value::Integer(id),
    ];

    apply_filter_clauses(filter, &mut clauses, &mut params);
    params.push(Value::Integer(limit as i64));

    let sql = format!(
        "select * from clipboard where {} order by pinned desc, pinned_at desc, time desc, id desc limit ?",
        clauses.join(" and ")
    );
    (sql, params)
}

fn build_indexed_filter_query(
    filter: &SearchFilter,
    hashes: &[String],
    cursor: HistoryCursor,
    limit: usize,
) -> (String, Vec<Value>) {
    let (pinned, pinned_at, time, id) = cursor.to_sql_bounds();
    let mut clauses = vec![
        "(pinned, pinned_at, time, id) < (?, ?, ?, ?)".to_string(),
        format!("hash in ({})", vec!["?"; hashes.len()].join(", ")),
    ];
    let mut params = vec![
        Value::Integer(pinned),
        Value::Integer(pinned_at),
        Value::Integer(time),
        Value::Integer(id),
    ];
    params.extend(hashes.iter().cloned().map(Value::Text));
    apply_filter_clauses(filter, &mut clauses, &mut params);
    params.push(Value::Integer(limit as i64));
    (
        format!(
            "select * from clipboard where {} order by pinned desc, pinned_at desc, time desc, id desc limit ?",
            clauses.join(" and ")
        ),
        params,
    )
}

fn filter_app_sources(filter: &SearchFilter) -> Vec<String> {
    if let Some(app_sources) = filter.app_sources.as_ref() {
        let sources: Vec<String> = app_sources
            .iter()
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect();
        if !sources.is_empty() {
            return sources;
        }
    }

    filter
        .app_source
        .as_ref()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(|value| vec![value.to_string()])
        .unwrap_or_default()
}

fn item_types_for_filter(item_type: &str) -> (&str, Option<&str>) {
    match item_type {
        "Text" => ("Text", Some("TextFile")),
        _ => (item_type, None),
    }
}

fn apply_filter_clauses(filter: &SearchFilter, clauses: &mut Vec<String>, params: &mut Vec<Value>) {
    let mode = filter.mode.as_deref().unwrap_or("");
    if mode == "favorite" || filter.favorite == Some(true) {
        clauses.push("label = ?".to_string());
        params.push(Value::Integer(1));
    } else if filter.favorite == Some(false) {
        clauses.push("label <> ?".to_string());
        params.push(Value::Integer(1));
    }

    if let Some(item_type) = filter
        .item_type
        .as_ref()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        let (primary_type, compatible_type) = item_types_for_filter(item_type);
        if let Some(compatible_type) = compatible_type {
            clauses.push("item_type in (?, ?)".to_string());
            params.push(Value::Text(primary_type.to_string()));
            params.push(Value::Text(compatible_type.to_string()));
        } else {
            clauses.push("item_type = ?".to_string());
            params.push(Value::Text(primary_type.to_string()));
        }
    }

    let app_sources = filter_app_sources(filter);
    if app_sources.len() == 1 {
        clauses.push("app_source = ?".to_string());
        params.push(Value::Text(app_sources[0].clone()));
    } else if app_sources.len() > 1 {
        clauses.push(format!(
            "app_source in ({})",
            vec!["?"; app_sources.len()].join(", ")
        ));
        params.extend(app_sources.into_iter().map(Value::Text));
    }

    if let (Some(amount), Some(unit)) = (filter.relative_amount, filter.relative_unit.as_deref()) {
        if amount > 0 {
            if let Some(unit_ms) = relative_unit_millis(unit) {
                let cutoff = (Utc::now().timestamp_millis() as u64)
                    .saturating_sub(amount.saturating_mul(unit_ms));
                clauses.push("time >= ?".to_string());
                params.push(Value::Integer(cutoff as i64));
            }
        }
    }

    for tag_name in tag_names_from_filter(filter) {
        clauses.push(
            "exists (
                select 1
                from clipboard_tags ct
                join tags t on t.id = ct.tag_id
                where ct.clipboard_id = clipboard.id and t.name = ? collate nocase
            )"
            .to_string(),
        );
        params.push(Value::Text(tag_name));
    }

    if let Some(tag_ids) = filter.record_tag_ids.as_ref() {
        for tag_id in tag_ids.iter().copied().filter(|id| *id > 0) {
            clauses.push(
                "exists (
                    select 1
                    from clipboard_tags ct
                    where ct.clipboard_id = clipboard.id and ct.tag_id = ?
                )"
                .to_string(),
            );
            params.push(Value::Integer(tag_id));
        }
    }
}

pub fn set_favorite(hash: &str, favorite: bool) -> Result<usize, Error> {
    let _cleanup = crate::auto_cleanup::pause();
    crate::auto_cleanup::request();
    let label = if favorite { 1_u64 } else { 0_u64 };
    db().execute(
        "update clipboard set label = ?1 where hash = ?2",
        rusqlite::params![label, hash],
    )
}

/// 更新单条剪贴板记录的置顶状态，并同步刷新搜索索引排序字段。
pub fn set_pin(hash: &str, pinned: bool) -> Result<u64, String> {
    let _cleanup = crate::auto_cleanup::pause();
    crate::auto_cleanup::request();
    let pinned_flag = i64::from(pinned);
    let pinned_at = if pinned {
        current_timestamp_millis()
    } else {
        0
    };
    let affected = db()
        .execute(
            "update clipboard set pinned = ?1, pinned_at = ?2, search_index = 0 where hash = ?3",
            rusqlite::params![pinned_flag, pinned_at as i64, hash],
        )
        .map_err(|err| err.to_string())?;
    if affected == 0 {
        return Err(crate::language::translate_current(
            "Clipboard item does not exist",
        ));
    }
    engine::refresh_stored(hash);
    Ok(pinned_at)
}

pub fn list_tags() -> Result<Vec<ItemTag>, String> {
    let conn = db();
    let mut statement = conn
        .prepare("select id, name from tags order by lower(name), id")
        .map_err(|err| err.to_string())?;
    let tags = statement
        .query_map([], |row| {
            Ok(ItemTag {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        })
        .map_err(|err| err.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| err.to_string());
    tags
}

pub fn create_tag(name: &str) -> Result<ItemTag, String> {
    let name = normalize_tag_name(name);
    if name.is_empty() {
        return Err(crate::language::translate_current(
            "Tag name cannot be empty",
        ));
    }
    let now = current_timestamp_millis() as i64;
    let conn = db();
    conn.execute(
        "insert or ignore into tags(name, created_at, updated_at) values(?1, ?2, ?3)",
        rusqlite::params![name, now, now],
    )
    .map_err(|err| err.to_string())?;
    tag_by_name(&name)?.ok_or_else(|| crate::language::translate_current("Failed to create tag"))
}

pub fn rename_tag(id: i64, name: &str) -> Result<ItemTag, String> {
    let name = normalize_tag_name(name);
    if name.is_empty() {
        return Err(crate::language::translate_current(
            "Tag name cannot be empty",
        ));
    }
    let affected = db()
        .execute(
            "update tags set name = ?1, updated_at = ?2 where id = ?3",
            rusqlite::params![name, current_timestamp_millis() as i64, id],
        )
        .map_err(|err| err.to_string())?;
    if affected == 0 {
        return Err(crate::language::translate_current("Tag does not exist"));
    }
    tag_by_id(id)?.ok_or_else(|| crate::language::translate_current("Tag does not exist"))
}

pub fn delete_tag(id: i64) -> Result<usize, String> {
    let _cleanup = crate::auto_cleanup::pause();
    crate::auto_cleanup::request();
    let conn = db();
    conn.execute("delete from clipboard_tags where tag_id = ?1", [id])
        .map_err(|err| err.to_string())?;
    conn.execute("delete from tags where id = ?1", [id])
        .map_err(|err| err.to_string())
}

pub fn assign_tag(hash: &str, tag_id: i64) -> Result<(), String> {
    let _cleanup = crate::auto_cleanup::pause();
    let conn = db();
    if tag_by_id(tag_id)?.is_none() {
        return Err(crate::language::translate_current("Tag does not exist"));
    }
    let clipboard_id = clipboard_id_by_hash(hash)?
        .ok_or_else(|| crate::language::translate_current("Clipboard item does not exist"))?;
    let now = current_timestamp_millis() as i64;
    conn.execute(
        "insert or ignore into clipboard_tags(clipboard_id, tag_id, created_at) values(?1, ?2, ?3)",
        rusqlite::params![clipboard_id, tag_id, now],
    )
    .map_err(|err| err.to_string())?;
    Ok(())
}

pub fn remove_tag(hash: &str, tag_id: i64) -> Result<(), String> {
    let _cleanup = crate::auto_cleanup::pause();
    crate::auto_cleanup::request();
    let clipboard_id = clipboard_id_by_hash(hash)?
        .ok_or_else(|| crate::language::translate_current("Clipboard item does not exist"))?;
    db().execute(
        "delete from clipboard_tags where clipboard_id = ?1 and tag_id = ?2",
        rusqlite::params![clipboard_id, tag_id],
    )
    .map_err(|err| err.to_string())?;
    Ok(())
}

fn clipboard_id_by_hash(hash: &str) -> Result<Option<i64>, String> {
    db().query_row("select id from clipboard where hash = ?1", [hash], |row| {
        row.get(0)
    })
    .optional()
    .map_err(|err| err.to_string())
}

fn tag_by_id(id: i64) -> Result<Option<ItemTag>, String> {
    db().query_row("select id, name from tags where id = ?1", [id], |row| {
        Ok(ItemTag {
            id: row.get(0)?,
            name: row.get(1)?,
        })
    })
    .optional()
    .map_err(|err| err.to_string())
}

fn tag_by_name(name: &str) -> Result<Option<ItemTag>, String> {
    db().query_row(
        "select id, name from tags where name = ?1 collate nocase",
        [name],
        |row| {
            Ok(ItemTag {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        },
    )
    .optional()
    .map_err(|err| err.to_string())
}

pub fn recent_app_sources(days: u64) -> Result<Vec<String>, String> {
    let cutoff =
        Utc::now().timestamp_millis() as u64 - days.max(1).saturating_mul(24 * 60 * 60 * 1000);
    let conn = db();
    let mut statement = conn
        .prepare(
            "
                select app_source
                from clipboard
                where app_source <> '' and time >= ?1
                group by app_source
                order by max(time) desc
            ",
        )
        .map_err(|err| err.to_string())?;
    let rows = statement
        .query_map([cutoff as i64], |row| row.get::<_, String>(0))
        .map_err(|err| err.to_string())?;
    let mut sources = Vec::new();
    for row in rows {
        sources.push(row.map_err(|err| err.to_string())?);
    }
    Ok(sources)
}

pub fn recent_app_source_options(days: u64) -> Result<Vec<AppSourceOption>, String> {
    let cutoff =
        Utc::now().timestamp_millis() as u64 - days.max(1).saturating_mul(24 * 60 * 60 * 1000);
    let conn = db();
    let mut statement = conn
        .prepare(
            "
                select app_source,
                       coalesce(
                           (
                               select c2.app_icon_path
                               from clipboard c2
                               where c2.app_source = clipboard.app_source
                                 and c2.app_icon_path <> ''
                               order by c2.time desc
                               limit 1
                           ),
                           ''
                       ) as app_icon_path
                from clipboard
                where app_source <> '' and time >= ?1
                group by app_source
                order by max(time) desc
            ",
        )
        .map_err(|err| err.to_string())?;
    let rows = statement
        .query_map([cutoff as i64], |row| {
            Ok(AppSourceOption {
                source: row.get::<_, String>(0)?,
                icon_path: row.get::<_, String>(1)?,
            })
        })
        .map_err(|err| err.to_string())?;
    let mut options = Vec::new();
    for row in rows {
        let mut option = row.map_err(|err| err.to_string())?;
        option.icon_path = resolve_app_icon_path(&option.source, option.icon_path);
        options.push(option);
    }
    Ok(options)
}

fn is_rich_meta_source(source: &str) -> bool {
    source.starts_with(RICH_META_PREFIX)
}

fn rich_meta_from_source(source: &str) -> Option<RichClipboardMeta> {
    source
        .strip_prefix(RICH_META_PREFIX)
        .and_then(|json| serde_json::from_str::<RichClipboardMeta>(json).ok())
}

fn cf_html_offset(raw: &str, key: &str) -> Option<usize> {
    raw.lines().find_map(|line| {
        line.strip_prefix(key)
            .and_then(|value| value.trim().parse::<usize>().ok())
    })
}

fn find_case_insensitive(haystack: &str, needle: &str, start: usize) -> Option<usize> {
    haystack
        .get(start..)?
        .to_ascii_lowercase()
        .find(&needle.to_ascii_lowercase())
        .map(|index| start + index)
}

fn extract_style_blocks(raw: &str) -> String {
    let mut cursor = 0_usize;
    let mut styles = Vec::new();
    while let Some(start) = find_case_insensitive(raw, "<style", cursor) {
        let Some(end) = find_case_insensitive(raw, "</style>", start) else {
            break;
        };
        let end = end + "</style>".len();
        if let Some(block) = raw.get(start..end) {
            styles.push(block.to_string());
        }
        cursor = end;
    }
    styles.join("\n")
}

fn body_inner_html(raw: &str) -> String {
    let Some(body_start) = find_case_insensitive(raw, "<body", 0) else {
        return raw.to_string();
    };
    let Some(content_start) = raw.get(body_start..).and_then(|body| body.find('>')) else {
        return raw.to_string();
    };
    let content_start = body_start + content_start + 1;
    let content_end = find_case_insensitive(raw, "</body>", content_start).unwrap_or(raw.len());
    raw.get(content_start..content_end)
        .unwrap_or(raw)
        .to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExcelOuterTableWrap {
    /// 片段外层直接出现 <col>/<colgroup>/<tbody>/<thead>/<tfoot>，需包裹 <table>...</table>。
    Table,
    /// 片段外层直接出现 <tr>（无外层 <table>），需包裹 <table><tbody>...</tbody></table>。
    TableBody,
    /// 片段外层直接出现裸 <td>/<th>（无外层 <table>/<tr>），需包裹 <table><tbody><tr>...</tr></tbody></table>。
    TableRow,
}

/// 按真实 HTML 词法扫描片段最外层的首个表格相关开始标签（跳过 <!-- --> 注释与 Office <![...]> 条件注释）。
/// 解决 Excel 带图片单元格内嵌 <span style='mso-ignore:vglayout2'><table>...</table></span> 时，
/// 旧版子串 contains("<table") 误判已有外层表而漏包外层 <tr>/<td> 导致卡片表格解体、样式全丢的问题。
fn detect_unwrapped_excel_table_kind(fragment: &str) -> Option<ExcelOuterTableWrap> {
    let bytes = fragment.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        // 跳过标准 HTML 注释 <!-- ... -->
        if bytes[i..].starts_with(b"<!--") {
            if let Some(end) = fragment[i + 4..].find("-->") {
                i += 4 + end + 3;
                continue;
            }
            break;
        }
        // 跳过 Office 条件注释 / 声明（如 <![if !vml]> / <![endif]> / <!DOCTYPE ...>）
        if i + 1 < bytes.len() && bytes[i + 1] == b'!' {
            if let Some(end) = fragment[i + 2..].find('>') {
                i += 2 + end + 1;
                continue;
            }
            break;
        }
        // 跳过结束标签 </...> 与处理指令 <?...>
        if i + 1 < bytes.len() && matches!(bytes[i + 1], b'/' | b'?') {
            if let Some(end) = fragment[i + 2..].find('>') {
                i += 2 + end + 1;
                continue;
            }
            break;
        }
        let name_start = i + 1;
        if name_start < bytes.len() && bytes[name_start].is_ascii_alphabetic() {
            let mut name_end = name_start + 1;
            while name_end < bytes.len()
                && (bytes[name_end].is_ascii_alphanumeric()
                    || matches!(bytes[name_end], b'-' | b':'))
            {
                name_end += 1;
            }
            let tag = &fragment[name_start..name_end];
            if tag.eq_ignore_ascii_case("table") {
                return None;
            }
            if tag.eq_ignore_ascii_case("col")
                || tag.eq_ignore_ascii_case("colgroup")
                || tag.eq_ignore_ascii_case("tbody")
                || tag.eq_ignore_ascii_case("thead")
                || tag.eq_ignore_ascii_case("tfoot")
            {
                return Some(ExcelOuterTableWrap::Table);
            }
            if tag.eq_ignore_ascii_case("tr") {
                return Some(ExcelOuterTableWrap::TableBody);
            }
            if tag.eq_ignore_ascii_case("td") || tag.eq_ignore_ascii_case("th") {
                return Some(ExcelOuterTableWrap::TableRow);
            }
            // 跳过该开始标签的属性区域（尊重单双引号内的 '>'）
            i = name_end;
            let mut quote = 0u8;
            while i < bytes.len() {
                let b = bytes[i];
                if quote != 0 {
                    if b == quote {
                        quote = 0;
                    }
                } else if b == b'"' || b == b'\'' {
                    quote = b;
                } else if b == b'>' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    None
}

fn wrap_excel_table_fragment(fragment: String) -> String {
    match detect_unwrapped_excel_table_kind(&fragment) {
        Some(ExcelOuterTableWrap::Table) => format!("<table>{}</table>", fragment),
        Some(ExcelOuterTableWrap::TableBody) => {
            format!("<table><tbody>{}</tbody></table>", fragment)
        }
        Some(ExcelOuterTableWrap::TableRow) => {
            format!("<table><tbody><tr>{}</tr></tbody></table>", fragment)
        }
        None => fragment,
    }
}

pub(crate) fn file_url_to_path(src: &str) -> Option<PathBuf> {
    let src = src.trim();
    let lower = src.to_ascii_lowercase();
    if !lower.starts_with("file:") {
        return None;
    }

    #[cfg(not(windows))]
    {
        reqwest::Url::parse(src).ok()?.to_file_path().ok()
    }

    #[cfg(windows)]
    {
        let mut path = if lower.starts_with("file:///") {
            src[8..].to_string()
        } else if lower.starts_with("file://") {
            src[7..].to_string()
        } else {
            src[5..].to_string()
        };
        path = percent_decode(&path);
        if path.len() >= 3
            && path.as_bytes()[0] == b'/'
            && path.as_bytes()[2] == b':'
            && path.as_bytes()[1].is_ascii_alphabetic()
        {
            path.remove(0);
        }
        Some(PathBuf::from(path.replace('/', "\\")))
    }
}

#[cfg(any(windows, target_os = "macos", test))]
fn decode_hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// 纯字节实现的百分号解码，避免在 `%` 后紧跟多字节 UTF-8 字符时因非法字符边界切片而 panic。
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (
                decode_hex_nibble(bytes[index + 1]),
                decode_hex_nibble(bytes[index + 2]),
            ) {
                output.push((high << 4) | low);
                index += 3;
                continue;
            }
        }
        output.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&output).to_string()
}

fn escape_attr_value(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn local_file_image_data_url(src: &str) -> Option<String> {
    let path = file_url_to_path(src)?;
    if fs::metadata(&path).ok()?.len() > RICH_CARD_INLINE_IMAGE_MAX_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    image::load_from_memory(&bytes).ok()?;
    let mime = infer::get(&bytes)
        .map(|kind| kind.mime_type())
        .unwrap_or("image/png");
    Some(format!(
        "data:{};base64,{}",
        mime,
        general_purpose::STANDARD.encode(bytes)
    ))
}

fn word_vml_image_src(tag: &str) -> Option<String> {
    let document = scraper::Html::parse_fragment(tag);
    let selector = scraper::Selector::parse("*").ok()?;
    document
        .select(&selector)
        .find(|element| element.value().name().eq_ignore_ascii_case("v:imagedata"))?
        .value()
        .attr("src")
        .map(ToString::to_string)
}

pub(crate) fn word_vml_local_image_urls(html: &str) -> Vec<String> {
    let Ok(tag_pattern) = regex::Regex::new(r"(?is)<v:imagedata\b[^>]*>") else {
        return Vec::new();
    };
    tag_pattern
        .find_iter(html)
        .filter_map(|tag| word_vml_image_src(tag.as_str()))
        .filter(|src| file_url_to_path(src).is_some())
        .collect()
}

// Prefer Word's `<![if !vml]><img>` fallback in the preview. Its redundant VML
// can contain large o:gfxdata metadata that must not exhaust the markup budget.
// Only VML without that fallback is converted, so a picture is not shown twice.
fn transform_word_vml_images(
    html: &str,
    resolve: &mut impl FnMut(&str) -> Option<String>,
) -> String {
    let Ok(pattern) = regex::Regex::new(
        r"(?is)<!--\s*\[if\b[^\]]*\]>(.*?)<!\s*\[endif\]\s*-->(\s*<!\[if\s+!vml\]>)?|<!--.*?-->|<v:imagedata\b[^>]*>",
    ) else {
        return html.to_string();
    };
    pattern
        .replace_all(html, |capture: &regex::Captures<'_>| {
            let original = capture[0].to_string();
            let images = match (capture.get(1), capture.get(2)) {
                (Some(_), Some(fallback)) => return fallback.as_str().to_string(),
                (Some(conditional), None) => word_vml_local_image_urls(conditional.as_str()),
                (None, _) if !original.starts_with("<!--") => {
                    word_vml_image_src(&original).into_iter().collect()
                }
                _ => return original,
            }
            .iter()
            .filter_map(|src| resolve(src))
            .map(|data_url| format!("<img src=\"{data_url}\">"))
            .collect::<String>();
            if images.is_empty() {
                original
            } else {
                images
            }
        })
        .into_owned()
}

fn rewrite_image_source(tag: &str, source: &str) -> String {
    let bytes = tag.as_bytes();
    let mut cursor = 4; // <img, case-insensitive tag matching is done by the caller
    let mut ranges = Vec::new();
    while cursor < bytes.len() {
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() || matches!(bytes[cursor], b'>' | b'/') {
            break;
        }
        let start = cursor;
        while cursor < bytes.len()
            && !bytes[cursor].is_ascii_whitespace()
            && !matches!(bytes[cursor], b'=' | b'>' | b'/')
        {
            cursor += 1;
        }
        if cursor == start {
            cursor += 1;
            continue;
        }
        let is_src = tag[start..cursor].eq_ignore_ascii_case("src");
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor < bytes.len() && bytes[cursor] == b'=' {
            cursor += 1;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor < bytes.len() && matches!(bytes[cursor], b'\'' | b'"') {
                let quote = bytes[cursor];
                cursor += 1;
                while cursor < bytes.len() && bytes[cursor] != quote {
                    cursor += 1;
                }
                if cursor < bytes.len() {
                    cursor += 1;
                }
            } else {
                while cursor < bytes.len()
                    && !bytes[cursor].is_ascii_whitespace()
                    && bytes[cursor] != b'>'
                {
                    cursor += 1;
                }
            }
        }
        if is_src {
            ranges.push((start, cursor));
        }
    }
    let mut output = tag.to_string();
    for (start, end) in ranges.into_iter().rev() {
        output.replace_range(
            start..end,
            &format!("src=\"{}\"", escape_attr_value(source)),
        );
    }
    output
}

fn transform_rich_images(
    html: &str,
    resolve: &mut impl FnMut(&str) -> Option<String>,
    embedded: bool,
) -> String {
    let Ok(selector) = scraper::Selector::parse("img") else {
        return html.to_string();
    };
    let Ok(tags) = regex::Regex::new(r#"(?is)<img\b(?:[^>"']|"[^"]*"|'[^']*')*>"#) else {
        return html.to_string();
    };
    let output = transform_word_vml_images(html, resolve);
    let parsed = scraper::Html::parse_fragment(&output);
    let visible_sources: HashSet<String> = parsed
        .select(&selector)
        .filter_map(|element| element.value().attr("src").map(str::to_string))
        .collect();
    tags.replace_all(&output, |capture: &regex::Captures<'_>| {
        let tag = &capture[0];
        let document = scraper::Html::parse_fragment(tag);
        let Some(src) = document
            .select(&selector)
            .next()
            .and_then(|element| element.value().attr("src"))
        else {
            return tag.to_string();
        };
        if !visible_sources.contains(src) {
            return tag.to_string();
        }
        let lower = src.to_ascii_lowercase();
        if !lower.starts_with("file:") && !(embedded && lower.starts_with("data:")) {
            return tag.to_string();
        }
        match resolve(src) {
            Some(resource) => rewrite_image_source(tag, &resource),
            None if embedded => rewrite_image_source(tag, ""),
            None => tag.to_string(),
        }
    })
    .into_owned()
}

fn inline_local_file_images(html: &str) -> String {
    transform_rich_images(html, &mut local_file_image_data_url, false)
}

fn rich_html_file_stamp(path: &str) -> Option<RichHtmlFileStamp> {
    let metadata = fs::metadata(path).ok()?;
    let modified_nanos = metadata
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some(RichHtmlFileStamp {
        len: metadata.len(),
        modified_nanos,
    })
}

fn cached_rich_html(path: &str, stamp: RichHtmlFileStamp) -> Option<String> {
    RICH_HTML_CACHE
        .lock()
        .ok()?
        .get(path)
        .filter(|entry| entry.stamp == stamp)
        .map(|entry| entry.html.clone())
}

fn cache_rich_html(path: &str, stamp: RichHtmlFileStamp, html: &str) {
    if html.len() > RICH_HTML_CACHE_MAX_BYTES {
        return;
    }
    let Ok(mut cache) = RICH_HTML_CACHE.lock() else {
        return;
    };
    let current_bytes = cache.values().map(|entry| entry.html.len()).sum::<usize>();
    let replaced_bytes = cache.get(path).map(|entry| entry.html.len()).unwrap_or(0);
    if current_bytes - replaced_bytes + html.len() > RICH_HTML_CACHE_MAX_BYTES {
        cache.clear();
    }
    cache.insert(
        path.to_string(),
        RichHtmlCacheEntry {
            stamp,
            html: html.to_string(),
        },
    );
}

fn read_rich_html_fragment(path: &str) -> Option<String> {
    read_rich_html_fragment_with_limit(
        path,
        RICH_CARD_SOURCE_MAX_BYTES.min(RICH_CARD_HTML_MAX_BYTES as u64),
    )
}

fn read_rich_html_fragment_with_limit(path: &str, limit: u64) -> Option<String> {
    if path.is_empty() {
        return None;
    }
    if history_store::file_len(path).ok()? > limit + base64_len(RICH_CARD_INLINE_IMAGES_MAX_BYTES) {
        return None;
    }
    let stamp = rich_html_file_stamp(path);
    if let Some(cached) = stamp.and_then(|stamp| cached_rich_html(path, stamp)) {
        return rich_html_within_budget(&cached, limit).then_some(cached);
    }
    let (fragment, style_blocks) = rich_fragment_parts(path, limit)?;
    let fragment = wrap_excel_table_fragment(inline_local_file_images(&fragment));
    let html = if style_blocks.is_empty() {
        fragment
    } else {
        format!("{}\n{}", style_blocks, fragment)
    };
    let html = html.trim().to_string();
    if html.is_empty() || !rich_html_within_budget(&html, limit) {
        return None;
    }
    if let Some(stamp) = stamp {
        cache_rich_html(path, stamp, &html);
    }
    Some(html)
}

fn rich_fragment_parts(path: &str, limit: u64) -> Option<(String, String)> {
    if path.is_empty() {
        return None;
    }
    let source_limit = limit + base64_len(RICH_CARD_INLINE_IMAGES_MAX_BYTES);
    let bytes = crate::clipboard_budget::read_file_limited(path, source_limit as usize).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let raw = String::from_utf8_lossy(&bytes)
        .trim_matches('\0')
        .to_string();
    let style_blocks = extract_style_blocks(&raw);
    let fragment = match (
        cf_html_offset(&raw, "StartFragment:"),
        cf_html_offset(&raw, "EndFragment:"),
    ) {
        (Some(start), Some(end)) if start < end && end <= bytes.len() => {
            String::from_utf8_lossy(&bytes[start..end]).to_string()
        }
        _ => body_inner_html(&raw),
    };
    let fragment = fragment
        .replace("<!--StartFragment-->", "")
        .replace("<!--EndFragment-->", "")
        .trim()
        .to_string();
    Some((fragment, style_blocks))
}

pub(crate) fn rich_render_for_hash(
    hash: &str,
) -> Option<crate::rich_card_assets::RichRenderPayload> {
    let meta = rich_clipboard_meta(hash)?;
    rich_render_from_path(&meta.html_path)
}

pub(crate) fn rich_render_from_path(
    path: &str,
) -> Option<crate::rich_card_assets::RichRenderPayload> {
    rich_render_with_limit(
        path,
        RICH_CARD_SOURCE_MAX_BYTES.min(RICH_CARD_HTML_MAX_BYTES as u64),
    )
}

fn rich_render_with_limit(
    path: &str,
    limit: u64,
) -> Option<crate::rich_card_assets::RichRenderPayload> {
    let stamp = rich_html_file_stamp(path)?;
    if let Some(render) =
        crate::rich_card_assets::cached_render(path, stamp.len, stamp.modified_nanos)
    {
        return Some(render);
    }
    let (fragment, mut styles) = rich_fragment_parts(path, limit)?;
    let mut images = crate::rich_card_assets::Images::new(path);
    let mut html = transform_rich_images(&fragment, &mut |src| images.resolve(src), true);
    // Transition safely from the old temporary-image keepalive cache, if available.
    if images.missing_local {
        if let Some(cached) =
            rich_html_file_stamp(path).and_then(|stamp| cached_rich_html(path, stamp))
        {
            images = crate::rich_card_assets::Images::new(path);
            html = transform_rich_images(&cached, &mut |src| images.resolve(src), true);
            styles.clear();
        }
    }
    let html = wrap_excel_table_fragment(html);
    let html = if styles.is_empty() {
        html
    } else {
        format!("{styles}\n{html}")
    };
    if html.trim().is_empty() || !rich_html_within_budget(&html, limit) {
        return None;
    }
    let render = images.finish(html)?;
    // Reader-only renders would bypass the card budget when read from the shared cache.
    if limit <= RICH_CARD_SOURCE_MAX_BYTES.min(RICH_CARD_HTML_MAX_BYTES as u64) {
        crate::rich_card_assets::cache_render(path, stamp.len, stamp.modified_nanos, &render)
            .ok()?;
    }
    Some(render)
}

fn base64_len(bytes: u64) -> u64 {
    bytes.div_ceil(3) * 4
}

// Embedded images (e.g. Word's base64 pictures) have their own budget so they
// don't count against the markup limit.
fn rich_html_within_budget(html: &str, markup_limit: u64) -> bool {
    let Ok(pattern) = regex::Regex::new(r"(?i)data:image/[a-z0-9.+-]+;base64,([a-z0-9+/=]*)")
    else {
        return false;
    };
    let mut image_bytes = 0u64;
    for capture in pattern.captures_iter(html) {
        let payload_len = capture[1].len() as u64;
        if payload_len > base64_len(RICH_CARD_INLINE_IMAGE_MAX_BYTES) {
            return false;
        }
        image_bytes += payload_len;
    }
    image_bytes <= base64_len(RICH_CARD_INLINE_IMAGES_MAX_BYTES)
        && html.len() as u64 - image_bytes <= markup_limit
}

pub fn rich_clipboard_meta(hash: &str) -> Option<RichClipboardMeta> {
    let source: String = db()
        .query_row(
            "select source from clipboard where hash = ?1",
            [hash],
            |row| row.get(0),
        )
        .ok()?;
    rich_meta_from_source(&source)
}

pub fn delete_by_hash(hash: &str) -> Result<usize, String> {
    let _cleanup = crate::auto_cleanup::pause();
    let mut conn = db();
    let candidate = conn
        .query_row(
            "SELECT id, hash, item_type, content, source FROM clipboard WHERE hash = ?1",
            [hash],
            |row| {
                Ok(CleanupCandidate {
                    id: row.get(0)?,
                    hash: row.get(1)?,
                    item_type: row.get(2)?,
                    content: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    source: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                })
            },
        )
        .optional()
        .map_err(|err| err.to_string())?;

    let Some(candidate) = candidate else {
        return Ok(0);
    };

    let candidates = std::slice::from_ref(&candidate);
    let paths_to_delete = internal_paths_for_candidates(candidates);

    engine::delete(&candidate.hash);
    let transaction = conn.transaction().map_err(|err| err.to_string())?;
    transaction
        .execute(
            "DELETE FROM clipboard_tags WHERE clipboard_id = ?1",
            [candidate.id],
        )
        .map_err(|err| err.to_string())?;

    let affected = transaction
        .execute("DELETE FROM clipboard WHERE id = ?1", [candidate.id])
        .map_err(|err| err.to_string())?;
    transaction.commit().map_err(|err| err.to_string())?;

    drop(conn);
    delete_unreferenced_internal_paths(paths_to_delete);

    Ok(affected)
}

pub fn touch(hash: &str) -> Result<usize, Error> {
    let _cleanup = crate::auto_cleanup::pause();
    let affected = db().execute(
        "update clipboard set time = ?1, search_index = 0 where hash = ?2",
        rusqlite::params![current_timestamp_millis(), hash],
    )?;
    if affected > 0 {
        engine::refresh_stored(hash);
    }
    Ok(affected)
}

fn cleanup_cutoff(days: u64) -> u64 {
    current_timestamp_millis().saturating_sub(days.saturating_mul(24 * 60 * 60 * 1000))
}

fn is_path_inside_history_storage(path: &Path) -> bool {
    let Ok(history_dir) = PathBuf::from(history_storage_dir()).canonicalize() else {
        return false;
    };
    path.canonicalize()
        .map(|candidate| candidate.starts_with(history_dir))
        .unwrap_or(false)
}

struct InternalPathTargets<'a> {
    paths: &'a HashSet<PathBuf>,
    by_parent: HashMap<&'a Path, Vec<&'a PathBuf>>,
}

fn internal_paths_for_cleanup(
    item_type: &str,
    hash: &str,
    content: &str,
    source: &str,
    targets: Option<&InternalPathTargets<'_>>,
) -> Vec<PathBuf> {
    // For survivors, compare only the paths we might delete. The deletion
    // itself checks file existence and storage containment once per candidate.
    let explicit_path_matches = |path: &Path| {
        targets.map_or_else(
            || path.exists() && is_path_inside_history_storage(path),
            |targets| targets.paths.contains(path),
        )
    };
    let mut paths = Vec::new();
    if matches!(item_type, "Image" | "TextFile") {
        let path = data_dir().join(hash);
        if targets.is_none_or(|targets| targets.paths.contains(&path)) {
            paths.push(path);
        }
        let content_path = PathBuf::from(content);
        if explicit_path_matches(&content_path) {
            paths.push(content_path);
        }
    }

    if item_type == "Link" {
        // An absent or empty image path never matches: it does not exist and
        // is never a cleanup target.
        let path = PathBuf::from(LinkContent::parse(content).image_path);
        if explicit_path_matches(&path) {
            paths.push(path);
        }
    }

    if let Some(meta) = rich_meta_from_source(source) {
        if let Some(targets) = targets {
            let directory = crate::rich_card_assets::directory(&meta.html_path);
            if let Some(files) = targets.by_parent.get(directory.as_path()) {
                paths.extend(files.iter().map(|path| (*path).clone()));
            }
        } else {
            paths.extend(crate::rich_card_assets::files_for_source(&meta.html_path));
        }
        for path in [meta.html_path, meta.rtf_path, meta.png_path] {
            let path = PathBuf::from(path);
            if explicit_path_matches(&path) {
                paths.push(path);
            }
        }
    }

    paths
}

pub(crate) fn internal_paths_for_stored_item(stored: &StoredItem) -> HashSet<PathBuf> {
    internal_paths_for_cleanup(
        &stored.item_type,
        &stored.hash,
        &stored.content,
        &stored.source,
        None,
    )
    .into_iter()
    .collect()
}

fn cleanup_candidates_with_conn(
    conn: &rusqlite::Connection,
    days: u64,
    include_protected: bool,
) -> Result<Vec<CleanupCandidate>, String> {
    let mut query =
        "SELECT id, hash, item_type, content, source FROM clipboard WHERE 1=1".to_string();
    if !include_protected {
        query.push_str(" AND coalesce(label, 0) != 1 AND coalesce(pinned, 0) = 0 AND NOT EXISTS (SELECT 1 FROM clipboard_tags WHERE clipboard_id = clipboard.id)");
    }
    if days != 0 {
        query.push_str(" AND time < ?1");
    }
    let mut statement = conn.prepare(&query).map_err(|err| err.to_string())?;
    let map_row = |row: &Row<'_>| {
        Ok(CleanupCandidate {
            id: row.get(0)?,
            hash: row.get(1)?,
            item_type: row.get(2)?,
            content: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
            source: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
        })
    };
    let candidates = if days == 0 {
        statement.query_map([], map_row)
    } else {
        let cutoff = cleanup_cutoff(days);
        statement.query_map([cutoff], map_row)
    }
    .map_err(|err| err.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|err| err.to_string())?;
    Ok(candidates)
}

fn cleanup_candidates(days: u64, include_protected: bool) -> Result<Vec<CleanupCandidate>, String> {
    let conn = db();
    cleanup_candidates_with_conn(&conn, days, include_protected)
}

fn internal_paths_for_candidates(candidates: &[CleanupCandidate]) -> HashSet<PathBuf> {
    let mut paths = HashSet::new();
    for candidate in candidates {
        paths.extend(internal_paths_for_cleanup(
            &candidate.item_type,
            &candidate.hash,
            &candidate.content,
            &candidate.source,
            None,
        ));
    }
    paths
}

fn internal_paths_referenced_by_survivors(
    candidates: &[CleanupCandidate],
    paths_to_check: &HashSet<PathBuf>,
    mut retained_paths: HashSet<PathBuf>,
) -> Result<HashSet<PathBuf>, String> {
    if paths_to_check.is_empty() {
        return Ok(HashSet::new());
    }
    let candidate_ids = candidates
        .iter()
        .map(|candidate| candidate.id)
        .collect::<HashSet<_>>();
    let mut targets = InternalPathTargets {
        paths: paths_to_check,
        by_parent: HashMap::new(),
    };
    for path in paths_to_check {
        if let Some(parent) = path.parent() {
            targets.by_parent.entry(parent).or_default().push(path);
        }
    }
    retained_paths.retain(|path| paths_to_check.contains(path));
    // 使用单条连接上的单个 Deferred 只读事务连续扫描 clipboard 与 paste_queue，
    // 保证 WAL 级跨表一致性快照，同时避免同线程在持有外部锁时占用多条连接池连接。
    let mut conn = db::try_db().map_err(|err| err.to_string())?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Deferred)
        .map_err(|err| err.to_string())?;
    for candidate in cleanup_candidates_with_conn(&tx, 0, true)? {
        if candidate_ids.contains(&candidate.id) {
            continue;
        }
        retained_paths.extend(internal_paths_for_cleanup(
            &candidate.item_type,
            &candidate.hash,
            &candidate.content,
            &candidate.source,
            Some(&targets),
        ));
        if retained_paths.len() == paths_to_check.len() {
            return Ok(retained_paths);
        }
    }
    {
        let mut statement = tx
            .prepare("SELECT hash, item_type, content, source FROM paste_queue")
            .map_err(|err| err.to_string())?;
        let queue_rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|err| err.to_string())?;
        for row in queue_rows {
            let (hash, item_type, content, source) = row.map_err(|err| err.to_string())?;
            retained_paths.extend(internal_paths_for_cleanup(
                &item_type,
                &hash,
                &content,
                &source,
                Some(&targets),
            ));
            if retained_paths.len() == paths_to_check.len() {
                break;
            }
        }
    }
    Ok(retained_paths)
}

pub(crate) fn delete_unreferenced_internal_paths(paths: HashSet<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    native_removal::with_retained_files(|undo_files| {
        crate::paste_queue::with_undo_internal_paths(|queue_files| {
            let Ok(retained) = internal_paths_referenced_by_survivors(&[], &paths, queue_files)
            else {
                return;
            };
            for path in paths.difference(&retained) {
                if !undo_files.is_some_and(|files| files.contains(path))
                    && path.is_file()
                    && is_path_inside_history_storage(path)
                {
                    let _ = fs::remove_file(path);
                }
            }
        });
    });
}

fn cleanup_estimate_for_candidates(
    candidates: &[CleanupCandidate],
    paths: &HashSet<PathBuf>,
    retained_paths: &HashSet<PathBuf>,
) -> CleanupEstimate {
    let bytes = paths
        .iter()
        .filter(|path| !retained_paths.contains(*path))
        .fold(0_u64, |total, path| {
            total.saturating_add(
                fs::metadata(path)
                    .map(|metadata| metadata.len())
                    .unwrap_or(0),
            )
        });
    CleanupEstimate {
        bytes,
        items: candidates.len(),
    }
}

pub fn cleanup_estimate(days: u64) -> Result<CleanupEstimate, String> {
    let _cleanup = crate::auto_cleanup::pause();
    let candidates = cleanup_candidates(days, false)?;
    let paths = internal_paths_for_candidates(&candidates);
    let retained_paths = crate::paste_queue::with_undo_internal_paths(|queue_files| {
        internal_paths_referenced_by_survivors(&candidates, &paths, queue_files)
    })?;
    Ok(cleanup_estimate_for_candidates(
        &candidates,
        &paths,
        &retained_paths,
    ))
}

pub fn cleanup_older_than(days: u64) -> Result<CleanupEstimate, String> {
    let _cleanup = crate::auto_cleanup::pause();
    let candidates = cleanup_candidates(days, false)?;
    delete_cleanup_candidates(candidates)
}

fn auto_cleanup_candidates(
    policy: crate::config::AutoCleanupPolicy,
    limit: usize,
) -> Result<Vec<CleanupCandidate>, String> {
    use crate::config::AutoCleanupPolicy;
    policy.validate()?;
    let eligible = "SELECT id, hash, item_type, content, source, time FROM clipboard
        WHERE coalesce(label, 0) != 1
        AND coalesce(pinned, 0) = 0
        AND NOT EXISTS (SELECT 1 FROM clipboard_tags WHERE clipboard_id = clipboard.id)";
    let (query, value) = match policy {
        AutoCleanupPolicy::Disabled => return Ok(Vec::new()),
        AutoCleanupPolicy::Days(days) => (
            format!("{eligible} AND time < ?1 ORDER BY time ASC, id ASC LIMIT ?2"),
            cleanup_cutoff(u64::from(days)),
        ),
        AutoCleanupPolicy::Count(count) => (
            format!(
                "SELECT * FROM ({eligible} ORDER BY time DESC, id DESC LIMIT -1 OFFSET ?1)
                ORDER BY time ASC, id ASC LIMIT ?2"
            ),
            u64::from(count),
        ),
    };
    let conn = db();
    let mut statement = conn.prepare(&query).map_err(|err| err.to_string())?;
    let rows = statement
        .query_map(
            rusqlite::params![value, i64::try_from(limit).unwrap_or(i64::MAX)],
            |row| {
                Ok(CleanupCandidate {
                    id: row.get(0)?,
                    hash: row.get(1)?,
                    item_type: row.get(2)?,
                    content: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    source: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                })
            },
        )
        .map_err(|err| err.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|err| err.to_string())
}

pub fn auto_cleanup_estimate(
    policy: crate::config::AutoCleanupPolicy,
) -> Result<CleanupEstimate, String> {
    let _cleanup = crate::auto_cleanup::pause();
    let candidates = auto_cleanup_candidates(policy, usize::MAX)?;
    let paths = internal_paths_for_candidates(&candidates);
    let retained = crate::paste_queue::with_undo_internal_paths(|queue_files| {
        internal_paths_referenced_by_survivors(&candidates, &paths, queue_files)
    })?;
    Ok(cleanup_estimate_for_candidates(
        &candidates,
        &paths,
        &retained,
    ))
}

// The scheduler holds the exclusive activity guard across selection and deletion.
pub(crate) fn auto_cleanup_batch(
    policy: crate::config::AutoCleanupPolicy,
    limit: usize,
) -> Result<CleanupEstimate, String> {
    delete_cleanup_candidates(auto_cleanup_candidates(policy, limit)?)
}

fn delete_cleanup_candidates(candidates: Vec<CleanupCandidate>) -> Result<CleanupEstimate, String> {
    let paths_to_delete = internal_paths_for_candidates(&candidates);
    let retained_paths = crate::paste_queue::with_undo_internal_paths(|queue_files| {
        internal_paths_referenced_by_survivors(&candidates, &paths_to_delete, queue_files)
    })?;
    let estimate = cleanup_estimate_for_candidates(&candidates, &paths_to_delete, &retained_paths);
    if candidates.is_empty() {
        return Ok(estimate);
    }

    let hashes = candidates
        .iter()
        .map(|candidate| candidate.hash.as_str())
        .collect::<Vec<_>>();
    engine::delete_many(&hashes);

    let ids = candidates
        .iter()
        .map(|candidate| candidate.id.to_string())
        .collect::<Vec<_>>();
    let mut conn = db();
    let transaction = conn.transaction().map_err(|err| err.to_string())?;
    transaction
        .execute(
            format!(
                "DELETE FROM clipboard_tags WHERE clipboard_id IN ({})",
                ids.join(",")
            )
            .as_str(),
            [],
        )
        .map_err(|err| err.to_string())?;
    transaction
        .execute(
            format!("DELETE FROM clipboard WHERE id IN ({})", ids.join(",")).as_str(),
            [],
        )
        .map_err(|err| err.to_string())?;
    transaction.commit().map_err(|err| err.to_string())?;

    drop(conn);
    delete_unreferenced_internal_paths(paths_to_delete);

    Ok(estimate)
}

pub fn plain_text_content(hash: &str) -> Result<String, String> {
    let stored = db()
        .query_row(
            "select * from clipboard where hash = ?1",
            [hash],
            read_stored_item,
        )
        .optional()
        .map_err(|err| err.to_string())?
        .ok_or_else(|| crate::language::translate_current("Clipboard item does not exist"))?;
    plain_text_from_stored_item(&stored)
}

pub fn plain_text_preview(hash: &str) -> Result<crate::clipboard_budget::TextPreview, String> {
    let stored = db()
        .query_row(
            "select * from clipboard where hash = ?1",
            [hash],
            read_stored_item,
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| crate::language::translate_current("Clipboard item does not exist"))?;
    if stored.item_type == "TextFile"
        && (stored.source.is_empty() || is_rich_meta_source(&stored.source))
    {
        return crate::clipboard_budget::read_text_preview(&stored.content);
    }
    let text = if !stored.source.is_empty() && !is_rich_meta_source(&stored.source) {
        stored.source.as_str()
    } else if stored.item_type == "Link" {
        LinkContent::parse(&stored.content).url
    } else {
        stored.content.as_str()
    };
    crate::clipboard_budget::text_preview(
        text.as_bytes()[..text
            .len()
            .min(crate::clipboard_budget::TEXT_PREVIEW_BYTES + 1)]
            .to_vec(),
    )
}

pub(crate) fn plain_text_from_stored_item(stored: &StoredItem) -> Result<String, String> {
    let item_type = ItemType::from_str(&stored.item_type).map_err(|err| err.to_string())?;
    let content = &stored.content;
    let source = &stored.source;
    if !source.is_empty() && !is_rich_meta_source(&source) {
        if source.len() > crate::clipboard_budget::TEXT_CAPTURE_BYTES {
            return Err(crate::clipboard_budget::limit_error());
        }
        return Ok(source.clone());
    }

    match item_type {
        ItemType::TextFile => crate::clipboard_budget::read_file_limited(
            &content,
            crate::clipboard_budget::TEXT_CAPTURE_BYTES,
        )
        .and_then(|bytes| String::from_utf8(bytes).map_err(|err| err.to_string()))
        .map_err(|err| {
            crate::language::translate_current_with(
                "Failed to read text content: {error}",
                &[("{error}", &err)],
            )
        }),
        ItemType::Link => Ok(LinkContent::parse(&content).url.to_string()),
        _ => {
            if content.len() > crate::clipboard_budget::TEXT_CAPTURE_BYTES {
                return Err(crate::clipboard_budget::limit_error());
            }
            Ok(content.clone())
        }
    }
}

pub fn insert(item: &Item, search_content: &str) {
    insert_with_source_and_app(item, search_content, "", "", "");
}

pub fn insert_with_source(item: &Item, search_content: &str, source: &str) {
    insert_with_source_and_app(item, search_content, source, "", "");
}

pub fn insert_with_source_and_app(
    item: &Item,
    search_content: &str,
    source: &str,
    app_source: &str,
    app_icon_path: &str,
) -> bool {
    insert_history_item(
        item,
        search_content,
        source,
        app_source,
        app_icon_path,
        None,
    )
}

fn cleanup_replaced_history_paths(
    replaced_old: Option<StoredItem>,
    persisted_actual: Option<StoredItem>,
    item: &Item,
    source: &str,
) {
    let Some(replaced_old) = replaced_old else {
        return;
    };
    let new_paths: HashSet<PathBuf> = if let Some(actual) = persisted_actual {
        internal_paths_for_stored_item(&actual)
    } else {
        internal_paths_for_cleanup(
            &item.item_type.to_string(),
            &item.hash,
            &item.content,
            source,
            None,
        )
        .into_iter()
        .collect()
    };
    let stale_paths: HashSet<PathBuf> = internal_paths_for_stored_item(&replaced_old)
        .difference(&new_paths)
        .cloned()
        .collect();
    if !stale_paths.is_empty() {
        delete_unreferenced_internal_paths(stale_paths);
    }
}

fn insert_history_item(
    item: &Item,
    search_content: &str,
    source: &str,
    app_source: &str,
    app_icon_path: &str,
    upgrade_from: Option<&str>,
) -> bool {
    let (stored, replaced_old, persisted_actual) = insert_history_item_with_replaced(
        item,
        search_content,
        source,
        app_source,
        app_icon_path,
        upgrade_from,
    );
    if stored {
        cleanup_replaced_history_paths(replaced_old, persisted_actual, item, source);
    }
    stored
}

/// 等价复用既有历史行时，在 `Immediate` 事务内执行快照 CAS 校验所需的预期字段。
#[derive(Clone, Copy)]
struct EquivalentRowSnapshot<'a> {
    id: usize,
    hash: &'a str,
    source: &'a str,
    content: &'a str,
    app_source: &'a str,
    source_bundle_id: &'a str,
}

fn insert_history_item_with_replaced(
    item: &Item,
    search_content: &str,
    source: &str,
    app_source: &str,
    app_icon_path: &str,
    upgrade_from: Option<&str>,
) -> (bool, Option<StoredItem>, Option<StoredItem>) {
    insert_history_item_with_replaced_mode(
        item,
        search_content,
        source,
        app_source,
        app_icon_path,
        upgrade_from,
        None,
    )
}

fn insert_history_item_with_replaced_mode(
    item: &Item,
    search_content: &str,
    source: &str,
    app_source: &str,
    app_icon_path: &str,
    upgrade_from: Option<&str>,
    expected_snapshot: Option<EquivalentRowSnapshot<'_>>,
) -> (bool, Option<StoredItem>, Option<StoredItem>) {
    let _cleanup = crate::auto_cleanup::pause();
    let start = Instant::now();
    let mut conn = match db::try_db() {
        Ok(conn) => conn,
        Err(err) => {
            error!("打开历史数据库失败（写入剪贴板记录）: {err}");
            return (false, None, None);
        }
    };
    // 将存在性判定、旧行快照读取、UPDATE/INSERT 与真实落库行读回合并到同一个 Immediate 事务，
    // 确保事务内原子一致且事务提交并释放 L5 后再执行外部磁盘清理。
    let tx = match conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate) {
        Ok(tx) => tx,
        Err(err) => {
            error!("开启历史数据库写入事务失败: {err}");
            return (false, None, None);
        }
    };
    if let Some(expected) = expected_snapshot {
        // 等价复用旧行路径：在同一个 Immediate 事务内逐字段执行快照 CAS 校验，
        // 只要旧行已被并发删除或被精确捕获/升级改写了 source(P->Q)/hash/content/来源，立即中止回滚，
        // 由调用方平滑回退至常规新建/精确捕获流程，绝不写回失效旧路径。
        let current = match tx
            .query_row(
                "select * from clipboard where id = ?1",
                [expected.id as i64],
                read_stored_item,
            )
            .optional()
        {
            Ok(Some(row)) => row,
            Ok(None) => return (false, None, None),
            Err(err) => {
                error!("等价更新事务内校验旧行快照失败，中止本次更新: {err}");
                return (false, None, None);
            }
        };
        if current.id != expected.id
            || current.hash != expected.hash
            || current.source != expected.source
            || current.content != expected.content
            || current.app_source != expected.app_source
            || current.source_metadata.bundle_id != expected.source_bundle_id
        {
            return (false, None, None);
        }
        let stored_source = source.to_string();
        let stored_content = item.content.clone();
        let stored_preview_content = item.preview_content.clone();
        let updated = match tx.execute(
            "update clipboard
                set time = ?1, hash = ?11,
                    search_index = 0,
                    app_source = case when ?9 = 1 or source_is_remote = 1 or ?2 <> '' then ?2 else app_source end,
                    app_icon_path = case when ?9 = 1 or source_is_remote = 1 or ?3 <> '' then ?3 else app_icon_path end,
                    title_color = case when ?9 = 1 or source_is_remote = 1 then '' else title_color end,
                    source_bundle_id = case when ?9 = 1 or source_is_remote = 1 or ?10 <> '' or ?2 <> '' then ?10 else source_bundle_id end,
                    source_is_remote = ?9,
                    source = case when ?5 = 'Image' then ?4 when ?4 <> '' then ?4 else source end,
                    content = case when ?5 = 'Link' then content else ?7 end,
                    preview_content = case when ?5 = 'Link' then preview_content else ?8 end
              where id = ?12
                and hash = ?6
                and source = ?13
                and content = ?14
                and app_source = ?15
                and source_bundle_id = ?16",
            rusqlite::params![
                item.time.to_string(),
                app_source,
                app_icon_path,
                stored_source,
                item.item_type.to_string(),
                expected.hash,
                stored_content,
                stored_preview_content,
                item.source_metadata.is_remote,
                item.source_metadata.bundle_id,
                item.hash,
                expected.id as i64,
                expected.source,
                expected.content,
                expected.app_source,
                expected.source_bundle_id,
            ],
        ) {
            Ok(rows) => rows,
            Err(err) => {
                error!("failed to update clipboard item metadata: {err}");
                return (false, None, None);
            }
        };
        if updated != 1 {
            return (false, None, None);
        }
        let persisted_actual = match tx
            .query_row(
                "select * from clipboard where id = ?1",
                [expected.id as i64],
                read_stored_item,
            )
            .optional()
        {
            Ok(actual) => actual,
            Err(err) => {
                error!("读回更新后的剪贴板记录失败，回滚本次更新: {err}");
                return (false, None, None);
            }
        };
        if let Err(err) = tx.commit() {
            error!("提交剪贴板更新事务失败: {err}");
            return (false, None, None);
        }
        drop(conn);
        if let Some(actual) = persisted_actual.as_ref() {
            let row_id = actual.id as u64;
            engine::insert_with_pin(
                &captured_item_search_content(item, search_content, source, app_source),
                &item.hash,
                &row_id,
                item.time,
                actual.pinned,
                actual.pinned_at,
            );
        }
        return (true, Some(current), persisted_actual);
    }

    let existing_count: i64 = match tx.query_row(
        "SELECT COUNT(*) FROM clipboard WHERE hash = ?1",
        [&item.hash],
        |row| row.get(0),
    ) {
        Ok(count) => count,
        Err(err) => {
            error!("写入历史前查询重复哈希失败，跳过本次写入: {err}");
            return (false, None, None);
        }
    };
    if let Some(previous_hash) = (existing_count > 0)
        .then_some(item.hash.as_str())
        .or(upgrade_from)
    {
        // 在 UPDATE 替换旧行之前记录被替换旧行；真实 DB 错误直接中止，不得静默吞掉。
        let replaced_old = match tx
            .query_row(
                "select * from clipboard where hash = ?1",
                [previous_hash],
                read_stored_item,
            )
            .optional()
        {
            Ok(old) => old,
            Err(err) => {
                error!("读取待更新剪贴板旧记录失败，中止本次更新: {err}");
                return (false, None, None);
            }
        };
        let stored_source = source.to_string();
        let stored_content = item.content.clone();
        let stored_preview_content = item.preview_content.clone();
        let updated = match tx.execute(
            "update clipboard
                set time = ?1, hash = ?11,
                    search_index = 0,
                    app_source = case when ?9 = 1 or source_is_remote = 1 or ?2 <> '' then ?2 else app_source end,
                    app_icon_path = case when ?9 = 1 or source_is_remote = 1 or ?3 <> '' then ?3 else app_icon_path end,
                    title_color = case when ?9 = 1 or source_is_remote = 1 then '' else title_color end,
                    source_bundle_id = case when ?9 = 1 or source_is_remote = 1 or ?10 <> '' or ?2 <> '' then ?10 else source_bundle_id end,
                    source_is_remote = ?9,
                    source = case when ?5 = 'Image' then ?4 when ?4 <> '' then ?4 else source end,
                    content = case when ?5 = 'Link' then content else ?7 end,
                    preview_content = case when ?5 = 'Link' then preview_content else ?8 end
              where hash = ?6",
            rusqlite::params![
                item.time.to_string(),
                app_source,
                app_icon_path,
                stored_source,
                item.item_type.to_string(),
                previous_hash,
                stored_content,
                stored_preview_content,
                item.source_metadata.is_remote,
                item.source_metadata.bundle_id,
                item.hash,
            ],
        ) {
            Ok(rows) => rows,
            Err(err) => {
                error!("failed to update clipboard item metadata: {err}");
                return (false, None, None);
            }
        };
        if updated == 0 {
            return (false, None, None);
        }
        // 在同一事务内读回真实落库行（含 Link 保留原 content、空 source 保留原 source 及置顶字段）。
        let persisted_actual = match tx
            .query_row(
                "select * from clipboard where hash = ?1",
                [&item.hash],
                read_stored_item,
            )
            .optional()
        {
            Ok(actual) => actual,
            Err(err) => {
                error!("读回更新后的剪贴板记录失败，回滚本次更新: {err}");
                return (false, None, None);
            }
        };
        if let Err(err) = tx.commit() {
            error!("提交剪贴板更新事务失败: {err}");
            return (false, None, None);
        }
        drop(conn);
        if previous_hash != item.hash {
            engine::delete(previous_hash);
        }
        if let Some(actual) = persisted_actual.as_ref() {
            let row_id = actual.id as u64;
            engine::insert_with_pin(
                &captured_item_search_content(item, search_content, source, app_source),
                &item.hash,
                &row_id,
                item.time,
                actual.pinned,
                actual.pinned_at,
            );
        }
        return (true, replaced_old, persisted_actual);
    }

    let insert_sql = "
                        insert into clipboard(hash,content,preview_content,time,title_color,item_type,icon,source,app_source,app_icon_path,search_index,source_is_remote,source_bundle_id)
                                      values(:hash,:content,:preview_content,:time,:title_color,:item_type,:icon,:source,:app_source,:app_icon_path,:search_index,:source_is_remote,:source_bundle_id)
                            ";
    let stored_content = item.content.clone();
    let stored_preview_content = item.preview_content.clone();
    let stored_source = source.to_string();
    let state = tx.prepare(insert_sql).and_then(|mut statement| {
        statement.execute(&[
            (":hash", &item.hash),
            (":content", &stored_content),
            (":preview_content", &stored_preview_content),
            (":time", &item.time.to_string()),
            (":title_color", &item.title_color),
            (":item_type", &item.item_type.to_string()),
            (":icon", &"".to_string()),
            (":source", &stored_source),
            (":app_source", &app_source.to_string()),
            (":app_icon_path", &app_icon_path.to_string()),
            (":search_index", &"0".to_string()),
            (
                ":source_is_remote",
                &u8::from(item.source_metadata.is_remote).to_string(),
            ),
            (":source_bundle_id", &item.source_metadata.bundle_id),
        ])
    });
    if let Err(err) = state {
        error!("failed to insert clipboard item: {err}");
        return (false, None, None);
    }
    let row_id = tx.last_insert_rowid() as u64;
    if let Err(err) = tx.commit() {
        error!("提交剪贴板插入事务失败: {err}");
        return (false, None, None);
    }
    drop(conn);

    engine::insert(
        &captured_item_search_content(item, search_content, source, app_source),
        &item.hash,
        &row_id,
        item.time,
    );
    info!("insert item all :{}", start.elapsed().as_millis());
    crate::auto_cleanup::request();
    (true, None, None)
}

fn captured_item_search_content(
    item: &Item,
    search_content: &str,
    source: &str,
    app_source: &str,
) -> String {
    let image_text = if item.item_type == ItemType::Image {
        crate::image_ocr::cached_text(&item.hash)
    } else {
        String::new()
    };
    [
        search_content,
        item.content.as_str(),
        item.preview_content.as_str(),
        source,
        app_source,
        image_text.as_str(),
    ]
    .join("\n")
}

#[derive(Clone, Copy)]
pub struct CaptureContext {
    pub(crate) time: u64,
    pub(crate) queue_epoch: Option<u64>,
}

pub struct CaptureRequest {
    context: CaptureContext,
    source_metadata: SourceMetadata,
}

impl CaptureContext {
    pub(crate) fn with_source(self, source_metadata: SourceMetadata) -> CaptureRequest {
        CaptureRequest {
            context: self,
            source_metadata,
        }
    }
}

impl From<CaptureContext> for CaptureRequest {
    fn from(context: CaptureContext) -> Self {
        context.with_source(SourceMetadata::default())
    }
}

impl From<bool> for CaptureRequest {
    fn from(queue_only: bool) -> Self {
        CaptureContext::from(queue_only).into()
    }
}

impl From<bool> for CaptureContext {
    fn from(queue_only: bool) -> Self {
        Self {
            time: current_timestamp_millis(),
            queue_epoch: queue_only.then(crate::paste_queue::activation_epoch),
        }
    }
}

fn store_captured_item(
    item: &Item,
    search_content: &str,
    source: &str,
    app_source: &str,
    app_icon_path: &str,
    context: CaptureContext,
    upgrade_from: Option<&str>,
) -> bool {
    let (history_stored, replaced_old, persisted_actual) = insert_history_item_with_replaced(
        item,
        search_content,
        source,
        app_source,
        app_icon_path,
        upgrade_from,
    );
    if let Some(epoch) = context.queue_epoch {
        // 队列开启场景下，必须先写入 paste_queue 再回收旧路径，防止误删刚被队列引用的附件。
        let queue_stored = match crate::paste_queue::capture_item_for_epoch(item, source, epoch) {
            Ok(()) => true,
            Err(err) => {
                if crate::paste_queue::is_active()
                    && crate::paste_queue::activation_epoch() == epoch
                {
                    crate::paste_queue::set_error(Some(item.hash.clone()), err);
                }
                false
            }
        };
        if history_stored {
            cleanup_replaced_history_paths(replaced_old, persisted_actual, item, source);
        }
        history_stored || queue_stored
    } else {
        if history_stored {
            cleanup_replaced_history_paths(replaced_old, persisted_actual, item, source);
        }
        history_stored
    }
}

/// 等价命中既有历史记录时的保旧原件更新与完整入队路径。
///
/// 返回 `None` 表示进入 `Immediate` 事务时目标旧行快照 CAS 失配（被并发删除、改路径 P->Q、升级或改来源），
/// 调用方需安全回退至常规新建/精确捕获流程，绝不写回失效旧路径；
/// 返回 `Some(stored)` 表示已在事务内原子更新旧行（置顶并保留 id/pinned/label/tags/原附件）并在队列开启时独立入队。
fn store_equivalent_existing_item(
    item: &Item,
    search_content: &str,
    source: &str,
    app_source: &str,
    app_icon_path: &str,
    context: CaptureContext,
    expected_snapshot: EquivalentRowSnapshot<'_>,
) -> Option<bool> {
    let (history_stored, replaced_old, persisted_actual) = insert_history_item_with_replaced_mode(
        item,
        search_content,
        source,
        app_source,
        app_icon_path,
        None,
        Some(expected_snapshot),
    );
    if !history_stored {
        return None;
    }
    if let Some(epoch) = context.queue_epoch {
        let queue_stored = match crate::paste_queue::capture_item_for_epoch(item, source, epoch) {
            Ok(()) => true,
            Err(err) => {
                if crate::paste_queue::is_active()
                    && crate::paste_queue::activation_epoch() == epoch
                {
                    crate::paste_queue::set_error(Some(item.hash.clone()), err);
                }
                false
            }
        };
        cleanup_replaced_history_paths(replaced_old, persisted_actual, item, source);
        Some(history_stored || queue_stored)
    } else {
        cleanup_replaced_history_paths(replaced_old, persisted_actual, item, source);
        Some(true)
    }
}

pub fn calculate_xxhash64(input: &[u8]) -> String {
    let mut hasher = XxHash64::with_seed(0);
    hasher.write(input);
    format!("{:016x}", hasher.finish())
}

pub(crate) fn is_semantically_blank_text(content: &str) -> bool {
    content.chars().all(|character| {
        character.is_whitespace() || matches!(character, '\0' | '\u{200B}' | '\u{FEFF}')
    })
}

fn normalized_color_text(content: &str) -> Option<&str> {
    let normalized = content.trim_matches(|character: char| {
        character.is_whitespace() || matches!(character, '\0' | '\u{200B}' | '\u{FEFF}')
    });
    color::is_color(normalized).then_some(normalized)
}

fn should_hash_rich_text_by_plain_text(plain_text: &str) -> bool {
    let trimmed = plain_text.trim();
    if is_semantically_blank_text(trimmed) {
        return false;
    }

    let mut visible_chars = 0;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            continue;
        }
        visible_chars += 1;
        if visible_chars > 8 || ch.is_alphanumeric() {
            return false;
        }
    }

    visible_chars > 0
}

fn rich_text_history_hash(
    plain_text: &str,
    html: Option<&[u8]>,
    rtf: Option<&[u8]>,
    png: Option<&[u8]>,
) -> String {
    // Preserve volatile image-backed symbols only for simple unstyled wrappers.
    if let Some(image) = png.filter(|_| {
        should_hash_rich_text_by_plain_text(plain_text)
            && rtf.is_none()
            && html.is_none_or(|bytes| {
                let html = String::from_utf8_lossy(bytes).to_ascii_lowercase();
                html.starts_with("<span ")
                    && !html.contains("style")
                    && !html.contains("class")
                    && html.matches('<').count() == 2
            })
            && !(cfg!(target_os = "windows") && plain_text.contains(['\t', '\r', '\n']))
    }) {
        // Legacy plain keys can already own differently styled HTML. Only
        // ignore volatile wrapper attributes when the image itself is identical.
        let mut key = XxHash64::with_seed(0);
        key.write(b"rich-symbol-v1");
        key.write(&(plain_text.len() as u64).to_le_bytes());
        key.write(plain_text.as_bytes());
        key.write(image);
        return format!("{:016x}", key.finish());
    }

    let mut hasher = XxHash64::with_seed(0);
    hasher.write(plain_text.as_bytes());
    for bytes in [html, rtf, png].into_iter().flatten() {
        hasher.write(bytes);
    }
    format!("{:016x}", hasher.finish())
}

const RICH_CANDIDATES: &str = "SELECT * FROM clipboard
    WHERE preview_content = ?1 AND source GLOB 'vpaste-rich:*' LIMIT 9";

fn standalone_rtf(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && !bytes.split(|&byte| byte == b'\\').any(|part| {
            let word = &part[..part.iter().take_while(|b| b.is_ascii_alphabetic()).count()];
            [
                "pict",
                "object",
                "objdata",
                "bin",
                "shp",
                "NeXTGraphic",
                "datafield",
            ]
            .iter()
            .any(|token| word.eq_ignore_ascii_case(token.as_bytes()))
        })
}

// The preview only narrows the lookup. Require one unambiguous, byte-identical
// text/HTML pair and verify the saved payload against its original history key.
fn compatible_rich_capture(
    hash: &str,
    text: &str,
    preview: &str,
    html: &[u8],
    rtf: Option<&[u8]>,
) -> Option<(String, Option<Vec<u8>>)> {
    if html.is_empty() || is_semantically_blank_text(text) || try_count_by_hash(hash).ok()? != 0 {
        return None;
    }
    let conn = db::try_db().ok()?;
    let mut statement = conn.prepare_cached(RICH_CANDIDATES).ok()?;
    let rows = statement.query_map([preview], read_stored_item).ok()?;
    let mut found = None;
    for (index, row) in rows.enumerate() {
        // Give up on crowded previews instead of doing unbounded attachment I/O.
        if index == 8 {
            return None;
        }
        let row = row.ok()?;
        let meta = rich_meta_from_source(&row.source)?;
        if meta.version != 1
            || !meta.png_path.is_empty()
            || meta.html_path.is_empty()
            || !matches!(row.item_type.as_str(), "Text" | "TextFile" | "Link")
        {
            continue;
        }
        if row.item_type == "TextFile" && !is_path_inside_history_storage(Path::new(&row.content)) {
            return None;
        }
        if plain_text_from_stored_item(&row).ok()? != text {
            continue;
        }
        if !is_path_inside_history_storage(Path::new(&meta.html_path)) {
            return None;
        }
        let budget = crate::clipboard_budget::RICH_CAPTURE_BYTES.checked_sub(text.len())?;
        if history_store::file_len(&meta.html_path).ok()? != html.len() as u64
            || crate::clipboard_budget::read_file_limited(&meta.html_path, html.len()).ok()? != html
        {
            continue;
        }
        if found.is_some()
            || meta.rtf_path.is_empty() != rtf.is_some()
            || rtf.is_some_and(|bytes| !standalone_rtf(bytes))
        {
            return None;
        }
        let saved = if meta.rtf_path.is_empty() {
            None
        } else {
            if !is_path_inside_history_storage(Path::new(&meta.rtf_path)) {
                return None;
            }
            let bytes = crate::clipboard_budget::read_file_limited(
                &meta.rtf_path,
                budget.checked_sub(html.len())?,
            )
            .ok()?;
            if !standalone_rtf(&bytes) {
                return None;
            }
            Some(bytes)
        };
        if rich_text_history_hash(text, Some(html), saved.as_deref(), None) != row.hash {
            return None;
        }
        found = Some((row.hash, saved));
    }
    found
}

/// 等价匹配命中的唯一既有富文本历史记录（含读取时刻完整快照，用于事务内 CAS 防并发改路径写回失效附件）。
struct EquivalentRichMatch {
    expected_id: usize,
    hash: String,
    source: String,
    content: String,
    preview_content: String,
    app_source: String,
    source_bundle_id: String,
    item_type: ItemType,
}

/// 在受限候选集内执行保守白名单富文本等价匹配（Track A-1）。
///
/// 仅在精确哈希查询与既有 `compatible_rich_capture` 均未命中时调用：
/// - 硬门禁：非空白完整纯文本逐字节一致、同源非空身份校验、格式存在集合完全一致、路径受限历史目录、
///   遵守 `RICH_CAPTURE_BYTES` 预算、回读校验旧行原始 `rich_text_history_hash`、若有 `PNG` 需 100% 原始字节相等；
/// - 唯一性护栏：有且仅有 1 条候选命中等价指纹才返回 `Some`，命中 `>= 2` 条或触及 `LIMIT 9` 立即放弃返回 `None`。
#[allow(clippy::too_many_arguments)]
fn equivalent_rich_capture(
    hash: &str,
    text: &str,
    preview: &str,
    html: Option<&[u8]>,
    rtf: Option<&[u8]>,
    png: Option<&[u8]>,
    app_source: &str,
    bundle_id: &str,
) -> Option<EquivalentRichMatch> {
    if is_semantically_blank_text(text)
        || (html.is_none() && rtf.is_none())
        || (app_source.trim().is_empty() && bundle_id.trim().is_empty())
        || try_count_by_hash(hash).ok()? != 0
    {
        return None;
    }

    // 先在纯内存校验并计算新载荷的等价指纹，不满足外部图片或词法护栏时零数据库/磁盘 I/O 直接返回。
    let incoming_fp = rich_equivalence::rich_equivalence_fingerprint(text, html, rtf, png)?;

    let conn = db::try_db().ok()?;
    let mut statement = conn.prepare_cached(RICH_CANDIDATES).ok()?;
    let rows = statement.query_map([preview], read_stored_item).ok()?;
    let mut found: Option<EquivalentRichMatch> = None;

    for (index, row) in rows.enumerate() {
        // 拥挤预览直接放弃，防止无界附件读取放大。
        if index == 8 {
            return None;
        }
        let row = row.ok()?;
        let Some(meta) = rich_meta_from_source(&row.source) else {
            continue;
        };
        if meta.version != 1
            || !matches!(row.item_type.as_str(), "Text" | "TextFile" | "Link")
            || meta.html_path.is_empty() != html.is_none()
            || meta.rtf_path.is_empty() != rtf.is_none()
            || meta.png_path.is_empty() != png.is_none()
        {
            continue;
        }
        if !rich_equivalence::same_trusted_source(
            app_source,
            bundle_id,
            &row.app_source,
            &row.source_metadata.bundle_id,
        ) {
            continue;
        }
        if row.item_type == "TextFile" && !is_path_inside_history_storage(Path::new(&row.content)) {
            continue;
        }
        if (!meta.html_path.is_empty()
            && !is_path_inside_history_storage(Path::new(&meta.html_path)))
            || (!meta.rtf_path.is_empty()
                && !is_path_inside_history_storage(Path::new(&meta.rtf_path)))
            || (!meta.png_path.is_empty()
                && !is_path_inside_history_storage(Path::new(&meta.png_path)))
        {
            continue;
        }
        if plain_text_from_stored_item(&row).ok().as_deref() != Some(text) {
            continue;
        }

        let Some(mut remaining_budget) =
            crate::clipboard_budget::RICH_CAPTURE_BYTES.checked_sub(text.len())
        else {
            continue;
        };

        let old_html = if meta.html_path.is_empty() {
            None
        } else {
            let Ok(bytes) =
                crate::clipboard_budget::read_file_limited(&meta.html_path, remaining_budget)
            else {
                continue;
            };
            remaining_budget = remaining_budget.saturating_sub(bytes.len());
            Some(bytes)
        };
        let old_rtf = if meta.rtf_path.is_empty() {
            None
        } else {
            let Ok(bytes) =
                crate::clipboard_budget::read_file_limited(&meta.rtf_path, remaining_budget)
            else {
                continue;
            };
            remaining_budget = remaining_budget.saturating_sub(bytes.len());
            Some(bytes)
        };
        let old_png = if meta.png_path.is_empty() {
            None
        } else {
            // 若存在伴随 PNG，提前核对长度并要求原始字节 100% 相等。
            let expected_png = png?;
            if history_store::file_len(&meta.png_path).ok() != Some(expected_png.len() as u64)
                || expected_png.len() > remaining_budget
            {
                continue;
            }
            let Ok(bytes) =
                crate::clipboard_budget::read_file_limited(&meta.png_path, expected_png.len())
            else {
                continue;
            };
            if bytes.as_slice() != expected_png {
                continue;
            }
            Some(bytes)
        };

        // 核验旧行磁盘附件完整性与原始历史主键一致，防止复用已损坏或错位附件。
        if rich_text_history_hash(
            text,
            old_html.as_deref(),
            old_rtf.as_deref(),
            old_png.as_deref(),
        ) != row.hash
        {
            continue;
        }

        let Some(old_fp) = rich_equivalence::rich_equivalence_fingerprint(
            text,
            old_html.as_deref(),
            old_rtf.as_deref(),
            old_png.as_deref(),
        ) else {
            continue;
        };
        if old_fp != incoming_fp
            && !(bundle_id.eq_ignore_ascii_case("com.microsoft.Word")
                && row
                    .source_metadata
                    .bundle_id
                    .eq_ignore_ascii_case(bundle_id)
                && rich_equivalence::word_added_copy_bookmark(
                    html,
                    rtf,
                    old_html.as_deref(),
                    old_rtf.as_deref(),
                ) == Some(true))
        {
            continue;
        }

        // 候选集中出现 >= 2 条等价匹配时存在歧义，立即放弃合并。
        if found.is_some() {
            return None;
        }
        let Ok(item_type) = ItemType::from_str(&row.item_type) else {
            continue;
        };
        found = Some(EquivalentRichMatch {
            expected_id: row.id,
            hash: row.hash,
            source: row.source,
            content: row.content,
            preview_content: row.preview_content,
            app_source: row.app_source,
            source_bundle_id: row.source_metadata.bundle_id,
            item_type,
        });
    }

    found
}

fn rich_format_storage_key(
    hash: &str,
    html: Option<&[u8]>,
    rtf: Option<&[u8]>,
    png: Option<&[u8]>,
    queue_only: bool,
) -> String {
    if !queue_only {
        return hash.to_string();
    }

    let mut hasher = XxHash64::with_seed(0);
    hasher.write(b"paste-queue-rich-format-v1");
    for bytes in [html, rtf, png] {
        let bytes = bytes.unwrap_or_default();
        hasher.write(&(bytes.len() as u64).to_le_bytes());
        hasher.write(bytes);
    }
    format!("{hash}.queue.{:016x}", hasher.finish())
}

pub fn insert_text(content: String) {
    let _ = insert_text_from_app(content, "", "");
}

pub fn insert_text_from_app(
    content: String,
    app_source: &str,
    app_icon_path: &str,
) -> Option<String> {
    insert_text_from_app_impl(content, app_source, app_icon_path, false.into())
}

pub fn insert_rich_text_from_app(
    plain_text: String,
    html: Option<Vec<u8>>,
    rtf: Option<Vec<u8>>,
    png: Option<Vec<u8>>,
    app_source: &str,
    app_icon_path: &str,
) -> Option<String> {
    insert_rich_text_from_app_impl(
        plain_text,
        html,
        rtf,
        png,
        app_source,
        app_icon_path,
        false.into(),
    )
}

pub fn capture_text_from_app(
    content: String,
    app_source: &str,
    app_icon_path: &str,
    context: impl Into<CaptureRequest>,
) -> Option<String> {
    insert_text_from_app_impl(content, app_source, app_icon_path, context.into())
}

pub fn capture_rich_text_from_app(
    plain_text: String,
    html: Option<Vec<u8>>,
    rtf: Option<Vec<u8>>,
    png: Option<Vec<u8>>,
    app_source: &str,
    app_icon_path: &str,
    context: impl Into<CaptureRequest>,
) -> Option<String> {
    insert_rich_text_from_app_impl(
        plain_text,
        html,
        rtf,
        png,
        app_source,
        app_icon_path,
        context.into(),
    )
}

fn insert_rich_text_from_app_impl(
    plain_text: String,
    html: Option<Vec<u8>>,
    mut rtf: Option<Vec<u8>>,
    png: Option<Vec<u8>>,
    app_source: &str,
    app_icon_path: &str,
    request: CaptureRequest,
) -> Option<String> {
    let _cleanup = crate::auto_cleanup::pause();
    let payload_bytes = plain_text
        .len()
        .saturating_add(html.as_ref().map(Vec::len).unwrap_or(0))
        .saturating_add(rtf.as_ref().map(Vec::len).unwrap_or(0))
        .saturating_add(png.as_ref().map(Vec::len).unwrap_or(0));
    if plain_text.len() > crate::clipboard_budget::TEXT_CAPTURE_BYTES
        || payload_bytes > crate::clipboard_budget::RICH_CAPTURE_BYTES
    {
        error!(
            "skip oversized rich clipboard payload: {} bytes",
            payload_bytes
        );
        return None;
    }
    if let Some(normalized_color) = normalized_color_text(&plain_text) {
        return insert_text_from_app_impl(
            normalized_color.to_string(),
            app_source,
            app_icon_path,
            request,
        );
    }

    let normalized_plain_text = plain_text.trim();
    let link_url = (!normalized_plain_text.is_empty()
        && convert_type(normalized_plain_text) == ItemType::Link)
        .then(|| normalized_plain_text.to_string());

    let preview_content: String = plain_text.chars().take(CARD_TEXT_PREVIEW_CHARS).collect();
    let original_hash =
        rich_text_history_hash(&plain_text, html.as_deref(), rtf.as_deref(), png.as_deref());
    let mut hash = original_hash.clone();
    let mut upgrade_from = None;
    let had_rtf = rtf.is_some();
    if let Some(html) = html.as_deref().filter(|_| png.is_none()) {
        match compatible_rich_capture(&hash, &plain_text, &preview_content, html, rtf.as_deref()) {
            Some((existing, Some(saved))) => {
                hash = existing;
                rtf = Some(saved);
            }
            Some((existing, None)) => upgrade_from = Some(existing),
            None => {}
        }
    }
    // 仅在精确哈希与单侧缺 RTF 兼容均未命中时，执行保守白名单等价匹配（保旧原件复用 + 完整事务更新与入队）。
    if upgrade_from.is_none() && hash == original_hash {
        if let Some(matched) = equivalent_rich_capture(
            &hash,
            &plain_text,
            &preview_content,
            html.as_deref(),
            rtf.as_deref(),
            png.as_deref(),
            app_source,
            &request.source_metadata.bundle_id,
        ) {
            let existing_hash = matched.hash.clone();
            let expected_snapshot = EquivalentRowSnapshot {
                id: matched.expected_id,
                hash: &matched.hash,
                source: &matched.source,
                content: &matched.content,
                app_source: &matched.app_source,
                source_bundle_id: &matched.source_bundle_id,
            };
            let item = Item {
                id: 0,
                content: matched.content.clone(),
                preview_content: matched.preview_content.clone(),
                text_content: String::new(),
                rich_html: String::new(),
                app_source: app_source.to_string(),
                app_icon_path: app_icon_path.to_string(),
                source_metadata: request.source_metadata.clone(),
                hash: existing_hash.clone(),
                title_color: String::new(),
                item_type: matched.item_type,
                time: request.context.time,
                search_index: 1,
                label: 0,
                pinned: false,
                pinned_at: 0,
                tags: Vec::new(),
            };
            if let Some(stored) = store_equivalent_existing_item(
                &item,
                &plain_text,
                &matched.source,
                app_source,
                app_icon_path,
                request.context,
                expected_snapshot,
            ) {
                return stored.then_some(existing_hash);
            }
            // 若旧行在进入事务前被并发删除或被并发改写 source(P->Q)/hash/content/来源，
            // 快照 CAS 失配后平滑回落到下方常规新建/精确捕获流程，绝不写回失效旧路径。
        }
    }
    let storage_key = rich_format_storage_key(
        &hash,
        html.as_deref(),
        rtf.as_deref(),
        png.as_deref(),
        request.context.queue_epoch.is_some(),
    );
    let mut created_files = NewlyCreatedFilesGuard::new();
    let mut save_attachment = |bytes: Option<&Vec<u8>>, ext: &str| -> Result<String, String> {
        let Some(bytes) = bytes else {
            return Ok(String::new());
        };
        let persisted = save_rich_format_to_disk(bytes, &storage_key, ext)?;
        created_files.track(&persisted);
        Ok(persisted.into_path())
    };
    let html_path = match save_attachment(html.as_ref(), "cf_html") {
        Ok(path) => path,
        Err(err) => {
            error!("保存富文本 HTML 附件失败，中止本次入库: {err}");
            return None;
        }
    };
    let rtf_path = match save_attachment(rtf.as_ref(), "rtf") {
        Ok(path) => path,
        Err(err) => {
            error!("保存富文本 RTF 附件失败，清理未入库附件并中止: {err}");
            return None;
        }
    };
    let png_path = match save_attachment(png.as_ref(), "png") {
        Ok(path) => path,
        Err(err) => {
            error!("保存富文本 PNG 附件失败，清理未入库附件并中止: {err}");
            return None;
        }
    };
    let meta = RichClipboardMeta {
        version: 1,
        html_path,
        rtf_path,
        png_path,
    };
    // Never replace a valid row if writing its richer attachments failed.
    if upgrade_from.is_some() || had_rtf != rtf.is_some() {
        for (path, bytes) in [
            (&meta.html_path, html.as_deref()?),
            (&meta.rtf_path, rtf.as_deref()?),
        ] {
            if crate::clipboard_budget::read_file_limited(path, bytes.len()).ok()
                != Some(bytes.to_vec())
            {
                return None;
            }
        }
    }
    let source = format!(
        "{}{}",
        RICH_META_PREFIX,
        serde_json::to_string(&meta).unwrap_or_default()
    );
    let (content, item_type) = if plain_text.len() > LARGE_TEXT_THRESHOLD_BYTES {
        let persisted = save_captured_data(plain_text.as_bytes(), &hash)?;
        created_files.track(&persisted);
        (persisted.into_path(), ItemType::TextFile)
    } else if let Some(url) = link_url {
        (url, ItemType::Link)
    } else {
        (plain_text.clone(), convert_type(&plain_text))
    };
    let item = Item {
        id: 0,
        content,
        preview_content,
        text_content: String::new(),
        rich_html: String::new(),
        app_source: app_source.to_string(),
        app_icon_path: app_icon_path.to_string(),
        source_metadata: request.source_metadata.clone(),
        hash,
        title_color: String::new(),
        item_type,
        time: request.context.time,
        search_index: 1,
        label: 0,
        pinned: false,
        pinned_at: 0,
        tags: Vec::new(),
    };
    let hash = item.hash.clone();
    let stored = store_captured_item(
        &item,
        &plain_text,
        &source,
        app_source,
        app_icon_path,
        request.context,
        upgrade_from.as_deref(),
    );
    if stored {
        created_files.commit();
        Some(hash)
    } else {
        None
    }
}

pub(crate) fn insert_test_room_rich_text(
    hash: String,
    plain_text: String,
    html: Vec<u8>,
    app_source: &str,
    time: u64,
) {
    let _cleanup = crate::auto_cleanup::pause();
    let Ok(html_file) = save_rich_format_to_disk(&html, &hash, "html") else {
        return;
    };
    let html_path = html_file.into_path();
    let meta = RichClipboardMeta {
        version: 1,
        html_path,
        rtf_path: String::new(),
        png_path: String::new(),
    };
    let source = format!(
        "{}{}",
        RICH_META_PREFIX,
        serde_json::to_string(&meta).unwrap_or_default()
    );
    let preview_content = plain_text.chars().take(CARD_TEXT_PREVIEW_CHARS).collect();
    let (content, item_type) = if plain_text.len() > LARGE_TEXT_THRESHOLD_BYTES {
        let Some(persisted) = save_captured_data(plain_text.as_bytes(), &hash) else {
            return;
        };
        (persisted.into_path(), ItemType::TextFile)
    } else {
        (plain_text.clone(), ItemType::Text)
    };
    let item = Item {
        id: 0,
        content,
        preview_content,
        text_content: String::new(),
        rich_html: String::new(),
        app_source: app_source.to_string(),
        app_icon_path: String::new(),
        source_metadata: SourceMetadata::default(),
        hash,
        title_color: String::new(),
        item_type,
        time,
        search_index: 1,
        label: 0,
        pinned: false,
        pinned_at: 0,
        tags: Vec::new(),
    };
    let _ = insert_with_source_and_app(&item, &plain_text, &source, app_source, "");
}

fn insert_text_from_app_impl(
    content: String,
    app_source: &str,
    app_icon_path: &str,
    request: CaptureRequest,
) -> Option<String> {
    let _cleanup = crate::auto_cleanup::pause();
    if is_semantically_blank_text(&content) {
        return None;
    }
    if content.len() > crate::clipboard_budget::TEXT_CAPTURE_BYTES {
        error!(
            "skip oversized text clipboard payload: {} bytes",
            content.len()
        );
        return None;
    }
    let normalized_color = normalized_color_text(&content).map(str::to_string);
    let content = normalized_color.unwrap_or(content);
    let hash = calculate_xxhash64(content.as_bytes());
    let preview_content = content.chars().take(CARD_TEXT_PREVIEW_CHARS).collect();
    let mut created_files = NewlyCreatedFilesGuard::new();
    let (stored_content, item_type) = if content.len() > LARGE_TEXT_THRESHOLD_BYTES {
        let persisted = save_captured_data(content.as_bytes(), &hash)?;
        created_files.track(&persisted);
        (persisted.into_path(), ItemType::TextFile)
    } else {
        (content.clone(), convert_type(&content))
    };

    let item = Item {
        id: 0,
        content: stored_content,
        preview_content,
        text_content: String::from(""),
        rich_html: String::new(),
        app_source: app_source.to_string(),
        app_icon_path: app_icon_path.to_string(),
        source_metadata: request.source_metadata.clone(),
        hash,
        title_color: String::from(""),
        item_type,
        time: request.context.time,
        search_index: 1,
        label: 0,
        pinned: false,
        pinned_at: 0,
        tags: Vec::new(),
    };
    let hash = item.hash.clone();
    let stored = store_captured_item(
        &item,
        &content,
        "",
        app_source,
        app_icon_path,
        request.context,
        None,
    );
    if stored {
        created_files.commit();
        Some(hash)
    } else {
        None
    }
}

#[allow(dead_code)]
pub fn insert_image_with_text_and_app(
    content: &Vec<u8>,
    text_content: &str,
    app_source: &str,
    app_icon_path: &str,
) -> Option<String> {
    insert_image_with_text_and_app_impl(
        content,
        text_content,
        app_source,
        app_icon_path,
        false.into(),
        None,
    )
}

pub fn capture_image_with_text_and_app(
    content: &Vec<u8>,
    text_content: &str,
    app_source: &str,
    app_icon_path: &str,
    context: impl Into<CaptureRequest>,
) -> Option<String> {
    insert_image_with_text_and_app_impl(
        content,
        text_content,
        app_source,
        app_icon_path,
        context.into(),
        None,
    )
}

/// 采集图片入库并复用采集阶段已完成的一次性 `GifInspection`，消除采集→预热多轮重复逐帧扫描。
pub(crate) fn capture_image_with_text_and_app_with_gif_inspection(
    content: &Vec<u8>,
    text_content: &str,
    app_source: &str,
    app_icon_path: &str,
    context: impl Into<CaptureRequest>,
    gif_inspection: Option<crate::gif_inspect::GifInspection>,
) -> Option<String> {
    insert_image_with_text_and_app_impl(
        content,
        text_content,
        app_source,
        app_icon_path,
        context.into(),
        gif_inspection,
    )
}

fn insert_image_with_text_and_app_impl(
    content: &Vec<u8>,
    text_content: &str,
    app_source: &str,
    app_icon_path: &str,
    request: CaptureRequest,
    gif_inspection: Option<crate::gif_inspect::GifInspection>,
) -> Option<String> {
    let _cleanup = crate::auto_cleanup::pause();
    if content.len() > crate::clipboard_budget::IMAGE_SOURCE_BYTES {
        error!(
            "skip oversized image clipboard payload: {} bytes",
            content.len()
        );
        return None;
    }
    let hash = calculate_xxhash64(content);
    let mut created_files = NewlyCreatedFilesGuard::new();
    let persisted = save_captured_data(content, &hash)?;
    created_files.track(&persisted);
    let path = persisted.into_path();
    if let Err(err) = crate::media_resources::prepare_captured_card_with_gif_inspection(
        &path,
        Some(content),
        gif_inspection.map(Ok),
    ) {
        error!("Failed to prepare captured image thumbnail: {err}");
    }
    let item = Item {
        id: 0,
        content: path,
        preview_content: String::from(""),
        text_content: text_content.to_string(),
        rich_html: String::new(),
        app_source: app_source.to_string(),
        app_icon_path: app_icon_path.to_string(),
        source_metadata: request.source_metadata.clone(),
        hash,
        title_color: String::from(""),
        item_type: ItemType::Image,
        time: request.context.time,
        search_index: 1,
        label: 0,
        pinned: false,
        pinned_at: 0,
        tags: Vec::new(),
    };
    let hash = item.hash.clone();
    let saved = store_captured_item(
        &item,
        text_content,
        text_content,
        app_source,
        app_icon_path,
        request.context,
        None,
    );
    if saved {
        created_files.commit();
        crate::image_ocr::captured(&hash);
        Some(hash)
    } else {
        None
    }
}

pub fn capture_file_from_app(
    content: &Vec<String>,
    app_source: &str,
    app_icon_path: &str,
    context: impl Into<CaptureRequest>,
) -> Option<String> {
    insert_file_from_app_impl(content, app_source, app_icon_path, context.into())
}

fn insert_file_from_app_impl(
    content: &Vec<String>,
    app_source: &str,
    app_icon_path: &str,
    request: CaptureRequest,
) -> Option<String> {
    let _cleanup = crate::auto_cleanup::pause();
    if let [path] = content.as_slice() {
        let extension = Path::new(path)
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        if crate::is_image_preview_extension(extension) && Path::new(path).is_file() {
            if let Err(err) = crate::media_resources::prepare_captured_card(path, None) {
                error!("Failed to prepare captured image-file thumbnail: {err}");
            }
        }
    }
    let content = serde_json::to_string(content).unwrap();
    let hash = calculate_xxhash64(&content.clone().into_bytes());
    let item = Item {
        id: 0,
        content: content.clone(),
        hash,
        preview_content: content.clone(),
        text_content: String::from(""),
        rich_html: String::new(),
        app_source: app_source.to_string(),
        app_icon_path: app_icon_path.to_string(),
        source_metadata: request.source_metadata.clone(),
        title_color: "".to_string(),
        item_type: ItemType::File,
        time: request.context.time,
        search_index: 1,
        label: 0,
        pinned: false,
        pinned_at: 0,
        tags: Vec::new(),
    };
    let hash = item.hash.clone();
    store_captured_item(
        &item,
        &content,
        "",
        app_source,
        app_icon_path,
        request.context,
        None,
    )
    .then_some(hash)
}
fn native_path_string(path: &Path) -> String {
    let value = path.to_string_lossy().into_owned();
    #[cfg(target_os = "windows")]
    {
        return value.replace('/', "\\");
    }
    #[cfg(not(target_os = "windows"))]
    value
}

fn data_dir() -> PathBuf {
    PathBuf::from(history_storage_dir()).join("data")
}

fn rich_formats_dir() -> PathBuf {
    PathBuf::from(history_storage_dir()).join("rich_formats")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PersistedFile {
    Created(String),
    Reused(String),
}

impl PersistedFile {
    pub(crate) fn into_path(self) -> String {
        match self {
            Self::Created(path) | Self::Reused(path) => path,
        }
    }

    fn created_path(&self) -> Option<PathBuf> {
        match self {
            Self::Created(path) => Some(PathBuf::from(path)),
            Self::Reused(_) => None,
        }
    }
}

/// 追踪本次写入链路中真正新建的内部附件文件；若中途失败或未提交，
/// 在 Drop 时通过 `delete_unreferenced_internal_paths` 安全回滚回收孤儿文件，
/// 避免并发场景下误删已被其他记录复用入库的共享文件。
struct NewlyCreatedFilesGuard {
    paths: HashSet<PathBuf>,
    committed: bool,
}

impl NewlyCreatedFilesGuard {
    fn new() -> Self {
        Self {
            paths: HashSet::new(),
            committed: false,
        }
    }

    fn track(&mut self, persisted: &PersistedFile) {
        if let Some(path) = persisted.created_path() {
            self.paths.insert(path);
        }
    }

    fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for NewlyCreatedFilesGuard {
    fn drop(&mut self) {
        if !self.committed && !self.paths.is_empty() {
            delete_unreferenced_internal_paths(std::mem::take(&mut self.paths));
        }
    }
}

fn persist_file_atomically(
    dir: &Path,
    file_path: &Path,
    data: &[u8],
) -> Result<PersistedFile, String> {
    use std::io::Write;

    if data.is_empty() {
        return Err("cannot persist empty clipboard payload".to_string());
    }
    if let Ok(meta) = fs::metadata(file_path) {
        if meta.is_file() && meta.len() > 0 {
            return Ok(PersistedFile::Reused(native_path_string(file_path)));
        }
    }
    fs::create_dir_all(dir)
        .map_err(|error| format!("failed to create storage directory: {error}"))?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)
        .map_err(|error| format!("failed to create temp file: {error}"))?;
    temp.write_all(data)
        .map_err(|error| format!("failed to write temp file: {error}"))?;
    match temp.persist_noclobber(file_path) {
        Ok(_) => Ok(PersistedFile::Created(native_path_string(file_path))),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            match fs::metadata(file_path) {
                Ok(meta) if meta.is_file() && meta.len() > 0 => {
                    Ok(PersistedFile::Reused(native_path_string(file_path)))
                }
                Ok(meta) if meta.is_file() && meta.len() == 0 => {
                    // 历史遗留 0 字节占位文件：使用同目录临时文件原子覆盖修复。
                    error.file.persist(file_path).map_err(|err| {
                        format!("failed to atomically replace zero-byte file: {}", err.error)
                    })?;
                    Ok(PersistedFile::Created(native_path_string(file_path)))
                }
                _ => Err(format!(
                    "failed to persist file atomically: {}",
                    error.error
                )),
            }
        }
        Err(error) => Err(format!(
            "failed to persist file atomically: {}",
            error.error
        )),
    }
}

fn save_rich_format_to_disk(
    data: &[u8],
    hash: &str,
    extension: &str,
) -> Result<PersistedFile, String> {
    let dir = rich_formats_dir();
    let file_path = dir.join(format!("{}.{}", hash, extension));
    persist_file_atomically(&dir, &file_path, data)
}

fn save_to_disk_persisted(data: &[u8], hash: &str) -> Result<PersistedFile, String> {
    let dir = data_dir();
    let path = dir.join(hash);
    persist_file_atomically(&dir, &path, data)
}

fn save_captured_data(data: &[u8], hash: &str) -> Option<PersistedFile> {
    save_to_disk_persisted(data, hash)
        .map_err(|error| error!("Failed to store captured clipboard file: {error}"))
        .ok()
}

pub(crate) fn save_to_disk(data: &[u8], hash: &str) -> Result<String, String> {
    save_to_disk_persisted(data, hash).map(PersistedFile::into_path)
}

#[cfg(test)]
mod link_preview_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    #[test]
    fn long_relative_ranges_include_history_without_underflow() {
        let filter = parse_search_filter(
            r#"__filter:{"mode":"custom","relative_amount":1000,"relative_unit":"month"}"#,
        );
        let (_, params) = build_filter_query(&filter, HistoryCursor::default(), 10);
        // 四维行值游标 (pinned, pinned_at, time, id) < (?, ?, ?, ?) 占前 4 个参数，relative cutoff 位于 params[4]。
        assert_eq!(params[4], Value::Integer(0));
    }

    #[test]
    fn native_history_previews_use_bounded_copy_content_and_human_readable_titles() {
        assert_eq!(
            history_preview_text(&ItemType::Text, "full text", "short preview"),
            "short preview"
        );
        assert_eq!(
            history_preview_text(
                &ItemType::Link,
                "https://example.com|||/tmp/icon.png|||Example page|||icon",
                "",
            ),
            "Example page"
        );
        let path = std::env::temp_dir().join("report.pdf");
        let files = serde_json::to_string(&[path.to_string_lossy()]).unwrap();
        assert_eq!(
            history_preview_text(&ItemType::File, &files, ""),
            "report.pdf"
        );
        assert_eq!(history_preview_text(&ItemType::Image, "", ""), "");
    }

    #[test]
    fn link_preview_rejects_explicit_local_or_ip_urls() {
        for url in [
            "https://printer.local/status",
            "https://service.localhost/run",
            "https://api.internal/action",
            "https://127.0.0.1/run",
            "http://example.com/redirect",
        ] {
            assert!(!is_previewable_domain_link(url), "accepted {url}");
        }
        assert!(is_previewable_domain_link("https://example.com/page"));
    }

    fn dominant_color_for_test_image(image: image::RgbaImage) -> Option<String> {
        let root = tempfile::tempdir().unwrap();
        let icon_path = root.path().join("app-icon.png");
        image.save(&icon_path).unwrap();
        calculate_dominant_color(icon_path.to_str().unwrap())
    }

    fn seed_shared_link_preview(app_data: &tempfile::TempDir, old_time: u64) -> PathBuf {
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        let config = crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        };
        crate::config::save(config);
        crate::clipboard::db::init();

        let preview_path = data_dir().join("shared-link-preview");
        history_store::write_file(&preview_path, b"shared preview").unwrap();
        let conn = db();
        for (hash, time, url) in [
            ("old-link", old_time, "https://example.com/old"),
            (
                "new-link",
                current_timestamp_millis(),
                "https://example.com/new",
            ),
        ] {
            let content = format!("{url}|||{}|||Example|||icon", preview_path.display());
            conn.execute(
                "insert into clipboard(
                    hash, time, content, preview_content, item_type, search_index, source,
                    app_source, app_icon_path, title_color, icon, label
                 ) values(?1, ?2, ?3, ?3, 'Link', 1, '', '', '', '', '', 0)",
                params![hash, time as i64, content.clone()],
            )
            .unwrap();
        }
        preview_path
    }

    fn reset_test_storage_config() {
        engine::shutdown_runtime_for_tests();
        crate::config::save(crate::config::Config::default());
    }

    #[test]
    fn queue_capture_is_saved_to_history_without_duplicating_a_preexisting_item() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        let config = crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        };
        crate::config::save(config);
        crate::clipboard::db::init();
        crate::paste_queue::set_active(false);

        let existing = "visible before queue".to_string();
        let existing_hash = insert_text_from_app(existing.clone(), "ExistingApp", "").unwrap();

        crate::paste_queue::set_active(true);
        let repeated_hash = capture_text_from_app(existing, "ExistingApp", "", true).unwrap();
        let queued_content = "captured for queue and history".to_string();
        let queued_hash = capture_text_from_app(queued_content, "QueueApp", "", true).unwrap();

        let visible_items = search("", 0, 0, 10, "__all").unwrap().list;
        let queue_search = search("captured for queue", 0, 0, 10, "__all")
            .unwrap()
            .list;
        let history_queue_item = try_get_by_hash(&queued_hash);
        let queue_item = crate::paste_queue::item(&queued_hash).unwrap();
        let queue_hashes = crate::paste_queue::ordered_hashes().unwrap();
        let app_sources = recent_app_sources(1).unwrap();

        crate::paste_queue::set_active(false);
        let queue_hashes_after_close = crate::paste_queue::ordered_hashes().unwrap();

        crate::paste_queue::clear().unwrap();
        reset_test_storage_config();

        assert_eq!(repeated_hash, existing_hash);
        assert_eq!(visible_items.len(), 2);
        assert_eq!(visible_items[0].hash, queued_hash);
        assert_eq!(queue_search.len(), 1);
        assert!(history_queue_item.is_some());
        assert!(queue_item.is_some(), "queued data must remain pasteable");
        assert_eq!(
            queue_hashes,
            vec![repeated_hash.clone(), queued_hash.clone()]
        );
        assert_eq!(app_sources, vec!["QueueApp", "ExistingApp"]);
        assert!(queue_hashes_after_close.is_empty());
    }

    #[test]
    fn dominant_color_prefers_a_large_representative_area_over_a_small_vivid_accent() {
        let mut image = image::RgbaImage::from_pixel(40, 40, image::Rgba([210, 210, 210, 255]));
        for pixel in image.pixels_mut().take(400) {
            *pixel = image::Rgba([168, 223, 233, 255]);
        }
        for pixel in image.pixels_mut().skip(400).take(120) {
            *pixel = image::Rgba([239, 190, 10, 255]);
        }

        assert_eq!(
            dominant_color_for_test_image(image),
            Some("rgb(168, 223, 233)".to_string())
        );
    }

    #[test]
    fn dominant_color_prefers_saturation_when_the_second_area_reaches_ninety_percent() {
        let mut image = image::RgbaImage::from_pixel(40, 40, image::Rgba([210, 210, 210, 255]));
        for pixel in image.pixels_mut().take(800) {
            *pixel = image::Rgba([179, 209, 250, 255]);
        }
        for pixel in image.pixels_mut().skip(800).take(720) {
            *pixel = image::Rgba([51, 136, 255, 255]);
        }

        assert_eq!(
            dominant_color_for_test_image(image),
            Some("rgb(51, 136, 255)".to_string())
        );
    }

    #[test]
    fn dominant_color_keeps_the_larger_area_when_the_second_is_below_ninety_percent() {
        let mut image = image::RgbaImage::from_pixel(50, 50, image::Rgba([210, 210, 210, 255]));
        for pixel in image.pixels_mut().take(1000) {
            *pixel = image::Rgba([179, 209, 250, 255]);
        }
        for pixel in image.pixels_mut().skip(1000).take(850) {
            *pixel = image::Rgba([51, 136, 255, 255]);
        }

        assert_eq!(
            dominant_color_for_test_image(image),
            Some("rgb(179, 209, 250)".to_string())
        );
    }

    #[test]
    fn dominant_color_does_not_promote_a_more_saturated_third_place_bucket() {
        let mut image = image::RgbaImage::from_pixel(60, 60, image::Rgba([210, 210, 210, 255]));
        for pixel in image.pixels_mut().take(1000) {
            *pixel = image::Rgba([230, 63, 50, 255]);
        }
        for pixel in image.pixels_mut().skip(1000).take(960) {
            *pixel = image::Rgba([36, 149, 67, 255]);
        }
        for pixel in image.pixels_mut().skip(1960).take(810) {
            *pixel = image::Rgba([251, 196, 35, 255]);
        }

        assert_eq!(
            dominant_color_for_test_image(image),
            Some("rgb(230, 63, 50)".to_string())
        );
    }

    #[test]
    fn bundled_chrome_and_figma_icons_keep_area_first_brand_colors() {
        let chrome =
            image::load_from_memory(include_bytes!("../../icons/source/app-sources/chrome.png"))
                .unwrap()
                .to_rgba8();
        let figma =
            image::load_from_memory(include_bytes!("../../icons/source/app-sources/figma.png"))
                .unwrap()
                .to_rgba8();

        assert_eq!(
            dominant_color_for_test_image(chrome),
            Some("rgb(230, 63, 50)".to_string())
        );
        assert_eq!(
            dominant_color_for_test_image(figma),
            Some("rgb(255, 55, 55)".to_string())
        );
    }

    #[test]
    fn dominant_color_is_stable_when_multiple_top_areas_are_equal() {
        let mut image = image::RgbaImage::from_pixel(40, 40, image::Rgba([210, 210, 210, 255]));
        for pixel in image.pixels_mut().take(400) {
            *pixel = image::Rgba([135, 79, 255, 255]);
        }
        for pixel in image.pixels_mut().skip(400).take(400) {
            *pixel = image::Rgba([255, 114, 55, 255]);
        }
        for pixel in image.pixels_mut().skip(800).take(400) {
            *pixel = image::Rgba([255, 55, 55, 255]);
        }

        for _ in 0..64 {
            assert_eq!(
                dominant_color_for_test_image(image.clone()),
                Some("rgb(255, 55, 55)".to_string())
            );
        }
    }

    #[test]
    fn dominant_color_ignores_a_tiny_accent_on_an_otherwise_neutral_icon() {
        let mut image = image::RgbaImage::from_pixel(40, 40, image::Rgba([210, 210, 210, 255]));
        for pixel in image.pixels_mut().take(20) {
            *pixel = image::Rgba([230, 20, 40, 255]);
        }

        assert_eq!(dominant_color_for_test_image(image), None);
    }

    #[test]
    fn dominant_color_preserves_solid_app_brand_colors() {
        for (color, expected) in [
            ([6, 199, 98, 255], "rgb(6, 199, 98)"),
            ([255, 207, 73, 255], "rgb(255, 207, 73)"),
        ] {
            let image = image::RgbaImage::from_pixel(20, 20, image::Rgba(color));
            assert_eq!(
                dominant_color_for_test_image(image),
                Some(expected.to_string())
            );
        }
    }

    fn seed_search_history(total: usize, content_for_index: impl Fn(usize) -> String) {
        crate::clipboard::db::init();
        let mut conn = db();
        let transaction = conn.transaction().unwrap();
        {
            let mut statement = transaction
                .prepare(
                    "
                    insert into clipboard(
                        hash, time, content, preview_content, item_type, search_index, source,
                        app_source, app_icon_path, title_color, icon, label
                    )
                    values(?1, ?2, ?3, ?3, ?4, 1, ?3, '', '', '', '', 0)
                    ",
                )
                .unwrap();
            for index in 0..total {
                statement
                    .execute(params![
                        format!("search-test-{index}"),
                        (total - index) as i64,
                        content_for_index(index),
                        ItemType::Text.to_string(),
                    ])
                    .unwrap();
            }
        }
        transaction.commit().unwrap();
    }

    #[test]
    fn rich_styles_keep_distinct_history_and_queue_attachments() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        crate::clipboard::db::init();
        let tag = create_tag("star").unwrap();
        for order in [[0, 1], [1, 0]] {
            let html = [
                format!("<b style='color:red' id='{}'>★</b>", order[0]),
                format!("<a href='https://example.org/{}'>★</a>", order[0]),
            ];
            let capture = |i: usize, queue| {
                capture_rich_text_from_app(
                    "★".into(),
                    Some(html[i].as_bytes().to_vec()),
                    None,
                    None,
                    "",
                    "",
                    queue,
                )
                .unwrap()
            };
            let first = capture(order[0], false);
            set_favorite(&first, true).unwrap();
            set_pin(&first, true).unwrap();
            assign_tag(&first, tag.id).unwrap();
            let second = capture(order[1], false);
            assert_ne!(first, second);
            assert_eq!(capture(order[0], false), first);
            assert_eq!(capture(order[1], false), second);
            assert_ne!(first, calculate_xxhash64("★".as_bytes()));
            let row = try_get_by_hash(&first).unwrap();
            assert!(row.pinned && row.label == 1 && row.tags[0].id == tag.id);
            assert!(!try_get_by_hash(&second).unwrap().pinned);
            for (key, i) in [(&first, order[0]), (&second, order[1])] {
                let meta = rich_clipboard_meta(key).unwrap();
                assert_eq!(
                    crate::prepare_rich_formats("★", &meta).unwrap()[0].1,
                    html[i].as_bytes()
                );
                assert!(try_get_by_hash(key).unwrap().rich_html.contains(if i == 0 {
                    "color:red"
                } else {
                    "example.org"
                }));
            }
            crate::paste_queue::set_active(true);
            for i in order {
                let key = capture(i, true);
                assert_eq!(&key, if i == order[0] { &first } else { &second });
                let meta = crate::paste_queue::rich_clipboard_meta(&key).unwrap();
                assert_eq!(
                    history_store::read_file(meta.html_path).unwrap(),
                    html[i].as_bytes()
                );
            }
            crate::paste_queue::set_active(false);
            for (key, i) in [(&first, order[0]), (&second, order[1])] {
                let meta = rich_clipboard_meta(key).unwrap();
                assert_eq!(
                    history_store::read_file(meta.html_path).unwrap(),
                    html[i].as_bytes()
                );
            }
        }
        reset_test_storage_config();
    }

    #[test]
    fn rich_styles_legacy_symbol_and_distinct_pixels() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let temp = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(temp.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config {
            storage_dir: temp.path().to_string_lossy().into_owned(),
            ..Default::default()
        });
        crate::clipboard::db::init();
        let old = calculate_xxhash64("★".as_bytes());
        let bold = "<b>★</b>".as_bytes();
        insert_test_room_rich_text(old.clone(), "★".into(), bold.to_vec(), "", 1);
        let mut meta = rich_clipboard_meta(&old).unwrap();
        meta.html_path = save_rich_format_to_disk(bold, &old, "cf_html")
            .unwrap()
            .into_path();
        db().execute(
            "UPDATE clipboard SET source=?1 WHERE hash=?2",
            rusqlite::params![
                format!(
                    "{RICH_META_PREFIX}{}",
                    serde_json::to_string(&meta).unwrap()
                ),
                old
            ],
        )
        .unwrap();
        let tag = create_tag("legacy").unwrap();
        set_favorite(&old, true).unwrap();
        set_pin(&old, true).unwrap();
        assign_tag(&old, tag.id).unwrap();
        let html = "<span data-copy-id='1'>★</span>".as_bytes();
        let mut keys = vec![];
        for color in [1u8, 200] {
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(1, 1, image::Rgba([color, 0, 0, 255]))
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            let bytes = png.into_inner();
            for queue in [false, true] {
                crate::paste_queue::set_active(queue);
                let key = capture_rich_text_from_app(
                    "★".into(),
                    Some(html.to_vec()),
                    None,
                    Some(bytes.clone()),
                    "",
                    "",
                    queue,
                )
                .unwrap();
                let current = if queue {
                    crate::paste_queue::rich_clipboard_meta(&key)
                } else {
                    rich_clipboard_meta(&key)
                }
                .unwrap();
                let formats = crate::prepare_rich_formats("★", &current).unwrap();
                assert_eq!(formats[0].1, html);
                assert_eq!(formats[1].1, bytes);
                assert_ne!(key, old);
                if queue {
                    assert_eq!(keys.last(), Some(&key));
                } else {
                    keys.push(key);
                }
            }
        }
        assert_ne!(keys[0], keys[1]);
        let row = try_get_by_hash(&old).unwrap();
        assert!(row.pinned && row.label == 1 && row.tags[0].id == tag.id);
        assert_eq!(
            crate::prepare_rich_formats("★", &rich_clipboard_meta(&old).unwrap()).unwrap()[0].1,
            bold
        );
        crate::paste_queue::set_active(false);
        reset_test_storage_config();
    }

    #[test]
    fn rich_text_symbol_hash_ignores_volatile_payload() {
        let first_html = b"<span data-copy-id=\"1\">&#10067;</span>".to_vec();
        let second_html = b"<span data-copy-id=\"2\">&#10067;</span>".to_vec();
        let first_png = include_bytes!("../../icons/32x32.png").to_vec();
        let second_png = first_png.clone();

        let first = rich_text_history_hash("❓", Some(&first_html), None, Some(&first_png));
        let second = rich_text_history_hash("❓", Some(&second_html), None, Some(&second_png));

        assert_eq!(first, second);
    }

    #[test]
    fn rich_text_word_hash_preserves_format_payload() {
        let first_html = b"<b>OK</b>".to_vec();
        let second_html = b"<i>OK</i>".to_vec();

        let first = rich_text_history_hash("OK", Some(&first_html), None, None);
        let second = rich_text_history_hash("OK", Some(&second_html), None, None);

        assert_ne!(first, second);
    }

    #[test]
    fn invisible_placeholder_rich_hash_preserves_picture_payload() {
        assert_eq!(calculate_xxhash64(b"\0"), "e934a84adb052768");
        let first_html = br#"<img src="file:///first-picture.png">"#;
        let second_html = br#"<img src="file:///second-picture.png">"#;
        for placeholder in ["", "\r\n", "\0", "\u{200B}", "\u{FEFF}", " \0\u{200B}\r\n"] {
            let first = rich_text_history_hash(placeholder, Some(first_html), None, None);
            let second = rich_text_history_hash(placeholder, Some(second_html), None, None);
            assert_ne!(
                first, second,
                "invisible placeholders must not collapse different pictures: {placeholder:?}"
            );
        }
    }

    #[test]
    fn rich_rtf_compatibility_preserves_history_in_both_orders() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        crate::clipboard::db::init();

        rebuild_search_index().unwrap();
        let tag = create_tag("sample").unwrap();
        for text in ["first", "second"] {
            let html = format!("<b>{text}</b>").into_bytes();
            let rtf = format!("{{\\rtf1 {text}}}").into_bytes();
            let rich = rich_text_history_hash(text, Some(&html), Some(&rtf), None);
            let capture = |time, full: bool| {
                capture_rich_text_from_app(
                    text.into(),
                    Some(html.clone()),
                    full.then(|| rtf.clone()),
                    None,
                    if full { "Local" } else { "" },
                    "",
                    CaptureContext {
                        time,
                        queue_epoch: None,
                    }
                    .with_source(SourceMetadata {
                        is_remote: !full,
                        ..Default::default()
                    }),
                )
                .unwrap()
            };
            let full_first = text == "first";
            let first = capture(1, full_first);
            let id = stored_history_item(&first).unwrap().id;
            set_favorite(&first, true).unwrap();
            let pinned_at = set_pin(&first, true).unwrap();
            assign_tag(&first, tag.id).unwrap();
            for (time, full) in [(2, !full_first), (3, true), (4, false)] {
                assert_eq!(capture(time, full), rich);
                assert_eq!(
                    engine::search_page(text, 0, 10).unwrap().hashes,
                    [rich.clone()]
                );
                let item = try_get_by_hash(&rich).unwrap();
                assert_eq!(item.id, id);
                assert_eq!(item.time, time);
                assert_eq!(item.source_metadata.is_remote, !full);
                assert_eq!(item.label, 1);
                assert!(item.pinned);
                assert_eq!(item.pinned_at, pinned_at);
                assert_eq!(item.tags[0].id, tag.id);
                let meta = rich_clipboard_meta(&rich).unwrap();
                assert_eq!(history_store::read_file(&meta.rtf_path).unwrap(), rtf);
                assert_eq!(history_store::read_file(&meta.html_path).unwrap(), html);
                assert_eq!(
                    count_by_hash(&rich_text_history_hash(text, Some(&html), None, None)),
                    0
                );
            }
        }
        crate::paste_queue::set_active(true);
        let queued = capture_rich_text_from_app(
            "first".into(),
            Some(b"<b>first</b>".to_vec()),
            None,
            None,
            "",
            "",
            true,
        )
        .unwrap();
        let queued_meta = crate::paste_queue::rich_clipboard_meta(&queued).unwrap();
        assert_eq!(
            history_store::read_file(&queued_meta.rtf_path).unwrap(),
            br"{\rtf1 first}"
        );
        crate::paste_queue::set_active(false);
        assert!(Path::new(&rich_clipboard_meta(&queued).unwrap().rtf_path).is_file());

        // 扩展验证 V-09：先 HTML 后 HTML+RTF 升级后，无引用旧 .cf_html 及大文本旧 data/ 文件立即回收；
        // 删除唯一可见行后导出归档不含已删旧文件；而存在队列/撤销引用时旧文件受到保护不被误删。
        let large_text = "L".repeat(LARGE_TEXT_THRESHOLD_BYTES + 32);
        let large_html = b"<b>large-upgrade</b>".to_vec();
        let large_rtf = br"{\rtf1 large-upgrade}".to_vec();
        let old_hash = capture_rich_text_from_app(
            large_text.clone(),
            Some(large_html.clone()),
            None,
            None,
            "Word",
            "",
            CaptureContext {
                time: 100,
                queue_epoch: None,
            },
        )
        .unwrap();
        let old_meta = rich_clipboard_meta(&old_hash).unwrap();
        let old_stored = stored_history_item(&old_hash).unwrap();
        let old_html_path = PathBuf::from(&old_meta.html_path);
        let old_data_path = PathBuf::from(&old_stored.content);
        assert!(old_html_path.is_file());
        assert!(old_data_path.is_file());

        // 无队列引用时升级替换旧行 → 旧 .cf_html 与旧大文本 data/ 文件立即回收。
        let upgraded_hash = capture_rich_text_from_app(
            large_text.clone(),
            Some(large_html.clone()),
            Some(large_rtf.clone()),
            None,
            "Word",
            "",
            CaptureContext {
                time: 101,
                queue_epoch: None,
            },
        )
        .unwrap();
        assert_ne!(upgraded_hash, old_hash);
        assert!(
            !old_html_path.exists(),
            "升级替换旧行后无引用旧 .cf_html 必须被安全回收"
        );
        assert!(
            !old_data_path.exists(),
            "升级替换旧行后无引用旧大文本 data/ 文件必须被安全回收"
        );
        let upgraded_meta = rich_clipboard_meta(&upgraded_hash).unwrap();
        assert!(Path::new(&upgraded_meta.html_path).is_file());
        assert!(Path::new(&upgraded_meta.rtf_path).is_file());

        // 删除该唯一可见行后导出归档，验证归档内不含已删旧文件。
        delete_by_hash(&upgraded_hash).unwrap();
        let archive_file = app_data.path().join("exported.vpaste");
        crate::history_archive::export_history_archive_impl(
            None,
            archive_file.to_string_lossy().into_owned(),
        )
        .unwrap();
        let archive_bytes = fs::read(&archive_file).unwrap();
        let archive_text = String::from_utf8_lossy(&archive_bytes);
        assert!(
            !archive_text.contains(old_html_path.file_name().unwrap().to_str().unwrap()),
            "归档中绝不应泄漏已回收的旧 .cf_html"
        );
        assert!(
            !archive_text.contains(old_data_path.file_name().unwrap().to_str().unwrap()),
            "归档中绝不应泄漏已回收的旧 data/ 文件"
        );

        // 队列引用保护：开启队列捕获仅 HTML 条目后，再升级为 HTML+RTF，队列引用的旧 .cf_html 必须受保护不被误删。
        crate::paste_queue::set_active(true);
        let q_html = b"<b>queued-upgrade</b>".to_vec();
        let q_rtf = br"{\rtf1 queued-upgrade}".to_vec();
        let q_old_hash = capture_rich_text_from_app(
            "queued-upgrade".into(),
            Some(q_html.clone()),
            None,
            None,
            "Word",
            "",
            true,
        )
        .unwrap();
        let q_old_meta = crate::paste_queue::rich_clipboard_meta(&q_old_hash).unwrap();
        let q_old_html_path = PathBuf::from(&q_old_meta.html_path);
        assert!(q_old_html_path.is_file());
        let q_new_hash = capture_rich_text_from_app(
            "queued-upgrade".into(),
            Some(q_html),
            Some(q_rtf),
            None,
            "Word",
            "",
            true,
        )
        .unwrap();
        assert_ne!(q_new_hash, q_old_hash);
        assert!(
            q_old_html_path.is_file(),
            "粘贴队列仍引用旧条目时，旧 .cf_html 必须受保护不被误删"
        );
        crate::paste_queue::set_active(false);
        reset_test_storage_config();
    }

    #[test]
    fn save_rich_format_to_disk_failure_does_not_persist_broken_row() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        crate::clipboard::db::init();

        // 在 rich_formats 路径位置放一个普通文件，制造目录创建/落盘必败。
        let blocking_file = app_data.path().join("rich_formats");
        fs::write(&blocking_file, b"not-a-directory").unwrap();

        let saved = capture_rich_text_from_app(
            "cannot-persist".into(),
            Some(b"<b>cannot-persist</b>".to_vec()),
            Some(br"{\rtf1 cannot-persist}".to_vec()),
            None,
            "Word",
            "",
            false,
        );
        assert!(saved.is_none(), "富格式写盘失败必须中止且不返回 hash");
        let count: i64 = db()
            .query_row("SELECT count(*) FROM clipboard", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0, "富格式写盘失败绝不可写入断链脏记录入库");
        reset_test_storage_config();
    }

    #[test]
    fn persist_file_rejects_empty_and_atomically_replaces_zero_byte_file() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });

        assert!(
            save_rich_format_to_disk(&[], "empty-rich", "cf_html").is_err(),
            "save_rich_format_to_disk 必须显式拒绝空数据"
        );
        assert!(
            save_to_disk(&[], "empty-data").is_err(),
            "save_to_disk 必须显式拒绝空数据"
        );

        // 预先制造 0 字节损坏占位文件，验证原子覆盖并返回 Created。
        fs::create_dir_all(rich_formats_dir()).unwrap();
        let zero_rich = rich_formats_dir().join("zero-rich.cf_html");
        fs::write(&zero_rich, b"").unwrap();
        let persisted_rich = save_rich_format_to_disk(b"<b>ok</b>", "zero-rich", "cf_html")
            .expect("0 字节富格式文件应被原子覆盖");
        assert!(matches!(persisted_rich, PersistedFile::Created(_)));
        assert_eq!(fs::read(&zero_rich).unwrap(), b"<b>ok</b>");

        // 再次写入已有非空文件应返回 Reused。
        let reused_rich = save_rich_format_to_disk(b"<b>ok</b>", "zero-rich", "cf_html").unwrap();
        assert!(matches!(reused_rich, PersistedFile::Reused(_)));

        // data/ 下同理验证 0 字节覆盖与非空复用。
        fs::create_dir_all(data_dir()).unwrap();
        let zero_data = data_dir().join("zero-data");
        fs::write(&zero_data, b"").unwrap();
        let persisted_data =
            save_to_disk_persisted(b"payload", "zero-data").expect("0 字节大文件应被原子覆盖");
        assert!(matches!(persisted_data, PersistedFile::Created(_)));
        assert_eq!(fs::read(&zero_data).unwrap(), b"payload");
        let reused_data = save_to_disk_persisted(b"payload", "zero-data").unwrap();
        assert!(matches!(reused_data, PersistedFile::Reused(_)));

        reset_test_storage_config();
    }

    #[test]
    fn newly_created_files_guard_cleans_orphans_on_large_text_or_db_failure_without_touching_reused(
    ) {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        crate::clipboard::db::init();

        // 1. 阻塞 data 目录使大文本落盘失败，验证前面已新建的富文本附件被 RAII 守卫全部回收。
        let large_text = "A".repeat(LARGE_TEXT_THRESHOLD_BYTES + 128);
        let blocking_data = app_data.path().join("data");
        fs::write(&blocking_data, b"block-data-dir").unwrap();
        let res = capture_rich_text_from_app(
            large_text.clone(),
            Some(b"<b>large-rich-fail</b>".to_vec()),
            Some(br"{\rtf1 large-rich-fail}".to_vec()),
            None,
            "Word",
            "",
            false,
        );
        assert!(res.is_none(), "大文本落盘失败时必须中止整条富文本入库");
        let remaining_rich: Vec<_> = fs::read_dir(rich_formats_dir())
            .map(|iter| iter.filter_map(Result::ok).collect())
            .unwrap_or_default();
        assert!(
            remaining_rich.is_empty(),
            "大文本落盘失败后，前面新建的 .cf_html/.rtf 孤儿必须被回收，实际残留: {remaining_rich:?}"
        );
        fs::remove_file(&blocking_data).unwrap();

        // 2. 先正常入库一条大文本记录（作为已存在复用目标），再通过 DB 触发器模拟后续 INSERT 全失败。
        let reused_text = "R".repeat(LARGE_TEXT_THRESHOLD_BYTES + 64);
        let reused_hash = insert_text_from_app(reused_text.clone(), "Notes", "").unwrap();
        let reused_data_path = data_dir().join(&reused_hash);
        assert!(reused_data_path.is_file());

        db().execute_batch(
            "CREATE TRIGGER fail_all_clipboard_inserts
             BEFORE INSERT ON clipboard
             BEGIN
                 SELECT RAISE(ABORT, 'simulated insert failure');
             END;",
        )
        .unwrap();

        // 富文本（含大文本 + 富格式）因 DB 失败回滚：新建 .cf_html/.rtf 与 data/ 文件全部回收。
        let failed_rich_text = "B".repeat(LARGE_TEXT_THRESHOLD_BYTES + 256);
        let failed_rich_hash = rich_text_history_hash(
            &failed_rich_text,
            Some(b"<b>db-fail</b>"),
            Some(br"{\rtf1 db-fail}"),
            None,
        );
        let failed_rich_data = data_dir().join(&failed_rich_hash);
        assert!(capture_rich_text_from_app(
            failed_rich_text,
            Some(b"<b>db-fail</b>".to_vec()),
            Some(br"{\rtf1 db-fail}".to_vec()),
            None,
            "Word",
            "",
            false,
        )
        .is_none());
        assert!(
            !failed_rich_data.exists(),
            "DB 失败时新建的富文本大文本文件必须被回收"
        );
        let remaining_rich_after_db: Vec<_> = fs::read_dir(rich_formats_dir())
            .map(|iter| iter.filter_map(Result::ok).collect())
            .unwrap_or_default();
        assert!(
            remaining_rich_after_db.is_empty(),
            "DB 失败时新建的富格式附件必须全部被回收"
        );

        // 纯大文本与图片在 DB 失败时同样回收新建 data/ 文件，且已有复用文件完好无损。
        let failed_plain = "C".repeat(LARGE_TEXT_THRESHOLD_BYTES + 300);
        let failed_plain_hash = calculate_xxhash64(failed_plain.as_bytes());
        assert!(insert_text_from_app(failed_plain, "Notes", "").is_none());
        assert!(!data_dir().join(&failed_plain_hash).exists());

        let failed_image = include_bytes!("../../icons/32x32.png").to_vec();
        let failed_image_hash = calculate_xxhash64(&failed_image);
        assert!(insert_image_with_text_and_app(&failed_image, "", "Preview", "").is_none());
        assert!(!data_dir().join(&failed_image_hash).exists());
        assert!(
            reused_data_path.is_file(),
            "已有存活记录引用的 data/ 文件绝不能被误删"
        );

        db().execute("DROP TRIGGER fail_all_clipboard_inserts", [])
            .unwrap();
        reset_test_storage_config();
    }

    #[test]
    fn insert_history_upgrade_aborts_on_db_read_error_without_deleting_old_files() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        crate::clipboard::db::init();

        let old_hash = capture_rich_text_from_app(
            "upgrade-abort-sample".into(),
            Some(b"<b>old</b>".to_vec()),
            None,
            None,
            "Word",
            "",
            false,
        )
        .unwrap();
        let old_html = PathBuf::from(rich_clipboard_meta(&old_hash).unwrap().html_path);
        assert!(old_html.is_file());

        // 将 item_type 置为 NULL，使 SELECT replaced_old 的 read_stored_item 返回真实 rusqlite 类型解码错误。
        db().execute(
            "UPDATE clipboard SET item_type = NULL WHERE hash = ?1",
            [&old_hash],
        )
        .unwrap();
        let dummy_item = Item {
            id: 0,
            content: "upgrade-abort-sample".into(),
            preview_content: "upgrade-abort-sample".into(),
            text_content: String::new(),
            rich_html: String::new(),
            app_source: "Word".into(),
            app_icon_path: String::new(),
            source_metadata: SourceMetadata::default(),
            hash: "new-upgraded-hash".into(),
            title_color: String::new(),
            item_type: ItemType::Text,
            time: current_timestamp_millis(),
            search_index: 1,
            label: 0,
            pinned: false,
            pinned_at: 0,
            tags: Vec::new(),
        };
        let (stored, replaced, actual) = insert_history_item_with_replaced(
            &dummy_item,
            "upgrade-abort-sample",
            "",
            "Word",
            "",
            Some(&old_hash),
        );
        assert!(
            !stored && replaced.is_none() && actual.is_none(),
            "读取 replaced_old 遇到真实 DB 错误时不得吞错继续更新"
        );
        assert!(old_html.is_file(), "中止更新时旧附件必须完好保留");

        reset_test_storage_config();
    }

    #[test]
    fn copy_meta_returns_none_for_evicted_hash_and_err_for_corrupted_meta() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        crate::clipboard::db::init();

        // 1. 已清理删除的 hash 不应因 QueryReturnedNoRows 报错，返回 Ok(None)。
        let evicted = insert_text_from_app("to-be-evicted".into(), "App", "").unwrap();
        delete_by_hash(&evicted).unwrap();
        assert!(copy_meta(Some(&evicted)).unwrap().is_none());

        // 2. 行存在但 source 元数据损坏时，仍严格返回 Err。
        let existing = insert_text_from_app("corrupted-meta".into(), "App", "").unwrap();
        db().execute(
            "UPDATE clipboard SET source = ?1 WHERE hash = ?2",
            rusqlite::params!["vpaste-rich:{broken-json", existing],
        )
        .unwrap();
        assert!(copy_meta(Some(&existing)).is_err());
        reset_test_storage_config();
    }

    #[test]
    fn rich_rtf_compatibility_requires_unique_matching_payloads() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        crate::clipboard::db::init();
        let plan: String = db()
            .query_row(
                &format!("EXPLAIN QUERY PLAN {RICH_CANDIDATES}"),
                ["sample"],
                |row| row.get(3),
            )
            .unwrap();
        assert!(
            plan.contains("SEARCH") && plan.contains("idx_clipboard_rich_preview"),
            "{plan}"
        );

        let capture = |text: &str, html: &str, rtf: Option<&str>, png: Option<u8>| {
            insert_rich_text_from_app(
                text.into(),
                Some(html.as_bytes().to_vec()),
                rtf.map(|s| s.as_bytes().to_vec()),
                png.map(|b| vec![b]),
                "",
                "",
            )
            .unwrap()
        };
        let bold = Some(r"{\rtf1\b example}");
        let italic = Some(r"{\rtf1\i example}");
        let a = capture("example", "html", bold, None);
        let b = capture("example", "html", italic, None);
        let c = capture("example", "html", None, None);
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert_ne!(b, c);
        assert_eq!(capture("example", "html", bold, None), a);
        assert_eq!(capture("example", "html", None, None), c);
        for hash in [a, b, c] {
            assert_eq!(count_by_hash(&hash), 1);
        }

        let plain = insert_text_from_app("sample".into(), "", "").unwrap();
        let html = capture("sample", "<b>sample</b>", None, None);
        assert_ne!(plain, html);
        assert_ne!(html, capture("sample", "<i>sample</i>", bold, None));
        assert_ne!(html, capture("sample", "<b>sample</b>", bold, Some(1)));
        assert_ne!(
            html,
            capture("sample", "<b>sample</b>", Some(r"{\rtf1{\pict 00}}"), None)
        );
        assert_eq!(count_by_hash(&html), 1);

        let png = capture("image", "html", bold, Some(2));
        assert_ne!(png, capture("image", "html", None, None));
        let object = capture("object", "html", Some(r"{\rtf1{\object\objdata 00}}"), None);
        assert_ne!(object, capture("object", "html", None, None));
        let broken = capture("broken", "html", bold, None);
        let meta = rich_clipboard_meta(&broken).unwrap();
        fs::remove_file(meta.rtf_path).unwrap();
        assert_ne!(broken, capture("broken", "html", None, None));
        let prefix = "x".repeat(CARD_TEXT_PREVIEW_CHARS);
        let long = capture(&prefix, "html", bold, None);
        assert_ne!(long, capture(&format!("{prefix} "), "html", None, None));
        reset_test_storage_config();
    }

    #[test]
    fn rich_url_keeps_hyperlink_target_separate_from_plain_url() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        crate::clipboard::db::init();

        let visible_url = "https://visible.example/path";
        let html = format!("<a href=\"https://target.example/path\">{visible_url}</a>");
        let plain_hash = insert_text_from_app(visible_url.to_string(), "Browser", "").unwrap();
        let rich_hash = insert_rich_text_from_app(
            visible_url.to_string(),
            Some(html.as_bytes().to_vec()),
            None,
            None,
            "Browser",
            "",
        )
        .unwrap();

        assert_ne!(plain_hash, rich_hash);
        assert!(rich_clipboard_meta(&plain_hash).is_none());
        let rich_meta = rich_clipboard_meta(&rich_hash).expect("rich URL should retain HTML");
        assert_eq!(
            history_store::read_file(&rich_meta.html_path).unwrap(),
            html.as_bytes()
        );
        assert_eq!(plain_text_content(&rich_hash).unwrap(), visible_url);
        assert_eq!(search("", 0, 0, 10, "__type:Link").unwrap().list.len(), 2);
        reset_test_storage_config();
    }

    #[test]
    fn color_history_deduplicates_plain_rich_and_trimmed_payloads() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        let config = crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        };
        crate::config::save(config);
        crate::clipboard::db::init();

        insert_text_from_app("\u{200B}#5B67F1\u{FEFF}\r\n".to_string(), "TextEdit", "");
        insert_rich_text_from_app(
            "#5B67F1".to_string(),
            Some(b"<span data-copy-id=\"1\">#5B67F1</span>".to_vec()),
            None,
            None,
            "Browser",
            "",
        );
        insert_rich_text_from_app(
            "#5B67F1".to_string(),
            Some(b"<span data-copy-id=\"2\">#5B67F1</span>".to_vec()),
            None,
            None,
            "Browser",
            "",
        );
        insert_text_from_app("#5B67F1".to_string(), "Browser", "");

        let items = search("", 0, 0, 10, "__type:Color").unwrap().list;
        reset_test_storage_config();

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].content, "#5B67F1");
        assert_eq!(items[0].item_type, ItemType::Color);
    }

    #[test]
    fn color_history_keeps_distinct_text_formats() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        let config = crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        };
        crate::config::save(config);
        crate::clipboard::db::init();

        insert_text_from_app("#5B67F1".to_string(), "Browser", "");
        insert_text_from_app("rgb(91, 103, 241)".to_string(), "Browser", "");

        let items = search("", 0, 0, 10, "__type:Color").unwrap().list;
        reset_test_storage_config();

        assert_eq!(items.len(), 2);
    }

    #[test]
    fn local_file_url_round_trips_encoded_image_path() {
        let root = tempfile::tempdir().unwrap();
        let image_path = root.path().join("excel temp # 中文.png");
        let image_url = reqwest::Url::from_file_path(&image_path).unwrap();

        assert_eq!(file_url_to_path(image_url.as_str()), Some(image_path));
    }

    #[test]
    fn local_file_url_rejects_other_schemes() {
        assert_eq!(file_url_to_path("https://example.com/image.png"), None);
        assert_eq!(file_url_to_path("data:image/png;base64,AA=="), None);
    }

    #[cfg(windows)]
    #[test]
    fn local_file_url_keeps_windows_drive_path_variants() {
        for image_url in [
            "file:///C:/Temp/excel%20temp.png",
            "file://C:/Temp/excel%20temp.png",
            "file:/C:/Temp/excel%20temp.png",
            "file:C:/Temp/excel%20temp.png",
        ] {
            assert_eq!(
                file_url_to_path(image_url),
                Some(PathBuf::from(r"C:\Temp\excel temp.png"))
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn percent_decode_handles_multibyte_utf8_after_percent_and_valid_escapes() {
        assert_eq!(
            file_url_to_path("file:///D:/资料/100%测试.png"),
            Some(PathBuf::from(r"D:\资料\100%测试.png"))
        );
        assert_eq!(percent_decode("%a中"), "%a中");
        assert_eq!(percent_decode("%1😀"), "%1😀");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("100%a"), "100%a");
        assert_eq!(percent_decode("a%20b/%E4%B8%AD"), "a b/中");
    }

    #[test]
    fn count_by_hash_and_insert_do_not_panic_when_database_is_unavailable() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let dir = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = Some(dir.path().to_string_lossy().into());
        crate::config::save(crate::config::Config::default());

        // 用同名目录占位 vpaste.db，模拟数据库不可打开/被锁定的异常场景。
        std::fs::create_dir(dir.path().join("vpaste.db")).unwrap();

        assert_eq!(count_by_hash(&"missing-hash".to_string()), 0);
        let item = Item {
            id: 0,
            content: "hello".into(),
            preview_content: "hello".into(),
            text_content: "hello".into(),
            rich_html: String::new(),
            app_source: String::new(),
            app_icon_path: String::new(),
            source_metadata: SourceMetadata::default(),
            hash: "hash-unwritable".into(),
            title_color: String::new(),
            item_type: ItemType::Text,
            time: 1,
            search_index: 0,
            label: 0,
            pinned: false,
            pinned_at: 0,
            tags: Vec::new(),
        };
        assert!(!insert_history_item(&item, "hello", "", "", "", None));
    }

    #[cfg(not(windows))]
    #[test]
    fn local_file_url_keeps_unix_root_and_separators() {
        assert_eq!(
            file_url_to_path("file:///tmp/excel%20temp.png"),
            Some(PathBuf::from("/tmp/excel temp.png"))
        );
        assert_eq!(
            file_url_to_path("file://localhost/tmp/excel%20temp.png"),
            Some(PathBuf::from("/tmp/excel temp.png"))
        );
        assert_eq!(file_url_to_path("file://remote-host/tmp/image.png"), None);
    }

    #[test]
    fn rich_asset_rewrite_handles_attribute_case_spaces_quotes_and_entities() {
        let html = r#"<IMG alt="src='leave > this'" SRC = 'data:image/png;base64,AA=='><img src = "file:///tmp/a&amp;b.png">"#;
        let mut sources = Vec::new();
        let result = transform_rich_images(
            html,
            &mut |src| {
                sources.push(src.to_string());
                Some("vpaste-rich-image:known.png".into())
            },
            true,
        );
        assert!(!result.contains("base64"));
        assert_eq!(
            result
                .matches("src=\"vpaste-rich-image:known.png\"")
                .count(),
            2
        );
        assert!(result.contains("src='leave > this'"));
        assert_eq!(sources[1], "file:///tmp/a&b.png");
    }

    #[test]
    fn migrated_temporary_image_survives_old_memory_cache_release() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let image = root.path().join("temporary.png");
        image::RgbImage::new(2, 2).save(&image).unwrap();
        let url = reqwest::Url::from_file_path(&image).unwrap();
        let document = root.path().join("rich.html");
        fs::write(&document, format!("<img src=\"{url}\">")).unwrap();
        read_rich_html_fragment(document.to_str().unwrap()).unwrap();
        fs::remove_file(image).unwrap();
        let first = rich_render_from_path(document.to_str().unwrap()).unwrap();
        RICH_HTML_CACHE.lock().unwrap().clear();
        let second = rich_render_from_path(document.to_str().unwrap()).unwrap();
        assert_eq!(first.html, second.html);
        assert_eq!(
            first.resources[0].asset_path,
            second.resources[0].asset_path
        );
        assert!(!second.html.contains("base64"));
        assert!(Path::new(&second.resources[0].asset_path).is_file());
    }

    #[test]
    fn rich_html_cache_keeps_inlined_local_image_after_source_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let image_path = root.path().join("excel temp # 中文.png");
        fs::write(&image_path, include_bytes!("../../icons/32x32.png")).unwrap();
        let image_url = reqwest::Url::from_file_path(&image_path).unwrap();
        let html = format!(
            "<html><body><!--StartFragment--><img src=\"{}\"><!--EndFragment--></body></html>",
            image_url
        );
        let rich_path = root.path().join("excel.cf_html");
        history_store::write_file(&rich_path, html.as_bytes()).unwrap();

        let first = read_rich_html_fragment(rich_path.to_str().unwrap()).unwrap();
        assert!(first.contains("data:image/png;base64,"));
        fs::remove_file(image_path).unwrap();

        let second = read_rich_html_fragment(rich_path.to_str().unwrap()).unwrap();
        assert_eq!(second, first);
    }

    #[test]
    fn word_vml_image_appears_beside_selected_text_in_rich_preview() {
        let root = tempfile::tempdir().unwrap();
        let image_path = root.path().join("word-image.png");
        fs::write(&image_path, include_bytes!("../../icons/32x32.png")).unwrap();
        let image_url = reqwest::Url::from_file_path(&image_path).unwrap();
        let html = format!(
            "<html><body><p>Before</p><!--[if gte vml 1]><v:shape><v:imagedata src=\"{image_url}\"/></v:shape><![endif]--><p>After</p></body></html>"
        );
        let rich_path = root.path().join("word.html");
        history_store::write_file(&rich_path, html.as_bytes()).unwrap();

        let preview = read_rich_html_fragment(rich_path.to_str().unwrap()).unwrap();
        let image_start = preview.find("<img src=\"data:image/png;base64,").unwrap();
        assert!(preview.find("Before").unwrap() < image_start);
        assert!(image_start < preview.find("After").unwrap());
    }

    #[test]
    fn word_vml_image_without_text_is_renderable_after_source_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let image_path = root.path().join("word-image.png");
        fs::write(&image_path, include_bytes!("../../icons/32x32.png")).unwrap();
        let image_url = reqwest::Url::from_file_path(&image_path).unwrap();
        let html = format!(
            "<html><body><v:shape><v:imagedata src=\"{image_url}\"/></v:shape></body></html>"
        );
        let rich_path = root.path().join("word.html");
        history_store::write_file(&rich_path, html.as_bytes()).unwrap();

        let preview = read_rich_html_fragment(rich_path.to_str().unwrap()).unwrap();
        assert!(rich_html_has_renderable_image(&preview));
        fs::remove_file(image_path).unwrap();
        assert_eq!(
            read_rich_html_fragment(rich_path.to_str().unwrap()),
            Some(preview)
        );
    }

    #[test]
    fn word_vml_image_with_html_fallback_is_shown_once() {
        let root = tempfile::tempdir().unwrap();
        let image_path = root.path().join("clip_image001.png");
        fs::write(&image_path, include_bytes!("../../icons/32x32.png")).unwrap();
        let image_url = reqwest::Url::from_file_path(&image_path).unwrap();
        let html = format!(
            "<html><body><!--StartFragment--><p class=MsoNormal><span><!--[if gte vml 1]><v:shape style='width:338pt;height:202pt'><v:imagedata src=\"{image_url}\" o:title=\"\"/></v:shape><![endif]--><![if !vml]><img width=451 height=269 src=\"data:image/png;base64,AA==\" v:shapes=\"Picture_x0020_1\"><![endif]></span></p><!--EndFragment--></body></html>"
        );
        let rich_path = root.path().join("word.cf_html");
        history_store::write_file(&rich_path, html.as_bytes()).unwrap();

        let preview = read_rich_html_fragment(rich_path.to_str().unwrap()).unwrap();
        assert_eq!(preview.matches("data:image/").count(), 1);
        assert!(preview.contains("<img width=451 height=269 src=\"data:image/png;base64,AA==\""));
    }

    #[test]
    fn excel_table_with_embedded_image_nested_layout_table_keeps_outer_table_and_styles() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().to_string_lossy().into_owned(),
            ..Default::default()
        });
        let image_path = root.path().join("clip_image002.png");
        fs::write(&image_path, include_bytes!("../../icons/32x32.png")).unwrap();
        let image_url = reqwest::Url::from_file_path(&image_path).unwrap();

        // 模拟 Excel 复制“带图片 + 多格式单元格”时的真实 CF_HTML：
        // StartFragment..EndFragment 外层为裸 <tr>/<td>，带图单元格内部嵌套 mso-ignore:vglayout2 的 <table>。
        let fragment = format!(
            "<tr height=20><td class=xl65>标题A</td><td align=left valign=top><!--[if gte vml 1]><v:shape><v:imagedata src=\"file:///missing/clip_image001.png\"/></v:shape><![endif]--><![if !vml]><span style='mso-ignore:vglayout;position:absolute'><img width=32 height=32 src=\"{image_url}\"></span><![endif]><span style='mso-ignore:vglayout2'><table cellpadding=0 cellspacing=0><tr><td class=xl66>带图格</td></tr></table></span></td></tr><tr height=20><td class=xl66>行2A</td><td class=xl65>行2B</td></tr>"
        );
        let html_doc = format!(
            "<html><head><style>.xl65{{color:red;font-weight:700;background:yellow}} .xl66{{color:blue}}</style></head><body><table><!--StartFragment-->{fragment}<!--EndFragment--></table></body></html>"
        );
        let start_fragment =
            html_doc.find("<!--StartFragment-->").unwrap() + "<!--StartFragment-->".len();
        let end_fragment = html_doc.find("<!--EndFragment-->").unwrap();
        let header_placeholder = format!(
            "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\nStartFragment:{:010}\r\nEndFragment:{:010}\r\n",
            0, 0, 0, 0
        );
        let offset = header_placeholder.len();
        let cf_html = format!(
            "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\nStartFragment:{:010}\r\nEndFragment:{:010}\r\n{html_doc}",
            offset,
            offset + html_doc.len(),
            offset + start_fragment,
            offset + end_fragment,
        );
        let rich_path = root.path().join("excel-with-image.cf_html");
        history_store::write_file(&rich_path, cf_html.as_bytes()).unwrap();

        let render = rich_render_from_path(rich_path.to_str().unwrap()).unwrap();
        assert_eq!(render.resources.len(), 1);
        assert!(render.html.contains("<table><tbody><tr height=20>"));
        // 用真实 HTML5 解析器验证外层 2x2 表格结构与单元格样式类未被剥离。
        let parsed = scraper::Html::parse_fragment(&render.html);
        let outer_table = parsed
            .select(&scraper::Selector::parse("table").unwrap())
            .next()
            .expect("外层 Excel 表格必须存在");
        let direct_rows: Vec<_> = outer_table
            .select(&scraper::Selector::parse("tr").unwrap())
            .filter(|tr| {
                tr.ancestors()
                    .filter_map(scraper::ElementRef::wrap)
                    .find(|el| el.value().name() == "table")
                    .is_some_and(|t| t.id() == outer_table.id())
            })
            .collect();
        assert_eq!(direct_rows.len(), 2, "外层表格必须保留完整两行");
        let row0_cells: Vec<_> = direct_rows[0]
            .children()
            .filter_map(scraper::ElementRef::wrap)
            .filter(|el| el.value().name() == "td")
            .collect();
        assert_eq!(row0_cells.len(), 2, "首行必须保留完整两列");
        assert_eq!(row0_cells[0].value().attr("class"), Some("xl65"));
        assert!(row0_cells[1]
            .select(&scraper::Selector::parse("img").unwrap())
            .next()
            .and_then(|img| img.value().attr("src"))
            .is_some_and(|src| src.starts_with("vpaste-rich-image:")));

        // 同时验证 WebView 路径 read_rich_html_fragment 同样正确包裹外层表格。
        let web_preview = read_rich_html_fragment(rich_path.to_str().unwrap()).unwrap();
        assert!(web_preview.contains("<table><tbody><tr height=20>"));
        assert!(web_preview.contains("data:image/png;base64,"));
        reset_test_storage_config();
    }

    #[test]
    fn wrap_excel_table_fragment_handles_comments_cols_and_outer_tables() {
        // 注释里的 <table> 不能阻止外层 <tr> 包裹。
        assert_eq!(
            wrap_excel_table_fragment("<!-- <table> --><tr><td>A</td></tr>".into()),
            "<table><tbody><!-- <table> --><tr><td>A</td></tr></tbody></table>"
        );
        // 带 <col> 的 Excel 片段用 <table>...</table> 包裹以保留列定义。
        assert_eq!(
            wrap_excel_table_fragment(
                "<col width=72><tr><td><span><table><tr><td>B</td></tr></table></span></td></tr>"
                    .into()
            ),
            "<table><col width=72><tr><td><span><table><tr><td>B</td></tr></table></span></td></tr></table>"
        );
        // 裸单元格内嵌 <table> 必须包裹为 <table><tbody><tr>...</tr></tbody></table>。
        assert_eq!(
            wrap_excel_table_fragment("<td><span><table><tr><td>B</td></tr></table></span></td>".into()),
            "<table><tbody><tr><td><span><table><tr><td>B</td></tr></table></span></td></tr></tbody></table>"
        );
        // 外层已有 <table> 或普通正文不得重复包裹。
        assert_eq!(
            wrap_excel_table_fragment("<p>前文</p><table><tr><td>A</td></tr></table>".into()),
            "<p>前文</p><table><tr><td>A</td></tr></table>"
        );
        assert_eq!(
            wrap_excel_table_fragment("<p>纯段落</p>".into()),
            "<p>纯段落</p>"
        );
    }

    #[test]
    fn word_large_vml_metadata_with_html_fallback_stays_visible_in_history() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().to_string_lossy().into_owned(),
            ..Default::default()
        });
        crate::clipboard::db::init();
        let image_path = root.path().join("clip_image002.png");
        fs::write(&image_path, include_bytes!("../../icons/32x32.png")).unwrap();
        let image_url = reqwest::Url::from_file_path(&image_path).unwrap();
        let metadata = "A".repeat(854_000);
        for text in ["", "Word text and picture"] {
            let html = format!(
                "<html><head><style>p {{ margin: 0; }}</style></head><body><p>{text}<!--[if gte vml 1]><v:shape o:gfxdata=\"{metadata}\"><v:imagedata src=\"file:///missing/clip_image001.png\"/></v:shape><![endif]--><![if !vml]><img width=32 height=32 src=\"{image_url}\"><![endif]></p></body></html>"
            );
            let hash = insert_rich_text_from_app(
                text.into(),
                Some(html.as_bytes().to_vec()),
                None,
                None,
                "WINWORD",
                "",
            )
            .unwrap();
            let page = search("", 0, 0, 10, "").unwrap();
            let item = page
                .list
                .iter()
                .find(|item| item.hash == hash)
                .expect("a Word image row must not be hidden as empty text");
            assert_eq!(item.content, text);
            assert_eq!(item.rich_html.matches("data:image/").count(), 1);
            assert!(!item.rich_html.contains("o:gfxdata"));
            assert!(item.rich_html.contains("<style>p { margin: 0; }</style>"));
            let meta = rich_clipboard_meta(&hash).unwrap();
            assert_eq!(
                history_store::read_file(&meta.html_path).unwrap(),
                html.as_bytes(),
                "preview simplification must not alter the original paste format"
            );
        }
        reset_test_storage_config();
    }

    fn word_html_with_embedded_image(body_text: &str, image_bytes: usize) -> String {
        let payload = "A".repeat(image_bytes.div_ceil(3) * 4);
        format!(
            "<html><body><!--StartFragment--><p>{body_text}</p><img width=158 height=344 src=\"data:image/png;base64,{payload}\"><!--EndFragment--></body></html>"
        )
    }

    #[test]
    fn word_image_larger_than_card_markup_budget_stays_in_rich_preview() {
        let root = tempfile::tempdir().unwrap();
        let rich_path = root.path().join("word.cf_html");
        let html = word_html_with_embedded_image("&nbsp;", 257_346);
        assert!(html.len() > RICH_CARD_HTML_MAX_BYTES);
        history_store::write_file(&rich_path, html.as_bytes()).unwrap();

        let preview = read_rich_html_fragment(rich_path.to_str().unwrap()).unwrap();
        assert!(rich_html_has_renderable_image(&preview));
    }

    #[test]
    fn rich_preview_still_rejects_oversized_markup_or_images() {
        let root = tempfile::tempdir().unwrap();
        let markup_path = root.path().join("markup.cf_html");
        let long_text = "x".repeat(RICH_CARD_HTML_MAX_BYTES);
        history_store::write_file(
            &markup_path,
            word_html_with_embedded_image(&long_text, 3).as_bytes(),
        )
        .unwrap();
        assert_eq!(read_rich_html_fragment(markup_path.to_str().unwrap()), None);

        let image_path = root.path().join("image.cf_html");
        history_store::write_file(
            &image_path,
            word_html_with_embedded_image("Before", RICH_CARD_INLINE_IMAGE_MAX_BYTES as usize + 3)
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(read_rich_html_fragment(image_path.to_str().unwrap()), None);
    }

    #[test]
    fn only_renderable_rich_images_keep_blank_text_history_visible() {
        assert!(rich_html_has_renderable_image(
            r#"<img src="data:image/png;base64,AA==">"#,
        ));
        assert!(rich_html_has_renderable_image(
            r#"<img src='https://example.com/image.png'>"#,
        ));
        assert!(!rich_html_has_renderable_image(
            r#"<img src="file:///C:/Temp/deleted-excel-image.png">"#,
        ));
    }

    #[test]
    fn materialized_item_uses_app_icon_color_when_stored_color_is_empty() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        let config = crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        };
        crate::config::save(config);
        crate::clipboard::db::init();

        let icon_path = app_data.path().join("source-app.png");
        fs::write(&icon_path, include_bytes!("../../icons/32x32.png")).unwrap();
        let item = materialize_item(StoredItem {
            id: 0,
            item_type: ItemType::Text.to_string(),
            hash: "app-icon-color-test".to_string(),
            content: "text".to_string(),
            preview_content: "text".to_string(),
            source: "text".to_string(),
            app_source: "Test App".to_string(),
            source_metadata: SourceMetadata::default(),
            app_icon_path: icon_path.to_string_lossy().to_string(),
            title_color: String::new(),
            time: 1,
            search_index: 1,
            label: 0,
            pinned: false,
            pinned_at: 0,
        });
        reset_test_storage_config();

        assert!(item.title_color.starts_with("rgb("));
    }

    #[test]
    fn test_room_app_sources_have_bundled_cross_platform_icons() {
        for source in [
            "Google Chrome",
            "Microsoft Edge",
            "Microsoft Word",
            "Microsoft Excel",
            "Microsoft OneNote",
            "Figma",
            "Notepad3",
            "PixPin",
            "OBS Studio",
            "Tabby",
            "QQ",
            "WeChat",
            "File Explorer",
            "vPaste",
        ] {
            let (name, bytes) = bundled_app_source_icon(source)
                .unwrap_or_else(|| panic!("missing bundled icon for {source}"));
            assert!(name.ends_with(".png"));
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            let icon = image::load_from_memory(bytes)
                .unwrap_or_else(|err| panic!("invalid bundled icon for {source}: {err}"));
            assert!(icon.width() > 0 && icon.height() > 0);
        }
        assert!(bundled_app_source_icon("Notion").is_none());
        assert!(bundled_app_source_icon("Cursor").is_none());
    }

    #[test]
    fn blank_plain_text_does_not_touch_existing_rich_history_item() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        let config = crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        };
        crate::config::save(config);
        crate::clipboard::db::init();

        let content = "\r\n";
        let hash = calculate_xxhash64(content.as_bytes());
        let original_source = "vpaste-rich-v1:{\"html_path\":\"missing.cf_html\"}";
        db().execute(
            "insert into clipboard(
                hash, time, content, preview_content, item_type, search_index, source,
                app_source, app_icon_path, title_color, icon, label
             ) values(?1, 1, ?2, '', 'Text', 1, ?3, 'EXCEL', '', '', '', 0)",
            params![hash, content.to_string(), original_source.to_string(),],
        )
        .unwrap();

        insert_text_from_app(content.to_string(), "EXCEL", "");

        let (time, source): (u64, String) = db()
            .query_row(
                "select time, source from clipboard where hash = ?1",
                [&hash],
                |row| Ok((row.get(0)?, row.get::<_, String>(1)?)),
            )
            .unwrap();
        let visible_items = search("", 0, 0, 10, "__all").unwrap().list;
        reset_test_storage_config();

        assert_eq!(time, 1);
        assert_eq!(source, original_source);
        assert!(visible_items.is_empty());
    }

    #[test]
    fn repeated_link_copy_preserves_cached_preview_content() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        let config = crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        };
        crate::config::save(config);
        crate::clipboard::db::init();

        let url = "https://example.com/article";
        let hash = calculate_xxhash64(url.as_bytes());
        insert_text_from_app(url.to_string(), "Browser", "");
        let cached_content =
            format!("{url}|||C:\\preview.png|||Example article|||preview|||2026-08-06");
        db().execute(
            "update clipboard set content = ?1, preview_content = ?1 where hash = ?2",
            params![cached_content.clone(), hash],
        )
        .unwrap();

        insert_text_from_app(url.to_string(), "Browser", "");

        let stored_content: String = db()
            .query_row(
                "select content from clipboard where hash = ?1",
                [&hash],
                |row| row.get(0),
            )
            .map(|content: String| content.clone())
            .unwrap();
        reset_test_storage_config();

        assert_eq!(stored_content, cached_content);
    }

    #[test]
    fn link_preview_cache_is_fresh_only_on_its_recorded_local_day() {
        let root = tempfile::tempdir().unwrap();
        let image_path = root.path().join("preview.png");
        fs::write(&image_path, include_bytes!("../../icons/32x32.png")).unwrap();
        let record = LinkPreviewRecord {
            id: 1,
            hash: "link-preview-day".to_string(),
            time: 1,
            content: format!(
                "https://example.com|||{}|||Example|||preview|||2026-08-06",
                image_path.display()
            ),
        };

        assert!(link_preview_is_fresh_for_day(&record, "2026-08-06"));
        assert!(!link_preview_is_fresh_for_day(&record, "2026-08-07"));

        let no_image_record = LinkPreviewRecord {
            content: "https://example.com||||||Example|||default-icon|||2026-08-06".to_string(),
            ..record
        };
        assert!(link_preview_is_fresh_for_day(
            &no_image_record,
            "2026-08-06"
        ));
    }

    #[test]
    fn item_tags_assign_filter_and_delete_cleanly() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::clipboard::db::init();

        let hash = "tag-test-hash";
        db().execute(
            "
            insert into clipboard(
                hash, time, content, preview_content, item_type, search_index, source,
                app_source, app_icon_path, title_color, icon, label
            )
            values(?1, ?2, ?3, ?4, ?5, 1, ?6, ?7, '', '', '', 0)
            ",
            params![
                hash,
                current_timestamp_millis() as i64,
                "tagged body".to_string(),
                "tagged body".to_string(),
                ItemType::Text.to_string(),
                "tagged body".to_string(),
                "Code"
            ],
        )
        .unwrap();

        let work = create_tag("Work").unwrap();
        let urgent = create_tag("Urgent").unwrap();
        assign_tag(hash, work.id).unwrap();
        assign_tag(hash, urgent.id).unwrap();

        let filtered = search("", 0, 0, 10, r#"__filter:{"tag_names":["Work"]}"#).unwrap();
        assert_eq!(filtered.list.len(), 1);
        assert_eq!(filtered.list[0].tags.len(), 2);

        let filtered_by_id = search(
            "",
            0,
            0,
            10,
            format!(r#"__filter:{{"record_tag_ids":[{}]}}"#, work.id).as_str(),
        )
        .unwrap();
        assert_eq!(filtered_by_id.list.len(), 1);

        let missing = search("", 0, 0, 10, r#"__filter:{"tag_names":["Missing"]}"#).unwrap();
        assert!(missing.list.is_empty());

        remove_tag(hash, work.id).unwrap();
        let work_removed = search("", 0, 0, 10, r#"__filter:{"tag_names":["Work"]}"#).unwrap();
        assert!(work_removed.list.is_empty());

        let urgent_filtered = search("", 0, 0, 10, r#"__filter:{"tag_names":["Urgent"]}"#).unwrap();
        assert_eq!(urgent_filtered.list.len(), 1);

        delete_tag(urgent.id).unwrap();
        assert!(assign_tag(hash, urgent.id).is_err());
        let tags_after_delete = search("", 0, 0, 10, "__all").unwrap().list[0].tags.clone();
        assert!(tags_after_delete.is_empty());
    }

    #[test]
    fn deleting_link_keeps_preview_file_referenced_by_another_item() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        let preview_path = seed_shared_link_preview(&app_data, 1);

        delete_by_hash("old-link").unwrap();
        let shared_file_preserved = preview_path.exists();
        let retained_item_exists = try_get_by_hash(&"new-link".to_string()).is_some();

        delete_by_hash("new-link").unwrap();
        let final_owner_removed_file = !preview_path.exists();
        reset_test_storage_config();

        assert!(shared_file_preserved);
        assert!(retained_item_exists);
        assert!(final_owner_removed_file);
    }

    #[test]
    fn large_plain_text_materializes_only_its_persisted_card_preview() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        let content = "边界长文本-".repeat(30_000);
        let hash = calculate_xxhash64(content.as_bytes());
        insert_text_from_app(content.clone(), "Notepad", "");

        let stored = try_get_by_hash(&hash).unwrap();
        assert_eq!(stored.item_type, ItemType::TextFile);
        assert!(Path::new(&stored.content).is_file());
        assert_eq!(
            restore_item(stored_history_item(&hash).unwrap(), true)
                .unwrap()
                .0
                .content,
            content
        );
        #[cfg(target_os = "windows")]
        assert!(
            !stored.content.contains('/'),
            "Windows history path should use native separators: {}",
            stored.content
        );
        assert_eq!(
            PathBuf::from(&stored.content),
            root.path().join("data").join(&hash)
        );
        assert_eq!(stored.preview_content.chars().count(), 1_800);
        assert_eq!(
            stored.preview_content,
            content.chars().take(1_800).collect::<String>()
        );
        assert_ne!(stored.preview_content, content);
        assert_eq!(plain_text_content(&hash).unwrap(), content);
        let preview = plain_text_preview(&hash).unwrap();
        assert!(preview.truncated);
        assert!(preview.text.len() <= crate::clipboard_budget::TEXT_PREVIEW_BYTES);
        assert!(content.starts_with(&preview.text));
        assert_eq!(plain_text_content(&hash).unwrap(), content);

        std::fs::OpenOptions::new()
            .write(true)
            .open(&stored.content)
            .unwrap()
            .set_len(crate::clipboard_budget::TEXT_CAPTURE_BYTES as u64 + 1)
            .unwrap();
        assert!(plain_text_preview(&hash).unwrap().truncated);
        assert!(crate::clipboard_budget::is_limit_error(
            &plain_text_content(&hash).unwrap_err()
        ));

        delete_by_hash(&hash).unwrap();
        crate::config::save(crate::config::Config::default());
    }

    #[test]
    fn ordered_file_list_round_trips_duplicate_and_special_paths() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();
        let paths = vec![
            "/a/同名 %#.txt".to_string(),
            "/b/同名 %#.txt".to_string(),
            "/a/同名 %#.txt".to_string(),
            "/b/尾空格  ".to_string(),
        ];
        let hash = capture_file_from_app(&paths, "Finder", "", false).unwrap();
        let item = history_action_item(&hash).unwrap();
        assert_eq!(
            crate::parse_file_clipboard_content(&item.content).unwrap(),
            paths
        );
        let mut reordered = paths.clone();
        reordered.swap(0, 1);
        assert_ne!(
            capture_file_from_app(&reordered, "Finder", "", false).unwrap(),
            hash
        );
        reset_test_storage_config();
    }

    #[test]
    fn capture_budgets_reject_before_persisting_but_leave_file_copies_as_paths() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().to_string_lossy().into_owned(),
            ..Default::default()
        });
        db::init();
        assert!(capture_text_from_app(
            "x".repeat(crate::clipboard_budget::TEXT_CAPTURE_BYTES + 1),
            "test",
            "",
            false
        )
        .is_none());
        assert!(capture_rich_text_from_app(
            "x".into(),
            Some(vec![b'x'; crate::clipboard_budget::RICH_CAPTURE_BYTES]),
            None,
            None,
            "test",
            "",
            false
        )
        .is_none());
        assert!(capture_image_with_text_and_app(
            &vec![0; crate::clipboard_budget::IMAGE_SOURCE_BYTES + 1],
            "",
            "test",
            "",
            false
        )
        .is_none());
        let count = || {
            db().query_row("select count(*) from clipboard", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
        };
        assert_eq!(count(), 0);

        let path = root.path().join("200MiB.png");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(200 * crate::clipboard_budget::MIB as u64)
            .unwrap();
        let hash = capture_file_from_app(
            &vec![path.to_string_lossy().into_owned()],
            "test",
            "",
            false,
        )
        .unwrap();
        assert_eq!(try_get_by_hash(&hash).unwrap().item_type, ItemType::File);
        assert_eq!(count(), 1);
        crate::config::save(crate::config::Config::default());
    }

    #[test]
    fn large_rich_text_keeps_full_formats_but_returns_a_bounded_text_card() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        let hash = "large-rich-card".to_string();
        let plain_text = "富文本边界内容-".repeat(2_400);
        let html = format!("<div>{}</div>", "<p>富文本段落</p>".repeat(15_000));
        insert_test_room_rich_text(
            hash.clone(),
            plain_text.clone(),
            html.into_bytes(),
            "Microsoft Word",
            1,
        );

        let stored = try_get_by_hash(&hash).unwrap();
        assert_eq!(stored.item_type, ItemType::TextFile);
        assert!(Path::new(&stored.content).is_file());
        assert_eq!(stored.preview_content.chars().count(), 1_800);
        assert_eq!(
            stored.preview_content,
            plain_text.chars().take(1_800).collect::<String>()
        );
        assert!(stored.rich_html.is_empty());
        assert!(rich_clipboard_meta(&hash).is_some());
        assert_eq!(plain_text_content(&hash).unwrap(), plain_text);

        delete_by_hash(&hash).unwrap();
        crate::config::save(crate::config::Config::default());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn excel_card_uses_range_png_when_office_image_is_unavailable() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        let html = br#"<table><tr><td>Above</td><td><img src="file:///missing/msohtmlclip/test.png"></td></tr></table>"#;
        let png = include_bytes!("../../icons/source/app-sources/excel.png");
        let hash = capture_rich_text_from_app(
            "Above".into(),
            Some(html.to_vec()),
            None,
            Some(png.to_vec()),
            "Microsoft Excel",
            "",
            CaptureContext::from(false).with_source(SourceMetadata {
                bundle_id: "com.microsoft.Excel".into(),
                ..Default::default()
            }),
        )
        .unwrap();
        let payload = history_card_payload(&hash, true).unwrap();
        assert!(payload.item.rich_html.contains("<table"));
        assert!(payload.item.rich_html.contains("Above"));
        let render = payload.rich_render.unwrap();
        assert_eq!(render.resources.len(), 1);
        assert!(render.html.contains(&render.resources[0].token));
        assert_eq!(fs::read(&render.resources[0].asset_path).unwrap(), png);
        reset_test_storage_config();
    }

    #[test]
    fn explicit_reader_keeps_markup_above_the_card_budget() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        let hash = "reader-rich-300k".to_string();
        let html = format!("<p>{}</p><strong>Rich ending</strong>", "x".repeat(300_000));
        insert_test_room_rich_text(
            hash.clone(),
            "Plain fallback".into(),
            html.as_bytes().to_vec(),
            "Editor",
            1,
        );

        for mode in [PreviewMode::Manual, PreviewMode::Selection] {
            let (_, reader, has_rich_format) = history_preview_payload(&hash, mode).unwrap();
            assert!(has_rich_format);
            assert!(reader.is_some_and(|render| render.html == html));
        }
        let (_, hover, has_rich_format) =
            history_preview_payload(&hash, PreviewMode::Hover).unwrap();
        assert!(has_rich_format);
        assert!(hover.is_none());
        assert!(history_card_payload(&hash, true)
            .unwrap()
            .rich_render
            .is_none());
        let meta = rich_clipboard_meta(&hash).unwrap();
        assert_eq!(
            history_store::read_file(&meta.html_path).unwrap(),
            html.as_bytes()
        );

        let oversized_hash = "reader-rich-oversized".to_string();
        let oversized_html = format!("<p>{}</p>", "x".repeat(RICH_READER_HTML_MAX_BYTES as usize));
        insert_test_room_rich_text(
            oversized_hash.clone(),
            "Plain fallback".into(),
            oversized_html.into_bytes(),
            "Editor",
            2,
        );
        let (item, reader, has_rich_format) =
            history_preview_payload(&oversized_hash, PreviewMode::Manual).unwrap();
        assert!(has_rich_format);
        assert!(reader.is_none());
        assert_eq!(item.content, "Plain fallback");
        reset_test_storage_config();
    }

    #[test]
    fn cleanup_keeps_preview_file_referenced_by_retained_item() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        let preview_path = seed_shared_link_preview(&app_data, 1);

        let first_cleanup = cleanup_older_than(30).unwrap();
        let shared_file_preserved = preview_path.exists();
        let old_item_removed = try_get_by_hash(&"old-link".to_string()).is_none();
        let retained_item_exists = try_get_by_hash(&"new-link".to_string()).is_some();

        cleanup_older_than(0).unwrap();
        let final_owner_removed_file = !preview_path.exists();
        reset_test_storage_config();

        assert_eq!(first_cleanup.items, 1);
        assert_eq!(first_cleanup.bytes, 0);
        assert!(shared_file_preserved);
        assert!(old_item_removed);
        assert!(retained_item_exists);
        assert!(final_owner_removed_file);
    }

    #[test]
    fn cleanup_preserves_favorites_and_tagged_records_in_estimate_and_delete() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();
        for (hash, favorite) in [
            ("ordinary", 0),
            ("favorite", 1),
            ("tagged", 0),
            ("tagged-favorite", 1),
        ] {
            db().execute(
                "insert into clipboard(hash, time, content, preview_content, item_type, search_index, source, app_source, app_icon_path, title_color, icon, label)
                 values(?1, 1, 'body', 'body', 'Text', 1, '', '', '', '', '', ?2)",
                rusqlite::params![hash, favorite],
            ).unwrap();
        }
        let tag = create_tag("Keep").unwrap();
        assign_tag("tagged", tag.id).unwrap();
        assign_tag("tagged-favorite", tag.id).unwrap();

        assert_eq!(cleanup_estimate(30).unwrap().items, 1);
        assert_eq!(cleanup_estimate(0).unwrap().items, 1);
        assert_eq!(cleanup_older_than(30).unwrap().items, 1);
        assert_eq!(cleanup_estimate(0).unwrap().items, 0);
        assert!(try_get_by_hash(&"ordinary".to_string()).is_none());
        for hash in ["favorite", "tagged", "tagged-favorite"] {
            assert!(try_get_by_hash(&hash.to_string()).is_some());
        }
        assert_eq!(list_tags().unwrap().len(), 1);
        reset_test_storage_config();
    }

    #[test]
    fn cleanup_keeps_attachment_referenced_by_a_protected_record() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        let preview_path = seed_shared_link_preview(&app_data, 1);
        set_favorite("new-link", true).unwrap();

        assert_eq!(cleanup_estimate(0).unwrap().items, 1);
        assert_eq!(cleanup_estimate(0).unwrap().bytes, 0);
        assert_eq!(cleanup_older_than(0).unwrap().items, 1);
        assert!(try_get_by_hash(&"old-link".to_string()).is_none());
        assert!(try_get_by_hash(&"new-link".to_string()).is_some());
        assert!(preview_path.exists());
        reset_test_storage_config();
    }

    #[test]
    fn cleanup_many_indexed_records_finishes_and_preserves_protected_results() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();
        for index in 0..100 {
            db().execute(
                "insert into clipboard(hash, time, content, preview_content, item_type, search_index, source, app_source, app_icon_path, title_color, icon, label)
                 values(?1, 1, 'cleanup benchmark', 'cleanup benchmark', 'Text', 1, '', '', '', '', '', 0)",
                [format!("cleanup-benchmark-{index}")],
            ).unwrap();
        }
        db().execute(
            "insert into clipboard(hash, time, content, preview_content, item_type, search_index, source, app_source, app_icon_path, title_color, icon, label)
             values('cleanup-protected', 1, 'cleanup benchmark', 'cleanup benchmark', 'Text', 1, '', '', '', '', '', 1)",
            [],
        ).unwrap();
        rebuild_search_index().unwrap();
        let start = std::time::Instant::now();
        assert_eq!(cleanup_older_than(0).unwrap().items, 100);
        eprintln!("cleanup 100 indexed records: {:?}", start.elapsed());
        assert!(try_get_by_hash(&"cleanup-protected".to_string()).is_some());
        assert_eq!(
            engine::search_page("benchmark", 0, 10).unwrap().hashes,
            vec!["cleanup-protected"]
        );
        reset_test_storage_config();
    }

    #[test]
    fn keyword_search_uses_index_beyond_the_old_scan_limit() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        seed_search_history(5001, |index| {
            if index == 5000 {
                "old indexed needle".to_string()
            } else {
                "other".to_string()
            }
        });
        rebuild_search_index().unwrap();

        let page = search("indexed needle", 0, 0, 36, "__all").unwrap();

        assert_eq!(page.list.len(), 1);
        assert_eq!(page.list[0].content, "old indexed needle");
        assert!(!page.has_more);
    }

    #[test]
    fn indexed_keyword_search_still_applies_database_filters() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        seed_search_history(2, |_| "shared needle".to_string());
        db().execute(
            "update clipboard set app_source = 'Code' where hash = 'search-test-1'",
            [],
        )
        .unwrap();
        rebuild_search_index().unwrap();

        let page = search("needle", 0, 0, 36, r#"__filter:{"app_sources":["Code"]}"#).unwrap();

        assert_eq!(page.list.len(), 1);
        assert_eq!(page.list[0].app_source, "Code");
    }

    #[test]
    fn indexed_keyword_search_scans_later_batches_for_filtered_matches() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        seed_search_history(450, |_| "shared needle".to_string());
        db().execute(
            "update clipboard set app_source = 'Code' where hash = 'search-test-449'",
            [],
        )
        .unwrap();
        rebuild_search_index().unwrap();

        let page = search("needle", 0, 0, 36, r#"__filter:{"app_sources":["Code"]}"#).unwrap();

        assert_eq!(page.list.len(), 1);
        assert_eq!(page.list[0].hash, "search-test-449");
        assert!(!page.has_more);
    }

    #[test]
    fn indexed_keyword_search_preserves_result_tags() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        seed_search_history(1, |_| "tagged needle".to_string());
        let clipboard_id: i64 = db()
            .query_row(
                "select id from clipboard where hash = 'search-test-0'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        db().execute(
            "insert into tags(id, name, created_at, updated_at) values(1, 'Important', 1, 1)",
            [],
        )
        .unwrap();
        db().execute(
            "insert into clipboard_tags(clipboard_id, tag_id, created_at) values(?1, 1, 1)",
            [clipboard_id],
        )
        .unwrap();
        rebuild_search_index().unwrap();

        let page = search("needle", 0, 0, 36, "__all").unwrap();

        assert_eq!(page.list.len(), 1);
        assert_eq!(page.list[0].tags[0].name, "Important");
    }

    #[test]
    fn keyword_search_paginates_without_skipping_matches() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        seed_search_history(5040, |index| {
            if index >= 5000 {
                format!("needle-{index}")
            } else {
                "other".to_string()
            }
        });

        let first = search("needle", 0, 0, 36, "__all").unwrap();
        assert_eq!(first.list.len(), 36);
        assert!(first.has_more);
        let second = search("needle", first.next_id, first.next_time, 36, "__all").unwrap();

        assert_eq!(second.list.len(), 4);
        assert!(!second.has_more);
        let first_hashes = first
            .list
            .iter()
            .map(|item| item.hash.as_str())
            .collect::<HashSet<_>>();
        assert!(second
            .list
            .iter()
            .all(|item| !first_hashes.contains(item.hash.as_str())));
    }

    #[test]
    fn keyword_search_stops_when_a_newer_request_supersedes_it() {
        use std::cell::Cell;

        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        seed_search_history(600, |_| "other".to_string());
        let checks = Cell::new(0);

        let page = search_with_cancellation("needle", 0, 0, 36, "__all", || {
            let next = checks.get() + 1;
            checks.set(next);
            next < 2
        })
        .unwrap();

        assert!(page.is_none());
        assert_eq!(checks.get(), 2);
    }

    #[test]
    fn filter_query_owns_dynamic_sql() {
        let filter = SearchFilter {
            app_sources: Some(vec!["Code".to_string(), "Terminal".to_string()]),
            ..Default::default()
        };

        let (sql, params) = build_filter_query(&filter, HistoryCursor::default(), 36);

        let _: &String = &sql;
        assert!(sql.contains("app_source in (?, ?)"));
        // 4 个行值游标参数 + 2 个 app_source 参数 + 1 个 limit 参数 = 7。
        assert_eq!(params.len(), 7);
    }

    #[test]
    fn file_filter_query_excludes_disk_backed_long_text() {
        let file_filter = SearchFilter {
            item_type: Some("File".to_string()),
            ..Default::default()
        };
        let text_filter = SearchFilter {
            item_type: Some("Text".to_string()),
            ..Default::default()
        };

        let (_, file_params) = build_filter_query(&file_filter, HistoryCursor::default(), 36);
        let (_, text_params) = build_filter_query(&text_filter, HistoryCursor::default(), 36);

        assert!(file_params.contains(&Value::Text("File".to_string())));
        assert!(!file_params.contains(&Value::Text("TextFile".to_string())));
        assert!(text_params.contains(&Value::Text("Text".to_string())));
        assert!(text_params.contains(&Value::Text("TextFile".to_string())));

        // The shipping query categorizes by stored identity, independently
        // of the single-image File card's visual header.
        let image_filter = SearchFilter {
            item_type: Some("Image".into()),
            ..Default::default()
        };
        let (_, image_params) = build_filter_query(&image_filter, HistoryCursor::default(), 36);
        assert!(image_params.contains(&Value::Text("Image".into())));
        assert!(!image_params.contains(&Value::Text("File".into())));
    }

    #[test]
    fn filter_queries_hit_composite_indexes_without_temp_btree_and_keep_cursor_order() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        db::init_schema(&conn).unwrap();
        // 插入含相同 time 不同 id 以及置顶与非置顶记录，验证四维行值游标与复合索引执行计划。
        for (i, (time, item_type, label, pinned, pinned_at)) in [
            (1000_i64, "Text", 0_i64, 0_i64, 0_i64),
            (1000, "Image", 1, 0, 0),
            (1000, "Text", 1, 0, 0),
            (2000, "Image", 0, 0, 0),
            (2000, "Text", 1, 0, 0),
            (3000, "Image", 1, 0, 0),
        ]
        .into_iter()
        .enumerate()
        {
            conn.execute(
                "INSERT INTO clipboard(hash,time,content,preview_content,item_type,search_index,source,app_source,app_icon_path,title_color,label,pinned,pinned_at)
                 VALUES(?1,?2,?3,?4,?5,1,'','Code','','',?6,?7,?8)",
                rusqlite::params![format!("h-{i}"), time, format!("body-{i}"), format!("body-{i}"), item_type, label, pinned, pinned_at],
            )
            .unwrap();
        }

        let explain = |filter: &SearchFilter, cursor: HistoryCursor| -> Vec<String> {
            let (sql, params) = build_filter_query(filter, cursor, 36);
            let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            stmt.query_map(params_from_iter(params), |row| row.get::<_, String>(3))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };

        let cases = [
            (
                "all",
                SearchFilter {
                    mode: Some("all".into()),
                    ..Default::default()
                },
                "idx_clipboard_pinned_time_id",
            ),
            (
                "favorite",
                SearchFilter {
                    mode: Some("favorite".into()),
                    favorite: Some(true),
                    ..Default::default()
                },
                "idx_clipboard_label_pinned_time_id",
            ),
            (
                "image",
                SearchFilter {
                    mode: Some("all".into()),
                    item_type: Some("Image".into()),
                    ..Default::default()
                },
                "idx_clipboard_type_pinned_time_id",
            ),
        ];

        for (name, filter, expected_index) in cases {
            for (page_kind, cursor) in [
                ("first_page", HistoryCursor::default()),
                (
                    "next_pinned_page",
                    HistoryCursor {
                        pinned: true,
                        pinned_at: 5000,
                        time: 1000,
                        id: 2,
                    },
                ),
                (
                    "next_unpinned_page",
                    HistoryCursor {
                        pinned: false,
                        pinned_at: 0,
                        time: 2000,
                        id: 5,
                    },
                ),
            ] {
                let plans = explain(&filter, cursor);
                let joined = plans.join(" | ");
                assert!(
                    joined.contains(expected_index),
                    "{name}/{page_kind} 应命中索引 {expected_index}，实际计划：{joined}"
                );
                assert!(
                    !joined.contains("USE TEMP B-TREE FOR ORDER BY"),
                    "{name}/{page_kind} 不应出现临时 B-Tree 排序，实际计划：{joined}"
                );
            }
        }

        // 验证相同 time 下按 id DESC 翻页不漏行、不重行。
        let all_filter = SearchFilter {
            mode: Some("all".into()),
            ..Default::default()
        };
        let (sql1, params1) = build_filter_query(&all_filter, HistoryCursor::default(), 3);
        let page1: Vec<(u64, u64)> = conn
            .prepare(&sql1)
            .unwrap()
            .query_map(params_from_iter(params1), |row| {
                Ok((row.get::<_, u64>("id")?, row.get::<_, u64>("time")?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(page1, vec![(6, 3000), (5, 2000), (4, 2000)]);

        let (last_id, last_time) = *page1.last().unwrap();
        let (sql2, params2) = build_filter_query(
            &all_filter,
            HistoryCursor {
                pinned: false,
                pinned_at: 0,
                time: last_time,
                id: last_id,
            },
            10,
        );
        let page2: Vec<(u64, u64)> = conn
            .prepare(&sql2)
            .unwrap()
            .query_map(params_from_iter(params2), |row| {
                Ok((row.get::<_, u64>("id")?, row.get::<_, u64>("time")?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(page2, vec![(3, 1000), (2, 1000), (1, 1000)]);

        conn.execute(
            "UPDATE clipboard SET pinned=1, pinned_at=777, time=1000",
            [],
        )
        .unwrap();
        let mut cursor = HistoryCursor::default();
        for expected in [[6, 5], [4, 3], [2, 1]] {
            let (sql, params) = build_filter_query(&all_filter, cursor, 2);
            let ids = conn
                .prepare(&sql)
                .unwrap()
                .query_map(params_from_iter(params), |row| row.get::<_, u64>("id"))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(ids, expected);
            cursor = HistoryCursor {
                pinned: true,
                pinned_at: 777,
                time: 1000,
                id: ids[1],
            };
        }
    }

    #[test]
    fn collect_history_refs_batches_tags_and_winui_projection_skips_source_artwork_io() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config::default());
        db::try_init().unwrap();

        let conn = db();
        conn.execute_batch(
            "INSERT INTO clipboard(id,hash,time,content,preview_content,item_type,search_index,source,app_source,app_icon_path,title_color,label)
             VALUES (10,'ref-a',2000,'hello','hello','Text',1,'','Google Chrome','','',0),
                    (11,'ref-b',1000,'world','world','Text',1,'','Visual Studio Code','','',1);
             INSERT INTO tags(id,name,created_at,updated_at) VALUES (1,'beta',1,1),(2,'Alpha',1,1),(3,'gamma',1,1);
             INSERT INTO clipboard_tags(clipboard_id,tag_id,created_at) VALUES (10,1,1),(10,2,1),(11,3,1);",
        )
        .unwrap();
        drop(conn);

        // React/通用路径与 WinUI 轻量路径返回的批量标签集合与排序应与单条查询完全等价。
        let standard = history_ref_page("", HistoryCursor::default(), 36, "__all", || true)
            .unwrap()
            .unwrap();
        let winui = history_ref_page_for_winui("", HistoryCursor::default(), 36, "__all", || true)
            .unwrap()
            .unwrap();
        assert_eq!(standard.list.len(), 2);
        assert_eq!(winui.list.len(), 2);
        fn tag_pairs(tags: &[ItemTag]) -> Vec<(i64, &str)> {
            tags.iter().map(|tag| (tag.id, tag.name.as_str())).collect()
        }
        for (std_ref, winui_ref) in standard.list.iter().zip(winui.list.iter()) {
            assert_eq!(std_ref.id, winui_ref.id);
            assert_eq!(std_ref.hash, winui_ref.hash);
            let single_tags = tags_for_clipboard_id(std_ref.id as i64).unwrap();
            assert_eq!(tag_pairs(&std_ref.tags), tag_pairs(&single_tags));
            assert_eq!(tag_pairs(&winui_ref.tags), tag_pairs(&single_tags));
        }
        assert_eq!(
            winui.list[0]
                .tags
                .iter()
                .map(|tag| tag.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Alpha", "beta"]
        );
        // 通用路径保留来源图标与主色解析；WinUI 轻量路径跳过来源图标/主色解析（保留库内原值）。
        assert!(!standard.list[0].app_icon_path.is_empty());
        assert!(winui.list[0].app_icon_path.is_empty());
        assert!(winui.list[0].title_color.is_empty());
    }

    #[test]
    fn legacy_schema_upgrades_with_pin_columns_and_preserves_rows() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("vpaste.db");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE clipboard(
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                hash TEXT NOT NULL,
                time INTEGER NOT NULL,
                content TEXT,
                preview_content TEXT,
                item_type TEXT,
                search_index INTEGER DEFAULT 0,
                source TEXT,
                app_source TEXT DEFAULT '',
                app_icon_path TEXT DEFAULT '',
                title_color TEXT DEFAULT '',
                icon BLOB,
                label INTEGER DEFAULT 0
            );
            CREATE UNIQUE INDEX hash ON clipboard(hash);
            CREATE TABLE label(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT UNIQUE, priority INTEGER DEFAULT 0);
            CREATE TABLE tags(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT UNIQUE, created_at INTEGER DEFAULT 0, updated_at INTEGER DEFAULT 0);
            CREATE TABLE clipboard_tags(clipboard_id INTEGER NOT NULL, tag_id INTEGER NOT NULL, created_at INTEGER DEFAULT 0, PRIMARY KEY(clipboard_id, tag_id));
            CREATE TABLE paste_queue(
                hash TEXT PRIMARY KEY NOT NULL,
                position INTEGER NOT NULL,
                queued_at INTEGER NOT NULL,
                time INTEGER NOT NULL,
                content TEXT NOT NULL,
                preview_content TEXT NOT NULL,
                item_type TEXT NOT NULL,
                search_index INTEGER DEFAULT 0,
                source TEXT DEFAULT '',
                app_source TEXT DEFAULT '',
                app_icon_path TEXT DEFAULT '',
                title_color TEXT DEFAULT '',
                icon BLOB,
                label INTEGER DEFAULT 0
            );
            INSERT INTO clipboard(id, hash, time, content, preview_content, item_type, label)
            VALUES (1, 'legacy-pin-row', 12345, 'old text', 'old text', 'Text', 1);",
        )
        .unwrap();

        db::validate_schema(&conn).unwrap();
        db::init_schema(&conn).unwrap();

        let (content, label, pinned, pinned_at): (String, i64, i64, i64) = conn
            .query_row(
                "SELECT content, label, pinned, pinned_at FROM clipboard WHERE hash = 'legacy-pin-row'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(content, "old text");
        assert_eq!(label, 1);
        assert_eq!(pinned, 0);
        assert_eq!(pinned_at, 0);

        let user_version: u32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(user_version, 1);
    }

    #[test]
    fn pinned_sorting_duplicate_touch_unpin_across_all_views_and_cursors() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config::default());
        db::init();

        let conn = db();
        conn.execute_batch(
            "INSERT INTO clipboard(id, hash, time, content, preview_content, item_type, search_index, source, title_color, label, pinned, pinned_at)
             VALUES
                (1, 'pin-older-fav', 1000, 'pin needle older', 'pin needle older', 'Text', 1, '', '', 1, 1, 5000),
                (2, 'pin-newer-fav', 2000, 'pin needle newer', 'pin needle newer', 'Text', 1, '', '', 1, 1, 9000),
                (3, 'normal-newest-fav', 9000, 'pin needle unpinned newest', 'pin needle unpinned newest', 'Text', 1, '', '', 1, 0, 0),
                (4, 'normal-mid', 6000, 'pin needle unpinned mid', 'pin needle unpinned mid', 'Text', 1, '', '', 0, 0, 0),
                (5, 'normal-oldest', 3000, 'pin needle unpinned oldest', 'pin needle unpinned oldest', 'Text', 1, '', '', 0, 0, 0),
                (6, 'pin-other-type', 500, 'other image caption', 'other image caption', 'Image', 1, '', '', 0, 1, 4000);
             INSERT INTO tags(id, name, created_at, updated_at) VALUES (1, 'Work', 1, 1);
             INSERT INTO clipboard_tags(clipboard_id, tag_id, created_at) VALUES (1, 1, 1), (2, 1, 1), (3, 1, 1);",
        )
        .unwrap();
        drop(conn);
        crate::clipboard::rebuild_search_index().unwrap();

        // 1. 全部视图四维游标逐页拉取（每次 2 条）不遗漏不重复且跨越置顶->未置顶边界。
        let p1 = history_ref_page("", HistoryCursor::default(), 2, "__all", || true)
            .unwrap()
            .unwrap();
        assert_eq!(
            p1.list.iter().map(|r| r.hash.as_str()).collect::<Vec<_>>(),
            vec!["pin-newer-fav", "pin-older-fav"]
        );
        assert!(p1.has_more);
        let c1 = HistoryCursor {
            pinned: p1.next_pinned,
            pinned_at: p1.next_pinned_at,
            time: p1.next_time,
            id: p1.next_id,
        };
        let p2 = history_ref_page("", c1, 2, "__all", || true)
            .unwrap()
            .unwrap();
        assert_eq!(
            p2.list.iter().map(|r| r.hash.as_str()).collect::<Vec<_>>(),
            vec!["pin-other-type", "normal-newest-fav"]
        );
        assert!(p2.has_more);
        let c2 = HistoryCursor {
            pinned: p2.next_pinned,
            pinned_at: p2.next_pinned_at,
            time: p2.next_time,
            id: p2.next_id,
        };
        let p3 = history_ref_page("", c2, 2, "__all", || true)
            .unwrap()
            .unwrap();
        assert_eq!(
            p3.list.iter().map(|r| r.hash.as_str()).collect::<Vec<_>>(),
            vec!["normal-mid", "normal-oldest"]
        );
        let c3 = HistoryCursor {
            pinned: p3.next_pinned,
            pinned_at: p3.next_pinned_at,
            time: p3.next_time,
            id: p3.next_id,
        };
        let p4 = history_ref_page("", c3, 2, "__all", || true)
            .unwrap()
            .unwrap();
        assert!(p4.list.is_empty());
        assert!(!p4.has_more);

        // 2. 收藏 / 记录标签 / 自定义筛选页 / 关键词搜索视图统一置顶在先，且不混入不匹配条件的置顶卡。
        for (filter, expected) in [
            (
                "__favorite",
                vec!["pin-newer-fav", "pin-older-fav", "normal-newest-fav"],
            ),
            (
                r#"__filter:{"record_tag_ids":[1]}"#,
                vec!["pin-newer-fav", "pin-older-fav", "normal-newest-fav"],
            ),
            (
                r#"__filter:{"mode":"custom","item_type":"Text"}"#,
                vec![
                    "pin-newer-fav",
                    "pin-older-fav",
                    "normal-newest-fav",
                    "normal-mid",
                    "normal-oldest",
                ],
            ),
        ] {
            let view = history_ref_page("", HistoryCursor::default(), 10, filter, || true)
                .unwrap()
                .unwrap();
            assert_eq!(
                view.list
                    .iter()
                    .map(|r| r.hash.as_str())
                    .collect::<Vec<_>>(),
                expected,
                "filter {filter}"
            );
        }
        let searched = history_ref_page("needle", HistoryCursor::default(), 10, "__all", || true)
            .unwrap()
            .unwrap();
        assert_eq!(
            searched
                .list
                .iter()
                .map(|r| r.hash.as_str())
                .collect::<Vec<_>>(),
            vec![
                "pin-newer-fav",
                "pin-older-fav",
                "normal-newest-fav",
                "normal-mid",
                "normal-oldest",
            ]
        );

        let query = crate::history_views::HistoryQuery {
            label: "__favorite".into(),
            keywords: "needle".into(),
        };
        let anchor = crate::history_views::HistoryAnchor {
            hash: "pin-older-fav".into(),
            id: 1,
            time: 1000,
            pinned: true,
            pinned_at: 5000,
        };
        assert_eq!(history_ref_seek(&query, &anchor, || true).unwrap().0, 1);
        let mut cursor = HistoryCursor::default();
        for expected in ["pin-newer-fav", "pin-older-fav", "normal-newest-fav"] {
            let page = native_history_ref_page(&query.keywords, cursor, 1, &query.label, || true)
                .unwrap()
                .unwrap();
            assert_eq!(page.list[0].hash, expected);
            cursor = HistoryCursor {
                pinned: page.next_pinned,
                pinned_at: page.next_pinned_at,
                time: page.next_time,
                id: page.next_id,
            };
        }

        // 3. 重复复制与粘贴 touch 保留 pinned 和原 pinned_at（置顶区顺序不被打乱）。
        let dup_item = Item {
            id: 0,
            hash: "pin-older-fav".into(),
            content: "pin needle older".into(),
            item_type: ItemType::Text,
            preview_content: "pin needle older".into(),
            text_content: "pin needle older".into(),
            rich_html: String::new(),
            app_source: "Editor".into(),
            source_metadata: Default::default(),
            app_icon_path: String::new(),
            title_color: String::new(),
            time: 20_000,
            search_index: 0,
            label: 1,
            pinned: false,
            pinned_at: 0,
            tags: vec![],
        };
        insert(&dup_item, "pin needle older");
        touch("pin-older-fav").unwrap();
        let (after_pin, after_pinned_at): (i64, u64) = db()
            .query_row(
                "SELECT pinned, pinned_at FROM clipboard WHERE hash = 'pin-older-fav'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(after_pin, 1);
        assert_eq!(after_pinned_at, 5000);

        // 4. 取消置顶后按原/当前 time 回到时间线位置。
        set_pin("pin-newer-fav", false).unwrap();
        let unpinned_view = history_ref_page("", HistoryCursor::default(), 10, "__all", || true)
            .unwrap()
            .unwrap();
        assert_eq!(
            unpinned_view
                .list
                .iter()
                .map(|r| r.hash.as_str())
                .collect::<Vec<_>>(),
            vec![
                "pin-older-fav",
                "pin-other-type",
                "normal-newest-fav",
                "normal-mid",
                "normal-oldest",
                "pin-newer-fav",
            ]
        );

        crate::search::engine::shutdown_runtime_for_tests();
        crate::config::save(crate::config::Config::default());
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = None;
    }

    #[test]
    fn cleanup_paths_protect_pinned_items_and_exclude_from_count_quota() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config::default());
        db::init();

        let now = current_timestamp_millis();
        let conn = db();
        conn.execute_batch(&format!(
            "INSERT INTO clipboard(id, hash, time, content, preview_content, item_type, label, pinned, pinned_at)
             VALUES
                (1, 'pinned-old', 1000, 'pinned old', 'pinned old', 'Text', 0, 1, 8888),
                (2, 'unpinned-old', 2000, 'unpinned old', 'unpinned old', 'Text', 0, 0, 0),
                (3, 'unpinned-mid', {mid}, 'unpinned mid', 'unpinned mid', 'Text', 0, 0, 0),
                (4, 'unpinned-new', {now}, 'unpinned new', 'unpinned new', 'Text', 0, 0, 0);",
            mid = now - 100,
            now = now
        ))
        .unwrap();
        drop(conn);

        // 手动与自动按天清理仅选中 unpinned-old，保护 pinned-old。
        let manual = cleanup_candidates(1, false).unwrap();
        assert_eq!(
            manual.iter().map(|c| c.hash.as_str()).collect::<Vec<_>>(),
            vec!["unpinned-old"]
        );
        let auto_days =
            auto_cleanup_candidates(crate::config::AutoCleanupPolicy::Days(1), usize::MAX).unwrap();
        assert_eq!(
            auto_days
                .iter()
                .map(|c| c.hash.as_str())
                .collect::<Vec<_>>(),
            vec!["unpinned-old"]
        );

        // 按条数保留 Count(2)：pinned-old 不占普通留存名额，unpinned-mid 与 unpinned-new 均保留，仅清理 unpinned-old。
        let auto_count =
            auto_cleanup_candidates(crate::config::AutoCleanupPolicy::Count(2), usize::MAX)
                .unwrap();
        assert_eq!(
            auto_count
                .iter()
                .map(|c| c.hash.as_str())
                .collect::<Vec<_>>(),
            vec!["unpinned-old"]
        );

        cleanup_older_than(1).unwrap();
        let remaining: Vec<String> = db()
            .prepare("SELECT hash FROM clipboard ORDER BY id ASC")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            remaining,
            vec!["pinned-old", "unpinned-mid", "unpinned-new"]
        );

        crate::config::save(crate::config::Config::default());
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = None;
    }

    #[test]
    fn concurrent_searches_only_rebuild_once_when_index_not_ready() {
        use std::sync::{Arc, Barrier};

        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().to_string_lossy().into());
        crate::config::save(crate::config::Config::default());
        db::init();
        engine::shutdown_runtime_for_tests();
        db().execute(
            "INSERT INTO clipboard(hash,time,content,preview_content,item_type,source,app_source,app_icon_path,title_color,search_index,label)
             VALUES ('storm-1', 100, 'concurrent storm needle', 'concurrent storm needle', 'Text', '', 'Browser', '', '', 0, 0)",
            [],
        )
        .unwrap();
        engine::invalidate();
        assert!(!engine::is_ready());
        engine::reset_rebuild_executions_for_tests();

        let barrier = Arc::new(Barrier::new(3));
        let mut handles = Vec::new();
        for _ in 0..3 {
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                history_ref_page_for_winui(
                    "storm needle",
                    HistoryCursor::default(),
                    10,
                    "__all",
                    || true,
                )
            }));
        }
        for handle in handles {
            let page = handle
                .join()
                .expect("search worker thread joined")
                .expect("concurrent search should succeed")
                .expect("active search should not be cancelled");
            assert_eq!(page.list.len(), 1);
            assert_eq!(page.list[0].hash, "storm-1");
        }
        assert_eq!(
            engine::rebuild_executions_for_tests(),
            1,
            "多个并发搜索同时撞上 !is_ready() 时，通过 Double-Checked Locking 只应执行 1 次全量重建"
        );

        engine::shutdown_runtime_for_tests();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = None;
    }

    #[test]
    fn cancelled_search_skips_on_demand_rebuild() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().to_string_lossy().into());
        crate::config::save(crate::config::Config::default());
        db::init();
        engine::shutdown_runtime_for_tests();
        db().execute(
            "INSERT INTO clipboard(hash,time,content,preview_content,item_type,source,app_source,app_icon_path,title_color,search_index,label)
             VALUES ('cancel-1', 100, 'cancelled query needle', 'cancelled query needle', 'Text', '', 'Browser', '', '', 0, 0)",
            [],
        )
        .unwrap();
        engine::invalidate();
        assert!(!engine::is_ready());
        engine::reset_rebuild_executions_for_tests();

        // 模拟进入搜索前有效，但即将进入按需重建时已被新输入淘汰。
        let calls = AtomicUsize::new(0);
        let result = search_stored_batch_with_cancellation(
            "cancelled query",
            HistoryCursor::default(),
            10,
            "__all",
            || calls.fetch_add(1, Ordering::SeqCst) == 0,
        )
        .unwrap();
        assert!(result.is_none(), "已淘汰的查询应直接取消返回 None");
        assert_eq!(
            engine::rebuild_executions_for_tests(),
            0,
            "已淘汰的查询绝不应触发按需重建"
        );

        engine::shutdown_runtime_for_tests();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = None;
    }

    fn wrap_test_cf_html(body: &str, trailing: &[u8]) -> Vec<u8> {
        let frag_start = body.find("<!--StartFragment-->").unwrap_or(0);
        let frag_end = body
            .find("<!--EndFragment-->")
            .map(|i| i + "<!--EndFragment-->".len())
            .unwrap_or(body.len());
        let placeholder = format!(
            "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\nStartFragment:{:010}\r\nEndFragment:{:010}\r\n",
            0, 0, 0, 0
        );
        let start_html = placeholder.len();
        let end_html = start_html + body.len();
        let header = format!(
            "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\nStartFragment:{:010}\r\nEndFragment:{:010}\r\n",
            start_html,
            end_html,
            start_html + frag_start,
            start_html + frag_end
        );
        let mut out = Vec::with_capacity(end_html + trailing.len());
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(body.as_bytes());
        out.extend_from_slice(trailing);
        out
    }

    #[test]
    fn word_mac_recapture_with_matching_ole_bookmark_preserves_first_copy() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().to_string_lossy().into_owned(),
            ..Default::default()
        });
        db::init();
        let copy = |html: &str, rtf: &str, bundle: &str| {
            capture_rich_text_from_app(
                "Sample text".into(),
                Some(html.as_bytes().to_vec()),
                Some(rtf.as_bytes().to_vec()),
                None,
                "Microsoft Word",
                "",
                CaptureContext::from(false).with_source(SourceMetadata {
                    bundle_id: bundle.into(),
                    ..Default::default()
                }),
            )
            .unwrap()
        };
        let word = "com.microsoft.Word";
        let html = "<html xmlns:w=\"urn:schemas-microsoft-com:office:word\"><!--StartFragment--><p class=MsoNormal><span style='color:red'>Sample text</span></p><!--EndFragment--></html>";
        let marked = html
            .replace("<span", "<a name=\"OLE_LINK1\"><span")
            .replace("</p>", "</a></p>")
            .replace("Sample text", "Sample\r\ntext");
        let rtf = r"{\rtf1\ansi\insrsid1 Sample text\par}";
        let linked =
            r"{\rtf1\ansi\insrsid2 {\*\bkmkstart OLE_LINK1}Sample text{\*\bkmkend OLE_LINK1}\par}";
        let first = copy(html, rtf, word);
        assert_eq!(first, copy(&marked, linked, word));
        assert_eq!(
            fs::read(
                restore_meta(&stored_history_item(&first).unwrap().source, false)
                    .unwrap()
                    .unwrap()
                    .rtf_path
            )
            .unwrap(),
            rtf.as_bytes()
        );
        assert_ne!(first, copy(&marked.replace("red", "blue"), linked, word));
        assert_ne!(
            first,
            copy(
                &marked.replace("Sample\r\ntext", "Sample  text"),
                linked,
                word
            )
        );
        assert_ne!(
            first,
            copy(&marked, &linked.replace("Sample", r"\b Sample"), word)
        );
        assert_ne!(
            first,
            copy(&marked, &linked.replace("OLE_LINK1", "OLE_LINK2"), word)
        );
        assert_ne!(first, copy(&marked, linked, "other.app"));
        reset_test_storage_config();
    }

    #[test]
    fn word_equivalent_rich_captures_dedup_preserve_metadata_and_enqueue_in_paste_queue() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();
        crate::paste_queue::set_active(false);
        let _ = crate::paste_queue::clear();

        let html_body = "<html><head><link rel=File-List href=\"file:///C:/Temp/msohtmlclip1/01/filelist.xml\"><style>.p{font-weight:700}</style></head><body><!--StartFragment--><p class=p>AuditWordText-001</p><!--EndFragment--></body></html>";
        let html_1 = wrap_test_cf_html(html_body, b"");
        let html_2 = wrap_test_cf_html(html_body, b"\0\0");
        let html_3 = wrap_test_cf_html(html_body, b"\0");

        let rtf_1 = concat!(
            "{\\rtf1\\ansi\\deff0",
            "{\\*\\rsidtbl \\rsid100001\\rsid200002}",
            "{\\*\\xmlnstbl {\\xmlns1 http://schemas.microsoft.com/office/word/2003/wordml}}",
            "{\\*\\datastore 010500000200000071f44f9700000000}",
            "\\pard\\b\\insrsid3959082 AuditWordText-001\\par}\0"
        )
        .as_bytes()
        .to_vec();
        let rtf_2 = concat!(
            "{\\rtf1\\ansi\\deff0",
            "{\\*\\rsidtbl \\rsid100001\\rsid300003}",
            "{\\*\\xmlnstbl {\\xmlns1 http://schemas.microsoft.\r\ncom/office/word/2003/wordml}}",
            "{\\*\\datastore 010500000200000099f44f9700000000}",
            "\\pard\\b\\insrsid15606852 AuditWordText-001\\par}\0"
        )
        .as_bytes()
        .to_vec();
        let rtf_3 = concat!(
            "{\\rtf1\\ansi\\deff0",
            "{\\*\\rsidtbl \\rsid100001\\rsid400004}",
            "{\\*\\xmlnstbl {\\xmlns1 http://schemas.microsoft.com/office/word/2003/wordml}}",
            "{\\*\\datastore 0105000002000000bef44f9700000000}",
            "\\pard\\b\\insrsid7632896\r\nAuditWordText-001\\par}\0"
        )
        .as_bytes()
        .to_vec();

        // 第 1 次复制入库。
        let h1 = capture_rich_text_from_app(
            "AuditWordText-001".into(),
            Some(html_1),
            Some(rtf_1.clone()),
            None,
            "WINWORD",
            "",
            CaptureContext {
                time: 1_000,
                queue_epoch: None,
            },
        )
        .unwrap();
        let row1: (i64, String) = db()
            .query_row(
                "SELECT id, source FROM clipboard WHERE hash = ?1",
                [&h1],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let meta1 = rich_meta_from_source(&row1.1).unwrap();
        // 为首条记录打上置顶与标签，验证等价命中时 100% 保留。
        db().execute(
            "UPDATE clipboard SET pinned = 1, pinned_at = 555, label = 3 WHERE hash = ?1",
            [&h1],
        )
        .unwrap();

        // 第 2 次复制（仅动态噪声变化，队列关闭）：应复用到同一 hash 并刷新 time，保留 id/pinned/label/原附件。
        let h2 = capture_rich_text_from_app(
            "AuditWordText-001".into(),
            Some(html_2),
            Some(rtf_2),
            None,
            "WINWORD",
            "",
            CaptureContext {
                time: 2_000,
                queue_epoch: None,
            },
        )
        .unwrap();
        assert_eq!(h2, h1);
        let total_rows: i64 = db()
            .query_row("SELECT COUNT(*) FROM clipboard", [], |row| row.get(0))
            .unwrap();
        assert_eq!(total_rows, 1);
        let (id2, time2, pinned2, pinned_at2, label2, source2): (i64, u64, bool, u64, u64, String) =
            db().query_row(
                "SELECT id, time, pinned, pinned_at, label, source FROM clipboard WHERE hash = ?1",
                [&h1],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(id2, row1.0);
        assert_eq!(time2, 2_000);
        assert!(pinned2);
        assert_eq!(pinned_at2, 555);
        assert_eq!(label2, 3);
        assert_eq!(source2, row1.1);
        assert_eq!(fs::read(&meta1.rtf_path).unwrap(), rtf_1);

        // 第 3 次复制（粘贴队列开启）：必须走完整入库+入队路径，不能仅 touch 漏入队！
        crate::paste_queue::set_active(true);
        let epoch = crate::paste_queue::activation_epoch();
        let h3 = capture_rich_text_from_app(
            "AuditWordText-001".into(),
            Some(html_3),
            Some(rtf_3),
            None,
            "WINWORD",
            "",
            CaptureContext {
                time: 3_000,
                queue_epoch: Some(epoch),
            },
        )
        .unwrap();
        assert_eq!(h3, h1);
        let total_rows_after_queue: i64 = db()
            .query_row("SELECT COUNT(*) FROM clipboard", [], |row| row.get(0))
            .unwrap();
        assert_eq!(total_rows_after_queue, 1);
        let queued = crate::paste_queue::ordered_hashes().unwrap();
        assert_eq!(queued, vec![h1.clone()]);

        crate::paste_queue::set_active(false);
        let _ = crate::paste_queue::clear();
        reset_test_storage_config();
    }

    #[test]
    fn word_equivalent_shppict_with_jittering_nonshppict_dedups_while_different_images_stay_separate(
    ) {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        // 两次不同图片故意共享相同的 msohtmlclip 临时路径，验证仅凭 RTF 自包含 shppict 判定，绝不重读外部路径误并。
        let html = wrap_test_cf_html(
            "<html><body><!--StartFragment--><p>WordImgDoc</p><v:imagedata src=\"file:///C:/Temp/msohtmlclip1/01/clip_image001.png\"/><!--EndFragment--></body></html>",
            b"",
        );
        let rtf_img_a_1 = b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid101}{\\*\\datastore 010500001111}\\insrsid101{\\*\\shppict{\\pict\\pngblip 89504e4701020304}}{\\nonshppict{\\pict\\wmetafile8 aaaa1111}}WordImgDoc\\par}\0".to_vec();
        let rtf_img_a_2 = b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid202}{\\*\\datastore 010500002222}\\insrsid202{\\*\\shppict{\\pict\\pngblip 89504e4701020304}}{\\nonshppict{\\pict\\wmetafile8 bbbb9999}}WordImgDoc\\par}\0".to_vec();
        let rtf_img_b = b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid303}{\\*\\datastore 010500003333}\\insrsid303{\\*\\shppict{\\pict\\pngblip 89504e47ffffffff}}{\\nonshppict{\\pict\\wmetafile8 aaaa1111}}WordImgDoc\\par}\0".to_vec();

        let h_a1 = insert_rich_text_from_app(
            "WordImgDoc".into(),
            Some(html.clone()),
            Some(rtf_img_a_1),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_a2 = insert_rich_text_from_app(
            "WordImgDoc".into(),
            Some(html.clone()),
            Some(rtf_img_a_2),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_b = insert_rich_text_from_app(
            "WordImgDoc".into(),
            Some(html),
            Some(rtf_img_b),
            None,
            "WINWORD",
            "",
        )
        .unwrap();

        assert_eq!(h_a1, h_a2);
        assert_ne!(h_a1, h_b);
        let total_rows: i64 = db()
            .query_row("SELECT COUNT(*) FROM clipboard", [], |row| row.get(0))
            .unwrap();
        assert_eq!(total_rows, 2);

        reset_test_storage_config();
    }

    #[test]
    fn equivalent_rich_capture_rejects_semantic_cross_app_ambiguous_and_external_unverified_cases()
    {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        // 1. 跨应用与匿名空来源绝不误合并。
        let html = wrap_test_cf_html(
            "<html><body><!--StartFragment--><p>SameText</p><!--EndFragment--></body></html>",
            b"",
        );
        let rtf_1 = b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid1}SameText}".to_vec();
        let rtf_2 = b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid2}SameText}".to_vec();
        let h_word = insert_rich_text_from_app(
            "SameText".into(),
            Some(html.clone()),
            Some(rtf_1.clone()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_chrome = insert_rich_text_from_app(
            "SameText".into(),
            Some(html.clone()),
            Some(rtf_2.clone()),
            None,
            "chrome",
            "",
        )
        .unwrap();
        let h_anon = insert_rich_text_from_app(
            "SameText".into(),
            Some(html.clone()),
            Some(b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid3}SameText}".to_vec()),
            None,
            "",
            "",
        )
        .unwrap();
        assert_ne!(h_word, h_chrome);
        assert_ne!(h_word, h_anon);
        assert_ne!(h_chrome, h_anon);

        // 2. 同应用不同样式 / 不同 \binN（内嵌 \0） / 孤立 nonshppict 绝不误合并。
        let h_bold = insert_rich_text_from_app(
            "Styled".into(),
            Some(html.clone()),
            Some(b"{\\rtf1\\ansi\\b Styled}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_italic = insert_rich_text_from_app(
            "Styled".into(),
            Some(html.clone()),
            Some(b"{\\rtf1\\ansi\\i Styled}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_bold, h_italic);

        let mut bin_a = b"{\\rtf1\\ansi{\\pict\\bin5 ".to_vec();
        bin_a.extend_from_slice(b"A\0}x1");
        bin_a.extend_from_slice(b"}BinDoc}");
        let mut bin_b = b"{\\rtf1\\ansi{\\pict\\bin5 ".to_vec();
        bin_b.extend_from_slice(b"A\0}x2");
        bin_b.extend_from_slice(b"}BinDoc}");
        let h_bin_a =
            insert_rich_text_from_app("BinDoc".into(), None, Some(bin_a), None, "WINWORD", "")
                .unwrap();
        let h_bin_b =
            insert_rich_text_from_app("BinDoc".into(), None, Some(bin_b), None, "WINWORD", "")
                .unwrap();
        assert_ne!(h_bin_a, h_bin_b);

        // 3. HTML 引用外部 msohtmlclip 图片且无自包含 PNG/RTF 嵌图时绝不误合并。
        let ext_html_1 = wrap_test_cf_html(
            "<html><body><!--StartFragment--><img src=\"file:///C:/Temp/msohtmlclip1/01/clip_image001.png\"/><!--EndFragment--></body></html>",
            b"",
        );
        let ext_html_2 = wrap_test_cf_html(
            "<html><body><!--StartFragment--><img src=\"file:///C:/Temp/msohtmlclip1/01/clip_image001.png\"/><!--EndFragment--></body></html>",
            b"\0",
        );
        let h_ext1 = insert_rich_text_from_app(
            "ExtImg".into(),
            Some(ext_html_1),
            Some(b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid1}ExtImg}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_ext2 = insert_rich_text_from_app(
            "ExtImg".into(),
            Some(ext_html_2),
            Some(b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid2}ExtImg}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_ext1, h_ext2);

        // 4. 歧义护栏：当库中已存在 2 条等价历史候选时，新捕获必须放弃合并并独立建行。
        let amb_html = wrap_test_cf_html(
            "<html><body><!--StartFragment--><p>AmbiguousDoc</p><!--EndFragment--></body></html>",
            b"",
        );
        let amb_rtf_1 = b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid11}AmbiguousDoc}".to_vec();
        let amb_rtf_2 = b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid22}AmbiguousDoc}".to_vec();
        let amb_rtf_3 = b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid33}AmbiguousDoc}".to_vec();
        // 先绕过等价匹配人工写入两条不同原始 hash 的遗留等价历史行。
        let hash_amb_1 =
            rich_text_history_hash("AmbiguousDoc", Some(&amb_html), Some(&amb_rtf_1), None);
        let hash_amb_2 =
            rich_text_history_hash("AmbiguousDoc", Some(&amb_html), Some(&amb_rtf_2), None);
        for (h, rtf_bytes) in [(&hash_amb_1, &amb_rtf_1), (&hash_amb_2, &amb_rtf_2)] {
            let hp = save_rich_format_to_disk(&amb_html, h, "cf_html")
                .unwrap()
                .into_path();
            let rp = save_rich_format_to_disk(rtf_bytes, h, "rtf")
                .unwrap()
                .into_path();
            let src = format!(
                "{}{}",
                RICH_META_PREFIX,
                serde_json::to_string(&RichClipboardMeta {
                    version: 1,
                    html_path: hp,
                    rtf_path: rp,
                    png_path: String::new(),
                })
                .unwrap()
            );
            db().execute(
                "INSERT INTO clipboard(hash,content,preview_content,time,title_color,item_type,icon,source,app_source,app_icon_path,search_index,source_is_remote,source_bundle_id)
                 VALUES (?1,'AmbiguousDoc','AmbiguousDoc',100,'','Text','',?2,'WINWORD','',0,0,'')",
                rusqlite::params![h, src],
            )
            .unwrap();
        }
        let h_amb_3 = insert_rich_text_from_app(
            "AmbiguousDoc".into(),
            Some(amb_html),
            Some(amb_rtf_3),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_amb_3, hash_amb_1);
        assert_ne!(h_amb_3, hash_amb_2);

        reset_test_storage_config();
    }

    #[test]
    fn store_equivalent_existing_item_refuses_insert_when_row_was_concurrently_deleted() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        let item = Item {
            id: 0,
            content: "DeletedDoc".into(),
            preview_content: "DeletedDoc".into(),
            text_content: String::new(),
            rich_html: String::new(),
            app_source: "WINWORD".into(),
            app_icon_path: String::new(),
            source_metadata: SourceMetadata::default(),
            hash: "missing-existing-hash".into(),
            title_color: String::new(),
            item_type: ItemType::Text,
            time: 1_234,
            search_index: 1,
            label: 0,
            pinned: false,
            pinned_at: 0,
            tags: Vec::new(),
        };
        let res = store_equivalent_existing_item(
            &item,
            "DeletedDoc",
            "vpaste-rich:{\"version\":1,\"html_path\":\"stale\",\"rtf_path\":\"stale\",\"png_path\":\"\"}",
            "WINWORD",
            "",
            CaptureContext {
                time: 1_234,
                queue_epoch: None,
            },
            EquivalentRowSnapshot {
                id: 999_999,
                hash: "missing-existing-hash",
                source: "vpaste-rich:{\"version\":1,\"html_path\":\"stale\",\"rtf_path\":\"stale\",\"png_path\":\"\"}",
                content: "DeletedDoc",
                app_source: "WINWORD",
                source_bundle_id: "",
            },
        );
        // 目标旧行已被并发删除时，绝不可 INSERT 写入悬空旧附件路径。
        assert_eq!(res, None);
        assert_eq!(count_by_hash(&"missing-existing-hash".to_string()), 0);

        reset_test_storage_config();
    }

    #[test]
    fn raw_html_comment_fake_cf_html_offsets_stay_separate_from_capture_entry() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        // 裸 HTML 含伪造注释 StartHTML:0 EndHTML:0（非 Version: 开头），必须原样保留并保持不同 href 分卡。
        let h_a = insert_rich_text_from_app(
            "Doc".into(),
            Some(b"<!--StartHTML:0 EndHTML:0--><a href=\"a\">Doc</a>".to_vec()),
            None,
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_b = insert_rich_text_from_app(
            "Doc".into(),
            Some(b"<!--StartHTML:0 EndHTML:0--><a href=\"b\">Doc</a>".to_vec()),
            None,
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_a, h_b);
        let total: i64 = db()
            .query_row("SELECT COUNT(*) FROM clipboard", [], |row| row.get(0))
            .unwrap();
        assert_eq!(total, 2);

        reset_test_storage_config();
    }

    #[test]
    fn html_quoted_gt_multi_url_and_empty_pict_or_plain_bin_reject_merge_from_capture_entry() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        // 1. 属性引号内含 '>' 的外部本地图片 + 仅改 \insrsid 号：外部图不可被提前截断，无自含图必须拒并。
        let quoted_gt_html = b"<img alt=\">\" src=\"file:///a.png\">Doc".to_vec();
        let h1 = insert_rich_text_from_app(
            "Doc".into(),
            Some(quoted_gt_html.clone()),
            Some(b"{\\rtf1\\insrsid1 Doc}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h2 = insert_rich_text_from_app(
            "Doc".into(),
            Some(quoted_gt_html),
            Some(b"{\\rtf1\\insrsid2 Doc}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h1, h2);

        // 2. 单标签内联多 url(...) + 仅 1 张合法 RTF 嵌图（证据 1 < 2）：必须拒并。
        let multi_url_html =
            b"<div style=\"background:url(file:///a.png), url('clip_image002.png')\">MultiUrl</div>"
                .to_vec();
        let h3 = insert_rich_text_from_app(
            "MultiUrl".into(),
            Some(multi_url_html.clone()),
            Some(b"{\\rtf1\\insrsid1{\\pict\\pngblip 89504e47}MultiUrl}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h4 = insert_rich_text_from_app(
            "MultiUrl".into(),
            Some(multi_url_html),
            Some(b"{\\rtf1\\insrsid2{\\pict\\pngblip 89504e47}MultiUrl}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h3, h4);

        // 3. 空 {\pict} 与正文普通 \binN 均不可充当外部本地图片的自包含证据：必须拒并。
        let ext_html = b"<img src=\"file:///a.png\">EmptyPict".to_vec();
        let h5 = insert_rich_text_from_app(
            "EmptyPict".into(),
            Some(ext_html.clone()),
            Some(b"{\\rtf1\\insrsid1{\\pict}\\bin4 ABCD EmptyPict}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h6 = insert_rich_text_from_app(
            "EmptyPict".into(),
            Some(ext_html),
            Some(b"{\\rtf1\\insrsid2{\\pict}\\bin4 ABCD EmptyPict}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h5, h6);

        reset_test_storage_config();
    }

    #[test]
    fn shppict_empty_shell_intervening_tokens_and_negative_insrsid_stay_separate_from_capture_entry(
    ) {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        // 1. 空壳 {\*\shppict{\pict}} 不得折叠紧随 {\nonshppict}。
        let h_empty_1 = insert_rich_text_from_app(
            "ShellDoc".into(),
            None,
            Some(
                b"{\\rtf1{\\*\\shppict{\\pict}}{\\nonshppict{\\pict\\wmetafile8 1111}}ShellDoc}"
                    .to_vec(),
            ),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_empty_2 = insert_rich_text_from_app(
            "ShellDoc".into(),
            None,
            Some(
                b"{\\rtf1{\\*\\shppict{\\pict}}{\\nonshppict{\\pict\\wmetafile8 2222}}ShellDoc}"
                    .to_vec(),
            ),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_empty_1, h_empty_2);

        // 2. 有效 shppict 与 nonshppict 间夹空格、\bin 或 \* 均断配不折叠。
        for (label, sep) in [
            ("SepSpace", b" " as &[u8]),
            ("SepBin", b"\\bin1 X"),
            ("SepStar", b"\\*"),
        ] {
            let mut rtf_1 = b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}".to_vec();
            rtf_1.extend_from_slice(sep);
            rtf_1.extend_from_slice(b"{\\nonshppict{\\pict\\wmetafile8 1111}}");
            rtf_1.extend_from_slice(label.as_bytes());
            rtf_1.push(b'}');

            let mut rtf_2 = b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}".to_vec();
            rtf_2.extend_from_slice(sep);
            rtf_2.extend_from_slice(b"{\\nonshppict{\\pict\\wmetafile8 2222}}");
            rtf_2.extend_from_slice(label.as_bytes());
            rtf_2.push(b'}');

            let ha =
                insert_rich_text_from_app(label.into(), None, Some(rtf_1), None, "WINWORD", "")
                    .unwrap();
            let hb =
                insert_rich_text_from_app(label.into(), None, Some(rtf_2), None, "WINWORD", "")
                    .unwrap();
            assert_ne!(ha, hb);
        }

        // 3. 负号参数 \insrsid-1 原样保留，绝不与 \insrsid-2 或 \insrsid1 合并。
        let h_neg_1 = insert_rich_text_from_app(
            "NegRsid".into(),
            None,
            Some(b"{\\rtf1\\insrsid-1 NegRsid}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_neg_2 = insert_rich_text_from_app(
            "NegRsid".into(),
            None,
            Some(b"{\\rtf1\\insrsid-2 NegRsid}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_neg_1, h_neg_2);

        reset_test_storage_config();
    }

    #[test]
    fn equivalent_snapshot_cas_rejects_stale_path_when_concurrent_update_mutates_source() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();
        crate::paste_queue::set_active(true);
        let _ = crate::paste_queue::clear();
        let epoch = crate::paste_queue::activation_epoch();

        let html = wrap_test_cf_html(
            "<html><body><!--StartFragment--><p>CasDoc</p><!--EndFragment--></body></html>",
            b"",
        );
        let rtf_p = b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid101}\\insrsid101 CasDoc}".to_vec();
        let rtf_next = b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid202}\\insrsid202 CasDoc}".to_vec();

        // 1. 写入初始记录，其磁盘附件为路径 P。
        let h_initial = insert_rich_text_from_app(
            "CasDoc".into(),
            Some(html.clone()),
            Some(rtf_p),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let meta_p = rich_clipboard_meta(&h_initial).unwrap();
        assert!(Path::new(&meta_p.rtf_path).exists());

        // 2. 在事务前读取等价候选，拿到指向旧路径 P 的快照。
        let incoming_hash = rich_text_history_hash("CasDoc", Some(&html), Some(&rtf_next), None);
        let matched = equivalent_rich_capture(
            &incoming_hash,
            "CasDoc",
            "CasDoc",
            Some(&html),
            Some(&rtf_next),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let snapshot_p = EquivalentRowSnapshot {
            id: matched.expected_id,
            hash: &matched.hash,
            source: &matched.source,
            content: &matched.content,
            app_source: &matched.app_source,
            source_bundle_id: &matched.source_bundle_id,
        };

        // 3. 模拟并发更新在进入事务前把该行 source 从 P 改为新路径 Q，并清理失效旧文件 P。
        let html_q = save_rich_format_to_disk(&html, "concurrent-q", "cf_html")
            .unwrap()
            .into_path();
        let rtf_q = save_rich_format_to_disk(&rtf_next, "concurrent-q", "rtf")
            .unwrap()
            .into_path();
        let source_q = format!(
            "{}{}",
            RICH_META_PREFIX,
            serde_json::to_string(&RichClipboardMeta {
                version: 1,
                html_path: html_q.clone(),
                rtf_path: rtf_q.clone(),
                png_path: String::new(),
            })
            .unwrap()
        );
        db().execute(
            "UPDATE clipboard SET source = ?1 WHERE id = ?2",
            rusqlite::params![&source_q, matched.expected_id as i64],
        )
        .unwrap();
        let _ = fs::remove_file(&meta_p.html_path);
        let _ = fs::remove_file(&meta_p.rtf_path);
        assert!(!Path::new(&meta_p.rtf_path).exists());

        // 4. 用陈旧快照 P 执行事务更新：CAS 必须失配返回 None，绝不将失效 P 写回 DB 或入队！
        let stale_item = Item {
            id: 0,
            content: matched.content.clone(),
            preview_content: matched.preview_content.clone(),
            text_content: String::new(),
            rich_html: String::new(),
            app_source: "WINWORD".into(),
            app_icon_path: String::new(),
            source_metadata: SourceMetadata::default(),
            hash: matched.hash.clone(),
            title_color: String::new(),
            item_type: matched.item_type,
            time: 9_999,
            search_index: 1,
            label: 0,
            pinned: false,
            pinned_at: 0,
            tags: Vec::new(),
        };
        let cas_res = store_equivalent_existing_item(
            &stale_item,
            "CasDoc",
            &matched.source,
            "WINWORD",
            "",
            CaptureContext {
                time: 9_999,
                queue_epoch: Some(epoch),
            },
            snapshot_p,
        );
        assert_eq!(cas_res, None);

        // 确认 DB 中仍完好保持路径 Q（文件存在），队列未被塞入断链路径 P。
        let persisted_source: String = db()
            .query_row(
                "SELECT source FROM clipboard WHERE id = ?1",
                [matched.expected_id as i64],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(persisted_source, source_q);
        assert!(Path::new(&html_q).exists());
        assert!(Path::new(&rtf_q).exists());
        assert!(crate::paste_queue::ordered_hashes().unwrap().is_empty());

        // 5. 模拟调用方回退至常规采集入口：写入完整新附件且无任何断链路径。
        let fallback_hash = capture_rich_text_from_app(
            "CasDoc".into(),
            Some(html),
            Some(rtf_next),
            None,
            "WINWORD",
            "",
            CaptureContext {
                time: 10_000,
                queue_epoch: Some(epoch),
            },
        )
        .unwrap();
        let fallback_meta = rich_clipboard_meta(&fallback_hash).unwrap();
        assert!(Path::new(&fallback_meta.html_path).exists());
        assert!(Path::new(&fallback_meta.rtf_path).exists());

        crate::paste_queue::set_active(false);
        let _ = crate::paste_queue::clear();
        reset_test_storage_config();
    }

    #[test]
    fn cf_html_premature_start_html_and_oob_fragments_stay_separate_from_capture_entry() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        // 变体 ① 捕获入口反例：未验证的 StartHTML=55 落在完整头部中间且 Fragment 越界，必须保留 2 条独立记录。
        let spoofed_a = b"Version:0.9\r\nStartHTML:0000000055\r\nEndHTML:0000000056\r\nStartFragment:0000000105\r\nEndFragment:0000000124\r\n<a href=\"a\">Doc</a>".to_vec();
        let spoofed_b = b"Version:0.9\r\nStartHTML:0000000055\r\nEndHTML:0000000056\r\nStartFragment:0000000105\r\nEndFragment:0000000124\r\n<a href=\"b\">Doc</a>".to_vec();
        let h_a =
            insert_rich_text_from_app("Doc".into(), Some(spoofed_a), None, None, "WINWORD", "")
                .unwrap();
        let h_b =
            insert_rich_text_from_app("Doc".into(), Some(spoofed_b), None, None, "WINWORD", "")
                .unwrap();
        assert_ne!(h_a, h_b);

        // EndHTML 后跟非空白尾正文同样必须拒并，保留 2 条独立记录。
        let trail_a = wrap_test_cf_html(
            "<html><body><!--StartFragment--><p>Trail</p><!--EndFragment--></body></html>",
            b"<b>tailA</b>",
        );
        let trail_b = wrap_test_cf_html(
            "<html><body><!--StartFragment--><p>Trail</p><!--EndFragment--></body></html>",
            b"<b>tailB</b>",
        );
        let h_ta =
            insert_rich_text_from_app("Trail".into(), Some(trail_a), None, None, "WINWORD", "")
                .unwrap();
        let h_tb =
            insert_rich_text_from_app("Trail".into(), Some(trail_b), None, None, "WINWORD", "")
                .unwrap();
        assert_ne!(h_ta, h_tb);

        let total: i64 = db()
            .query_row("SELECT COUNT(*) FROM clipboard", [], |row| row.get(0))
            .unwrap();
        assert_eq!(total, 4);

        reset_test_storage_config();
    }

    #[test]
    fn rtf_pict_junk_hex_and_css_escaped_quotes_stay_separate_from_capture_entry() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        // 变体 ②-A 捕获入口反例：被非法字符 X 隔开的 XAXBX 绝不可计为有效自包含图，必须保留 2 条记录。
        let img_html = b"<img src=\"file:///a.png\">Doc".to_vec();
        let h_hex1 = insert_rich_text_from_app(
            "Doc".into(),
            Some(img_html.clone()),
            Some(b"{\\rtf1\\insrsid1{\\pict\\pngblip XAXBX}Doc}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_hex2 = insert_rich_text_from_app(
            "Doc".into(),
            Some(img_html),
            Some(b"{\\rtf1\\insrsid2{\\pict\\pngblip XAXBX}Doc}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_hex1, h_hex2);

        // 变体 ②-B 捕获入口反例：CSS 单引号内含转义 \' 必须准确计出 2 个 url(...)，单张 1x1 PNG 证据不足必须保留 2 条。
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([7, 8, 9, 255]));
        let mut png_buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png_buf, image::ImageFormat::Png).unwrap();
        let valid_png = png_buf.into_inner();

        let escaped_css_html = b"<style>p{background:url('file:///a\\'b.png'),url('file:///c.png')}</style><p>CssDoc</p>".to_vec();
        let h_css1 = insert_rich_text_from_app(
            "CssDoc".into(),
            Some(escaped_css_html.clone()),
            Some(b"{\\rtf1\\insrsid1 CssDoc}".to_vec()),
            Some(valid_png.clone()),
            "WINWORD",
            "",
        )
        .unwrap();
        let h_css2 = insert_rich_text_from_app(
            "CssDoc".into(),
            Some(escaped_css_html),
            Some(b"{\\rtf1\\insrsid2 CssDoc}".to_vec()),
            Some(valid_png),
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_css1, h_css2);

        reset_test_storage_config();
    }

    #[test]
    fn empty_nonshppict_and_sentinel_injection_never_collide_with_folded_fallback_from_capture_entry(
    ) {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        // 变体 ③ 捕获入口反例：空 {\nonshppict} 与合法回退图 {\nonshppict{\pict\wmetafile8 1111}} 必须保留 2 条独立记录。
        let h_empty = insert_rich_text_from_app(
            "Doc".into(),
            None,
            Some(b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}{\\nonshppict}Doc}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_valid_1 = insert_rich_text_from_app(
            "Doc".into(),
            None,
            Some(
                b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}{\\nonshppict{\\pict\\wmetafile8 1111}}Doc}"
                    .to_vec(),
            ),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_empty, h_valid_1);

        // 两份均带合法回退图的真实 Word 样本仍正确合并到同一条记录。
        let h_valid_2 = insert_rich_text_from_app(
            "Doc".into(),
            None,
            Some(
                b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}{\\nonshppict{\\pict\\wmetafile8 2222}}Doc}"
                    .to_vec(),
            ),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_eq!(h_valid_2, h_valid_1);

        // 原始字节内注入 \x1f\x01 绝对无法伪造折叠哨兵，必须独立建为第 3 条记录。
        let mut forged = b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}".to_vec();
        forged.extend_from_slice(&[0x1F, 0x01]);
        forged.extend_from_slice(b"Doc}");
        let h_forged =
            insert_rich_text_from_app("Doc".into(), None, Some(forged), None, "WINWORD", "")
                .unwrap();
        assert_ne!(h_forged, h_empty);
        assert_ne!(h_forged, h_valid_1);

        let total: i64 = db()
            .query_row("SELECT COUNT(*) FROM clipboard", [], |row| row.get(0))
            .unwrap();
        assert_eq!(total, 3);

        reset_test_storage_config();
    }

    #[test]
    fn rtf_pict_mixed_bin_and_hex_stays_separate_from_capture_entry() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        // 微修 A 捕获入口反例：\bin1 X 后混入 hex（无论奇数 A 或偶数 AA）均判非法，不得触发回退组折叠。
        let h_odd_1 = insert_rich_text_from_app(
            "Doc".into(),
            None,
            Some(
                b"{\\rtf1{\\*\\shppict{\\pict\\pngblip\\bin1 XA}}{\\nonshppict{\\pict\\wmetafile8 1111}}Doc}"
                    .to_vec(),
            ),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_odd_2 = insert_rich_text_from_app(
            "Doc".into(),
            None,
            Some(
                b"{\\rtf1{\\*\\shppict{\\pict\\pngblip\\bin1 XA}}{\\nonshppict{\\pict\\wmetafile8 2222}}Doc}"
                    .to_vec(),
            ),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_odd_1, h_odd_2);

        let h_even_1 = insert_rich_text_from_app(
            "MixEven".into(),
            None,
            Some(
                b"{\\rtf1{\\*\\shppict{\\pict\\pngblip\\bin1 XAA}}{\\nonshppict{\\pict\\wmetafile8 1111}}MixEven}"
                    .to_vec(),
            ),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_even_2 = insert_rich_text_from_app(
            "MixEven".into(),
            None,
            Some(
                b"{\\rtf1{\\*\\shppict{\\pict\\pngblip\\bin1 XAA}}{\\nonshppict{\\pict\\wmetafile8 2222}}MixEven}"
                    .to_vec(),
            ),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_even_1, h_even_2);

        // R5 核心反例：高清 {\pict} 含零长度 \bin0 后接 hex AA，以及回退 {\nonshppict} 含 \bin0 AA 均判非法不折叠。
        let h_bin0_hd_1 = insert_rich_text_from_app(
            "BinZeroHd".into(),
            None,
            Some(
                b"{\\rtf1{\\*\\shppict{\\pict\\pngblip\\bin0 AA}}{\\nonshppict{\\pict\\wmetafile8 1111}}BinZeroHd}"
                    .to_vec(),
            ),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_bin0_hd_2 = insert_rich_text_from_app(
            "BinZeroHd".into(),
            None,
            Some(
                b"{\\rtf1{\\*\\shppict{\\pict\\pngblip\\bin0 AA}}{\\nonshppict{\\pict\\wmetafile8 2222}}BinZeroHd}"
                    .to_vec(),
            ),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_bin0_hd_1, h_bin0_hd_2);

        let h_bin0_fb_1 = insert_rich_text_from_app(
            "BinZeroFb".into(),
            None,
            Some(
                b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}{\\nonshppict{\\pict\\wmetafile8\\bin0 AA}}BinZeroFb}"
                    .to_vec(),
            ),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_bin0_fb_2 = insert_rich_text_from_app(
            "BinZeroFb".into(),
            None,
            Some(
                b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}{\\nonshppict{\\pict\\wmetafile8\\bin0 BB}}BinZeroFb}"
                    .to_vec(),
            ),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_bin0_fb_1, h_bin0_fb_2);

        // 纯合法 \bin4 仍正常放行并合并紧随合法回退组。
        let h_pure_1 = insert_rich_text_from_app(
            "PureBin".into(),
            None,
            Some(
                b"{\\rtf1{\\*\\shppict{\\pict\\pngblip\\bin4 ABCD}}{\\nonshppict{\\pict\\wmetafile8 1111}}PureBin}"
                    .to_vec(),
            ),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_pure_2 = insert_rich_text_from_app(
            "PureBin".into(),
            None,
            Some(
                b"{\\rtf1{\\*\\shppict{\\pict\\pngblip\\bin4 ABCD}}{\\nonshppict{\\pict\\wmetafile8 2222}}PureBin}"
                    .to_vec(),
            ),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_eq!(h_pure_1, h_pure_2);

        reset_test_storage_config();
    }

    #[test]
    fn html_attr_entity_encoded_css_url_and_unknown_entity_stay_separate_from_capture_entry() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app_data = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_data.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: app_data.path().to_string_lossy().to_string(),
            ..Default::default()
        });
        db::init();

        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([21, 32, 43, 255]));
        let mut png_buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png_buf, image::ImageFormat::Png).unwrap();
        let valid_png = png_buf.into_inner();

        // 微修 B 捕获入口反例：内联 style 含 &#x75;rl(...) 与 &#117;rl(...) 必须严格解码计数 2 处外部图，单 PNG 拒并。
        let hex_entity_html =
            b"<p style=\"background:url(file:///a.png),&#x75;rl(file:///b.png)\">Doc</p>".to_vec();
        let h_hex_1 = insert_rich_text_from_app(
            "Doc".into(),
            Some(hex_entity_html.clone()),
            Some(b"{\\rtf1\\insrsid1 Doc}".to_vec()),
            Some(valid_png.clone()),
            "WINWORD",
            "",
        )
        .unwrap();
        let h_hex_2 = insert_rich_text_from_app(
            "Doc".into(),
            Some(hex_entity_html),
            Some(b"{\\rtf1\\insrsid2 Doc}".to_vec()),
            Some(valid_png.clone()),
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_hex_1, h_hex_2);

        let dec_entity_html =
            b"<p style=\"background:url(file:///a.png),&#117;rl(file:///b.png)\">DecDoc</p>"
                .to_vec();
        let h_dec_1 = insert_rich_text_from_app(
            "DecDoc".into(),
            Some(dec_entity_html.clone()),
            Some(b"{\\rtf1\\insrsid1 DecDoc}".to_vec()),
            Some(valid_png.clone()),
            "WINWORD",
            "",
        )
        .unwrap();
        let h_dec_2 = insert_rich_text_from_app(
            "DecDoc".into(),
            Some(dec_entity_html),
            Some(b"{\\rtf1\\insrsid2 DecDoc}".to_vec()),
            Some(valid_png),
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_dec_1, h_dec_2);

        // 未知/无分号实体触发 fail-closed 拒并，而正常 Word &quot; 实体仍正常合并。
        let bad_entity_html = b"<p style=\"color:red;&unknown;\">BadEnt</p>".to_vec();
        let h_bad_1 = insert_rich_text_from_app(
            "BadEnt".into(),
            Some(bad_entity_html.clone()),
            Some(b"{\\rtf1\\insrsid1 BadEnt}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_bad_2 = insert_rich_text_from_app(
            "BadEnt".into(),
            Some(bad_entity_html),
            Some(b"{\\rtf1\\insrsid2 BadEnt}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_ne!(h_bad_1, h_bad_2);

        let good_entity_html = b"<p style=\"font-family:&quot;Calibri&quot;\">GoodEnt</p>".to_vec();
        let h_good_1 = insert_rich_text_from_app(
            "GoodEnt".into(),
            Some(good_entity_html.clone()),
            Some(b"{\\rtf1\\insrsid1 GoodEnt}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        let h_good_2 = insert_rich_text_from_app(
            "GoodEnt".into(),
            Some(good_entity_html),
            Some(b"{\\rtf1\\insrsid2 GoodEnt}".to_vec()),
            None,
            "WINWORD",
            "",
        )
        .unwrap();
        assert_eq!(h_good_1, h_good_2);

        reset_test_storage_config();
    }
}

#[allow(dead_code)]
pub fn current_timestamp_millis() -> u64 {
    Utc::now().timestamp_millis() as u64
}
