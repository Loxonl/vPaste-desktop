//! P3-02 / F-10: SDK compatibility at the handshake (16-protocol Q2). The host checks first;
//! J refuses an unsupported hello with prepare SDK_UNSUPPORTED and waits for finish; the host
//! accepts exactly that fail before ready, locks it, and nothing starts.
use cs_contract::errors::{Code, Phase, WireError};
use cs_contract::json::{self, Json, ParseOptions};
use cs_wire::session::{sdk_supported, Exec, ExecEvent, Host, HostEvent};
use cs_wire::*;

const RUN: &str = "11111111111111111111111111111111";
const CH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
fn host() -> Host { Host::new(RUN, "test-02", CH, Box::new(|| "2".repeat(32))) }
fn hello_with(sdk: &str) -> Vec<u8> {
    let mut v = json::parse(std::str::from_utf8(&host().hello()[4..]).unwrap(), &ParseOptions::WIRE).unwrap();
    if let Json::Obj(o) = &mut v { for (k, x) in o.iter_mut() { if k == "sdk" { *x = Json::str(sdk); } } }
    encode(&v)
}

#[test]
fn supported_sdks_are_same_major_and_not_newer_minor() {
    assert!(sdk_supported("1.0"));
    for s in ["2.0", "1.1", "0.9", "1", "", "1.0.0", "x.y"] { assert!(!sdk_supported(s), "{s}"); }
}

#[test]
fn exec_refuses_an_unsupported_hello_and_the_host_locks_it() {
    let mut h = host();
    let _ = h.hello();
    let mut j = Exec::new(RUN, "test-02");
    let ev = j.receive(&hello_with("2.0"));
    assert_eq!(ev, vec![ExecEvent::SdkUnsupported]);
    let fail = j.sdk_unsupported();
    // Same shape as every executor fail: the terminal is locked, then the fail is reported.
    assert_eq!(h.receive(&fail), vec![HostEvent::Locked(Code::SdkUnsupported), HostEvent::Fail(WireError::new(Code::SdkUnsupported, Phase::Prepare))]);
    // Locked: a later ready changes nothing and nothing can start.
    assert!(h.receive(&encode(&Msg::Ready { run_id: RUN.into(), build: "test-02".into(), challenge: CH.into() }.to_json())).iter().all(|e| *e != HostEvent::Ready));
}

#[test]
fn any_other_fail_before_ready_is_still_a_handshake_violation() {
    let mut h = host();
    let _ = h.hello();
    let mut j = Exec::new(RUN, "test-02");
    let other = j.fail(WireError::new(Code::ScriptError, Phase::Prepare));
    assert_eq!(h.receive(&other), vec![HostEvent::Locked(Code::ProtocolError)]);
}

#[test]
fn a_supported_hello_gets_ready() {
    let mut h = host();
    let mut j = Exec::new(RUN, "test-02");
    let ev = j.receive(&h.hello());
    assert!(ev.iter().all(|e| *e != ExecEvent::SdkUnsupported), "{ev:?}");
}
