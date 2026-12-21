//! P33: the order store. Stable keys survive a restart and a compatible update (the install
//! identity does not change); a stale write is refused and the newer order read back.
use cs_personal::order::{OrderData, OrderError};
use cs_personal::{Experiments, Personal};

fn lib(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("cs-p33-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("history.sqlite")
}
fn data(order: &[&str], pins: &[&str], aliases: &[(&str, &str)]) -> OrderData {
    OrderData { rev: 0, order: order.iter().map(|s| s.to_string()).collect(), pins: pins.iter().map(|s| s.to_string()).collect(), aliases: aliases.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() }
}

#[test]
fn p33_order_survives_restart_and_refuses_stale_writes() {
    let p = lib("order");
    let mut a = Personal::open(&p, Experiments::all()).unwrap();
    let mut b = Personal::open(&p, Experiments::all()).unwrap();
    let r1 = a.order_write(0, &data(&["i-url", "i-tidy", "preset:1"], &["preset:1"], &[("preset:2", "代码")])).unwrap();
    assert_eq!(r1, 1);
    // Window B read revision 0 before A saved: refused, and handed the newer order.
    match b.order_write(0, &data(&["i-tidy"], &[], &[])) {
        Err(OrderError::Stale(d)) => assert_eq!(d.order, ["i-url", "i-tidy", "preset:1"]),
        other => panic!("{other:?}"),
    }
    drop(a); drop(b);
    let c = Personal::open(&p, Experiments::all()).unwrap();
    let d = c.order_read().unwrap();
    assert_eq!((d.rev, d.order.clone(), d.pins.clone(), d.aliases.clone()), (1, vec!["i-url".to_string(), "i-tidy".into(), "preset:1".into()], vec!["preset:1".to_string()], vec![("preset:2".to_string(), "代码".to_string())]));
}

#[test]
fn p33_deleting_a_preset_drops_its_place_and_off_writes_nothing() {
    let p = lib("delete");
    let mut a = Personal::open(&p, Experiments::all()).unwrap();
    a.order_write(0, &data(&["preset:7", "i-tidy"], &["preset:7"], &[])).unwrap();
    a.order_forget("preset:7").unwrap();
    assert_eq!(a.order_read().unwrap().order, ["i-tidy"]);
    a.on = Experiments::none();
    assert_eq!(a.order_write(1, &data(&[], &[], &[])), Err(OrderError::Off));
    assert!(matches!(Personal::open(&p, Experiments::all()).unwrap().order_write(1, &data(&[], &[], &[("x", &"长".repeat(21))])), Err(OrderError::Store(_))));
}
