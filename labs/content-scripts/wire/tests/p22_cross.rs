//! P22-03: two runs side by side, each with its own run id and connection. A frame from the
//! other run, a repeated terminal or a frame out of order never settles a run with the other
//! run's value: the receiving host locks PROTOCOL_ERROR (runId / order) or discards the bytes.
use cs_contract::errors::Code;
use cs_contract::json::{self, Json, ParseOptions};
use cs_fixtures::*;
use cs_wire::session::{Exec, ExecEvent, Host, HostEvent, Violation};
use cs_wire::*;

const A: &str = "11111111111111111111111111111111";
const B: &str = "44444444444444444444444444444444";
const CH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn start_msg(run: &str) -> Msg {
    let v = load_vectors(&design_dir());
    let f03 = items(&v.frames).into_iter().find(|i| i.get("id").and_then(Json::as_str) == Some("F03")).unwrap();
    let mut j = json::parse(f03.get("body").and_then(Json::as_str).unwrap(), &ParseOptions::WIRE).unwrap();
    if let Json::Obj(o) = &mut j { for (k, x) in o.iter_mut() { if k == "runId" { *x = Json::str(run); } } }
    Msg::from_json(&j, Dir::HostToExec).unwrap()
}
fn ids() -> Box<dyn FnMut() -> String> { let mut n = 0u32; Box::new(move || { n += 1; format!("{:032x}", 0x2000 + n) }) }
/// A pair through hello, ready and start: the host is waiting for calls or a result.
fn running(run: &str) -> (Host, Exec) {
    let (mut h, mut j) = (Host::new(run, "test-02", CH, ids()), Exec::new(run, "test-02"));
    assert_eq!(j.receive(&h.hello()), vec![ExecEvent::Hello]);
    assert_eq!(h.receive(&j.ready()), vec![HostEvent::Ready]);
    let b = h.start(start_msg(run));
    assert!(matches!(j.receive(&b).as_slice(), [ExecEvent::Start { .. }]));
    (h, j)
}

#[test]
fn p22_another_runs_result_never_settles_this_run() {
    let (mut ha, mut ja) = running(A);
    let (mut hb, _jb) = running(B);
    let a_result = ja.result(Json::obj(vec![("type", Json::str("copyText")), ("text", Json::str("A 的结果"))])).unwrap();
    let ev = hb.receive(&a_result);
    assert_eq!(ev, vec![HostEvent::Locked(Code::ProtocolError)], "B must not take A's value");
    assert_eq!(hb.locked(), Some(Code::ProtocolError));
    assert_eq!(hb.violation, Some(Violation::RunId));
    // A still gets its own result once.
    assert!(matches!(ha.receive(&a_result).as_slice(), [HostEvent::Result(_)]));
}

#[test]
fn p22_a_repeated_terminal_is_discarded_after_finish() {
    let (mut h, mut j) = running(A);
    let r = j.result(Json::obj(vec![("type", Json::str("copyText")), ("text", Json::str("一次"))])).unwrap();
    assert!(matches!(h.receive(&r).as_slice(), [HostEvent::Result(_)]));
    let _ = h.finish(None, "copied");
    let before = h.discarded_bytes;
    assert!(h.receive(&r).is_empty(), "a second terminal after finish settles nothing");
    assert_eq!(h.discarded_bytes, before + r.len());
    assert_eq!(h.ended(), Some("OK"));
}

#[test]
fn p22_a_result_before_start_is_an_order_violation() {
    let (mut h, mut j) = (Host::new(A, "test-02", CH, ids()), Exec::new(A, "test-02"));
    j.receive(&h.hello());
    assert_eq!(h.receive(&j.ready()), vec![HostEvent::Ready]);
    // The executor jumps ahead: a result frame although no start was sent.
    let body = Msg::Result { run_id: A.into(), value: Json::obj(vec![("type", Json::str("copyText")), ("text", Json::str("早到"))]) }.to_json();
    let ev = h.receive(&encode(&body));
    assert_eq!(ev, vec![HostEvent::Locked(Code::ProtocolError)]);
    assert!(!matches!(h.violation, Some(Violation::RunId) | None), "{:?}", h.violation);
}
