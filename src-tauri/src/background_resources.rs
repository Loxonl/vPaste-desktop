use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

use tauri::{Emitter, Manager};
use tokio::sync::Notify;

use crate::clipboard::item::{Item, ItemType};

const LINK_UPDATE_COALESCE: Duration = Duration::from_millis(100);
#[cfg(test)]
const LINK_BATCH_SIZE: usize = 10;
/// 后台链接抓取流式并发度：避免单个 8 秒超时或拦截站点堵死同批后续链接。
const LINK_CONCURRENCY: usize = 4;
/// 含已被切换视图放弃但尚未超时的滞留阻塞线程在内的硬并发上限，防止耗尽 blocking 池。
const MAX_IN_FLIGHT_BLOCKING_TASKS: usize = 8;
/// 用户短暂打开面板粘贴收起后，允许正在收尾的近期新链接继续完成的宽限时长。
const RECENT_LINK_GRACE_DURATION: Duration = Duration::from_secs(6);
/// 每次收起面板时，宽限期最多兜底接管的近期链接条数。
const RECENT_LINK_GRACE_MAX_LINKS: usize = 3;
/// 仅对最近 5 分钟内复制的新链接授予收起宽限资格，杜绝后台扫荡历史老链接。
const RECENT_LINK_GRACE_WINDOW_MILLIS: u64 = 5 * 60 * 1000;

#[derive(Clone)]
struct Batch {
    epoch: u64,
    revision: u64,
    #[cfg(target_os = "windows")]
    queued_at: Instant,
    values: Vec<String>,
}

#[cfg(test)]
#[derive(Clone)]
struct LinkBatch {
    epoch: u64,
    revision: u64,
    records: Vec<crate::clipboard::LinkPreviewRecord>,
    retry: bool,
}

#[derive(Clone)]
struct LinkTask {
    id: u64,
    epoch: u64,
    revision: u64,
    url: String,
    record: crate::clipboard::LinkPreviewRecord,
    siblings: Vec<u64>,
    from_retry: bool,
    grace_deadline: Option<Instant>,
}

#[derive(Clone)]
struct InFlightLink {
    epoch: u64,
    revision: u64,
    url: String,
    record: crate::clipboard::LinkPreviewRecord,
    from_retry: bool,
}

#[derive(Default)]
struct LinkTaskOutcome {
    updated_url: Option<String>,
    rate_limited: Option<(crate::clipboard::LinkPreviewRecord, Instant)>,
}

#[derive(Default)]
struct State {
    visible: bool,
    epoch: u64,
    media_revision: u64,
    link_revision: u64,
    history_link_view: Option<(u64, crate::history_views::HistoryQuery)>,
    media: Option<Batch>,
    links: VecDeque<crate::clipboard::LinkPreviewRecord>,
    link_retries: Vec<(Instant, crate::clipboard::LinkPreviewRecord)>,
    link_rows: HashMap<String, Vec<u64>>,
    link_update: Option<(u64, u64)>,
    next_task_id: u64,
    in_flight: HashMap<u64, InFlightLink>,
    active_urls: HashSet<String>,
    pending_same_url: HashMap<String, VecDeque<crate::clipboard::LinkPreviewRecord>>,
    grace_deadline: Option<Instant>,
    grace_task_ids: HashSet<u64>,
    grace_links: VecDeque<crate::clipboard::LinkPreviewRecord>,
    link_auto_preview: bool,
}

fn is_recent_link_record(record: &crate::clipboard::LinkPreviewRecord, now_millis: u64) -> bool {
    record.time >= now_millis.saturating_sub(RECENT_LINK_GRACE_WINDOW_MILLIS)
}

fn link_url(content: &str) -> String {
    content
        .split("|||")
        .next()
        .unwrap_or_default()
        .trim()
        .to_string()
}

impl State {
    fn enqueue_links<'a>(&mut self, items: impl IntoIterator<Item = &'a Item>, reset: bool) {
        if reset {
            self.link_revision = self.link_revision.wrapping_add(1);
            self.links.clear();
            self.link_retries.clear();
            self.link_rows.clear();
            self.link_update = None;
            self.active_urls.clear();
            self.pending_same_url.clear();
        }
        if !self.visible {
            return;
        }
        for item in items
            .into_iter()
            .filter(|item| item.item_type == ItemType::Link)
        {
            let url = item.content.split("|||").next().unwrap_or_default().trim();
            if item.id == 0 || !crate::clipboard::is_previewable_domain_link(url) {
                continue;
            }
            let id = item.id as u64;
            let rows = self.link_rows.entry(url.to_string()).or_default();
            if rows.contains(&id) {
                continue;
            }
            rows.push(id);
            self.links.push_back(crate::clipboard::LinkPreviewRecord {
                id,
                hash: item.hash.clone(),
                time: item.time,
                content: item.content.clone(),
            });
        }
    }

    #[cfg(test)]
    fn take_link_batch(&mut self) -> Option<LinkBatch> {
        self.take_link_batch_at(Instant::now())
    }

    #[cfg(test)]
    fn take_link_batch_at(&mut self, now: Instant) -> Option<LinkBatch> {
        if !self.visible {
            return None;
        }
        let retry = self.links.is_empty();
        let records: Vec<_> = if retry {
            let mut selected = 0;
            self.link_retries
                .extract_if(.., |(retry_at, _)| {
                    let ready = *retry_at <= now && selected < LINK_BATCH_SIZE;
                    selected += usize::from(ready);
                    ready
                })
                .map(|(_, record)| record)
                .collect()
        } else {
            self.links
                .drain(..self.links.len().min(LINK_BATCH_SIZE))
                .collect()
        };
        (!records.is_empty()).then_some(LinkBatch {
            epoch: self.epoch,
            revision: self.link_revision,
            records,
            retry,
        })
    }

    #[cfg(test)]
    fn link_current(&self, batch: &LinkBatch) -> bool {
        self.visible && self.epoch == batch.epoch && self.link_revision == batch.revision
    }

    fn clear_grace(&mut self) {
        self.grace_deadline = None;
        self.grace_task_ids.clear();
        self.grace_links.clear();
    }

    fn expire_grace_at(&mut self, now: Instant, link_enabled: bool) {
        if !link_enabled || self.grace_deadline.is_some_and(|deadline| now >= deadline) {
            self.clear_grace();
        }
    }

    fn set_visible_with_policy(
        &mut self,
        visible: bool,
        link_enabled: bool,
        now: Instant,
        now_millis: u64,
    ) -> bool {
        self.link_auto_preview = link_enabled;
        if self.visible == visible {
            return false;
        }
        let mut grace_task_ids = HashSet::new();
        let mut grace_links = VecDeque::new();
        let mut grace_urls = HashSet::new();
        if !visible && link_enabled {
            // 仅接管当前本次打开已进入队列且属于最近复制窗口的少量热链接，禁止扫荡历史记录。
            let mut active_recent: Vec<_> = self
                .in_flight
                .iter()
                .filter(|(_, entry)| {
                    entry.epoch == self.epoch
                        && entry.revision == self.link_revision
                        && !entry.from_retry
                        && is_recent_link_record(&entry.record, now_millis)
                })
                .map(|(task_id, entry)| (*task_id, entry.record.clone(), entry.url.clone()))
                .collect();
            active_recent.sort_by(|a, b| b.1.time.cmp(&a.1.time).then_with(|| b.1.id.cmp(&a.1.id)));
            for (task_id, _, url) in active_recent.into_iter().take(RECENT_LINK_GRACE_MAX_LINKS) {
                grace_task_ids.insert(task_id);
                grace_urls.insert(url);
            }
            for record in &self.links {
                if grace_task_ids.len() + grace_links.len() >= RECENT_LINK_GRACE_MAX_LINKS {
                    break;
                }
                if !is_recent_link_record(record, now_millis) {
                    continue;
                }
                let url = link_url(&record.content);
                if url.is_empty() || !grace_urls.insert(url) {
                    continue;
                }
                grace_links.push_back(record.clone());
            }
        }

        self.visible = visible;
        self.epoch = self.epoch.wrapping_add(1);
        self.media_revision = self.media_revision.wrapping_add(1);
        self.link_revision = self.link_revision.wrapping_add(1);
        self.media = None;
        self.history_link_view = None;
        self.links.clear();
        self.link_retries.clear();
        self.link_rows.clear();
        self.link_update = None;
        self.active_urls.clear();
        self.pending_same_url.clear();
        if visible || (grace_task_ids.is_empty() && grace_links.is_empty()) {
            self.clear_grace();
        } else {
            self.grace_deadline = Some(now + RECENT_LINK_GRACE_DURATION);
            self.grace_task_ids = grace_task_ids;
            self.grace_links = grace_links;
        }
        true
    }

    fn available_visible_link_slot(&self) -> bool {
        self.in_flight.len() < MAX_IN_FLIGHT_BLOCKING_TASKS
            && self
                .in_flight
                .values()
                .filter(|entry| entry.epoch == self.epoch && entry.revision == self.link_revision)
                .count()
                < LINK_CONCURRENCY
    }

    fn take_ready_link_task_at(&mut self, now: Instant, link_enabled: bool) -> Option<LinkTask> {
        if !link_enabled {
            self.clear_grace();
            return None;
        }
        if self.in_flight.len() >= MAX_IN_FLIGHT_BLOCKING_TASKS {
            return None;
        }
        if !self.visible {
            self.expire_grace_at(now, link_enabled);
            let active_grace = self
                .in_flight
                .keys()
                .filter(|task_id| self.grace_task_ids.contains(task_id))
                .count();
            if active_grace >= LINK_CONCURRENCY {
                return None;
            }
            let record = self.grace_links.pop_front()?;
            let url = link_url(&record.content);
            if url.is_empty() {
                return None;
            }
            self.next_task_id = self.next_task_id.wrapping_add(1).max(1);
            let task_id = self.next_task_id;
            self.grace_task_ids.insert(task_id);
            self.in_flight.insert(
                task_id,
                InFlightLink {
                    epoch: self.epoch,
                    revision: self.link_revision,
                    url: url.clone(),
                    record: record.clone(),
                    from_retry: false,
                },
            );
            return Some(LinkTask {
                id: task_id,
                epoch: self.epoch,
                revision: self.link_revision,
                url,
                record,
                siblings: Vec::new(),
                from_retry: false,
                grace_deadline: self.grace_deadline,
            });
        }

        if !self.available_visible_link_slot() {
            return None;
        }
        let mut selected = None;
        while let Some(record) = self.links.pop_front() {
            let url = link_url(&record.content);
            if url.is_empty() {
                continue;
            }
            if self.active_urls.contains(&url) {
                self.pending_same_url
                    .entry(url)
                    .or_default()
                    .push_back(record);
                continue;
            }
            selected = Some((record, url, false));
            break;
        }
        if selected.is_none() {
            if let Some(pos) = self.link_retries.iter().position(|(retry_at, record)| {
                *retry_at <= now && !self.active_urls.contains(&link_url(&record.content))
            }) {
                let (_, record) = self.link_retries.remove(pos);
                let url = link_url(&record.content);
                if !url.is_empty() {
                    selected = Some((record, url, true));
                }
            }
        }
        let (record, url, from_retry) = selected?;
        self.next_task_id = self.next_task_id.wrapping_add(1).max(1);
        let task_id = self.next_task_id;
        self.active_urls.insert(url.clone());
        let siblings = self
            .link_rows
            .get(&url)
            .filter(|rows| rows.len() > 1)
            .cloned()
            .unwrap_or_default();
        self.in_flight.insert(
            task_id,
            InFlightLink {
                epoch: self.epoch,
                revision: self.link_revision,
                url: url.clone(),
                record: record.clone(),
                from_retry,
            },
        );
        Some(LinkTask {
            id: task_id,
            epoch: self.epoch,
            revision: self.link_revision,
            url,
            record,
            siblings,
            from_retry,
            grace_deadline: None,
        })
    }

    fn is_task_current_at(&self, task: &LinkTask, now: Instant) -> bool {
        if self.visible {
            self.epoch == task.epoch && self.link_revision == task.revision
        } else {
            self.grace_task_ids.contains(&task.id)
                && self.grace_deadline.is_some_and(|deadline| now < deadline)
        }
    }

    fn finish_link_task(&mut self, task: &LinkTask) {
        self.in_flight.remove(&task.id);
        self.grace_task_ids.remove(&task.id);
        if !self.visible && self.grace_links.is_empty() && self.grace_task_ids.is_empty() {
            self.grace_deadline = None;
        }
        if self.visible && self.epoch == task.epoch && self.link_revision == task.revision {
            self.active_urls.remove(&task.url);
            if let Some(siblings) = self.pending_same_url.remove(&task.url) {
                for record in siblings.into_iter().rev() {
                    self.links.push_front(record);
                }
            }
        }
    }

    fn next_link_wake_at(&self, now: Instant, link_enabled: bool) -> Option<Instant> {
        if !link_enabled {
            return None;
        }
        if !self.visible {
            return self.grace_deadline.filter(|deadline| *deadline > now);
        }
        if !self.available_visible_link_slot() {
            return None; // Completion notifies the scheduler when a slot opens.
        }
        self.link_retries
            .iter()
            .filter(|(_, record)| !self.active_urls.contains(&link_url(&record.content)))
            .map(|(retry_at, _)| *retry_at)
            .min()
    }

    fn mark_link_update(&mut self, url: &str) -> bool {
        // A completed image may survive an older search; refresh only a current view of that URL.
        if !self.visible || !self.link_rows.contains_key(url) {
            return false;
        }
        self.link_update = Some((self.epoch, self.link_revision));
        true
    }

    fn take_link_update(&mut self) -> Option<u64> {
        let (epoch, revision) = self.link_update.take()?;
        (self.visible && self.epoch == epoch && self.link_revision == revision).then_some(epoch)
    }
}

#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    started: AtomicBool,
    media_wake: Notify,
    link_wake: Notify,
    link_update_wake: Notify,
}

#[derive(Clone, Default)]
pub(crate) struct BackgroundResources(Arc<Inner>, Option<&'static str>);

#[cfg(all(target_os = "windows", feature = "winui"))]
#[derive(Clone, Copy)]
pub(crate) struct HistoryLinkScope {
    epoch: u64,
    revision: u64,
}

impl BackgroundResources {
    #[cfg(target_os = "macos")]
    pub(crate) fn native() -> Self {
        Self(Arc::default(), Some("native-clipboard-resources-updated"))
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn visible_at(&self, epoch: u64) -> bool {
        let state = self
            .0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.visible && state.epoch == epoch
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .epoch
    }

    pub(crate) fn set_visible(&self, visible: bool) {
        let now = Instant::now();
        let now_millis = crate::clipboard::current_timestamp_millis();
        let changed = {
            let mut state = self
                .0
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let link_enabled = state.link_auto_preview;
            state.set_visible_with_policy(visible, link_enabled, now, now_millis)
        };
        if !changed {
            return;
        }
        self.0.media_wake.notify_one();
        self.0.link_wake.notify_one();
    }

    #[cfg(test)]
    fn set_visible_with_policy(
        &self,
        visible: bool,
        link_enabled: bool,
        now: Instant,
        now_millis: u64,
    ) {
        let changed = self
            .0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .set_visible_with_policy(visible, link_enabled, now, now_millis);
        if !changed {
            return;
        }
        self.0.media_wake.notify_one();
        self.0.link_wake.notify_one();
    }

    pub(crate) fn select_history_link_view(
        &self,
        epoch: u64,
        request: u64,
        query: crate::history_views::HistoryQuery,
    ) {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !state.visible
            || state.epoch != epoch
            || state
                .history_link_view
                .as_ref()
                .is_some_and(|(previous, _)| *previous >= request)
        {
            return;
        }
        let changed = state.history_link_view.as_ref().map(|(_, query)| query) != Some(&query);
        state.history_link_view = Some((request, query));
        if changed {
            state.enqueue_links(std::iter::empty::<&Item>(), true);
        }
        drop(state);
        if changed {
            self.0.link_wake.notify_one();
        }
    }

    #[cfg(all(target_os = "windows", feature = "winui"))]
    pub(crate) fn update_link_preview_preference(&self, enabled: bool) {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if state.link_auto_preview == enabled {
            return;
        }
        state.link_auto_preview = enabled;
        state.clear_grace();
        state.enqueue_links(std::iter::empty::<&Item>(), true);
        drop(state);
        self.0.link_wake.notify_one();
    }

    /// A hot reveal can have retained rows without issuing a new query. Bind that
    /// view only if no query owns this epoch; a card cannot replace a newer view.
    #[cfg(all(target_os = "windows", feature = "winui"))]
    pub(crate) fn history_link_scope(
        &self,
        query: crate::history_views::HistoryQuery,
    ) -> Option<HistoryLinkScope> {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !state.visible
            || state
                .history_link_view
                .as_ref()
                .is_some_and(|(_, current)| *current != query)
        {
            return None;
        }
        state.history_link_view.get_or_insert((0, query));
        Some(HistoryLinkScope {
            epoch: state.epoch,
            revision: state.link_revision,
        })
    }

    #[cfg(all(target_os = "windows", feature = "winui"))]
    fn enqueue_scoped_link_refs(
        &self,
        items: &[&Item],
        scope: HistoryLinkScope,
        enabled: bool,
    ) -> Option<bool> {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !state.visible
            || state.epoch != scope.epoch
            || state.link_revision != scope.revision
            || !enabled
        {
            return None;
        }
        state.link_auto_preview = true;
        state.enqueue_links(items.iter().copied(), false);
        Some(!state.links.is_empty())
    }

    #[cfg(all(target_os = "windows", feature = "winui"))]
    pub(crate) fn submit_scoped_link_refs(
        &self,
        app: tauri::AppHandle,
        items: &[&Item],
        scope: HistoryLinkScope,
    ) -> bool {
        match self.enqueue_scoped_link_refs(items, scope, crate::config::get().link_auto_preview) {
            None => false,
            Some(has_work) => {
                if has_work {
                    self.start_workers(app);
                    self.0.link_wake.notify_one();
                }
                true
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn test_enqueue_links(&self, items: &[Item]) {
        self.0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .enqueue_links(items.iter(), false);
    }

    #[cfg(all(test, feature = "winui"))]
    pub(crate) fn test_pending_link_count(&self) -> usize {
        self.0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .links
            .len()
    }

    pub(crate) fn submit(
        &self,
        app: tauri::AppHandle,
        items: &[Item],
        epoch: u64,
        reset_links: bool,
    ) {
        self.submit_refs(app, &items.iter().collect::<Vec<_>>(), epoch, reset_links);
    }

    pub(crate) fn submit_refs(
        &self,
        app: tauri::AppHandle,
        items: &[&Item],
        epoch: u64,
        reset_links: bool,
    ) {
        #[cfg(target_os = "windows")]
        let images = unique(
            items
                .iter()
                .filter(|item| item.item_type == ItemType::Image)
                .map(|item| item.content.as_str()),
            6,
        );
        #[cfg(not(target_os = "windows"))]
        let images: Vec<String> = Vec::new();
        let link_enabled = crate::config::get().link_auto_preview;
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !state.visible || state.epoch != epoch {
            return;
        }
        state.link_auto_preview = link_enabled;
        state.media_revision = state.media_revision.wrapping_add(1);
        state.media = if images.is_empty() {
            None
        } else {
            Some(Batch {
                epoch,
                revision: state.media_revision,
                #[cfg(target_os = "windows")]
                queued_at: Instant::now(),
                values: images,
            })
        };
        if link_enabled {
            state.enqueue_links(items.iter().copied(), reset_links);
        } else {
            state.enqueue_links(std::iter::empty::<&Item>(), true);
        }
        let has_work = state.media.is_some() || !state.links.is_empty();
        drop(state);
        if has_work {
            self.start_workers(app);
        }
        self.0.media_wake.notify_one();
        self.0.link_wake.notify_one();
    }

    fn start_workers(&self, app: tauri::AppHandle) {
        if self.0.started.swap(true, Ordering::SeqCst) {
            return;
        }
        #[cfg(target_os = "windows")]
        {
            let service = self.clone();
            tauri::async_runtime::spawn(async move {
                service.clipboard_warm_loop().await;
            });
        }
        let service = self.clone();
        tauri::async_runtime::spawn(async move {
            service.link_loop().await;
        });
        let service = self.clone();
        tauri::async_runtime::spawn(async move {
            service.link_update_loop(app).await;
        });
    }

    fn current(&self, batch: &Batch, media: bool) -> bool {
        let state = self
            .0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.visible
            && state.epoch == batch.epoch
            && (if media {
                state.media_revision
            } else {
                state.link_revision
            }) == batch.revision
    }

    #[cfg(target_os = "windows")]
    async fn next_media(&self) -> Batch {
        loop {
            let notified = self.0.media_wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let batch = {
                let mut state = self
                    .0
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                state.media.take()
            };
            if let Some(batch) = batch {
                return batch;
            }
            notified.await;
        }
    }

    #[cfg(test)]
    fn link_current(&self, batch: &LinkBatch) -> bool {
        self.0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .link_current(batch)
    }

    #[cfg(test)]
    fn defer_rate_limited_link(
        &self,
        batch: &LinkBatch,
        record: crate::clipboard::LinkPreviewRecord,
        retry_at: Instant,
    ) {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !batch.retry && state.link_current(batch) {
            state.link_retries.push((retry_at, record));
            self.0.link_wake.notify_one();
        }
    }

    #[cfg(test)]
    async fn next_links(&self) -> LinkBatch {
        loop {
            let notified = self.0.link_wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let (batch, next_retry) = {
                let mut state = self
                    .0
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                let batch = state.take_link_batch();
                let next_retry = state
                    .link_retries
                    .iter()
                    .map(|(retry_at, _)| *retry_at)
                    .min();
                (batch, next_retry)
            };
            if let Some(batch) = batch {
                return batch;
            }
            if let Some(retry_at) = next_retry {
                tokio::select! {
                    _ = tokio::time::sleep_until(retry_at.into()) => {},
                    _ = notified => {},
                }
            } else {
                notified.await;
            }
        }
    }

    #[cfg(test)]
    fn link_record_updated(&self, url: &str) {
        let pending = self
            .0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .mark_link_update(url);
        if pending {
            self.0.link_update_wake.notify_one();
        }
    }

    async fn next_link_update(&self) -> u64 {
        loop {
            self.0.link_update_wake.notified().await;
            tokio::time::sleep(LINK_UPDATE_COALESCE).await;
            if let Some(epoch) = self
                .0
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take_link_update()
            {
                return epoch;
            }
        }
    }

    async fn link_update_loop(&self, app: tauri::AppHandle) {
        loop {
            let epoch = self.next_link_update().await;
            let payload = serde_json::json!({ "epoch": epoch });
            if let Some(event) = self.1 {
                let _ = app.emit(event, payload);
            } else {
                let _ = app.emit_to("clipboard", "clipboard-resources-updated", payload);
            }
        }
    }

    #[cfg(target_os = "windows")]
    async fn delay(&self, batch: &Batch, until: Instant) -> bool {
        loop {
            let notified = self.0.media_wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.current(batch, true) {
                return false;
            }
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return true;
            }
            tokio::select! {
                _ = tokio::time::sleep(remaining) => return self.current(batch, true),
                _ = notified => {},
            }
        }
    }

    #[cfg(target_os = "windows")]
    async fn clipboard_warm_loop(&self) {
        loop {
            let batch = self.next_media().await;
            if !self
                .delay(&batch, batch.queued_at + Duration::from_millis(2700))
                .await
            {
                continue;
            }
            // Preserve native clipboard-format warm work; display thumbnails are
            // created synchronously during capture, or on a foreground cache miss.
            for path in batch.values.iter().take(2) {
                if !self.current(&batch, true) {
                    break;
                }
                let path = path.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    crate::prewarm_image_clipboard_cache_path(&path)
                })
                .await;
            }
        }
    }

    fn task_current(&self, task: &LinkTask) -> bool {
        self.0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_task_current_at(task, Instant::now())
    }

    fn take_ready_link_tasks(&self, link_enabled: bool) -> (Vec<LinkTask>, Option<Instant>) {
        let now = Instant::now();
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut tasks = Vec::new();
        while let Some(task) = state.take_ready_link_task_at(now, link_enabled) {
            tasks.push(task);
        }
        let next_wake = state.next_link_wake_at(now, link_enabled);
        (tasks, next_wake)
    }

    fn expire_grace_if_needed(&self, link_enabled: bool) {
        self.0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .expire_grace_at(Instant::now(), link_enabled);
    }

    fn complete_link_task(&self, task: &LinkTask, outcome: LinkTaskOutcome) {
        let mut notify_update = false;
        {
            let mut state = self
                .0
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some((record, retry_at)) = outcome.rate_limited {
                if !task.from_retry
                    && task.grace_deadline.is_none()
                    && state.visible
                    && state.epoch == task.epoch
                    && state.link_revision == task.revision
                {
                    state.link_retries.push((retry_at, record));
                }
            }
            if let Some(ref url) = outcome.updated_url {
                if state.mark_link_update(url) {
                    notify_update = true;
                }
            }
            state.finish_link_task(task);
        }
        if notify_update {
            self.0.link_update_wake.notify_one();
        }
        self.0.link_wake.notify_one();
    }

    async fn link_loop(&self) {
        self.run_link_loop_with(
            || crate::config::get().link_auto_preview,
            |task, is_current| async move {
                let result = tokio::task::spawn_blocking(move || {
                    let grace_deadline = task.grace_deadline;
                    execute_link_task_with(task, is_current.as_ref(), |url| {
                        crate::clipboard::fetch_link_preview(
                            url,
                            is_current.as_ref(),
                            grace_deadline,
                        )
                    })
                })
                .await;
                match result {
                    Ok(Ok(outcome)) => outcome,
                    Ok(Err(error)) => {
                        log::warn!("link preview task failed: {error}");
                        LinkTaskOutcome::default()
                    }
                    Err(error) => {
                        log::warn!("link preview blocking task aborted: {error}");
                        LinkTaskOutcome::default()
                    }
                }
            },
        )
        .await;
    }

    async fn run_link_loop_with<E, F, Fut>(&self, is_enabled: E, execute: F)
    where
        E: Fn() -> bool + Send + Sync + 'static,
        F: Fn(LinkTask, Arc<dyn Fn() -> bool + Send + Sync>) -> Fut + Send + Sync + Clone + 'static,
        Fut: std::future::Future<Output = LinkTaskOutcome> + Send + 'static,
    {
        struct InFlightGuard {
            service: BackgroundResources,
            task: Option<LinkTask>,
        }
        impl Drop for InFlightGuard {
            fn drop(&mut self) {
                if let Some(task) = self.task.take() {
                    self.service
                        .complete_link_task(&task, LinkTaskOutcome::default());
                }
            }
        }

        let is_enabled = Arc::new(is_enabled);
        loop {
            let notified = self.0.link_wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let enabled = is_enabled();
            let (tasks, next_wake) = self.take_ready_link_tasks(enabled);
            for task in tasks {
                let service = self.clone();
                let execute = execute.clone();
                let is_enabled = Arc::clone(&is_enabled);
                let is_current: Arc<dyn Fn() -> bool + Send + Sync> = {
                    let service = service.clone();
                    let check_task = task.clone();
                    Arc::new(move || is_enabled() && service.task_current(&check_task))
                };
                let _ = tokio::spawn(async move {
                    let mut guard = InFlightGuard {
                        service: service.clone(),
                        task: Some(task.clone()),
                    };
                    let outcome = execute(task.clone(), is_current).await;
                    guard.task = None;
                    service.complete_link_task(&task, outcome);
                });
            }

            if let Some(deadline) = next_wake {
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline.into()) => {
                        self.expire_grace_if_needed(is_enabled());
                    }
                    _ = notified => {},
                }
            } else {
                notified.await;
            }
        }
    }
}

fn execute_link_task_with(
    task: LinkTask,
    is_current: &dyn Fn() -> bool,
    fetch: impl FnOnce(
        &str,
    ) -> Result<
        crate::clipboard::LinkPreviewUpdate,
        crate::preview_http::PreviewHttpError,
    >,
) -> Result<LinkTaskOutcome, String> {
    if !is_current() {
        return Ok(LinkTaskOutcome::default());
    }
    // Keep a reused or newly saved asset alive until its database reference is committed.
    let _cleanup = crate::auto_cleanup::pause();
    let local_day = chrono::Local::now().format("%Y-%m-%d").to_string();
    let now_millis = crate::clipboard::current_timestamp_millis();
    let (prepared, fetched) = match crate::clipboard::prepare_link_preview_task(
        &task.record,
        true,
        &local_day,
        now_millis,
        &task.siblings,
    )? {
        crate::clipboard::PreparedLinkTask::Skip { notify_url } => {
            return Ok(LinkTaskOutcome {
                updated_url: notify_url,
                rate_limited: None,
            });
        }
        crate::clipboard::PreparedLinkTask::CommitCached { prepared, update } => {
            (prepared, Ok(update))
        }
        crate::clipboard::PreparedLinkTask::Fetch(prepared) => {
            if !is_current() {
                return Ok(LinkTaskOutcome::default());
            }
            let fetched = fetch(&prepared.url);
            (prepared, fetched)
        }
    };
    match crate::clipboard::commit_link_preview_result(prepared, fetched, &local_day, is_current)? {
        crate::clipboard::LinkPreviewCommitOutcome::Updated(update) => Ok(LinkTaskOutcome {
            updated_url: Some(update.url),
            rate_limited: None,
        }),
        crate::clipboard::LinkPreviewCommitOutcome::RateLimited(record, retry_at) => {
            Ok(LinkTaskOutcome {
                updated_url: None,
                rate_limited: Some((record, retry_at)),
            })
        }
        crate::clipboard::LinkPreviewCommitOutcome::Unchanged
        | crate::clipboard::LinkPreviewCommitOutcome::Cancelled => Ok(LinkTaskOutcome::default()),
    }
}

fn unique<'a>(values: impl Iterator<Item = &'a str>, limit: usize) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .filter(|value| !value.is_empty() && seen.insert((*value).to_string()))
        .take(limit)
        .map(str::to_string)
        .collect()
}

pub(crate) fn set_visible(app: &tauri::AppHandle, visible: bool) {
    if let Some(service) = app.try_state::<BackgroundResources>() {
        service.set_visible(visible);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(id: usize) -> Item {
        Item {
            id,
            hash: format!("link-{id}"),
            content: format!("https://example.com/{id}"),
            item_type: ItemType::Link,
            preview_content: String::new(),
            text_content: String::new(),
            rich_html: String::new(),
            app_source: String::new(),
            source_metadata: Default::default(),
            app_icon_path: String::new(),
            title_color: String::new(),
            time: 1,
            search_index: 1,
            label: 0,
            pinned: false,
            pinned_at: 0,
            tags: Vec::new(),
        }
    }

    #[test]
    fn link_queue_drains_all_loaded_records_in_ten_item_batches() {
        let mut state = State {
            visible: true,
            ..Default::default()
        };
        state.enqueue_links(&(1..=26).map(link).collect::<Vec<_>>(), true);
        let batches = std::iter::from_fn(|| state.take_link_batch()).collect::<Vec<_>>();
        assert_eq!(
            batches
                .iter()
                .map(|batch| batch.records.len())
                .collect::<Vec<_>>(),
            [10, 10, 6]
        );
        assert_eq!(
            batches
                .iter()
                .flat_map(|batch| &batch.records)
                .map(|record| record.id)
                .collect::<Vec<_>>(),
            (1..=26).collect::<Vec<_>>()
        );
    }

    #[test]
    fn link_pagination_appends_without_cancelling_or_duplicating_existing_work() {
        let mut state = State {
            visible: true,
            ..Default::default()
        };
        state.enqueue_links(&(1..=12).map(link).collect::<Vec<_>>(), true);
        let first = state.take_link_batch().unwrap();
        state.enqueue_links(&(11..=23).map(link).collect::<Vec<_>>(), false);
        assert_eq!(first.revision, state.link_revision);
        let remaining = std::iter::from_fn(|| state.take_link_batch())
            .flat_map(|batch| batch.records)
            .map(|record| record.id)
            .collect::<Vec<_>>();
        assert_eq!(remaining, (11..=23).collect::<Vec<_>>());
        state.enqueue_links(&[link(1)], false);
        assert!(state.take_link_batch().is_none());
    }

    #[test]
    fn a_new_search_replaces_link_work_and_hiding_clears_the_queue() {
        let service = BackgroundResources::default();
        service.set_visible(true);
        let old = {
            let mut state = service.0.state.lock().unwrap();
            state.enqueue_links(&[link(1)], true);
            let old = state.take_link_batch().unwrap();
            state.enqueue_links(&[link(2)], true);
            assert_ne!(state.link_revision, old.revision);
            old
        };
        assert!(!service.link_current(&old));
        service.set_visible(false);
        assert!(service.0.state.lock().unwrap().take_link_batch().is_none());
        service.set_visible(true);
        assert!(!service.link_current(&old));
    }

    #[test]
    fn preview_refresh_of_the_same_view_keeps_active_and_pending_links() {
        let service = BackgroundResources::default();
        service.set_visible(true);
        let epoch = service.epoch();
        let query = crate::history_views::HistoryQuery {
            keywords: String::new(),
            label: "link".into(),
        };
        service.select_history_link_view(epoch, 1, query.clone());
        let active_batch = {
            let mut state = service.0.state.lock().unwrap();
            state.enqueue_links(&(1..=12).map(link).collect::<Vec<_>>(), false);
            state.take_link_batch().unwrap()
        };

        service.link_record_updated("https://example.com/1");
        service.select_history_link_view(epoch, 2, query.clone());

        assert!(
            service.link_current(&active_batch),
            "showing the first result must not cancel the current batch"
        );
        let remaining = {
            let mut state = service.0.state.lock().unwrap();
            state.enqueue_links(&[link(2), link(11)], false);
            state.take_link_batch().unwrap().records
        };
        assert_eq!(
            remaining.iter().map(|record| record.id).collect::<Vec<_>>(),
            [11, 12],
            "pending work must survive the refresh without duplicate requests"
        );
        let next_query = crate::history_views::HistoryQuery {
            keywords: "different".into(),
            ..query.clone()
        };
        service.select_history_link_view(epoch, 4, next_query.clone());
        assert!(!service.link_current(&active_batch));

        service.select_history_link_view(epoch, 3, query);
        let state = service.0.state.lock().unwrap();
        assert_eq!(state.history_link_view, Some((4, next_query)));
    }

    #[test]
    fn link_queue_does_not_accept_non_links_or_unsafe_destinations() {
        let mut state = State {
            visible: true,
            ..Default::default()
        };
        let mut text = link(1);
        text.item_type = ItemType::Text;
        let mut local = link(2);
        local.content = "https://127.0.0.1/secret".into();
        state.enqueue_links(&[text, local], true);
        assert!(state.take_link_batch().is_none());
    }

    #[test]
    fn link_queue_keeps_distinct_history_rows_for_the_same_url_across_pages() {
        let mut state = State {
            visible: true,
            ..Default::default()
        };
        let first = link(1);
        let mut second = link(2);
        second.content = format!(
            "{}||||||Saved title|||default-icon|||2000-01-01",
            first.content
        );
        state.enqueue_links(&[first.clone()], false);
        assert_eq!(state.take_link_batch().unwrap().records[0].id, 1);
        state.enqueue_links(&[first, second.clone()], false);
        let next = state
            .take_link_batch()
            .expect("a distinct history row must enter the queue");
        assert_eq!(next.records.len(), 1);
        assert_eq!(next.records[0].id, 2);
        state.enqueue_links(&[second], false);
        assert!(state.take_link_batch().is_none());
    }

    #[test]
    fn link_preview_cooldown_retries_once_without_blocking_ready_cards() {
        let service = BackgroundResources::default();
        service.set_visible(true);
        let now = Instant::now();
        let retry_at = now + Duration::from_secs(60);
        let epoch = service.epoch();
        let query = crate::history_views::HistoryQuery {
            keywords: "".into(),
            label: "".into(),
        };
        service.select_history_link_view(epoch, 1, query.clone());
        let first = {
            let mut state = service.0.state.lock().unwrap();
            state.enqueue_links(&[link(1)], false);
            state.take_link_batch_at(now).unwrap()
        };
        service.defer_rate_limited_link(&first, first.records[0].clone(), retry_at);

        service.select_history_link_view(epoch, 2, query);
        let retried = {
            let mut state = service.0.state.lock().unwrap();
            state.enqueue_links(&[link(1), link(2)], false);
            let other = state.take_link_batch_at(now).unwrap();
            assert_eq!(other.records[0].id, 2);
            assert!(state.take_link_batch_at(now).is_none());
            let retried = state.take_link_batch_at(retry_at).unwrap();
            assert_eq!(retried.records[0].id, 1);
            retried
        };
        service.defer_rate_limited_link(&retried, retried.records[0].clone(), retry_at);
        assert!(service
            .0
            .state
            .lock()
            .unwrap()
            .take_link_batch_at(retry_at)
            .is_none());
    }

    #[test]
    fn link_preview_cooldown_work_cannot_escape_an_old_view() {
        let service = BackgroundResources::default();
        service.set_visible(true);
        let now = Instant::now();
        let first = {
            let mut state = service.0.state.lock().unwrap();
            state.enqueue_links(&[link(1)], false);
            state.take_link_batch_at(now).unwrap()
        };
        service.defer_rate_limited_link(&first, first.records[0].clone(), now);
        service.set_visible(false);
        service.set_visible(true);
        service.defer_rate_limited_link(&first, first.records[0].clone(), now);
        assert!(service
            .0
            .state
            .lock()
            .unwrap()
            .take_link_batch_at(now)
            .is_none());
    }

    #[tokio::test]
    async fn link_preview_cooldown_wakes_without_a_new_view_request() {
        let service = BackgroundResources::default();
        service.set_visible(true);
        {
            let mut state = service.0.state.lock().unwrap();
            state.enqueue_links(&[link(1)], false);
        }
        let first = service.next_links().await;
        let retry_at = Instant::now() + Duration::from_millis(100);
        service.defer_rate_limited_link(&first, first.records[0].clone(), retry_at);
        let retried = tokio::time::timeout(Duration::from_secs(5), service.next_links())
            .await
            .expect("cooldown expiry should wake the background worker");
        assert!(Instant::now() >= retry_at);
        assert_eq!(retried.records[0].id, 1);
    }

    #[test]
    fn an_old_visibility_epoch_cannot_resume_after_hide_and_reopen() {
        let service = BackgroundResources::default();
        service.set_visible(true);
        let batch = {
            let state = service.0.state.lock().unwrap();
            Batch {
                epoch: state.epoch,
                revision: state.media_revision,
                #[cfg(target_os = "windows")]
                queued_at: Instant::now(),
                values: vec!["image.png".into()],
            }
        };
        assert!(service.current(&batch, true));
        service.set_visible(false);
        service.set_visible(true);
        assert!(!service.current(&batch, true));
        assert_ne!(service.epoch(), batch.epoch);
    }

    #[tokio::test]
    async fn link_progress_can_refresh_while_the_batch_is_still_in_flight() {
        let service = BackgroundResources::default();
        service.set_visible(true);
        let batch = {
            let mut state = service.0.state.lock().unwrap();
            state.enqueue_links(&[link(1), link(2)], true);
            state.take_link_batch().unwrap()
        };
        service.link_record_updated("https://example.com/1");
        let epoch = tokio::time::timeout(Duration::from_secs(5), service.next_link_update())
            .await
            .expect("a finished first record must not wait for the later batch records");
        assert_eq!(epoch, batch.epoch);
        assert!(service.link_current(&batch));
    }

    #[test]
    fn link_progress_coalesces_updates_and_rejects_superseded_search_notifications() {
        let mut state = State {
            visible: true,
            epoch: 7,
            ..Default::default()
        };
        state.enqueue_links(&[link(1), link(2)], true);
        assert!(state.mark_link_update("https://example.com/1"));
        assert!(state.mark_link_update("https://example.com/2"));
        assert_eq!(state.take_link_update(), Some(7));
        assert_eq!(state.take_link_update(), None);
        assert!(state.mark_link_update("https://example.com/1"));
        state.enqueue_links(&[link(3)], true);
        assert_eq!(state.take_link_update(), None);
        assert!(!state.mark_link_update("https://example.com/1"));
        assert!(state.mark_link_update("https://example.com/3"));
        assert_eq!(state.take_link_update(), Some(7));
    }

    #[test]
    fn late_link_completion_only_notifies_a_current_visible_view_of_that_url() {
        let service = BackgroundResources::default();
        service.set_visible(true);
        let old_epoch = service.epoch();
        service
            .0
            .state
            .lock()
            .unwrap()
            .enqueue_links(&[link(1)], true);
        service.link_record_updated("https://example.com/1");
        service.set_visible(false);
        service.link_record_updated("https://example.com/1");
        assert_eq!(service.0.state.lock().unwrap().take_link_update(), None);
        service.set_visible(true);
        service
            .0
            .state
            .lock()
            .unwrap()
            .enqueue_links(&[link(2)], true);
        service.link_record_updated("https://example.com/1");
        assert_eq!(service.0.state.lock().unwrap().take_link_update(), None);
        service
            .0
            .state
            .lock()
            .unwrap()
            .enqueue_links(&[link(1)], true);
        service.link_record_updated("https://example.com/1");
        let epoch = service.0.state.lock().unwrap().take_link_update().unwrap();
        assert_eq!(epoch, service.epoch());
        assert_ne!(epoch, old_epoch);
    }

    #[tokio::test]
    async fn streaming_link_loop_unblocks_fast_links_while_slow_link_is_in_flight() {
        let service = BackgroundResources::default();
        service.set_visible_with_policy(true, true, Instant::now(), 1_000_000);
        {
            let mut state = service.0.state.lock().unwrap();
            state.enqueue_links(&[link(1), link(2), link(3)], true);
        }

        let release_slow = Arc::new(Notify::new());
        let slow_started = Arc::new(Notify::new());
        let fast_notified = Arc::new(Mutex::new(Vec::<u64>::new()));

        let worker_service = service.clone();
        let release_for_exec = Arc::clone(&release_slow);
        let started_for_exec = Arc::clone(&slow_started);
        let loop_handle = tokio::spawn(async move {
            worker_service
                .run_link_loop_with(
                    || true,
                    move |task, _is_current| {
                        let release_for_exec = Arc::clone(&release_for_exec);
                        let started_for_exec = Arc::clone(&started_for_exec);
                        async move {
                            if task.record.id == 1 {
                                started_for_exec.notify_one();
                                release_for_exec.notified().await;
                                return LinkTaskOutcome::default();
                            }
                            LinkTaskOutcome {
                                updated_url: Some(task.url),
                                rate_limited: None,
                            }
                        }
                    },
                )
                .await;
        });

        tokio::time::timeout(Duration::from_secs(3), slow_started.notified())
            .await
            .expect("慢链接应第一时间开始抓取");

        // 此时慢链接（id=1）被挂起，后续快链接（id=2, id=3）必须在另一批并发槽位立刻完成并产出界面刷新信号。
        let updated_epoch =
            tokio::time::timeout(Duration::from_secs(3), service.next_link_update())
                .await
                .expect("慢链接挂起期间，同批快链接必须完成并立刻刷新界面");
        fast_notified.lock().unwrap().push(updated_epoch);

        release_slow.notify_one();
        tokio::time::sleep(Duration::from_millis(20)).await;
        loop_handle.abort();
        assert_eq!(fast_notified.lock().unwrap().len(), 1);
    }

    #[cfg(all(target_os = "windows", feature = "winui"))]
    #[test]
    fn scoped_winui_submissions_leave_media_intact_and_reject_old_views() {
        let service = BackgroundResources::default();
        let now = Instant::now();
        let original = crate::history_views::HistoryQuery {
            keywords: String::new(),
            label: String::new(),
        };
        let other = crate::history_views::HistoryQuery {
            keywords: "new search".into(),
            ..original.clone()
        };
        let item = link(1);
        assert!(service.history_link_scope(original.clone()).is_none());
        service.set_visible_with_policy(true, true, now, 100);
        let epoch = service.epoch();
        let first = service.history_link_scope(original.clone()).unwrap();
        {
            let mut state = service.0.state.lock().unwrap();
            state.media_revision = 7;
            state.media = Some(Batch {
                epoch,
                revision: 7,
                queued_at: now,
                values: vec!["image".into()],
            });
        }
        service.select_history_link_view(epoch, 1, original.clone());
        assert_eq!(
            service.enqueue_scoped_link_refs(&[&item], first, true),
            Some(true)
        );
        assert_eq!(
            service
                .0
                .state
                .lock()
                .unwrap()
                .media
                .as_ref()
                .unwrap()
                .revision,
            7
        );
        service.select_history_link_view(epoch, 2, other.clone());
        assert!(service.history_link_scope(original.clone()).is_none());
        assert_eq!(
            service.enqueue_scoped_link_refs(&[&item], first, true),
            None
        );
        let second = service.history_link_scope(other.clone()).unwrap();
        assert_eq!(
            service.enqueue_scoped_link_refs(&[&item], second, true),
            Some(true)
        );
        service.set_visible_with_policy(false, true, now, 100);
        service.set_visible_with_policy(true, true, now, 100);
        assert_eq!(
            service.enqueue_scoped_link_refs(&[&item], second, true),
            None
        );
        assert_eq!(service.test_pending_link_count(), 0);
        let reopened = service.history_link_scope(other.clone()).unwrap();
        assert_eq!(
            service.enqueue_scoped_link_refs(&[&item], reopened, true),
            Some(true)
        );
        service.update_link_preview_preference(false);
        service.update_link_preview_preference(true);
        assert_eq!(
            service.enqueue_scoped_link_refs(&[&item], reopened, true),
            None
        );
        let reenabled = service.history_link_scope(other).unwrap();
        assert_eq!(
            service.enqueue_scoped_link_refs(&[&item], reenabled, true),
            Some(true)
        );
    }

    #[test]
    fn background_link_fetch_holds_cleanup_guard_through_commit() {
        let _test_guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        let storage = root.path().to_string_lossy().into_owned();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(storage.clone());
        crate::config::save(crate::config::Config {
            storage_dir: storage,
            ..Default::default()
        });
        crate::clipboard::db::init();
        let mut item = link(1);
        item.time = crate::clipboard::current_timestamp_millis();
        crate::clipboard::db::db().execute(
            "INSERT INTO clipboard(id,hash,time,content,preview_content,item_type,search_index,source,title_color,icon) VALUES(?1,?2,?3,?4,?4,'Link',1,'','','')",
            rusqlite::params![item.id, item.hash, item.time, item.content],
        ).unwrap();
        let mut state = State {
            visible: true,
            ..Default::default()
        };
        state.enqueue_links([&item], false);
        let task = state.take_ready_link_task_at(Instant::now(), true).unwrap();
        let outcome = execute_link_task_with(task, &|| true, |url| {
            assert!(crate::auto_cleanup::run_once().unwrap().is_none());
            Ok(crate::clipboard::LinkPreviewUpdate {
                url: url.into(),
                title: "Preview title".into(),
                image_path: String::new(),
                image_kind: "default-icon".into(),
            })
        })
        .unwrap();
        assert_eq!(outcome.updated_url.as_deref(), Some(item.content.as_str()));
        assert!(crate::auto_cleanup::run_once().unwrap().is_some());
        crate::search::engine::shutdown_runtime_for_tests();
        crate::config::save(crate::config::Config::default());
    }

    #[test]
    fn expired_retry_waits_for_a_slot_or_its_active_url() {
        let service = BackgroundResources::default();
        let now = Instant::now();
        service.set_visible_with_policy(true, true, now, 100);
        let items: Vec<_> = (1..=5).map(link).collect();
        service.test_enqueue_links(&items);
        let (running, _) = service.take_ready_link_tasks(true);
        assert_eq!(running.len(), LINK_CONCURRENCY);
        {
            let mut state = service.0.state.lock().unwrap();
            state.links.clear();
            state.link_retries.push((now, running[0].record.clone()));
        }
        assert!(
            service.take_ready_link_tasks(true).1.is_none(),
            "full slots must wait for notification"
        );
        service.complete_link_task(&running[1], LinkTaskOutcome::default());
        assert!(
            service.take_ready_link_tasks(true).1.is_none(),
            "active URL must wait for notification"
        );
        assert!(
            service.take_ready_link_tasks(false).1.is_none(),
            "disabled scheduler must not arm a retry timer"
        );
        service.complete_link_task(&running[0], LinkTaskOutcome::default());
        let (retries, wake) = service.take_ready_link_tasks(true);
        assert_eq!(retries.len(), 1);
        assert!(retries[0].from_retry);
        assert!(wake.is_none());
    }

    #[test]
    fn hidden_clipboard_links_never_trigger_fetches_without_opening_panel() {
        let mut state = State::default();
        let now = Instant::now();
        let now_millis = 1_000_000_000;
        let mut recent = link(1);
        recent.time = now_millis;
        state.enqueue_links(&[recent], false);
        assert!(!state.set_visible_with_policy(false, true, now, now_millis));
        assert!(
            state.take_ready_link_task_at(now, true).is_none(),
            "从未打开面板时绝对不能偷跑后台链接请求"
        );
    }

    #[test]
    fn brief_open_and_close_grants_bounded_grace_for_recent_links_only() {
        let now = Instant::now();
        let now_millis = 1_000_000_000u64;
        let mut state = State::default();
        assert!(state.set_visible_with_policy(true, true, now, now_millis));

        let mut items = Vec::new();
        for id in 1..=4 {
            let mut item = link(id);
            item.time = now_millis - (id as u64) * 1000;
            items.push(item);
        }
        let mut old_item = link(5);
        old_item.time = now_millis - RECENT_LINK_GRACE_WINDOW_MILLIS - 10_000;
        items.push(old_item);
        state.enqueue_links(&items, true);

        // id=1 正在抓取，用户随即粘贴关闭（仅短暂打开后立即 set_visible(false)）。
        let in_flight_recent = state
            .take_ready_link_task_at(now, true)
            .expect("第 1 条最近复制链接应开始抓取");
        assert!(state.set_visible_with_policy(false, true, now, now_millis));

        // 正在抓的第 1 条近期链接在宽限窗口内保持有效；额外只保留 id=2, id=3（凑满最多 3 条）。
        assert!(state.is_task_current_at(&in_flight_recent, now + Duration::from_secs(1)));
        let grace2 = state
            .take_ready_link_task_at(now + Duration::from_secs(1), true)
            .expect("第 2 条近期链接应进入收起宽限抓取");
        assert_eq!(grace2.record.id, 2);
        let grace3 = state
            .take_ready_link_task_at(now + Duration::from_secs(1), true)
            .expect("第 3 条近期链接应进入收起宽限抓取");
        assert_eq!(grace3.record.id, 3);
        assert!(
            state
                .take_ready_link_task_at(now + Duration::from_secs(1), true)
                .is_none(),
            "超出配额的 id=4 与过时老记录 id=5 绝不能在收起后继续抓取"
        );

        // 超过宽限时长立刻失效。
        let expired = now + RECENT_LINK_GRACE_DURATION + Duration::from_millis(1);
        assert!(!state.is_task_current_at(&in_flight_recent, expired));
        assert!(state.take_ready_link_task_at(expired, true).is_none());

        // 若未到期前再次打开面板，旧宽限立刻清空，彻底让位新视图。
        let mut reopen_state = State::default();
        reopen_state.set_visible_with_policy(true, true, now, now_millis);
        reopen_state.enqueue_links(&items[..2], true);
        reopen_state.set_visible_with_policy(false, true, now, now_millis);
        reopen_state.set_visible_with_policy(true, true, now, now_millis);
        assert!(reopen_state.grace_links.is_empty());
        assert!(reopen_state.grace_deadline.is_none());
    }

    #[test]
    fn same_url_rows_in_flight_dedup_and_resume_sibling_without_duplicate_fetch() {
        let now = Instant::now();
        let mut state = State {
            visible: true,
            ..Default::default()
        };
        let row1 = link(1);
        let mut row2 = link(2);
        row2.content = row1.content.clone();
        let row3 = link(3);
        state.enqueue_links(&[row1, row2, row3], true);

        let task1 = state.take_ready_link_task_at(now, true).unwrap();
        assert_eq!(task1.record.id, 1);

        // 队头 row2 与在飞的 task1 同 URL，应先跳过 row2 去拉取不冲突的 row3。
        let task3 = state.take_ready_link_task_at(now, true).unwrap();
        assert_eq!(task3.record.id, 3);

        // task1 释放前不会重复抓取同 URL。
        assert!(state.take_ready_link_task_at(now, true).is_none());

        // task1 完成并移除后，被暂存的 row2 回到队头准备复用落库。
        state.finish_link_task(&task1);
        let task2 = state.take_ready_link_task_at(now, true).unwrap();
        assert_eq!(task2.record.id, 2);
    }
}
