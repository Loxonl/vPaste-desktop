#![cfg(feature = "quickjs")]
use cs_contract::json::Json;
use cs_engine::{quickjs::QuickJs, Limits, Runner, Step};

#[test]
fn trim_on_quickjs() {
    let body = "async function run(ctx) {\n  return { type: \"text\", text: ctx.input.text.trim() };\n}\n";
    let mut r = Runner::new(QuickJs::new(Limits::default()), 2000);
    let input = Json::obj(vec![("kind", Json::str("text")), ("text", Json::str("\u{3000} 中 文 \n"))]);
    let s = r.start(body, &input, &Json::obj(Vec::<(&str, Json)>::new()), "windows", &[]);
    assert_eq!(s, vec![Step::Result(Json::obj(vec![("text", Json::str("中 文")), ("type", Json::str("text"))]))]);
}
