//! Work order 10: vectors against the design package, plus K1/K2 checks (work order 11)
//! that only need the package carrier.
use cs_contract::errors::Code;
use cs_contract::json::{self, Json, ParseOptions};
use cs_contract::package::{import_bytes, import_text, StructuralOnly};
use cs_fixtures::*;

fn s(j: &Json, k: &str) -> String { j.get(k).and_then(Json::as_str).unwrap_or_else(|| panic!("{k}")).to_string() }

#[test]
fn four_sets_counts_and_unique_ids() {
    let v = load_vectors(&design_dir());
    for (set, n) in [(&v.samples, 6), (&v.frames, 15), (&v.traces, 45), (&v.boundaries, 23)] {
        let its = items(set);
        assert_eq!(its.len(), n);
        let mut ids: Vec<String> = its.iter().map(|i| s(i, "id")).collect();
        ids.sort(); ids.dedup();
        assert_eq!(ids.len(), n, "duplicate ids");
    }
}

#[test]
fn six_samples_twelve_digests() {
    let dir = design_dir();
    let v = load_vectors(&dir);
    let k5 = k5_samples(&dir);
    assert_eq!(k5.len(), 6);
    for (item, raw) in items(&v.samples).iter().zip(&k5) {
        let id = s(item, "id");
        assert_eq!(raw.len() as i64, item.get("bytes").and_then(Json::as_int).unwrap(), "{id} bytes");
        assert_eq!(digest(raw.as_bytes()), s(item, "raw"), "{id} raw digest");
        let p = import_text(raw, &StructuralOnly).unwrap_or_else(|e| panic!("{id}: {e:?}"));
        assert_eq!(p.id(), id);
        assert_eq!(p.digest, s(item, "package"), "{id} package digest");
        assert_eq!(p.output(), s(item, "out"));
        assert!(cs_contract::package::check_sdk(&p).is_ok());
    }
}

#[test]
fn ai_spec_sample_is_byte_equal_local_trim() {
    let dir = design_dir();
    let ai = ai_spec_samples(&dir);
    let k5 = k5_samples(&dir);
    assert!(ai.iter().any(|x| x == &k5[0]), "spec sample differs from K5 local.trim");
}

#[test]
fn frames_head_digest_and_canonical_body() {
    let v = load_vectors(&design_dir());
    assert_eq!(v.frames.get("wire").and_then(Json::as_int), Some(1));
    for f in items(&v.frames) {
        let id = s(f, "id");
        let body = s(f, "body");
        let head = s(f, "head");
        assert_eq!(u32::from_str_radix(&head, 16).unwrap() as usize, body.len(), "{id} head");
        let bytes = frame_bytes(f);
        assert_eq!(digest(&bytes), s(f, "sha256"), "{id} frame digest");
        let parsed = json::parse(&body, &ParseOptions::WIRE).unwrap();
        assert_eq!(json::encode_jcs(&parsed), body, "{id} JCS re-encode");
    }
}

#[test]
fn one_byte_change_is_located() {
    let dir = design_dir();
    let k5 = k5_samples(&dir);
    let mut b = k5[0].clone().into_bytes();
    let at = 200;
    b[at] ^= 0x01;
    assert_eq!(first_diff(k5[0].as_bytes(), &b), Some(at));
    assert_ne!(digest(&b), digest(k5[0].as_bytes()));
    assert_eq!(first_diff(b"abc", b"abc"), None);
    assert_eq!(first_diff(b"abc", b"ab"), Some(2));
}

// ---- K1 / K2 boundaries (work order 11) ---------------------------------------------

fn trim(dir: &std::path::Path) -> String { k5_samples(dir)[0].clone() }

#[test]
fn transport_forms() {
    let dir = design_dir();
    let v = load_vectors(&dir);
    let b = find(&v.boundaries, "transport");
    let lf = trim(&dir);
    let want = s(b, "package");
    let crlf = format!("\u{FEFF}{}", lf.replace('\n', "\r\n"));
    let nofinal = lf.trim_end_matches('\n').to_string();
    for t in [&crlf, &nofinal, &lf] {
        assert_eq!(import_bytes(t.as_bytes(), &StructuralOnly).unwrap().digest, want);
    }
    let extra = format!("{lf}\n");
    assert_eq!(import_text(&extra, &StructuralOnly).unwrap_err().code, Code::FormatInvalid);
    let bare = lf.replacen('\n', "\r", 1);
    assert_eq!(import_text(&bare, &StructuralOnly).unwrap_err().code, Code::FormatInvalid);
    let two_bom = format!("\u{FEFF}\u{FEFF}{lf}");
    assert_eq!(import_text(&two_bom, &StructuralOnly).unwrap_err().code, Code::FormatInvalid);
}

fn with_manifest(dir: &std::path::Path, f: impl FnOnce(&mut Json)) -> String {
    let t = trim(dir);
    let mut lines: Vec<&str> = t.splitn(3, '\n').collect();
    let mut m = json::parse(&lines[1]["// @manifest ".len()..], &ParseOptions::MANIFEST).unwrap();
    f(&mut m);
    let l2 = format!("// @manifest {}", json::encode_jcs(&m));
    lines[1] = &l2;
    lines.join("\n")
}

fn set(m: &mut Json, k: &str, v: Json) {
    if let Json::Obj(o) = m { o.iter_mut().find(|(x, _)| x == k).unwrap().1 = v; }
}

#[test]
fn id_and_version_rules() {
    let dir = design_dir();
    let v = load_vectors(&dir);
    let b = find(&v.boundaries, "id");
    for (k, ok) in [("allow", true), ("deny", false)] {
        for x in b.get(k).and_then(Json::as_arr).unwrap() {
            let x = x.as_str().unwrap();
            assert_eq!(cs_contract::package::valid_id(x), ok, "id {x}");
            let t = with_manifest(&dir, |m| set(m, "id", Json::str(x)));
            assert_eq!(import_text(&t, &StructuralOnly).is_ok(), ok, "import id {x}");
        }
    }
    let b = find(&v.boundaries, "version");
    for (k, ok) in [("allow", true), ("deny", false)] {
        for x in b.get(k).and_then(Json::as_arr).unwrap() {
            assert_eq!(cs_contract::package::valid_version(x), ok, "version {x:?}");
            let t = with_manifest(&dir, |m| set(m, "version", x.clone()));
            assert_eq!(import_text(&t, &StructuralOnly).is_ok(), ok);
        }
    }
}

#[test]
fn emoji_and_forbidden() {
    let dir = design_dir();
    let v = load_vectors(&dir);
    let b = find(&v.boundaries, "emoji");
    let e = s(b, "value");
    assert_eq!(e.chars().count() as i64, b.get("scalars").and_then(Json::as_int).unwrap());
    let t = with_manifest(&dir, |m| set(m, "name", Json::str(&e)));
    assert!(import_text(&t, &StructuralOnly).is_ok());
    let t = with_manifest(&dir, |m| set(m, "name", Json::str("a\u{202E}b")));
    assert_eq!(import_text(&t, &StructuralOnly).unwrap_err().code, Code::FormatInvalid);
    // Escaped form of a forbidden scalar is also refused.
    let t = trim(&dir).replacen("\"name\":\"", "\"name\":\"\\u202e", 1);
    assert_eq!(import_text(&t, &StructuralOnly).unwrap_err().code, Code::FormatInvalid);
}

#[test]
fn position_of_duplicate_key() {
    let dir = design_dir();
    let v = load_vectors(&dir);
    let b = find(&v.boundaries, "position");
    let t = trim(&dir);
    let mut lines: Vec<&str> = t.splitn(3, '\n').collect();
    let raw = s(b, "rawLine");
    lines[1] = &raw;
    let d = import_text(&lines.join("\n"), &StructuralOnly).unwrap_err();
    assert_eq!(d.code.as_str(), s(b, "code"));
    assert_eq!(d.line, Some(b.get("line").and_then(Json::as_int).unwrap() as usize));
    assert_eq!(d.column, Some(b.get("column").and_then(Json::as_int).unwrap() as usize));
}

#[test]
fn budgets_minus_zero_plus() {
    use cs_contract::package::*;
    let dir = design_dir();
    // V4 "budgets": the limits and the -1/0/+1 expectations are the vector's own.
    let v = find(&load_vectors(&dir).boundaries, "budgets").clone();
    let lim = v.get("limits").unwrap();
    let n = |k: &str| lim.get(k).and_then(Json::as_int).unwrap() as usize;
    assert_eq!((n("raw"), n("normalized"), n("manifest"), n("decodedAssets"), n("depth")), (LIMIT_RAW, LIMIT_NORMALIZED, LIMIT_MANIFEST, LIMIT_DECODED_ASSETS, MAX_DEPTH));
    assert_eq!(cs_contract::json::encode_jcs(v.get("offsets").unwrap()), "[-1,0,1]");
    assert_eq!(cs_contract::json::encode_jcs(v.get("withinBudget").unwrap()), "[true,true,false]");
    let base = trim(&dir);
    // raw: pad with trailing spaces inside the body's last comment-free line? Use a JS comment line.
    let make = |total: usize| -> String {
        // insert a line "//xxxx" before the closing brace so normalized size grows.
        let cut = base.rfind('}').unwrap();
        let fixed = base.len() + 3; // "//" + "\n"
        let pad = total - fixed;
        format!("{}//{}\n{}", &base[..cut], "x".repeat(pad), &base[cut..])
    };
    for (off, ok) in [(-1i64, true), (0, true), (1, false)] {
        let t = make((LIMIT_NORMALIZED as i64 + off) as usize);
        assert_eq!(t.len() as i64, LIMIT_NORMALIZED as i64 + off);
        let r = import_text(&t, &StructuralOnly);
        assert_eq!(r.is_ok(), ok, "normalized {off}");
        if !ok { assert_eq!(r.unwrap_err().code, Code::LimitExceeded); }
    }
    // raw transport: CRLF doubles line ends; fill with many short lines.
    let lines_needed = |raw_total: usize| -> String {
        let crlf = format!("\u{FEFF}{}", base.replace('\n', "\r\n"));
        let pad = raw_total - crlf.len();
        // pad with spaces at the end of line 1? Not allowed. Use one "//" comment line in CRLF.
        let cut = crlf.rfind('}').unwrap();
        format!("{}//{}\r\n{}", &crlf[..cut], "x".repeat(pad - 4), &crlf[cut..])
    };
    for (off, ok) in [(-1i64, true), (0, true), (1, false)] {
        let t = lines_needed((LIMIT_RAW as i64 + off) as usize);
        assert_eq!(t.len() as i64, LIMIT_RAW as i64 + off);
        let r = import_bytes(t.as_bytes(), &StructuralOnly);
        // These are also above the normalized limit, so only check the raw gate code at +1.
        if !ok { assert_eq!(r.unwrap_err().code, Code::LimitExceeded); }
    }
    // manifest: pad description? length-limited. Use JSON whitespace inside line 2.
    for (off, ok) in [(-1i64, true), (0, true), (1, false)] {
        let t = base.clone();
        let mut ls: Vec<String> = t.splitn(3, '\n').map(String::from).collect();
        let m = &ls[1]["// @manifest ".len()..];
        let pad = (LIMIT_MANIFEST as i64 + off) as usize - m.len();
        ls[1] = format!("// @manifest {{{}{}", " ".repeat(pad), &m[1..]);
        let r = import_text(&ls.join("\n"), &StructuralOnly);
        assert_eq!(r.is_ok(), ok, "manifest {off}");
        if !ok { assert_eq!(r.unwrap_err().code, Code::LimitExceeded); }
    }
    // depth 12 via a settings default? Only scalars allowed; check parser depth directly.
    for (d, ok) in [(11usize, true), (12, true), (13, false)] {
        let doc = format!("{}{}", "[".repeat(d), "]".repeat(d));
        let r = json::parse(&doc, &ParseOptions::MANIFEST);
        assert_eq!(r.is_ok(), ok, "depth {d}");
    }
}

#[test]
fn decoded_assets_budget() {
    use cs_contract::package::*;
    let dir = design_dir();
    for (off, ok) in [(-1i64, true), (0, true), (1, false)] {
        let n = (LIMIT_DECODED_ASSETS as i64 + off) as usize;
        let data = vec![0x41u8; n];
        let t = with_manifest(&dir, |m| {
            set(m, "tier", Json::str("high"));
            set(m, "permissions", Json::Arr(vec![Json::obj(vec![("op", Json::str("local.exec")), ("key", Json::str("toolA"))])]));
            set(m, "assets", Json::Arr(vec![Json::obj(vec![
                ("key", Json::str("toolA")), ("platform", Json::str("both")),
                ("sha256", Json::str(&cs_contract::sha256_hex(&data))), ("data", Json::str(&base64_encode(&data))),
            ])]));
        });
        let r = import_text(&t, &StructuralOnly);
        assert_eq!(r.is_ok(), ok, "assets {off}: {:?}", r.as_ref().err());
        if !ok { assert_eq!(r.unwrap_err().code, Code::LimitExceeded); }
    }
}

#[test]
fn tool_denied_at_import() {
    let dir = design_dir();
    let v = load_vectors(&dir);
    let b = find(&v.boundaries, "tool-denied");
    let t = with_manifest(&dir, |m| {
        set(m, "permissions", b.get("permissions").unwrap().clone());
        set(m, "dependencies", b.get("dependencies").unwrap().clone());
        set(m, "tier", Json::str(&s(b, "tier")));
    });
    let d = import_text(&t, &StructuralOnly).unwrap_err();
    assert_eq!(d.code.as_str(), s(b, "expect"));
    assert_eq!(d.field.as_deref(), Some("/tier"));
}

#[test]
fn duplicate_service() {
    let dir = design_dir();
    let v = load_vectors(&dir);
    let b = find(&v.boundaries, "duplicate-service");
    let k5 = k5_samples(&dir);
    let tr = import_text(&k5[1], &StructuralOnly).unwrap();
    assert_eq!(tr.id(), s(b, "sample"));
    // Two translate permissions with the same service but different credentials.
    let t = k5[1].clone();
    let mut ls: Vec<String> = t.splitn(3, '\n').map(String::from).collect();
    let mut m = json::parse(&ls[1]["// @manifest ".len()..], &ParseOptions::MANIFEST).unwrap();
    let secrets: Vec<String> = b.get("setSecrets").and_then(Json::as_arr).unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
    let perm0 = m.get("permissions").and_then(Json::as_arr).unwrap()[0].clone();
    let mut perms = vec![];
    let mut settings: Vec<Json> = m.get("settings").and_then(Json::as_arr).unwrap().iter()
        .filter(|x| x.get("type").and_then(Json::as_str) != Some("secret")).cloned().collect();
    for sname in &secrets {
        settings.push(Json::obj(vec![("key", Json::str(sname)), ("label", Json::str(sname)), ("type", Json::str("secret")), ("required", Json::Bool(true))]));
        let mut p = perm0.clone();
        set(&mut p, "credential", Json::str(sname));
        perms.push(p);
    }
    set(&mut m, "settings", Json::Arr(settings));
    set(&mut m, "permissions", Json::Arr(perms));
    ls[1] = format!("// @manifest {}", json::encode_jcs(&m));
    let d = import_text(&ls.join("\n"), &StructuralOnly).unwrap_err();
    assert_eq!(d.code.as_str(), s(b, "expect"));
    assert_eq!(d.field.as_deref(), Some("/permissions/1"), "{d:?}");
}

#[test]
fn sdk_compatibility_after_format() {
    let dir = design_dir();
    for (sdk, ok) in [("1.0", true), ("1.1", false), ("2.0", false), ("0.9", false)] {
        let t = with_manifest(&dir, |m| set(m, "sdk", Json::str(sdk)));
        let p = import_text(&t, &StructuralOnly).unwrap();
        assert_eq!(cs_contract::package::check_sdk(&p).is_ok(), ok, "sdk {sdk}");
        if !ok { assert_eq!(cs_contract::package::check_sdk(&p).unwrap_err(), Code::SdkUnsupported); }
    }
}

#[test]
fn settings_all_omitted_and_removed_option() {
    use cs_contract::settings::{resolve, Resolve};
    let dir = design_dir();
    let v = load_vectors(&dir);
    let b = find(&v.boundaries, "settings-all");
    let m = b.get("manifest").unwrap().clone();
    // The manifest validates as a package.
    let t = with_manifest(&dir, |x| *x = m.clone());
    let t = t.replace("return { type: \"text\"", "return { type: \"text\"");
    let p = import_text(&t, &StructuralOnly).unwrap();
    assert_eq!(p.id(), "fixture.settings");
    let fields = m.get("settings").and_then(Json::as_arr).unwrap();
    let got = resolve(fields, b.get("user").unwrap()).unwrap();
    assert_eq!(json::encode_jcs(&got), json::encode_jcs(b.get("expectedSettings").unwrap()));
    let o = find(&v.boundaries, "settings-omitted");
    let got = resolve(fields, o.get("user").unwrap()).unwrap();
    assert_eq!(json::encode_jcs(&got), json::encode_jcs(o.get("expectedSettings").unwrap()));
    for k in o.get("absent").and_then(Json::as_arr).unwrap() { assert!(got.get(k.as_str().unwrap()).is_none()); }
    // Removed option: stored previous value must be re-selected, zero starts.
    let r = b.get("removedOption").unwrap();
    let mut f2 = fields.to_vec();
    for f in f2.iter_mut() {
        if f.get("key").and_then(Json::as_str) == Some("tone") { set(f, "options", r.get("options").unwrap().clone()); }
    }
    let user = Json::obj(vec![("tone", r.get("previous").unwrap().clone())]);
    assert_eq!(resolve(&f2, &user), Err(Resolve::Reselect("tone".into())));
}

#[test]
fn ask_answers_and_invalid_fields() {
    use cs_contract::settings::resolve;
    use cs_contract::package::validate_field;
    let v = load_vectors(&design_dir());
    let b = find(&v.boundaries, "ask");
    for k in ["single", "multi"] {
        let c = b.get(k).unwrap();
        let fields = c.get("fields").and_then(Json::as_arr).unwrap();
        for (i, f) in fields.iter().enumerate() { assert!(validate_field(f, &format!("/fields/{i}"), false).is_ok()); }
        let got = resolve(fields, c.get("user").unwrap()).unwrap();
        assert_eq!(json::encode_jcs(&got), json::encode_jcs(c.get("answer").unwrap()), "{k}");
    }
    let base = b.get("multi").unwrap().get("fields").and_then(Json::as_arr).unwrap()[1].clone();
    for patch in b.get("invalid").and_then(Json::as_arr).unwrap() {
        let mut f = base.clone();
        for (k, val) in patch.as_obj().unwrap() { set(&mut f, k, val.clone()); }
        assert!(validate_field(&f, "/fields/0", false).is_err(), "{patch:?}");
    }
    // Secrets are not allowed in ask fields.
    let sec = Json::obj(vec![("key", Json::str("t")), ("label", Json::str("t")), ("type", Json::str("secret")), ("required", Json::Bool(true))]);
    assert!(validate_field(&sec, "/fields/0", false).is_err());
}

#[test]
fn traces_structure() {
    use cs_contract::errors::Code;
    let v = load_vectors(&design_dir());
    let cols = v.traces.get("columns").and_then(Json::as_arr).unwrap();
    assert_eq!(cols.len(), 7);
    let base = v.traces.get("base").and_then(Json::as_obj).unwrap();
    for t in items(&v.traces) {
        let id = s(t, "id");
        let mut keys: Vec<&str> = t.as_obj().unwrap().iter().map(|(k, _)| k.as_str()).collect();
        keys.sort();
        assert_eq!(keys, ["events", "expect", "id", "initial"], "{id}");
        for (k, _) in t.get("initial").and_then(Json::as_obj).unwrap() {
            // Overrides either replace a base key or add a scenario switch; record new ones.
            let _ = base.iter().any(|(b, _)| b == k);
        }
        let e = t.get("expect").unwrap();
        let counts = e.get("counts").and_then(Json::as_arr).unwrap();
        assert_eq!(counts.len(), cols.len(), "{id}");
        assert!(counts.iter().all(|c| matches!(c, Json::Null) || c.as_int().map(|n| n >= 0).unwrap_or(false)), "{id}"); // null = unknown count
        let end = s(e, "end");
        assert!(end == "OK" || end == "noRun" || Code::parse(&end).is_some(), "{id} end {end}");
        assert!(!t.get("events").and_then(Json::as_arr).unwrap().is_empty());
    }
    let tb = find(&v.traces, "trim-basic");
    let e = tb.get("expect").unwrap();
    assert_eq!(json::encode_jcs(e.get("counts").unwrap()), "[1,1,1,0,0,0,1]");
    assert_eq!(s(e, "delivery"), "copied");
}

/// P3-05 (mutation M13): the raw-size gate runs before decoding. One byte over the limit
/// is LIMIT_EXCEEDED even when the bytes are not UTF-8; at the limit the same bytes reach
/// the decoder and fail as FORMAT_INVALID. (The +1 vector above is also over the
/// normalized limit, so it cannot tell the two gates apart.)
#[test]
fn raw_gate_comes_before_decoding() {
    use cs_contract::package::LIMIT_RAW;
    assert_eq!(import_bytes(&vec![0xFFu8; LIMIT_RAW + 1], &StructuralOnly).unwrap_err().code, Code::LimitExceeded);
    assert_eq!(import_bytes(&vec![0xFFu8; LIMIT_RAW], &StructuralOnly).unwrap_err().code, Code::FormatInvalid);
}
