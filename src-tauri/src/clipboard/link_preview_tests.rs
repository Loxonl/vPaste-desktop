use super::*;
use rusqlite::params;

fn request_budget() -> PreviewRequestBudget<'static> {
    PreviewRequestBudget::new(Instant::now() + LINK_PREVIEW_TOTAL_BUDGET, &|| true)
}

fn test_store() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().to_string_lossy().into_owned());
    crate::config::save(crate::config::Config {
        storage_dir: root.path().to_string_lossy().into_owned(),
        ..Default::default()
    });
    db::init();
    root
}

fn finish_store() {
    engine::shutdown_runtime_for_tests();
    crate::config::save(crate::config::Config::default());
}

#[test]
fn inline_png_icon_is_cached_without_a_network_request() {
    let (path, bytes) = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = test_store();
        let client = preview_http_client("inline-icon-test", 1, false).unwrap();
        let source = include_bytes!("../../icons/32x32.png");
        let uri = format!(
            "data:image/png;base64,{}",
            general_purpose::STANDARD.encode(source)
        );
        let path = fetch_preview_image(
            &client,
            &reqwest::Url::parse("https://example.com/login").unwrap(),
            &uri,
            &request_budget(),
        )
        .unwrap();
        let bytes = fs::read(&path).unwrap_or_default();
        finish_store();
        (path, bytes)
    };
    assert!(
        !path.is_empty(),
        "a valid embedded favicon must not be discarded as a non-HTTPS URL"
    );
    assert_eq!(bytes, include_bytes!("../../icons/32x32.png"));
}

#[test]
fn inline_icon_rejects_html_svg_invalid_and_mislabeled_payloads() {
    let client = preview_http_client("inline-icon-test", 1, false).unwrap();
    let base = reqwest::Url::parse("https://example.com/").unwrap();
    for uri in [
        "data:text/html;base64,PGh0bWw+PC9odG1sPg==".to_string(),
        "data:image/png;base64,PGh0bWw+PC9odG1sPg==".to_string(),
        "data:image/svg+xml;base64,PHN2Zy8+".to_string(),
        "data:image/png;base64,not-base64!".to_string(),
        format!(
            "data:image/jpeg;base64,{}",
            general_purpose::STANDARD.encode(include_bytes!("../../icons/32x32.png"))
        ),
        format!("data:image/png;base64,{}", "A".repeat(8 * 1024 * 1024)),
    ] {
        assert!(fetch_preview_image(&client, &base, &uri, &request_budget())
            .unwrap()
            .is_empty());
    }
}

#[test]
fn preview_image_response_stops_reading_at_the_existing_size_limit() {
    let max_bytes = 5 * 1024 * 1024;
    let mut body = std::io::Cursor::new(vec![1; max_bytes + 4096]);
    assert!(read_preview_image_bytes(&mut body).unwrap().is_none());
    assert_eq!(body.position() as usize, max_bytes + 1);
    assert_eq!(
        read_preview_image_bytes(&[1, 2, 3][..]).unwrap().as_deref(),
        Some(&[1, 2, 3][..])
    );
    assert!(read_preview_image_bytes(&[][..]).unwrap().is_none());
    assert!(read_preview_image_bytes(&vec![1; max_bytes][..])
        .unwrap()
        .is_some());
}

#[test]
fn a_failed_attempt_is_also_fresh_for_its_recorded_day() {
    let record = LinkPreviewRecord {
        id: 1,
        hash: "failed-preview".into(),
        time: 1,
        content: "https://example.com||||||example.com|||request-failed|||2026-10-29".into(),
    };
    assert!(link_preview_is_fresh_for_day(&record, "2026-10-29"));
    assert!(!link_preview_is_fresh_for_day(&record, "2026-10-30"));
}

#[test]
fn lookup_can_find_a_link_behind_five_hundred_newer_records() {
    let found = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = test_store();
        for index in 0..=501 {
            db().execute(
                "insert into clipboard(hash,time,content,item_type,search_index) values(?1,?2,?3,'Link',1)",
                params![format!("link-{index}"), index + 1, format!("https://example.com/{index}")],
            ).unwrap();
        }
        let found = find_link_record_for_preview("https://example.com/0")
            .unwrap()
            .map(|record| record.id);
        finish_store();
        found
    };
    assert_eq!(
        found,
        Some(1),
        "a loaded old link must not be hidden by a recent-500 scan"
    );
}

fn seed_link(index: u64, time: u64, metadata: &str) -> LinkPreviewRecord {
    let url = format!("https://example.com/{index}");
    db().execute(
        "insert into clipboard(hash,time,content,preview_content,item_type,search_index,source,title_color,icon) values(?1,?2,?3,?3,'Link',1,'','','')",
        params![
            format!("seed-{index}"),
            time as i64,
            format!("{url}{metadata}")
        ],
    )
    .unwrap();
    find_link_record_for_preview(&url).unwrap().unwrap()
}

#[test]
fn on_demand_missing_old_links_are_eligible_but_old_successes_are_preserved() {
    let root = tempfile::tempdir().unwrap();
    let image = root.path().join("existing.png");
    fs::write(&image, include_bytes!("../../icons/32x32.png")).unwrap();
    let mut record = LinkPreviewRecord {
        id: 1,
        hash: "old".into(),
        time: 1,
        content: "https://example.com/old".into(),
    };
    let now = LINK_PREVIEW_HISTORY_WINDOW_MILLIS * 2;
    assert!(link_preview_needs_refresh(&record, "2026-10-29", now, true));
    assert!(!link_preview_needs_refresh(
        &record,
        "2026-10-29",
        now,
        false
    ));
    record.content = format!(
        "https://example.com/old|||{}|||Old|||icon|||2026-10-01",
        image.display()
    );
    assert!(!link_preview_needs_refresh(
        &record,
        "2026-10-29",
        now,
        true
    ));
}

#[test]
fn failed_and_empty_title_attempts_are_persisted_and_not_requested_again_today() {
    let observed = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = test_store();
        let failed = seed_link(1, 1, "");
        let empty = seed_link(2, 1, "");
        let failure_updates =
            refresh_link_records_with(vec![failed.clone()], true, &|| true, |_| {
                Err("link_preview_timeout".into())
            })
            .unwrap();
        let empty_updates = refresh_link_records_with(vec![empty.clone()], true, &|| true, |url| {
            Ok(LinkPreviewUpdate {
                url: url.into(),
                title: String::new(),
                image_path: String::new(),
                image_kind: "default-icon".into(),
            })
        })
        .unwrap();
        let mut repeated = 0;
        let repeated_updates =
            refresh_link_records_with(vec![failed, empty], true, &|| true, |_| {
                repeated += 1;
                Err("unexpected repeat".into())
            })
            .unwrap();
        let failed = find_link_record_for_preview("https://example.com/1")
            .unwrap()
            .unwrap();
        let empty = find_link_record_for_preview("https://example.com/2")
            .unwrap()
            .unwrap();
        let observed = (
            failure_updates.len(),
            empty_updates.len(),
            repeated,
            repeated_updates.len(),
            failed.content,
            empty.content,
        );
        finish_store();
        observed
    };
    assert_eq!(
        (observed.0, observed.1, observed.2, observed.3),
        (1, 1, 0, 0)
    );
    assert!(observed.4.contains("|||example.com|||request-failed|||"));
    assert!(observed.5.contains("|||example.com|||default-icon|||"));
}

#[test]
fn cached_records_do_not_starve_later_work_and_lookup_uses_the_loaded_identity() {
    let observed = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = test_store();
        let day = Local::now().format("%Y-%m-%d").to_string();
        let mut records = (0..10)
            .map(|i| seed_link(i, 1, &format!("||||||example.com|||default-icon|||{day}")))
            .collect::<Vec<_>>();
        let target = seed_link(10, 1, "");
        records.push(target.clone());
        let mut calls = 0;
        let updates = refresh_link_records_with(records, true, &|| true, |url| {
            calls += 1;
            Ok(LinkPreviewUpdate {
                url: url.into(),
                title: "Found".into(),
                image_path: String::new(),
                image_kind: "default-icon".into(),
            })
        })
        .unwrap();
        let stored = find_link_record_for_preview("https://example.com/10")
            .unwrap()
            .unwrap();
        let observed = (
            calls,
            updates.len(),
            stored.time,
            stored.hash,
            stored.id,
            target.id,
        );
        finish_store();
        observed
    };
    assert_eq!((observed.0, observed.1), (1, 1));
    assert_eq!(
        observed.2, 1,
        "repair must not move the item to the top of history"
    );
    assert_eq!(observed.3, "seed-10");
    assert_eq!(observed.4, observed.5);
}

#[test]
fn preview_rate_limit_keeps_existing_metadata_and_continues_the_batch() {
    let retry_at = Instant::now() + Duration::from_secs(45);
    let (stored, updates, attempted, limited_id, deferred) = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = test_store();
        let limited = seed_link(71, 1, "||||||Old title|||default-icon|||2026-01-01");
        let later = seed_link(72, 1, "");
        let mut attempted = Vec::new();
        let mut deferred = Vec::new();
        let updates = refresh_link_records_with_updates(
            vec![limited.clone(), later],
            true,
            &|| true,
            |url| {
                attempted.push(url.to_string());
                if url.ends_with("/71") {
                    return Err(PreviewHttpError::RateLimited(Some(retry_at)));
                }
                Ok(LinkPreviewUpdate {
                    url: url.into(),
                    title: "Other card".into(),
                    image_path: String::new(),
                    image_kind: "default-icon".into(),
                })
            },
            |_| Vec::new(),
            |_| {},
            |record, deadline| deferred.push((record.id, deadline)),
        )
        .unwrap();
        let stored = find_link_record_for_preview("https://example.com/71")
            .unwrap()
            .unwrap();
        let unchanged = stored.content == limited.content;
        finish_store();
        (unchanged, updates, attempted, limited.id, deferred)
    };
    assert!(
        stored,
        "a transient rate limit must not overwrite cached metadata"
    );
    assert_eq!(attempted.len(), 2);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].url, "https://example.com/72");
    assert_eq!(deferred, [(limited_id, retry_at)]);
}

#[test]
fn loaded_duplicate_link_reuses_an_older_rows_same_day_cover() {
    let (cover, reused, saved_time, attempts) = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = test_store();
        let cover = root.path().join("duplicate-link-cover.png");
        fs::write(&cover, include_bytes!("../../icons/32x32.png")).unwrap();
        let local_day = Local::now().format("%Y-%m-%d");
        let source = seed_link(
            11,
            1,
            &format!(
                "|||{}|||Cover title|||preview|||{local_day}",
                cover.display()
            ),
        );
        let mut missing = seed_link(12, 2, "");
        let url = "https://example.com/11";
        missing.content = format!("{url}||||||example.com|||default-icon|||{local_day}");
        db().execute(
            "update clipboard set content=?1 where id=?2",
            params![missing.content, missing.id],
        )
        .unwrap();
        let mut attempts = 0;
        let related_ids = [source.id, missing.id];
        let updates = refresh_link_records_with_updates(
            vec![source, missing.clone()],
            true,
            &|| true,
            |_| {
                attempts += 1;
                Err("the existing image should be reused instead".into())
            },
            |_| related_ids.to_vec(),
            |_| {},
            |_, _| {},
        )
        .unwrap();
        let saved = db()
            .query_row(
                "select id, hash, cast(time as integer), content from clipboard where id=?1",
                [missing.id],
                read_link_preview_record,
            )
            .unwrap();
        finish_store();
        assert_eq!(saved.hash, missing.hash);
        (cover, updates, saved.time, attempts)
    };
    assert_eq!(attempts, 0);
    assert_eq!(saved_time, 2);
    assert_eq!(
        reused.len(),
        1,
        "today's placeholder can be replaced locally"
    );
    assert_eq!(reused[0].image_path, cover.to_str().unwrap());
    assert_eq!(reused[0].title, "Cover title");
}

#[test]
fn loaded_duplicate_links_only_fetch_once_per_day() {
    let (requests, updates) = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = test_store();
        let first = seed_link(21, 1, "");
        let mut second = seed_link(22, 2, "");
        second.content = first.content.clone();
        db().execute(
            "update clipboard set content=?1 where id=?2",
            params![second.content, second.id],
        )
        .unwrap();
        let ids = [first.id, second.id];
        let mut requests = 0;
        let updates = refresh_link_records_with_updates(
            vec![first, second],
            true,
            &|| true,
            |url| {
                requests += 1;
                Ok(LinkPreviewUpdate {
                    url: url.into(),
                    title: "Page without an icon".into(),
                    image_path: String::new(),
                    image_kind: "default-icon".into(),
                })
            },
            |_| ids.to_vec(),
            |_| {},
            |_, _| {},
        )
        .unwrap();
        finish_store();
        (requests, updates.len())
    };
    assert_eq!((requests, updates), (1, 2));
}

#[test]
#[ignore = "uses the live vPaste website and current system proxy"]
fn live_vpaste_website_card_repairs_a_missing_cover() {
    let (updates, stored_time, valid, reused) = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = test_store();
        let url = "https://vpaste.app/";
        db().execute(
            "insert into clipboard(hash,time,content,preview_content,item_type,search_index,source,title_color,icon) values('live-site',1,?1,?1,'Link',1,'','','')",
            [format!("{url}||||||vpaste.app|||default-icon|||2000-01-01")],
        )
        .unwrap();
        let record = find_link_record_for_preview(url).unwrap().unwrap();
        let updates =
            refresh_loaded_link_previews(vec![record], || true, |_| Vec::new(), |_| {}, |_, _| {})
                .unwrap();
        let stored = find_link_record_for_preview(url).unwrap().unwrap();
        let image = link_record_cached_image_path(&stored);
        let stored_time = stored.time;
        let reused = refresh_link_records_with(vec![stored], true, &|| true, |_| {
            panic!("the saved cover must be reused on the same day")
        })
        .unwrap();
        let payload = history_card_payload("live-site", false).unwrap();
        let valid = cached_link_image_is_usable(&image)
            && payload.item.content.split("|||").nth(1) == Some(image.as_str());
        finish_store();
        (updates, stored_time, valid, reused)
    };
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].image_kind, "preview");
    assert!(valid, "the saved cover must be readable by the card cache");
    assert_eq!(stored_time, 1);
    assert!(reused.is_empty());
}

#[test]
fn cancellation_does_not_persist_failure_or_request_the_next_link() {
    let observed = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = test_store();
        let records = vec![seed_link(1, 1, ""), seed_link(2, 1, "")];
        let current = std::cell::Cell::new(true);
        let mut calls = 0;
        let updates = refresh_link_records_with(records, true, &|| current.get(), |_| {
            calls += 1;
            current.set(false);
            Err("cancelled".into())
        })
        .unwrap();
        let content = find_link_record_for_preview("https://example.com/1")
            .unwrap()
            .unwrap()
            .content;
        finish_store();
        (calls, updates.len(), content)
    };
    assert_eq!((observed.0, observed.1), (1, 0));
    assert_eq!(observed.2, "https://example.com/1");
}

#[test]
fn legacy_generated_icons_still_refresh_instead_of_becoming_daily_successes() {
    let root = tempfile::tempdir().unwrap();
    let image = root.path().join("generated.png");
    fs::write(&image, include_bytes!("../../icons/32x32.png")).unwrap();
    let day = Local::now().format("%Y-%m-%d").to_string();
    let record = LinkPreviewRecord {
        id: 1,
        hash: "generated".into(),
        time: current_timestamp_millis(),
        content: format!(
            "https://example.com|||{}|||Old|||generated-icon|||{day}",
            image.display()
        ),
    };
    assert!(link_preview_needs_refresh(
        &record,
        &day,
        current_timestamp_millis(),
        true
    ));
}

#[test]
fn a_failed_refresh_does_not_replace_a_valid_existing_image_or_change_identity() {
    let observed = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = test_store();
        let image = root.path().join("previous.png");
        fs::write(&image, include_bytes!("../../icons/32x32.png")).unwrap();
        let record = seed_link(
            1,
            current_timestamp_millis(),
            &format!(
                "|||{}|||Previous title|||preview|||2020-01-01",
                image.display()
            ),
        );
        let time = record.time;
        let id = record.id;
        let updates = refresh_link_records_with(vec![record], true, &|| true, |_| {
            Err("link_preview_network".into())
        })
        .unwrap();
        let stored = find_link_record_for_preview("https://example.com/1")
            .unwrap()
            .unwrap();
        let observed = (
            updates.len(),
            stored.id == id,
            stored.time == time,
            stored.hash == "seed-1",
            link_record_cached_image_path(&stored) == image.to_string_lossy(),
            stored.content.contains("|||Previous title|||preview|||"),
        );
        finish_store();
        observed
    };
    assert_eq!(observed, (1, true, true, true, true, true));
}

#[test]
fn a_deleted_loaded_record_cannot_be_resurrected_by_a_late_result() {
    let observed = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = test_store();
        let record = seed_link(1, 1, "");
        let id = record.id;
        let updates = refresh_link_records_with(vec![record], true, &|| true, |url| {
            db().execute("delete from clipboard where id=?1", [id])
                .unwrap();
            Ok(LinkPreviewUpdate {
                url: url.into(),
                title: "Late result".into(),
                image_path: String::new(),
                image_kind: "default-icon".into(),
            })
        })
        .unwrap();
        let count: u64 = db()
            .query_row("select count(*) from clipboard", [], |row| row.get(0))
            .unwrap();
        finish_store();
        (updates.len(), count)
    };
    assert_eq!(observed, (0, 0));
}

#[test]
fn inline_icon_dimension_limits_are_checked_even_for_small_encoded_payloads() {
    let image = image::RgbImage::new(2049, 1);
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let uri = format!(
        "data:image/png;base64,{}",
        general_purpose::STANDARD.encode(png.into_inner())
    );
    assert!(decode_inline_preview_image(&uri).is_err());
}

#[test]
fn an_empty_title_with_an_inline_icon_is_persisted_as_a_success() {
    let observed = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = test_store();
        let record = seed_link(1, 1, "");
        let html = format!(
            "<html><head><title></title><link rel=\"icon\" href=\"data:image/png;base64,{}\"></head></html>",
            general_purpose::STANDARD.encode(include_bytes!("../../icons/32x32.png"))
        );
        let client = preview_http_client("inline-icon-test", 1, false).unwrap();
        let updates = refresh_link_records_with(vec![record], true, &|| true, |url| {
            let document = scraper::Html::parse_document(&html);
            let icon = icon_hrefs_from_html(&document).into_iter().next().unwrap();
            Ok(LinkPreviewUpdate {
                url: url.into(),
                title: title_from_html(&document),
                image_path: fetch_preview_image(
                    &client,
                    &reqwest::Url::parse(url).unwrap(),
                    &icon,
                    &request_budget(),
                )
                .unwrap(),
                image_kind: "icon".into(),
            })
        })
        .unwrap();
        let stored = find_link_record_for_preview("https://example.com/1")
            .unwrap()
            .unwrap();
        let day = Local::now().format("%Y-%m-%d").to_string();
        let observed = (
            updates.len(),
            stored.content.contains("|||example.com|||icon|||"),
            cached_link_image_is_usable(&link_record_cached_image_path(&stored)),
            link_preview_is_fresh_for_day(&stored, &day),
        );
        finish_store();
        observed
    };
    assert_eq!(observed, (1, true, true, true));
}

#[test]
fn stale_loaded_identity_does_not_fetch_and_a_late_result_does_not_overwrite_new_content() {
    let observed = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = test_store();
        let record = seed_link(1, 1, "");
        let mut stale = record.clone();
        stale.hash = "previous-identity".into();
        let mut calls = 0;
        let skipped = refresh_link_records_with(vec![stale], true, &|| true, |_| {
            calls += 1;
            Err("must not fetch".into())
        })
        .unwrap();
        let new_content = "https://example.com/1||||||New title|||default-icon|||2099-01-01";
        let updates = refresh_link_records_with(vec![record.clone()], true, &|| true, |url| {
            db().execute(
                "update clipboard set content=?1 where id=?2",
                params![new_content, record.id],
            )
            .unwrap();
            Ok(LinkPreviewUpdate {
                url: url.into(),
                title: "Late title".into(),
                image_path: String::new(),
                image_kind: "default-icon".into(),
            })
        })
        .unwrap();
        let stored = find_link_record_for_preview("https://example.com/1")
            .unwrap()
            .unwrap();
        let observed = (
            calls,
            skipped.len(),
            updates.len(),
            stored.content == new_content,
        );
        finish_store();
        observed
    };
    assert_eq!(observed, (0, 0, 0, true));
}

#[test]
fn cancelled_link_fetch_and_icon_fallback_do_not_start_network_requests() {
    assert!(fetch_link_preview("https://example.com/", &|| false, None).is_err());
    let client = preview_http_client("cancelled-icon-test", 1, false).unwrap();
    let preview = fallback_link_preview(
        &client,
        &reqwest::Url::parse("https://example.com/").unwrap(),
        "",
        false,
        &PreviewRequestBudget::new(Instant::now() + LINK_PREVIEW_TOTAL_BUDGET, &|| false),
    )
    .unwrap();
    assert!(preview.image_path.is_empty());
}

#[test]
fn xml_declared_svg_link_icons_are_usable_and_keep_daily_and_old_image_caches() {
    let root = tempfile::tempdir().unwrap();
    let image = root.path().join("xml-icon");
    fs::write(&image, br#"<?xml version="1.0" encoding="UTF-8"?><svg xmlns="http://www.w3.org/2000/svg" width="48" height="48"><rect width="48" height="48" fill="blue"/></svg>"#).unwrap();
    let mut record = LinkPreviewRecord {
        id: 1,
        hash: "xml-icon".into(),
        time: 1,
        content: format!(
            "https://example.com|||{}|||Site|||icon|||2026-10-29",
            image.display()
        ),
    };
    assert!(cached_link_image_is_usable(image.to_str().unwrap()));
    assert!(link_preview_is_fresh_for_day(&record, "2026-10-29"));
    record.content = record.content.replace("2026-10-29", "2026-10-01");
    assert!(!link_preview_needs_refresh(
        &record,
        "2026-10-29",
        LINK_PREVIEW_HISTORY_WINDOW_MILLIS * 2,
        true
    ));
}

#[test]
fn cached_link_svg_validation_rejects_xml_html_malformed_and_over_budget_images() {
    let root = tempfile::tempdir().unwrap();
    let image = root.path().join("not-an-icon");
    for body in [
        r#"<?xml version="1.0"?><document>not an image</document>"#,
        r#"<!doctype html><html><svg xmlns="http://www.w3.org/2000/svg" width="48" height="48"/></html>"#,
        r#"<?xml version="1.0"?><html><svg xmlns="http://www.w3.org/2000/svg" width="48" height="48"/></html>"#,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48"><broken"#,
        r#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="20000" height="1"/>"#,
        r#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="5000" height="5000"/>"#,
    ] {
        fs::write(&image, body).unwrap();
        assert!(
            !cached_link_image_is_usable(image.to_str().unwrap()),
            "must reject {body}"
        );
    }
    let mut oversized =
        br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="48" height="48"/>"#
            .to_vec();
    oversized.resize(5 * 1024 * 1024 + 1, b' ');
    fs::write(&image, oversized).unwrap();
    assert!(!cached_link_image_is_usable(image.to_str().unwrap()));
}

#[test]
fn a_completed_valid_link_image_survives_cancellation_without_fetching_the_next_record() {
    let observed = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = test_store();
        let image = root.path().join("finished.png");
        fs::write(&image, include_bytes!("../../icons/32x32.png")).unwrap();
        let records = vec![seed_link(1, 1, ""), seed_link(2, 2, "")];
        let current = std::cell::Cell::new(true);
        let mut calls = 0;
        let updates = refresh_link_records_with(records, true, &|| current.get(), |url| {
            calls += 1;
            current.set(false);
            Ok(LinkPreviewUpdate {
                url: url.into(),
                title: "Finished".into(),
                image_path: image.to_string_lossy().into_owned(),
                image_kind: "icon".into(),
            })
        })
        .unwrap();
        let stored = find_link_record_for_preview("https://example.com/1")
            .unwrap()
            .unwrap();
        let next = find_link_record_for_preview("https://example.com/2")
            .unwrap()
            .unwrap();
        let observed = (
            calls,
            updates.len(),
            stored.time,
            stored.hash == "seed-1",
            stored.content.contains("|||Finished|||icon|||"),
            next.content == "https://example.com/2",
        );
        finish_store();
        observed
    };
    assert_eq!(observed, (1, 1, 1, true, true, true));
}

#[test]
fn cancelled_no_image_attempts_do_not_persist_a_daily_outcome() {
    let observed = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = test_store();
        let record = seed_link(1, 1, "");
        let current = std::cell::Cell::new(true);
        let updates = refresh_link_records_with(vec![record], true, &|| current.get(), |url| {
            current.set(false);
            Ok(LinkPreviewUpdate {
                url: url.into(),
                title: "Incomplete".into(),
                image_path: String::new(),
                image_kind: "default-icon".into(),
            })
        })
        .unwrap();
        let stored = find_link_record_for_preview("https://example.com/1")
            .unwrap()
            .unwrap();
        finish_store();
        (updates.len(), stored.content)
    };
    assert_eq!(observed, (0, "https://example.com/1".into()));
}

#[test]
fn cancelled_completed_images_still_cannot_overwrite_a_changed_record() {
    let observed = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = test_store();
        let image = root.path().join("late.png");
        fs::write(&image, include_bytes!("../../icons/32x32.png")).unwrap();
        let record = seed_link(1, 1, "");
        let current = std::cell::Cell::new(true);
        let replacement = "https://example.com/1||||||New title|||default-icon|||2099-01-01";
        let updates =
            refresh_link_records_with(vec![record.clone()], true, &|| current.get(), |url| {
                db().execute(
                    "update clipboard set content=?1 where id=?2",
                    params![replacement, record.id],
                )
                .unwrap();
                current.set(false);
                Ok(LinkPreviewUpdate {
                    url: url.into(),
                    title: "Late".into(),
                    image_path: image.to_string_lossy().into_owned(),
                    image_kind: "icon".into(),
                })
            })
            .unwrap();
        let stored = find_link_record_for_preview("https://example.com/1")
            .unwrap()
            .unwrap();
        finish_store();
        (updates.len(), stored.content == replacement)
    };
    assert_eq!(observed, (0, true));
}

#[test]
fn link_progress_is_notified_before_fetching_the_next_record() {
    let observed = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = test_store();
        let records = vec![seed_link(1, 1, ""), seed_link(2, 2, "")];
        let notifications = std::cell::Cell::new(0);
        let mut calls = 0;
        let mut progress_before_second_fetch = 0;
        let updates = refresh_link_records_with_updates(
            records,
            true,
            &|| true,
            |url| {
                calls += 1;
                if calls == 2 {
                    progress_before_second_fetch = notifications.get();
                }
                Ok(LinkPreviewUpdate {
                    url: url.into(),
                    title: "Ready".into(),
                    image_path: String::new(),
                    image_kind: "default-icon".into(),
                })
            },
            |_| Vec::new(),
            |_| notifications.set(notifications.get() + 1),
            |_, _| {},
        )
        .unwrap();
        finish_store();
        (
            calls,
            updates.len(),
            progress_before_second_fetch,
            notifications.get(),
        )
    };
    assert_eq!(observed, (2, 2, 1, 2));
}

#[test]
fn link_progress_notifies_a_loaded_snapshot_that_was_updated_before_queueing() {
    let observed = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = test_store();
        let loaded = seed_link(1, 1, "");
        let image = root.path().join("already-finished.png");
        fs::write(&image, include_bytes!("../../icons/32x32.png")).unwrap();
        let completed = format!(
            "https://example.com/1|||{}|||Finished|||icon|||{}",
            image.display(),
            Local::now().format("%Y-%m-%d")
        );
        db().execute(
            "update clipboard set content=?1 where id=?2",
            params![completed, loaded.id],
        )
        .unwrap();
        let mut calls = 0;
        let mut notifications = 0;
        let stale_updates = refresh_link_records_with_updates(
            vec![loaded],
            true,
            &|| true,
            |_| {
                calls += 1;
                Err("must use the completed cache".into())
            },
            |_| Vec::new(),
            |_| notifications += 1,
            |_, _| {},
        )
        .unwrap();
        let stored = find_link_record_for_preview("https://example.com/1")
            .unwrap()
            .unwrap();
        let before_fresh = notifications;
        let fresh_updates = refresh_link_records_with_updates(
            vec![stored],
            true,
            &|| true,
            |_| {
                calls += 1;
                Err("must not refetch the current cache".into())
            },
            |_| Vec::new(),
            |_| notifications += 1,
            |_, _| {},
        )
        .unwrap();
        finish_store();
        (
            calls,
            stale_updates.len(),
            fresh_updates.len(),
            before_fresh,
            notifications,
        )
    };
    assert_eq!(observed, (0, 0, 0, 1, 1));
}

#[test]
fn a_leftover_temporary_file_cannot_block_content_addressed_writes() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let _dir = test_store();
    fs::create_dir_all(data_dir()).unwrap();
    let bytes = b"complete asset";
    let hash = calculate_xxhash64(bytes);
    fs::write(data_dir().join(format!("{hash}.tmp.0")), b"partial asset").unwrap();
    let workers = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| save_to_disk(bytes, &hash).unwrap()))
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert!(workers.windows(2).all(|paths| paths[0] == paths[1]));
    assert_eq!(fs::read(data_dir().join(&hash)).unwrap(), bytes);
    assert_eq!(fs::read_dir(data_dir()).unwrap().count(), 2);
    fs::create_dir(data_dir().join("not-a-file")).unwrap();
    assert!(save_to_disk(bytes, "not-a-file").is_err());
    assert_eq!(fs::read_dir(data_dir()).unwrap().count(), 3);
    finish_store();
}

#[test]
fn failed_link_transport_does_not_probe_fallback_icon_candidates() {
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    // 启动本地代理监听端口，记录收到的 CONNECT 次数并立即返回 502 模拟连接失败。
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let attempts_server = Arc::clone(&attempts);
    let stop_server = Arc::clone(&stop);
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        while !stop_server.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    attempts_server.fetch_add(1, Ordering::SeqCst);
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(
                        b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let client = PreviewHttpClient::new_with_proxy_matcher_for_test(
        "vPaste-preview-test",
        2,
        false,
        hyper_util::client::proxy::matcher::Matcher::builder()
            .https(format!("http://{addr}"))
            .build(),
    )
    .unwrap();
    let preview = fetch_link_preview_with_client(
        &client,
        "https://sub.unreachable-preview.example/article",
        &request_budget(),
    )
    .unwrap();
    stop.store(true, Ordering::Relaxed);
    server.join().unwrap();

    assert_eq!(preview.image_kind, "request-failed");
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        1,
        "连接/代理/拦截失败时不应再额外撞击 fallback_icon_candidates"
    );
}

#[test]
fn concurrent_link_refresh_does_not_block_fast_links_on_slow_domain_and_dedups_urls() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    };

    let observed = {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _dir = test_store();
        let mut records = Vec::new();
        for (idx, url) in [
            (1i64, "https://slow.example/blocked"),
            (2i64, "https://fast.example/one"),
            (3i64, "https://fast.example/two"),
            (4i64, "https://fast.example/one"),
        ] {
            let hash = format!("concurrent-{idx}");
            db().execute(
                "insert into clipboard(hash,time,content,preview_content,item_type,search_index,source,title_color,icon) values(?1,?2,?3,?3,'Link',1,'','','')",
                params![hash, 100 + idx, url],
            )
            .unwrap();
            let row = db()
                .query_row(
                    "select id, hash, cast(time as integer), content from clipboard where hash = ?1",
                    [&hash],
                    read_link_preview_record,
                )
                .unwrap();
            records.push(row);
        }

        let fast_committed = Arc::new((Mutex::new(false), Condvar::new()));
        let fetch_calls = Arc::new(AtomicUsize::new(0));
        let fast_one_calls = Arc::new(AtomicUsize::new(0));
        let updated_order = Mutex::new(Vec::<String>::new());

        let updates = refresh_link_records_concurrent(
            records,
            true,
            &|| true,
            |url| {
                fetch_calls.fetch_add(1, Ordering::SeqCst);
                if url == "https://slow.example/blocked" {
                    // 仅当主线程已把快链接真实落库并回调 on_updated 后才放行慢链接，
                    // 彻底证明并发执行流式返回且不阻塞快链接 UI 刷新。
                    let (lock, cvar) = &*fast_committed;
                    let mut ready = lock.lock().unwrap();
                    while !*ready {
                        let (next, timeout) =
                            cvar.wait_timeout(ready, Duration::from_secs(3)).unwrap();
                        ready = next;
                        assert!(
                            !timeout.timed_out(),
                            "慢链接阻塞了同批次快链接的并发抓取与通知"
                        );
                    }
                    return Err(PreviewHttpError::Failed("link_preview_timeout".into()));
                }
                if url == "https://fast.example/one" {
                    fast_one_calls.fetch_add(1, Ordering::SeqCst);
                }
                Ok(LinkPreviewUpdate {
                    url: url.to_string(),
                    title: format!("Title for {url}"),
                    image_path: String::new(),
                    image_kind: "default-icon".into(),
                })
            },
            |_| Vec::new(),
            |url| {
                let mut order = updated_order.lock().unwrap();
                order.push(url.to_string());
                if order.len() >= 3 {
                    let (lock, cvar) = &*fast_committed;
                    let mut ready = lock.lock().unwrap();
                    *ready = true;
                    cvar.notify_all();
                }
            },
            |_, _| {},
        )
        .unwrap();

        let order = updated_order.into_inner().unwrap();
        let res = (
            fetch_calls.load(Ordering::SeqCst),
            fast_one_calls.load(Ordering::SeqCst),
            updates.len(),
            order,
        );
        finish_store();
        res
    };

    assert_eq!(observed.0, 3, "同批同 URL 只能发一次抓取请求");
    assert_eq!(observed.1, 1, "重复 URL fast.example/one 仅抓一次");
    assert_eq!(
        observed.2, 4,
        "4 条记录（含同 URL 第 4 条）都应获得落库更新"
    );
    assert_eq!(
        observed.3.last().map(String::as_str),
        Some("https://slow.example/blocked"),
        "快链接必须先于慢链接完成并立刻回调通知 UI"
    );
}

#[test]
fn bounded_icon_fallback_preserves_one_same_origin_probe_for_protected_paths() {
    let url = reqwest::Url::parse("https://www.example.com:8443/private").unwrap();
    let restricted = fallback_icon_candidates(&url, true);
    assert_eq!(restricted, ["/favicon.ico"]);
    assert_eq!(url.join(&restricted[0]).unwrap().origin(), url.origin());
    let ordinary = fallback_icon_candidates(&url, false);
    assert_eq!(ordinary.len(), LINK_FALLBACK_ICON_PATHS.len());
    assert!(ordinary.iter().any(|path| path == "/favicon.svg"));
}
