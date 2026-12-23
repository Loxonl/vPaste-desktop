use regex::Regex;
use strum_macros::EnumString;

use crate::clipboard::color;

/// Stored content of a Link record:
/// `url|||image_path|||title|||image_kind|||refresh_day`.
///
/// Older records may stop after any field; missing fields read as empty.
/// Fields are returned exactly as stored, so callers decide whether to trim.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LinkContent<'a> {
    pub(crate) url: &'a str,
    pub(crate) image_path: &'a str,
    pub(crate) title: &'a str,
    pub(crate) image_kind: &'a str,
    pub(crate) refresh_day: &'a str,
}

impl<'a> LinkContent<'a> {
    pub(crate) const SEPARATOR: &'static str = "|||";

    pub(crate) fn parse(content: &'a str) -> Self {
        let mut fields = content.split(Self::SEPARATOR);
        let mut next = || fields.next().unwrap_or("");
        Self {
            url: next(),
            image_path: next(),
            title: next(),
            image_kind: next(),
            refresh_day: next(),
        }
    }

    /// The stored title, or the raw URL when the title is empty.
    pub(crate) fn title_or_url(&self) -> &'a str {
        if self.title.is_empty() {
            self.url
        } else {
            self.title
        }
    }

    /// Joins all five fields. Callers remove separators from fetched values.
    pub(crate) fn encode(&self) -> String {
        [
            self.url,
            self.image_path,
            self.title,
            self.image_kind,
            self.refresh_day,
        ]
        .join(Self::SEPARATOR)
    }
}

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

#[cfg(test)]
mod link_content_tests {
    use super::LinkContent;

    #[test]
    fn parses_every_stored_shape_without_trimming() {
        let cases = [
            ("", LinkContent::default()),
            (
                "https://example.com",
                LinkContent {
                    url: "https://example.com",
                    ..Default::default()
                },
            ),
            (
                " https://example.com |||",
                LinkContent {
                    url: " https://example.com ",
                    ..Default::default()
                },
            ),
            (
                "https://example.com|||/cache/a.png|||Example",
                LinkContent {
                    url: "https://example.com",
                    image_path: "/cache/a.png",
                    title: "Example",
                    ..Default::default()
                },
            ),
            (
                "https://example.com|||/cache/a.png|||Example|||preview",
                LinkContent {
                    url: "https://example.com",
                    image_path: "/cache/a.png",
                    title: "Example",
                    image_kind: "preview",
                    refresh_day: "",
                },
            ),
            (
                "https://example.com||||||Title|||default-icon|||2026-08-06|||extra",
                LinkContent {
                    url: "https://example.com",
                    image_path: "",
                    title: "Title",
                    image_kind: "default-icon",
                    refresh_day: "2026-08-06",
                },
            ),
        ];
        for (content, expected) in cases {
            assert_eq!(LinkContent::parse(content), expected, "{content:?}");
        }
    }

    #[test]
    fn title_falls_back_to_the_raw_url() {
        assert_eq!(LinkContent::parse("u|||p|||Title").title_or_url(), "Title");
        assert_eq!(LinkContent::parse("u|||p||||||kind").title_or_url(), "u");
        assert_eq!(LinkContent::parse(" u ").title_or_url(), " u ");
        assert_eq!(LinkContent::parse("").title_or_url(), "");
    }

    #[test]
    fn encode_writes_all_five_fields_and_round_trips() {
        let link = LinkContent {
            url: "https://example.com",
            image_path: "/cache/a.png",
            title: "Example",
            image_kind: "preview",
            refresh_day: "2026-08-06",
        };
        let stored = link.encode();
        assert_eq!(
            stored,
            "https://example.com|||/cache/a.png|||Example|||preview|||2026-08-06"
        );
        assert_eq!(LinkContent::parse(&stored), link);
        assert_eq!(
            LinkContent {
                url: "u",
                ..Default::default()
            }
            .encode(),
            "u||||||||||||"
        );
    }
}
