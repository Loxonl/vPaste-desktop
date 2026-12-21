//! P31-05: the synthetic user libraries every stage of this round uses (5 and 30 tools), and
//! the one offline demo data file the UI preview reads. Synthetic only: invented names,
//! sources and texts; no real account, path or service.
//!
//! The 30-tool library holds the cases the stages need: two installs that share a name and an
//! id but come from different sources, one script with two versions (an update offered), a
//! script whose service is missing, scripts for text, files and images, a disabled and a
//! revoked one.
use cs_contract::json::Json;

fn st(v: &str) -> Json { Json::str(v) }
fn arr(v: &[&str]) -> Json { Json::Arr(v.iter().map(|s| st(s)).collect()) }

/// One selector row (same shape as ui/src/selector.js `Script`).
#[allow(clippy::too_many_arguments)]
pub fn tool(install: &str, id: &str, name: &str, version: &str, input: &[&str], output: &str, source: &str, services: &[&str], missing: &[&str], extra: Vec<(&'static str, Json)>) -> Json {
    let mut kv = vec![
        ("install", st(install)), ("id", st(id)), ("name", st(name)), ("version", st(version)),
        ("description", st(&format!("{name}（合成）"))), ("input", arr(input)), ("platforms", arr(&["windows", "macos"])),
        ("tier", st("normal")), ("output", st(output)), ("services", arr(services)), ("missing", arr(missing)),
        ("configured", Json::Bool(true)), ("source", st(source)),
        // P34: the identity a capability is bound to (synthetic digest; real installs use the
        // active version's digest from the catalog).
        ("origin", st(match source { "本机创建" => "local".to_string(), "官方精选" => "curated:官方精选".to_string(), _ => "private".to_string() }.as_str())),
        ("digest", st(&format!("demo:{id}@{version}"))),
    ];
    kv.extend(extra);
    Json::obj(kv)
}

/// The five-tool library of the walkthrough (P45-01).
pub fn five() -> Vec<Json> {
    vec![
        tool("i-tidy", "example.tidy", "文本整理", "1.0.0", &["text"], "copyText", "本机创建", &[], &[], vec![]),
        tool("i-dedupe", "example.dedupe", "按行去重", "1.0.0", &["text"], "copyText", "本机创建", &[], &[], vec![]),
        tool("i-blank", "example.blanklines", "合并空行", "1.0.0", &["text"], "copyText", "本机创建", &[], &[], vec![]),
        tool("i-json", "example.jsonfmt", "整理 JSON", "1.0.0", &["text"], "copyText", "官方精选", &[], &[], vec![]),
        tool("i-url", "example.link", "整理链接", "1.0.0", &["text"], "copyText", "官方精选", &[], &[], vec![]),
    ]
}

/// The thirty-tool library (P31-05, P33-06): `five()` plus 25 more.
pub fn thirty() -> Vec<Json> {
    let mut v = five();
    v.push(tool("i-tidy-b", "example.tidy", "文本整理", "1.0.0", &["text"], "copyText", "导入：来源未验证", &[], &[], vec![])); // same name and id, other source
    v.push(tool("i-join", "example.join", "合并成一行", "1.0.0", &["text"], "copyText", "本机创建", &[], &[], vec![("update", st("1.1.0"))])); // two versions
    v.push(tool("i-tr", "example.translate", "翻译（模拟）", "1.0.0", &["text"], "panel", "官方精选", &["process.translate"], &["translate.demo"], vec![])); // service missing
    v.push(tool("i-mail", "example.mail", "发邮件（模拟）", "1.0.0", &["text"], "mailReceipt", "官方精选", &["mail.send"], &[], vec![]));
    v.push(tool("i-pdf", "example.pdfmerge", "合并 PDF（模拟）", "1.0.0", &["files"], "saveFile", "官方精选", &[], &[], vec![]));
    v.push(tool("i-img", "example.imgcrop", "裁剪图片", "1.0.0", &["image"], "copyText", "本机创建", &[], &[], vec![]));
    v.push(tool("i-off", "example.upper", "转大写", "1.0.0", &["text"], "copyText", "本机创建", &[], &[], vec![("disabled", st("user"))]));
    v.push(tool("i-rev", "example.lower", "转小写", "1.0.0", &["text"], "copyText", "官方精选", &[], &[], vec![("disabled", st("revoked"))]));
    let more = [("example.count", "统计字数"), ("example.sort", "按行排序"), ("example.number", "加行号"), ("example.quote", "加引用符"),
        ("example.wrap", "按宽度折行"), ("example.unwrap", "去掉硬换行"), ("example.fullwidth", "全角转半角"), ("example.space", "中英文间加空格"),
        ("example.table", "制表符转表格"), ("example.csv", "整理 CSV"), ("example.md", "转成列表"), ("example.code", "代码缩进对齐"),
        ("example.slug", "生成短链名（本地）"), ("example.date", "统一日期格式"), ("example.mask", "隐藏手机号"), ("example.trimtail", "去掉行尾空白"),
        ("example.title", "首字母大写")];
    for (i, (id, name)) in more.iter().enumerate() {
        v.push(tool(&format!("i-x{i:02}"), id, name, "1.0.0", &["text"], "copyText", if i % 3 == 0 { "官方精选" } else { "本机创建" }, &[], &[], vec![]));
    }
    assert_eq!(v.len(), 30);
    v
}

/// The inputs the recommendation and diagnosis stages show (synthetic).
pub fn inputs() -> Json {
    Json::obj(vec![
        ("paragraph", Json::obj(vec![("kind", st("text")), ("text", st("周会改到周四下午三点，请大家提前准备。"))])),
        ("multiline", Json::obj(vec![("kind", st("text")), ("text", st("  周会  \n\n\n    fn main() {}\n  行动项：发周报  \n"))])),
        ("url", Json::obj(vec![("kind", st("text")), ("text", st("https://example.test/a?id=1"))])),
        ("json", Json::obj(vec![("kind", st("text")), ("text", st("{\"a\": 1, \"b\": [1, 2]}"))])),
        ("files", Json::obj(vec![("kind", st("files")), ("count", Json::Int(3)), ("types", arr(&["image/png", "image/png", "application/pdf"]))])),
        ("images", Json::obj(vec![("kind", st("files")), ("count", Json::Int(3)), ("types", arr(&["image/png", "image/jpeg", "image/png"]))])),
        ("jsonPart", Json::obj(vec![("kind", st("text")), ("text", st("{\"a\": 1, \"b\": [1, 2"))])),
        ("lookalike", Json::obj(vec![("kind", st("text")), ("text", st("hxxps://example.test/a"))])),
        ("code", Json::obj(vec![("kind", st("text")), ("text", st("fn main() {\n    println!(\"hi\");\n}\n"))])),
        ("blank", Json::obj(vec![("kind", st("text")), ("text", st("  \n\t\n"))])),
    ])
}

/// P34: what the host hands the picker for one demo input (recommendation on, body readable).
pub fn recommendation(tools: &[Json], input: &Json) -> Json {
    use crate::detect::{self, Budget, Gate, Ident, Probe};
    let s = |v: &Json, k: &str| v.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    let g = Gate { may_read_body: true, ..Gate::default() };
    let types: Vec<String> = input.get("types").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|t| t.as_str().map(str::to_string)).collect();
    let tref: Vec<&str> = types.iter().map(String::as_str).collect();
    let text = s(input, "text");
    let probe = if s(input, "kind") == "files" { Probe::Files { file_types: &tref, complete: true } } else { Probe::Text { text: Some(&text), complete: true } };
    let f = detect::detect(&probe, g, Budget { time: std::time::Duration::from_secs(1), ..Budget::default() });
    let owned: Vec<[String; 5]> = tools.iter().filter(|t| t.get("disabled").is_none()).map(|t| [s(t, "install"), s(t, "origin"), s(t, "id"), s(t, "version"), s(t, "digest")]).collect();
    let ids: Vec<Ident> = owned.iter().map(|o| Ident { install: &o[0], origin: &o[1], id: &o[2], version: &o[3], digest: &o[4] }).collect();
    detect::to_json(&f, &detect::recommend(&detect::capabilities(), &f, &ids))
}
