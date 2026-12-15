use regex::Regex;
use strum_macros::EnumString;

use crate::clipboard::color;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct HistoryCursor {
    pub(crate) pinned: bool,
    pub(crate) pinned_at: u64,
    pub(crate) time: u64,
    pub(crate) id: u64,
}

impl HistoryCursor {
    pub(crate) fn is_start(self) -> bool {
        self == Self::default()
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn to_sort_key(self) -> (u64, u64, u64, u64) {
        if self.is_start() {
            (1, u64::MAX, u64::MAX, u64::MAX)
        } else {
            (
                u64::from(self.pinned),
                if self.pinned { self.pinned_at } else { 0 },
                self.time,
                self.id,
            )
        }
    }

    pub(crate) fn to_sql_bounds(self) -> (i64, i64, i64, i64) {
        if self.is_start() {
            (1, i64::MAX, i64::MAX, i64::MAX)
        } else {
            (
                i64::from(self.pinned),
                if self.pinned {
                    self.pinned_at as i64
                } else {
                    0
                },
                self.time as i64,
                self.id as i64,
            )
        }
    }
}

#[derive(serde::Serialize, Debug)]
pub struct Page<T> {
    pub list: Vec<T>,
    pub consumed: u128,
    #[serde(rename = "hasMore")]
    pub has_more: bool,
    #[serde(rename = "nextId")]
    pub next_id: u64,
    #[serde(rename = "nextTime")]
    pub next_time: u64,
    #[serde(rename = "nextPinned")]
    pub next_pinned: bool,
    #[serde(rename = "nextPinnedAt")]
    pub next_pinned_at: u64,
}

#[derive(serde::Serialize, Clone)]
pub struct Item {
    pub id: usize,
    pub content: String,
    #[serde(rename = "previewContent")]
    pub preview_content: String,
    #[serde(rename = "textContent")]
    pub text_content: String,
    #[serde(rename = "richHtml")]
    pub rich_html: String,
    #[serde(rename = "appSource")]
    pub app_source: String,
    #[serde(rename = "appIconPath")]
    pub app_icon_path: String,
    #[serde(rename = "sourceMetadata")]
    pub source_metadata: super::source_metadata::SourceMetadata,
    pub hash: String,
    #[serde(rename = "titleColor")]
    pub title_color: String,
    #[serde(rename = "itemType")]
    pub item_type: ItemType,
    pub time: u64,
    pub search_index: u8,
    pub label: u64,
    pub pinned: bool,
    #[serde(rename = "pinnedAt")]
    pub pinned_at: u64,
    pub tags: Vec<ItemTag>,
}

#[derive(serde::Serialize, Debug, Clone)]
pub struct ItemTag {
    pub id: i64,
    pub name: String,
}

#[derive(serde::Serialize, strum_macros::Display, EnumString, Debug, PartialEq, Clone)]
pub enum ItemType {
    Text,
    TextFile,
    Color,
    Image,
    Link,
    File,
}

#[allow(dead_code)]
pub fn convert_type(content: &str) -> ItemType {
    let url_regex = Regex::new(r"^(http|https)://[^\s/$.?#].[^\s]*$").unwrap();
    if url_regex.is_match(content) {
        return ItemType::Link;
    }
    if color::is_color(content.trim()) {
        return ItemType::Color;
    }

    ItemType::Text
}
