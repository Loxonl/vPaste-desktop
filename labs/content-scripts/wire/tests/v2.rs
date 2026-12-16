//! Work order 12: V2 frames, both directions, against the design vectors.
use cs_contract::errors::{Code, Phase, WireError};
use cs_contract::json::{self, Json, ParseOptions};
use cs_fixtures::*;
use cs_wire::session::{Exec, ExecEvent, Host, HostEvent, Violation};
use cs_wire::*;
use std::collections::VecDeque;

const RUN: &str = "11111111111111111111111111111111";
const CH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct V { f: Vec<(String, Json)> }
impl V {
    fn load() -> V {
        let v = load_vectors(&design_dir());
        V { f: items(&v.frames).iter().map(|i| (i.get("id").and_then(Json::as_str).unwrap().to_string(), i.clone())).collect() }
    }
    fn item(&self, id: &str) -> &Json { &self.f.iter().find(|(k, _)| k == id).unwrap().1 }
    fn bytes(&self, id: &str) -> Vec<u8> { frame_bytes(self.item(id)) }
    fn json(&self, id: &str) -> Json { json::parse(self.item(id).get("body").and_then(Json::as_str).unwrap(), &ParseOptions::WIRE).unwrap() }
}

fn ids(list: &[&str]) -> Box<dyn FnMut() -> String> {
    let mut q: VecDeque<String> = list.iter().map(|s| s.to_string()).collect();
    Box::new(move || q.pop_front().expect("request id"))
}

fn pair() -> (Host, Exec) {
    (Host::new(RUN, "test-02", CH, ids(&["22222222222222222222222222222222", "33333333333333333333333333333333"])), Exec::new(RUN, "test-02"))
}

fn args(v: &V, id: &str) -> Json { v.json(id).get("args").unwrap().clone() }

/// Drive the normal mail path; stop after frame `upto` has been delivered to its receiver.
fn drive(v: &V, upto: &str) -> (Host, Exec) {
    let (mut h, mut j) = pair();
    let steps = ["F01", "F02", "F03", "F04", "F05", "F06", "F07", "F08", "F09", "F10", "F11"];
    for id in steps {
        match id {
            "F01" => { let b = h.hello(); assert_eq!(b, v.bytes("F01")); assert_eq!(j.receive(&b), vec![ExecEvent::Hello]); }
            "F02" => { let b = j.ready(); assert_eq!(b, v.bytes("F02")); assert_eq!(h.receive(&b), vec![HostEvent::Ready]); }
            "F03" => {
                let m = Msg::from_json(&v.json("F03"), Dir::HostToExec).unwrap();
                let b = h.start(m); assert_eq!(b, v.bytes("F03"));
                assert!(matches!(j.receive(&b).as_slice(), [ExecEvent::Start { .. }]));
            }
            "F04" => {
                let b = j.call("ui.ask", args(v, "F04")).unwrap(); assert_eq!(b, v.bytes("F04"));
                assert!(matches!(h.receive(&b).as_slice(), [HostEvent::Call { seq: 1, .. }]));
            }
            "F05" => {
                let b = h.reply(1, v.json("F05").get("value").unwrap().clone()); assert_eq!(b, v.bytes("F05"));
                assert!(matches!(j.receive(&b).as_slice(), [ExecEvent::Reply { seq: 1, .. }]));
            }
            "F06" => {
                let b = j.call("mail.send", args(v, "F06")).unwrap(); assert_eq!(b, v.bytes("F06"));
                assert!(matches!(h.receive(&b).as_slice(), [HostEvent::Call { seq: 2, .. }]));
            }
            "F07" => {
                let b = j.lookup(2); assert_eq!(b, v.bytes("F07"));
                assert_eq!(h.receive(&b), vec![HostEvent::Resend(v.bytes("F08"))]);
            }
            "F08" => { assert_eq!(j.receive(&v.bytes("F08")), vec![ExecEvent::Pending { seq: 2 }]); }
            "F09" => {
                // Host-simulated confirmation accepted once.
                let b = h.reply(2, v.json("F09").get("value").unwrap().clone()); assert_eq!(b, v.bytes("F09"));
                assert!(matches!(j.receive(&b).as_slice(), [ExecEvent::Reply { seq: 2, .. }]));
                // Replay F06 → F09, then F07 → F09; the second settlement is ignored.
                assert_eq!(h.receive(&v.bytes("F06")), vec![HostEvent::Resend(v.bytes("F09"))]);
                assert_eq!(j.receive(&v.bytes("F09")), vec![ExecEvent::Ignored]);
                assert_eq!(h.receive(&v.bytes("F07")), vec![HostEvent::Resend(v.bytes("F09"))]);
                assert_eq!(j.receive(&v.bytes("F09")), vec![ExecEvent::Ignored]);
            }
            "F10" => {
                let b = j.result(v.json("F10").get("value").unwrap().clone()).unwrap(); assert_eq!(b, v.bytes("F10"));
                assert!(matches!(h.receive(&b).as_slice(), [HostEvent::Result(_)]));
            }
            "F11" => {
                let b = h.finish(None, "receipt"); assert_eq!(b, v.bytes("F11"));
                assert!(matches!(j.receive(&b).as_slice(), [ExecEvent::Finish { .. }]));
            }
            _ => unreachable!(),
        }
        if id == upto { break; }
    }
    (h, j)
}

#[test]
fn normal_duplicate_and_lookup() {
    let v = V::load();
    let (mut h, mut j) = drive(&v, "F11");
    assert_eq!(h.accepted_calls, 2);
    assert_eq!(h.eof(), HostEvent::CleanEof);
    assert_eq!(j.eof(), ExecEvent::CleanEof);
}

#[test]
fn streaming_split_and_merge() {
    let v = V::load();
    // Whole-frame reference run on the host side, then byte-by-byte, then F06+F07 glued.
    let j_frames = ["F02", "F04", "F06", "F07"];
    let run = |chunks: Vec<Vec<u8>>| {
        let mut h = Host::new(RUN, "test-02", CH, ids(&["22222222222222222222222222222222", "33333333333333333333333333333333"]));
        h.hello();
        let mut evs = Vec::new();
        for c in chunks {
            for e in h.receive(&c) {
                match &e {
                    HostEvent::Ready => { h.start(Msg::from_json(&v.json("F03"), Dir::HostToExec).unwrap()); }
                    HostEvent::Call { seq: 1, .. } => { h.reply(1, v.json("F05").get("value").unwrap().clone()); }
                    _ => {}
                }
                evs.push(e);
            }
        }
        evs
    };
    let whole: Vec<Vec<u8>> = j_frames.iter().map(|id| v.bytes(id)).collect();
    let all: Vec<u8> = whole.concat();
    let reference = run(whole.clone());
    assert_eq!(reference.len(), 4);
    assert_eq!(run(all.iter().map(|b| vec![*b]).collect()), reference);
    let glued = vec![v.bytes("F02"), v.bytes("F04"), [v.bytes("F06"), v.bytes("F07")].concat()];
    assert_eq!(run(glued), reference);
    // Exec side byte-by-byte.
    let mut j = Exec::new(RUN, "test-02");
    let mut n = 0;
    for b in [v.bytes("F01"), v.bytes("F03")].concat() { n += j.receive(&[b]).len(); }
    assert_eq!(n, 2);
    // Head 01000000 passes the length check only.
    let mut d = Decoder::new();
    d.push(&[1, 0, 0, 0]);
    assert_eq!(d.next(), Ok(None));
    assert!(d.eof().is_err());
}

#[test]
fn cancel_then_late_frames_discarded() {
    let v = V::load();
    let (mut h, mut j) = drive(&v, "F06");
    let b = h.finish(Some(WireError::new(Code::Cancelled, Phase::Call)), "none");
    assert_eq!(b, v.bytes("F12"));
    assert!(matches!(j.receive(&b).as_slice(), [ExecEvent::Finish { .. }]));
    // Fault injection after close: F09 to J and F10 to H are dropped, not receipts.
    assert!(j.receive(&v.bytes("F09")).is_empty());
    assert!(h.receive(&v.bytes("F10")).is_empty());
    assert!(h.discarded_bytes > 0);
    assert_eq!(h.accepted_calls, 2);
}

#[test]
fn explicit_service_failure() {
    let v = V::load();
    let dir = design_dir();
    let k5 = k5_samples(&dir);
    let pkg = cs_contract::package::import_text(&k5[1], &cs_contract::package::StructuralOnly).unwrap();
    assert_eq!(pkg.id(), "example.translate");
    let mut h = Host::new(RUN, "test-02", CH, ids(&["22222222222222222222222222222222"]));
    let mut j = Exec::new(RUN, "test-02");
    j.receive(&h.hello());
    h.receive(&j.ready());
    let start = Msg::Start { run_id: RUN.into(), mode: "simulation".into(), platform: "windows".into(), source: pkg.canonical.clone(),
        package_digest: pkg.digest.clone(), input: Json::obj(vec![("kind", Json::str("text")), ("text", Json::str("春天"))]),
        settings: Json::obj(Vec::<(&str, Json)>::new()), max_calls: 8, run_ms: 10000 };
    assert!(matches!(j.receive(&h.start(start)).as_slice(), [ExecEvent::Start { .. }]));
    let c = j.call("process.translate", Json::obj(vec![("service", Json::str("translate.demo")), ("text", Json::str("春天")), ("to", Json::str("en"))])).unwrap();
    assert!(matches!(h.receive(&c).as_slice(), [HostEvent::Call { seq: 1, .. }]));
    let e = h.service_failed(1);
    assert_eq!(e, v.bytes("F13"));
    assert_eq!(j.receive(&e), vec![ExecEvent::ServiceFailed { seq: 1 }]);
    let f = j.fail(WireError::new(Code::ServiceFailed, Phase::Call));
    assert_eq!(f, v.bytes("F14"));
    let ev = h.receive(&f);
    assert_eq!(ev.last(), Some(&HostEvent::Fail(WireError::new(Code::ServiceFailed, Phase::Call))));
    let fin = h.finish(Some(WireError::new(Code::ServiceFailed, Phase::Call)), "none");
    assert_eq!(fin, v.bytes("F15"));
}

// ---- negative table (each row reset) ------------------------------------------------

fn reframe(j: &Json) -> Vec<u8> { encode(j) }
fn with(j: &Json, f: impl FnOnce(&mut Vec<(String, Json)>)) -> Json {
    let mut o = j.as_obj().unwrap().to_vec();
    f(&mut o);
    Json::Obj(o)
}
fn head_only(body: &[u8]) -> Vec<u8> { let mut b = (body.len() as u32).to_be_bytes().to_vec(); b.extend_from_slice(body); b }

#[test]
fn m04_m05_bytes() {
    let v = V::load();
    let m04 = reframe(&with(&v.json("F04"), |o| o.retain(|(k, _)| k != "runId")));
    assert_eq!((m04.len() - 4, hex4(&m04)), (153, "00000099".to_string()));
    assert_eq!(digest(&m04), "a3b3ddfebecb77f886779856d5652a1555cf101b3ecbe64b46912736c2304688");
    let m05 = reframe(&with(&v.json("F05"), |o| o.retain(|(k, _)| k != "runId")));
    assert_eq!((m05.len() - 4, hex4(&m05)), (113, "00000071".to_string()));
    assert_eq!(digest(&m05), "31f6b1a7115ff549791ba0a6a29a6d5af7b6387cd95c3e023ff68bd0ca483bd1");
}
fn hex4(b: &[u8]) -> String { b[..4].iter().map(|x| format!("{x:02x}")).collect() }

/// J→H injection after prefix: host must lock PROTOCOL_ERROR with no new delegation.
fn host_rejects(prefix: &str, inject: Vec<u8>, eof: bool, why: Violation) {
    let v = V::load();
    let (mut h, _j) = drive(&v, prefix);
    let calls = h.accepted_calls;
    let ev = h.receive(&inject);
    let got = if eof { h.eof() } else { ev.last().cloned().unwrap_or(HostEvent::CleanEof) };
    assert_eq!(got, HostEvent::Locked(Code::ProtocolError), "{prefix} {why:?}");
    assert_eq!(h.violation, Some(why));
    assert_eq!(h.accepted_calls, calls, "no new delegation");
    let fin = h.finish(Some(WireError::new(Code::ProtocolError, h.phase())), "none");
    assert!(!fin.is_empty());
}

/// H→J injection: J refuses locally and closes without fail; H only sees EOF between frames.
fn exec_closes(prefix: &str, inject: Vec<u8>, eof: bool) {
    let v = V::load();
    let (mut h, mut j) = drive(&v, prefix);
    let calls = h.accepted_calls;
    let ev = j.receive(&inject);
    let closed = if eof { j.eof() } else { ev.last().cloned().unwrap_or(ExecEvent::Ignored) };
    assert_eq!(closed, ExecEvent::Close, "{prefix}");
    assert!(j.is_closed());
    assert_eq!(h.eof(), HostEvent::Locked(Code::Disconnected));
    assert_eq!(h.accepted_calls, calls);
}

#[test]
fn row1_challenge_mismatch() {
    let v = V::load();
    let bad = reframe(&with(&v.json("F02"), |o| { for (k, x) in o.iter_mut() { if k == "challenge" { *x = Json::str(format!("b{}", &CH[1..])); } } }));
    host_rejects("F01", bad, false, Violation::Handshake);
}

#[test]
fn row2_m04() {
    let v = V::load();
    host_rejects("F03", reframe(&with(&v.json("F04"), |o| o.retain(|(k, _)| k != "runId"))), false, Violation::Shape);
}

#[test]
fn row3_m05() {
    let v = V::load();
    exec_closes("F04", reframe(&with(&v.json("F05"), |o| o.retain(|(k, _)| k != "runId"))), false);
}

#[test]
fn row4_seq_extra_runid_lookup() {
    let v = V::load();
    let f4 = v.json("F04");
    host_rejects("F03", reframe(&with(&f4, |o| for (k, x) in o.iter_mut() { if k == "seq" { *x = Json::Int(2); } })), false, Violation::SkippedSeq);
    host_rejects("F03", reframe(&with(&f4, |o| o.push(("extra".into(), Json::Int(1))))), false, Violation::Shape);
    host_rejects("F03", reframe(&with(&f4, |o| for (k, x) in o.iter_mut() { if k == "runId" { *x = Json::str(format!("9{}", &RUN[1..])); } })), false, Violation::RunId);
    host_rejects("F03", v.bytes("F07"), false, Violation::LookupUnsent);
}

#[test]
fn row5_reverse_reply() { let v = V::load(); host_rejects("F03", v.bytes("F05"), false, Violation::Direction); }

#[test]
fn row6_call_to_exec() { let v = V::load(); exec_closes("F04", v.bytes("F04"), false); }

#[test]
fn row7_second_call_before_reply() { let v = V::load(); host_rejects("F04", v.bytes("F06"), false, Violation::ConcurrentCall); }

#[test]
fn row8_same_seq_other_payload_or_early_result() {
    let v = V::load();
    let f6 = v.json("F06");
    let changed = with(&f6, |o| for (k, x) in o.iter_mut() {
        if k == "args" { let mut a = x.as_obj().unwrap().to_vec(); for (ak, av) in a.iter_mut() { if ak == "subject" { *av = Json::str("改"); } } *x = Json::Obj(a); }
    });
    host_rejects("F06", reframe(&changed), false, Violation::SameSeqOtherPayload);
    host_rejects("F06", v.bytes("F10"), false, Violation::EarlyResult);
}

#[test]
fn row9_truncated_to_host() {
    let v = V::load();
    let f4 = v.bytes("F04");
    host_rejects("F03", f4[..2].to_vec(), true, Violation::Truncated);
    host_rejects("F03", f4[..f4.len() - 1].to_vec(), true, Violation::Truncated);
}

#[test]
fn row10_truncated_to_exec() {
    let v = V::load();
    let f5 = v.bytes("F05");
    exec_closes("F04", f5[..2].to_vec(), true);
    exec_closes("F04", f5[..f5.len() - 1].to_vec(), true);
}

fn malformed(v: &V, id: &str) -> Vec<Vec<u8>> {
    let body = v.item(id).get("body").and_then(Json::as_str).unwrap().as_bytes().to_vec();
    let mut utf = body.clone(); utf[0] = 0xFF;
    let dup = { let s = String::from_utf8(body.clone()).unwrap(); let k = v.json(id).get("kind").and_then(Json::as_str).unwrap().to_string(); s.replacen('{', &format!("{{\"kind\":\"{k}\","), 1) };
    let swapped = {
        let o = v.json(id); let pairs = o.as_obj().unwrap();
        let enc = |p: &(String, Json)| format!("{}:{}", json::encode_jcs(&Json::str(&p.0)), json::encode_jcs(&p.1));
        let mut parts: Vec<String> = pairs.iter().map(enc).collect();
        // Parsed order is canonical order; swap the first two pairs.
        parts.swap(0, 1);
        format!("{{{}}}", parts.join(","))
    };
    vec![head_only(&utf), head_only(dup.as_bytes()), head_only(swapped.as_bytes())]
}

#[test]
fn row11_bad_heads_and_bodies_to_host() {
    let v = V::load();
    host_rejects("F03", vec![0, 0, 0, 0], false, Violation::Frame);
    host_rejects("F03", vec![1, 0, 0, 1], false, Violation::Frame);
    for b in malformed(&v, "F04") { host_rejects("F03", b, false, Violation::Body); }
}

#[test]
fn row12_bad_heads_and_bodies_to_exec() {
    let v = V::load();
    exec_closes("F04", vec![0, 0, 0, 0], false);
    exec_closes("F04", vec![1, 0, 0, 1], false);
    for b in malformed(&v, "F05") { exec_closes("F04", b, false); }
}

#[test]
fn row13_eof_between_frames() {
    let v = V::load();
    let (mut h, _) = drive(&v, "F03");
    assert_eq!(h.eof(), HostEvent::Locked(Code::Disconnected));
}

#[test]
fn locked_host_discards_later_bytes() {
    let v = V::load();
    let (mut h, _) = drive(&v, "F04");
    h.receive(&v.bytes("F06"));
    assert_eq!(h.locked(), Some(Code::ProtocolError));
    assert!(h.receive(&v.bytes("F07")).is_empty());
}

// ---------------------------------------------------------------- pre-review: Q1/Q3 boundaries

/// Q1: a length of exactly 16 MiB is a valid header (the decoder waits for the body); one
/// byte more is refused at the header, before anything is buffered.
#[test]
fn q1_length_header_boundaries() {
    let mut d = Decoder::new();
    d.push(&(MAX_BODY as u32).to_be_bytes());
    assert_eq!(d.next(), Ok(None), "exactly 16777216 is allowed");
    assert!(d.eof().is_err(), "EOF inside that body is a truncation");
    let mut d = Decoder::new();
    d.push(&(MAX_BODY as u32 + 1).to_be_bytes());
    assert_eq!(d.next(), Err(FrameError::LengthOutOfRange(16_777_217)));
    assert_eq!(MAX_BODY, 16_777_216);
}

/// Q1: object/array root depth 1, at most 24; integers within ±(2^53-1); no negative zero.
#[test]
fn q1_body_depth_and_integers() {
    let nest = |d: usize| format!("{}{}", "{\"a\":".repeat(d - 1) + "{\"a\":1", "}".repeat(d));
    assert!(decode_body(nest(24).as_bytes()).is_ok());
    assert!(decode_body(nest(25).as_bytes()).is_err());
    assert!(decode_body(br#"{"a":9007199254740991}"#).is_ok());
    assert!(decode_body(br#"{"a":-9007199254740991}"#).is_ok());
    assert!(decode_body(br#"{"a":9007199254740992}"#).is_err());
    assert!(decode_body(br#"{"a":-0}"#).is_err());
    assert!(decode_body(br#"{"a":1.5}"#).is_err());
}

/// Q1: seq is 1..65535 on the wire.
#[test]
fn q1_seq_upper_bound() {
    let v = V::load();
    let f4 = v.json("F04");
    let at = |n: i64| with(&f4, |o| for (k, x) in o.iter_mut() { if k == "seq" { *x = Json::Int(n); } });
    assert!(Msg::from_json(&at(65535), Dir::ExecToHost).is_ok());
    assert!(Msg::from_json(&at(65536), Dir::ExecToHost).is_err());
    assert!(Msg::from_json(&at(0), Dir::ExecToHost).is_err());
}

/// Q3/Q2: at most one lookup per unresolved seq; a second is a protocol error.
#[test]
fn q3_second_lookup_for_the_same_seq() {
    let v = V::load();
    host_rejects("F07", v.bytes("F07"), false, Violation::LookupTwice);
}

/// Q2: the handshake gets 5 s on H's clock; past it H locks TIMEOUT in prepare, a late ready
/// is discarded and nothing ever starts.
#[test]
fn q2_handshake_times_out_after_five_seconds() {
    let v = V::load();
    let (mut h, _j) = drive(&v, "F01");
    assert_eq!(h.handshake_tick(cs_wire::session::HANDSHAKE_MS - 1), None);
    assert_eq!(h.phase(), Phase::Prepare);
    assert_eq!(h.handshake_tick(cs_wire::session::HANDSHAKE_MS), Some(HostEvent::Locked(Code::Timeout)));
    assert!(h.receive(&v.bytes("F02")).is_empty(), "late ready discarded");
    assert_eq!((h.accepted_calls, h.locked()), (0, Some(Code::Timeout)));
    // Once ready has been verified the handshake clock no longer applies.
    let (mut h, _j) = drive(&v, "F02");
    assert_eq!(h.handshake_tick(60_000), None);
}

/// r1 figure C3: losing the executor between frames while delivering ends the run as
/// DISCONNECTED in the deliver phase; nothing after that is read.
#[test]
fn c3_delivering_lost_contact_is_disconnected_in_deliver() {
    let v = V::load();
    let (mut h, _j) = drive(&v, "F10");
    assert_eq!(h.phase(), Phase::Deliver);
    assert_eq!(h.eof(), HostEvent::Locked(Code::Disconnected));
    assert_eq!((h.phase(), h.accepted_calls), (Phase::Deliver, 2));
}

/// P3-06 F-09: finish records the end that was sent; it never invents a lock. An OK finish
/// leaves `locked()` empty and reports "OK"; a lock taken before finish keeps its own code;
/// every byte that arrives after finish is counted as discarded, none is processed.
#[test]
fn finish_keeps_the_real_lock_reason_and_counts_late_bytes() {
    let v = V::load();
    let (mut h, _j) = drive(&v, "F10");
    let _ = h.finish(None, "receipt");
    assert_eq!((h.locked(), h.ended()), (None, Some("OK")), "an OK finish is not a CANCELLED lock");
    let late = v.bytes("F10");
    assert!(h.receive(&late).is_empty());
    assert_eq!(h.discarded_bytes, late.len());
    // A lock taken earlier stays the reason even though finish carries its own error.
    let (mut h, _j) = drive(&v, "F01");
    let _ = h.handshake_tick(cs_wire::session::HANDSHAKE_MS);
    let _ = h.finish(Some(WireError::new(Code::Timeout, Phase::Prepare)), "none");
    assert_eq!((h.locked(), h.ended()), (Some(Code::Timeout), Some("TIMEOUT")));
    // A cancel by the host is the end it sent, not a lock.
    let (mut h, _j) = drive(&v, "F06");
    let _ = h.finish(Some(WireError::new(Code::Cancelled, Phase::Call)), "none");
    assert_eq!((h.locked(), h.ended()), (None, Some("CANCELLED")));
}
