use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc, LazyLock, Mutex,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, OnceCell, Semaphore};

use crate::image_preview;
use image_preview::{GifDegradeReason, GifPreviewTier, HistoryImageMetadata};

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
    /// 同快照静态卡片海报路径（供 WebView `animated` 复核换源/降级时直接同步更新底图，绝不二次回查旧热缓存）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) card_asset_path: Option<String>,
    /// 当前资源绑定的不可变源内容 SHA-256 摘要（仅进程内校验使用，不对外序列化）。
    #[serde(skip)]
    pub(crate) content_digest: Option<String>,
}

impl MediaResource {
    fn new(
        asset_path: String,
        metadata: HistoryImageMetadata,
        content_digest: Option<String>,
    ) -> Self {
        Self {
            asset_path,
            metadata,
            card_asset_path: None,
            content_digest,
        }
    }
}

/// 内部区分卡片缩略图构建错误类型，严格隔离超限/损坏降级与可恢复 I/O 重试。
enum CardAssetError {
    Limit,
    Decode,
    Io(String),
}

struct Entry {
    load: SharedLoad,
}

/// 内存缓存键：`(源指纹, 刷新代次, 用途, 尺寸档位)`；
/// `MediaIntent::Animated` 非刷新路径不走旧内存槽短路，始终以单次不可变字节快照复核真值。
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
/// 串行化共享 `metadata.json` 的清理与代次门控落盘；
/// 锁序严格保持单向 `METADATA_PUBLISH_LOCK -> CACHE`，绝不跨 `.await` 且不与 `IMAGE_DECODE_LOCK` 嵌套。
static METADATA_PUBLISH_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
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

#[cfg(test)]
type TestAfterSnapshotHook = Box<dyn FnOnce(&str, MediaIntent) + Send>;
#[cfg(test)]
static TEST_AFTER_SNAPSHOT_HOOK: LazyLock<Mutex<Option<TestAfterSnapshotHook>>> =
    LazyLock::new(|| Mutex::new(None));

#[cfg(test)]
type TestReconcileAfterSnapshotHook = Box<dyn FnOnce(&str) + Send>;
#[cfg(test)]
static TEST_RECONCILE_AFTER_SNAPSHOT_HOOK: LazyLock<Mutex<Option<TestReconcileAfterSnapshotHook>>> =
    LazyLock::new(|| Mutex::new(None));

fn digest_card_key(digest: &str) -> String {
    format!("digest-card-{digest}")
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn current_generation_for_fingerprint(fingerprint: &str) -> u64 {
    let cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    *cache.generations.get(fingerprint).unwrap_or(&0)
}

/// 供 `image_preview` 等所有外部写盘入口统一取票：在读盘前锁定 `(fingerprint, generation)`。
/// 若同一源当前存在在途刷新（`active_refreshes`），直接返回 `None` 拒绝发放写票，
/// 杜绝冷读在刷新在途期间窃取刷新代次并于刷新释放后反写旧数据。
pub(crate) fn acquire_metadata_ticket(path: &str) -> Option<(String, u64)> {
    let fingerprint = image_preview::source_cache_key(path)?;
    let cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    if cache.active_refreshes.contains_key(&fingerprint) {
        return None;
    }
    let generation = *cache.generations.get(&fingerprint).unwrap_or(&0);
    Some((fingerprint, generation))
}

/// 原子递增源代次并摘除该源全部旧内存条目，确保后续跨用途/跨尺寸请求均重新绑定新内容。
fn invalidate_source_and_bump_generation(fingerprint: &str) -> u64 {
    let new_generation = {
        let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
        let generation = cache
            .generations
            .entry(fingerprint.to_string())
            .or_insert(0);
        *generation = generation.wrapping_add(1);
        let current = *generation;
        cache.entries.retain(|old, _| old.0 != fingerprint);
        cache.order.retain(|old| old.0 != fingerprint);
        current
    };
    CHANGED.notify_waiters();
    new_generation
}

/// CAS 原子换代并登记 `RefreshBarrierGuard`：
/// 仅当磁盘当前指纹仍等于 `expected_fingerprint`、当前代次等于 `expected_generation` 且同源无在途刷新时成功，
/// 防止迟到旧快照事后自增代次覆写已更新的坏图/新图状态。
fn try_cas_start_refresh(
    path: &str,
    expected_fingerprint: &str,
    expected_generation: u64,
) -> Option<(u64, RefreshBarrierGuard)> {
    if image_preview::source_cache_key(path).as_deref() != Some(expected_fingerprint) {
        return None;
    }
    let guard_and_gen = {
        let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
        let current_generation = *cache.generations.get(expected_fingerprint).unwrap_or(&0);
        if current_generation != expected_generation
            || cache.active_refreshes.contains_key(expected_fingerprint)
        {
            return None;
        }
        let next_generation = current_generation.wrapping_add(1);
        cache
            .generations
            .insert(expected_fingerprint.to_string(), next_generation);
        cache.entries.retain(|old, _| old.0 != expected_fingerprint);
        cache.order.retain(|old| old.0 != expected_fingerprint);
        cache.active_refreshes.insert(
            expected_fingerprint.to_string(),
            (1, Arc::new(Notify::new())),
        );
        (
            next_generation,
            RefreshBarrierGuard {
                fingerprint: expected_fingerprint.to_string(),
            },
        )
    };
    CHANGED.notify_waiters();
    Some(guard_and_gen)
}

/// 在代次与固定启动指纹门控下删除旧 `metadata.json`：
/// 严格按 `expected_fingerprint` 定位目标，且复核当前文件指纹未切换为新指纹（如 mtime 变化），绝不误删 F1。
fn clear_metadata_cache_if_current(
    path: &str,
    expected_fingerprint: &str,
    expected_generation: u64,
) {
    if path.is_empty() || expected_fingerprint.is_empty() {
        return;
    }
    let _publish_guard = METADATA_PUBLISH_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let is_current = {
        let cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
        *cache.generations.get(expected_fingerprint).unwrap_or(&0) == expected_generation
    };
    if !is_current {
        return;
    }
    if image_preview::source_cache_key(path).as_deref() != Some(expected_fingerprint) {
        return;
    }
    let target = image_preview::metadata_cache_path_for_fingerprint(expected_fingerprint);
    let _ = std::fs::remove_file(target);
}

/// 代次与启动指纹双门控元数据落盘：
/// 1. 校验 `expected_generation` 仍为当前最新代次且非刷新写入未遭遇同源在途刷新；
/// 2. 在 `METADATA_PUBLISH_LOCK` 锁内复核磁盘现行指纹仍等于 `expected_fingerprint`（若 mtime/len 已变直接放弃）；
/// 3. 直接按 `expected_fingerprint` 定位精确 `metadata.json` 目标并真原子替换，绝不覆写 F1 或新代次摘要。
pub(crate) fn publish_metadata_if_current(
    path: &str,
    expected_fingerprint: &str,
    expected_generation: u64,
    is_refresh: bool,
    metadata: HistoryImageMetadata,
    content_digest: Option<String>,
) -> bool {
    if path.is_empty() || expected_fingerprint.is_empty() {
        return false;
    }
    let _publish_guard = METADATA_PUBLISH_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let allowed = {
        let cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
        let current_generation = *cache.generations.get(expected_fingerprint).unwrap_or(&0);
        let blocked_by_refresh =
            !is_refresh && cache.active_refreshes.contains_key(expected_fingerprint);
        current_generation == expected_generation && !blocked_by_refresh
    };
    if !allowed {
        return false;
    }
    if image_preview::source_cache_key(path).as_deref() != Some(expected_fingerprint) {
        return false;
    }
    let target = image_preview::metadata_cache_path_for_fingerprint(expected_fingerprint);
    image_preview::write_metadata_cache_atomic(&target, metadata, content_digest).is_ok()
}

fn source_file_len_or_missing(path: &str) -> Result<Option<u64>, String> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(Some(meta.len())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.to_string()),
    }
}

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
    prepare_captured_card_with_gif_inspection(path, captured_bytes, None)
}

/// 采集期预热静态卡片缩略图，并复用采集阶段已完成的一次性 `GifInspection` 避免重复扫描。
pub(crate) fn prepare_captured_card_with_gif_inspection(
    path: &str,
    captured_bytes: Option<&[u8]>,
    precomputed_gif: Option<Result<crate::gif_inspect::GifInspection, String>>,
) -> Result<MediaResource, String> {
    prepare_captured_card_at_width(
        path,
        captured_bytes,
        CAPTURE_CARD_WIDTH.load(Ordering::Relaxed),
        precomputed_gif,
    )
}

/// 供 WinUI 粘贴队列视图使用的安全静态 PNG 缩略图路径构建函数；
/// 受限、损坏或无法构建时返回空串，严禁返回原图或原始 GIF 路径。
#[cfg(all(target_os = "windows", feature = "winui"))]
pub(crate) fn card_thumbnail_path_for_queue(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    match build_with_size(path, MediaIntent::Card, false, CardSize::Standard) {
        Ok(resource)
            if !resource.asset_path.is_empty()
                && !resource.metadata.preview_limited
                && is_valid_cached_card_asset(&resource.asset_path) =>
        {
            resource.asset_path
        }
        _ => String::new(),
    }
}

fn degrade_card_metadata(
    metadata: HistoryImageMetadata,
    reason: GifDegradeReason,
) -> HistoryImageMetadata {
    let final_reason = if metadata.degrade_reason != GifDegradeReason::None
        && reason == GifDegradeReason::DecodedMemoryTooLarge
    {
        metadata.degrade_reason
    } else {
        reason
    };
    metadata.with_tier(GifPreviewTier::MetadataPlaceholderOnly, final_reason)
}

fn prepare_captured_card_at_width(
    path: &str,
    captured_bytes: Option<&[u8]>,
    width: u32,
    precomputed_gif: Option<Result<crate::gif_inspect::GifInspection, String>>,
) -> Result<MediaResource, String> {
    let size = CardSize::from_width(width)?;
    let Some(bytes) = captured_bytes else {
        return build_with_size(path, MediaIntent::Card, true, size);
    };
    // 在计算前先向统一门控取票；若存在在途刷新导致取票为 None，则仅返回计算结果、绝不写盘。
    let ticket = acquire_metadata_ticket(path);
    let digest = sha256_hex(bytes);
    let metadata =
        image_preview::compute_metadata_from_bytes_with_gif_inspection(bytes, precomputed_gif)?;
    if let Some((fingerprint, expected_generation)) = ticket {
        publish_metadata_if_current(
            path,
            &fingerprint,
            expected_generation,
            false,
            metadata,
            Some(digest.clone()),
        );
    }
    if metadata.preview_tier == GifPreviewTier::MetadataPlaceholderOnly || metadata.preview_limited
    {
        return Ok(MediaResource::new(String::new(), metadata, Some(digest)));
    }
    // 采集预热与前台 Card 加载共享同一份内容 SHA-256 缩略图键，避免重复解码且彻底绑定内容真值。
    let key = digest_card_key(&digest);
    match card_asset_for_key(path, Some(bytes), size, &key) {
        Ok(asset_path) => Ok(MediaResource::new(asset_path, metadata, Some(digest))),
        Err(CardAssetError::Limit) => Ok(MediaResource::new(
            String::new(),
            degrade_card_metadata(metadata, GifDegradeReason::DecodedMemoryTooLarge),
            Some(digest),
        )),
        Err(CardAssetError::Decode) => Ok(MediaResource::new(
            String::new(),
            degrade_card_metadata(metadata, GifDegradeReason::DecodeFailed),
            Some(digest),
        )),
        Err(CardAssetError::Io(err)) => Err(err),
    }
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
    // 源文件缺失时统一返回 Level 2 SourceMissing 元数据占位，避免上层误判为可重试错误。
    if source_file_len_or_missing(&path)?.is_none() {
        return Ok(MediaResource::new(
            String::new(),
            HistoryImageMetadata::source_missing(&path),
            None,
        ));
    }
    let fingerprint = image_preview::source_cache_key(&path)
        .ok_or_else(|| "image source is missing".to_string())?;
    let mut active_refresh = refresh;
    let mut rebuilt_invalid_asset = false;
    // 持有同源刷新 RAII 屏障，确保成功、失败、取消或 panic 时均必然释放并唤醒等待中的非刷新请求。
    let mut refresh_guard: Option<RefreshBarrierGuard> = None;
    enum AcquireOutcome {
        Ready(Option<CacheKey>, SharedLoad, bool, u64),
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
                } else if intent == MediaIntent::Animated {
                    // 红线 04：Animated 非刷新路径不复用旧内存槽，始终基于单次不可变字节快照复核源真值，
                    // 并锁定当前源代次用于元数据落盘门控，彻底根除双读 TOCTOU 与旧代次迟到覆盖。
                    let generation = *cache.generations.get(&fingerprint).unwrap_or(&0);
                    AcquireOutcome::Ready(None, Arc::new(OnceCell::new()), false, generation)
                } else {
                    let generation = *cache.generations.get(&fingerprint).unwrap_or(&0);
                    let key = (fingerprint.clone(), generation, intent, size);
                    if let Some(entry) = cache.entries.get(&key) {
                        AcquireOutcome::Ready(Some(key), entry.load.clone(), false, generation)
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
                            AcquireOutcome::Ready(Some(key), load, false, generation)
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
                        if intent == MediaIntent::Animated {
                            AcquireOutcome::Ready(
                                None,
                                Arc::new(OnceCell::new()),
                                true,
                                current_generation,
                            )
                        } else {
                            let key = (fingerprint.clone(), current_generation, intent, size);
                            let load = Arc::new(OnceCell::new());
                            cache
                                .entries
                                .insert(key.clone(), Entry { load: load.clone() });
                            cache.order.push_back(key.clone());
                            AcquireOutcome::Ready(Some(key), load, true, current_generation)
                        }
                    }
                } else {
                    // 刷新任务因磁盘校验失败触发单次重建：继续持有既有刷新屏障，以当前最新代次入池重建。
                    let generation = *cache.generations.get(&fingerprint).unwrap_or(&0);
                    if intent == MediaIntent::Animated {
                        AcquireOutcome::Ready(None, Arc::new(OnceCell::new()), false, generation)
                    } else {
                        let key = (fingerprint.clone(), generation, intent, size);
                        if let Some(entry) = cache.entries.get(&key) {
                            AcquireOutcome::Ready(Some(key), entry.load.clone(), false, generation)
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
                                AcquireOutcome::Ready(Some(key), load, false, generation)
                            } else {
                                AcquireOutcome::WaitCapacity
                            }
                        }
                    }
                }
            }
        };
        let (key, load, run_refresh, expected_generation) = match outcome {
            AcquireOutcome::Ready(key, load, run_refresh, expected_generation) => {
                (key, load, run_refresh, expected_generation)
            }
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
        let source_fingerprint = fingerprint.clone();
        let holds_refresh_barrier = run_refresh || refresh_guard.is_some();
        let result = load
            .get_or_init(|| async move {
                let _permit = MEDIA_WORK
                    .acquire()
                    .await
                    .map_err(|error| error.to_string())?;
                tauri::async_runtime::spawn_blocking(move || {
                    build_with_size_for_generation(
                        &source,
                        intent,
                        run_refresh,
                        size,
                        &source_fingerprint,
                        expected_generation,
                        holds_refresh_barrier,
                    )
                })
                .await
                .map_err(|error| error.to_string())?
            })
            .await
            .clone();
        if result.is_err() {
            if let Some(cache_key) = &key {
                let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
                if cache
                    .entries
                    .get(cache_key)
                    .is_some_and(|entry| Arc::ptr_eq(&entry.load, &load))
                {
                    cache.entries.remove(cache_key);
                    cache.order.retain(|old| old != cache_key);
                }
            }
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
                    // 也避免共享副本被误删；仅按 Arc::ptr_eq 淘汰当前内存条目，由解码锁内原子校验并替换。
                    if let Some(cache_key) = &key {
                        let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
                        if cache
                            .entries
                            .get(cache_key)
                            .is_some_and(|entry| Arc::ptr_eq(&entry.load, &load))
                        {
                            cache.entries.remove(cache_key);
                            cache.order.retain(|old| old != cache_key);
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

enum ReconcileStepOutcome {
    Done((MediaResource, String)),
    Retry,
}

/// 供 WebView `resolve_history_media(intent: "animated")` 使用的同快照动图复核与热缓存收敛入口：
/// - 始终单次读取源字节快照复核真实摘要与分档；
/// - 若源已被同长同 mtime 原位替换（如红 L0 A → 绿可播 L0 B 或绿 201 帧 L1 B 或 L2），
///   CAS 淘汰旧 `Card` 内存热缓存并落盘新静态海报与元数据，回包同步携带 `card_asset_path`，
///   确保失焦后直接还原新静态海报、L1 降级后停止重查且后续 `Card(refresh=false)` 绝不回流旧红 A。
pub(crate) async fn resolve_animated_for_card_width(
    path: String,
    refresh: bool,
    width: u32,
) -> Result<MediaResource, String> {
    let _ = CardSize::from_width(width)?;
    if source_file_len_or_missing(&path)?.is_none() {
        return Ok(MediaResource {
            asset_path: String::new(),
            metadata: HistoryImageMetadata::source_missing(&path),
            card_asset_path: Some(String::new()),
            content_digest: None,
        });
    }
    let initial_card =
        resolve_for_card_width(path.clone(), MediaIntent::Card, refresh, width).await?;
    let (final_card, animation_path) =
        reconcile_display_card_inner(path, initial_card, width, true).await;
    let card_asset = if final_card.metadata.preview_tier == GifPreviewTier::MetadataPlaceholderOnly
        || final_card.metadata.preview_limited
    {
        String::new()
    } else {
        final_card.asset_path
    };
    Ok(MediaResource {
        asset_path: animation_path,
        metadata: final_card.metadata,
        card_asset_path: Some(card_asset),
        content_digest: final_card.content_digest,
    })
}

/// 供 AppKit `display_card`、WinUI `cardAnimated` 及跨平台测试使用的动图二次复核与静态海报一致性收敛入口：
/// - 读快照前先等完同源 `active_refreshes` 屏障并锁定 `(start_fingerprint, start_generation)`；
/// - 仅读一次不可变源字节快照，若摘要变更或档位降级，在 `CACHE` 锁内执行 CAS 校验并持 `RefreshBarrierGuard`
///   直至新元数据与新静态海报全部落盘；CAS 失败绝不事后自增代次覆盖更新状态，而是按最新磁盘重试一次；
/// - 读源或海报构建遇瞬态 I/O 报错时，绝不返回旧红图、绝不向磁盘固化 `DecodeFailed` L2，以便恢复后自愈。
pub(crate) async fn reconcile_display_card_with_animation(
    path: String,
    card: MediaResource,
    width: u32,
) -> (MediaResource, String) {
    reconcile_display_card_inner(path, card, width, false).await
}

async fn reconcile_display_card_inner(
    path: String,
    card: MediaResource,
    width: u32,
    force_reconcile: bool,
) -> (MediaResource, String) {
    if !force_reconcile && !card.metadata.allows_gif_autoplay() {
        return (card, String::new());
    }
    let Ok(size) = CardSize::from_width(width) else {
        return (
            MediaResource::new(String::new(), card.metadata, None),
            String::new(),
        );
    };

    for attempt in 0..2 {
        // 1. 读快照前等待同源在途刷新完成，并锁定启动指纹与代次。
        let (start_fingerprint, start_generation) = loop {
            let Some(fp) = image_preview::source_cache_key(&path) else {
                return (
                    MediaResource::new(
                        String::new(),
                        HistoryImageMetadata::source_missing(&path),
                        None,
                    ),
                    String::new(),
                );
            };
            let wait_or_gen = {
                let cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
                if let Some((_, notify)) = cache.active_refreshes.get(&fp) {
                    let mut wait = Box::pin(Arc::clone(notify).notified_owned());
                    wait.as_mut().enable();
                    Ok(wait)
                } else {
                    Err(*cache.generations.get(&fp).unwrap_or(&0))
                }
            };
            match wait_or_gen {
                Ok(wait) => wait.await,
                Err(generation) => break (fp, generation),
            }
        };

        let Ok(_permit) = MEDIA_WORK.acquire().await else {
            return (
                MediaResource::new(String::new(), card.metadata, None),
                String::new(),
            );
        };
        let path_clone = path.clone();
        let card_clone = card.clone();
        let outcome = tauri::async_runtime::spawn_blocking(move || {
            reconcile_display_card_blocking(
                &path_clone,
                card_clone,
                size,
                &start_fingerprint,
                start_generation,
            )
        })
        .await;
        match outcome {
            Ok(ReconcileStepOutcome::Done(result)) => return result,
            Ok(ReconcileStepOutcome::Retry) if attempt == 0 => continue,
            _ => {
                // 二次 CAS 仍竞争或工作线程异常：保守返回空资产，绝不返回旧图也不固化假失败。
                return (
                    MediaResource::new(String::new(), card.metadata, None),
                    String::new(),
                );
            }
        }
    }

    (
        MediaResource::new(String::new(), card.metadata, None),
        String::new(),
    )
}

fn reconcile_display_card_blocking(
    path: &str,
    card: MediaResource,
    size: CardSize,
    start_fingerprint: &str,
    start_generation: u64,
) -> ReconcileStepOutcome {
    let transient_empty = |metadata: HistoryImageMetadata, digest: Option<String>| {
        ReconcileStepOutcome::Done((
            MediaResource::new(String::new(), metadata, digest),
            String::new(),
        ))
    };

    let source_len = match source_file_len_or_missing(path) {
        Ok(Some(len)) => len,
        Ok(None) => {
            let _ = invalidate_source_and_bump_generation(start_fingerprint);
            return ReconcileStepOutcome::Done((
                MediaResource::new(
                    String::new(),
                    HistoryImageMetadata::source_missing(path),
                    None,
                ),
                String::new(),
            ));
        }
        // 红线 01/04：瞬态 I/O 读错绝不返回旧红图，也绝不向磁盘固化 DecodeFailed。
        Err(_) => return transient_empty(card.metadata, None),
    };

    if source_len > image_preview::CARD_PREVIEW_MAX_SOURCE_BYTES {
        return match image_preview::oversized_metadata_for_path(path, source_len) {
            Ok(oversized) => {
                let Some((new_gen, _refresh_guard)) =
                    try_cas_start_refresh(path, start_fingerprint, start_generation)
                else {
                    return ReconcileStepOutcome::Retry;
                };
                publish_metadata_if_current(
                    path,
                    start_fingerprint,
                    new_gen,
                    true,
                    oversized,
                    None,
                );
                ReconcileStepOutcome::Done((
                    MediaResource::new(String::new(), oversized, None),
                    String::new(),
                ))
            }
            Err(_) => transient_empty(card.metadata, None),
        };
    }

    let Ok(bytes) = image_preview::read_card_source(path) else {
        return transient_empty(card.metadata, None);
    };
    let digest = sha256_hex(&bytes);
    let computed = image_preview::compute_metadata_from_bytes_with_gif_inspection(&bytes, None);

    #[cfg(test)]
    {
        let hook = TEST_RECONCILE_AFTER_SNAPSHOT_HOOK
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(hook) = hook {
            hook(path);
        }
    }

    let Ok(actual) = computed else {
        let Some((new_gen, _refresh_guard)) =
            try_cas_start_refresh(path, start_fingerprint, start_generation)
        else {
            return ReconcileStepOutcome::Retry;
        };
        let degraded = degrade_card_metadata(card.metadata, GifDegradeReason::DecodeFailed);
        publish_metadata_if_current(
            path,
            start_fingerprint,
            new_gen,
            true,
            degraded,
            Some(digest.clone()),
        );
        return ReconcileStepOutcome::Done((
            MediaResource::new(String::new(), degraded, Some(digest)),
            String::new(),
        ));
    };

    let same_content = card.content_digest.as_deref() == Some(digest.as_str());
    let same_tier = actual.preview_tier == card.metadata.preview_tier;
    let is_placeholder =
        actual.preview_tier == GifPreviewTier::MetadataPlaceholderOnly || actual.preview_limited;
    let has_valid_poster = is_placeholder || is_valid_cached_card_asset(&card.asset_path);
    if same_content && same_tier && has_valid_poster {
        // 核验期间未发生换代或指纹切换才放行旧热卡；否则按最新磁盘重试。
        if current_generation_for_fingerprint(start_fingerprint) != start_generation
            || image_preview::source_cache_key(path).as_deref() != Some(start_fingerprint)
        {
            return ReconcileStepOutcome::Retry;
        }
        let animation_path = if actual.allows_gif_autoplay() {
            crate::image_preview_asset_from_bytes(path, &bytes).unwrap_or_default()
        } else {
            String::new()
        };
        return ReconcileStepOutcome::Done((card, animation_path));
    }

    // 源摘要变化或档位降级：执行 CAS 校验并在成功时持 RefreshBarrierGuard 直至新元数据与新海报发布完成。
    let Some((new_gen, _refresh_guard)) =
        try_cas_start_refresh(path, start_fingerprint, start_generation)
    else {
        return ReconcileStepOutcome::Retry;
    };

    if is_placeholder {
        publish_metadata_if_current(
            path,
            start_fingerprint,
            new_gen,
            true,
            actual,
            Some(digest.clone()),
        );
        return ReconcileStepOutcome::Done((
            MediaResource::new(String::new(), actual, Some(digest)),
            String::new(),
        ));
    }

    // L1 / StaticImage / 新摘要 L0：基于同一份不可变字节快照重建静态海报 PNG；
    // 确定性超限/损坏降 L2 落盘；瞬态 I/O 报错严禁固化 DecodeFailed L2，仅清理旧元数据并返回空资产。
    let key = digest_card_key(&digest);
    match card_asset_for_key(path, Some(&bytes), size, &key) {
        Ok(asset_path) => {
            publish_metadata_if_current(
                path,
                start_fingerprint,
                new_gen,
                true,
                actual,
                Some(digest.clone()),
            );
            let animation_path = if actual.allows_gif_autoplay() {
                crate::image_preview_asset_from_bytes(path, &bytes).unwrap_or_default()
            } else {
                String::new()
            };
            ReconcileStepOutcome::Done((
                MediaResource::new(asset_path, actual, Some(digest)),
                animation_path,
            ))
        }
        Err(CardAssetError::Limit) => {
            let degraded = degrade_card_metadata(actual, GifDegradeReason::DecodedMemoryTooLarge);
            publish_metadata_if_current(
                path,
                start_fingerprint,
                new_gen,
                true,
                degraded,
                Some(digest.clone()),
            );
            ReconcileStepOutcome::Done((
                MediaResource::new(String::new(), degraded, Some(digest)),
                String::new(),
            ))
        }
        Err(CardAssetError::Decode) => {
            let degraded = degrade_card_metadata(actual, GifDegradeReason::DecodeFailed);
            publish_metadata_if_current(
                path,
                start_fingerprint,
                new_gen,
                true,
                degraded,
                Some(digest.clone()),
            );
            ReconcileStepOutcome::Done((
                MediaResource::new(String::new(), degraded, Some(digest)),
                String::new(),
            ))
        }
        Err(CardAssetError::Io(_)) => {
            // 瞬态 I/O 报错：清理过时的旧红 A 缓存，严禁固化 DecodeFailed L2，且绝不沿用旧红图路径。
            clear_metadata_cache_if_current(path, start_fingerprint, new_gen);
            transient_empty(actual, Some(digest))
        }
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
    let fingerprint = image_preview::source_cache_key(path).unwrap_or_default();
    let expected_generation = if refresh && !fingerprint.is_empty() {
        invalidate_source_and_bump_generation(&fingerprint)
    } else if !fingerprint.is_empty() {
        current_generation_for_fingerprint(&fingerprint)
    } else {
        0
    };
    build_with_size_for_generation(
        path,
        intent,
        refresh,
        size,
        &fingerprint,
        expected_generation,
        refresh,
    )
}

fn build_with_size_for_generation(
    path: &str,
    intent: MediaIntent,
    refresh: bool,
    size: CardSize,
    fingerprint: &str,
    expected_generation: u64,
    is_refresh: bool,
) -> Result<MediaResource, String> {
    let Some(source_bytes) = source_file_len_or_missing(path)? else {
        return Ok(MediaResource::new(
            String::new(),
            HistoryImageMetadata::source_missing(path),
            None,
        ));
    };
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
        clear_metadata_cache_if_current(path, fingerprint, expected_generation);
        // 严禁物理删除磁盘上已有缩略图 PNG，避免删掉其他读者在用文件；
        // 刷新生成的新静态缩略图按内容 SHA-256 摘要原子发布，旧文件交由后台缓存清理机制回收。
    }
    if source_bytes > image_preview::CARD_PREVIEW_MAX_SOURCE_BYTES {
        // 超 32 MiB 仅对 GIF 走 13 字节 O(1) 轻读头保留格式与逻辑宽高，零像素解码；
        // 若打开/读头遇 I/O 报错直接向上返回 Err，绝不落盘伪造元数据。
        return Ok(MediaResource::new(
            String::new(),
            image_preview::oversized_metadata_for_path(path, source_bytes)?,
            None,
        ));
    }

    match intent {
        MediaIntent::Animated => {
            // 红线 02/04：Animated 绝不信任旧 L2/旧缓存跳过重读，始终仅读一次不可变字节快照，
            // 并基于同一份字节快照依次完成 SHA-256、分类分级、代次门控落盘与受控副本发布，根除双读 TOCTOU。
            let bytes = image_preview::read_card_source(path)?;
            let digest = sha256_hex(&bytes);
            #[cfg(test)]
            {
                let hook = TEST_AFTER_SNAPSHOT_HOOK
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .take();
                if let Some(hook) = hook {
                    hook(path, intent);
                }
            }
            let actual =
                image_preview::compute_metadata_from_bytes_with_gif_inspection(&bytes, None)?;
            publish_metadata_if_current(
                path,
                fingerprint,
                expected_generation,
                is_refresh,
                actual,
                Some(digest.clone()),
            );
            #[cfg(test)]
            {
                let hook = TEST_AFTER_METADATA_HOOK
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .take();
                if let Some(hook) = hook {
                    hook(path, intent);
                }
            }
            if !actual.allows_gif_autoplay() {
                return Ok(MediaResource::new(String::new(), actual, Some(digest)));
            }
            let asset_path = crate::image_preview_asset_from_bytes(path, &bytes)?;
            Ok(MediaResource::new(asset_path, actual, Some(digest)))
        }
        MediaIntent::Card => {
            // 非刷新且命中有效 schema v2 缓存：若已绑定 content_digest 且目标尺寸 PNG 有效则直接热命中；
            // 否则统一读取唯一一次不可变字节快照，以同一份字节与最新 SHA-256 完成分级与 PNG 合成。
            if !refresh {
                if let Some((cached_meta, cached_digest)) =
                    image_preview::read_validated_metadata_and_digest(path, source_bytes)
                {
                    #[cfg(test)]
                    {
                        let hook = TEST_AFTER_METADATA_HOOK
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .take();
                        if let Some(hook) = hook {
                            hook(path, intent);
                        }
                    }
                    if cached_meta.preview_tier == GifPreviewTier::MetadataPlaceholderOnly
                        || cached_meta.preview_limited
                    {
                        return Ok(MediaResource::new(
                            String::new(),
                            cached_meta,
                            cached_digest,
                        ));
                    }
                    if let Some(digest) = cached_digest {
                        let key = digest_card_key(&digest);
                        if let Ok(target) = sized_cache_path(&key, size) {
                            if crate::valid_png_cache_file(&target) {
                                return Ok(MediaResource::new(
                                    target.to_string_lossy().into_owned(),
                                    cached_meta,
                                    Some(digest),
                                ));
                            }
                        }
                        // 目标尺寸 PNG 尚未生成或损坏：单次读取不可变快照并按真实内容摘要落盘。
                        let bytes = image_preview::read_card_source(path)?;
                        let actual_digest = sha256_hex(&bytes);
                        let key = digest_card_key(&actual_digest);
                        let metadata = if actual_digest == digest {
                            cached_meta
                        } else {
                            let recomputed =
                                image_preview::compute_metadata_from_bytes_with_gif_inspection(
                                    &bytes, None,
                                )?;
                            publish_metadata_if_current(
                                path,
                                fingerprint,
                                expected_generation,
                                is_refresh,
                                recomputed,
                                Some(actual_digest.clone()),
                            );
                            recomputed
                        };
                        if metadata.preview_tier == GifPreviewTier::MetadataPlaceholderOnly
                            || metadata.preview_limited
                        {
                            return Ok(MediaResource::new(
                                String::new(),
                                metadata,
                                Some(actual_digest),
                            ));
                        }
                        return finalize_card_from_snapshot(
                            path,
                            &bytes,
                            size,
                            &key,
                            metadata,
                            Some(actual_digest),
                        );
                    }
                    // 兼容无 contentDigest 的 v2 缓存记录：单次读取快照生成摘要 PNG，保留既有缓存元数据语义。
                    let bytes = image_preview::read_card_source(path)?;
                    let actual_digest = sha256_hex(&bytes);
                    let key = digest_card_key(&actual_digest);
                    return finalize_card_from_snapshot(
                        path,
                        &bytes,
                        size,
                        &key,
                        cached_meta,
                        Some(actual_digest),
                    );
                }
            }

            let bytes = image_preview::read_card_source(path)?;
            let digest = sha256_hex(&bytes);
            let metadata =
                image_preview::compute_metadata_from_bytes_with_gif_inspection(&bytes, None)?;
            publish_metadata_if_current(
                path,
                fingerprint,
                expected_generation,
                is_refresh,
                metadata,
                Some(digest.clone()),
            );
            #[cfg(test)]
            {
                let hook = TEST_AFTER_METADATA_HOOK
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .take();
                if let Some(hook) = hook {
                    hook(path, intent);
                }
            }
            if metadata.preview_tier == GifPreviewTier::MetadataPlaceholderOnly
                || metadata.preview_limited
            {
                return Ok(MediaResource::new(String::new(), metadata, Some(digest)));
            }
            let key = digest_card_key(&digest);
            finalize_card_from_snapshot(path, &bytes, size, &key, metadata, Some(digest))
        }
        MediaIntent::Preview => {
            if !refresh {
                if let Some((cached_meta, cached_digest)) =
                    image_preview::read_validated_metadata_and_digest(path, source_bytes)
                {
                    if cached_meta.preview_tier == GifPreviewTier::MetadataPlaceholderOnly
                        || cached_meta.preview_limited
                    {
                        return Ok(MediaResource::new(
                            String::new(),
                            cached_meta,
                            cached_digest,
                        ));
                    }
                }
            }
            let bytes = image_preview::read_card_source(path)?;
            let digest = sha256_hex(&bytes);
            let actual =
                image_preview::compute_metadata_from_bytes_with_gif_inspection(&bytes, None)?;
            publish_metadata_if_current(
                path,
                fingerprint,
                expected_generation,
                is_refresh,
                actual,
                Some(digest.clone()),
            );
            if actual.preview_tier == GifPreviewTier::MetadataPlaceholderOnly
                || actual.preview_limited
            {
                return Err(crate::clipboard_budget::limit_error());
            }
            // 阅读器对超 10 MiB GIF（含单帧超大 GIF）或 StaticPosterOnly 独立保护为静态 PNG，
            // 不污染卡片侧单帧 GIF 的 StaticImage 分档。
            if actual.preview_tier == GifPreviewTier::StaticPosterOnly
                || actual.animation_limited
                || (actual.is_gif
                    && actual.source_bytes > image_preview::ANIMATED_PREVIEW_MAX_SOURCE_BYTES)
            {
                let key = digest_card_key(&digest);
                return finalize_card_from_snapshot(path, &bytes, size, &key, actual, Some(digest));
            }
            if matches!(image::guess_format(&bytes), Ok(image::ImageFormat::Png)) {
                // WebKit can mark a PNG ready even when its pixel stream is corrupt.
                let _guard = image_preview::decode_lock()?;
                image_preview::decode_card_image(&bytes)?;
            }
            let asset_path = crate::image_preview_asset_from_bytes(path, &bytes)?;
            Ok(MediaResource::new(asset_path, actual, Some(digest)))
        }
    }
}

fn finalize_card_from_snapshot(
    path: &str,
    bytes: &[u8],
    size: CardSize,
    source_key: &str,
    metadata: HistoryImageMetadata,
    content_digest: Option<String>,
) -> Result<MediaResource, String> {
    match card_asset_for_key(path, Some(bytes), size, source_key) {
        Ok(asset_path) => Ok(MediaResource::new(asset_path, metadata, content_digest)),
        Err(CardAssetError::Limit) => Ok(MediaResource::new(
            String::new(),
            degrade_card_metadata(metadata, GifDegradeReason::DecodedMemoryTooLarge),
            content_digest,
        )),
        Err(CardAssetError::Decode) => Ok(MediaResource::new(
            String::new(),
            degrade_card_metadata(metadata, GifDegradeReason::DecodeFailed),
            content_digest,
        )),
        // 彻底删除 Card 失败隐式回退 original() 的路径：可恢复 I/O 错误直接向上返回 Err 供 UI 重试。
        Err(CardAssetError::Io(err)) => Err(err),
    }
}

fn card_asset_for_key(
    path: &str,
    fresh_bytes: Option<&[u8]>,
    size: CardSize,
    source_key: &str,
) -> Result<String, CardAssetError> {
    let (width, height) = size.dimensions();
    let target = sized_cache_path(source_key, size).map_err(CardAssetError::Io)?;
    if crate::valid_png_cache_file(&target) {
        return Ok(target.to_string_lossy().into_owned());
    }
    let _guard = image_preview::decode_lock().map_err(CardAssetError::Io)?;
    if crate::valid_png_cache_file(&target) {
        return Ok(target.to_string_lossy().into_owned());
    }
    let owned_bytes = if fresh_bytes.is_none() {
        Some(image_preview::read_card_source(path).map_err(|err| {
            if crate::clipboard_budget::is_limit_error(&err) {
                CardAssetError::Limit
            } else {
                CardAssetError::Io(err)
            }
        })?)
    } else {
        None
    };
    let bytes = fresh_bytes.or(owned_bytes.as_deref()).unwrap();
    // 裁决 ①：所有合法 GIF 统一调用逻辑画布第 0 帧合成，再缩放编码 PNG；
    // 严禁前 8 帧搜索，严禁读写剪贴板写回命名空间 image_clipboard_cache/*.gif-frame0.*。
    let image = if crate::gif_inspect::is_gif_header(bytes) {
        let rgba = crate::gif_inspect::decode_gif_first_frame_rgba(
            bytes,
            crate::clipboard_budget::ImageOperation::Automatic,
        )
        .map_err(|err| {
            if crate::clipboard_budget::is_limit_error(&err) {
                CardAssetError::Limit
            } else {
                CardAssetError::Decode
            }
        })?;
        image::DynamicImage::ImageRgba8(rgba)
    } else {
        image_preview::decode_card_image(bytes).map_err(|err| {
            if crate::clipboard_budget::is_limit_error(&err) {
                CardAssetError::Limit
            } else {
                CardAssetError::Decode
            }
        })?
    };
    let mut png = Cursor::new(Vec::new());
    image
        .thumbnail(width, height)
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|_| CardAssetError::Decode)?;
    crate::publish_image_cache_file(&target, png.get_ref(), crate::valid_png_cache_file)
        .map_err(CardAssetError::Io)?;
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
pub(crate) fn card_cache_path_for_bytes(
    bytes: &[u8],
    width: u32,
) -> Result<std::path::PathBuf, String> {
    let key = digest_card_key(&sha256_hex(bytes));
    sized_cache_path(&key, CardSize::from_width(width)?)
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
        encoder
            .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                2,
                2,
                image::Rgba([0, 0, 255, 255]),
            )))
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
        let captured = prepare_captured_card_at_width(source, Some(&bytes), 480, None).unwrap();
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
        let captured = prepare_captured_card_at_width(source, None, 240, None).unwrap();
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

        // 预置同键但宽度为 1 的陈旧 v8 metadata.json，验证在途 Card(false) 与刷新竞态下绝不污染新代次。
        let meta_cache = image_preview::metadata_cache_path(&source).unwrap();
        std::fs::create_dir_all(meta_cache.parent().unwrap()).unwrap();
        let gif_len = std::fs::metadata(&gif_path).unwrap().len();
        std::fs::write(
            &meta_cache,
            format!(
                r#"{{"schemaVersion":2,"width":1,"height":1,"isGif":true,"isAnimatedGif":true,"frameCount":2,"allFramesVerified":true,"previewTier":"autoPlayOnFocus","degradeReason":"none","sourceBytes":{gif_len},"previewLimited":false,"animationLimited":false}}"#
            ),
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
        let gif_len = std::fs::metadata(&gif_path).unwrap().len();
        std::fs::write(
            &meta_cache,
            format!(
                r#"{{"schemaVersion":2,"width":1,"height":1,"isGif":true,"isAnimatedGif":true,"frameCount":2,"allFramesVerified":true,"previewTier":"autoPlayOnFocus","degradeReason":"none","sourceBytes":{gif_len},"previewLimited":false,"animationLimited":false}}"#
            ),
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

        // 2. 在 digest-card 目标位置预建同名目录，迫使 Card(true) 发布缩略图失败。
        let fresh_key = digest_card_key(&sha256_hex(&gif_bytes));
        let blocked_target = sized_cache_path(&fresh_key, CardSize::Standard).unwrap();
        std::fs::create_dir_all(&blocked_target).unwrap();

        // 3. 发起 Card(true, 240)：Card 失败已彻底删除回退 original()，直接返回 Err 且绝不误删共享 Animated 副本！
        let card_result = tauri::async_runtime::block_on(resolve_for_card_width(
            source,
            MediaIntent::Card,
            true,
            240,
        ));
        assert!(
            card_result.is_err(),
            "Card 写入缓存失败时必须返回 Err，绝不可隐式回退返回原始 GIF"
        );
        assert!(
            animated_copy.is_file(),
            "Card 失败时绝不可删除其他 Animated 读者共享的 GIF 副本"
        );
        assert_eq!(
            std::fs::read(&animated_copy).unwrap(),
            original_copy_bytes,
            "共享 Animated 副本内容必须保持毫发无损"
        );
    }

    /// 构造 2x2 逻辑画布、第 0 帧为 1x1 偏移至 (1, 1) 的红色子帧（背景透明）双帧 GIF。
    fn build_offset_subframe_animated_gif() -> Vec<u8> {
        let mut gif = b"GIF89a".to_vec();
        // 逻辑画布 2x2，2 色全局色表：索引 0 透明背景，索引 1 红色。
        gif.extend([2, 0, 2, 0, 0x80, 0, 0, 0, 0, 0, 255, 0, 0]);
        // 第 0 帧：透明索引 0，1x1 偏移至 (1, 1) 索引 1（红）。
        gif.extend([0x21, 0xf9, 4, 0x01, 10, 0, 0, 0]);
        gif.extend([0x2c, 1, 0, 1, 0, 1, 0, 1, 0, 0, 2, 2, 0x4c, 0x01, 0]);
        // 第 1 帧：1x1 偏移至 (0, 0) 索引 1（红）。
        gif.extend([0x21, 0xf9, 4, 0x01, 10, 0, 0, 0]);
        gif.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x4c, 0x01, 0]);
        gif.push(0x3b);
        gif
    }

    fn build_canvas_gif(width: u16, height: u16, frames: usize) -> Vec<u8> {
        let mut gif = b"GIF89a".to_vec();
        gif.extend(width.to_le_bytes());
        gif.extend(height.to_le_bytes());
        gif.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
        for _ in 0..frames {
            gif.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0]);
        }
        gif.push(0x3b);
        gif
    }

    #[test]
    fn card_preview_composites_gif_logical_canvas_first_frame_and_isolates_clipboard_cache() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        let gif_path = root.path().join("offset-first-frame.gif");
        std::fs::write(&gif_path, build_offset_subframe_animated_gif()).unwrap();
        let card = build_with_size(
            gif_path.to_str().unwrap(),
            MediaIntent::Card,
            false,
            CardSize::Standard,
        )
        .unwrap();
        assert_eq!(card.metadata.preview_tier, GifPreviewTier::AutoPlayOnFocus);
        assert!(card.metadata.has_gif_animation());
        assert!(!card.asset_path.is_empty());
        assert!(!card.asset_path.contains(".gif-frame0."));
        assert!(
            !root.path().join("image_clipboard_cache").exists(),
            "预览层严禁触碰 image_clipboard_cache 写回命名空间"
        );
        let decoded = image::open(&card.asset_path).unwrap().to_rgba8();
        // 逻辑画布 2x2 经 CardSize::Standard(240x180) thumbnail 缩放后保持 1:1 比例（180x180），
        // 且仅右下象限为偏移子帧不透明红色，其余三象限严格保持逻辑画布透明背景。
        let (w, h) = decoded.dimensions();
        assert_eq!(w, h, "逻辑画布正方形宽高比必须完整保留");
        assert!(w >= 2);
        assert_eq!(decoded.get_pixel(0, 0).0[3], 0);
        assert_eq!(decoded.get_pixel(w - 1, 0).0[3], 0);
        assert_eq!(decoded.get_pixel(0, h - 1).0[3], 0);
        let br = decoded.get_pixel(w - 1, h - 1).0;
        assert!(br[0] >= 240 && br[1] <= 15 && br[2] <= 15 && br[3] >= 250);
    }

    #[test]
    fn card_intent_never_falls_back_to_original_for_corrupt_images() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        // IHDR 完好但 IDAT 像素流损坏的 PNG：Card 不得隐式回退 original()，必须降级为 Level 2 MetadataPlaceholderOnly + DecodeFailed。
        let broken_png = root.path().join("corrupt-idat.png");
        let bytes = hex::decode(concat!(
            "89504e470d0a1a0a0000000d49484452000002090000013d08060000008161f1de000000",
            "10494441544e6f6e2d7a6c6962207061796c6f61644c8d61a00000000049454e44ae4260",
            "82",
        ))
        .unwrap();
        std::fs::write(&broken_png, &bytes).unwrap();
        let res = build_with_size(
            broken_png.to_str().unwrap(),
            MediaIntent::Card,
            false,
            CardSize::Standard,
        )
        .unwrap();
        assert!(
            res.asset_path.is_empty(),
            "损坏 PNG 的 Card 预览绝不可回退原件"
        );
        assert_eq!(
            res.metadata.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert_eq!(res.metadata.degrade_reason, GifDegradeReason::DecodeFailed);
        assert!(res.metadata.preview_limited);
    }

    #[test]
    fn animated_intent_rejects_single_frame_level1_level2_and_returns_controlled_copy_only() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        // Level 0 合法真多帧动图：允许下发受控副本，绝不直交原盘路径。
        let ok_path = root.path().join("ok-level0.gif");
        std::fs::write(&ok_path, build_red_blue_two_frame_gif()).unwrap();
        let ok_str = ok_path.to_string_lossy().into_owned();
        let ok_anim = build(&ok_str, MediaIntent::Animated, false).unwrap();
        assert_eq!(
            ok_anim.metadata.preview_tier,
            GifPreviewTier::AutoPlayOnFocus
        );
        assert!(!ok_anim.asset_path.is_empty());
        assert_ne!(
            ok_anim.asset_path, ok_str,
            "Animated 必须交付受控预览副本，绝不直交原盘文件"
        );
        assert!(std::path::Path::new(&ok_anim.asset_path).is_file());

        // 单帧 GIF：拒绝下发 Animated。
        let single_path = root.path().join("single.gif");
        std::fs::write(&single_path, build_canvas_gif(4, 4, 1)).unwrap();
        let single_anim =
            build(single_path.to_str().unwrap(), MediaIntent::Animated, false).unwrap();
        assert!(single_anim.asset_path.is_empty());
        assert_eq!(
            single_anim.metadata.preview_tier,
            GifPreviewTier::StaticImage
        );

        // Level 1（201 帧）：拒绝下发 Animated。
        let level1_frames = root.path().join("level1-201.gif");
        std::fs::write(&level1_frames, build_canvas_gif(4, 4, 201)).unwrap();
        let level1_anim = build(
            level1_frames.to_str().unwrap(),
            MediaIntent::Animated,
            false,
        )
        .unwrap();
        assert!(level1_anim.asset_path.is_empty());
        assert_eq!(
            level1_anim.metadata.preview_tier,
            GifPreviewTier::StaticPosterOnly
        );
        assert_eq!(
            level1_anim.metadata.degrade_reason,
            GifDegradeReason::TooManyFrames
        );

        // Level 1（超 1080p 2500x1000x2）：拒绝下发 Animated。
        let level1_res = root.path().join("level1-2500x1000.gif");
        std::fs::write(&level1_res, build_canvas_gif(2500, 1000, 2)).unwrap();
        let level1_res_anim =
            build(level1_res.to_str().unwrap(), MediaIntent::Animated, false).unwrap();
        assert!(level1_res_anim.asset_path.is_empty());
        assert_eq!(
            level1_res_anim.metadata.preview_tier,
            GifPreviewTier::StaticPosterOnly
        );
        assert_eq!(
            level1_res_anim.metadata.degrade_reason,
            GifDegradeReason::ResolutionTooLarge
        );

        // Level 2（32 MiB + 1 B 本地 GIF）：13 字节轻读头保留尺寸与 is_gif，拒绝下发 Animated。
        let level2_huge = root.path().join("level2-huge.gif");
        {
            let mut file = std::fs::File::create(&level2_huge).unwrap();
            let mut header = b"GIF89a".to_vec();
            header.extend(1280u16.to_le_bytes());
            header.extend(720u16.to_le_bytes());
            header.extend([0x80, 0, 0]);
            std::io::Write::write_all(&mut file, &header).unwrap();
            file.set_len(image_preview::CARD_PREVIEW_MAX_SOURCE_BYTES + 1)
                .unwrap();
        }
        let level2_anim =
            build(level2_huge.to_str().unwrap(), MediaIntent::Animated, false).unwrap();
        assert!(level2_anim.asset_path.is_empty());
        assert!(level2_anim.metadata.is_gif);
        assert_eq!(
            (level2_anim.metadata.width, level2_anim.metadata.height),
            (1280, 720)
        );
        assert_eq!(
            level2_anim.metadata.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert_eq!(
            level2_anim.metadata.degrade_reason,
            GifDegradeReason::FileTooLarge
        );
    }

    #[test]
    fn same_size_same_mtime_gif_replacement_invalidates_animated_and_refresh_cache() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        let mut gif_a = build_red_blue_two_frame_gif();
        let mut gif_b = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif_b);
            for rgba in [[0, 255, 0, 255], [255, 255, 0, 255]] {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        4,
                        4,
                        image::Rgba(rgba),
                    )))
                    .unwrap();
            }
        }
        // 对齐两者字节长度（用合法 0x00 尾部对齐在 0x3b 后不影响 GIF 解析，确保完全同长同 mtime）。
        let target_len = gif_a.len().max(gif_b.len());
        gif_a.resize(target_len, 0);
        gif_b.resize(target_len, 0);

        let path = root.path().join("external-replace.gif");
        std::fs::write(&path, &gif_a).unwrap();
        let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
        let path_str = path.to_string_lossy().into_owned();

        let first_anim = tauri::async_runtime::block_on(resolve_for_card_width(
            path_str.clone(),
            MediaIntent::Animated,
            false,
            240,
        ))
        .unwrap();
        assert_eq!(std::fs::read(&first_anim.asset_path).unwrap(), gif_a);

        // 同长度同 mtime 原位覆写为另一动图 gif_b。
        std::fs::write(&path, &gif_b).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), target_len as u64);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();

        // 即使 refresh=false，Animated 内存键包含内容 SHA-256，必须穿透并返回新受控副本。
        let second_anim = tauri::async_runtime::block_on(resolve_for_card_width(
            path_str.clone(),
            MediaIntent::Animated,
            false,
            240,
        ))
        .unwrap();
        assert_ne!(second_anim.asset_path, first_anim.asset_path);
        assert_eq!(std::fs::read(&second_anim.asset_path).unwrap(), gif_b);

        // 显式 Card refresh=true 也必须生成新绿首帧缩略图。
        let refreshed_card = tauri::async_runtime::block_on(resolve_for_card_width(
            path_str,
            MediaIntent::Card,
            true,
            240,
        ))
        .unwrap();
        let px = image::open(&refreshed_card.asset_path)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert!(px[0] <= 15 && px[1] >= 240 && px[2] <= 15);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn level1_and_level2_degraded_gifs_preserve_pr564_clipboard_writeback_routing() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        // 1. Level 1（201 帧动图）：预览降为 StaticPosterOnly，但粘贴写回仍严格走原动图 / Excel 首帧分流。
        let level1_bytes = build_canvas_gif(4, 4, 201);
        let level1_path = root.path().join("level1-201-writeback");
        std::fs::write(&level1_path, &level1_bytes).unwrap();
        let level1_card = build_with_size(
            level1_path.to_str().unwrap(),
            MediaIntent::Card,
            false,
            CardSize::Standard,
        )
        .unwrap();
        assert_eq!(
            level1_card.metadata.preview_tier,
            GifPreviewTier::StaticPosterOnly
        );
        assert!(!level1_card.asset_path.is_empty());

        let mut wrote_original_gif = false;
        crate::copy_image_to_clipboard_fast_with(
            level1_path.to_str().unwrap(),
            crate::ImageWriteIntent::CopyOnly,
            false,
            |_path, bytes| {
                wrote_original_gif = bytes == level1_bytes.as_slice();
                Ok(crate::WrittenClipboard {
                    sequence: 11,
                    owner: 0,
                    marker: [11; 16],
                })
            },
            |_static_payload| panic!("Level 1 201 帧动图常规粘贴必须保持 PR #564 原 GIF 写回语义"),
        )
        .unwrap();
        assert!(wrote_original_gif);

        let mut excel_used_static_frame0 = false;
        crate::copy_image_to_clipboard_fast_with(
            level1_path.to_str().unwrap(),
            crate::ImageWriteIntent::ForceStaticImage,
            true,
            |_path, _bytes| panic!("Level 1 201 帧动图粘贴 Excel 不得走 AnimatedGifFileOnly"),
            |static_payload| {
                excel_used_static_frame0 = static_payload.prepared_hdrop_file.is_none()
                    && !static_payload.dib.is_empty()
                    && static_payload.png_bytes.is_some();
                Ok(crate::WrittenClipboard {
                    sequence: 12,
                    owner: 0,
                    marker: [12; 16],
                })
            },
        )
        .unwrap();
        assert!(excel_used_static_frame0);

        // 2. Level 1（超 1080p 2500x1000x2）：预览降为 StaticPosterOnly，常规写回仍保持原 GIF。
        let wide_bytes = build_canvas_gif(2500, 1000, 2);
        let wide_path = root.path().join("level1-wide-writeback");
        std::fs::write(&wide_path, &wide_bytes).unwrap();
        let wide_card = build_with_size(
            wide_path.to_str().unwrap(),
            MediaIntent::Card,
            false,
            CardSize::Standard,
        )
        .unwrap();
        assert_eq!(
            wide_card.metadata.preview_tier,
            GifPreviewTier::StaticPosterOnly
        );
        let mut wrote_wide_gif = false;
        crate::copy_image_to_clipboard_fast_with(
            wide_path.to_str().unwrap(),
            crate::ImageWriteIntent::CopyOnly,
            false,
            |_path, bytes| {
                wrote_wide_gif = bytes == wide_bytes.as_slice();
                Ok(crate::WrittenClipboard {
                    sequence: 13,
                    owner: 0,
                    marker: [13; 16],
                })
            },
            |_static_payload| panic!("超 1080p 真动图常规粘贴必须保持 PR #564 原 GIF 写回语义"),
        )
        .unwrap();
        assert!(wrote_wide_gif);

        // 3. Level 2（单帧 4096x4096 > 16M Automatic，但在 Restore 32M 预算内的合法动图）：
        //    预览降级为 MetadataPlaceholderOnly（空资产），写回路径（Restore 32M）仍正常写出原动图！
        let level2_bytes = build_canvas_gif(4096, 4096, 2);
        let level2_path = root.path().join("level2-4096-writeback");
        std::fs::write(&level2_path, &level2_bytes).unwrap();
        let level2_card = build_with_size(
            level2_path.to_str().unwrap(),
            MediaIntent::Card,
            false,
            CardSize::Standard,
        )
        .unwrap();
        assert_eq!(
            level2_card.metadata.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert!(level2_card.asset_path.is_empty());
        let mut wrote_level2_gif = false;
        crate::copy_image_to_clipboard_fast_with(
            level2_path.to_str().unwrap(),
            crate::ImageWriteIntent::CopyOnly,
            false,
            |_path, bytes| {
                wrote_level2_gif = bytes == level2_bytes.as_slice();
                Ok(crate::WrittenClipboard {
                    sequence: 14,
                    owner: 0,
                    marker: [14; 16],
                })
            },
            |_static_payload| panic!("Level 2 降级动图常规写回不得被预览降级阻断"),
        )
        .unwrap();
        assert!(wrote_level2_gif);
    }

    #[test]
    fn animated_single_snapshot_blocks_toctou_swap_and_recovers_from_stale_l2_cache() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        // 构造同长度的单帧 GIF A 与双帧动图 B。
        let mut single_a = build_canvas_gif(4, 4, 1);
        let mut anim_b = build_red_blue_two_frame_gif();
        let target_len = single_a.len().max(anim_b.len());
        single_a.resize(target_len, 0);
        anim_b.resize(target_len, 0);

        let path = root.path().join("toctou-swap.gif");
        std::fs::write(&path, &single_a).unwrap();
        let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
        let path_str = path.to_string_lossy().into_owned();

        // 1. 钩子在单快照读取单帧 A 后立即将磁盘同长同 mtime 换成双帧 B：
        //    因后续分类与发布均使用同一份不可变快照 A，本次 Animated(false) 仍必须拒绝单帧 A！
        let swap_path = path.clone();
        let swap_anim_b = anim_b.clone();
        *TEST_AFTER_SNAPSHOT_HOOK.lock().unwrap() = Some(Box::new(move |_, intent| {
            if intent == MediaIntent::Animated {
                std::fs::write(&swap_path, &swap_anim_b).unwrap();
                std::fs::File::options()
                    .write(true)
                    .open(&swap_path)
                    .unwrap()
                    .set_times(std::fs::FileTimes::new().set_modified(stamp))
                    .unwrap();
            }
        }));
        struct ClearSnapshotHook;
        impl Drop for ClearSnapshotHook {
            fn drop(&mut self) {
                *TEST_AFTER_SNAPSHOT_HOOK
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
        let _cleanup = ClearSnapshotHook;

        let first = tauri::async_runtime::block_on(resolve_for_card_width(
            path_str.clone(),
            MediaIntent::Animated,
            false,
            240,
        ))
        .unwrap();
        assert!(
            first.asset_path.is_empty(),
            "读入单帧 A 快照后即使磁盘被同长同 mtime 替换为 B，也绝不可放行单帧 A"
        );
        assert_eq!(first.metadata.preview_tier, GifPreviewTier::StaticImage);

        // 磁盘现为双帧 B，再恢复为单帧 A 后调用 Animated(false)：绝不放行单帧 A。
        std::fs::write(&path, &single_a).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();
        let restored_a = tauri::async_runtime::block_on(resolve_for_card_width(
            path_str.clone(),
            MediaIntent::Animated,
            false,
            240,
        ))
        .unwrap();
        assert!(restored_a.asset_path.is_empty());
        assert_eq!(
            restored_a.metadata.preview_tier,
            GifPreviewTier::StaticImage
        );

        // 2. 先写入 L2 缓存（4096x4096 超限），再同长同 mtime 换为健康双帧 GIF B 后调 Animated(true)：
        //    绝不可先信旧 L2 缓存跳过重读，必须成功判定 AutoPlayOnFocus 并下发受控副本！
        let mut l2_gif = build_canvas_gif(4096, 4096, 2);
        let l2_len = l2_gif.len().max(anim_b.len());
        l2_gif.resize(l2_len, 0);
        let mut healthy_b = anim_b;
        healthy_b.resize(l2_len, 0);

        let l2_path = root.path().join("stale-l2-swap.gif");
        std::fs::write(&l2_path, &l2_gif).unwrap();
        let l2_stamp = std::fs::metadata(&l2_path).unwrap().modified().unwrap();
        let l2_str = l2_path.to_string_lossy().into_owned();

        let cached_l2 = tauri::async_runtime::block_on(resolve_for_card_width(
            l2_str.clone(),
            MediaIntent::Card,
            false,
            240,
        ))
        .unwrap();
        assert_eq!(
            cached_l2.metadata.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert!(cached_l2.asset_path.is_empty());

        std::fs::write(&l2_path, &healthy_b).unwrap();
        assert_eq!(std::fs::metadata(&l2_path).unwrap().len(), l2_len as u64);
        std::fs::File::options()
            .write(true)
            .open(&l2_path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(l2_stamp))
            .unwrap();

        let recovered_anim = tauri::async_runtime::block_on(resolve_for_card_width(
            l2_str,
            MediaIntent::Animated,
            true,
            240,
        ))
        .unwrap();
        assert_eq!(
            recovered_anim.metadata.preview_tier,
            GifPreviewTier::AutoPlayOnFocus
        );
        assert!(!recovered_anim.asset_path.is_empty());
        assert_eq!(
            std::fs::read(&recovered_anim.asset_path).unwrap(),
            healthy_b
        );
    }

    #[test]
    fn animated_refresh_rebinds_content_digest_so_subsequent_card_returns_new_green_png() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        let mut red_gif = build_red_blue_two_frame_gif();
        let mut green_gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut green_gif);
            for rgba in [[0, 255, 0, 255], [0, 200, 100, 255]] {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        4,
                        4,
                        image::Rgba(rgba),
                    )))
                    .unwrap();
            }
        }
        let target_len = red_gif.len().max(green_gif.len());
        red_gif.resize(target_len, 0);
        green_gif.resize(target_len, 0);

        let path = root.path().join("red-to-green-cross-intent.gif");
        std::fs::write(&path, &red_gif).unwrap();
        let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
        let path_str = path.to_string_lossy().into_owned();

        // 1. Card(false, 240) 缓存红 A。
        let red_card = tauri::async_runtime::block_on(resolve_for_card_width(
            path_str.clone(),
            MediaIntent::Card,
            false,
            240,
        ))
        .unwrap();
        let red_px = image::open(&red_card.asset_path)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert!(red_px[0] >= 240 && red_px[1] <= 15);

        // 2. 同长同 mtime 原位替换为绿 B，随后仅执行 Animated(true) 刷新。
        std::fs::write(&path, &green_gif).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), target_len as u64);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();

        let refreshed_anim = tauri::async_runtime::block_on(resolve_for_card_width(
            path_str.clone(),
            MediaIntent::Animated,
            true,
            240,
        ))
        .unwrap();
        assert_eq!(
            std::fs::read(&refreshed_anim.asset_path).unwrap(),
            green_gif
        );

        // 3. 接着执行普通 Card(false, 240) 与 Card(false, 480)：必须全部绑定新摘要返回新绿 PNG，绝不重命中旧红 PNG！
        for width in [240, 480] {
            let green_card = tauri::async_runtime::block_on(resolve_for_card_width(
                path_str.clone(),
                MediaIntent::Card,
                false,
                width,
            ))
            .unwrap();
            assert_ne!(green_card.asset_path, red_card.asset_path);
            let px = image::open(&green_card.asset_path)
                .unwrap()
                .to_rgba8()
                .get_pixel(0, 0)
                .0;
            assert!(
                px[0] <= 15 && px[1] >= 240 && px[2] <= 15,
                "width={width} 刷新后普通 Card(false) 必须返回新绿 PNG，实际像素={px:?}"
            );
        }
    }

    #[test]
    fn missing_source_returns_source_missing_level2_and_single_frame_over_10mib_stays_static_image()
    {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        // 1. 源文件缺失统一返回 Level 2 SourceMissing（不抛可重试 Err）。
        let missing = root.path().join("vanished.gif");
        let missing_res = tauri::async_runtime::block_on(resolve_for_card_width(
            missing.to_string_lossy().into_owned(),
            MediaIntent::Card,
            false,
            240,
        ))
        .unwrap();
        assert!(missing_res.asset_path.is_empty());
        assert!(missing_res.metadata.is_gif);
        assert!(missing_res.metadata.preview_limited);
        assert_eq!(
            missing_res.metadata.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert_eq!(
            missing_res.metadata.degrade_reason,
            GifDegradeReason::SourceMissing
        );

        // 2. 单帧 > 10 MiB GIF：卡片分档保持 StaticImage（!animation_limited），阅读器独立保护为静态 PNG。
        let big_single_path = root.path().join("big-single-frame.gif");
        let mut big_single = build_canvas_gif(4, 4, 1);
        big_single.resize(
            image_preview::ANIMATED_PREVIEW_MAX_SOURCE_BYTES as usize + 1,
            0,
        );
        std::fs::write(&big_single_path, &big_single).unwrap();

        let card = build_with_size(
            big_single_path.to_str().unwrap(),
            MediaIntent::Card,
            false,
            CardSize::Standard,
        )
        .unwrap();
        assert_eq!(card.metadata.preview_tier, GifPreviewTier::StaticImage);
        assert!(!card.metadata.animation_limited);
        assert!(!card.metadata.preview_limited);
        assert!(!card.asset_path.is_empty());

        let reader_preview = build(
            big_single_path.to_str().unwrap(),
            MediaIntent::Preview,
            false,
        )
        .unwrap();
        assert_eq!(
            reader_preview.metadata.preview_tier,
            GifPreviewTier::StaticImage
        );
        assert_eq!(
            image::ImageReader::open(&reader_preview.asset_path)
                .unwrap()
                .with_guessed_format()
                .unwrap()
                .format(),
            Some(image::ImageFormat::Png)
        );
    }

    #[test]
    fn stale_animated_cannot_overwrite_newer_generation_metadata_digest() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        let mut red_gif = build_red_blue_two_frame_gif();
        let mut green_gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut green_gif);
            for rgba in [[0, 255, 0, 255], [0, 200, 100, 255]] {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        4,
                        4,
                        image::Rgba(rgba),
                    )))
                    .unwrap();
            }
        }
        let target_len = red_gif.len().max(green_gif.len());
        red_gif.resize(target_len, 0);
        green_gif.resize(target_len, 0);
        let green_digest = sha256_hex(&green_gif);

        let path = root.path().join("stale-gen-metadata-race.gif");
        std::fs::write(&path, &red_gif).unwrap();
        let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
        let path_str = path.to_string_lossy().into_owned();

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();

        // 1. 先 Card(false, 240) 缓存红 A。
        let red_card = runtime
            .block_on(resolve_for_card_width(
                path_str.clone(),
                MediaIntent::Card,
                false,
                240,
            ))
            .unwrap();
        let red_px = image::open(&red_card.asset_path)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert!(red_px[0] >= 240 && red_px[1] <= 15);

        // 2. 启动旧 Animated(false)，在 TEST_AFTER_SNAPSHOT_HOOK 取红 A 快照后暂停。
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *TEST_AFTER_SNAPSHOT_HOOK.lock().unwrap() = Some(Box::new(move |_, intent| {
            assert_eq!(intent, MediaIntent::Animated);
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }));

        let stale_path = path_str.clone();
        let stale_task = runtime.spawn(async move {
            resolve_for_card_width(stale_path, MediaIntent::Animated, false, 240).await
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("旧 Animated(false) 应到达快照后屏障");

        // 3. 同长同 mtime 换为绿 B，并完成 Animated(true) 换代与落盘绿摘要。
        std::fs::write(&path, &green_gif).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), target_len as u64);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();

        let refreshed = runtime
            .block_on(resolve_for_card_width(
                path_str.clone(),
                MediaIntent::Animated,
                true,
                240,
            ))
            .unwrap();
        assert_eq!(std::fs::read(&refreshed.asset_path).unwrap(), green_gif);

        // 4. 放行迟到的旧 Animated(false)：其代次已过期，绝不可覆盖磁盘上的绿摘要。
        release_tx.send(()).unwrap();
        let _ = runtime.block_on(stale_task).unwrap().unwrap();

        let (_, persisted_digest) =
            image_preview::read_validated_metadata_and_digest(&path_str, target_len as u64)
                .expect("磁盘应保留有效 v2 元数据");
        assert_eq!(
            persisted_digest.as_deref(),
            Some(green_digest.as_str()),
            "迟到旧代次 Animated(false) 绝不能将共享 metadata.json 的 content_digest 退回红 A"
        );

        // 5. 依次查 Card(false, 240) 与 Card(false, 480)：解码返回 PNG 像素必须均为绿色（非红色）。
        for width in [240, 480] {
            let green_card = runtime
                .block_on(resolve_for_card_width(
                    path_str.clone(),
                    MediaIntent::Card,
                    false,
                    width,
                ))
                .unwrap();
            assert_ne!(green_card.asset_path, red_card.asset_path);
            let px = image::open(&green_card.asset_path)
                .unwrap()
                .to_rgba8()
                .get_pixel(0, 0)
                .0;
            assert!(
                px[0] <= 15 && px[1] >= 240 && px[2] <= 15,
                "width={width} 在旧代次迟到完成后仍必须返回绿色 PNG，实际像素={px:?}"
            );
        }
    }

    #[test]
    fn reconcile_display_card_rebuilds_green_poster_on_l0_to_l1_and_clears_asset_on_corrupt_gif() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        let mut red_a = build_red_blue_two_frame_gif();
        let mut green_b_4097 = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut green_b_4097);
            for rgba in [[0, 255, 0, 255], [0, 220, 40, 255]] {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        4097,
                        2,
                        image::Rgba(rgba),
                    )))
                    .unwrap();
            }
        }
        let mut corrupt_c = b"GIF89a\x04\x00\x04\x00\x80\x00\x00\x00\x00\x00\xff\x00\x00\x2c\x00\x00\x00\x00\x04\x00\x04\x00\x00\x02\x02\xff\xff".to_vec();

        let same_len = red_a.len().max(green_b_4097.len()).max(corrupt_c.len());
        red_a.resize(same_len, 0);
        green_b_4097.resize(same_len, 0);
        corrupt_c.resize(same_len, 0);

        // 1. L0 -> L1 变色像素回归：热 Card 红 A 后同长同 mtime 换 4097x2 绿双帧 B。
        let path = root.path().join("reconcile-l0-to-l1.gif");
        std::fs::write(&path, &red_a).unwrap();
        let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
        let path_str = path.to_string_lossy().into_owned();

        let hot_red_card = tauri::async_runtime::block_on(resolve_for_card_width(
            path_str.clone(),
            MediaIntent::Card,
            false,
            240,
        ))
        .unwrap();
        assert_eq!(
            hot_red_card.metadata.preview_tier,
            GifPreviewTier::AutoPlayOnFocus
        );
        let red_px = image::open(&hot_red_card.asset_path)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert!(red_px[0] >= 240 && red_px[1] <= 15);

        std::fs::write(&path, &green_b_4097).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), same_len as u64);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();

        let (reconciled_b, anim_b) = tauri::async_runtime::block_on(
            reconcile_display_card_with_animation(path_str.clone(), hot_red_card.clone(), 240),
        );
        assert_eq!(
            reconciled_b.metadata.preview_tier,
            GifPreviewTier::StaticPosterOnly
        );
        assert_eq!(
            reconciled_b.metadata.degrade_reason,
            GifDegradeReason::ResolutionTooLarge
        );
        assert_eq!(
            (reconciled_b.metadata.width, reconciled_b.metadata.height),
            (4097, 2)
        );
        assert!(anim_b.is_empty(), "降级至 L1 后严禁下发 animation_path");
        assert!(!reconciled_b.asset_path.is_empty());
        assert_ne!(reconciled_b.asset_path, hot_red_card.asset_path);
        let green_px = image::open(&reconciled_b.asset_path)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert!(
            green_px[0] <= 15 && green_px[1] >= 240 && green_px[2] <= 15,
            "L0->L1 重建的静态海报像素必须为绿色而非旧红图，实际={green_px:?}"
        );

        // 2. 热 Card 红 A 后同长同 mtime 换损坏 GIF C：必须降级 L2 并清空 asset_path，绝不残留旧红图。
        let corrupt_path = root.path().join("reconcile-l0-to-corrupt.gif");
        std::fs::write(&corrupt_path, &red_a).unwrap();
        let corrupt_stamp = std::fs::metadata(&corrupt_path)
            .unwrap()
            .modified()
            .unwrap();
        let corrupt_str = corrupt_path.to_string_lossy().into_owned();
        let hot_card_2 = tauri::async_runtime::block_on(resolve_for_card_width(
            corrupt_str.clone(),
            MediaIntent::Card,
            false,
            240,
        ))
        .unwrap();
        assert!(!hot_card_2.asset_path.is_empty());

        std::fs::write(&corrupt_path, &corrupt_c).unwrap();
        assert_eq!(
            std::fs::metadata(&corrupt_path).unwrap().len(),
            same_len as u64
        );
        std::fs::File::options()
            .write(true)
            .open(&corrupt_path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(corrupt_stamp))
            .unwrap();

        let (reconciled_corrupt, anim_corrupt) = tauri::async_runtime::block_on(
            reconcile_display_card_with_animation(corrupt_str, hot_card_2, 240),
        );
        assert_eq!(
            reconciled_corrupt.metadata.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert_eq!(
            reconciled_corrupt.metadata.degrade_reason,
            GifDegradeReason::DecodeFailed
        );
        assert!(reconciled_corrupt.metadata.preview_limited);
        assert!(
            reconciled_corrupt.asset_path.is_empty(),
            "替换为损坏 GIF 降 L2 后必须清空 asset_path，严禁残留旧红图"
        );
        assert!(anim_corrupt.is_empty());
    }

    #[test]
    fn stale_animated_cannot_overwrite_new_fingerprint_after_mtime_shift() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        let mut red_gif = build_red_blue_two_frame_gif();
        let mut green_gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut green_gif);
            for rgba in [[0, 255, 0, 255], [0, 200, 100, 255]] {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        4,
                        4,
                        image::Rgba(rgba),
                    )))
                    .unwrap();
            }
        }
        let target_len = red_gif.len().max(green_gif.len());
        red_gif.resize(target_len, 0);
        green_gif.resize(target_len, 0);
        let green_digest = sha256_hex(&green_gif);

        let path = root.path().join("mtime-shift-f0-to-f1.gif");
        std::fs::write(&path, &red_gif).unwrap();
        let stamp_f0 = std::fs::metadata(&path).unwrap().modified().unwrap();
        let path_str = path.to_string_lossy().into_owned();
        let fp_f0 = image_preview::source_cache_key(&path_str).unwrap();

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();

        // 1. 缓存 F0 红 A，并启动旧 Animated(false) 在 F0 快照后暂停。
        let _ = runtime
            .block_on(resolve_for_card_width(
                path_str.clone(),
                MediaIntent::Card,
                false,
                240,
            ))
            .unwrap();

        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *TEST_AFTER_SNAPSHOT_HOOK.lock().unwrap() = Some(Box::new(move |_, intent| {
            assert_eq!(intent, MediaIntent::Animated);
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }));
        let stale_path = path_str.clone();
        let stale_task = runtime.spawn(async move {
            resolve_for_card_width(stale_path, MediaIntent::Animated, false, 240).await
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("旧 Animated(false) 应到达快照后屏障");

        // 2. 同长但 mtime + 2s 换为绿 B（产生全新指纹 F1 != F0），完成 Animated(true) 写 F1 绿摘要。
        std::fs::write(&path, &green_gif).unwrap();
        let stamp_f1 = stamp_f0 + std::time::Duration::from_secs(2);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp_f1))
            .unwrap();
        let fp_f1 = image_preview::source_cache_key(&path_str).unwrap();
        assert_ne!(fp_f0, fp_f1);

        let refreshed = runtime
            .block_on(resolve_for_card_width(
                path_str.clone(),
                MediaIntent::Animated,
                true,
                240,
            ))
            .unwrap();
        assert_eq!(std::fs::read(&refreshed.asset_path).unwrap(), green_gif);

        // 3. 放行旧 F0 Animated(false)：其目标固定为 F0 且锁内发现现行指纹已变 F1，绝不把红 A 写进 F1。
        release_tx.send(()).unwrap();
        let _ = runtime.block_on(stale_task).unwrap().unwrap();

        let (_, persisted_digest) =
            image_preview::read_validated_metadata_and_digest(&path_str, target_len as u64)
                .expect("F1 磁盘元数据应有效");
        assert_eq!(persisted_digest.as_deref(), Some(green_digest.as_str()));

        let green_card = runtime
            .block_on(resolve_for_card_width(
                path_str,
                MediaIntent::Card,
                false,
                240,
            ))
            .unwrap();
        let px = image::open(&green_card.asset_path)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert!(
            px[0] <= 15 && px[1] >= 240 && px[2] <= 15,
            "mtime+2s 后后续 Card(false, 240) 必须返回绿色像素，实际={px:?}"
        );
    }

    #[test]
    fn stale_reconcile_cas_does_not_overwrite_newer_corrupt_l2_refresh() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        let mut red_a = build_red_blue_two_frame_gif();
        let mut green_b_4097 = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut green_b_4097);
            for rgba in [[0, 255, 0, 255], [0, 220, 40, 255]] {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        4097,
                        2,
                        image::Rgba(rgba),
                    )))
                    .unwrap();
            }
        }
        let mut corrupt_c = b"GIF89a\x04\x00\x04\x00\x80\x00\x00\x00\x00\x00\xff\x00\x00\x2c\x00\x00\x00\x00\x04\x00\x04\x00\x00\x02\x02\xff\xff".to_vec();
        let same_len = red_a.len().max(green_b_4097.len()).max(corrupt_c.len());
        red_a.resize(same_len, 0);
        green_b_4097.resize(same_len, 0);
        corrupt_c.resize(same_len, 0);

        let path = root.path().join("reconcile-cas-vs-corrupt.gif");
        std::fs::write(&path, &red_a).unwrap();
        let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
        let path_str = path.to_string_lossy().into_owned();

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();

        // 1. 缓存热红 A，再同长同 mtime 换绿 L1 B。
        let hot_red_a = runtime
            .block_on(resolve_for_card_width(
                path_str.clone(),
                MediaIntent::Card,
                false,
                240,
            ))
            .unwrap();

        std::fs::write(&path, &green_b_4097).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();

        // 2. 启动 reconcile 读完绿 B 后暂停。
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *TEST_RECONCILE_AFTER_SNAPSHOT_HOOK.lock().unwrap() = Some(Box::new(move |_| {
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }));
        let reconcile_path = path_str.clone();
        let reconcile_task = runtime.spawn(async move {
            reconcile_display_card_with_animation(reconcile_path, hot_red_a, 240).await
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("reconcile 应在读完绿 B 快照后到达屏障");

        // 3. 同长同 mtime 换坏 C 并完成 Animated(true) 写 L2。
        std::fs::write(&path, &corrupt_c).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();

        let corrupt_anim = runtime
            .block_on(resolve_for_card_width(
                path_str.clone(),
                MediaIntent::Animated,
                true,
                240,
            ))
            .unwrap();
        assert_eq!(
            corrupt_anim.metadata.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );

        // 4. 放行旧 reconcile(B)：CAS 发现代次已变，绝不覆写坏 C 的 L2，而是按最新磁盘收敛为坏 C L2。
        release_tx.send(()).unwrap();
        let (reconciled, anim_after) = runtime.block_on(reconcile_task).unwrap();
        assert_eq!(
            reconciled.metadata.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert!(reconciled.asset_path.is_empty());
        assert!(anim_after.is_empty());

        let (persisted, _) =
            image_preview::read_validated_metadata_and_digest(&path_str, same_len as u64)
                .expect("磁盘应保持坏 C 的 L2 元数据");
        assert_eq!(
            persisted.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        let card_after = runtime
            .block_on(resolve_for_card_width(
                path_str,
                MediaIntent::Card,
                false,
                240,
            ))
            .unwrap();
        assert_eq!(
            card_after.metadata.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert!(card_after.asset_path.is_empty());
    }

    #[test]
    fn reconcile_transient_io_error_clears_stale_asset_without_persisting_decode_failed_and_recovers(
    ) {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        let mut red_a = build_red_blue_two_frame_gif();
        let mut green_b_4097 = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut green_b_4097);
            for rgba in [[0, 255, 0, 255], [0, 220, 40, 255]] {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        4097,
                        2,
                        image::Rgba(rgba),
                    )))
                    .unwrap();
            }
        }
        let same_len = red_a.len().max(green_b_4097.len());
        red_a.resize(same_len, 0);
        green_b_4097.resize(same_len, 0);

        let path = root.path().join("reconcile-transient-io.gif");
        std::fs::write(&path, &red_a).unwrap();
        let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
        let path_str = path.to_string_lossy().into_owned();

        // 1. 预热红 A。
        let hot_red_a = tauri::async_runtime::block_on(resolve_for_card_width(
            path_str.clone(),
            MediaIntent::Card,
            false,
            240,
        ))
        .unwrap();
        assert!(!hot_red_a.asset_path.is_empty());

        // 2. 同长同 mtime 换绿 B，并将 B 的 digest-card 目标 PNG 路径临时占为目录制造瞬态 I/O 错。
        std::fs::write(&path, &green_b_4097).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();
        let blocked_target = card_cache_path_for_bytes(&green_b_4097, 240).unwrap();
        std::fs::create_dir_all(&blocked_target).unwrap();

        let (transient_res, transient_anim) = tauri::async_runtime::block_on(
            reconcile_display_card_with_animation(path_str.clone(), hot_red_a, 240),
        );
        assert!(
            transient_res.asset_path.is_empty(),
            "瞬态 I/O 报错绝不可沿用旧红 A 资产路径"
        );
        assert!(transient_anim.is_empty());
        assert_ne!(
            transient_res.metadata.degrade_reason,
            GifDegradeReason::DecodeFailed
        );
        assert!(
            image_preview::read_validated_metadata_and_digest(&path_str, same_len as u64).is_none(),
            "瞬态 I/O 报错绝不可将 DecodeFailed L2 固化到磁盘 metadata.json"
        );

        // 3. 撤销临时目录障碍后再次读取：立即正常恢复绿 B 静态海报。
        std::fs::remove_dir_all(&blocked_target).unwrap();
        let recovered = tauri::async_runtime::block_on(resolve_for_card_width(
            path_str,
            MediaIntent::Card,
            false,
            240,
        ))
        .unwrap();
        assert_eq!(
            recovered.metadata.preview_tier,
            GifPreviewTier::StaticPosterOnly
        );
        assert_eq!(
            recovered.metadata.degrade_reason,
            GifDegradeReason::ResolutionTooLarge
        );
        assert!(!recovered.asset_path.is_empty());
        let px = image::open(&recovered.asset_path)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert!(
            px[0] <= 15 && px[1] >= 240 && px[2] <= 15,
            "瞬态 I/O 撤销后应正常恢复绿 B 静态海报，实际={px:?}"
        );
    }

    #[test]
    fn cold_metadata_for_path_started_during_active_refresh_gets_no_ticket_and_cannot_overwrite_b()
    {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        // 构造同长 4096x4096 超限 L2 GIF A 与 4x4 健康双帧 GIF B（初始无缓存）。
        let mut oversized_a = build_canvas_gif(4096, 4096, 2);
        let mut healthy_b = build_red_blue_two_frame_gif();
        let same_len = oversized_a.len().max(healthy_b.len());
        oversized_a.resize(same_len, 0);
        healthy_b.resize(same_len, 0);
        let healthy_b_digest = sha256_hex(&healthy_b);

        let path = root.path().join("reverse-order-refresh-vs-cold-meta.gif");
        std::fs::write(&path, &oversized_a).unwrap();
        let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
        let path_str = path.to_string_lossy().into_owned();

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();

        // 1. 先启动 Animated(true)，在换代登记刷新屏障后停在 TEST_BEFORE_REFRESH_CLEANUP_HOOK。
        let (refresh_entered_tx, refresh_entered_rx) = std::sync::mpsc::channel();
        let (refresh_release_tx, refresh_release_rx) = std::sync::mpsc::channel();
        *TEST_BEFORE_REFRESH_CLEANUP_HOOK.lock().unwrap() = Some(Box::new(move |_, intent| {
            assert_eq!(intent, MediaIntent::Animated);
            refresh_entered_tx.send(()).unwrap();
            refresh_release_rx.recv().unwrap();
        }));
        let refresh_path = path_str.clone();
        let refresh_task = runtime.spawn(async move {
            resolve_for_card_width(refresh_path, MediaIntent::Animated, true, 240).await
        });
        refresh_entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("Animated(true) 应停在刷新清理前屏障");

        // 2. 在刷新在途期间并发启动冷读 metadata_for_path：读完超限 A 后停在落盘前屏障，
        //    因取票时检测到同源 active_refreshes，本次冷读不会获得写票。
        let (cold_entered_tx, cold_entered_rx) = std::sync::mpsc::channel();
        let (cold_release_tx, cold_release_rx) = std::sync::mpsc::channel();
        *image_preview::TEST_METADATA_FOR_PATH_BEFORE_PUBLISH_HOOK
            .lock()
            .unwrap() = Some(Box::new(move |_| {
            cold_entered_tx.send(()).unwrap();
            cold_release_rx.recv().unwrap();
        }));
        let cold_path = path_str.clone();
        let cold_thread = std::thread::spawn(move || image_preview::metadata_for_path(&cold_path));
        cold_entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("冷读 metadata_for_path 应读完 A 并到达落盘前屏障");

        // 3. 同长同 mtime 换成健康 B，放行 Animated(true) 完成写 B 并释放刷新屏障。
        std::fs::write(&path, &healthy_b).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), same_len as u64);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();

        refresh_release_tx.send(()).unwrap();
        let refreshed = runtime.block_on(refresh_task).unwrap().unwrap();
        assert_eq!(
            refreshed.metadata.preview_tier,
            GifPreviewTier::AutoPlayOnFocus
        );
        assert_eq!(
            (refreshed.metadata.width, refreshed.metadata.height),
            (4, 4)
        );

        // 4. 再放行迟到的冷读 metadata_for_path：因无写票，绝不覆盖磁盘上健康 B 的元数据。
        cold_release_tx.send(()).unwrap();
        let cold_meta = cold_thread.join().unwrap().unwrap();
        assert_eq!(
            cold_meta.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );

        let (persisted, persisted_digest) =
            image_preview::read_validated_metadata_and_digest(&path_str, same_len as u64)
                .expect("磁盘应保持健康 B 的有效 v2 元数据");
        assert_eq!(persisted.preview_tier, GifPreviewTier::AutoPlayOnFocus);
        assert_eq!((persisted.width, persisted.height), (4, 4));
        assert_eq!(persisted_digest.as_deref(), Some(healthy_b_digest.as_str()));

        // 5. 随后执行 Card(false, 240)：必须返回合法非空 PNG 资产而非 L2 空资产。
        let card = runtime
            .block_on(resolve_for_card_width(
                path_str,
                MediaIntent::Card,
                false,
                240,
            ))
            .unwrap();
        assert_eq!(card.metadata.preview_tier, GifPreviewTier::AutoPlayOnFocus);
        assert!(!card.asset_path.is_empty());
        assert!(crate::valid_png_cache_file(std::path::Path::new(
            &card.asset_path
        )));
    }

    #[test]
    fn webview_animated_reconcile_invalidates_hot_card_cache_on_same_len_mtime_replacement() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        let encode_solid_gif = |rgba: [u8; 4], frames: usize| -> Vec<u8> {
            let mut out = Vec::new();
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut out);
            for _ in 0..frames {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        4,
                        4,
                        image::Rgba(rgba),
                    )))
                    .unwrap();
            }
            drop(encoder);
            out
        };
        let pad_gif_to_len = |mut bytes: Vec<u8>, target_len: usize| -> Vec<u8> {
            assert!(bytes.len() <= target_len);
            if bytes.len() < target_len {
                // 在 GIF 结尾 0x3b 前插入无害注释扩展填充到完全相同的字节长度。
                assert_eq!(bytes.pop(), Some(0x3b));
                // 需要填充的总字节数（不含末尾 0x3b）：0x21 0xfe + sub-blocks + 0x00。
                let mut payload_budget = target_len - bytes.len() - 4;
                bytes.push(0x21);
                bytes.push(0xfe);
                while payload_budget > 0 {
                    // 每个 sub-block 占 (sub + 1) 字节；避免留下 1 字节无法再建 sub-block。
                    let sub = if payload_budget == 257 {
                        254
                    } else {
                        (payload_budget - 1).min(255)
                    };
                    assert!(sub >= 1 && payload_budget >= sub + 1);
                    bytes.push(sub as u8);
                    bytes.extend(std::iter::repeat_n(b'p', sub));
                    payload_budget -= sub + 1;
                }
                bytes.push(0x00);
                bytes.push(0x3b);
            }
            assert_eq!(bytes.len(), target_len);
            bytes
        };

        // 场景 1：预热红 L0 A 热 Card 缓存 -> 同长同 mtime 原位替换为绿可播 L0 B。
        let red_a_raw = encode_solid_gif([240, 16, 16, 255], 2);
        let green_b_raw = encode_solid_gif([16, 220, 48, 255], 2);
        let green_l1_raw = encode_solid_gif([16, 220, 48, 255], 201);
        let same_len = red_a_raw
            .len()
            .max(green_b_raw.len())
            .max(green_l1_raw.len())
            + 32;
        let red_a = pad_gif_to_len(red_a_raw, same_len);
        let green_l0_b = pad_gif_to_len(green_b_raw, same_len);
        let green_l1_b = pad_gif_to_len(green_l1_raw, same_len);

        let path = root.path().join("webview-hot-swap.gif");
        std::fs::write(&path, &red_a).unwrap();
        let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
        let path_str = path.to_string_lossy().into_owned();

        let warm_a = runtime
            .block_on(resolve_for_card_width(
                path_str.clone(),
                MediaIntent::Card,
                false,
                240,
            ))
            .unwrap();
        assert_eq!(
            warm_a.metadata.preview_tier,
            GifPreviewTier::AutoPlayOnFocus
        );
        let warm_a_px = image::open(&warm_a.asset_path)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert!(
            warm_a_px[0] > 180 && warm_a_px[1] < 60,
            "初始热缓存必须为红 A"
        );

        // 原位同长同 mtime 替换为绿可播 L0 B。
        std::fs::write(&path, &green_l0_b).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();

        let anim_b = runtime
            .block_on(resolve_animated_for_card_width(
                path_str.clone(),
                false,
                240,
            ))
            .unwrap();
        assert_eq!(
            anim_b.metadata.preview_tier,
            GifPreviewTier::AutoPlayOnFocus
        );
        assert!(!anim_b.asset_path.is_empty());
        assert_ne!(anim_b.asset_path, path_str);
        let card_b_path = anim_b
            .card_asset_path
            .as_deref()
            .expect("WebView animated 同快照回包必须携带最新 card_asset_path");
        assert_ne!(card_b_path, warm_a.asset_path);
        let card_b_px = image::open(card_b_path)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert!(
            card_b_px[1] > 160 && card_b_px[0] < 80,
            "同快照新海报必须为绿 B"
        );

        // 后续即使以 Card(refresh=false) 查询，也绝不可回流旧红 A。
        let card_after_b = runtime
            .block_on(resolve_for_card_width(
                path_str.clone(),
                MediaIntent::Card,
                false,
                240,
            ))
            .unwrap();
        assert_eq!(card_after_b.asset_path, card_b_path);
        assert_eq!(
            card_after_b.metadata.preview_tier,
            GifPreviewTier::AutoPlayOnFocus
        );

        // 场景 2：再将同路径以同长同 mtime 原位替换为绿 201 帧 L1 B（StaticPosterOnly）。
        std::fs::write(&path, &green_l1_b).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();

        let anim_l1 = runtime
            .block_on(resolve_animated_for_card_width(
                path_str.clone(),
                false,
                240,
            ))
            .unwrap();
        assert_eq!(
            anim_l1.metadata.preview_tier,
            GifPreviewTier::StaticPosterOnly
        );
        assert_eq!(
            anim_l1.metadata.degrade_reason,
            GifDegradeReason::TooManyFrames
        );
        assert!(anim_l1.asset_path.is_empty(), "L1 降级必须返回空动图路径");
        let card_l1_path = anim_l1
            .card_asset_path
            .as_deref()
            .expect("L1 降级必须同快照返回最新静态海报路径");
        assert!(!card_l1_path.is_empty());
        let card_l1_px = image::open(card_l1_path)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert!(
            card_l1_px[1] > 160 && card_l1_px[0] < 80,
            "L1 新海报必须为绿 B"
        );

        // 后续 Card(refresh=false) 必须保持 L1 与新海报，绝不可把已降级的 L1 改高回 L0！
        let card_after_l1 = runtime
            .block_on(resolve_for_card_width(
                path_str,
                MediaIntent::Card,
                false,
                240,
            ))
            .unwrap();
        assert_eq!(
            card_after_l1.metadata.preview_tier,
            GifPreviewTier::StaticPosterOnly
        );
        assert_eq!(card_after_l1.asset_path, card_l1_path);
    }
}
