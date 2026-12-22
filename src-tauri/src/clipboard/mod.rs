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
use crate::clipboard::item::{convert_type, HistoryCursor, Item, ItemTag, ItemType, Page};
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
pub(crate) mod item;
#[cfg(target_os = "macos")]
pub mod macos;
mod search_page;
pub(crate) mod source_metadata;
use source_metadata::SourceMetadata;
#[cfg(target_os = "windows")]
pub mod windows;

#[derive(serde::Serialize, Debug, Clone)]
pub struct CleanupEstimate {
    pub bytes: u64,
    pub items: usize,
}

#[derive(Serialize)]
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
                let mut parts = stored.content.split("|||");
                let _url = parts.next();
                let media = parts.next().unwrap_or("");
                let _title = parts.next();
                let kind = parts.next().unwrap_or("");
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
        ItemType::Link => {
            let parts = content.split("|||").collect::<Vec<_>>();
            parts
                .get(2)
                .filter(|title| !title.is_empty())
                .copied()
                .or_else(|| parts.first().copied())
                .unwrap_or_default()
                .to_string()
        }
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

fn stored_history_item(hash: &str) -> Result<StoredItem, String> {
    db().query_row(
        "select * from clipboard where hash = ?1",
        [hash],
        read_stored_item,
    )
    .map_err(|err| err.to_string())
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

#[allow(dead_code)]
fn append_link_cache_search_results(
    items: &mut Vec<Item>,
    seen_hashes: &mut HashSet<String>,
    keywords: &str,
    last_id: u64,
    last_time: u64,
    limit: usize,
    filter: &SearchFilter,
) -> Result<(), String> {
    let pattern = format!("%{}%", keywords.trim());
    let stored_items = {
        let conn = db();
        let mut statement = conn
            .prepare(
                "select * from clipboard
                 where item_type = ?1
                   and content like ?2
                   and (time < ?3 or (time = ?4 and id < ?5))
                 order by time desc, id desc
                 limit ?6",
            )
            .map_err(|err| err.to_string())?;
        let collected = statement
            .query_map(
                rusqlite::params![
                    ItemType::Link.to_string(),
                    pattern,
                    last_time as i64,
                    last_time as i64,
                    last_id as i64,
                    limit as i64
                ],
                read_stored_item,
            )
            .map_err(|err| err.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())?;
        collected
    };

    for stored in stored_items {
        let item = materialize_item(stored);
        if item_matches_filter(&item, filter) && seen_hashes.insert(item.hash.clone()) {
            items.push(item);
        }
    }
    Ok(())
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

#[allow(dead_code)]
fn item_matches_filter(item: &Item, filter: &SearchFilter) -> bool {
    if filter.mode.as_deref() == Some("favorite") || filter.favorite == Some(true) {
        if item.label != 1 {
            return false;
        }
    } else if filter.favorite == Some(false) && item.label == 1 {
        return false;
    }

    if let Some(item_type) = filter
        .item_type
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        let current = item.item_type.to_string();
        let (primary_type, compatible_type) = item_types_for_filter(item_type);
        if current != primary_type && compatible_type != Some(current.as_str()) {
            return false;
        }
    }

    let app_sources = filter_app_sources(filter);
    if !app_sources.is_empty() && !app_sources.iter().any(|source| item.app_source == *source) {
        return false;
    }

    if let (Some(amount), Some(unit)) = (filter.relative_amount, filter.relative_unit.as_deref()) {
        if amount > 0 {
            if let Some(unit_ms) = relative_unit_millis(unit) {
                let cutoff = (Utc::now().timestamp_millis() as u64)
                    .saturating_sub(amount.saturating_mul(unit_ms));
                if item.time < cutoff {
                    return false;
                }
            }
        }
    }

    let tag_names = tag_names_from_filter(filter);
    if !tag_names.is_empty()
        && !tag_names.iter().all(|tag_name| {
            item.tags
                .iter()
                .any(|tag| tag.name.eq_ignore_ascii_case(tag_name))
        })
    {
        return false;
    }

    if let Some(tag_ids) = filter.record_tag_ids.as_ref() {
        if !tag_ids
            .iter()
            .copied()
            .filter(|id| *id > 0)
            .all(|tag_id| item.tags.iter().any(|tag| tag.id == tag_id))
        {
            return false;
        }
    }

    true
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
        return Err("粘贴项不存在".to_string());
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
        return Err("标签名称不能为空".to_string());
    }
    let now = current_timestamp_millis() as i64;
    let conn = db();
    conn.execute(
        "insert or ignore into tags(name, created_at, updated_at) values(?1, ?2, ?3)",
        rusqlite::params![name, now, now],
    )
    .map_err(|err| err.to_string())?;
    tag_by_name(&name)?.ok_or_else(|| "标签创建失败".to_string())
}

pub fn rename_tag(id: i64, name: &str) -> Result<ItemTag, String> {
    let name = normalize_tag_name(name);
    if name.is_empty() {
        return Err("标签名称不能为空".to_string());
    }
    let affected = db()
        .execute(
            "update tags set name = ?1, updated_at = ?2 where id = ?3",
            rusqlite::params![name, current_timestamp_millis() as i64, id],
        )
        .map_err(|err| err.to_string())?;
    if affected == 0 {
        return Err("标签不存在".to_string());
    }
    tag_by_id(id)?.ok_or_else(|| "标签不存在".to_string())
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
        return Err("标签不存在".to_string());
    }
    let clipboard_id = clipboard_id_by_hash(hash)?.ok_or_else(|| "粘贴项不存在".to_string())?;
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
    let clipboard_id = clipboard_id_by_hash(hash)?.ok_or_else(|| "粘贴项不存在".to_string())?;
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

fn wrap_excel_table_fragment(fragment: String) -> String {
    let lower = fragment.to_ascii_lowercase();
    if lower.contains("<table") {
        return fragment;
    }
    if lower.contains("<td") || lower.contains("<th") {
        if lower.contains("<tr") {
            return format!("<table><tbody>{}</tbody></table>", fragment);
        }
        return format!("<table><tbody><tr>{}</tr></tbody></table>", fragment);
    }
    fragment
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
    rich_clipboard_meta_from_stored_source(&source)
}

pub(crate) fn rich_clipboard_meta_from_stored_source(
    stored_source: &str,
) -> Option<RichClipboardMeta> {
    rich_meta_from_source(stored_source)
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
        if let Some(path) = content.split("|||").nth(1) {
            let path = PathBuf::from(path);
            if explicit_path_matches(&path) {
                paths.push(path);
            }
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

fn cleanup_candidates(days: u64, include_protected: bool) -> Result<Vec<CleanupCandidate>, String> {
    let conn = db();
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
    for candidate in cleanup_candidates(0, true)? {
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
            break;
        }
    }
    let conn = db();
    let mut statement = conn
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
        .ok_or_else(|| "粘贴项不存在".to_string())?;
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
        .ok_or("粘贴项不存在")?;
    if stored.item_type == "TextFile"
        && (stored.source.is_empty() || is_rich_meta_source(&stored.source))
    {
        return crate::clipboard_budget::read_text_preview(&stored.content);
    }
    let text = if !stored.source.is_empty() && !is_rich_meta_source(&stored.source) {
        stored.source.as_str()
    } else if stored.item_type == "Link" {
        stored.content.split("|||").next().unwrap_or("")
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
        .map_err(|err| format!("读取文本内容失败：{}", err)),
        ItemType::Link => Ok(content.split("|||").next().unwrap_or("").to_string()),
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

fn insert_history_item(
    item: &Item,
    search_content: &str,
    source: &str,
    app_source: &str,
    app_icon_path: &str,
    upgrade_from: Option<&str>,
) -> bool {
    let _cleanup = crate::auto_cleanup::pause();
    let existing_count = match try_count_by_hash(&item.hash) {
        Ok(count) => count,
        Err(err) => {
            error!("写入历史前查询重复哈希失败，跳过本次写入: {err}");
            return false;
        }
    };
    if let Some(previous_hash) = (existing_count > 0)
        .then_some(item.hash.as_str())
        .or(upgrade_from)
    {
        let conn = match db::try_db() {
            Ok(conn) => conn,
            Err(err) => {
                error!("打开历史数据库失败（更新已有剪贴板记录）: {err}");
                return false;
            }
        };
        let stored_source = source.to_string();
        let stored_content = item.content.clone();
        let stored_preview_content = item.preview_content.clone();
        let state = conn.execute(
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
        );
        return match state {
            Ok(0) => false,
            Ok(_) => {
                if previous_hash != item.hash {
                    engine::delete(previous_hash);
                }
                if let Ok((row_id, pinned, pinned_at)) = conn.query_row(
                    "select id, coalesce(pinned, 0), coalesce(pinned_at, 0) from clipboard where hash = ?1",
                    [&item.hash],
                    |row| Ok((row.get::<_, u64>(0)?, row.get::<_, i64>(1)? != 0, row.get::<_, u64>(2)?)),
                ) {
                    engine::insert_with_pin(
                        &captured_item_search_content(item, search_content, source, app_source),
                        &item.hash,
                        &row_id,
                        item.time,
                        pinned,
                        pinned_at,
                    );
                }
                true
            }
            Err(err) => {
                error!("failed to update clipboard item metadata: {err}");
                false
            }
        };
    }
    let start = Instant::now();

    let insert_sql = "
                        insert into clipboard(hash,content,preview_content,time,title_color,item_type,icon,source,app_source,app_icon_path,search_index,source_is_remote,source_bundle_id)
                                      values(:hash,:content,:preview_content,:time,:title_color,:item_type,:icon,:source,:app_source,:app_icon_path,:search_index,:source_is_remote,:source_bundle_id)
                            ";
    let conn = match db::try_db() {
        Ok(conn) => conn,
        Err(err) => {
            error!("打开历史数据库失败（插入新剪贴板记录）: {err}");
            return false;
        }
    };
    let stored_content = item.content.clone();
    let stored_preview_content = item.preview_content.clone();
    let stored_source = source.to_string();
    let state = conn.prepare(insert_sql).and_then(|mut statement| {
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
        return false;
    }
    let row_id = conn.last_insert_rowid() as u64;

    engine::insert(
        &captured_item_search_content(item, search_content, source, app_source),
        &item.hash,
        &row_id,
        item.time,
    );
    info!("insert item all :{}", start.elapsed().as_millis());
    crate::auto_cleanup::request();
    true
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
    let store_history = || {
        insert_history_item(
            item,
            search_content,
            source,
            app_source,
            app_icon_path,
            upgrade_from,
        )
    };
    if let Some(epoch) = context.queue_epoch {
        let replacement_paths = internal_paths_for_cleanup(
            &item.item_type.to_string(),
            &item.hash,
            &item.content,
            source,
            None,
        )
        .into_iter()
        .collect::<HashSet<_>>();
        let replaced_history = db()
            .query_row(
                "select * from clipboard where hash = ?1",
                [&item.hash],
                read_stored_item,
            )
            .optional()
            .ok()
            .flatten();
        let history_stored = store_history();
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
            if let Some(replaced_history) = replaced_history {
                let stale_paths = internal_paths_for_stored_item(&replaced_history)
                    .difference(&replacement_paths)
                    .filter(|path| path.is_file())
                    .cloned()
                    .collect();
                delete_unreferenced_internal_paths(stale_paths);
            }
        }
        history_stored || queue_stored
    } else {
        store_history()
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
    if should_hash_rich_text_by_plain_text(plain_text) {
        return calculate_xxhash64(plain_text.trim().as_bytes());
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
    if html.is_empty()
        || is_semantically_blank_text(text)
        || should_hash_rich_text_by_plain_text(text)
        || try_count_by_hash(hash).ok()? != 0
    {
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
    let mut hash =
        rich_text_history_hash(&plain_text, html.as_deref(), rtf.as_deref(), png.as_deref());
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
    let storage_key = rich_format_storage_key(
        &hash,
        html.as_deref(),
        rtf.as_deref(),
        png.as_deref(),
        request.context.queue_epoch.is_some(),
    );
    let meta = RichClipboardMeta {
        version: 1,
        html_path: html
            .as_ref()
            .map(|bytes| save_rich_format_to_disk(bytes, &storage_key, "cf_html"))
            .unwrap_or_default(),
        rtf_path: rtf
            .as_ref()
            .map(|bytes| save_rich_format_to_disk(bytes, &storage_key, "rtf"))
            .unwrap_or_default(),
        png_path: png
            .as_ref()
            .map(|bytes| save_rich_format_to_disk(bytes, &storage_key, "png"))
            .unwrap_or_default(),
    };
    // Never replace a valid row if writing its richer attachments failed.
    if upgrade_from.is_some() || had_rtf != rtf.is_some() {
        for (path, bytes) in [
            (&meta.html_path, html.as_deref()?),
            (&meta.rtf_path, rtf.as_deref()?),
        ] {
            if crate::clipboard_budget::read_file_limited(path, bytes.len()).ok()? != bytes {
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
        (
            save_captured_data(plain_text.as_bytes(), &hash)?,
            ItemType::TextFile,
        )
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
    store_captured_item(
        &item,
        &plain_text,
        &source,
        app_source,
        app_icon_path,
        request.context,
        upgrade_from.as_deref(),
    )
    .then_some(hash)
}

pub(crate) fn insert_test_room_rich_text(
    hash: String,
    plain_text: String,
    html: Vec<u8>,
    app_source: &str,
    time: u64,
) {
    let _cleanup = crate::auto_cleanup::pause();
    let meta = RichClipboardMeta {
        version: 1,
        html_path: save_rich_format_to_disk(&html, &hash, "html"),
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
        let Some(path) = save_captured_data(plain_text.as_bytes(), &hash) else {
            return;
        };
        (path, ItemType::TextFile)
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
    let (stored_content, item_type) = if content.len() > LARGE_TEXT_THRESHOLD_BYTES {
        (
            save_captured_data(content.as_bytes(), &hash)?,
            ItemType::TextFile,
        )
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

#[allow(dead_code)]
pub fn insert_image(content: &Vec<u8>) {
    insert_image_with_text(content, "");
}

#[allow(dead_code)]
pub fn insert_image_with_text(content: &Vec<u8>, text_content: &str) {
    insert_image_with_text_and_app(content, text_content, "", "");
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
    )
}

fn insert_image_with_text_and_app_impl(
    content: &Vec<u8>,
    text_content: &str,
    app_source: &str,
    app_icon_path: &str,
    request: CaptureRequest,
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
    let path = save_captured_data(content, &hash)?;
    if let Err(err) = crate::media_resources::prepare_captured_card(&path, Some(content)) {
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
        crate::image_ocr::captured(&hash);
    }
    saved.then_some(hash)
}

#[allow(dead_code)]
pub fn insert_file(content: &Vec<String>) {
    let _ = insert_file_from_app(content, "", "");
}

#[allow(dead_code)]
pub fn insert_file_from_app(
    content: &Vec<String>,
    app_source: &str,
    app_icon_path: &str,
) -> Option<String> {
    insert_file_from_app_impl(content, app_source, app_icon_path, false.into())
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

fn save_rich_format_to_disk(data: &[u8], hash: &str, extension: &str) -> String {
    let dir = rich_formats_dir();
    if !dir.exists() {
        if let Err(e) = fs::create_dir_all(&dir) {
            error!("创建富格式文件夹时出错: {}", e);
        }
    }
    let file_path = dir.join(format!("{}.{}", hash, extension));
    if !file_path.exists() {
        if let Err(e) = history_store::write_file(&file_path, data) {
            error!("写入富格式文件时出错: {}", e);
        }
    }
    native_path_string(&file_path)
}

fn meta_content(document: &scraper::Html, selector: &str) -> String {
    scraper::Selector::parse(selector)
        .ok()
        .and_then(|selector| {
            document
                .select(&selector)
                .next()
                .and_then(|element| element.value().attr("content"))
                .map(|value| value.trim().to_string())
        })
        .unwrap_or_default()
}

fn title_from_html(document: &scraper::Html) -> String {
    let meta_title = meta_content(document, "meta[property='og:title']")
        .or_else_non_empty(|| meta_content(document, "meta[name='twitter:title']"));
    if !meta_title.is_empty() {
        return meta_title;
    }

    let selector = match scraper::Selector::parse("title") {
        Ok(selector) => selector,
        Err(_) => return String::new(),
    };
    document
        .select(&selector)
        .next()
        .map(|element| element.text().collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn icon_hrefs_from_html(document: &scraper::Html) -> Vec<String> {
    let selector = match scraper::Selector::parse("link[rel][href]") {
        Ok(selector) => selector,
        Err(_) => return Vec::new(),
    };
    let mut seen = HashSet::new();
    let mut apple_icons = Vec::new();
    let mut regular_icons = Vec::new();
    for element in document.select(&selector) {
        let rel = element
            .value()
            .attr("rel")
            .unwrap_or("")
            .to_ascii_lowercase();
        if !rel.contains("icon") {
            continue;
        }
        let href = element.value().attr("href").unwrap_or("").trim();
        if href.is_empty() {
            continue;
        }
        if rel.contains("apple-touch-icon") {
            if seen.insert(href.to_string()) {
                apple_icons.push(href.to_string());
            }
            continue;
        }
        if seen.insert(href.to_string()) {
            regular_icons.push(href.to_string());
        }
    }
    regular_icons.extend(apple_icons);
    regular_icons
}

fn decode_inline_preview_image(value: &str) -> Result<Vec<u8>, &'static str> {
    const MAX_BYTES: usize = 1024 * 1024;
    let (header, encoded) = value.split_once(',').ok_or("inline-image-invalid")?;
    let format = match header.to_ascii_lowercase().as_str() {
        "data:image/png;base64" => image::ImageFormat::Png,
        "data:image/jpeg;base64" | "data:image/jpg;base64" => image::ImageFormat::Jpeg,
        "data:image/gif;base64" => image::ImageFormat::Gif,
        "data:image/webp;base64" => image::ImageFormat::WebP,
        "data:image/x-icon;base64" | "data:image/vnd.microsoft.icon;base64" => {
            image::ImageFormat::Ico
        }
        _ => return Err("inline-image-unsupported"),
    };
    if encoded.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err("inline-image-too-large");
    }
    let bytes = general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| "inline-image-invalid")?;
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err("inline-image-too-large");
    }
    if image::guess_format(&bytes).ok() != Some(format) {
        return Err("inline-image-mismatched");
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(&bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|_| "inline-image-invalid")?;
    Ok(bytes)
}

fn read_preview_image_bytes(body: impl std::io::Read) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;

    let mut bytes = Vec::new();
    body.take(LINK_PREVIEW_IMAGE_MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    Ok((!bytes.is_empty() && bytes.len() as u64 <= LINK_PREVIEW_IMAGE_MAX_BYTES).then_some(bytes))
}

fn fetch_preview_image_result(
    client: &PreviewHttpClient,
    base_url: &reqwest::Url,
    image_url: &str,
    budget: &PreviewRequestBudget<'_>,
) -> Result<String, PreviewHttpError> {
    budget.remaining()?;
    if image_url.trim().is_empty() {
        return Ok(String::new());
    }
    let image_url = image_url.trim();
    if image_url
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
    {
        return Ok(match decode_inline_preview_image(image_url) {
            Ok(bytes) => save_preview_image(&bytes)?,
            Err(kind) => {
                info!(
                    "link preview image rejected: host={} stage=inline-icon kind={kind}",
                    base_url.host_str().unwrap_or_default()
                );
                String::new()
            }
        });
    }
    let Ok(resolved_image_url) = base_url.join(image_url.trim()) else {
        return Ok(String::new());
    };
    if !is_previewable_domain_link(resolved_image_url.as_str()) {
        return Ok(String::new());
    }
    let image_response = client.get_with_budget(
        resolved_image_url,
        &[
            (
                reqwest::header::ACCEPT,
                "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
            ),
            (reqwest::header::REFERER, base_url.as_str()),
        ],
        budget,
    )?;
    if !image_response.status().is_success()
        || image_response
            .content_length()
            .is_some_and(|len| len > LINK_PREVIEW_IMAGE_MAX_BYTES)
    {
        return Ok(String::new());
    }
    let image_url_path = image_response.url().path().to_ascii_lowercase();
    let content_type_image = image_response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            let value = value.to_ascii_lowercase();
            value.starts_with("image/")
                || value.contains("icon")
                || value.contains("x-icon")
                || value.contains("octet-stream")
        })
        .unwrap_or(true);
    let bytes = read_preview_image_bytes(image_response).map_err(|error| {
        let timeout = error.kind() == std::io::ErrorKind::TimedOut
            || error
                .get_ref()
                .and_then(|source| source.downcast_ref::<reqwest::Error>())
                .is_some_and(reqwest::Error::is_timeout);
        if timeout {
            PreviewHttpError::Failed("link_preview_timeout".into())
        } else {
            PreviewHttpError::Failed("link_preview_network".into())
        }
    })?;
    let Some(bytes) = bytes else {
        return Ok(String::new());
    };
    let inferred_image = infer::get(&bytes)
        .map(|kind| kind.mime_type().starts_with("image/"))
        .unwrap_or_else(|| bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]));
    let extension_image = [
        ".ico", ".png", ".jpg", ".jpeg", ".webp", ".gif", ".svg", ".avif",
    ]
    .iter()
    .any(|extension| image_url_path.ends_with(extension));
    let svg_text = std::str::from_utf8(&bytes)
        .map(|text| text.trim_start().starts_with("<svg"))
        .unwrap_or(false);
    let webp_bytes = bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP");
    let html_text = std::str::from_utf8(&bytes)
        .map(|text| {
            let text = text.trim_start().to_ascii_lowercase();
            text.starts_with("<!doctype html") || text.starts_with("<html")
        })
        .unwrap_or(false);
    if html_text {
        return Ok(String::new());
    }
    if !content_type_image && !inferred_image && !extension_image && !svg_text && !webp_bytes {
        return Ok(String::new());
    }
    save_preview_image(&bytes)
}

/// A failed cover may be on another origin. Let local icons use the remaining budget.
fn fetch_preview_image(
    client: &PreviewHttpClient,
    base_url: &reqwest::Url,
    image_url: &str,
    budget: &PreviewRequestBudget<'_>,
) -> Result<String, PreviewHttpError> {
    match fetch_preview_image_result(client, base_url, image_url, budget) {
        Ok(path) => Ok(path),
        Err(error @ (PreviewHttpError::RateLimited(_) | PreviewHttpError::Storage)) => Err(error),
        Err(_) => Ok(String::new()),
    }
}

fn probe_icon_candidates(
    client: &PreviewHttpClient,
    base_url: &reqwest::Url,
    candidates: &[String],
    budget: &PreviewRequestBudget<'_>,
) -> Result<String, PreviewHttpError> {
    let mut tried = HashSet::new();
    for icon_url in candidates {
        budget.remaining()?;
        let resolved = base_url.join(icon_url.trim());
        let key = resolved
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|_| icon_url.trim().to_string());
        if !tried.insert(key) {
            continue;
        }
        match fetch_preview_image_result(client, base_url, icon_url, budget) {
            Ok(path) if !path.is_empty() => return Ok(path),
            Err(error @ (PreviewHttpError::RateLimited(_) | PreviewHttpError::Storage)) => {
                return Err(error)
            }
            Err(error)
                if error.should_abort_icon_fallback()
                    && resolved.is_ok_and(|url| url.origin() == base_url.origin()) =>
            {
                return Err(error)
            }
            _ => {}
        }
    }
    Ok(String::new())
}

fn is_icon_url(url: &str) -> bool {
    let lower = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase();
    lower.ends_with(".ico")
        || lower.ends_with("/favicon.png")
        || lower.ends_with("/favicon.svg")
        || lower.ends_with("/favicon-16x16.png")
        || lower.ends_with("/favicon-32x32.png")
        || lower.ends_with("/apple-touch-icon.png")
        || lower.ends_with("/apple-touch-icon-180x180.png")
        || lower.ends_with("/apple-touch-icon-precomposed.png")
}

fn fallback_title_from_url(url: &reqwest::Url) -> String {
    url.host_str().unwrap_or(url.as_str()).to_string()
}

fn root_domain_from_host(host: &str) -> Option<String> {
    let parts = host.split('.').collect::<Vec<_>>();
    if parts.len() < 3 {
        return None;
    }
    Some(parts[parts.len().saturating_sub(2)..].join("."))
}

fn fallback_icon_candidates(url: &reqwest::Url, path_access_denied: bool) -> Vec<String> {
    if path_access_denied {
        // One same-origin attempt can recover sites that protect article paths
        // but expose the favicon. Do not probe alternate hosts in this case.
        return vec!["/favicon.ico".into()];
    }
    let mut candidates: Vec<_> = LINK_FALLBACK_ICON_PATHS
        .iter()
        .map(|path| (*path).to_string())
        .collect();
    if let Some(domain) = url
        .host_str()
        .and_then(root_domain_from_host)
        .filter(|_| url.port().is_none())
    {
        candidates.extend(
            LINK_FALLBACK_ICON_PATHS
                .iter()
                .map(|path| format!("{}://{domain}{path}", url.scheme())),
        );
    }
    candidates
}

fn fallback_link_preview(
    client: &PreviewHttpClient,
    url: &reqwest::Url,
    title: &str,
    path_access_denied: bool,
    budget: &PreviewRequestBudget<'_>,
) -> Result<LinkPreviewUpdate, PreviewHttpError> {
    let mut image_path = String::new();
    let mut aborted = false;
    match probe_icon_candidates(
        client,
        url,
        &fallback_icon_candidates(url, path_access_denied),
        budget,
    ) {
        Ok(path) => image_path = path,
        Err(error @ (PreviewHttpError::RateLimited(_) | PreviewHttpError::Storage)) => {
            return Err(error)
        }
        Err(_) => aborted = true,
    }
    let image_kind = if !image_path.is_empty() {
        "icon".to_string()
    } else if aborted {
        "request-failed".to_string()
    } else {
        "default-icon".to_string()
    };
    Ok(LinkPreviewUpdate {
        url: url.as_str().to_string(),
        title: if title.trim().is_empty() {
            fallback_title_from_url(url)
        } else {
            title.trim().to_string()
        },
        image_path,
        image_kind,
    })
}

trait NonEmptyOr {
    fn or_else_non_empty<F: FnOnce() -> String>(self, fallback: F) -> String;
}

impl NonEmptyOr for String {
    fn or_else_non_empty<F: FnOnce() -> String>(self, fallback: F) -> String {
        if self.trim().is_empty() {
            fallback()
        } else {
            self
        }
    }
}

pub(crate) fn fetch_link_preview(
    url: &str,
    is_current: &dyn Fn() -> bool,
    grace_deadline: Option<Instant>,
) -> Result<LinkPreviewUpdate, PreviewHttpError> {
    let deadline = Instant::now() + LINK_PREVIEW_TOTAL_BUDGET;
    let budget = PreviewRequestBudget::new(
        grace_deadline.map_or(deadline, |grace| deadline.min(grace)),
        is_current,
    );
    budget.remaining()?;
    if !is_previewable_domain_link(url) {
        return Err("unsupported link".into());
    }
    let client = preview_http_client(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124 Safari/537.36 vPaste/1.1",
        10,
        true,
    )?;
    fetch_link_preview_with_client(&client, url, &budget)
}

fn fetch_link_preview_with_client(
    client: &PreviewHttpClient,
    url: &str,
    budget: &PreviewRequestBudget<'_>,
) -> Result<LinkPreviewUpdate, PreviewHttpError> {
    budget.remaining()?;
    if !is_previewable_domain_link(url) {
        return Err("unsupported link".into());
    }
    let preview_url = reqwest::Url::parse(url.trim()).map_err(|err| err.to_string())?;
    let request_failed_preview = || LinkPreviewUpdate {
        url: url.to_string(),
        title: fallback_title_from_url(&preview_url),
        image_path: String::new(),
        image_kind: "request-failed".into(),
    };

    let response = match client.get_with_budget(preview_url.clone(), &[
        (reqwest::header::ACCEPT, "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8"),
        (reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8"),
    ], budget)
    {
        Ok(response) => response,
        Err(error @ (PreviewHttpError::RateLimited(_) | PreviewHttpError::Storage)) => return Err(error),
        Err(error) if error.should_abort_icon_fallback() => {
            info!(
                "link preview fetch failed with non-retryable fallback error ({}); skipping icon probe",
                String::from(error)
            );
            return Ok(request_failed_preview());
        }
        Err(error) => {
            let mut fallback = fallback_link_preview(client, &preview_url, "", error.is_path_access_error(), budget)?;
            if fallback.image_path.is_empty() {
                fallback.image_kind = "request-failed".into();
            }
            info!("link preview fetch failed; using a local icon");
            return Ok(fallback);
        }
    };
    if !response.status().is_success() {
        let status = response.status();
        let mut fallback = fallback_link_preview(client, &preview_url, "", false, budget)?;
        if fallback.image_path.is_empty() {
            fallback.image_kind = "request-failed".into();
        }
        info!(
            "link preview fetch returned HTTP {}; using a local icon",
            status
        );
        return Ok(fallback);
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !content_type.is_empty()
        && !content_type.starts_with("text/html")
        && !content_type.starts_with("application/xhtml+xml")
    {
        let fallback = fallback_link_preview(client, &preview_url, "", false, budget)?;
        info!(
            "link preview fetch returned non-html {}; using a local icon",
            content_type
        );
        return Ok(fallback);
    }
    if let Some(content_length) = response_content_length(&response) {
        let max_allowed = if content_type.is_empty() {
            MAX_PREVIEW_HTML_BYTES
        } else {
            MAX_PREVIEW_CONTENT_LENGTH_BYTES
        };
        if content_length > max_allowed {
            let fallback = fallback_link_preview(client, &preview_url, "", false, budget)?;
            info!(
                "link preview fetch content-length {} exceeds {} bytes (content-type={:?}); using a local icon",
                content_length, max_allowed, content_type
            );
            return Ok(fallback);
        }
    }
    let final_url = response.url().clone();
    budget.remaining()?;
    let html = match client.text(response) {
        Ok(html) => html,
        Err(_) => {
            info!("link preview response body failed; skipping icon probe");
            return Ok(request_failed_preview());
        }
    };
    budget.remaining()?;
    let document = scraper::Html::parse_document(&html);
    let title = title_from_html(&document);
    let image_url = meta_content(&document, "meta[property='og:image']")
        .or_else_non_empty(|| meta_content(&document, "meta[property='og:image:secure_url']"))
        .or_else_non_empty(|| meta_content(&document, "meta[name='twitter:image']"))
        .or_else_non_empty(|| meta_content(&document, "meta[name='twitter:image:src']"));

    let mut image_kind = String::new();
    let mut image_path = fetch_preview_image(client, &final_url, &image_url, budget)?;
    if !image_path.is_empty() {
        image_kind = if is_icon_url(&image_url) {
            "icon".to_string()
        } else {
            "preview".to_string()
        };
    } else {
        let icon_candidates = icon_hrefs_from_html(&document)
            .into_iter()
            .take(LINK_FALLBACK_ICON_PATHS.len())
            .chain(
                LINK_FALLBACK_ICON_PATHS
                    .iter()
                    .map(|path| (*path).to_string()),
            )
            .collect::<Vec<_>>();
        match probe_icon_candidates(client, &final_url, &icon_candidates, budget) {
            Ok(path) => image_path = path,
            Err(error @ (PreviewHttpError::RateLimited(_) | PreviewHttpError::Storage)) => {
                return Err(error)
            }
            Err(_) => {}
        }
        if !image_path.is_empty() {
            image_kind = "icon".to_string();
        }
        if image_path.is_empty() {
            image_kind = "default-icon".to_string();
        }
    }

    Ok(LinkPreviewUpdate {
        url: url.to_string(),
        title: if title.is_empty() {
            fallback_title_from_url(&preview_url)
        } else {
            title
        },
        image_path,
        image_kind,
    })
}

fn should_skip_link_preview_refresh(url: &str) -> bool {
    let Ok(mut cache) = LINK_PREVIEW_ATTEMPT_CACHE.lock() else {
        return false;
    };
    cache.retain(|_, state| {
        state.at.elapsed() < Duration::from_secs(LINK_PREVIEW_CACHE_RETENTION_SECS)
    });
    cache
        .get(url)
        .map(|state| {
            let cooldown = if state.failed {
                LINK_PREVIEW_FAILURE_COOLDOWN_SECS
            } else {
                LINK_PREVIEW_SUCCESS_COOLDOWN_SECS
            };
            state.at.elapsed() < Duration::from_secs(cooldown)
        })
        .unwrap_or(false)
}

fn remember_link_preview_attempt(url: &str, failed: bool) {
    if let Ok(mut cache) = LINK_PREVIEW_ATTEMPT_CACHE.lock() {
        cache.insert(
            url.to_string(),
            LinkPreviewAttemptState {
                at: Instant::now(),
                failed,
            },
        );
    }
}

#[derive(Clone)]
pub(crate) struct LinkPreviewRecord {
    pub(crate) id: u64,
    pub(crate) hash: String,
    pub(crate) time: u64,
    pub(crate) content: String,
}

fn link_url_from_content(content: &str) -> String {
    content.split("|||").next().unwrap_or("").trim().to_string()
}

fn find_link_record_for_preview(url: &str) -> Result<Option<LinkPreviewRecord>, String> {
    let conn = db();
    conn.query_row(
        "select id, hash, cast(time as integer), content from clipboard
         where item_type = ?1 and substr(content, 1, instr(content || '|||', '|||') - 1) = ?2
         order by time desc, id desc limit 1",
        rusqlite::params![ItemType::Link.to_string(), url],
        read_link_preview_record,
    )
    .optional()
    .map_err(|err| err.to_string())
}

fn read_link_preview_record(row: &Row<'_>) -> rusqlite::Result<LinkPreviewRecord> {
    Ok(LinkPreviewRecord {
        id: row.get(0)?,
        hash: row.get(1)?,
        time: row.get::<_, i64>(2)?.max(0) as u64,
        content: row.get(3)?,
    })
}

fn link_record_cached_image_path(record: &LinkPreviewRecord) -> String {
    record
        .content
        .split("|||")
        .nth(1)
        .map(|value| value.to_string())
        .unwrap_or_default()
}

fn link_record_cached_image_kind(record: &LinkPreviewRecord) -> String {
    record
        .content
        .split("|||")
        .nth(3)
        .map(|value| value.to_string())
        .unwrap_or_default()
}

fn link_record_cached_refresh_day(record: &LinkPreviewRecord) -> String {
    record
        .content
        .split("|||")
        .nth(4)
        .map(|value| value.to_string())
        .unwrap_or_default()
}

fn cached_link_image_is_usable(path: &str) -> bool {
    if path.trim().is_empty() {
        return false;
    }
    let Ok(bytes) = history_store::read_file(path) else {
        return false;
    };
    if bytes.is_empty() {
        return false;
    }
    let html_text = std::str::from_utf8(&bytes)
        .map(|text| {
            let text = text.trim_start().to_ascii_lowercase();
            text.starts_with("<!doctype html") || text.starts_with("<html")
        })
        .unwrap_or(false);
    if html_text {
        return false;
    }
    if crate::image_preview::is_svg_bytes(&bytes) {
        return bytes.len() <= 5 * 1024 * 1024
            && crate::image_preview::image_dimensions_from_bytes(&bytes).is_ok_and(
                |(width, height)| {
                    crate::clipboard_budget::validate_dimensions(
                        width,
                        height,
                        crate::clipboard_budget::ImageOperation::Automatic,
                    )
                    .is_ok()
                },
            );
    }
    infer::get(&bytes)
        .map(|kind| kind.mime_type().starts_with("image/"))
        .unwrap_or_else(|| {
            bytes.starts_with(&[0x00, 0x00, 0x01, 0x00])
                || bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")
        })
}

fn link_preview_is_fresh_for_day(record: &LinkPreviewRecord, local_day: &str) -> bool {
    if local_day.is_empty() || link_record_cached_refresh_day(record) != local_day {
        return false;
    }
    matches!(
        link_record_cached_image_kind(record).as_str(),
        "default-icon" | "request-failed"
    ) || cached_link_image_is_usable(&link_record_cached_image_path(record))
}

pub fn refresh_link_previews(urls: Vec<String>) -> Result<Vec<LinkPreviewUpdate>, String> {
    refresh_link_previews_with_cancellation(urls, || true)
}

pub(crate) fn refresh_link_previews_with_cancellation(
    urls: Vec<String>,
    is_current: impl Fn() -> bool + Sync,
) -> Result<Vec<LinkPreviewUpdate>, String> {
    let mut records = Vec::new();
    for url in urls.into_iter().take(10) {
        if !is_current() {
            break;
        }
        if is_previewable_domain_link(url.trim()) {
            if let Some(record) = find_link_record_for_preview(url.trim())? {
                records.push(record);
            }
        }
    }
    refresh_link_records_concurrent(
        records,
        false,
        &is_current,
        |url| fetch_link_preview(url, &is_current, None),
        |_| Vec::new(),
        |_| {},
        |_, _| {},
    )
}

#[cfg(test)]
pub(crate) fn refresh_loaded_link_previews(
    records: Vec<LinkPreviewRecord>,
    is_current: impl Fn() -> bool + Sync,
    related_rows: impl Fn(&str) -> Vec<u64>,
    on_updated: impl FnMut(&str),
    on_rate_limited: impl FnMut(LinkPreviewRecord, Instant),
) -> Result<Vec<LinkPreviewUpdate>, String> {
    refresh_link_records_concurrent(
        records,
        true,
        &is_current,
        |url| fetch_link_preview(url, &is_current, None),
        related_rows,
        on_updated,
        on_rate_limited,
    )
}

fn link_preview_needs_refresh(
    record: &LinkPreviewRecord,
    local_day: &str,
    now: u64,
    allow_old_missing: bool,
) -> bool {
    let kind = link_record_cached_image_kind(record);
    let legacy_generated = kind == "generated-icon" || kind == "brand-icon";
    if !legacy_generated && link_preview_is_fresh_for_day(record, local_day) {
        return false;
    }
    let image_path = link_record_cached_image_path(record);
    let usable = cached_link_image_is_usable(&image_path);
    if record.time < now.saturating_sub(LINK_PREVIEW_HISTORY_WINDOW_MILLIS)
        && (!allow_old_missing || usable)
    {
        return false;
    }
    legacy_generated
        || !(link_record_cached_refresh_day(record).is_empty()
            && should_skip_link_preview_refresh(&link_url_from_content(&record.content))
            && (kind == "default-icon" || usable))
}

#[cfg(test)]
fn refresh_link_records_with(
    records: Vec<LinkPreviewRecord>,
    allow_old_missing: bool,
    is_current: &impl Fn() -> bool,
    fetch: impl FnMut(&str) -> Result<LinkPreviewUpdate, PreviewHttpError>,
) -> Result<Vec<LinkPreviewUpdate>, String> {
    refresh_link_records_with_updates(
        records,
        allow_old_missing,
        is_current,
        fetch,
        |_| Vec::new(),
        |_| {},
        |_, _| {},
    )
}

fn same_day_link_preview_from_loaded_rows(
    url: &str,
    local_day: &str,
    target_id: u64,
    ids: Vec<u64>,
) -> Option<LinkPreviewUpdate> {
    let mut fallback = None;
    for id in ids.into_iter().filter(|id| *id != target_id) {
        let Some(record) = db()
            .query_row(
                "select id, hash, cast(time as integer), content from clipboard
                 where id = ?1 and item_type = 'Link'",
                [id],
                read_link_preview_record,
            )
            .optional()
            .ok()
            .flatten()
        else {
            continue;
        };
        if link_url_from_content(&record.content) != url
            || link_record_cached_refresh_day(&record) != local_day
        {
            continue;
        }
        let image_kind = link_record_cached_image_kind(&record);
        if matches!(image_kind.as_str(), "generated-icon" | "brand-icon") {
            continue;
        }
        let image_path = link_record_cached_image_path(&record);
        let usable = cached_link_image_is_usable(&image_path);
        if !usable && !matches!(image_kind.as_str(), "default-icon" | "request-failed") {
            continue;
        }
        let update = LinkPreviewUpdate {
            url: url.into(),
            title: record
                .content
                .split("|||")
                .nth(2)
                .unwrap_or_default()
                .into(),
            image_path: if usable { image_path } else { String::new() },
            image_kind,
        };
        if usable {
            return Some(update);
        }
        if fallback.is_none() {
            fallback = Some(update);
        }
    }
    fallback
}

#[derive(Clone)]
pub(crate) struct PreparedLinkPreview {
    pub(crate) record: LinkPreviewRecord,
    pub(crate) url: String,
    pub(crate) cached_image_path: String,
    pub(crate) cached_image_kind: String,
}

pub(crate) enum PreparedLinkTask {
    Skip {
        notify_url: Option<String>,
    },
    Fetch(PreparedLinkPreview),
    CommitCached {
        prepared: PreparedLinkPreview,
        update: LinkPreviewUpdate,
    },
}

pub(crate) enum LinkPreviewCommitOutcome {
    Updated(LinkPreviewUpdate),
    Unchanged,
    Cancelled,
    RateLimited(LinkPreviewRecord, Instant),
}

/// 校验记录仍存在于库且未过时，识别是否可直接复用同日同行封面或需执行抓取。
pub(crate) fn prepare_link_preview_task(
    candidate: &LinkPreviewRecord,
    allow_old_missing: bool,
    local_day: &str,
    now_millis: u64,
    related_rows: &[u64],
) -> Result<PreparedLinkTask, String> {
    let url = link_url_from_content(&candidate.content);
    if url.is_empty() || !is_previewable_domain_link(&url) {
        return Ok(PreparedLinkTask::Skip { notify_url: None });
    }
    let Some(record) = db()
        .query_row(
            "select id, hash, cast(time as integer), content from clipboard
             where id = ?1 and hash = ?2 and item_type = 'Link'",
            rusqlite::params![candidate.id, candidate.hash],
            read_link_preview_record,
        )
        .optional()
        .map_err(|err| err.to_string())?
    else {
        return Ok(PreparedLinkTask::Skip { notify_url: None });
    };
    if link_url_from_content(&record.content) != url {
        return Ok(PreparedLinkTask::Skip { notify_url: None });
    }
    let needs_refresh =
        link_preview_needs_refresh(&record, local_day, now_millis, allow_old_missing);
    let cached_image_path = link_record_cached_image_path(&record);
    let reusable = if !related_rows.is_empty()
        && (needs_refresh || !cached_link_image_is_usable(&cached_image_path))
    {
        same_day_link_preview_from_loaded_rows(&url, local_day, record.id, related_rows.to_vec())
    } else {
        None
    };
    if !needs_refresh
        && reusable
            .as_ref()
            .is_none_or(|update| update.image_path.is_empty())
    {
        // Completion can race with the search snapshot before it enters the queue.
        let notify_url = (record.content != candidate.content).then_some(url);
        return Ok(PreparedLinkTask::Skip { notify_url });
    }
    let prepared = PreparedLinkPreview {
        cached_image_kind: link_record_cached_image_kind(&record),
        record,
        url,
        cached_image_path,
    };
    if let Some(update) = reusable {
        Ok(PreparedLinkTask::CommitCached { prepared, update })
    } else {
        Ok(PreparedLinkTask::Fetch(prepared))
    }
}

/// 将单条抓取结果安全落库并同步搜索索引，保留已有有效缓存图片及取消边界策略。
pub(crate) fn commit_link_preview_result(
    prepared: PreparedLinkPreview,
    fetched: Result<LinkPreviewUpdate, PreviewHttpError>,
    local_day: &str,
    is_current: &dyn Fn() -> bool,
) -> Result<LinkPreviewCommitOutcome, String> {
    let PreparedLinkPreview {
        record,
        url,
        cached_image_path,
        cached_image_kind,
    } = prepared;
    let completed_image = fetched
        .as_ref()
        .is_ok_and(|update| cached_link_image_is_usable(&update.image_path));
    if !is_current() && !completed_image {
        return Ok(LinkPreviewCommitOutcome::Cancelled);
    }
    let mut update = match fetched {
        Ok(update) => update,
        Err(PreviewHttpError::RateLimited(retry_at)) => {
            return match retry_at {
                Some(retry_at) => Ok(LinkPreviewCommitOutcome::RateLimited(record, retry_at)),
                None => Ok(LinkPreviewCommitOutcome::Unchanged),
            };
        }
        Err(PreviewHttpError::Storage) => return Ok(LinkPreviewCommitOutcome::Unchanged),
        Err(_) => {
            info!("link preview refresh skipped after a fetch failure");
            LinkPreviewUpdate {
                url: url.clone(),
                title: String::new(),
                image_path: String::new(),
                image_kind: "request-failed".into(),
            }
        }
    };
    let request_failed = update.image_kind == "request-failed";
    let host = reqwest::Url::parse(&url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_default();
    let outcome = if update.image_kind == "request-failed" {
        "request-failed"
    } else if update.image_path.is_empty() {
        "no-image"
    } else if update.image_kind == "icon" {
        "icon"
    } else {
        "preview"
    };
    info!("link preview result: host={host} stage=metadata outcome={outcome}");
    if update.image_path.is_empty() && cached_link_image_is_usable(&cached_image_path) {
        update.image_path = cached_image_path;
        update.image_kind = cached_image_kind;
        update.title = record
            .content
            .split("|||")
            .nth(2)
            .unwrap_or_default()
            .to_string();
    }
    let sanitized_title = update.title.replace("|||", " ").trim().to_string();
    let sanitized_title = if sanitized_title.is_empty() {
        host
    } else {
        sanitized_title
    };
    let sanitized_image_path = update.image_path.replace("|||", " ");
    let sanitized_image_kind = update.image_kind.replace("|||", " ");

    let next_content = format!(
        "{}|||{}|||{}|||{}|||{}",
        url, sanitized_image_path, sanitized_title, sanitized_image_kind, local_day
    );
    if record.content == next_content {
        return Ok(LinkPreviewCommitOutcome::Unchanged);
    }
    let stored_next_content = next_content.clone();

    if !is_current() && !completed_image {
        return Ok(LinkPreviewCommitOutcome::Cancelled);
    }
    let changed = db()
        .execute(
            "update clipboard set content = ?1, search_index = 0
             where id = ?2 and hash = ?3 and item_type = 'Link' and content = ?4",
            rusqlite::params![stored_next_content, record.id, record.hash, record.content],
        )
        .map_err(|err| err.to_string())?;
    if changed == 0 {
        return Ok(LinkPreviewCommitOutcome::Unchanged);
    }
    remember_link_preview_attempt(&url, request_failed);
    if let Some(stored) = db()
        .query_row(
            "select * from clipboard where hash = ?1",
            [&record.hash],
            read_stored_item,
        )
        .optional()
        .map_err(|err| err.to_string())?
    {
        engine::insert_with_pin(
            &stored_item_search_content(&stored),
            &record.hash,
            &record.id,
            stored.time,
            stored.pinned,
            stored.pinned_at,
        );
    }

    Ok(LinkPreviewCommitOutcome::Updated(LinkPreviewUpdate {
        url,
        title: sanitized_title,
        image_path: sanitized_image_path,
        image_kind: sanitized_image_kind,
    }))
}

#[cfg(test)]
fn refresh_link_records_with_updates(
    records: Vec<LinkPreviewRecord>,
    allow_old_missing: bool,
    is_current: &impl Fn() -> bool,
    mut fetch: impl FnMut(&str) -> Result<LinkPreviewUpdate, PreviewHttpError>,
    related_rows: impl Fn(&str) -> Vec<u64>,
    mut on_updated: impl FnMut(&str),
    mut on_rate_limited: impl FnMut(LinkPreviewRecord, Instant),
) -> Result<Vec<LinkPreviewUpdate>, String> {
    let _cleanup = crate::auto_cleanup::pause();
    let mut updates = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let local_day = Local::now().format("%Y-%m-%d").to_string();
    for candidate in records {
        if !is_current() {
            break;
        }
        if !seen.insert(candidate.id) {
            continue;
        }
        let url = link_url_from_content(&candidate.content);
        let siblings = related_rows(&url);
        let (prepared, fetched) = match prepare_link_preview_task(
            &candidate,
            allow_old_missing,
            &local_day,
            current_timestamp_millis(),
            &siblings,
        )? {
            PreparedLinkTask::Skip { notify_url } => {
                if let Some(url) = notify_url {
                    on_updated(&url);
                }
                continue;
            }
            PreparedLinkTask::CommitCached { prepared, update } => (prepared, Ok(update)),
            PreparedLinkTask::Fetch(prepared) => {
                let fetched = fetch(&prepared.url);
                (prepared, fetched)
            }
        };
        match commit_link_preview_result(prepared, fetched, &local_day, is_current)? {
            LinkPreviewCommitOutcome::Updated(update) => {
                on_updated(&update.url);
                updates.push(update);
            }
            LinkPreviewCommitOutcome::Unchanged => {}
            LinkPreviewCommitOutcome::Cancelled => break,
            LinkPreviewCommitOutcome::RateLimited(record, retry_at) => {
                on_rate_limited(record, retry_at);
            }
        }
    }
    Ok(updates)
}

/// 以受控小并发抓取一批链接并按唯一 URL 去重：任意快链接完成即刻落库并触发 UI 刷新，不被慢链接阻塞。
fn refresh_link_records_concurrent(
    records: Vec<LinkPreviewRecord>,
    allow_old_missing: bool,
    is_current: &(impl Fn() -> bool + Sync),
    fetch: impl Fn(&str) -> Result<LinkPreviewUpdate, PreviewHttpError> + Sync,
    related_rows: impl Fn(&str) -> Vec<u64>,
    mut on_updated: impl FnMut(&str),
    mut on_rate_limited: impl FnMut(LinkPreviewRecord, Instant),
) -> Result<Vec<LinkPreviewUpdate>, String> {
    struct UniqueFetchGroup {
        primary: PreparedLinkPreview,
        followers: Vec<PreparedLinkPreview>,
    }

    let _cleanup = crate::auto_cleanup::pause();
    let mut updates = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let local_day = Local::now().format("%Y-%m-%d").to_string();
    let now_millis = current_timestamp_millis();
    let mut groups: Vec<UniqueFetchGroup> = Vec::new();
    let mut url_to_group: HashMap<String, usize> = HashMap::new();

    for candidate in records {
        if !is_current() {
            break;
        }
        if !seen.insert(candidate.id) {
            continue;
        }
        let url = link_url_from_content(&candidate.content);
        let siblings = related_rows(&url);
        match prepare_link_preview_task(
            &candidate,
            allow_old_missing,
            &local_day,
            now_millis,
            &siblings,
        )? {
            PreparedLinkTask::Skip { notify_url } => {
                if let Some(url) = notify_url {
                    on_updated(&url);
                }
            }
            PreparedLinkTask::CommitCached { prepared, update } => {
                if let LinkPreviewCommitOutcome::Updated(update) =
                    commit_link_preview_result(prepared, Ok(update), &local_day, is_current)?
                {
                    on_updated(&update.url);
                    updates.push(update);
                }
            }
            PreparedLinkTask::Fetch(prepared) => {
                if let Some(&group_idx) = url_to_group.get(&prepared.url) {
                    groups[group_idx].followers.push(prepared);
                } else {
                    let group_idx = groups.len();
                    url_to_group.insert(prepared.url.clone(), group_idx);
                    groups.push(UniqueFetchGroup {
                        primary: prepared,
                        followers: Vec::new(),
                    });
                }
            }
        }
    }

    if groups.is_empty() || !is_current() {
        return Ok(updates);
    }

    let mut commit_group = |group: UniqueFetchGroup,
                            fetched: Result<LinkPreviewUpdate, PreviewHttpError>|
     -> Result<(), String> {
        let mut records_to_commit = Vec::with_capacity(1 + group.followers.len());
        records_to_commit.push(group.primary);
        records_to_commit.extend(group.followers);
        let mut rate_limit_reported = false;
        for prepared in records_to_commit {
            match commit_link_preview_result(prepared, fetched.clone(), &local_day, is_current)? {
                LinkPreviewCommitOutcome::Updated(update) => {
                    on_updated(&update.url);
                    updates.push(update);
                }
                LinkPreviewCommitOutcome::Unchanged => {}
                LinkPreviewCommitOutcome::Cancelled => {}
                LinkPreviewCommitOutcome::RateLimited(record, retry_at) => {
                    if !rate_limit_reported {
                        rate_limit_reported = true;
                        on_rate_limited(record, retry_at);
                    }
                }
            }
        }
        Ok(())
    };

    if groups.len() == 1 {
        let group = groups.pop().unwrap();
        let fetched = fetch(&group.primary.url);
        commit_group(group, fetched)?;
        return Ok(updates);
    }

    let worker_count = groups.len().min(LINK_PREVIEW_CONCURRENCY);
    let urls: Vec<String> = groups
        .iter()
        .map(|group| group.primary.url.clone())
        .collect();
    let mut group_slots: Vec<Option<UniqueFetchGroup>> = groups.into_iter().map(Some).collect();
    let next_idx = std::sync::atomic::AtomicUsize::new(0);
    let mut first_error: Option<String> = None;

    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel();
        for _ in 0..worker_count {
            let tx = tx.clone();
            let cursor = &next_idx;
            let urls = &urls;
            let fetch = &fetch;
            scope.spawn(move || {
                while is_current() {
                    let idx = cursor.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some(url) = urls.get(idx) else {
                        break;
                    };
                    let fetched = fetch(url);
                    if tx.send((idx, fetched)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        for (idx, fetched) in rx {
            let Some(group) = group_slots[idx].take() else {
                continue;
            };
            if first_error.is_none() {
                if let Err(err) = commit_group(group, fetched) {
                    first_error = Some(err);
                }
            }
        }
    });

    if let Some(err) = first_error {
        return Err(err);
    }
    Ok(updates)
}

fn save_preview_image(bytes: &[u8]) -> Result<String, PreviewHttpError> {
    save_to_disk(bytes, &calculate_xxhash64(bytes)).map_err(|error| {
        error!("Failed to store link preview image: {error}");
        PreviewHttpError::Storage
    })
}

fn save_captured_data(data: &[u8], hash: &str) -> Option<String> {
    save_to_disk(data, hash)
        .map_err(|error| error!("Failed to store captured clipboard file: {error}"))
        .ok()
}

pub(crate) fn save_to_disk(data: &[u8], hash: &str) -> Result<String, String> {
    use std::io::Write;

    let dir = data_dir();
    let path = dir.join(hash);
    if !path.is_file() {
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let mut temp = tempfile::NamedTempFile::new_in(&dir).map_err(|error| error.to_string())?;
        temp.write_all(data).map_err(|error| error.to_string())?;
        if let Err(error) = temp.persist_noclobber(&path) {
            if error.error.kind() != std::io::ErrorKind::AlreadyExists || !path.is_file() {
                return Err(error.error.to_string());
            }
        }
    }
    Ok(native_path_string(&path))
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
    fn rich_text_symbol_hash_ignores_volatile_payload() {
        let first_html = b"<span data-copy-id=\"1\">&#10067;</span>".to_vec();
        let second_html = b"<span data-copy-id=\"2\">&#10067;</span>".to_vec();
        let first_png = vec![1, 2, 3, 4];
        let second_png = vec![4, 3, 2, 1];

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
    }

    #[test]
    fn in_memory_filters_treat_disk_backed_long_text_as_text_only() {
        let item = Item {
            id: 1,
            content: String::new(),
            preview_content: String::new(),
            text_content: String::new(),
            rich_html: String::new(),
            app_source: String::new(),
            source_metadata: SourceMetadata::default(),
            app_icon_path: String::new(),
            hash: "disk-backed-long-text".to_string(),
            title_color: String::new(),
            item_type: ItemType::TextFile,
            time: 1,
            search_index: 1,
            label: 0,
            pinned: false,
            pinned_at: 0,
            tags: Vec::new(),
        };
        let file_filter = SearchFilter {
            item_type: Some("File".to_string()),
            ..Default::default()
        };
        let text_filter = SearchFilter {
            item_type: Some("Text".to_string()),
            ..Default::default()
        };

        assert!(!item_matches_filter(&item, &file_filter));
        assert!(item_matches_filter(&item, &text_filter));

        // The shipping query categorizes by stored identity, independently
        // of the single-image File card's visual header.
        let image_filter = SearchFilter {
            item_type: Some("Image".into()),
            ..Default::default()
        };
        let image_file = Item {
            item_type: ItemType::File,
            content: r#"["photo.png"]"#.into(),
            ..item
        };
        assert!(item_matches_filter(&image_file, &file_filter));
        assert!(!item_matches_filter(&image_file, &image_filter));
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
}

#[allow(dead_code)]
pub fn get_on_disk(_path: String) -> Vec<u8> {
    Vec::new()
}

#[allow(dead_code)]
pub fn get_text_preview_on_disk(path: String, search_word: String) -> String {
    let bytes =
        history_store::read_file(&path).unwrap_or_else(|_| fs::read(&path).unwrap_or_default());
    let content = String::from_utf8_lossy(&bytes).to_string();
    if search_word.is_empty() {
        return content;
    }
    content
        .find(search_word.as_str())
        .map(|index| content[index..].chars().take(4096).collect())
        .unwrap_or_else(|| content.chars().take(4096).collect())
}

#[allow(dead_code)]
pub fn current_timestamp_millis() -> u64 {
    Utc::now().timestamp_millis() as u64
}
