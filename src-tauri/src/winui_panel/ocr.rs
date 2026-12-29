//! Native presentation for the existing image-recognition and history commands.
use std::time::Duration;

use serde_json::{json, Value};
use tauri::Emitter;

fn metadata(app: &tauri::AppHandle) -> Value {
    let engine = crate::image_ocr::effective_engine();
    let local_supported = crate::image_ocr::models::supported();
    let hint_dismissed = crate::config::get().ocr_upgrade_hint_dismissed;
    let model_status = crate::image_ocr::models::status_snapshot(app)
        .ok()
        .and_then(|status| serde_json::to_value(status).ok())
        .unwrap_or_else(|| {
            json!({
                "stage": if local_supported { "missing" } else { "unsupported" },
                "downloadedBytes": 0,
                "totalBytes": 0,
            })
        });
    json!({
        "engine": engine,
        "localSupported": local_supported,
        "hintDismissed": hint_dismissed,
        "modelStatus": model_status,
    })
}

pub(super) async fn open(
    app: tauri::AppHandle,
    hash: String,
    generation: u64,
) -> Result<Value, String> {
    if !super::preview::current(generation) {
        return Ok(json!({}));
    }
    let Some(surface) = super::preview::surface() else {
        super::preview::close(&app);
        return Err("The clipboard panel is unavailable".into());
    };
    let size = crate::preview_window_size("ImageText", &hash, "", "", "", surface.bounds);
    super::reader::show(
        &app,
        json!({
            "kind":"ocr", "copyHash":hash, "rect":super::reader::geometry(size, surface.bounds),
            "durationMs":0, "easing":[0.22,1,0.36,1]
        }),
        generation,
        crate::PreviewMode::Manual,
    );
    if !super::reader::current(generation) {
        return Ok(json!({}));
    }

    let image_hash = hash.clone();
    tauri::async_runtime::spawn(async move {
        let source = tauri::async_runtime::spawn_blocking(move || {
            crate::image_text_preview_source(&image_hash)
        })
        .await
        .unwrap_or_default();
        if !super::reader::current(generation) {
            return;
        }
        let path = if source.is_empty() {
            String::new()
        } else {
            crate::resolve_history_media(
                source,
                crate::media_resources::MediaIntent::Preview,
                None,
                None,
            )
            .await
            .map(|media| media.asset_path)
            .unwrap_or_default()
        };
        let (width, height) = if path.is_empty() {
            (0, 0)
        } else {
            let image_path = path.clone();
            tauri::async_runtime::spawn_blocking(move || image::image_dimensions(image_path).ok())
                .await
                .ok()
                .flatten()
                .unwrap_or_default()
        };
        if super::reader::current(generation) {
            super::send_response(
                0,
                "nativeOcrImage",
                Ok(
                    json!({"generation":generation, "path":path, "imageWidth":width, "imageHeight":height}),
                ),
            );
        }
    });
    tauri::async_runtime::spawn(poll(app, hash, generation, false));
    Ok(json!({}))
}

pub(super) fn retry(app: tauri::AppHandle, argument: &str) -> Result<Value, String> {
    if let Some((generation, hash)) = super::reader::image_ocr_target(argument) {
        tauri::async_runtime::spawn(poll(app, hash, generation, true));
    }
    Ok(Value::Null)
}

pub(super) async fn switch_local(app: tauri::AppHandle, argument: &str) -> Result<Value, String> {
    let target = super::reader::image_ocr_target(argument);
    let generation = target.as_ref().map_or(0, |(generation, _)| *generation);
    if crate::image_ocr::models::is_downloading() {
        if let Ok(status) = crate::image_ocr::models::status_snapshot(&app) {
            if let Ok(value) = serde_json::to_value(status) {
                super::send_response(0, "nativeOcrModelProgress", Ok(value));
            }
        }
        return Ok(json!({"generation": generation, "action": "downloading"}));
    }
    let ready = crate::image_ocr::models::is_ready(&app).unwrap_or(false);
    if ready {
        crate::image_ocr::models::set_image_ocr_engine(
            app.clone(),
            crate::config::ImageOcrEngine::LocalPpocrV5,
        )
        .await?;
        if let Some((generation, hash)) = target {
            tauri::async_runtime::spawn(poll(app, hash, generation, true));
        }
        return Ok(json!({"generation": generation, "action": "switched"}));
    }
    // 后台执行模型下载：即便用户中途关闭识图窗，下载任务也会继续完成并在校验通过后自动切换默认引擎生效。
    let download_app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = crate::image_ocr::models::download_ocr_model(download_app).await;
    });
    Ok(json!({"generation": generation, "action": "downloading"}))
}

pub(super) fn cancel_download() -> Result<Value, String> {
    crate::image_ocr::models::cancel_ocr_model()?;
    Ok(Value::Null)
}

pub(super) fn dismiss_hint(app: tauri::AppHandle) -> Result<Value, String> {
    crate::image_ocr::dismiss_ocr_upgrade_hint(app)?;
    Ok(Value::Null)
}

async fn poll(app: tauri::AppHandle, hash: String, generation: u64, force: bool) {
    let mut record = crate::image_ocr::recognize_image_text(hash.clone(), force).await;
    while super::reader::current(generation) {
        let meta = metadata(&app);
        let (mut state, busy) = match record {
            Ok(record) => {
                let busy = matches!(record.status.as_str(), "pending" | "running");
                (json!({"generation":generation, "record":record}), busy)
            }
            Err(error) => (json!({"generation":generation, "loadError":error}), false),
        };
        if let (Some(dest), Some(src)) = (state.as_object_mut(), meta.as_object()) {
            for (key, value) in src {
                dest.insert(key.clone(), value.clone());
            }
        }
        super::send_response(0, "nativeOcrState", Ok(state));
        if !busy {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        if !super::reader::current(generation) {
            break;
        }
        record = crate::image_ocr::get_image_ocr(hash.clone()).await;
    }
}

pub(super) async fn copy(app: tauri::AppHandle, mut payload: Value) -> Result<Value, String> {
    let generation = payload["argument"]
        .as_str()
        .and_then(|value| value.parse().ok())
        .unwrap_or_default();
    if !super::reader::current(generation) {
        return Ok(Value::Null);
    }
    let text = match payload["documentText"].take() {
        Value::String(text) if !text.is_empty() => text,
        _ => return Err("Missing image text".into()),
    };
    if text.len() > crate::clipboard_budget::TEXT_CAPTURE_BYTES {
        return Err(crate::clipboard_budget::limit_error());
    }
    tauri::async_runtime::spawn_blocking(move || {
        crate::copy(app.clone(), text.clone(), "Text".into(), None, None)?;
        crate::record_text_history(text);
        // Keep both renderers' existing history notifications intact.
        let _ = app.emit_to("clipboard", "listen_new_clipboard", "");
        super::refresh();
        Ok(json!({"generation":generation}))
    })
    .await
    .map_err(|error| error.to_string())?
}
