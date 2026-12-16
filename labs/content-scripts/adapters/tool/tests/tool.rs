//! Work order 34, adapter level: binding and minimum version, the S4 trust record, the
//! exact call shape, stream limits and decoding, and V4 tool-return / tool-decode.
//! Only synthetic bytes; the fake tool never runs anything.
use cs_contract::errors::Code;
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_fixtures::*;
use cs_tool::*;

fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn manifest(deps: &str, assets: &str) -> Json {
    j(&format!(r#"{{"id":"me.tool","version":"1.0.0","tier":"high","permissions":[{{"op":"local.exec","key":"toolA"}}],"dependencies":{deps},"assets":{assets}}}"#))
}
fn dep(v: &str, platform: &str) -> String { format!(r#"[{{"key":"toolA","kind":"tool","platform":"{platform}","version":"{v}"}}]"#) }
fn bound(v: &str) -> Binding {
    Binding { key: "toolA".into(), platform: "windows".into(), publisher: "Synthetic Ltd".into(), version: v.into(), fingerprint: "f1".repeat(32), object: "synthetic-tool-A".into() }
}
fn boundary(id: &str) -> Json { find(&load_vectors(&design_dir()).boundaries, id).clone() }

#[test]
fn versions_compare_only_when_reliable() {
    assert_eq!(version("1.2.3"), Some((1, 2, 3)));
    assert!(version("1.10.0") > version("1.9.9"));
    for bad in ["1.2", "1.2.3.4", "01.2.3", "1.2.x", "", "1..3", "1.2.3-beta"] { assert_eq!(version(bad), None, "{bad}"); }
    // The same rule as the manifest (V4 version boundary).
    let v = boundary("version");
    for a in v.get("allow").and_then(Json::as_arr).unwrap() { assert!(version(a.as_str().unwrap()).is_some(), "{a:?}"); }
    for d in v.get("deny").and_then(Json::as_arr).unwrap() { if let Some(s) = d.as_str() { assert_eq!(version(s), None, "{s}"); } }
}

#[test]
fn a_key_runs_only_a_bound_object_new_enough_for_this_platform() {
    let m = manifest(&dep("1.2.0", "both"), "[]");
    let ok = resolve(&m, "windows", &[bound("1.2.0")]).unwrap();
    assert_eq!(ok, vec![Source::Tool(bound("1.2.0"))]);
    assert!(resolve(&m, "windows", &[bound("2.0.0")]).is_ok());
    let gap = |b: &[Binding], p: &str| resolve(&m, p, b).unwrap_err().why;
    assert_eq!(gap(&[], "windows"), "unbound", "never searched for by name");
    assert_eq!(gap(&[bound("1.1.9")], "windows"), "tooOld");
    assert_eq!(gap(&[bound("1.2")], "windows"), "incomparable");
    // A binding for the other system does not count.
    assert_eq!(gap(&[bound("1.2.0")], "macos"), "unbound");
    let win_only = manifest(&dep("1.0.0", "windows"), "[]");
    assert_eq!(resolve(&win_only, "macos", &[]).unwrap_err().why, "platform");
    assert_eq!(resolve(&win_only, "macos", &[]).unwrap_err().code(), Code::DependencyMissing);
    // An asset of the package needs no binding; its digest is what trust binds to.
    let asset = manifest("[]", &format!(r#"[{{"key":"toolA","platform":"both","sha256":"{}","data":"QQ=="}}]"#, "ab".repeat(32)));
    assert_eq!(resolve(&asset, "macos", &[]).unwrap(), vec![Source::Asset { key: "toolA".into(), digest: "ab".repeat(32) }]);
}

#[test]
fn any_change_voids_trust_and_names_what_changed() {
    let m = manifest(&dep("1.0.0", "both"), "[]");
    let rec = |m: &Json, digest: &str, b: Binding| TrustRecord::new("install-1", "local", m, digest, "windows", &resolve(m, "windows", &[b]).unwrap());
    let base = rec(&m, "d1", bound("1.0.0"));
    let mut store = TrustStore::default();
    assert_eq!(store.check(&base), TrustState::New, "default is not trusted");
    store.trust(base.clone());
    assert_eq!(store.check(&base), TrustState::Trusted);
    // Only the version: a legal rebuild still needs new trust.
    let mut v = m.clone();
    if let Json::Obj(o) = &mut v { for (k, x) in o.iter_mut() { if k == "version" { *x = Json::str("1.0.1"); } } }
    assert_eq!(store.check(&rec(&v, "d1", bound("1.0.0"))), TrustState::Changed(vec!["version"]));
    // One character of the body changes the package digest.
    assert_eq!(store.check(&rec(&m, "d2", bound("1.0.0"))), TrustState::Changed(vec!["packageDigest"]));
    // The bound tool updated or swapped: version or content fingerprint.
    assert_eq!(store.check(&rec(&m, "d1", bound("1.0.1"))), TrustState::Changed(vec!["tools"]));
    let swapped = Binding { fingerprint: "e2".repeat(32), ..bound("1.0.0") };
    assert_eq!(store.check(&rec(&m, "d1", swapped)), TrustState::Changed(vec!["tools"]));
    // Same name, other publisher.
    let other = Binding { publisher: "Someone Else".into(), ..bound("1.0.0") };
    assert_eq!(store.check(&rec(&m, "d1", other)), TrustState::Changed(vec!["tools"]));
    // Rolling back to the trusted version is trusted again only as the exact record.
    assert_eq!(store.check(&base), TrustState::Trusted);
    store.revoke("install-1");
    assert_eq!(store.check(&base), TrustState::New);
}

#[test]
fn asset_bytes_are_part_of_trust() {
    let a = |sha: &str| manifest("[]", &format!(r#"[{{"key":"toolA","platform":"both","sha256":"{sha}","data":"QQ=="}}]"#));
    let rec = |m: &Json| TrustRecord::new("i", "local", m, "d", "windows", &resolve(m, "windows", &[]).unwrap());
    let r1 = rec(&a(&"ab".repeat(32)));
    let r2 = rec(&a(&"cd".repeat(32)));
    assert_eq!(r1.diff(&r2), vec!["assets", "tools"]);
}

#[test]
fn the_call_is_an_exact_list_never_a_command_line() {
    let keys = vec!["toolA".to_string()];
    let r = parse_exec(&j(r#"{"key":"toolA","args":["--upper","a b; rm -rf"],"stdin":"第一行\n"}"#), &keys).unwrap();
    assert_eq!(r.args, vec!["--upper", "a b; rm -rf"], "kept as two separate argv entries");
    assert_eq!(encode_jcs(&r.to_json()), r#"{"args":["--upper","a b; rm -rf"],"key":"toolA","stdin":"第一行\n"}"#);
    let bad = |s: &str| parse_exec(&j(s), &keys).unwrap_err();
    assert_eq!(bad(r#"{"key":"toolB","args":[],"stdin":""}"#), Code::PermissionDenied);
    assert_eq!(bad(r#"{"key":"toolA","args":[],"stdin":"","cwd":"/"}"#), Code::ArgInvalid);
    assert_eq!(bad(r#"{"key":"toolA","args":[]}"#), Code::ArgInvalid);
    assert_eq!(bad(r#"{"key":"toolA","args":"--x","stdin":""}"#), Code::ArgInvalid);
    assert_eq!(bad(r#"{"key":"toolA","args":[1],"stdin":""}"#), Code::ArgInvalid);
    assert_eq!(bad(r#"{"key":"toolA","args":["a\u0000b"],"stdin":""}"#), Code::ArgInvalid);
    assert_eq!(bad(r#"{"key":"toolA","args":[],"stdin":null}"#), Code::ArgInvalid);
    let many = format!(r#"{{"key":"toolA","args":[{}],"stdin":""}}"#, vec!["\"a\""; ARGS_MAX + 1].join(","));
    assert_eq!(bad(&many), Code::LimitExceeded);
    let long = format!(r#"{{"key":"toolA","args":["{}"],"stdin":""}}"#, "a".repeat(ARG_BYTES_MAX + 1));
    assert_eq!(bad(&long), Code::LimitExceeded);
}

#[test]
fn streams_are_limited_before_they_are_decoded_and_never_cut_short() {
    let at = vec![b'a'; STREAM_MAX];
    assert_eq!(decode_streams(&at, b"").unwrap().0.len(), STREAM_MAX);
    let over = vec![b'a'; STREAM_MAX + 1];
    assert_eq!(decode_streams(&over, b""), Err(Code::LimitExceeded));
    assert_eq!(decode_streams(b"", &over), Err(Code::LimitExceeded));
    // Over the limit and undecodable: the limit decides, nothing is decoded in part.
    let mut bad_over = over.clone(); bad_over[0] = 0xff;
    assert_eq!(decode_streams(&bad_over, b""), Err(Code::LimitExceeded));
    // Strict UTF-8 per stream; a split multi-byte character is not repaired.
    assert_eq!(decode_streams("中".as_bytes()[..2].as_ref(), b""), Err(Code::ToolFailed));
    assert_eq!(decode_streams(b"ok\r\n", "错误\n".as_bytes()).unwrap(), ("ok\r\n".into(), "错误\n".into()), "line ends kept");
}

#[test]
fn v4_tool_return_is_an_ordinary_reply_that_is_not_a_success() {
    let v = boundary("tool-return");
    let s = ToolScript::Exit { code: v.get("exitCode").and_then(Json::as_int).unwrap() as i32,
        stdout: hex(v.get("stdoutHex").and_then(Json::as_str).unwrap()).unwrap(), stderr: hex(v.get("stderrHex").and_then(Json::as_str).unwrap()).unwrap() };
    match settle(&s) {
        Settle::Reply { value, zero } => { assert_eq!(encode_jcs(&value), encode_jcs(v.get("reply").unwrap())); assert!(!zero, "exit 1 leaves the row failed"); }
        other => panic!("{other:?}"),
    }
}

#[test]
fn v4_tool_decode_fails_without_a_reply() {
    let v = boundary("tool-decode");
    let s = ToolScript::Exit { code: 1, stdout: hex(v.get("stdoutHex").and_then(Json::as_str).unwrap()).unwrap(), stderr: hex(v.get("stderrHex").and_then(Json::as_str).unwrap()).unwrap() };
    assert_eq!(settle(&s), Settle::Fail { code: Code::parse(v.get("end").and_then(Json::as_str).unwrap()).unwrap(), exit_zero: Some(false) });
    // Exit 0 with an undecodable stream is not a confirmed success either.
    assert_eq!(settle(&ToolScript::Exit { code: 0, stdout: vec![0xff], stderr: vec![] }), Settle::Fail { code: Code::ToolFailed, exit_zero: Some(true) });
    assert_eq!(settle(&ToolScript::Crash), Settle::Fail { code: Code::ToolFailed, exit_zero: None });
}

#[test]
fn the_fake_tool_only_records() {
    let req = ExecRequest { key: "toolA".into(), args: vec!["x".into()], stdin: "s".into() };
    let mut t = FakeTool::new(ToolScript::NotStarted);
    assert_eq!(t.handle(&req, "f"), ToolScript::NotStarted);
    assert!(t.received.is_empty(), "nothing launched, nothing received");
    let mut t = FakeTool::new(ToolScript::Exit { code: 0, stdout: b"X".to_vec(), stderr: vec![] });
    t.handle(&req, "f");
    assert_eq!(t.received, vec![(req.clone(), "f".to_string())]);
    assert_eq!(req.digest().len(), 64);
    assert!(NOTICE.starts_with("此脚本可启动外部程序"));
}

/// Review P2-D6 F-14 (P3-06): the run path's trust ledger keeps exactly one trusted record
/// per installation (S4). After an upgrade is trusted, the old record is Changed again, so
/// a rollback is shown as a difference and needs new trust; a same-version rebuild with
/// other bytes never matches; trust is never shared across installations.
#[test]
fn trust_is_one_record_per_installation() {
    let m = |v: &str| { let mut m = manifest(&dep("1.0.0", "both"), "[]"); if let Json::Obj(o) = &mut m { for (k, x) in o.iter_mut() { if k == "version" { *x = Json::str(v); } } } m };
    let rec = |install: &str, m: &Json, digest: &str| TrustRecord::new(install, "local", m, digest, "windows", &resolve(m, "windows", &[bound("1.0.0")]).unwrap());
    let (old, new) = (rec("install-1", &m("1.0.0"), "d1"), rec("install-1", &m("1.0.1"), "d2"));
    let mut store = TrustStore::default();
    store.trust(old.clone());
    store.trust(new.clone());
    assert_eq!(store.check(&new), TrustState::Trusted);
    assert_eq!(store.check(&old), TrustState::Changed(vec!["version", "packageDigest"]), "a rollback asks again");
    assert_eq!(store.check(&rec("install-1", &m("1.0.1"), "d3")), TrustState::Changed(vec!["packageDigest"]), "same version, other bytes");
    assert_eq!(store.check(&rec("install-2", &m("1.0.1"), "d2")), TrustState::New, "trust belongs to one installation");
}
