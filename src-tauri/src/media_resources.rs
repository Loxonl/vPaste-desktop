use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc, LazyLock, Mutex,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, OnceCell, Semaphore};

use crate::{history_store, image_preview};
use image_preview::HistoryImageMetadata;

const CACHE_LIMIT: usize = 96;
type SharedLoad = Arc<OnceCell<Result<MediaResource, String>>>;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MediaIntent {
    Card,
    Animated,
    Preview,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum CardSize {
    Standard,
    Retina,
    Legacy,
}

impl CardSize {
    fn from_width(width: u32) -> Result<Self, String> {
        match width {
            240 => Ok(Self::Standard),
            480 => Ok(Self::Retina),
            720 => Ok(Self::Legacy),
            _ => Err("unsupported card image size".into()),
        }
    }
    fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Standard => (240, 180),
            Self::Retina => (480, 360),
            Self::Legacy => (720, 420),
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MediaResource {
    pub(crate) asset_path: String,
    pub(crate) metadata: HistoryImageMetadata,
}

struct Entry {
    load: SharedLoad,
}

type CacheKey = (String, u64, MediaIntent, CardSize);

#[derive(Default)]
struct Cache {
    entries: HashMap<CacheKey, Entry>,
    order: VecDeque<CacheKey>,
    /// 按源指纹维护单调递增代次，刷新时原子换代并摘除全部旧条目，彻底隔离跨用途在途旧请求。
    generations: HashMap<String, u64>,
    /// 按源指纹追踪在途刷新计数与唤醒通知，阻止同源非刷新请求在旧元数据清理前抢跑填入新代次。
    active_refreshes: HashMap<String, (usize, Arc<Notify>)>,
}

struct RefreshBarrierGuard {
    fingerprint: String,
}

impl Drop for RefreshBarrierGuard {
    fn drop(&mut self) {
        let notify = {
            let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
            if let Some((count, _)) = cache.active_refreshes.get_mut(&self.fingerprint) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    cache
                        .active_refreshes
                        .remove(&self.fingerprint)
                        .map(|(_, notify)| notify)
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some(notify) = notify {
            notify.notify_waiters();
        }
        CHANGED.notify_waiters();
    }
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(Cache::default()));
static CHANGED: Notify = Notify::const_new();
static MEDIA_WORK: Semaphore = Semaphore::const_new(2);
static CAPTURE_CARD_WIDTH: AtomicU32 = AtomicU32::new(240);

#[cfg(test)]
type TestAfterMetadataHook = Box<dyn FnOnce(&str, MediaIntent) + Send>;
#[cfg(test)]
static TEST_AFTER_METADATA_HOOK: LazyLock<Mutex<Option<TestAfterMetadataHook>>> =
    LazyLock::new(|| Mutex::new(None));

#[cfg(test)]
type TestBeforeRefreshCleanupHook = Box<dyn FnOnce(&str, MediaIntent) + Send>;
#[cfg(test)]
static TEST_BEFORE_REFRESH_CLEANUP_HOOK: LazyLock<Mutex<Option<TestBeforeRefreshCleanupHook>>> =
    LazyLock::new(|| Mutex::new(None));

#[cfg(test)]
type TestBeforeValidateHook = Box<dyn FnMut(&str, MediaIntent) + Send>;
#[cfg(test)]
static TEST_BEFORE_VALIDATE_HOOK: LazyLock<Mutex<Option<TestBeforeValidateHook>>> =
    LazyLock::new(|| Mutex::new(None));

#[cfg(test)]
type TestAfterValidateFailedHook = Arc<dyn Fn(&str, MediaIntent) + Send + Sync>;
#[cfg(test)]
static TEST_AFTER_VALIDATE_FAILED_HOOK: LazyLock<Mutex<Option<TestAfterValidateFailedHook>>> =
    LazyLock::new(|| Mutex::new(None));

fn is_valid_cached_card_asset(path: &str) -> bool {
    let candidate = std::path::Path::new(path);
    candidate.is_file() && crate::valid_png_cache_file(candidate)
}

pub(crate) fn card_width_for_scale_factor(scale_factor: f64) -> u32 {
    let pixels = 220.0 * scale_factor;
    if pixels <= 240.0 {
        240
    } else if pixels <= 480.0 {
        480
    } else {
        720
    }
}

pub(crate) fn set_capture_scale_factor(scale_factor: f64) {
    CAPTURE_CARD_WIDTH.store(card_width_for_scale_factor(scale_factor), Ordering::Relaxed);
}

/// Runs on the capture worker, before the history record becomes visible.
/// Captured image bytes are immutable; file references retain content validation.
pub(crate) fn prepare_captured_card(
    path: &str,
    captured_bytes: Option<&[u8]>,
) -> Result<MediaResource, String> {
    prepare_captured_card_at_width(
        path,
        captured_bytes,
        CAPTURE_CARD_WIDTH.load(Ordering::Relaxed),
    )
}

fn prepare_captured_card_at_width(
    path: &str,
    captured_bytes: Option<&[u8]>,
    width: u32,
) -> Result<MediaResource, String> {
    let size = CardSize::from_width(width)?;
    let Some(bytes) = captured_bytes else {
        return build_with_size(path, MediaIntent::Card, true, size);
    };
    let metadata = image_preview::metadata_from_bytes(path, bytes)?;
    let asset_path = if metadata.preview_limited {
        String::new()
    } else {
        // Use the same key as a normal foreground load, without rereading the image.
        let key = image_preview::source_cache_key(path).ok_or("image source is missing")?;
        card_asset_for_key(path, Some(bytes), size, &key)?
    };
    Ok(MediaResource {
        asset_path,
        metadata,
    })
}

pub(crate) async fn resolve(
    path: String,
    intent: MediaIntent,
    refresh: bool,
) -> Result<MediaResource, String> {
    resolve_for_card_width(path, intent, refresh, 720).await
}

pub(crate) async fn resolve_for_card_width(
    path: String,
    intent: MediaIntent,
    refresh: bool,
    width: u32,
) -> Result<MediaResource, String> {
    let size = if intent != MediaIntent::Card {
        CardSize::Legacy
    } else {
        CardSize::from_width(width)?
    };
    let fingerprint = image_preview::source_cache_key(&path)
        .ok_or_else(|| "image source is missing".to_string())?;
    let mut active_refresh = refresh;
    let mut rebuilt_invalid_asset = false;
    // 持有同源刷新 RAII 屏障，确保成功、失败、取消或 panic 时均必然释放并唤醒等待中的非刷新请求。
    let mut refresh_guard: Option<RefreshBarrierGuard> = None;
    enum AcquireOutcome {
        Ready(CacheKey, SharedLoad, bool),
        WaitCapacity,
        WaitRefresh(std::pin::Pin<Box<tokio::sync::futures::OwnedNotified>>),
    }
    loop {
        let notified = CHANGED.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let outcome = {
            let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
            if !active_refresh && refresh_guard.is_none() {
                // 同源存在在途刷新时，非刷新请求先挂起等待其完成，严禁在旧 metadata 清理前抢跑填入新代次。
                if let Some((_, refresh_notify)) = cache.active_refreshes.get(&fingerprint) {
                    let mut wait = Box::pin(Arc::clone(refresh_notify).notified_owned());
                    wait.as_mut().enable();
                    AcquireOutcome::WaitRefresh(wait)
                } else {
                    let generation = *cache.generations.get(&fingerprint).unwrap_or(&0);
                    let key = (fingerprint.clone(), generation, intent, size);
                    if let Some(entry) = cache.entries.get(&key) {
                        AcquireOutcome::Ready(key, entry.load.clone(), false)
                    } else {
                        if cache.entries.len() >= CACHE_LIMIT {
                            if let Some(old) = cache
                                .order
                                .iter()
                                .find(|old| {
                                    cache
                                        .entries
                                        .get(*old)
                                        .is_some_and(|entry| entry.load.get().is_some())
                                })
                                .cloned()
                            {
                                cache.entries.remove(&old);
                                cache.order.retain(|item| item != &old);
                            }
                        }
                        if cache.entries.len() < CACHE_LIMIT {
                            let load = Arc::new(OnceCell::new());
                            cache
                                .entries
                                .insert(key.clone(), Entry { load: load.clone() });
                            cache.order.push_back(key.clone());
                            AcquireOutcome::Ready(key, load, false)
                        } else {
                            AcquireOutcome::WaitCapacity
                        }
                    }
                }
            } else {
                if active_refresh {
                    // 先为新槽位腾出空间，避免满槽位回退时提前空递增代次或提前阻塞同源非刷新请求。
                    let remaining_other = cache
                        .entries
                        .keys()
                        .filter(|old| old.0 != fingerprint)
                        .count();
                    let evictable = if remaining_other >= CACHE_LIMIT {
                        cache
                            .order
                            .iter()
                            .find(|old| {
                                old.0 != fingerprint
                                    && cache
                                        .entries
                                        .get(*old)
                                        .is_some_and(|entry| entry.load.get().is_some())
                            })
                            .cloned()
                    } else {
                        None
                    };
                    if remaining_other >= CACHE_LIMIT && evictable.is_none() {
                        AcquireOutcome::WaitCapacity
                    } else {
                        if let Some(old) = evictable {
                            cache.entries.remove(&old);
                            cache.order.retain(|item| item != &old);
                        }
                        // 刷新时按源原子递增代次、登记在途刷新屏障，并摘除该源全部旧条目（覆盖全部 MediaIntent）。
                        let generation = cache.generations.entry(fingerprint.clone()).or_insert(0);
                        *generation = generation.wrapping_add(1);
                        let current_generation = *generation;
                        cache.entries.retain(|old, _| old.0 != fingerprint);
                        cache.order.retain(|old| old.0 != fingerprint);
                        if refresh_guard.is_none() {
                            let entry = cache
                                .active_refreshes
                                .entry(fingerprint.clone())
                                .or_insert_with(|| (0, Arc::new(Notify::new())));
                            entry.0 += 1;
                            refresh_guard = Some(RefreshBarrierGuard {
                                fingerprint: fingerprint.clone(),
                            });
                        }
                        let key = (fingerprint.clone(), current_generation, intent, size);
                        let load = Arc::new(OnceCell::new());
                        cache
                            .entries
                            .insert(key.clone(), Entry { load: load.clone() });
                        cache.order.push_back(key.clone());
                        AcquireOutcome::Ready(key, load, true)
                    }
                } else {
                    // 刷新任务因磁盘校验失败触发单次重建：继续持有既有刷新屏障，以当前最新代次入池重建。
                    let generation = *cache.generations.get(&fingerprint).unwrap_or(&0);
                    let key = (fingerprint.clone(), generation, intent, size);
                    if let Some(entry) = cache.entries.get(&key) {
                        AcquireOutcome::Ready(key, entry.load.clone(), false)
                    } else {
                        if cache.entries.len() >= CACHE_LIMIT {
                            if let Some(old) = cache
                                .order
                                .iter()
                                .find(|old| {
                                    cache
                                        .entries
                                        .get(*old)
                                        .is_some_and(|entry| entry.load.get().is_some())
                                })
                                .cloned()
                            {
                                cache.entries.remove(&old);
                                cache.order.retain(|item| item != &old);
                            }
                        }
                        if cache.entries.len() < CACHE_LIMIT {
                            let load = Arc::new(OnceCell::new());
                            cache
                                .entries
                                .insert(key.clone(), Entry { load: load.clone() });
                            cache.order.push_back(key.clone());
                            AcquireOutcome::Ready(key, load, false)
                        } else {
                            AcquireOutcome::WaitCapacity
                        }
                    }
                }
            }
        };
        let (key, load, run_refresh) = match outcome {
            AcquireOutcome::Ready(key, load, run_refresh) => (key, load, run_refresh),
            AcquireOutcome::WaitCapacity => {
                notified.await;
                continue;
            }
            AcquireOutcome::WaitRefresh(wait) => {
                wait.await;
                continue;
            }
        };
        let source = path.clone();
        let result = load
            .get_or_init(|| async move {
                let _permit = MEDIA_WORK
                    .acquire()
                    .await
                    .map_err(|error| error.to_string())?;
                tauri::async_runtime::spawn_blocking(move || {
                    build_with_size(&source, intent, run_refresh, size)
                })
                .await
                .map_err(|error| error.to_string())?
            })
            .await
            .clone();
        if result.is_err() {
            let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
            if cache
                .entries
                .get(&key)
                .is_some_and(|entry| Arc::ptr_eq(&entry.load, &load))
            {
                cache.entries.remove(&key);
                cache.order.retain(|old| old != &key);
            }
            drop(cache);
            CHANGED.notify_waiters();
            return result;
        }
        if let Ok(resource) = &result {
            if !resource.asset_path.is_empty() {
                #[cfg(test)]
                {
                    if let Some(hook) = TEST_BEFORE_VALIDATE_HOOK
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .as_mut()
                    {
                        hook(&resource.asset_path, intent);
                    }
                }
                let asset_path = resource.asset_path.clone();
                let asset_valid = tauri::async_runtime::spawn_blocking(move || {
                    if intent == MediaIntent::Card {
                        // 卡片静态 PNG 热命中与构建结果均须校验磁盘存在与完整像素流解码，避免坏 PNG 直返 UI。
                        is_valid_cached_card_asset(&asset_path)
                    } else {
                        std::path::Path::new(&asset_path).is_file()
                    }
                })
                .await
                .unwrap_or(false);
                if !asset_valid {
                    #[cfg(test)]
                    {
                        let hook = TEST_AFTER_VALIDATE_FAILED_HOOK
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .clone();
                        if let Some(hook) = hook {
                            hook(&resource.asset_path, intent);
                        }
                    }
                    // 严禁在此处无条件删除磁盘文件：避免双并发热读坏 PNG 时误删另一线程刚重建的新文件，
                    // 也避免 Card(true) 回退共享 Animated 副本时误删其他读者在用文件；
                    // 仅按 Arc::ptr_eq 淘汰当前内存条目，由 card_asset_for_key 在解码锁内原子校验并替换。
                    {
                        let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
                        if cache
                            .entries
                            .get(&key)
                            .is_some_and(|entry| Arc::ptr_eq(&entry.load, &load))
                        {
                            cache.entries.remove(&key);
                            cache.order.retain(|old| old != &key);
                        }
                    }
                    CHANGED.notify_waiters();
                    if !rebuilt_invalid_asset {
                        rebuilt_invalid_asset = true;
                        active_refresh = false;
                        continue;
                    }
                    // 二次重建后磁盘文件仍缺失或损坏，直接返回错误，严禁将无效路径返回给 UI 或盲删磁盘文件。
                    return Err("cached media asset is missing or invalid".to_string());
                }
            }
        }
        CHANGED.notify_waiters();
        return result;
    }
}

pub(crate) fn build(
    path: &str,
    intent: MediaIntent,
    refresh: bool,
) -> Result<MediaResource, String> {
    build_with_size(path, intent, refresh, CardSize::Legacy)
}

fn build_with_size(
    path: &str,
    intent: MediaIntent,
    refresh: bool,
    size: CardSize,
) -> Result<MediaResource, String> {
    let source_bytes = history_store::file_len(path)?;
    if refresh {
        #[cfg(test)]
        {
            // 仅用于单测反向刷新屏障：在换代完成后、清理旧 metadata.json 之前触发同步点。
            let hook = TEST_BEFORE_REFRESH_CLEANUP_HOOK
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
            if let Some(hook) = hook {
                hook(path, intent);
            }
        }
        if let Some(old) = image_preview::metadata_cache_path(path) {
            let _ = std::fs::remove_file(old);
        }
        // 严禁物理删除磁盘上三档常规缩略图 PNG，避免删掉其他读者在用文件；
        // 刷新生成的新静态缩略图按内容 SHA-256 摘要原子发布，旧文件交由后台缓存清理机制回收。
    }
    if source_bytes > image_preview::CARD_PREVIEW_MAX_SOURCE_BYTES {
        return Ok(MediaResource {
            asset_path: String::new(),
            metadata: HistoryImageMetadata {
                width: 0,
                height: 0,
                is_gif: false,
                is_animated_gif: Some(false),
                source_bytes,
                preview_limited: true,
                animation_limited: false,
            },
        });
    }
    let fresh_bytes = if refresh {
        Some(image_preview::read_card_source(path)?)
    } else {
        None
    };
    let metadata = if let Some(bytes) = fresh_bytes.as_ref() {
        image_preview::metadata_from_bytes(path, bytes)?
    } else {
        image_preview::metadata_for_path(path)?
    };
    #[cfg(test)]
    {
        // 仅用于单测屏障交错：在读完元数据后、取解码锁前触发同步点，精准复现跨用途刷新竞态。
        let hook = TEST_AFTER_METADATA_HOOK
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(hook) = hook {
            hook(path, intent);
        }
    }
    if metadata.preview_limited {
        return Ok(MediaResource {
            asset_path: String::new(),
            metadata,
        });
    }
    let original_allowed = (intent == MediaIntent::Preview
        || (intent == MediaIntent::Animated && metadata.has_gif_animation()))
        && !metadata.animation_limited;
    let original = || -> Result<String, String> {
        let publish = |bytes: &[u8]| {
            let actual = image_preview::metadata_from_bytes(path, bytes)?;
            if actual.preview_limited || actual.animation_limited {
                return Err(crate::clipboard_budget::limit_error());
            }
            if intent == MediaIntent::Preview
                && matches!(image::guess_format(bytes), Ok(image::ImageFormat::Png))
            {
                // WebKit can mark a PNG ready even when its pixel stream is corrupt.
                let _guard = image_preview::decode_lock()?;
                image_preview::decode_card_image(bytes)?;
            }
            crate::image_preview_asset_from_bytes(path, bytes)
        };
        if let Some(bytes) = fresh_bytes.as_ref() {
            publish(bytes)
        } else {
            let bytes = image_preview::read_card_source(path)?;
            publish(&bytes)
        }
    };
    let asset_path = if original_allowed {
        original()?
    } else {
        match card_asset(path, fresh_bytes.as_deref(), size) {
            Ok(asset) => asset,
            Err(error)
                if metadata.animation_limited
                    || error.contains(&crate::clipboard_budget::limit_error()) =>
            {
                return Ok(MediaResource {
                    asset_path: String::new(),
                    metadata: HistoryImageMetadata {
                        preview_limited: true,
                        ..metadata
                    },
                });
            }
            Err(_) => original()?,
        }
    };
    Ok(MediaResource {
        asset_path,
        metadata,
    })
}

fn card_asset(path: &str, fresh_bytes: Option<&[u8]>, size: CardSize) -> Result<String, String> {
    let source_key = if let Some(bytes) = fresh_bytes {
        // Content identity covers same-size, same-timestamp replacements.
        format!("fresh-card-{}", hex::encode(Sha256::digest(bytes)))
    } else {
        image_preview::source_cache_key(path).ok_or("image source is missing")?
    };
    card_asset_for_key(path, fresh_bytes, size, &source_key)
}

fn card_asset_for_key(
    path: &str,
    fresh_bytes: Option<&[u8]>,
    size: CardSize,
    source_key: &str,
) -> Result<String, String> {
    let (width, height) = size.dimensions();
    let target = sized_cache_path(source_key, size)?;
    if crate::valid_png_cache_file(&target) {
        return Ok(target.to_string_lossy().into_owned());
    }
    let _guard = image_preview::decode_lock()?;
    if crate::valid_png_cache_file(&target) {
        return Ok(target.to_string_lossy().into_owned());
    }
    let owned_bytes = if fresh_bytes.is_none() {
        Some(image_preview::read_card_source(path)?)
    } else {
        None
    };
    let bytes = fresh_bytes.or(owned_bytes.as_deref()).unwrap();
    let image = image_preview::decode_card_image(bytes)?;
    let mut png = Cursor::new(Vec::new());
    image
        .thumbnail(width, height)
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|error| format!("encode card preview for {path}: {error}"))?;
    crate::publish_image_cache_file(&target, png.get_ref(), crate::valid_png_cache_file)?;
    Ok(target.to_string_lossy().into_owned())
}

fn sized_cache_path(source_key: &str, size: CardSize) -> Result<std::path::PathBuf, String> {
    if size == CardSize::Legacy {
        return image_preview::card_preview_cache_path_for_key(source_key);
    }
    let (width, height) = size.dimensions();
    image_preview::card_preview_cache_path_for_key(&format!("{source_key}:card-{width}x{height}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_preview_rejects_corrupt_pixels_with_valid_dimensions() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let source = root.path().join("broken.png");
        let bytes = hex::decode(concat!(
            "89504e470d0a1a0a0000000d49484452000002090000013d08060000008161f1de000000",
            "10494441544e6f6e2d7a6c6962207061796c6f61644c8d61a00000000049454e44ae4260",
            "82",
        ))
        .unwrap();
        std::fs::write(&source, &bytes).unwrap();
        let path = source.to_str().unwrap();
        assert_eq!(image::image_dimensions(&source).unwrap(), (521, 317));
        assert!(image_preview::decode_card_image(&bytes).is_err());
        assert!(build(path, MediaIntent::Preview, false).is_err());
        assert_eq!(std::fs::read(&source).unwrap(), bytes);
    }

    #[test]
    fn preview_preserves_original_resolution_and_limited_gif_uses_a_static_frame() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let path = root.path().join("wide.png");
        image::RgbaImage::from_pixel(1200, 600, image::Rgba([25, 50, 75, 128]))
            .save(&path)
            .unwrap();
        let preview = build(path.to_str().unwrap(), MediaIntent::Preview, false).unwrap();
        assert_eq!(
            image::image_dimensions(&preview.asset_path).unwrap(),
            (1200, 600)
        );
        assert_eq!(
            std::fs::read(&preview.asset_path).unwrap(),
            std::fs::read(&path).unwrap()
        );

        let gif = root.path().join("large.gif");
        let file = std::fs::File::create(&gif).unwrap();
        let mut encoder = image::codecs::gif::GifEncoder::new(file);
        encoder
            .encode_frame(image::Frame::new(image::RgbaImage::new(2, 2)))
            .unwrap();
        drop(encoder);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&gif)
            .unwrap()
            .set_len(crate::clipboard_budget::ANIMATION_SOURCE_BYTES + 1)
            .unwrap();
        let source_bytes = std::fs::read(&gif).unwrap();
        let preview = build(gif.to_str().unwrap(), MediaIntent::Preview, false).unwrap();
        assert!(preview.metadata.animation_limited);
        assert_eq!(
            image::ImageReader::open(&preview.asset_path)
                .unwrap()
                .with_guessed_format()
                .unwrap()
                .format(),
            Some(image::ImageFormat::Png)
        );
        assert_eq!(std::fs::read(&gif).unwrap(), source_bytes);
    }

    #[test]
    fn capture_tier_matches_the_card_display_density() {
        for (scale, width) in [(1.0, 240), (1.25, 480), (2.0, 480), (3.0, 720)] {
            assert_eq!(card_width_for_scale_factor(scale), width);
        }
    }

    #[test]
    fn captured_image_is_ready_before_loading_and_missing_cache_can_be_rebuilt() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let path = root.path().join("captured.png");
        image::RgbImage::from_pixel(720, 420, image::Rgb([120, 90, 20]))
            .save(&path)
            .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let source = path.to_str().unwrap();
        let captured = prepare_captured_card_at_width(source, Some(&bytes), 480).unwrap();
        assert_eq!(
            image::image_dimensions(&captured.asset_path).unwrap(),
            (480, 280)
        );
        let created = std::fs::metadata(&captured.asset_path)
            .unwrap()
            .modified()
            .unwrap();
        let loaded = build_with_size(source, MediaIntent::Card, false, CardSize::Retina).unwrap();
        assert_eq!(loaded.asset_path, captured.asset_path);
        assert_eq!(
            std::fs::metadata(&loaded.asset_path)
                .unwrap()
                .modified()
                .unwrap(),
            created
        );
        std::fs::remove_file(&captured.asset_path).unwrap();
        let fallback = build_with_size(source, MediaIntent::Card, false, CardSize::Retina).unwrap();
        assert!(crate::valid_png_cache_file(std::path::Path::new(
            &fallback.asset_path
        )));
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn captured_file_thumbnail_survives_source_validation_and_detects_replacements() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let path = root.path().join("drawing.bmp");
        image::RgbImage::from_pixel(16, 16, image::Rgb([255, 0, 0]))
            .save(&path)
            .unwrap();
        let original = std::fs::metadata(&path).unwrap();
        let source = path.to_str().unwrap();
        let captured = prepare_captured_card_at_width(source, None, 240).unwrap();
        let created = std::fs::metadata(&captured.asset_path)
            .unwrap()
            .modified()
            .unwrap();
        let loaded = build_with_size(source, MediaIntent::Card, true, CardSize::Standard).unwrap();
        assert_eq!(loaded.asset_path, captured.asset_path);
        assert_eq!(
            std::fs::metadata(&loaded.asset_path)
                .unwrap()
                .modified()
                .unwrap(),
            created
        );
        image::RgbImage::from_pixel(16, 16, image::Rgb([0, 0, 255]))
            .save(&path)
            .unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), original.len());
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(original.modified().unwrap()))
            .unwrap();
        let refreshed =
            build_with_size(source, MediaIntent::Card, true, CardSize::Standard).unwrap();
        assert_ne!(refreshed.asset_path, captured.asset_path);
        assert_eq!(
            image::open(refreshed.asset_path)
                .unwrap()
                .to_rgb8()
                .get_pixel(0, 0)
                .0,
            [0, 0, 255]
        );
    }

    #[test]
    fn card_size_tiers_preserve_original_metadata_and_full_animation_intent() {
        assert_eq!(CardSize::from_width(240).unwrap().dimensions(), (240, 180));
        assert_eq!(CardSize::from_width(480).unwrap().dimensions(), (480, 360));
        assert_eq!(CardSize::from_width(720).unwrap().dimensions(), (720, 420));
        assert!(CardSize::from_width(10000).is_err());
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let path = root.path().join("source.png");
        image::RgbImage::from_pixel(720, 420, image::Rgb([120, 90, 20]))
            .save(&path)
            .unwrap();
        let compact = build_with_size(
            path.to_str().unwrap(),
            MediaIntent::Card,
            false,
            CardSize::Retina,
        )
        .unwrap();
        let full = build(path.to_str().unwrap(), MediaIntent::Card, false).unwrap();
        assert_eq!(
            (compact.metadata.width, compact.metadata.height),
            (720, 420)
        );
        assert_eq!(
            image::image_dimensions(&compact.asset_path).unwrap(),
            (480, 280)
        );
        assert_eq!(
            image::image_dimensions(&full.asset_path).unwrap(),
            (720, 420)
        );
        assert_ne!(compact.asset_path, full.asset_path);
    }

    #[test]
    fn oversized_source_returns_metadata_without_materializing_an_original_asset() {
        let source = tempfile::NamedTempFile::new().unwrap();
        source.as_file().set_len(33 * 1024 * 1024).unwrap();
        let resource = build(
            source.path().to_str().unwrap(),
            MediaIntent::Animated,
            false,
        )
        .unwrap();
        assert!(resource.metadata.preview_limited);
        assert_eq!(resource.metadata.source_bytes, 33 * 1024 * 1024);
        assert!(resource.asset_path.is_empty());
    }

    #[test]
    fn original_preview_rechecks_bytes_when_cached_dimensions_are_stale() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let source = root.path().join("drawing.svg");
        let svg =
            |width| format!("<svg xmlns='http://www.w3.org/2000/svg' width='{width}' height='1'/>");
        std::fs::write(&source, svg("00001")).unwrap();
        let stamp = std::fs::metadata(&source).unwrap().modified().unwrap();
        let path = source.to_str().unwrap();
        assert_eq!(image_preview::metadata_for_path(path).unwrap().width, 1);
        std::fs::write(&source, svg("20000")).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();
        assert_eq!(image_preview::metadata_for_path(path).unwrap().width, 1);
        let Err(error) = build(path, MediaIntent::Preview, false) else {
            panic!("stale metadata must not bypass the source budget");
        };
        assert!(crate::clipboard_budget::is_limit_error(&error));
    }

    #[test]
    fn explicit_refresh_rekeys_same_size_same_timestamp_replacements() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let source = root.path().join("drawing.bmp");
        image::RgbImage::from_pixel(16, 16, image::Rgb([255, 0, 0]))
            .save(&source)
            .unwrap();
        let original = std::fs::metadata(&source).unwrap();
        let path = source.to_string_lossy().into_owned();
        let red = tauri::async_runtime::block_on(resolve(path.clone(), MediaIntent::Card, false))
            .unwrap();
        image::RgbImage::from_pixel(16, 16, image::Rgb([0, 0, 255]))
            .save(&source)
            .unwrap();
        assert_eq!(std::fs::metadata(&source).unwrap().len(), original.len());
        std::fs::File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(original.modified().unwrap()))
            .unwrap();
        let blue = tauri::async_runtime::block_on(resolve(path, MediaIntent::Card, true)).unwrap();
        assert_ne!(red.asset_path, blue.asset_path);
        assert_eq!(
            image::open(&blue.asset_path)
                .unwrap()
                .to_rgb8()
                .get_pixel(0, 0)
                .0,
            [0, 0, 255]
        );
    }

    fn build_red_blue_two_frame_gif() -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            for rgba in [[255, 0, 0, 255], [0, 0, 255, 255]] {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        4,
                        4,
                        image::Rgba(rgba),
                    )))
                    .unwrap();
            }
        }
        bytes
    }

    #[test]
    fn refresh_across_intents_invalidates_memory_and_preserves_in_use_card_file() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let gif_path = root.path().join("cross-intent.gif");
        std::fs::write(&gif_path, build_red_blue_two_frame_gif()).unwrap();
        let source = gif_path.to_string_lossy().into_owned();

        // 1. 先走 Card(refresh=false) 建立内存缓存与磁盘 PNG。
        let first_card = tauri::async_runtime::block_on(resolve_for_card_width(
            source.clone(),
            MediaIntent::Card,
            false,
            240,
        ))
        .unwrap();
        assert!(std::path::Path::new(&first_card.asset_path).is_file());
        assert!(crate::valid_png_cache_file(std::path::Path::new(
            &first_card.asset_path
        )));

        // 2. 再走 Animated(refresh=true)：必须跨用途失效内存 CACHE，且严禁物理删除在用的 Card PNG。
        let animated = tauri::async_runtime::block_on(resolve_for_card_width(
            source.clone(),
            MediaIntent::Animated,
            true,
            240,
        ))
        .unwrap();
        assert!(std::path::Path::new(&animated.asset_path).is_file());
        assert!(
            std::path::Path::new(&first_card.asset_path).is_file(),
            "Animated(refresh=true) 不得物理删除其他读者在用的静态 Card PNG"
        );

        // 3. 再次走 Card(refresh=false)：返回路径必须真实存在且可完整解码为合法 PNG。
        let second_card = tauri::async_runtime::block_on(resolve_for_card_width(
            source.clone(),
            MediaIntent::Card,
            false,
            240,
        ))
        .unwrap();
        assert!(std::path::Path::new(&second_card.asset_path).is_file());
        assert!(crate::valid_png_cache_file(std::path::Path::new(
            &second_card.asset_path
        )));

        // 4. 若磁盘文件被外部意外移除，内存命中前必须核验存在性并自动淘汰重建。
        std::fs::remove_file(&second_card.asset_path).unwrap();
        assert!(!std::path::Path::new(&second_card.asset_path).is_file());
        let rebuilt = tauri::async_runtime::block_on(resolve_for_card_width(
            source,
            MediaIntent::Card,
            false,
            240,
        ))
        .unwrap();
        assert!(std::path::Path::new(&rebuilt.asset_path).is_file());
        assert!(crate::valid_png_cache_file(std::path::Path::new(
            &rebuilt.asset_path
        )));
    }

    #[test]
    fn corrupt_png_cache_with_valid_header_is_rejected_and_rebuilt() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let source_path = root.path().join("valid-source.png");
        image::RgbaImage::from_pixel(16, 12, image::Rgba([40, 180, 90, 255]))
            .save(&source_path)
            .unwrap();
        let source = source_path.to_str().unwrap();

        // 首次生成正常缓存，定位其缓存路径。
        let initial =
            build_with_size(source, MediaIntent::Card, false, CardSize::Standard).unwrap();
        let cache_file = std::path::PathBuf::from(&initial.asset_path);
        assert!(crate::valid_png_cache_file(&cache_file));

        // 覆写为 IHDR 头完好（image_dimensions 返回 Ok）但 IDAT 像素流损坏的坏 PNG。
        let corrupt_png = hex::decode(concat!(
            "89504e470d0a1a0a0000000d49484452000002090000013d08060000008161f1de000000",
            "10494441544e6f6e2d7a6c6962207061796c6f61644c8d61a00000000049454e44ae4260",
            "82",
        ))
        .unwrap();
        std::fs::write(&cache_file, &corrupt_png).unwrap();
        assert_eq!(image::image_dimensions(&cache_file).unwrap(), (521, 317));
        assert!(
            !crate::valid_png_cache_file(&cache_file),
            "头完好但 IDAT 损坏的缓存 PNG 必须校验失败"
        );

        // 再次读取必须自动淘汰损坏缓存并重建为合法可完整解码的 PNG。
        let repaired =
            build_with_size(source, MediaIntent::Card, false, CardSize::Standard).unwrap();
        assert_eq!(repaired.asset_path, initial.asset_path);
        assert!(crate::valid_png_cache_file(std::path::Path::new(
            &repaired.asset_path
        )));
        let pixel = image::open(&repaired.asset_path)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert_eq!(pixel, [40, 180, 90, 255]);
    }

    #[test]
    fn isolated_red_blue_animated_gif_and_png_control_preserve_preview_and_clipboard_writeback() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let gif_bytes = build_red_blue_two_frame_gif();

        // 隔离双帧红/蓝不透明 GIF：分别作为无后缀 Image 历史文件与单 .gif File 文件。
        let image_record_path = root.path().join("abcdef0123456789");
        let gif_file_path = root.path().join("sample-red-blue.gif");
        let png_control_path = root.path().join("control-red.png");
        std::fs::write(&image_record_path, &gif_bytes).unwrap();
        std::fs::write(&gif_file_path, &gif_bytes).unwrap();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
            .save(&png_control_path)
            .unwrap();

        for (label, path, expect_animated_gif) in [
            ("extensionless-image-gif", &image_record_path, true),
            ("single-file-gif", &gif_file_path, true),
            ("png-control", &png_control_path, false),
        ] {
            let resource = tauri::async_runtime::block_on(resolve_for_card_width(
                path.to_string_lossy().into_owned(),
                MediaIntent::Card,
                false,
                240,
            ))
            .unwrap();
            assert!(!resource.asset_path.is_empty(), "{label} 不得返回空白资产");
            assert_eq!(
                resource.metadata.has_gif_animation(),
                expect_animated_gif,
                "{label} 动图判定应准确"
            );
            assert!(
                crate::valid_png_cache_file(std::path::Path::new(&resource.asset_path)),
                "{label} 产出必须是完整可解码 PNG"
            );
            let decoded = image::open(&resource.asset_path).unwrap().to_rgba8();
            assert_eq!((resource.metadata.width, resource.metadata.height), (4, 4));
            assert!(decoded.width() > 0 && decoded.height() > 0);
            let bad = decoded.enumerate_pixels().find(|(_, _, p)| {
                !(p.0[0] >= 240 && p.0[1] <= 15 && p.0[2] <= 15 && p.0[3] >= 250)
            });
            assert!(
                bad.is_none(),
                "{label} 首帧不透明红色像素覆盖应正常（size={}x{}, bad={:?}）",
                decoded.width(),
                decoded.height(),
                bad
            );
        }

        // 验证 PR #564 的 Windows 剪贴板写回路由 100% 隔离且行为未变。
        #[cfg(target_os = "windows")]
        {
            let mut normal_gif_written = false;
            let written = crate::copy_image_to_clipboard_fast_with(
                image_record_path.to_str().unwrap(),
                crate::ImageWriteIntent::CopyOnly,
                false,
                |_path, bytes| {
                    normal_gif_written = bytes == gif_bytes.as_slice();
                    Ok(crate::WrittenClipboard {
                        sequence: 1,
                        owner: 0,
                        marker: [1; 16],
                    })
                },
                |_static_payload| panic!("常规目标动图写回不得误入静图分支"),
            )
            .unwrap();
            assert!(normal_gif_written);
            assert_eq!(written.sequence, 1);

            let mut static_hdrop_is_none = false;
            let mut static_png_valid = false;
            let mut static_dib_non_empty = false;
            let excel_written = crate::copy_image_to_clipboard_fast_with(
                image_record_path.to_str().unwrap(),
                crate::ImageWriteIntent::ForceStaticImage,
                true,
                |_path, _bytes| panic!("静态首帧/Excel 目标写回不得走 AnimatedGifFileOnly"),
                |static_payload| {
                    static_hdrop_is_none = static_payload.prepared_hdrop_file.is_none();
                    static_dib_non_empty = !static_payload.dib.is_empty();
                    static_png_valid = static_payload.png_bytes.as_deref().is_some_and(|png| {
                        image::guess_format(png).ok() == Some(image::ImageFormat::Png)
                    });
                    Ok(crate::WrittenClipboard {
                        sequence: 2,
                        owner: 0,
                        marker: [2; 16],
                    })
                },
            )
            .unwrap();
            assert!(static_hdrop_is_none, "首帧静态写回必须禁用 CF_HDROP");
            assert!(static_dib_non_empty, "首帧静态写回必须提供有效 DIB");
            assert!(static_png_valid, "首帧静态写回必须提供合法首帧 PNG");
            assert_eq!(excel_written.sequence, 2);
        }
    }

    #[test]
    fn refresh_generation_isolates_inflight_cross_intent_requests() {
        use std::sync::Barrier;
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let gif_path = root.path().join("generation-race.gif");
        std::fs::write(&gif_path, build_red_blue_two_frame_gif()).unwrap();
        let source = gif_path.to_string_lossy().into_owned();

        // 预置同键但宽度为 1 的陈旧 metadata.json，验证在途 Card(false) 与刷新竞态下绝不污染新代次。
        let meta_cache = image_preview::metadata_cache_path(&source).unwrap();
        std::fs::create_dir_all(meta_cache.parent().unwrap()).unwrap();
        std::fs::write(
            &meta_cache,
            r#"{"width":1,"height":1,"isGif":true,"isAnimatedGif":true,"sourceBytes":85,"previewLimited":false,"animationLimited":false}"#,
        )
        .unwrap();

        let entered_hook = Arc::new(Barrier::new(2));
        let release_hook = Arc::new(Barrier::new(2));
        let entered_for_hook = entered_hook.clone();
        let release_for_hook = release_hook.clone();
        let expected_source = source.clone();
        *TEST_AFTER_METADATA_HOOK.lock().unwrap() =
            Some(Box::new(move |hook_path, hook_intent| {
                if hook_path == expected_source && hook_intent == MediaIntent::Card {
                    entered_for_hook.wait();
                    release_for_hook.wait();
                }
            }));

        struct ClearTestHooks;
        impl Drop for ClearTestHooks {
            fn drop(&mut self) {
                *TEST_AFTER_METADATA_HOOK
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
        let _cleanup = ClearTestHooks;

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            // 1. 启动在途 Card(false, 240)，读完旧宽 1 元数据后在屏障处挂起。
            let inflight_source = source.clone();
            let inflight_card = tokio::spawn(async move {
                resolve_for_card_width(inflight_source, MediaIntent::Card, false, 240).await
            });
            tokio::task::spawn_blocking(move || entered_hook.wait())
                .await
                .unwrap();

            // 2. 在途 Card 尚未完成期间，并发完成 Animated(true) 刷新（换代并重算真实 4x4 元数据）。
            let refreshed_animated =
                resolve_for_card_width(source.clone(), MediaIntent::Animated, true, 240)
                    .await
                    .unwrap();
            assert_eq!(
                (
                    refreshed_animated.metadata.width,
                    refreshed_animated.metadata.height
                ),
                (4, 4)
            );

            // 3. 放行旧在途 Card，待其结束。
            tokio::task::spawn_blocking(move || release_hook.wait())
                .await
                .unwrap();
            let _ = inflight_card.await.unwrap().unwrap();

            // 4. 随后发起 Card / Animated / Preview(false) 均须命中新代次真实 4x4 结果，绝不复用旧宽 1。
            let fresh_card = resolve_for_card_width(source.clone(), MediaIntent::Card, false, 240)
                .await
                .unwrap();
            assert_eq!(
                (fresh_card.metadata.width, fresh_card.metadata.height),
                (4, 4)
            );
            assert!(is_valid_cached_card_asset(&fresh_card.asset_path));

            let fresh_animated =
                resolve_for_card_width(source.clone(), MediaIntent::Animated, false, 240)
                    .await
                    .unwrap();
            assert_eq!(
                (
                    fresh_animated.metadata.width,
                    fresh_animated.metadata.height
                ),
                (4, 4)
            );

            let fresh_preview =
                resolve_for_card_width(source.clone(), MediaIntent::Preview, false, 240)
                    .await
                    .unwrap();
            assert_eq!(
                (fresh_preview.metadata.width, fresh_preview.metadata.height),
                (4, 4)
            );

            // 再次用 Preview(true) 刷新，验证跨全部意图换代一致性。
            let refreshed_preview =
                resolve_for_card_width(source.clone(), MediaIntent::Preview, true, 240)
                    .await
                    .unwrap();
            assert_eq!(
                (
                    refreshed_preview.metadata.width,
                    refreshed_preview.metadata.height
                ),
                (4, 4)
            );
            let card_after_preview_refresh =
                resolve_for_card_width(source, MediaIntent::Card, false, 240)
                    .await
                    .unwrap();
            assert_eq!(
                (
                    card_after_preview_refresh.metadata.width,
                    card_after_preview_refresh.metadata.height
                ),
                (4, 4)
            );
            assert!(is_valid_cached_card_asset(
                &card_after_preview_refresh.asset_path
            ));
        });
    }

    #[test]
    fn hot_cache_hit_validates_png_integrity_and_rebuilds_via_resolve() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let source_path = root.path().join("hot-corrupt-source.png");
        image::RgbaImage::from_pixel(16, 12, image::Rgba([20, 120, 220, 255]))
            .save(&source_path)
            .unwrap();
        let source = source_path.to_string_lossy().into_owned();

        // 1. 通过真实 resolve_for_card_width 建立内存热缓存与合法 PNG。
        let initial = tauri::async_runtime::block_on(resolve_for_card_width(
            source.clone(),
            MediaIntent::Card,
            false,
            240,
        ))
        .unwrap();
        assert!(is_valid_cached_card_asset(&initial.asset_path));

        // 2. 原位将热缓存指向的 PNG 破坏为 IHDR 完好但 IDAT 损坏的坏 PNG。
        let corrupt_png = hex::decode(concat!(
            "89504e470d0a1a0a0000000d49484452000002090000013d08060000008161f1de000000",
            "10494441544e6f6e2d7a6c6962207061796c6f61644c8d61a00000000049454e44ae4260",
            "82",
        ))
        .unwrap();
        std::fs::write(&initial.asset_path, &corrupt_png).unwrap();
        assert_eq!(
            image::image_dimensions(&initial.asset_path).unwrap(),
            (521, 317)
        );
        assert!(!crate::valid_png_cache_file(std::path::Path::new(
            &initial.asset_path
        )));

        // 3. 再次以相同参数走 resolve_for_card_width(false)：必须拦截热缓存坏图并单次重建合法 PNG。
        let repaired = tauri::async_runtime::block_on(resolve_for_card_width(
            source,
            MediaIntent::Card,
            false,
            240,
        ))
        .unwrap();
        assert!(is_valid_cached_card_asset(&repaired.asset_path));
        let pixel = image::open(&repaired.asset_path)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert!(pixel[0] <= 30 && pixel[1] >= 110 && pixel[2] >= 210 && pixel[3] >= 250);
    }

    #[test]
    fn resolve_returns_err_when_rebuilt_card_asset_remains_missing_or_corrupt() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let source_path = root.path().join("persistent-missing-cache.png");
        image::RgbaImage::from_pixel(16, 12, image::Rgba([200, 60, 40, 255]))
            .save(&source_path)
            .unwrap();
        let source = source_path.to_string_lossy().into_owned();

        // 模拟每次构建完成后缓存文件均立即丢失，断言二次重建后仍无效必须返回 Err 而绝不返回悬空路径。
        let attempts = Arc::new(AtomicU32::new(0));
        let attempts_in_hook = attempts.clone();
        *TEST_BEFORE_VALIDATE_HOOK.lock().unwrap() =
            Some(Box::new(move |asset_path, hook_intent| {
                if hook_intent == MediaIntent::Card {
                    attempts_in_hook.fetch_add(1, Ordering::SeqCst);
                    let _ = std::fs::remove_file(asset_path);
                }
            }));

        struct ClearValidateHook;
        impl Drop for ClearValidateHook {
            fn drop(&mut self) {
                *TEST_BEFORE_VALIDATE_HOOK
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
        let _cleanup = ClearValidateHook;

        let result = tauri::async_runtime::block_on(resolve_for_card_width(
            source,
            MediaIntent::Card,
            false,
            240,
        ));
        assert!(result.is_err(), "二次重建后仍缺失/损坏必须返回 Err");
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            2,
            "应恰好尝试初次校验+单次重建校验共 2 次"
        );
    }

    #[test]
    fn refresh_barrier_blocks_concurrent_card_until_stale_metadata_is_cleaned() {
        use std::sync::Barrier;
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let gif_path = root.path().join("reverse-refresh-race.gif");
        std::fs::write(&gif_path, build_red_blue_two_frame_gif()).unwrap();
        let source = gif_path.to_string_lossy().into_owned();

        // 预置旧宽 1 元数据，验证 Animated(true) 换代后、删旧 metadata.json 前的反向窗口不会放行 Card(false) 缓存宽 1。
        let meta_cache = image_preview::metadata_cache_path(&source).unwrap();
        std::fs::create_dir_all(meta_cache.parent().unwrap()).unwrap();
        std::fs::write(
            &meta_cache,
            r#"{"width":1,"height":1,"isGif":true,"isAnimatedGif":true,"sourceBytes":85,"previewLimited":false,"animationLimited":false}"#,
        )
        .unwrap();

        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let entered_hook = entered.clone();
        let release_hook = release.clone();
        let expected_source = source.clone();
        *TEST_BEFORE_REFRESH_CLEANUP_HOOK.lock().unwrap() =
            Some(Box::new(move |hook_path, hook_intent| {
                if hook_path == expected_source && hook_intent == MediaIntent::Animated {
                    entered_hook.wait();
                    release_hook.wait();
                }
            }));

        struct ClearRefreshCleanupHook;
        impl Drop for ClearRefreshCleanupHook {
            fn drop(&mut self) {
                *TEST_BEFORE_REFRESH_CLEANUP_HOOK
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
        let _cleanup = ClearRefreshCleanupHook;

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            // 1. 启动 Animated(true)，停在已换代但尚未删除旧 metadata.json 的屏障处。
            let anim_source = source.clone();
            let anim_task = tokio::spawn(async move {
                resolve_for_card_width(anim_source, MediaIntent::Animated, true, 240).await
            });
            tokio::task::spawn_blocking(move || entered.wait())
                .await
                .unwrap();

            // 2. 并发启动同源 Card(false, 240)，应被同源刷新屏障挂起等待，不得提前读入宽 1。
            let card_source = source.clone();
            let card_task = tokio::spawn(async move {
                resolve_for_card_width(card_source, MediaIntent::Card, false, 240).await
            });
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            assert!(
                !card_task.is_finished(),
                "在途刷新尚未清理旧元数据前，同源非刷新请求必须等待刷新屏障"
            );

            // 3. 放行 Animated(true) 完成真实 4x4 刷新，并发 Card 与随后再次 Card 均须得到宽 4。
            tokio::task::spawn_blocking(move || release.wait())
                .await
                .unwrap();
            let anim_res = anim_task.await.unwrap().unwrap();
            assert_eq!((anim_res.metadata.width, anim_res.metadata.height), (4, 4));

            let concurrent_card = card_task.await.unwrap().unwrap();
            assert_eq!(
                (
                    concurrent_card.metadata.width,
                    concurrent_card.metadata.height
                ),
                (4, 4)
            );
            assert!(is_valid_cached_card_asset(&concurrent_card.asset_path));

            let second_card = resolve_for_card_width(source, MediaIntent::Card, false, 240)
                .await
                .unwrap();
            assert_eq!(
                (second_card.metadata.width, second_card.metadata.height),
                (4, 4)
            );
            assert!(is_valid_cached_card_asset(&second_card.asset_path));
        });
    }

    #[test]
    fn concurrent_hot_corrupt_card_reads_do_not_delete_rebuilt_png() {
        use std::sync::Barrier;
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let source_path = root.path().join("concurrent-hot-corrupt.png");
        image::RgbaImage::from_pixel(16, 12, image::Rgba([30, 180, 90, 255]))
            .save(&source_path)
            .unwrap();
        let source = source_path.to_string_lossy().into_owned();

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            // 1. 建立热缓存后将磁盘 PNG 原位破坏为头完好但 IDAT 坏的文件。
            let initial = resolve_for_card_width(source.clone(), MediaIntent::Card, false, 240)
                .await
                .unwrap();
            assert!(is_valid_cached_card_asset(&initial.asset_path));
            let corrupt_png = hex::decode(concat!(
                "89504e470d0a1a0a0000000d49484452000002090000013d08060000008161f1de000000",
                "10494441544e6f6e2d7a6c6962207061796c6f61644c8d61a00000000049454e44ae4260",
                "82",
            ))
            .unwrap();
            std::fs::write(&initial.asset_path, &corrupt_png).unwrap();

            // 2. 让 A、B 两个热读同时命中旧坏图；前两个失败校验中的第二个（B）在校验失败后挂起，
            //    等第一个（A）完成重建并拿到有效新 PNG 后再放行 B，验证 B 绝不误删 A 的新 PNG。
            let both_saw_corrupt = Arc::new(Barrier::new(2));
            let b_parked = Arc::new(Barrier::new(2));
            let release_b = Arc::new(Barrier::new(2));
            let fail_count = Arc::new(AtomicU32::new(0));
            let both_for_hook = both_saw_corrupt.clone();
            let b_parked_for_hook = b_parked.clone();
            let release_b_for_hook = release_b.clone();
            let fail_count_for_hook = fail_count.clone();
            let target_asset = initial.asset_path.clone();

            *TEST_AFTER_VALIDATE_FAILED_HOOK.lock().unwrap() =
                Some(Arc::new(move |asset_path, hook_intent| {
                    if hook_intent == MediaIntent::Card && asset_path == target_asset {
                        let idx = fail_count_for_hook.fetch_add(1, Ordering::SeqCst);
                        if idx < 2 {
                            both_for_hook.wait();
                            if idx == 1 {
                                b_parked_for_hook.wait();
                                release_b_for_hook.wait();
                            }
                        }
                    }
                }));

            struct ClearFailedHook;
            impl Drop for ClearFailedHook {
                fn drop(&mut self) {
                    *TEST_AFTER_VALIDATE_FAILED_HOOK
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                }
            }
            let _cleanup = ClearFailedHook;

            let s1 = source.clone();
            let s2 = source.clone();
            let mut task1 = tokio::spawn(async move {
                resolve_for_card_width(s1, MediaIntent::Card, false, 240).await
            });
            let mut task2 = tokio::spawn(async move {
                resolve_for_card_width(s2, MediaIntent::Card, false, 240).await
            });

            // 等其中一个（B）停在校验失败后的挂起点，另一个（A）已自由重建。
            tokio::task::spawn_blocking(move || b_parked.wait())
                .await
                .unwrap();

            // 等待自由重建线程完成并验证其产出合法有效。
            let (first_res, pending_task) = tokio::select! {
                r1 = &mut task1 => (r1.unwrap().unwrap(), task2),
                r2 = &mut task2 => (r2.unwrap().unwrap(), task1),
            };
            assert!(is_valid_cached_card_asset(&first_res.asset_path));

            // 放行被挂起线程（B），断言它不会误删 A 刚落盘的新 PNG 且自身也能返回有效 PNG。
            tokio::task::spawn_blocking(move || release_b.wait())
                .await
                .unwrap();
            let second_res = pending_task.await.unwrap().unwrap();
            assert!(
                is_valid_cached_card_asset(&first_res.asset_path),
                "放行并发热读 B 后，A 已返回的新 PNG 必须完整存在于磁盘且有效"
            );
            assert!(
                is_valid_cached_card_asset(&second_res.asset_path),
                "并发热读 B 也必须返回有效 PNG"
            );
        });
    }

    #[test]
    fn failed_card_refresh_fallback_does_not_delete_shared_animated_copy() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let gif_bytes = build_red_blue_two_frame_gif();
        let gif_path = root.path().join("shared-animated-guard.gif");
        std::fs::write(&gif_path, &gif_bytes).unwrap();
        let source = gif_path.to_string_lossy().into_owned();

        // 1. 先解析 Animated 留下合法 GIF 共享副本。
        let animated = tauri::async_runtime::block_on(resolve_for_card_width(
            source.clone(),
            MediaIntent::Animated,
            false,
            240,
        ))
        .unwrap();
        let animated_copy = std::path::PathBuf::from(&animated.asset_path);
        assert!(animated_copy.is_file());
        let original_copy_bytes = std::fs::read(&animated_copy).unwrap();

        // 2. 在 fresh-card 目标位置预建同名目录，迫使 Card(true) 发布缩略图失败并回退返回共享 Animated 副本。
        let fresh_key = format!("fresh-card-{}", hex::encode(Sha256::digest(&gif_bytes)));
        let blocked_target = sized_cache_path(&fresh_key, CardSize::Standard).unwrap();
        std::fs::create_dir_all(&blocked_target).unwrap();

        // 3. 发起 Card(true, 240)：校验发现回退路径非 PNG 时绝不可盲删该共享 Animated 副本！
        let card_result = tauri::async_runtime::block_on(resolve_for_card_width(
            source,
            MediaIntent::Card,
            true,
            240,
        ));
        assert!(
            animated_copy.is_file(),
            "Card 校验失败时绝不可删除其他 Animated 读者共享的 GIF 副本"
        );
        assert_eq!(
            std::fs::read(&animated_copy).unwrap(),
            original_copy_bytes,
            "共享 Animated 副本内容必须保持毫发无损"
        );
        // 若回退且二次重试同样无法落盘有效 PNG，也不会误删共享副本；即使二次重试走常规键成功生成合法 PNG，共享副本依然完好。
        if let Ok(card) = card_result {
            assert!(is_valid_cached_card_asset(&card.asset_path));
            assert_ne!(card.asset_path, animated.asset_path);
        }
    }
}
