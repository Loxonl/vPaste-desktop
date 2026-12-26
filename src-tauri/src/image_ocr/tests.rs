use super::*;

struct HistoryFixture(tempfile::TempDir);

impl HistoryFixture {
    fn path(&self) -> &std::path::Path {
        self.0.path()
    }
}

impl Drop for HistoryFixture {
    fn drop(&mut self) {
        engine::shutdown_runtime_for_tests();
    }
}

fn seed() -> HistoryFixture {
    let root = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().to_string_lossy().into_owned());
    config::save(config::Config::default());
    clipboard::db::init();
    HistoryFixture(root)
}

fn image(hash: &str) {
    clipboard::db::db().execute(
        "INSERT INTO clipboard(hash,time,content,preview_content,item_type,search_index,source,app_source,app_icon_path,title_color,label)
         VALUES(?1,1,'original-image.png','','Image',1,'original source','Browser','','',0)", [hash],
    ).unwrap();
}

fn job(hash: &str) -> Job {
    let mut connection = clipboard::db::db();
    enqueue(&mut connection, hash, true, false).unwrap();
    take_job(&mut connection, true).unwrap().unwrap()
}

#[test]
fn new_and_old_configurations_enable_automatic_recognition_by_default() {
    assert!(config::Config::default().image_ocr_enabled);
    assert_eq!(
        config::Config::default().image_ocr_engine,
        config::ImageOcrEngine::System
    );
    let mut saved = serde_json::to_value(config::Config::default()).unwrap();
    saved.as_object_mut().unwrap().remove("image_ocr_enabled");
    assert!(
        serde_json::from_value::<config::Config>(saved)
            .unwrap()
            .image_ocr_enabled
    );
}

#[test]
fn existing_images_are_untouched_until_requested_and_disabled_auto_work_is_paused() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let _root = seed();
    image("old");
    image("new");
    let mut connection = clipboard::db::db();
    assert!(take_job(&mut connection, true).unwrap().is_none());
    enqueue(&mut connection, "new", false, false).unwrap();
    assert!(take_job(&mut connection, false).unwrap().is_none());
    enqueue(&mut connection, "old", true, false).unwrap();
    assert_eq!(
        take_job(&mut connection, false).unwrap().unwrap().hash,
        "old"
    );
    assert_eq!(
        take_job(&mut connection, true).unwrap().unwrap().hash,
        "new"
    );
}

#[test]
fn opening_a_paused_automatic_job_promotes_it_to_manual_without_duplicating_work() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let _root = seed();
    image("image");
    let mut connection = clipboard::db::db();
    enqueue(&mut connection, "image", false, false).unwrap();
    enqueue(&mut connection, "image", true, false).unwrap();
    let first = take_job(&mut connection, false).unwrap().unwrap();
    assert_eq!(
        enqueue(&mut connection, "image", true, true)
            .unwrap()
            .status,
        "running"
    );
    assert!(take_job(&mut connection, true).unwrap().is_none());
    finish(&first, Ok("recognized".into())).unwrap();
}

#[test]
fn ocr_completion_keeps_pin_rank_in_pending_search() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let _root = seed();
    image("older");
    image("newer");
    clipboard::set_pin("older", true).unwrap();
    clipboard::rebuild_search_index().unwrap();
    for hash in ["newer", "older"] {
        assert!(finish(&job(hash), Ok("invoice".into())).unwrap());
    }
    assert_eq!(
        engine::search_page("invoice", 0, 2).unwrap().hashes,
        ["older", "newer"]
    );
}

#[test]
fn ocr_is_searchable_in_all_and_image_filters_and_survives_rebuild_without_changing_original() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let _root = seed();
    image("image");
    clipboard::set_favorite("image", true).unwrap();
    let tag = clipboard::create_tag("Keep").unwrap();
    clipboard::assign_tag("image", tag.id).unwrap();
    clipboard::rebuild_search_index().unwrap();
    let job = job("image");
    assert!(finish(&job, Ok("发票编号 invoice 2048".into())).unwrap());
    let current = record(&clipboard::db::db(), "image").unwrap();
    assert_eq!(current.status, "complete");
    for filter in ["__all", r#"__filter:{"item_type":"Image"}"#] {
        let results = clipboard::search("invoice", 0, 0, 36, filter).unwrap();
        assert_eq!(results.list.len(), 1);
        assert_eq!(results.list[0].item_type, clipboard::item::ItemType::Image);
        assert_eq!(results.list[0].content, "original-image.png");
        assert_eq!(results.list[0].time, 1);
        assert_eq!(results.list[0].label, 1);
        assert_eq!(results.list[0].tags[0].name, "Keep");
    }
    assert!(
        clipboard::search("invoice", 0, 0, 36, r#"__filter:{"item_type":"Text"}"#)
            .unwrap()
            .list
            .is_empty()
    );
    clipboard::rebuild_search_index().unwrap();
    assert_eq!(
        clipboard::search("发票", 0, 0, 36, "__all")
            .unwrap()
            .list
            .len(),
        1
    );
    assert_eq!(
        clipboard::db::db()
            .query_row("SELECT count(*) FROM clipboard", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn copying_an_already_recognized_image_reuses_cache_and_keeps_ocr_in_search() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let root = seed();
    let path = root.path().join("sample.png");
    image::RgbaImage::from_pixel(100, 60, image::Rgba([255, 255, 255, 255]))
        .save(&path)
        .unwrap();
    let bytes = std::fs::read(path).unwrap();
    let hash =
        clipboard::capture_image_with_text_and_app(&bytes, "", "Browser", "", false).unwrap();
    clipboard::rebuild_search_index().unwrap();
    let job = job(&hash);
    assert!(finish(&job, Ok("cached needle".into())).unwrap());
    assert_eq!(
        clipboard::capture_image_with_text_and_app(&bytes, "", "Browser", "", false).unwrap(),
        hash
    );
    assert_eq!(
        record(&clipboard::db::db(), &hash).unwrap().status,
        "complete"
    );
    assert!(take_job(&mut clipboard::db::db(), true).unwrap().is_none());
    assert_eq!(
        clipboard::search("cached needle", 0, 0, 36, "__all")
            .unwrap()
            .list
            .len(),
        1
    );
}

#[test]
fn capture_with_automatic_recognition_disabled_still_saves_images_and_allows_manual_ocr() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let root = seed();
    config::update(|config| config.image_ocr_enabled = false);
    let path = root.path().join("sample.png");
    image::RgbaImage::from_pixel(100, 60, image::Rgba([255, 255, 255, 255]))
        .save(&path)
        .unwrap();
    let bytes = std::fs::read(path).unwrap();
    let hash =
        clipboard::capture_image_with_text_and_app(&bytes, "", "Browser", "", false).unwrap();
    let mut connection = clipboard::db::db();
    assert_eq!(record(&connection, &hash).unwrap().status, "unrecognized");
    assert!(take_job(&mut connection, true).unwrap().is_none());
    enqueue(&mut connection, &hash, true, false).unwrap();
    assert_eq!(
        take_job(&mut connection, false).unwrap().unwrap().hash,
        hash
    );
    config::save(config::Config::default());
}

#[test]
fn deletion_during_recognition_cannot_resurrect_ocr_or_a_recreated_image() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let _root = seed();
    image("image");
    let old_job = job("image");
    clipboard::delete_by_hash("image").unwrap();
    assert_eq!(
        clipboard::db::db()
            .query_row("SELECT count(*) FROM image_ocr", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    image("image");
    let new_job = job("image");
    assert!(!finish(&old_job, Ok("stale".into())).unwrap());
    assert!(finish(&new_job, Ok("current".into())).unwrap());
    assert_eq!(cached_text("image"), "current");
}

#[test]
fn retry_updates_search_and_failure_preserves_previous_text_for_copy_and_search() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let _root = seed();
    image("image");
    clipboard::rebuild_search_index().unwrap();
    finish(&job("image"), Ok("before needle".into())).unwrap();
    let mut connection = clipboard::db::db();
    enqueue(&mut connection, "image", true, true).unwrap();
    let retry = take_job(&mut connection, true).unwrap().unwrap();
    drop(connection);
    finish(&retry, Ok("after replacement".into())).unwrap();
    assert!(clipboard::search("before", 0, 0, 36, "__all")
        .unwrap()
        .list
        .is_empty());
    assert_eq!(
        clipboard::search("replacement", 0, 0, 36, "__all")
            .unwrap()
            .list
            .len(),
        1
    );
    let mut connection = clipboard::db::db();
    enqueue(&mut connection, "image", true, true).unwrap();
    let retry = take_job(&mut connection, true).unwrap().unwrap();
    drop(connection);
    finish(&retry, Err(OcrError::LanguageUnavailable)).unwrap();
    let current = record(&clipboard::db::db(), "image").unwrap();
    assert_eq!(current.error, Some(OcrError::LanguageUnavailable));
    assert_eq!(current.text, "after replacement");
}

#[test]
fn empty_results_and_errors_are_cached_without_automatic_retry_loops() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let _root = seed();
    image("empty");
    image("failed");
    finish(&job("empty"), Ok(" \n".into())).unwrap();
    finish(&job("failed"), Err(OcrError::Timeout)).unwrap();
    let mut connection = clipboard::db::db();
    assert_eq!(
        enqueue(&mut connection, "empty", false, false)
            .unwrap()
            .status,
        "empty"
    );
    assert_eq!(
        enqueue(&mut connection, "failed", false, false)
            .unwrap()
            .error,
        Some(OcrError::Timeout)
    );
    assert!(take_job(&mut connection, true).unwrap().is_none());
}

#[test]
fn storage_switch_discards_inflight_results_and_clear_images_removes_ocr() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let root = seed();
    image("image");
    let old_job = job("image");
    let other = root.path().join("other");
    std::fs::create_dir(&other).unwrap();
    config::update(|config| config.storage_dir = other.to_string_lossy().into_owned());
    clipboard::db::init();
    image("image");
    let new_job = job("image");
    assert!(!finish(&old_job, Ok("wrong storage".into())).unwrap());
    assert!(finish(&new_job, Ok("right storage".into())).unwrap());
    clipboard::db::clear_images().unwrap();
    assert_eq!(
        clipboard::db::db()
            .query_row("SELECT count(*) FROM image_ocr", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    config::save(config::Config::default());
    resume_requested_jobs();
    assert_eq!(
        record(&clipboard::db::db(), "image").unwrap().status,
        "pending"
    );
    let resumed = take_job(&mut clipboard::db::db(), true).unwrap().unwrap();
    assert!(finish(&resumed, Ok("resumed original storage".into())).unwrap());
    assert_eq!(cached_text("image"), "resumed original storage");
}

#[test]
fn text_items_and_unknown_hashes_cannot_be_submitted_for_image_recognition() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let _root = seed();
    clipboard::db::db()
        .execute(
            "INSERT INTO clipboard(hash,time,content,item_type) VALUES('text',1,'body','Text')",
            [],
        )
        .unwrap();
    let mut connection = clipboard::db::db();
    assert!(enqueue(&mut connection, "text", true, false).is_err());
    assert!(enqueue(&mut connection, "missing", true, false).is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn macos_ocr_refreshes_legacy_results_lazily_and_reuses_corrected_results() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let _root = seed();
    image("legacy");
    image("untouched");
    let mut connection = clipboard::db::db();
    connection.execute(
        "INSERT INTO image_ocr(hash,clipboard_id,status,text,manual,requested_at,request_id)
         SELECT hash,id,'complete','old fast-model output',0,1,1 FROM clipboard WHERE hash='legacy'",
        [],
    ).unwrap();
    assert_eq!(
        record(&connection, "legacy").unwrap().status,
        "unrecognized"
    );
    let requested = enqueue(&mut connection, "legacy", true, false).unwrap();
    assert_eq!(requested.status, "pending");
    assert!(requested.text.is_empty());
    let corrected = take_job(&mut connection, false).unwrap().unwrap();
    drop(connection);
    assert!(finish(&corrected, Ok("图片文字识别 Invoice 2048".into())).unwrap());
    let mut connection = clipboard::db::db();
    assert_eq!(
        enqueue(&mut connection, "legacy", true, false)
            .unwrap()
            .status,
        "complete"
    );
    assert!(take_job(&mut connection, true).unwrap().is_none());
    assert_eq!(
        record(&connection, "untouched").unwrap().status,
        "unrecognized"
    );
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM image_ocr", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn macos_ocr_cache_version_migration_preserves_existing_rows_and_is_idempotent() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE clipboard(id INTEGER PRIMARY KEY,hash TEXT);
         CREATE TABLE image_ocr(hash TEXT PRIMARY KEY NOT NULL,clipboard_id INTEGER NOT NULL,
         status TEXT NOT NULL,text TEXT NOT NULL DEFAULT '',error TEXT,
         manual INTEGER NOT NULL DEFAULT 0,requested_at INTEGER NOT NULL,request_id INTEGER NOT NULL) STRICT;
         INSERT INTO image_ocr VALUES('legacy',1,'complete','original cache',NULL,0,1,1);",
    ).unwrap();
    init_schema(&connection).unwrap();
    init_schema(&connection).unwrap();
    let row = connection
        .query_row(
            "SELECT text,engine_version,status FROM image_ocr WHERE hash='legacy'",
            [],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(row, ("original cache".into(), 0, "complete".into()));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_ocr_resumes_pending_legacy_jobs_with_the_new_engine_version() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let _root = seed();
    image("pending");
    let mut connection = clipboard::db::db();
    connection
        .execute(
            "INSERT INTO image_ocr(hash,clipboard_id,status,text,manual,requested_at,request_id)
         SELECT hash,id,'pending','legacy text',0,1,1 FROM clipboard WHERE hash='pending'",
            [],
        )
        .unwrap();
    let pending = take_job(&mut connection, true).unwrap().unwrap();
    let running = record(&connection, "pending").unwrap();
    assert_eq!(running.status, "running");
    assert!(running.text.is_empty());
    drop(connection);
    assert!(finish(&pending, Ok("重新识别完成".into())).unwrap());
    assert_eq!(
        record(&clipboard::db::db(), "pending").unwrap().text,
        "重新识别完成"
    );
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn engine_switch_preserves_search_and_only_updates_requested_images() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let _root = seed();
    if !models::supported() {
        config::update(|c| c.image_ocr_engine = config::ImageOcrEngine::LocalPpocrV5);
        assert_eq!(version(), ENGINE_VERSION);
        config::save(config::Config::default());
        return;
    }
    image("old");
    image("untouched");
    image("new");
    clipboard::rebuild_search_index().unwrap();
    finish(&job("old"), Ok("original needle".into())).unwrap();
    finish(&job("untouched"), Ok("untouched needle".into())).unwrap();
    config::update(|c| c.image_ocr_engine = config::ImageOcrEngine::LocalPpocrV5);
    let mut connection = clipboard::db::db();
    // 切换引擎本身绝不在后台自动批量重跑历史老图片，原有搜索索引继续保留。
    assert!(take_job(&mut connection, true).unwrap().is_none());
    assert_eq!(
        clipboard::search("untouched needle", 0, 0, 36, "__all")
            .unwrap()
            .list
            .len(),
        1
    );

    // 手动触发识别旧引擎缓存图片（force = false）时，自动用当前启用的新引擎重新入队，
    // 且识别完成前不把旧引擎过期文本直接返回给 UI 展示。
    let queued = enqueue(&mut connection, "old", true, false).unwrap();
    assert_eq!(queued.status, "pending");
    assert!(queued.text.is_empty());
    let rerun = take_job(&mut connection, false).unwrap().unwrap();
    assert_eq!(rerun.hash, "old");
    assert_eq!(rerun.version, 100);
    let running = record(&connection, "old").unwrap();
    assert_eq!(running.status, "running");
    assert!(running.text.is_empty());
    drop(connection);

    // 若重识别失败，正常记录错误并保留原历史搜索文本；用户仍可再次触发重试。
    finish(&rerun, Err(OcrError::ModelUnavailable)).unwrap();
    let failed = record(&clipboard::db::db(), "old").unwrap();
    assert_eq!(failed.status, "failed");
    assert_eq!(failed.error, Some(OcrError::ModelUnavailable));
    assert!(failed.stale_engine);
    assert_eq!(failed.text, "original needle");
    assert_eq!(
        clipboard::search("original needle", 0, 0, 36, "__all")
            .unwrap()
            .list
            .len(),
        1
    );

    // 再次手动识别并成功完成：写入新文本、更新 engine_version 并刷新 Tantivy 搜索索引。
    let mut connection = clipboard::db::db();
    let retry_queued = enqueue(&mut connection, "old", true, false).unwrap();
    assert_eq!(retry_queued.status, "pending");
    assert!(retry_queued.text.is_empty());
    let retry = take_job(&mut connection, false).unwrap().unwrap();
    assert_eq!(retry.version, 100);
    drop(connection);
    finish(&retry, Ok("ppocr fresh text".into())).unwrap();
    let updated = record(&clipboard::db::db(), "old").unwrap();
    assert_eq!(updated.status, "complete");
    assert_eq!(updated.text, "ppocr fresh text");
    assert!(!updated.stale_engine);
    assert_eq!(updated.engine, config::ImageOcrEngine::LocalPpocrV5);
    assert_eq!(updated.record_engine, config::ImageOcrEngine::LocalPpocrV5);
    assert!(clipboard::search("original needle", 0, 0, 36, "__all")
        .unwrap()
        .list
        .is_empty());
    assert_eq!(
        clipboard::search("ppocr fresh text", 0, 0, 36, "__all")
            .unwrap()
            .list
            .len(),
        1
    );

    // 未被手动点击的历史图片仍未被后台重跑，新捕获图片自动用新引擎识别。
    captured("new");
    let mut connection = clipboard::db::db();
    let fresh = take_job(&mut connection, true).unwrap().unwrap();
    assert_eq!(fresh.hash, "new");
    assert_eq!(fresh.version, 100);
    drop(connection);
    finish(&fresh, Ok("local recognition".into())).unwrap();
    assert!(!record(&clipboard::db::db(), "new").unwrap().stale_engine);
    assert!(take_job(&mut clipboard::db::db(), true).unwrap().is_none());

    // 切回系统引擎后，手动识别先前由 PP-OCRv5 识别的图片同样自动以系统引擎（ENGINE_VERSION）重识别。
    config::update(|c| c.image_ocr_engine = config::ImageOcrEngine::System);
    let mut connection = clipboard::db::db();
    assert!(take_job(&mut connection, true).unwrap().is_none());
    let back_to_system = enqueue(&mut connection, "old", true, false).unwrap();
    assert_eq!(back_to_system.status, "pending");
    assert!(back_to_system.text.is_empty());
    let system_job = take_job(&mut connection, false).unwrap().unwrap();
    assert_eq!(system_job.hash, "old");
    assert_eq!(system_job.version, ENGINE_VERSION);
    drop(connection);
    finish(&system_job, Ok("system re-recognized".into())).unwrap();
    let system_updated = record(&clipboard::db::db(), "old").unwrap();
    assert_eq!(system_updated.status, "complete");
    assert_eq!(system_updated.text, "system re-recognized");
    assert!(!system_updated.stale_engine);
    // A switch while the old worker is running must not publish its late result.
    let mut connection = clipboard::db::db();
    enqueue(&mut connection, "old", true, true).unwrap();
    let late = take_job(&mut connection, false).unwrap().unwrap();
    config::update(|c| c.image_ocr_engine = config::ImageOcrEngine::LocalPpocrV5);
    assert!(!finish(&late, Ok("late result".into())).unwrap());
    let replacement = take_job(&mut connection, false).unwrap().unwrap();
    assert_eq!(replacement.version, 100);
    config::save(config::Config::default());
}

#[test]
fn ocr_completion_log_includes_error_variant_and_never_logs_user_text() {
    let ok_log = format_ocr_completion_log(1234, &Ok("secret invoice 2048".into()));
    assert!(ok_log.contains("elapsed_ms=1234"), "{ok_log}");
    assert!(ok_log.contains("success=true"), "{ok_log}");
    assert!(!ok_log.contains("secret"), "{ok_log}");
    assert!(!ok_log.contains("invoice"), "{ok_log}");

    for (error, expected) in [
        (OcrError::Timeout, "error=Timeout"),
        (OcrError::Failed, "error=Failed"),
        (OcrError::ResourceLimit, "error=ResourceLimit"),
        (OcrError::LanguageUnavailable, "error=LanguageUnavailable"),
        (OcrError::ModelUnavailable, "error=ModelUnavailable"),
        (OcrError::Unsupported, "error=Unsupported"),
    ] {
        let err_log = format_ocr_completion_log(60010, &Err(error));
        assert!(err_log.contains("elapsed_ms=60010"), "{err_log}");
        assert!(err_log.contains("success=false"), "{err_log}");
        assert!(err_log.contains(expected), "{err_log}");
    }
}

#[test]
fn macos_warmup_gating_requires_macos_vision_and_normal_runtime_mode() {
    assert!(should_run_macos_warmup(
        true,
        true,
        config::ImageOcrEngine::System,
        false,
        false
    ));
    assert!(!should_run_macos_warmup(
        false,
        true,
        config::ImageOcrEngine::System,
        false,
        false
    ));
    assert!(!should_run_macos_warmup(
        true,
        false,
        config::ImageOcrEngine::System,
        false,
        false
    ));
    assert!(!should_run_macos_warmup(
        true,
        true,
        config::ImageOcrEngine::LocalPpocrV5,
        false,
        false
    ));
    assert!(!should_run_macos_warmup(
        true,
        true,
        config::ImageOcrEngine::System,
        true,
        false
    ));
    assert!(!should_run_macos_warmup(
        true,
        true,
        config::ImageOcrEngine::System,
        false,
        true
    ));
}

#[test]
fn macos_warmup_state_runs_once_after_delay_and_cancels_after_real_ocr() {
    let start = Instant::now();
    let delay = Duration::from_secs(5);

    let mut pending = MacosWarmupState::new(true, start, delay);
    assert_eq!(pending.next_wait(start), Some(delay));
    assert!(!pending.take_if_due(start));
    assert!(!pending.take_if_due(start + Duration::from_secs(4)));
    assert_eq!(pending.next_wait(start + delay), Some(Duration::ZERO));
    assert!(pending.take_if_due(start + delay));
    assert!(!pending.take_if_due(start + delay + Duration::from_secs(1)));
    assert_eq!(pending.next_wait(start + delay), None);

    let mut cancelled = MacosWarmupState::new(true, start, delay);
    cancelled.mark_warmed_up();
    assert_eq!(cancelled.next_wait(start), None);
    assert!(!cancelled.take_if_due(start + delay));

    let mut disabled = MacosWarmupState::new(false, start, delay);
    assert_eq!(disabled.next_wait(start), None);
    assert!(!disabled.take_if_due(start + delay));
}

#[test]
fn worker_execution_serializes_concurrent_warmup_and_ocr_requests() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    };

    let active = Arc::new(AtomicUsize::new(0));
    let max_active = Arc::new(AtomicUsize::new(0));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();

    let first_active = Arc::clone(&active);
    let first_max = Arc::clone(&max_active);
    let first = std::thread::spawn(move || {
        run_serialized_worker(|| {
            let current = first_active.fetch_add(1, Ordering::SeqCst) + 1;
            first_max.fetch_max(current, Ordering::SeqCst);
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            first_active.fetch_sub(1, Ordering::SeqCst);
        });
    });

    entered_rx.recv().unwrap();

    let second_active = Arc::clone(&active);
    let second_max = Arc::clone(&max_active);
    let second_started = Arc::new(AtomicBool::new(false));
    let second_started_clone = Arc::clone(&second_started);
    let second = std::thread::spawn(move || {
        run_serialized_worker(|| {
            second_started_clone.store(true, Ordering::SeqCst);
            let current = second_active.fetch_add(1, Ordering::SeqCst) + 1;
            second_max.fetch_max(current, Ordering::SeqCst);
            second_active.fetch_sub(1, Ordering::SeqCst);
        });
    });

    std::thread::sleep(Duration::from_millis(50));
    assert!(!second_started.load(Ordering::SeqCst));

    release_tx.send(()).unwrap();
    first.join().unwrap();
    second.join().unwrap();

    assert!(second_started.load(Ordering::SeqCst));
    assert_eq!(max_active.load(Ordering::SeqCst), 1);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_warmup_synthetic_image_is_tiny_valid_and_does_not_touch_clipboard_db() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let _root = seed();
    let file = create_macos_warmup_image().unwrap();
    let prepared = worker::prepare_image(file.path()).unwrap();
    assert_eq!(prepared.dimensions(), (64, 32));
    assert_eq!(
        clipboard::db::db()
            .query_row("SELECT count(*) FROM clipboard", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        clipboard::db::db()
            .query_row("SELECT count(*) FROM image_ocr", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
