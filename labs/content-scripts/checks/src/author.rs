//! P9-02 / P9-03: what an author (or an external AI) needs after the real import boundary
//! has decided. The decision is never made here: `check_text` calls the contract importer
//! with the ES2022 strict pre-parse and the SDK compatibility stage, exactly as the host
//! does, and only explains the result: where it is (line, column in Unicode scalars, the
//! field path), which kind of problem it is, and a fixed repair example.
//!
//! - `message` is for the author's own screen and may quote a token of their script (an
//!   unknown key, a global name). `fix` is always a fixed template and never contains
//!   script text, so it is safe to put into a repair prompt for an external AI.
//! - Hints come from a static read of an accepted body (a capability called but not
//!   declared, declared but never called, a call argument with the wrong keys, a return
//!   literal of the wrong type). They are advice only: the run is where those are enforced.
//! - Nothing here runs the script; this crate has no engine.

use crate::Es2022Strict;
use cs_contract::errors::Code;
use cs_contract::json::{self, Json, JsonErrorKind, ParseOptions};
use cs_contract::package::{self, check_sdk, import_text, Diagnostic, Package, LINE1, LINE2_PREFIX, BODY_PREFIX};
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{walk, Visit};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level { Error, Hint }

/// The six author problem kinds of P9-02, plus where in the text the format broke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Line 1–3 framing: header, manifest prefix, the `run` declaration, trailing lines.
    Header,
    /// The manifest is not strict JSON (duplicate key, comment, trailing comma, ...).
    Manifest,
    /// A manifest field has a bad value or is not a known field.
    Field,
    /// Format or SDK version the host does not support.
    Version,
    /// Permissions: declared tier, undeclared or unused capability.
    Capability,
    /// A call's argument object.
    Param,
    /// The returned object versus the declared output.
    Result,
    /// Dependencies and bundled assets.
    Assets,
    /// The function body (globals, members, syntax).
    Body,
    /// A size or depth limit.
    Limit,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Header => "header", Kind::Manifest => "manifest", Kind::Field => "field", Kind::Version => "version",
            Kind::Capability => "capability", Kind::Param => "param", Kind::Result => "result", Kind::Assets => "assets",
            Kind::Body => "body", Kind::Limit => "limit",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Kind::Header => "格式框架", Kind::Manifest => "清单语法", Kind::Field => "字段", Kind::Version => "版本",
            Kind::Capability => "能力声明", Kind::Param => "调用参数", Kind::Result => "返回对象", Kind::Assets => "依赖与随附物",
            Kind::Body => "函数正文", Kind::Limit => "大小上限",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub level: Level,
    pub kind: Kind,
    pub code: Option<&'static str>,
    pub field: Option<String>,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub message: String,
    pub fix: String,
}

#[derive(Clone, Debug)]
pub struct Report {
    /// The importer accepted the text (it can be saved as a version).
    pub accepted: bool,
    /// Accepted and the host's SDK can run it.
    pub runnable: bool,
    pub digest: Option<String>,
    pub manifest: Option<Json>,
    /// Errors first (at most one: the importer stops at the first), then hints.
    pub findings: Vec<Finding>,
}

const OUTPUT_SHAPES: [(&str, &str, &str); 5] = [
    ("copyText", "text", "return { type: \"text\", text: 结果字符串 };"),
    ("replaceText", "text", "return { type: \"text\", text: 结果字符串 };"),
    ("panel", "panel", "return { type: \"panel\", items: [{ label: \"标题\", text: 结果字符串 }] };"),
    ("saveFile", "file", "return { type: \"file\", file: 本次派生的文件, suggestedName: \"结果.pdf\" };"),
    ("mailReceipt", "receipt", "return { type: \"receipt\", receipt: 最后一次 ctx.mail.send 的返回值 };"),
];

/// Calls a script can make, the permission each needs, its argument keys (required,
/// optional) for an object argument, and a fixed example. From 07-sdk K3.
struct Api { call: &'static str, op: &'static str, required: &'static [&'static str], optional: &'static [&'static str], example: &'static str, decl: &'static str }
const APIS: [Api; 9] = [
    Api { call: "ui.ask", op: "ui", required: &["title", "fields"], optional: &[], example: "await ctx.ui.ask({ title: \"补充信息\", fields: [{ key: \"prefix\", label: \"前缀\", type: \"text\", required: true }] })", decl: "{\"op\":\"ui\"}" },
    Api { call: "ui.order", op: "ui", required: &[], optional: &[], example: "await ctx.ui.order(ctx.input.files)", decl: "{\"op\":\"ui\"}" },
    Api { call: "ui.crop", op: "ui", required: &[], optional: &[], example: "await ctx.ui.crop(ctx.input.image)", decl: "{\"op\":\"ui\"}" },
    Api { call: "ui.progress", op: "ui", required: &["step", "total", "label"], optional: &[], example: "await ctx.ui.progress({ step, total, label }) // step 为 0 到 total 的整数，label 非空", decl: "{\"op\":\"ui\"}" },
    Api { call: "image.transform", op: "image.transform", required: &["image", "format"], optional: &["crop", "quality"], example: "await ctx.image.transform({ image: ctx.input.image, crop, format: \"jpeg\", quality: 90 }) // png 不填 quality", decl: "{\"op\":\"image.transform\"}" },
    Api { call: "document.toPdf", op: "document.toPdf", required: &["files"], optional: &[], example: "await ctx.document.toPdf({ files })", decl: "{\"op\":\"document.toPdf\"}" },
    Api { call: "process.translate", op: "process.translate", required: &["service", "text", "to"], optional: &[], example: "await ctx.process.translate({ service: \"已登记服务ID\", text, to: \"en\" })", decl: "{\"op\":\"process.translate\",\"service\":\"已登记服务ID\",\"types\":[\"text\"],\"credential\":\"token\"}（另加 secret 设置项 token）" },
    Api { call: "mail.send", op: "mail.send", required: &["service", "to", "cc", "bcc", "subject", "body", "attachments"], optional: &[], example: "await ctx.mail.send({ service: \"已登记服务ID\", to: [\"a@example.invalid\"], cc: [], bcc: [], subject, body, attachments: [] })", decl: "{\"op\":\"mail.send\",\"service\":\"已登记服务ID\",\"types\":[\"text\"],\"credential\":\"account\"}（output 须为 mailReceipt，另加 secret 设置项 account）" },
    Api { call: "local.exec", op: "local.exec", required: &["key", "args", "stdin"], optional: &[], example: "await ctx.local.exec({ key: \"toolA\", args: [\"--version\"], stdin: \"\" })", decl: "{\"op\":\"local.exec\",\"key\":\"toolA\"}（tier 为 high，另加 tool 依赖 toolA）" },
];

/// The SDK 1.0 calls a script can make: (call, permission op, argument keys in order).
/// Object-argument calls list required then optional keys; `ui.order`/`ui.crop` take a value.
pub fn calls() -> Vec<(&'static str, &'static str, Vec<&'static str>)> {
    APIS.iter().map(|a| (a.call, a.op, a.required.iter().chain(a.optional.iter()).copied().collect())).collect()
}

/// The declared outputs and the `type` each must return.
pub fn outputs() -> Vec<(&'static str, &'static str)> { OUTPUT_SHAPES.iter().map(|(o, t, _)| (*o, *t)).collect() }

fn finding(level: Level, kind: Kind, code: Option<&'static str>, field: Option<String>, pos: Option<(usize, usize)>, message: impl Into<String>, fix: impl Into<String>) -> Finding {
    Finding { level, kind, code, field, line: pos.map(|p| p.0), column: pos.map(|p| p.1), message: message.into(), fix: fix.into() }
}

/// The text the importer actually reads: one leading BOM dropped, CRLF folded.
fn normalized(text: &str) -> String { text.strip_prefix('\u{FEFF}').unwrap_or(text).replace("\r\n", "\n") }

/// Byte offset of line 2's JSON and of line 3, if the framing got that far.
fn frame(n: &str) -> Option<(usize, usize, usize)> {
    let l1 = n.find('\n')?;
    let l2s = l1 + 1;
    let l2e = l2s + n[l2s..].find('\n')?;
    n[l2s..].starts_with(LINE2_PREFIX).then_some((l2s + LINE2_PREFIX.len(), l2e, l2e + 1))
}

/// Line and column (scalars) of a manifest pointer's value, from the parser's own spans.
fn manifest_pos(n: &str, ptr: &str) -> Option<(usize, usize)> {
    let (ms, me, _) = frame(n)?;
    let (_, spans) = json::parse_with_spans(&n[ms..me], &ParseOptions::MANIFEST).ok()?;
    spans.get(ptr).map(|(s, _)| json::line_col(n, ms + s))
}

fn known_key(k: &str) -> bool { package::TOP.contains(&k) || package::NESTED_KEYS.contains(&k) }

/// Run the real import boundary on pasted text and explain the outcome.
pub fn check_text(text: &str) -> Report {
    match import_text(text, &Es2022Strict) {
        Err(d) => Report { accepted: false, runnable: false, digest: None, manifest: None, findings: vec![explain_import(text, &d)] },
        Ok(p) => accepted(text, p),
    }
}

/// Same, from file bytes (transport protection on the raw bytes, as for an opened file).
pub fn check_bytes(raw: &[u8]) -> Report {
    match package::import_bytes(raw, &Es2022Strict) {
        Err(d) => {
            let text = String::from_utf8_lossy(raw);
            Report { accepted: false, runnable: false, digest: None, manifest: None, findings: vec![explain_import(&text, &d)] }
        }
        Ok(p) => accepted(std::str::from_utf8(raw).unwrap_or(""), p),
    }
}

fn accepted(text: &str, p: Package) -> Report {
    let n = normalized(text);
    let mut findings = Vec::new();
    let runnable = match check_sdk(&p) {
        Ok(()) => true,
        Err(c) => {
            findings.push(finding(Level::Error, Kind::Version, Some(c.as_str()), Some("/sdk".into()), manifest_pos(&n, "/sdk"),
                format!("SDK 版本 {} 本机宿主不支持，可以保存为草稿但不能运行", p.manifest.get("sdk").and_then(Json::as_str).unwrap_or("?")),
                "\"sdk\":\"1.0\"（当前宿主支持 SDK 1.0）"));
            false
        }
    };
    findings.extend(hints(&n, &p));
    Report { accepted: true, runnable, digest: Some(p.digest.clone()), manifest: Some(p.manifest.clone()), findings }
}

/// The one error the importer stopped at, explained.
pub fn explain_import(text: &str, d: &Diagnostic) -> Finding {
    let n = normalized(text);
    let pos = d.line.zip(d.column);
    let code = Some(d.code.as_str());
    let err = |kind, field: Option<String>, message: String, fix: &str| finding(Level::Error, kind, code, field, pos, message, fix);
    match (d.code, d.field.as_deref()) {
        (Code::PermissionDenied, f) => err(Kind::Capability, f.map(String::from),
            "清单 tier 为 normal，但 local.exec、tool 依赖或随附程序需要高权限".into(), "\"tier\":\"high\"（只在用户明确要求并接受高权限风险时使用）"),
        (Code::LimitExceeded, Some(f)) if f.starts_with("/assets/") => err(Kind::Limit, Some(f.into()), "随附物解码后合计超过 128 KiB".into(), "缩小或移除随附程序，改用已登记的 tool 依赖"),
        (Code::LimitExceeded, _) => {
            let (msg, fix) = match d.line {
                None if text.len() > package::LIMIT_RAW => ("内容超过传输上限 2 MiB", "只粘贴一段脚本；正文按 UTF-8 不超过 1 MiB"),
                None => ("规范化后的全文超过 1 MiB", "精简正文，全文含前缀与换行按 UTF-8 不超过 1048576 字节"),
                Some(2) => ("清单超过 256 KiB 或嵌套超过 12 层", "清单写成紧凑单行 JSON，对象和数组嵌套不超过 12 层"),
                Some(_) => ("超过大小上限", "精简内容"),
            };
            err(Kind::Limit, d.field.clone(), msg.into(), fix)
        }
        (Code::FormatInvalid, Some(f)) => explain_field(&n, f, d),
        (Code::FormatInvalid, None) => explain_frame(&n, d),
        (c, f) => err(Kind::Field, f.map(String::from), format!("导入时被拒绝（{}）", c.as_str()), "按《vPaste 脚本生成规范》修改后重新导入"),
    }
}

fn explain_field(n: &str, f: &str, d: &Diagnostic) -> Finding {
    let pos = d.line.zip(d.column);
    let segs: Vec<&str> = f.split('/').skip(1).collect();
    let last = *segs.last().unwrap_or(&"");
    let err = |kind, message: String, fix: &str| finding(Level::Error, kind, Some(d.code.as_str()), Some(f.to_string()), pos, message, fix);
    // An object key that no manifest object accepts: name it locally, fix is to delete it.
    if !last.is_empty() && !last.chars().all(|c| c.is_ascii_digit()) && !known_key(last) {
        return err(Kind::Field, format!("清单含有未列字段“{last}”"), "删除这个字段；清单只能有规范列出的字段");
    }
    let manifest = frame(n).and_then(|(ms, me, _)| json::parse(&n[ms..me], &ParseOptions::MANIFEST).ok());
    let at = |p: &str| manifest.as_ref().and_then(|m| pointer(m, p));
    match segs.as_slice() {
        ["output"] => err(Kind::Field, "output 不是支持的输出，或与 mail.send 不成对".into(),
            "\"output\":\"copyText\"；可选 copyText、replaceText、panel、saveFile、mailReceipt；声明 mail.send 时只能且必须用 mailReceipt"),
        ["sdk"] => err(Kind::Version, "sdk 必须是 \"主.次\" 形式的字符串".into(), "\"sdk\":\"1.0\""),
        ["version"] => err(Kind::Field, "version 必须是三段十进制数字，除 0 外无前导零".into(), "\"version\":\"1.0.0\"（修复后递增，如 1.0.1）"),
        ["id"] => err(Kind::Field, "id 必须是 2–64 位小写字母、数字、点或连字符，每段以字母开头".into(), "\"id\":\"local.my-tool\""),
        ["name"] | ["description"] => err(Kind::Field, format!("{last} 必须是非空单行纯文本（name 不超过 40 个字，description 不超过 160 个字）"), "\"name\":\"整理文本\",\"description\":\"一句话说明脚本做什么\""),
        ["platforms"] => err(Kind::Field, "platforms 必须是 windows、macos 组成的非空去重数组".into(), "\"platforms\":[\"windows\",\"macos\"]"),
        ["tier"] => err(Kind::Field, "tier 只能是 normal 或 high".into(), "\"tier\":\"normal\""),
        ["input"] => err(Kind::Field, "input 必须是 text、image、files 组成的非空去重数组".into(), "\"input\":[\"text\"]"),
        ["permissions", ..] => {
            let op = at(&format!("/permissions/{}/op", segs.get(1).unwrap_or(&""))).and_then(|v| v.as_str().map(String::from));
            let decl = APIS.iter().find(|a| Some(a.op) == op.as_deref()).map(|a| a.decl).unwrap_or("{\"op\":\"ui\"}、{\"op\":\"image.transform\"}、{\"op\":\"document.toPdf\"} 等，见规范“可选异步能力”");
            let kind = if op.as_deref() == Some("local.exec") && segs.len() == 2 { Kind::Assets } else { Kind::Capability };
            let msg = if kind == Kind::Assets { "local.exec 的 key 既没有对应的 tool 依赖，也没有对应的随附程序".to_string() } else { format!("第 {} 项权限声明不符合要求", segs.get(1).and_then(|s| s.parse::<usize>().ok()).map(|i| i + 1).unwrap_or(0)) };
            let fix = if kind == Kind::Assets { "在 dependencies 加 {\"key\":\"toolA\",\"kind\":\"tool\",\"platform\":\"both\",\"version\":\"1.0.0\"}，key 与权限一致" } else { decl };
            err(kind, msg, fix)
        }
        ["settings", _, rest @ ..] => {
            let fix = match rest.first().copied() {
                Some("key") => "\"key\":\"prefix\"（字母开头，字母数字下划线，最长 32，不重复）",
                Some("label") => "\"label\":\"前缀\"（非空单行，不超过 40 个字）",
                Some("type") => "\"type\":\"text\"；可选 text、boolean、choice、secret",
                Some("options") => "\"type\":\"choice\",\"options\":[\"合并\",\"删除\"]（非空、每项非空、不重复）",
                Some("default") => "default 与 type 同类型；choice 的默认须在 options 内；secret 不写默认值",
                _ => "{\"key\":\"prefix\",\"label\":\"前缀\",\"type\":\"text\",\"required\":false}",
            };
            err(Kind::Field, "设置项不符合要求".into(), fix)
        }
        ["dependencies", ..] => err(Kind::Assets, "依赖声明不符合要求，或平台展开没有恰好覆盖 platforms".into(),
            "{\"key\":\"toolA\",\"kind\":\"tool\",\"platform\":\"both\",\"version\":\"1.0.0\"}（kind 为 application、converter 或 tool，version 为最低三段版本）"),
        ["assets", _, "sha256"] => err(Kind::Assets, "随附物的 sha256 与 data 解码后的内容不一致".into(), "sha256 写 data 按 Base64 解码后字节的小写十六进制 SHA-256（64 位）"),
        ["assets", _, "data"] => err(Kind::Assets, "随附物 data 不是严格 Base64".into(), "data 用标准 Base64（含补位），不换行"),
        ["assets", ..] => err(Kind::Assets, "随附物与 local.exec 的 key 不对应，或与依赖重名、平台重复".into(),
            "{\"key\":\"toolA\",\"platform\":\"both\",\"sha256\":\"…\",\"data\":\"…\"}，key 与 local.exec 权限一致，tier 为 high"),
        _ => err(Kind::Field, "清单字段不符合要求".into(), "按《vPaste 脚本生成规范》“清单必须包含以下全部字段”修改"),
    }
}

fn pointer<'a>(j: &'a Json, p: &str) -> Option<&'a Json> {
    let mut cur = j;
    for s in p.split('/').skip(1) {
        cur = match cur { Json::Arr(a) => a.get(s.parse::<usize>().ok()?)?, _ => cur.get(s)? };
    }
    Some(cur)
}

fn explain_frame(n: &str, d: &Diagnostic) -> Finding {
    let pos = d.line.zip(d.column);
    let err = |kind, message: String, fix: &str| finding(Level::Error, kind, Some(d.code.as_str()), None, pos, message, fix);
    let (line, column) = (d.line.unwrap_or(0), d.column.unwrap_or(0));
    // The scalar the importer stopped at.
    let byte = nth_line_col_byte(n, line, column);
    let ch = byte.and_then(|b| n[b..].chars().next());
    if ch == Some('\r') {
        return err(Kind::Header, "有单独的回车符（CR）".into(), "换行统一用 LF");
    }
    if let Some(c) = ch.filter(|c| json::is_forbidden_scalar(*c)) {
        return err(Kind::Header, format!("有不允许的不可见字符 U+{:04X}", c as u32), "删除这个字符；正文和清单都不能含 NUL、U+FEFF 或方向控制字符");
    }
    if n.ends_with("\n\n") && byte == Some(n.trim_end_matches('\n').len() + 1) {
        return err(Kind::Header, "末尾有多余的空行".into(), "最后一行是 }，后面只跟一个换行");
    }
    match line {
        1 => {
            let first = n.lines().next().unwrap_or("");
            if first.starts_with("// @vpaste-script") && first != LINE1 {
                err(Kind::Version, "脚本格式版本只能是 1".into(), "第一行逐字写 // @vpaste-script 1")
            } else {
                err(Kind::Header, "第一行不是脚本标记（前面不能有空行、说明或围栏）".into(), "第一行逐字写 // @vpaste-script 1")
            }
        }
        2 => {
            let Some((ms, me, _)) = frame(n) else {
                return err(Kind::Header, "第二行不是清单".into(), "第二行写 // @manifest 加单行严格 JSON 对象");
            };
            match json::parse(&n[ms..me], &ParseOptions::MANIFEST) {
                Err(e) => {
                    let (msg, fix) = match e.kind {
                        JsonErrorKind::DuplicateKey => ("清单有重复的键", "每个键只写一次"),
                        JsonErrorKind::ForbiddenKey => ("清单用了禁用的键 constructor、prototype 或 __proto__", "改用其他键名"),
                        JsonErrorKind::UnsafeInteger | JsonErrorKind::InvalidNumber | JsonErrorKind::NegativeZero => ("清单数字不是安全整数", "只写 -9007199254740991 到 9007199254740991 之间的整数"),
                        JsonErrorKind::ForbiddenChar | JsonErrorKind::ControlInString | JsonErrorKind::LoneSurrogate | JsonErrorKind::InvalidEscape => ("清单字符串含不允许的字符或转义", "去掉控制字符、方向控制字符和不配对的代理项"),
                        _ => ("清单不是严格 JSON（注释、尾逗号、缺引号或逗号）", "第二行写成单行严格 JSON：键加双引号，不写注释和尾逗号"),
                    };
                    err(Kind::Manifest, msg.into(), fix)
                }
                Ok(_) => err(Kind::Manifest, "清单必须是以 { 开头、} 结尾的单行 JSON 对象".into(), "第二行写 // @manifest {…}"),
            }
        }
        _ => {
            let Some((_, _, bs)) = frame(n) else { return err(Kind::Header, "缺少函数".into(), "第三行写 async function run(ctx) {"); };
            let body = &n[bs..];
            if !body.starts_with(BODY_PREFIX) {
                return err(Kind::Header, "第三行必须逐字是 async function run(ctx) {（辅助函数和常量写在 run 里面）".into(), "第三行写 async function run(ctx) {");
            }
            if !body.trim_end_matches('\n').ends_with('}') {
                // Usually code appended after run; the pre-parse names it precisely.
                return match crate::check(body) {
                    Err(v) if v.rule == "single-declaration" => body_finding(body, v, err),
                    _ => err(Kind::Header, "最后一行不是 }".into(), "以 } 和一个换行结束，不追加调用或其他代码"),
                };
            }
            match crate::check(body) {
                Ok(()) => err(Kind::Body, "正文不符合脚本格式".into(), "按《vPaste 脚本生成规范》修改正文"),
                Err(v) => body_finding(body, v, err),
            }
        }
    }
}

fn body_finding(body: &str, v: crate::Violation, err: impl Fn(Kind, String, &str) -> Finding) -> Finding {
    let token: String = body[v.offset..].chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$').collect();
    match v.rule {
        "global" => {
            let fix = match token.as_str() {
                "Set" | "Map" | "WeakMap" | "WeakSet" => "用 Object.create(null) 做查找表，键加前缀，例如 const seen = Object.create(null); seen[\"k\" + key] = true;",
                "Date" | "performance" => "不能读时钟；需要日期时让用户在设置或 ctx.ui.ask 里填写",
                "fetch" | "XMLHttpRequest" | "WebSocket" => "不能联网；在线处理只用 ctx.process.translate 等已声明的接口",
                "require" | "process" | "Buffer" | "module" | "exports" => "没有 Node 环境；只用 ctx 提供的接口",
                "window" | "document" | "navigator" | "globalThis" | "self" => "没有浏览器环境；只用 ctx 提供的接口",
                "setTimeout" | "setInterval" | "queueMicrotask" => "没有定时器；顺序 await 每个调用",
                "console" => "删除 console 调用；需要展示时返回 panel",
                "BigInt" | "Symbol" | "Proxy" | "Reflect" | "Intl" | "Uint8Array" | "ArrayBuffer" | "SharedArrayBuffer" | "Atomics" | "WeakRef" => "只用 Object、Array、String、Number、Boolean、Math、JSON、RegExp、Promise 和 Error 系列",
                "eval" | "Function" => "不能动态求值；直接写出代码",
                _ => "只用 Object、Array、String、Number、Boolean、Math、JSON、RegExp、Promise、Error 系列和 ctx；局部变量先声明再用",
            };
            err(Kind::Body, format!("使用了不允许的全局名“{token}”"), fix)
        }
        "member" => err(Kind::Body, format!("使用了不允许的成员“{token}”"),
            "不用依赖区域的 toLocale…、localeCompare，也不用 constructor、__proto__；比较字符串用 < 和 >"),
        "Math.random" => err(Kind::Body, "使用了 Math.random".into(), "结果必须可重复；需要变化时让用户在设置或提问中给出"),
        "import" => err(Kind::Body, "使用了 import".into(), "不能导入模块；所需逻辑写在 run 里面"),
        "single-declaration" => err(Kind::Body, "第三行起只能有一个顶层函数 run".into(), "把辅助函数和常量移到 run 里面，函数后不追加任何代码"),
        "entry-shape" => err(Kind::Header, "顶层函数必须是 async function run(ctx)".into(), "第三行写 async function run(ctx) {"),
        "early-error" => err(Kind::Body, "严格模式不允许的写法".into(), "去掉 with、重复参数名、八进制字面量、对 arguments 或 eval 赋值等"),
        _ => err(Kind::Body, "JavaScript 语法错误".into(), "按 ECMAScript 2022 严格脚本语法修改这一处"),
    }
}

/// Byte offset of (line, column-in-scalars), both 1-based.
fn nth_line_col_byte(n: &str, line: usize, column: usize) -> Option<usize> {
    if line == 0 { return None; }
    let start = if line == 1 { 0 } else { n.match_indices('\n').nth(line - 2)?.0 + 1 };
    let mut it = n[start..].char_indices();
    let mut off = None;
    for _ in 0..column { off = it.next().map(|(i, _)| start + i); }
    off.or(if column == 0 { Some(start) } else { None })
}

// ---- static hints on an accepted body ---------------------------------------------------

fn hints(n: &str, p: &Package) -> Vec<Finding> {
    let Some((_, _, bs)) = frame(n) else { return Vec::new() };
    let body = &n[bs..];
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, body, SourceType::script()).parse();
    if !ret.errors.is_empty() { return Vec::new(); }
    let mut v = Hints { calls: Vec::new(), inputs: Vec::new(), returns: Vec::new(), depth: 0 };
    v.visit_program(&ret.program);
    let pos = |off: u32| json::line_col(n, bs + off as usize);
    let m = &p.manifest;
    let declared: Vec<String> = m.get("permissions").and_then(Json::as_arr).map(|a| a.iter().filter_map(|x| x.get("op").and_then(Json::as_str).map(String::from)).collect()).unwrap_or_default();
    let output = m.get("output").and_then(Json::as_str).unwrap_or("");
    let inputs: Vec<&str> = m.get("input").and_then(Json::as_arr).map(|a| a.iter().filter_map(Json::as_str).collect()).unwrap_or_default();
    let mut out = Vec::new();
    for c in &v.calls {
        let Some(api) = APIS.iter().find(|a| a.call == c.name) else {
            out.push(finding(Level::Hint, Kind::Capability, None, None, Some(pos(c.at)), format!("ctx.{} 不是 SDK 1.0 的接口", c.name), "只用规范“可选异步能力”列出的接口"));
            continue;
        };
        if !declared.iter().any(|d| d == api.op) {
            out.push(finding(Level::Hint, Kind::Capability, None, None, Some(pos(c.at)),
                format!("调用了 ctx.{}，但清单 permissions 没有声明 {}，运行到这里会停止", c.name, api.op), format!("在 permissions 加 {}", api.decl)));
        }
        if let Some((keys, at, spread)) = &c.object {
            let missing: Vec<&str> = api.required.iter().filter(|k| !keys.iter().any(|x| x == *k)).copied().collect();
            let extra: Vec<&str> = keys.iter().filter(|k| !api.required.contains(&k.as_str()) && !api.optional.contains(&k.as_str())).map(String::as_str).collect();
            if (!missing.is_empty() && !spread) || !extra.is_empty() {
                let mut what = Vec::new();
                if !missing.is_empty() && !spread { what.push(format!("缺少 {}", missing.join("、"))); }
                if !extra.is_empty() { what.push(format!("多了 {}", extra.join("、"))); }
                out.push(finding(Level::Hint, Kind::Param, None, None, Some(pos(*at)), format!("ctx.{} 的参数{}，运行时会以参数无效停止", c.name, what.join("，")), api.example));
            }
        }
    }
    for (i, d) in declared.iter().enumerate() {
        if !v.calls.iter().any(|c| APIS.iter().any(|a| a.call == c.name && a.op == d)) {
            out.push(finding(Level::Hint, Kind::Capability, None, Some(format!("/permissions/{i}")), manifest_pos(n, &format!("/permissions/{i}")),
                format!("声明了 {d} 但正文没有调用"), "按最小权限删除没有用到的权限"));
        }
    }
    for (kind, at) in &v.inputs {
        if !inputs.contains(&kind.as_str()) {
            out.push(finding(Level::Hint, Kind::Field, None, None, Some(pos(*at)), format!("读取了 ctx.input.{kind}，但清单 input 没有 {kind}"), format!("\"input\" 加上 \"{kind}\"，多种输入时按 ctx.input.kind 分支")));
        }
    }
    // P9-05: the offline check does not know the machine; a one-platform package is said so.
    if let Some(ps) = m.get("platforms").and_then(Json::as_arr).filter(|a| a.len() == 1) {
        let only = if ps[0].as_str() == Some("macos") { "macOS" } else { "Windows" };
        out.push(finding(Level::Hint, Kind::Field, None, Some("/platforms".into()), manifest_pos(n, "/platforms"),
            format!("只声明了 {only}，在另一端会以平台不支持停止"), "两端都能运行时写 \"platforms\":[\"windows\",\"macos\"]"));
    }
    if let Some((_, want, shape)) = OUTPUT_SHAPES.iter().find(|(o, _, _)| *o == output) {
        for (ty, at) in &v.returns {
            if ty != want {
                out.push(finding(Level::Hint, Kind::Result, None, None, Some(pos(*at)), format!("返回 type 为 \"{ty}\"，与声明的输出 {output} 不符，运行时会判结果无效"), *shape));
            }
        }
    }
    out
}

struct Call { name: String, at: u32, object: Option<(Vec<String>, u32, bool)> }
struct Hints { calls: Vec<Call>, inputs: Vec<(String, u32)>, returns: Vec<(String, u32)>, depth: u32 }

fn ctx_path<'a>(e: &'a Expression<'a>) -> Option<Vec<&'a str>> {
    match e {
        Expression::Identifier(i) if i.name == "ctx" => Some(vec![]),
        Expression::StaticMemberExpression(m) => { let mut p = ctx_path(&m.object)?; p.push(m.property.name.as_str()); Some(p) }
        _ => None,
    }
}

impl<'a> Visit<'a> for Hints {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Some(path) = ctx_path(&it.callee) {
            if path.len() == 2 {
                let object = match it.arguments.first() {
                    Some(Argument::ObjectExpression(o)) => {
                        let mut keys = Vec::new();
                        let mut spread = false;
                        for p in &o.properties {
                            match p {
                                ObjectPropertyKind::ObjectProperty(p) => match &p.key {
                                    PropertyKey::StaticIdentifier(k) => keys.push(k.name.to_string()),
                                    PropertyKey::StringLiteral(s) => keys.push(s.value.to_string()),
                                    _ => spread = true,
                                },
                                ObjectPropertyKind::SpreadProperty(_) => spread = true,
                            }
                        }
                        Some((keys, o.span.start, spread))
                    }
                    _ => None,
                };
                self.calls.push(Call { name: path.join("."), at: it.callee.span().start, object });
            }
        }
        walk::walk_call_expression(self, it);
    }
    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        if let Some(p) = ctx_path(&it.object) {
            if p == ["input"] && ["text", "image", "files"].contains(&it.property.name.as_str()) {
                self.inputs.push((it.property.name.to_string(), it.property.span.start));
            }
        }
        walk::walk_static_member_expression(self, it);
    }
    fn visit_function(&mut self, it: &Function<'a>, flags: oxc_semantic::ScopeFlags) {
        self.depth += 1;
        walk::walk_function(self, it, flags);
        self.depth -= 1;
    }
    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.depth += 1;
        walk::walk_arrow_function_expression(self, it);
        self.depth -= 1;
    }
    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        if self.depth == 1 {
            if let Some(Expression::ObjectExpression(o)) = &it.argument {
                for p in &o.properties {
                    if let ObjectPropertyKind::ObjectProperty(p) = p {
                        let is_type = matches!(&p.key, PropertyKey::StaticIdentifier(k) if k.name == "type") || matches!(&p.key, PropertyKey::StringLiteral(s) if s.value == "type");
                        if let (true, Expression::StringLiteral(s)) = (is_type, &p.value) { self.returns.push((s.value.to_string(), o.span.start)); }
                    }
                }
            }
        }
        walk::walk_return_statement(self, it);
    }
}

// ---- the fact the author UI receives ------------------------------------------------------

/// What the host hands the author UI after importing pasted or opened text (`imported`
/// fact): the importer's own result, the SDK stage, and the same explanation `cs-check`
/// gives (kind label and fixed repair example only; never script text).
pub fn host_import_fact(text: &str) -> Json {
    let explain = |f: &Finding| Json::obj([("kind", Json::str(f.kind.as_str())), ("label", Json::str(f.kind.label())), ("fix", Json::str(f.fix.clone()))]);
    match import_text(text, &Es2022Strict) {
        Ok(p) => {
            let sdk = match check_sdk(&p) { Ok(()) => Json::Null, Err(c) => Json::str(c.as_str()) };
            let r = check_text(text);
            let e = r.findings.iter().find(|f| f.level == Level::Error).map(explain).unwrap_or(Json::Null);
            Json::obj([("ok", Json::Bool(true)), ("manifest", p.manifest.clone()), ("digest", Json::str(p.digest.clone())),
                ("canonical", Json::str(p.canonical.clone())), ("sdkProblem", sdk), ("explain", e)])
        }
        Err(d) => Json::obj([("ok", Json::Bool(false)), ("code", Json::str(d.code.as_str())),
            ("explain", explain(&explain_import(text, &d))),
            ("field", d.field.clone().map(Json::str).unwrap_or(Json::Null)),
            ("line", d.line.map(|l| Json::Int(l as i64)).unwrap_or(Json::Null)),
            ("column", d.column.map(|c| Json::Int(c as i64)).unwrap_or(Json::Null))]),
    }
}

// ---- run-time errors --------------------------------------------------------------------

/// Explain a run-time refusal for the author: the host reports the code, and where it has
/// them, the declared output, the call and the argument pointer it refused.
pub fn explain_run(code: &str, output: Option<&str>, op: Option<&str>, field: Option<&str>) -> Finding {
    let f = |kind, message: String, fix: String| Finding { level: Level::Error, kind, code: Code::parse(code).map(Code::as_str), field: field.map(String::from), line: None, column: None, message, fix };
    match code {
        "ARG_INVALID" => {
            let api = op.and_then(|o| APIS.iter().find(|a| a.call == o));
            let what = field.map(|p| format!("参数 {} ", p.trim_start_matches('/'))).unwrap_or_default();
            f(Kind::Param, format!("调用 {} 时{}不符合要求，宿主没有执行这次调用", op.map(|o| format!("ctx.{o}")).unwrap_or_else(|| "接口".into()), what),
                api.map(|a| a.example.to_string()).unwrap_or_else(|| "按规范“可选异步能力”中的参数写法修改".into()))
        }
        "RESULT_INVALID" => {
            let shape = output.and_then(|o| OUTPUT_SHAPES.iter().find(|(x, _, _)| *x == o)).map(|(_, _, s)| s.to_string()).unwrap_or_else(|| "按声明的 output 返回对应对象".into());
            f(Kind::Result, format!("返回的对象与声明的输出{}不符，没有交付", output.map(|o| format!(" {o} ")).unwrap_or_default()), shape)
        }
        "PERMISSION_DENIED" => f(Kind::Capability, "调用或交付超出了声明的权限范围，或授权未通过".into(), "只调用已声明的接口；服务的 types 与实际传递的数据一致".into()),
        "DEPENDENCY_MISSING" => f(Kind::Assets, "声明的依赖在本机未就绪".into(), "按依赖说明安装或绑定后“重新检测”；dependencies 只写确实需要的 key、kind、平台与最低版本".into()),
        "CAPABILITY_MISSING" => f(Kind::Capability, "本机缺少这项能力的配置、凭据或登记".into(), "在设置中补全凭据；service 用公开卡上的已登记 ID".into()),
        "SDK_UNSUPPORTED" => f(Kind::Version, "宿主不支持该 SDK 版本".into(), "\"sdk\":\"1.0\"".into()),
        "SCRIPT_ERROR" => f(Kind::Body, "脚本运行时抛出了错误".into(), "检查空输入、缺失的可选设置和接口返回值；只捕获规范允许的 SERVICE_FAILED".into()),
        "LIMIT_EXCEEDED" => f(Kind::Limit, "运行中超出了大小、时间或内存上限".into(), "缩小结果或分批处理".into()),
        other => f(Kind::Field, format!("运行未完成（{other}），不是脚本格式问题"), "这类问题在本机处理，不需要修改脚本".into()),
    }
}

// ---- output -----------------------------------------------------------------------------

impl Finding {
    pub fn to_json(&self) -> Json {
        let opt = |v: Option<usize>| v.map(|x| Json::Int(x as i64)).unwrap_or(Json::Null);
        Json::obj(vec![
            ("level", Json::str(if self.level == Level::Error { "error" } else { "hint" })),
            ("kind", Json::str(self.kind.as_str())),
            ("code", self.code.map(Json::str).unwrap_or(Json::Null)),
            ("field", self.field.as_deref().map(Json::str).unwrap_or(Json::Null)),
            ("line", opt(self.line)), ("column", opt(self.column)),
            ("message", Json::str(&self.message)), ("fix", Json::str(&self.fix)),
        ])
    }
    fn place(&self) -> String {
        match (self.line, self.column) { (Some(l), Some(c)) => format!("第 {l} 行第 {c} 列"), (Some(l), None) => format!("第 {l} 行"), _ => "全文".into() }
    }
    /// A field path is echoed into a prompt only if every segment is a known key or index.
    fn safe_field(&self) -> Option<&str> {
        let f = self.field.as_deref()?;
        f.split('/').skip(1).all(|s| known_key(s) || (!s.is_empty() && s.len() <= 3 && s.chars().all(|c| c.is_ascii_digit()))).then_some(f)
    }
}

impl Report {
    pub fn verdict(&self) -> &'static str {
        match (self.accepted, self.runnable) {
            (true, true) => "可以导入，可以运行",
            (true, false) => "可以导入为草稿，但本机宿主不能运行",
            _ => "拒绝导入",
        }
    }
    pub fn to_json(&self, name: &str) -> Json {
        Json::obj(vec![
            ("file", Json::str(name)),
            ("accepted", Json::Bool(self.accepted)), ("runnable", Json::Bool(self.runnable)),
            ("digest", self.digest.as_deref().map(Json::str).unwrap_or(Json::Null)),
            ("verdict", Json::str(self.verdict())),
            ("findings", Json::Arr(self.findings.iter().map(Finding::to_json).collect())),
        ])
    }
    pub fn to_text(&self, name: &str) -> String {
        let mut s = format!("{name}：{}", self.verdict());
        if let Some(d) = &self.digest { s.push_str(&format!("（摘要 {}）", &d[..12])); }
        s.push('\n');
        for f in &self.findings {
            s.push_str(&format!("  {} {} [{}] {}{}\n", if f.level == Level::Error { "错误" } else { "提示" }, f.place(), f.kind.label(),
                f.message, f.code.map(|c| format!("（{c}）")).unwrap_or_default()));
            s.push_str(&format!("    改法：{}\n", f.fix));
        }
        if self.findings.iter().any(|f| f.level == Level::Hint) { s.push_str("  提示只是静态阅读的建议，是否接受以导入结果为准。\n"); }
        s
    }
    /// A repair prompt for an external AI: host facts (kind, place, code, a known field
    /// path) and fixed templates only. No script text, name, path or input goes in.
    pub fn repair_prompt(&self) -> Option<String> {
        let fs = &self.findings;
        if fs.is_empty() { return None; }
        let mut lines = vec!["请依照 vPaste 脚本格式 1、SDK 1.0 修改上一段脚本。".to_string()];
        for f in fs {
            let field = f.safe_field().map(|x| format!("字段 {x}，")).unwrap_or_default();
            lines.push(format!("- {}：{}，{}问题类别为{}{}。改法：{}", if f.level == Level::Error { "必须修改" } else { "建议检查" }, f.place(), field, f.kind.label(),
                f.code.map(|c| format!("（{c}）")).unwrap_or_default(), f.fix));
        }
        lines.push("只返回一段完整脚本，递增 version，不附解释或围栏。不能满足时只用自然语言说明原因。".into());
        lines.push("不要扩大权限、改变输出目的或使用规范未列出的接口。信息不足请先提问。".into());
        Some(lines.join("\n"))
    }
}
