use crate::{
    clipboard::item::{Item, ItemType},
    paste_queue::{self, PasteQueueState},
    ScreenBounds,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, OnceLock,
};
use tauri::AppHandle;

type RequestFn = unsafe extern "C" fn(*const u8, usize);

extern "C" {
    fn vpaste_native_queue_update(callback: RequestFn, bytes: *const u8, length: usize);
    fn vpaste_native_queue_order(x: f64, y: f64, width: f64, height: f64) -> bool;
    fn vpaste_native_queue_hide();
}

static APP: OnceLock<AppHandle> = OnceLock::new();
static FRAME: Mutex<Option<[f64; 4]>> = Mutex::new(None);
static CONFIRMING: AtomicBool = AtomicBool::new(false);

pub(crate) fn confirming() -> bool {
    CONFIRMING.load(Ordering::Acquire)
}

pub(crate) fn cursor_inside() -> bool {
    use cocoa::{appkit::NSEvent, base::nil};

    let Some([x, y, width, height]) = *FRAME.lock().unwrap() else {
        return false;
    };
    let point = unsafe { NSEvent::mouseLocation(nil) };
    point.x >= x && point.x < x + width && point.y >= y && point.y < y + height
}

pub(crate) fn initialize(app: &AppHandle) {
    APP.get_or_init(|| app.clone());
}

pub(crate) fn order(bounds: ScreenBounds) -> Result<(), String> {
    let (x, y, width, height) = crate::paste_queue_geometry(bounds);
    // SAFETY: activation and native main-panel positioning run on the AppKit thread.
    if unsafe { vpaste_native_queue_order(x, y, width, height) } {
        Ok(())
    } else {
        Err("Failed to prepare the native paste queue".into())
    }
}

pub(crate) fn hide(app: &AppHandle) -> Result<(), String> {
    app.run_on_main_thread(|| unsafe { vpaste_native_queue_hide() })
        .map_err(|error| error.to_string())
}

pub(crate) fn publish(app: &AppHandle, state: &PasteQueueState) {
    if APP.get().is_none() {
        return;
    }
    let config = crate::config::get();
    let items: Vec<_> = state.items.iter().map(item_payload).collect();
    #[cfg(debug_assertions)]
    let compatibility_material = super::developer::compatibility_material();
    #[cfg(not(debug_assertions))]
    let compatibility_material = false;
    let language = crate::config::resolve_language(&config.multilingual);
    let payload = json!({
        "active": state.active,
        "busy": state.busy,
        "capacity": state.capacity,
        "epoch": state.activation_epoch,
        "revision": state.revision,
        "items": items,
        "error": state.error,
        "undoExpiresAt": state.undo_expires_at,
        "removalUndo": state.removal_undo,
        "language": language,
        "labels": crate::language::labels(&language),
        "theme": config.theme_mode,
        "developerCompatibilityMaterial": compatibility_material,
    });
    send(app, payload);
}

fn send(app: &AppHandle, payload: Value) {
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return;
    };
    let _ = app.run_on_main_thread(move || {
        // SAFETY: Swift copies the borrowed slice on the AppKit thread.
        unsafe { vpaste_native_queue_update(request, bytes.as_ptr(), bytes.len()) };
    });
}

fn item_payload(item: &Item) -> Value {
    let title = match item.item_type {
        ItemType::File => serde_json::from_str::<Vec<String>>(&item.content)
            .ok()
            .and_then(|paths| {
                let name = paths.first()?.rsplit(['/', '\\']).next()?;
                Some(if paths.len() > 1 {
                    format!("{name} +{}", paths.len() - 1)
                } else {
                    name.to_string()
                })
            })
            .unwrap_or_else(|| item.content.clone()),
        ItemType::Link => crate::clipboard::item::LinkContent::parse(&item.content)
            .url
            .into(),
        ItemType::TextFile => item.preview_content.clone(),
        _ if !item.text_content.is_empty() => item.text_content.clone(),
        _ => item.content.clone(),
    };
    let color = if item.item_type == ItemType::Color {
        crate::clipboard::color::parse_color(item.content.trim())
            .map(|color| [color.r as f64, color.g as f64, color.b as f64, color.a])
    } else {
        None
    };
    let is_image = item.item_type == ItemType::Image;
    json!({
        "hash": item.hash,
        "kind": item.item_type,
        "title": crate::paste_queue::truncate_queue_preview(&title, 512),
        "color": color,
        "image": is_image.then_some(&item.preview_content),
        "source": is_image.then_some(&item.content),
    })
}

#[derive(Deserialize)]
struct Request {
    op: String,
    #[serde(default)]
    epoch: u64,
    #[serde(default)]
    hash: String,
    #[serde(default)]
    hashes: Vec<String>,
    frame: Option<[f64; 4]>,
    #[serde(rename = "removalUndo")]
    removal_undo: Option<u64>,
    #[serde(default)]
    value: bool,
    #[serde(default)]
    restore: bool,
}

unsafe extern "C" fn request(bytes: *const u8, length: usize) {
    let Some(app) = APP.get() else { return };
    if bytes.is_null() || length > 64 * 1024 {
        return;
    }
    let Ok(request) = serde_json::from_slice::<Request>(std::slice::from_raw_parts(bytes, length))
    else {
        return;
    };
    match request.op.as_str() {
        "frame" => {
            *FRAME.lock().unwrap() = request.frame;
            return;
        }
        "confirming" => {
            CONFIRMING.store(request.value, Ordering::Release);
            return;
        }
        "foreground" => {
            if !crate::main_surface_visible() {
                crate::record_foreground_app_before_clipboard();
            }
            return;
        }
        _ => {}
    }
    if !paste_queue::is_active() || request.epoch != paste_queue::activation_epoch() {
        return;
    }

    let result = match request.op.as_str() {
        "close" => {
            let epoch = request.epoch;
            let request = crate::PASTE_QUEUE_ACTIVATION.lock().unwrap().request(false);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = crate::apply_paste_queue_activation(&app, request).await {
                    send(&app, json!({"actionError":error,"epoch":epoch}));
                }
            });
            return;
        }
        "paste" => crate::paste_queue_item(app.clone(), Some(request.hash)),
        "remove" => {
            paste_queue::run_user_operation(|| paste_queue::remove_native_item(&request.hash)).map(
                |cleanup| {
                    paste_queue::emit_state(app);
                    crate::schedule_paste_queue_cleanup(cleanup);
                },
            )
        }
        "undo-remove" => request.removal_undo.map_or(Ok(()), |id| {
            paste_queue::run_user_operation(|| paste_queue::undo_native_removal(id)).map(
                |changed| {
                    if changed {
                        paste_queue::emit_state(app);
                    }
                },
            )
        }),
        "reverse" => crate::reverse_paste_queue(app.clone()).map(|_| ()),
        "reorder" => crate::reorder_paste_queue(app.clone(), request.hashes).map(|_| ()),
        "clear" => crate::clear_paste_queue(app.clone()).map(|_| ()),
        "undo" => crate::undo_paste_queue_consume(app.clone()).map(|_| ()),
        "cancel" => Ok(()),
        _ => return,
    };
    if request.restore {
        if super::preview::active() {
            let _ = super::preview::focus(app);
        } else {
            crate::restore_foreground_app_before_paste();
        }
    }
    if let Err(error) = result {
        send(app, json!({"actionError":error,"epoch":request.epoch}));
    }
}
