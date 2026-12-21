//! P49: the wire 1.1 experimental code table, frame by frame. The handshake and every wire 1
//! frame are unchanged; the only difference is one finish pair (STORE_FAILED, call), legal only
//! in a session both ends confirmed as 1.1. Lab vector: tests/vectors-1.1-lab.json.
use cs_contract::errors::{allowed, allowed_in, Code, Phase, WireError, WireVer};
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_wire::msg::{Dir, Msg, ShapeError};
use cs_wire::session::{Exec, ExecEvent, Host, HostEvent, Violation};
use cs_wire::{decode_body, encode};

const RUN: &str = "11111111111111111111111111111111";
const CH: &str = "22222222222222222222222222222222";
fn host(ver: WireVer) -> Host { let mut n = 0u32; let mut h = Host::new(RUN, "test-02", CH, Box::new(move || { n += 1; format!("{:032x}", n) })); h.set_wire(ver); h }
fn body(b: &[u8]) -> Json { decode_body(&b[4..]).unwrap() }
fn sf_call() -> WireError { WireError::new(Code::StoreFailed, Phase::Call) }

#[test]
fn p49_the_table_differs_by_exactly_one_pair() {
    let mut extra = vec![];
    for ph in [Phase::Import, Phase::Prepare, Phase::Run, Phase::Call, Phase::Deliver] {
        for c in cs_contract::errors::ALL_CODES { if allowed_in(WireVer::V11Lab, ph, c) != allowed(ph, c) { extra.push((ph, c)); } }
        for c in cs_contract::errors::ALL_CODES { assert_eq!(allowed_in(WireVer::V1, ph, c), allowed(ph, c)); }
    }
    assert_eq!(extra, vec![(Phase::Call, Code::StoreFailed)]);
    assert!(!cs_contract::errors::executor_may_report(Phase::Call, Code::StoreFailed), "only the host may send it");
}

#[test]
fn p49_handshake_bytes_are_the_same_in_both_tables() {
    let (mut a, mut b) = (host(WireVer::V1), host(WireVer::V11Lab));
    assert_eq!(a.hello(), b.hello());
    let mut j1 = Exec::new(RUN, "test-02");
    let mut j2 = Exec::with_wire(RUN, "test-02", WireVer::V11Lab);
    let h = host(WireVer::V1).hello();
    assert_eq!(j1.receive(&h), vec![ExecEvent::Hello]);
    assert_eq!(j2.receive(&h), vec![ExecEvent::Hello]);
    assert_eq!(j1.ready(), j2.ready(), "ready still says wire 1");
    assert_eq!(body(&j2.ready()).get("wire").and_then(Json::as_int), Some(1));
}

fn running(ver: WireVer, jver: WireVer) -> (Host, Exec) {
    let mut h = host(ver);
    let mut j = Exec::with_wire(RUN, "test-02", jver);
    j.receive(&h.hello());
    assert_eq!(h.receive(&j.ready()), vec![HostEvent::Ready]);
    let src = "// @vpaste-script 1\n// @manifest {\"assets\":[],\"dependencies\":[],\"description\":\"d\",\"id\":\"x.y\",\"input\":[\"text\"],\"name\":\"n\",\"output\":\"panel\",\"permissions\":[{\"op\":\"ui\"}],\"platforms\":[\"windows\",\"macos\"],\"sdk\":\"1.0\",\"settings\":[],\"tier\":\"normal\",\"version\":\"1.0.0\"}\nasync function run(ctx) {\n  return { type: \"panel\", items: [] };\n}\n";
    let st = Msg::Start { run_id: RUN.into(), mode: "simulation".into(), platform: "windows".into(), source: src.into(), package_digest: cs_contract::sha256_hex(src.as_bytes()),
        input: Json::obj(vec![("kind", Json::str("text")), ("text", Json::str("x"))]), settings: Json::Obj(vec![]), max_calls: 4, run_ms: 1000 };
    let b = h.start(st);
    assert!(matches!(j.receive(&b).as_slice(), [ExecEvent::Start { .. }]));
    let c = j.call("ui.ask", Json::obj(vec![("title", Json::str("t"))])).unwrap();
    assert!(matches!(h.receive(&c).as_slice(), [HostEvent::Call { .. }]));
    (h, j)
}

#[test]
fn p49_only_a_1_1_session_sends_the_new_finish_and_only_a_1_1_executor_takes_it() {
    // wire 1 host: no frame for it at all (choice A).
    let (mut h1, _) = running(WireVer::V1, WireVer::V1);
    assert!(!h1.may_send(sf_call()));
    assert_eq!(h1.store_failed_call(), None);
    // 1.1 host with a 1.1 executor: an ordinary finish; J ends the run.
    let (mut h, mut j) = running(WireVer::V11Lab, WireVer::V11Lab);
    let f = h.store_failed_call().expect("1.1 sends it");
    assert_eq!(h.ended(), Some("STORE_FAILED"));
    assert!(matches!(j.receive(&f).as_slice(), [ExecEvent::Finish { end, delivery }] if end == "STORE_FAILED" && delivery == "none"));
    // The same bytes to a wire 1 executor: a bad frame, it closes (why pairing comes first).
    let (_, mut j1) = running(WireVer::V11Lab, WireVer::V1);
    assert_eq!(j1.receive(&f), vec![ExecEvent::Close]);
    assert_eq!(j1.closed_reason, Some("shape"));
    // The wire 1 parser rejects it, the 1.1 parser takes it.
    let v = body(&f);
    assert_eq!(Msg::from_json(&v, Dir::HostToExec), Err(ShapeError::BadField("error")));
    assert!(matches!(Msg::from_json_in(&v, Dir::HostToExec, WireVer::V11Lab), Ok(Msg::Finish { .. })));
}

#[test]
fn p49_no_new_code_without_an_outstanding_call_and_never_from_the_executor() {
    // Before any call: no "call phase", nothing to withhold.
    let mut h = host(WireVer::V11Lab);
    let mut j = Exec::with_wire(RUN, "test-02", WireVer::V11Lab);
    j.receive(&h.hello());
    h.receive(&j.ready());
    assert_eq!(h.store_failed_call(), None);
    // An executor that "reports" STORE_FAILED/call in fail is refused (only the host may).
    let (mut h, _) = running(WireVer::V11Lab, WireVer::V11Lab);
    let bad = encode(&Msg::Fail { run_id: RUN.into(), error: sf_call() }.to_json());
    assert_eq!(h.receive(&bad), vec![HostEvent::Locked(Code::ProtocolError)]);
    assert_eq!(h.violation, Some(Violation::FailNotAllowed));
}

#[test]
fn p49_lab_vector() {
    let (mut h, _) = running(WireVer::V11Lab, WireVer::V11Lab);
    let f = h.store_failed_call().unwrap();
    let rec = Json::obj(vec![("id", Json::str("W11-01")), ("from", Json::str("H")), ("table", Json::str("1.1-lab")),
        ("head", Json::str(&f[..4].iter().map(|b| format!("{b:02x}")).collect::<String>())), ("body", Json::str(std::str::from_utf8(&f[4..]).unwrap())),
        ("sha256", Json::str(&cs_contract::sha256_hex(&f))), ("wire1", Json::str("rejected: BadField(error); a wire 1 executor closes (shape)"))]);
    let text = encode_jcs(&Json::Arr(vec![rec])) + "\n";
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors-1.1-lab.json");
    if std::env::var_os("CS_FIXTURES_WRITE").is_some() { std::fs::write(&path, &text).unwrap(); }
    assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), text, "vectors-1.1-lab.json drifted");
    let back = parse(&text, &ParseOptions::WIRE).unwrap();
    assert!(back.as_arr().unwrap()[0].get("body").and_then(Json::as_str).unwrap().contains("\"code\":\"STORE_FAILED\",\"phase\":\"call\""));
}
