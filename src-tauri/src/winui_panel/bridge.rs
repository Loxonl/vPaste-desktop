//! Private, Windows-only UI transport. Business commands remain in Rust.
use serde::Deserialize;
use serde_json::{json, Value};

pub(super) const PROTOCOL_VERSION: u32 = 17;
pub(super) const MAX_REQUEST_BYTES: usize = 16 * 1024;
pub(crate) const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
// An editor document can use the full clipboard text budget. A JSON control
// character can occupy six bytes; leave room for its command envelope.
pub(super) const MAX_DOCUMENT_BYTES: usize =
    crate::clipboard_budget::TEXT_CAPTURE_BYTES * 6 + MAX_REQUEST_BYTES;

pub(super) fn check_version(actual: u32) -> Result<(), String> {
    if actual == PROTOCOL_VERSION {
        Ok(())
    } else {
        Err(format!(
            "WinUI bridge version {actual} is incompatible with {PROTOCOL_VERSION}; rebuild the native app"
        ))
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Request {
    pub id: u64,
    pub op: String,
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub filter: String,
    #[serde(default)]
    pub tag_name: String,
    #[serde(default)]
    pub hash: String,
    #[serde(default)]
    pub record_id: Option<i64>,
    #[serde(default)]
    pub removal_undo: Option<u64>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub tag_id: i64,
    #[serde(default)]
    pub last_id: u64,
    #[serde(default)]
    pub last_time: u64,
    #[serde(default)]
    pub last_pinned: bool,
    #[serde(default)]
    pub last_pinned_at: u64,
    #[serde(default)]
    pub navigation_direction: i8,
    #[serde(default)]
    pub argument: String,
    #[serde(default)]
    pub limit: usize,
    #[serde(default)]
    pub card_scale: f64,
    #[serde(default)]
    pub hashes: Vec<String>,
    #[serde(default)]
    pub link_view_id: Option<u64>,
}

pub(super) fn request(bytes: &[u8]) -> Result<(Request, Value), String> {
    if bytes.is_empty() || bytes.len() > MAX_DOCUMENT_BYTES {
        return Err("invalid WinUI request size".into());
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    let request = Request::deserialize(&value).map_err(|error| error.to_string())?;
    if bytes.len() > MAX_REQUEST_BYTES
        && !matches!(request.op.as_str(), "nativeEditorSave" | "nativeOcrCopy")
    {
        return Err("invalid WinUI request size".into());
    }
    // Queue and tag parsers also consume their own fields from the full payload.
    Ok((request, value))
}

pub(crate) fn response(id: u64, op: &str, result: Result<Value, String>) -> Option<Vec<u8>> {
    let value = match result {
        Ok(data) => json!({"id":id, "op":op, "data":data}),
        Err(error) => json!({"id":id, "op":op, "error":error}),
    };
    let bytes = serde_json::to_vec(&value).ok()?;
    let limit = if op == "nativeEditorOpen" {
        MAX_DOCUMENT_BYTES
    } else {
        MAX_RESPONSE_BYTES
    };
    if bytes.len() > limit {
        log::warn!(
            "WinUI bridge response exceeded limit: id={} op={} bytes={} limit={}",
            id,
            op,
            bytes.len(),
            limit
        );
        return serde_json::to_vec(&json!({"id":id, "op":op,
            "error":"Native result is too large; narrow the filter and retry"}))
        .ok();
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_incompatible_dll_before_starting_ui() {
        assert!(check_version(PROTOCOL_VERSION).is_ok());
        assert!(check_version(1).is_err());
        assert!(check_version(6).is_err());
        assert!(check_version(7).is_err());
        assert!(check_version(8).is_err());
        assert!(check_version(9).is_err());
        assert!(check_version(10).is_err());
        assert!(check_version(11).is_err());
        assert!(check_version(12).is_err());
        assert!(check_version(13).is_err());
        assert!(check_version(14).is_err());
        assert!(check_version(16).is_err());
        assert!(check_version(0).unwrap_err().contains("rebuild"));
        assert!(check_version(PROTOCOL_VERSION + 1).is_err());
    }

    #[test]
    fn keeps_complete_queue_tag_and_preview_envelopes() {
        for value in [
            json!({"id":7,"op":"queueAdd","hashes":["one","two"]}),
            json!({"id":8,"op":"recordTagCreate","name":"工作😀","hash":"one"}),
            json!({"id":9,"op":"previewSelect","hash":"one","navigationDirection":-1}),
        ] {
            let (parsed, original) = request(&serde_json::to_vec(&value).unwrap()).unwrap();
            assert_eq!(parsed.id, value["id"]);
            assert_eq!(original, value);
        }
        let (parsed, _) = request(br#"{"id":10,"op":"undoDelete","removalUndo":42}"#).unwrap();
        assert_eq!(parsed.removal_undo, Some(42));
        let (parsed, _) =
            request(br#"{"id":11,"op":"delete","hash":"example","recordId":47}"#).unwrap();
        assert_eq!(parsed.record_id, Some(47));
    }

    #[test]
    fn rejects_malformed_and_oversized_requests_without_dispatch() {
        for bytes in [
            b"".as_slice(),
            b"null",
            b"[]",
            b"{",
            br#"{"op":"query"}"#,
            br#"{"id":-1,"op":"query"}"#,
            br#"{"id":1,"op":"query","limit":"bad"}"#,
        ] {
            assert!(request(bytes).is_err());
        }
        assert!(request(&vec![b' '; MAX_REQUEST_BYTES + 1]).is_err());
        let error = response(10, "edit", Err("保存失败".into())).unwrap();
        let error: Value = serde_json::from_slice(&error).unwrap();
        assert_eq!(error["id"], 10);
        assert_eq!(error["op"], "edit");
        assert_eq!(error["error"], "保存失败");
    }

    #[test]
    fn larger_documents_do_not_expand_general_bridge_limits() {
        let document = "\n中😀".repeat(MAX_REQUEST_BYTES);
        for op in ["nativeEditorSave", "nativeOcrCopy", "query"] {
            let encoded = serde_json::to_vec(&json!({
                "id":19, "op":op, "argument":"1", "documentText":document
            }))
            .unwrap();
            assert!(encoded.len() > MAX_REQUEST_BYTES);
            assert_eq!(request(&encoded).is_ok(), op != "query");
        }
        let response = response(
            7,
            "nativeEditorOpen",
            Ok(json!({"text":"\n".repeat(MAX_RESPONSE_BYTES)})),
        )
        .unwrap();
        assert!(response.len() > MAX_RESPONSE_BYTES);
        let decoded: Value = serde_json::from_slice(&response).unwrap();
        assert_eq!(
            decoded["data"]["text"].as_str().unwrap().len(),
            MAX_RESPONSE_BYTES
        );
        let oversized = super::response(
            8,
            "query",
            Ok(json!({"items": "x".repeat(MAX_RESPONSE_BYTES + 16)})),
        )
        .unwrap();
        let oversized: Value = serde_json::from_slice(&oversized).unwrap();
        assert_eq!(oversized["id"], 8);
        assert_eq!(oversized["op"], "query");
        assert!(oversized["error"]
            .as_str()
            .unwrap()
            .contains("Native result is too large"));
    }
}
