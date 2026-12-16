//! Work order 30: K3 `ui.ask` on the host side, and K4 terminal shapes for text and panel.
//!
//! The executor has already checked that args and results are plain data (16-protocol).
//! These are the host's own, independent checks after decoding: an ask that fails them
//! ends the run with ARG_INVALID in the call phase and nothing is shown; a result that
//! fails them is RESULT_INVALID.

use cs_contract::json::Json;
use cs_contract::package::{plain_text, validate_field};
use cs_contract::settings::{resolve, Resolve};

/// Title length cap for an ask form. 07-sdk only says "non-empty"; the 40-character
/// display cap of setting labels is reused (provisional, D-30-1).
pub const TITLE_MAX: usize = 40;

/// A validated ask form, ready to show.
#[derive(Clone, Debug, PartialEq)]
pub struct Form { pub title: String, pub fields: Vec<Json> }

/// K3 `ctx.ui.ask({title, fields})`: exactly those two keys, a non-empty plain title, and a
/// non-empty array of non-secret setting fields with distinct keys. `Err` names the first
/// offending JSON pointer.
pub fn ask_form(args: &Json) -> Result<Form, String> {
    let o = args.as_obj().ok_or("/")?;
    if o.len() != 2 || args.get("title").is_none() || args.get("fields").is_none() {
        return Err("/".into());
    }
    let title = args.get("title").unwrap();
    if !plain_text(title, TITLE_MAX) { return Err("/title".into()); }
    let fields = args.get("fields").unwrap().as_arr().filter(|a| !a.is_empty()).ok_or("/fields")?;
    let mut keys: Vec<&str> = Vec::new();
    for (i, f) in fields.iter().enumerate() {
        let p = format!("/fields/{i}");
        validate_field(f, &p, false).map_err(|_| p.clone())?;
        let k = f.get("key").and_then(Json::as_str).unwrap();
        if keys.contains(&k) { return Err(format!("{p}/key")); }
        keys.push(k);
    }
    Ok(Form { title: title.as_str().unwrap().into(), fields: fields.to_vec() })
}

impl Form {
    /// The user's submission, resolved by K2/K3: explicit false and optional empty strings
    /// kept, defaults applied, optional fields without default and without value absent,
    /// required gaps block submission (the form stays open). Keys the form never asked
    /// for are refused rather than passed through.
    pub fn submit(&self, user: &Json) -> Result<Json, Resolve> {
        if let Some(m) = user.as_obj() {
            for (k, _) in m {
                if !self.fields.iter().any(|f| f.get("key").and_then(Json::as_str) == Some(k.as_str())) {
                    return Err(Resolve::Invalid(k.clone()));
                }
            }
        } else {
            return Err(Resolve::Invalid(String::new()));
        }
        resolve(&self.fields, user)
    }
}

/// K4 for copyText / replaceText: exactly `{type:"text", text:string}`.
pub fn text(v: &Json) -> Option<String> {
    let o = v.as_obj()?;
    if o.len() != 2 || v.get("type").and_then(Json::as_str) != Some("text") { return None; }
    v.get("text").and_then(Json::as_str).map(str::to_string)
}

/// One row of a panel result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item { pub label: String, pub text: String }

/// K4 for panel: exactly `{type:"panel", items:[{label, text}, ...]}` with at least one
/// item. Labels are display labels and must be non-blank without control characters; an
/// item text may be empty (it is shown as empty, with its copy button disabled, D-30-2).
pub fn panel(v: &Json) -> Option<Vec<Item>> {
    let o = v.as_obj()?;
    if o.len() != 2 || v.get("type").and_then(Json::as_str) != Some("panel") { return None; }
    let items = v.get("items")?.as_arr().filter(|a| !a.is_empty())?;
    let mut out = Vec::new();
    for it in items {
        let m = it.as_obj()?;
        if m.len() != 2 { return None; }
        let label = it.get("label")?;
        let label_ok = label.as_str().map(|s| !s.trim().is_empty() && !s.chars().any(|c| (c as u32) < 0x20 || c == '\u{7f}')).unwrap_or(false);
        if !label_ok { return None; }
        let text = it.get("text")?.as_str()?;
        out.push(Item { label: label.as_str().unwrap().into(), text: text.into() });
    }
    Some(out)
}

/// A suggested name for saveFile: one leaf, legal on both target systems. No empty name,
/// dot entries, separators, control characters, Windows-reserved characters or device
/// names, trailing dot or space, and at most 255 UTF-8 bytes.
pub fn leaf_name_ok(s: &str) -> bool {
    if s.is_empty() || s == "." || s == ".." || s.len() > 255 { return false; }
    if s.chars().any(|c| (c as u32) < 0x20 || c == '\u{7f}' || "<>:\"/\\|?*".contains(c)) { return false; }
    if s.ends_with('.') || s.ends_with(' ') || s.trim().is_empty() { return false; }
    let stem = s.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit() && stem.as_bytes()[3] != b'0');
    !reserved
}

/// K4 for saveFile: exactly `{type:"file", file, suggestedName}`, where `file` is one of
/// the files derived in this run (never an original) and the name passes [`leaf_name_ok`].
pub fn file(v: &Json, derived: &[Json]) -> Option<(Json, String)> {
    let o = v.as_obj()?;
    if o.len() != 3 || v.get("type").and_then(Json::as_str) != Some("file") { return None; }
    let f = v.get("file")?;
    let enc = cs_contract::json::encode_jcs(f);
    if !derived.iter().any(|d| cs_contract::json::encode_jcs(d) == enc) { return None; }
    let name = v.get("suggestedName")?.as_str()?;
    leaf_name_ok(name).then(|| (f.clone(), name.to_string()))
}
