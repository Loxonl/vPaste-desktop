//! Work order 11 leftover: the independent AI subset (vPaste脚本生成规范.md) checked in full
//! against the real importer. Every format rule the AI is told to follow is quoted from the
//! spec (so wording drift in the spec fails here too) and paired with a variant of the spec's
//! own example that breaks exactly that rule. The importer must refuse it, or, where the
//! importer deliberately normalizes (BOM, CRLF, missing final LF), produce the same package.
use cs_checks::Es2022Strict;
use cs_contract::errors::Code;
use cs_contract::json::Json;
use cs_contract::package::{check_sdk, import_text, Package};
use cs_contract::settings::{resolve, Resolve};

fn spec() -> String {
    let dir = std::path::PathBuf::from(std::env::var("CS_DESIGN_DIR").expect("CS_DESIGN_DIR is not set: point it at the private design copy (see RERUN.md)"));
    std::fs::read_to_string(dir.join("vPaste脚本生成规范.md")).expect("AI subset spec")
}
fn example(spec: &str) -> String {
    let s = &spec[spec.find("```javascript\n").unwrap() + 14..];
    s[..s.find("```").unwrap()].to_string()
}

#[derive(Debug)]
enum Want { Refuse(Option<Code>), Same, Accept, BlocksStart }

fn import(t: &str) -> Result<Package, Code> {
    let p = import_text(t, &Es2022Strict).map_err(|d| d.code)?;
    check_sdk(&p)?;
    Ok(p)
}

#[test]
fn every_ai_rule_is_enforced_by_the_importer() {
    let spec = spec();
    let base = example(&spec);
    let good = import(&base).expect("the spec's own example imports");
    assert!(good.canonical.ends_with(&base.splitn(3, '\n').nth(2).unwrap().to_string()));
    let m0 = base.lines().nth(1).unwrap().to_string();
    let man = |from: &str, to: &str| { assert!(m0.contains(from), "{from}"); base.replacen(from, to, 1) };
    let body = |inner: &str| format!("// @vpaste-script 1\n{m0}\nasync function run(ctx) {{\n  {inner}\n}}\n");
    let field = |frag: &str| base.replacen("\"assets\":[]}", &format!("\"assets\":[],{frag}}}"), 1);
    let perms = |p: &str, extra: &str| base.replacen("\"permissions\":[]", &format!("\"permissions\":[{p}]"), 1).replacen("\"settings\":[]", extra, 1);
    let deep = format!("\"assets\":[],\"x\":{}1{}", "[".repeat(12), "]".repeat(12));
    let huge_body = body(&format!("// {}\n  return {{ type: \"text\", text: \"\" }};", "a".repeat(1_048_576)));
    let huge_manifest = base.replacen("{\"id\"", &format!("{{{}\"id\"", " ".repeat(262_144)), 1);
    let secret = r#""settings":[{"key":"token","label":"令牌","type":"secret","required":true}]"#;
    use Want::*;
    let fl = Some(Code::FormatInvalid);
    let lim = Some(Code::LimitExceeded);
    let cases: Vec<(&str, String, Want)> = vec![
        ("第一行逐字写 `// @vpaste-script 1`", base.replacen("script 1", "script 2", 1), Refuse(fl)),
        ("第二行从 `// @manifest ` 起", base.replacen("// @manifest ", "//@manifest ", 1), Refuse(fl)),
        ("函数从第三行逐字 `async function run(ctx) {` 开始", base.replacen("run(ctx) {", "run (ctx) {", 1), Refuse(fl)),
        ("不得追加调用", format!("{base}run();\n"), Refuse(fl)),
        ("最后以 `}` 和一个 LF 结束", format!("{base}\n"), Refuse(fl)),
        ("最后以 `}` 和一个 LF 结束", base.trim_end_matches('\n').to_string(), Same),
        ("输出无 BOM", format!("\u{FEFF}{base}"), Same),
        ("换行用 LF", base.replace('\n', "\r\n"), Same),
        ("裸 CR", base.replacen("return", "\rreturn", 1), Refuse(fl)),
        ("禁止 NUL", base.replacen("trim()", "trim('\u{0}')", 1), Refuse(fl)),
        ("U+FEFF", base.replacen("trim()", "trim('\u{FEFF}')", 1), Refuse(fl)),
        ("U+061C", base.replacen("trim()", "trim('\u{061C}')", 1), Refuse(fl)),
        ("U+200E–200F", base.replacen("trim()", "trim('\u{200F}')", 1), Refuse(fl)),
        ("U+202A–202E", base.replacen("trim()", "trim('\u{202E}')", 1), Refuse(fl)),
        ("U+2066–2069", base.replacen("trim()", "trim('\u{2066}')", 1), Refuse(fl)),
        ("清单字符串解码后同检", man("去掉首尾空白", "去掉首尾\\u200e空白"), Refuse(fl)),
        ("禁用 constructor、prototype、__proto__ 这三个对象键", field("\"__proto__\":1"), Refuse(fl)),
        ("允许合法组合 emoji", man("去掉首尾空白", "去掉首尾空白👨‍👩‍👧"), Accept),
        ("全文含前缀与 LF 按 UTF-8 不超过 1048576 字节", huge_body, Refuse(lim)),
        ("不超过 262144 字节", huge_manifest, Refuse(lim)),
        ("JSON 只有安全整数", field("\"n\":9007199254740992"), Refuse(None)),
        ("对象和数组各计一层，根为 1，最大 12", base.replacen("\"assets\":[]", &deep, 1), Refuse(lim)),
        ("无重复键", man("\"sdk\":\"1.0\"", "\"sdk\":\"1.0\",\"sdk\":\"1.0\""), Refuse(fl)),
        ("注释", man("{\"id\"", "{/*c*/\"id\""), Refuse(fl)),
        ("尾逗号", man("\"assets\":[]}", "\"assets\":[],}"), Refuse(fl)),
        ("未列字段", field("\"extra\":true"), Refuse(fl)),
        ("ECMAScript 2022 严格 Script", body("with (ctx) {}\n  return { type: \"text\", text: \"\" };"), Refuse(fl)),
        ("Math（无 random）", body("return { type: \"text\", text: String(Math.random()) };"), Refuse(fl)),
        ("禁动态构造", body("return new Function(\"return 1\")();"), Refuse(fl)),
        ("共享内存", body("return new SharedArrayBuffer(8);"), Refuse(fl)),
        ("时钟", body("return { type: \"text\", text: String(Date.now()) };"), Refuse(fl)),
        ("依赖区域的接口", body("return { type: \"text\", text: (1).toLocaleString() };"), Refuse(fl)),
        ("不要使用 Node、require", body("return require(\"fs\");"), Refuse(fl)),
        ("fetch", body("return fetch(\"x\");"), Refuse(fl)),
        ("定时器", body("setTimeout(() => 0, 1);\n  return { type: \"text\", text: \"\" };"), Refuse(fl)),
        ("动态求值", body("return eval(\"1\");"), Refuse(fl)),
        ("`id` 用 2–64 位小写 ASCII", man("local.trim", "Local.trim"), Refuse(fl)),
        ("`id` 用 2–64 位小写 ASCII", man("\"local.trim\"", "\"l\""), Refuse(fl)),
        ("`id` 用 2–64 位小写 ASCII", man("local.trim", &"a".repeat(65)), Refuse(fl)),
        ("每个点分段完整匹配", man("local.trim", "local..trim"), Refuse(fl)),
        ("每个点分段完整匹配", man("local.trim", "local.trim-"), Refuse(fl)),
        ("`name` 和 `description` 为非空简短纯文本", man("去掉首尾空白", ""), Refuse(fl)),
        ("分别不超过 40 和 160 个 Unicode 标量", man("去掉首尾空白", &"字".repeat(41)), Refuse(fl)),
        ("分别不超过 40 和 160 个 Unicode 标量", man("保留正文内部的空格和换行", &"字".repeat(161)), Refuse(fl)),
        ("除 0 外无前导零", man("\"1.0.0\"", "\"01.0.0\""), Refuse(fl)),
        ("每段 0–2147483647", man("\"1.0.0\"", "\"2147483648.0.0\""), Refuse(fl)),
        ("三个十进制数字段组成的字符串", man("\"1.0.0\"", "\"1.0\""), Refuse(fl)),
        ("`sdk` 固定为 `\"1.0\"`", man("\"sdk\":\"1.0\"", "\"sdk\":\"2.0\""), Refuse(None)),
        ("数组非空且不重复", man("[\"windows\",\"macos\"]", "[]"), Refuse(fl)),
        ("数组非空且不重复", man("[\"windows\",\"macos\"]", "[\"windows\",\"windows\"]"), Refuse(fl)),
        ("只能在某一端运行时只写该端", man("[\"windows\",\"macos\"]", "[\"macos\"]"), Accept),
        ("`platforms` 默认 `[\"windows\",\"macos\"]`", man("[\"windows\",\"macos\"]", "[\"linux\"]"), Refuse(fl)),
        ("`tier` 默认 `\"normal\"`", man("\"normal\"", "\"root\""), Refuse(fl)),
        ("非空去重数组", man("\"input\":[\"text\"]", "\"input\":[]"), Refuse(fl)),
        ("非空去重数组", man("\"input\":[\"text\"]", "\"input\":[\"text\",\"text\"]"), Refuse(fl)),
        ("从 `\"text\"`、`\"image\"`、`\"files\"` 中取值", man("\"input\":[\"text\"]", "\"input\":[\"audio\"]"), Refuse(fl)),
        ("`output` 只能选下文的一种", man("\"copyText\"", "\"html\""), Refuse(fl)),
        ("ui、image.transform、document.toPdf 各最多一项", perms("{\"op\":\"ui\"},{\"op\":\"ui\"}", "\"settings\":[]"), Refuse(fl)),
        ("设置项含 `key,label,type,required`", man("\"settings\":[]", "\"settings\":[{\"key\":\"a\",\"label\":\"A\",\"type\":\"text\"}]"), Refuse(fl)),
        ("以 ASCII 字母开头、最长 32 的字母数字下划线串", man("\"settings\":[]", "\"settings\":[{\"key\":\"1a\",\"label\":\"A\",\"type\":\"text\",\"required\":false}]"), Refuse(fl)),
        ("以 ASCII 字母开头、最长 32 的字母数字下划线串", man("\"settings\":[]", &format!("\"settings\":[{{\"key\":\"{}\",\"label\":\"A\",\"type\":\"text\",\"required\":false}}]", "a".repeat(33))), Refuse(fl)),
        ("禁止 constructor、prototype 和 __proto__", man("\"settings\":[]", "\"settings\":[{\"key\":\"prototype\",\"label\":\"A\",\"type\":\"text\",\"required\":false}]"), Refuse(fl)),
        ("type 为 `text`、`boolean`、`choice` 或 `secret`", man("\"settings\":[]", "\"settings\":[{\"key\":\"a\",\"label\":\"A\",\"type\":\"number\",\"required\":false}]"), Refuse(fl)),
        ("choice 另列非空数组 `options`", man("\"settings\":[]", "\"settings\":[{\"key\":\"a\",\"label\":\"A\",\"type\":\"choice\",\"options\":[],\"required\":false}]"), Refuse(fl)),
        ("每项均为非空字符串", man("\"settings\":[]", "\"settings\":[{\"key\":\"a\",\"label\":\"A\",\"type\":\"choice\",\"options\":[\"\"],\"required\":false}]"), Refuse(fl)),
        ("按 Unicode 标量精确去重", man("\"settings\":[]", "\"settings\":[{\"key\":\"a\",\"label\":\"A\",\"type\":\"choice\",\"options\":[\"x\",\"x\"],\"required\":false}]"), Refuse(fl)),
        ("选项默认须在 options 内", man("\"settings\":[]", "\"settings\":[{\"key\":\"a\",\"label\":\"A\",\"type\":\"choice\",\"options\":[\"x\"],\"default\":\"y\",\"required\":false}]"), Refuse(fl)),
        ("普通项可给同类型 `default`", man("\"settings\":[]", "\"settings\":[{\"key\":\"a\",\"label\":\"A\",\"type\":\"boolean\",\"default\":\"yes\",\"required\":false}]"), Refuse(fl)),
        ("secret 不给默认值或示例密钥", man("\"settings\":[]", "\"settings\":[{\"key\":\"a\",\"label\":\"A\",\"type\":\"secret\",\"default\":\"k\",\"required\":true}]"), Refuse(fl)),
        ("key 不重复", man("\"settings\":[]", "\"settings\":[{\"key\":\"a\",\"label\":\"A\",\"type\":\"text\",\"required\":false},{\"key\":\"a\",\"label\":\"B\",\"type\":\"text\",\"required\":false}]"), Refuse(fl)),
        ("label 不得为空或全空白", man("\"settings\":[]", "\"settings\":[{\"key\":\"a\",\"label\":\"  \",\"type\":\"text\",\"required\":false}]"), Refuse(fl)),
        ("必填 text 不可全空白", man("\"settings\":[]", "\"settings\":[{\"key\":\"a\",\"label\":\"A\",\"type\":\"text\",\"default\":\"  \",\"required\":true}]"), BlocksStart),
        ("可选 text 显式空串保留", man("\"settings\":[]", "\"settings\":[{\"key\":\"a\",\"label\":\"A\",\"type\":\"text\",\"default\":\"\",\"required\":false}]"), Accept),
        ("credential 指向本机 secret 设置项", perms(r#"{"op":"process.translate","service":"demo.translate","types":["text"],"credential":"token"}"#, r#""settings":[{"key":"token","label":"令牌","type":"text","required":true}]"#), Refuse(fl)),
        ("credential 指向本机 secret 设置项", perms(r#"{"op":"process.translate","service":"demo.translate","types":["text"],"credential":"missing"}"#, secret), Refuse(fl)),
        ("types 不重复", perms(r#"{"op":"process.translate","service":"demo.translate","types":["text","text"],"credential":"token"}"#, secret), Refuse(fl)),
        ("服务 ID 遵守 id 语法", perms(r#"{"op":"process.translate","service":"Demo Translate","types":["text"],"credential":"token"}"#, secret), Refuse(fl)),
        ("网络项按 op + service 唯一", perms(r#"{"op":"process.translate","service":"demo.translate","types":["text"],"credential":"token"},{"op":"process.translate","service":"demo.translate","types":["text"],"credential":"token"}"#, secret), Refuse(fl)),
        ("此能力与 mailReceipt 双向绑定", perms(r#"{"op":"mail.send","service":"demo.mail","types":["text"],"credential":"token"}"#, secret), Refuse(fl)),
        ("此能力与 mailReceipt 双向绑定", man("\"copyText\"", "\"mailReceipt\""), Refuse(fl)),
        ("此时用 `tier:\"high\"`", perms(r#"{"op":"local.exec","key":"toolA"}"#, "\"settings\":[]").replacen("\"dependencies\":[]", r#""dependencies":[{"key":"toolA","kind":"tool","platform":"both","version":"1.0.0"}]"#, 1), Refuse(None)),
        ("platform 展开须覆盖声明平台且每端仅一次", perms(r#"{"op":"local.exec","key":"toolA"}"#, "\"settings\":[]").replacen("\"normal\"", "\"high\"", 1).replacen("\"dependencies\":[]", r#""dependencies":[{"key":"toolA","kind":"tool","platform":"windows","version":"1.0.0"}]"#, 1), Refuse(None)),
        ("version 是最低三段版本", perms(r#"{"op":"local.exec","key":"toolA"}"#, "\"settings\":[]").replacen("\"normal\"", "\"high\"", 1).replacen("\"dependencies\":[]", r#""dependencies":[{"key":"toolA","kind":"tool","platform":"both","version":"1.0"}]"#, 1), Refuse(None)),
        ("高权限工具正例", perms(r#"{"op":"local.exec","key":"toolA"}"#, "\"settings\":[]").replacen("\"normal\"", "\"high\"", 1).replacen("\"dependencies\":[]", r#""dependencies":[{"key":"toolA","kind":"tool","platform":"both","version":"1.0.0"}]"#, 1), Accept),
        ("翻译声明正例", perms(r#"{"op":"process.translate","service":"demo.translate","types":["text"],"credential":"token"}"#, secret), Accept),
    ];
    let mut bad = Vec::new();
    for (rule, text, want) in &cases {
        if *rule != "高权限工具正例" && *rule != "翻译声明正例" && *rule != "裸 CR" && !spec.contains(rule) {
            bad.push(format!("规范里找不到“{rule}”"));
            continue;
        }
        let got = import(text);
        let ok = match (want, &got) {
            (Refuse(None), Err(_)) => true,
            (Refuse(Some(c)), Err(g)) => c == g,
            (Same, Ok(p)) => p.digest == good.digest,
            (Accept, Ok(_)) => true,
            // Enforced where values are resolved: the blank default counts as missing, so the run never starts.
            (BlocksStart, Ok(p)) => matches!(resolve(p.manifest.get("settings").and_then(Json::as_arr).unwrap(), &Json::Obj(vec![])), Err(Resolve::Missing(_))),
            _ => false,
        };
        if !ok { bad.push(format!("{rule}：期望 {want:?}，得到 {:?}", got.map(|p| p.digest[..8].to_string()))); }
    }
    assert!(bad.is_empty(), "{} 项不一致：\n{}", bad.len(), bad.join("\n"));
    assert!(cases.len() >= 80, "{}", cases.len());
}
