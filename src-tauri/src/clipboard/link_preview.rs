//! Link preview fetching, caching and refresh for stored Link records.

use super::*;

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

pub(super) fn title_from_html(document: &scraper::Html) -> String {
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

pub(super) fn icon_hrefs_from_html(document: &scraper::Html) -> Vec<String> {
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

pub(super) fn decode_inline_preview_image(value: &str) -> Result<Vec<u8>, &'static str> {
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

pub(super) fn read_preview_image_bytes(
    body: impl std::io::Read,
) -> std::io::Result<Option<Vec<u8>>> {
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
pub(super) fn fetch_preview_image(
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

pub(super) fn fallback_icon_candidates(
    url: &reqwest::Url,
    path_access_denied: bool,
) -> Vec<String> {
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

pub(super) fn fallback_link_preview(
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

pub(super) fn fetch_link_preview_with_client(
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
    LinkContent::parse(content).url.trim().to_string()
}

pub(super) fn find_link_record_for_preview(url: &str) -> Result<Option<LinkPreviewRecord>, String> {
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

pub(super) fn read_link_preview_record(row: &Row<'_>) -> rusqlite::Result<LinkPreviewRecord> {
    Ok(LinkPreviewRecord {
        id: row.get(0)?,
        hash: row.get(1)?,
        time: row.get::<_, i64>(2)?.max(0) as u64,
        content: row.get(3)?,
    })
}

pub(super) fn link_record_cached_image_path(record: &LinkPreviewRecord) -> String {
    LinkContent::parse(&record.content).image_path.to_string()
}

fn link_record_cached_image_kind(record: &LinkPreviewRecord) -> String {
    LinkContent::parse(&record.content).image_kind.to_string()
}

fn link_record_cached_refresh_day(record: &LinkPreviewRecord) -> String {
    LinkContent::parse(&record.content).refresh_day.to_string()
}

pub(super) fn cached_link_image_is_usable(path: &str) -> bool {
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

pub(super) fn link_preview_is_fresh_for_day(record: &LinkPreviewRecord, local_day: &str) -> bool {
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

pub(super) fn link_preview_needs_refresh(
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
pub(super) fn refresh_link_records_with(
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
            title: LinkContent::parse(&record.content).title.into(),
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
        update.title = LinkContent::parse(&record.content).title.to_string();
    }
    let sanitized_title = update
        .title
        .replace(LinkContent::SEPARATOR, " ")
        .trim()
        .to_string();
    let sanitized_title = if sanitized_title.is_empty() {
        host
    } else {
        sanitized_title
    };
    let sanitized_image_path = update.image_path.replace(LinkContent::SEPARATOR, " ");
    let sanitized_image_kind = update.image_kind.replace(LinkContent::SEPARATOR, " ");

    let next_content = LinkContent {
        url: &url,
        image_path: &sanitized_image_path,
        title: &sanitized_title,
        image_kind: &sanitized_image_kind,
        refresh_day: &local_day,
    }
    .encode();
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
pub(super) fn refresh_link_records_with_updates(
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
pub(super) fn refresh_link_records_concurrent(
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
