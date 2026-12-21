//! Work order 70 (harness/platform): the same-source probe package for the Windows and macOS
//! engineers, generated from this tree so that it cannot drift from the interfaces.
//!
//! `harness/platform/probe/` holds: the identity of the interfaces it was made from (digests of the
//! port, error and wire sources), the shortest cloud runs frame by frame (to replay natively
//! and compare, first divergence reported back), every platform port with what the cloud
//! verified (fakes only) and the missing-capability branch it must keep, and the checklist of
//! E04 four-cell write-back, focus and permission items, each marked 未验证 per platform.
//!
//! The test regenerates the package and fails if the committed copy differs, so each round of
//! interface changes has to revise the package too. Regenerate with `CS_PROBE=write`.
use cs_contract::json::{parse, Json, ParseOptions};
use cs_contract::sha256_hex;
use cs_fixtures::*;
use cs_harness::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn lab() -> PathBuf {
    PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| env!("CARGO_MANIFEST_DIR").to_string())).join("..")
}
fn src(rel: &str) -> String { std::fs::read_to_string(lab().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}")) }
fn tsv(rows: &[Vec<String>]) -> String { rows.iter().map(|r| r.join("\t")).collect::<Vec<_>>().join("\n") + "\n" }
fn s(x: &str) -> String { x.to_string() }

/// Port methods as declared in contract/src/ports.rs: (trait, method, signature, doc, fake call).
fn ports() -> Vec<[String; 5]> {
    let text = src("contract/src/ports.rs");
    let mut fake = BTreeMap::new();
    for l in text.lines() {
        let l = l.trim();
        if let (Some(a), Some(b)) = (l.find("fn "), l.find("self.script.call(\"")) {
            let name = l[a + 3..].split('(').next().unwrap().to_string();
            let call = l[b + 18..].split('"').next().unwrap().to_string();
            fake.insert(name, call);
        }
    }
    let (mut out, mut tr, mut doc) = (Vec::new(), String::new(), Vec::<String>::new());
    for l in text.lines() {
        let t = l.trim();
        if let Some(r) = t.strip_prefix("pub trait ") { tr = r.split([' ', '{']).next().unwrap().to_string(); doc.clear(); if !t.contains("fn ") { continue; } }
        if t.starts_with("impl") || t.starts_with("pub struct") { tr.clear(); }
        if tr.is_empty() || tr == "Clock" { continue; }
        if let Some(d) = t.strip_prefix("/// ") { doc.push(d.to_string()); continue; }
        if t.starts_with("fn ") && t.ends_with(';') {
            let name = t[3..].split('(').next().unwrap().to_string();
            let sig = t.trim_end_matches(';').to_string();
            let call = fake.get(&name).cloned().unwrap_or_default();
            out.push([tr.clone(), name, sig, doc.join(" "), call]);
            doc.clear();
        }
    }
    out
}

/// Where each port lands natively and which design section governs it.
fn native(call: &str) -> (&'static str, &'static str, &'static str) {
    match call {
        "selection.probe" | "selection.read" => ("T4 文字选择/多文件/刚截图、E01、E02", "UIA TextPattern（无窗口 MTA）；Explorer 选中 Shell 项；截图来源登记", "AX 信任与安全角色后读选择；Finder 视图 AX 子项；pasteboard 关联截图事件"),
        "selection.publish" => ("T2 候选到达、P2", "Rust 摘要送对应 HWND 代次，STA 局部更新", "SESSION 匹配后 AppKit 主线程更新，保留 first responder"),
        "history.findSame" | "history.commitStart" | "history.queryMarker" | "history.readCard" => ("E05 原文事务", "隔离测试库，与 2.0 数据库分开", "隔离测试库，与 2.0 数据库分开"),
        "target.epoch" | "target.copy" => ("T4 替换文字、E04 四格", "剪贴板序列号；排他写区内重读序列与目标", "changeCount 与 pasteboard 所有权；需可证明的条件提交"),
        "target.replace" => ("T4 替换文字、E04 四格", "可绑定控件、范围、版本与提交的编辑接口", "可写选区接口能核实同文档、同范围与提交条件"),
        "file.verify" | "file.saveNew" => ("T4 权限与文件、C5 另存", "文件身份核验；系统保存对话框与保存代理", "文件身份核验；NSSavePanel 与保存代理"),
        "consent.decide" => ("W1–W4、43 可信确认", "宿主原生确认窗，脚本与其他窗口不能抢先确认", "宿主原生确认窗，脚本与其他窗口不能抢先确认"),
        "window.open" | "window.show" | "window.hide" => ("T2 已启动、W2/W3", "WinUI 独立任务窗；只隐藏匹配面板并释放置顶", "独立 NSPanel/窗口；关联会话收起，失焦不取消任务"),
        "service.translate" | "service.mailSend" => ("33 在线服务、S5", "凭据管理器；真实服务另行授权", "钥匙串；真实服务另行授权"),
        _ => ("—", "—", "—"),
    }
}

/// E04: four cells, three insertion stages, five interferences, each recorded on its own.
fn four_cells() -> Vec<Vec<String>> {
    let cells = [
        ("W-copyText", "windows", "原目标身份及切换代次、原剪贴板代次", "在排他写区重读序列和目标，证明至实际发布期间两者仍受保护；仅打开剪贴板不保护编辑器"),
        ("W-replaceText", "windows", "同上，另含文档、控件、原文和选区范围", "条件编辑适配器与剪贴板保护合并生效；UIA 读到范围或按键返回不够"),
        ("M-copyText", "macos", "原目标及切换代次、pasteboard 所有权和计数", "需系统或协作方提供可证明的条件提交；前后读 changeCount 不够"),
        ("M-replaceText", "macos", "同上，另含文档、控件、原文和选区范围", "证明编辑版本、范围及剪贴板条件联合保护；AX 可写本身不够"),
    ];
    let stages = [("before", "末检前"), ("between", "末检后至生效"), ("after", "生效后")];
    let changes = [("doc", "换文档"), ("range", "换同文范围"), ("same", "同值复制"), ("away", "切走再回"), ("other", "另一任务先写")];
    let mut rows = vec![vec![s("id"), s("平台"), s("格"), s("保护对象"), s("待证条件"), s("插入时机"), s("干扰"), s("预期"), s("云端"), s("状态")]];
    for (cell, plat, obj, cond) in cells {
        for (sk, st) in stages {
            for (ck, ch) in changes {
                let want = if sk == "after" { "生效后的变化不得被自动恢复覆盖" } else { "阻止旧操作，结果留窗，不误写、不丢新剪贴板" };
                rows.push(vec![format!("E04-{cell}-{sk}-{ck}"), s(plat), s(cell), s(obj), s(cond), s(st), s(ch), s(want),
                    s("仅宿主判定（24、26 合成剪贴板）"), s("未验证")]);
            }
        }
    }
    rows
}

/// Focus and permission items, the same for both platforms with each side's component.
fn checklist() -> Vec<Vec<String>> {
    // (id, area, item, windows, macos, design ref, cloud)
    let items: &[(&str, &str, &str, &str, &str, &str, &str)] = &[
        ("F01", "焦点", "外部应用前台唤醒：真实唤醒才建立来源，区分隐藏、重新聚焦、启动与自动重启只显示", "winui_panel::show / toggle_on_ui_thread", "native_panel::present", "T2 外部应用前台", "40 状态机"),
        ("F02", "焦点", "候选迟到只局部更新，不重置卡片、不夺焦", "STA 已有视图局部更新", "保留 first responder", "T2 候选到达、P2", "40 状态机"),
        ("F03", "焦点", "呼出后立即按 Enter、数字、Esc 仍是历史操作；连开两次", "HandleMainKey、WM_ACTIVATE", "AppKit 历史键盘导航", "P5、E01", "40 状态机"),
        ("F04", "焦点", "F6 只在有候选且未被占用、无弹层时进入口；与平台快捷键冲突记录", "HandleMainKey", "SwiftUI 部件不抢 AppKit 键盘", "P5", "40 状态机"),
        ("F05", "焦点", "输入法合成中所有键（含 Esc、Enter 及抬起）归输入法", "TSF 合成", "NSTextInputClient 合成", "P5、E01", "40 状态机"),
        ("F06", "焦点", "单卡右键菜单按卡片身份绑定，行复用后旧操作失效，菜单关闭不误触粘贴", "EnsureCardContextMenu", "openContextMenu / performMenu", "T2 单卡右键", "40 状态机"),
        ("F07", "焦点", "运行被接受只收起同代且仍聚焦的主窗一次；失焦不闪回；失焦不取消已移交任务", "只隐藏匹配的原生面板并释放置顶", "关联会话收起", "T2 已启动、W4", "41 状态机"),
        ("F08", "焦点", "任务窗固定、失焦隐藏、同一交互链不算失焦、找回保留固定", "WinUI 任务窗", "NSPanel 任务窗", "W2、W3", "41 状态机"),
        ("F09", "焦点", "可信确认默认聚焦安全项，脚本或其他窗口不能抢先确认", "宿主原生确认窗", "宿主原生确认窗", "43、W1", "43 状态机"),
        ("F10", "焦点", "读屏朗读、200% 缩放、高对比、减少动态效果", "Narrator、系统缩放", "VoiceOver、系统缩放", "44、E03", "44 静态页，未渲染（G-40-1）"),
        ("P01", "权限", "系统拒绝或撤销读取、自动化、文件权限时给具体提示，不自动提权、不改安全设置、不反复弹系统框", "普通用户；目标完整性、受保护窗口", "辅助功能、自动化、受保护目录、沙箱、用户选择文件", "T4 权限与文件", "假平台拒绝路径"),
        ("P02", "权限", "密码框、未知角色、远程桌面、提权窗口与安全文本框不取全文", "Windows Terminal、远程桌面、提权窗口", "终端、远程桌面、安全文本框", "T4 边界、E01", "假平台拒绝路径"),
        ("P03", "权限", "普通执行器只读列明的运行库与系统必需资源，只用本次私有暂存", "AppContainer 令牌与容器权限", "受限 helper 的签名、entitlements、沙箱容器", "T5 加载和临时资源", "未测（云端无目标包型，G-13-2）"),
        ("P04", "权限", "普通执行器不能直连网络、访问剪贴板、凭据或主程序命令，无环境密钥和多余句柄", "AppContainer 网络限制、句柄继承", "沙箱网络与继承句柄", "T5 通信和数据", "未测（G-13-2）"),
        ("P05", "权限", "撤销、超时、崩溃后受管后代、租约和可执行工作归零", "Job Object 归属与强制结束", "helper 监督与强制结束", "T5 执行和停止、E06", "引擎内强制收尾已测（13）"),
        ("P06", "权限", "宿主已获准的辅助功能、网络、选文件能力不授给普通子进程；同包型原生探针与受限 JS 两组对照", "按安装版与便携版分别记录", "按直装双架构与商店形态分别记录", "T5 普通进程实际权限、PL03", "未测（G-13-2）"),
        ("P07", "权限", "高权限工具另经 S4 信任绑定，签名与发布者核验，替换后重新信任", "Authenticode 发布者", "代码签名与 Team ID", "S4、E07", "假工具代理（34，G-34-1）"),
        ("E01", "早期子集", "选区读取与焦点：非空、空、多段、密码、排除、暂停、无权限、应用忙", "记事本、Edge 文本框", "TextEdit、Safari 文本框", "E01、T4 首版范围", "假平台"),
        ("E02", "早期子集", "截图可靠性：只有可归因且当前有效的截图补位", "Snipping Tool，另测 ShareX", "系统截屏，另测 CleanShot X", "E02", "假平台"),
        ("E03", "早期子集", "上沿突出卡片：混合 DPI、负坐标、多屏、任务栏或 Dock、透明侧带命中", "PanelLayout、before_show", "固定 host 与移动内容层", "T3、E03", "未测"),
        ("E05", "早期子集", "原文事务：启动前无新增，普通启动后保真，临时输入不入历史", "隔离测试库", "隔离测试库", "E05", "22 临时测试库（SQLite）"),
        ("E06", "早期子集", "执行器实际权限与强制收尾", "目标包型内的 QuickJS 与 V8 执行器", "目标包型内的 QuickJS 与 V8 执行器", "E06", "13 云端两引擎（G-13-1）"),
        ("E11", "早期子集", "包型风险前置：升级时运行、隐藏、等待发送、执行器被占用、主程序与执行器错配", "安装版与便携版，WinUI 默认及回落", "双架构直装与商店形态", "E11、T6", "未测"),
    ];
    let mut rows = vec![vec![s("id"), s("平台"), s("类别"), s("项目"), s("该端对象"), s("设计"), s("云端"), s("状态")]];
    for (id, area, item, win, mac, refs, cloud) in items {
        for (p, obj) in [("windows", win), ("macos", mac)] {
            rows.push(vec![format!("{id}-{}", &p[..1].to_uppercase()), s(p), s(area), s(item), s(obj), s(refs), s(cloud), s("未验证")]);
        }
    }
    rows
}

/// The shortest cloud runs, frame by frame.
fn frames(o: &Outcome) -> String {
    let mut rows = vec![vec![s("序号"), s("方向"), s("kind"), s("sha256"), s("body")]];
    for (i, f) in o.frames.iter().enumerate() {
        let kind = parse(&f.body, &ParseOptions::WIRE).ok().and_then(|j| j.get("kind").and_then(Json::as_str).map(str::to_string)).unwrap_or_default();
        rows.push(vec![i.to_string(), f.from.to_string(), kind, f.sha256.clone(), f.body.clone()]);
    }
    tsv(&rows)
}

fn package() -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    let trim = k5_samples(&design_dir()).into_iter().find(|s| s.contains("\"id\":\"local.trim\"")).unwrap();
    let base = load_vectors(&design_dir()).traces.get("base").unwrap().clone();
    let basic = on_both_engines(&trim, &Case::new("trim-basic", base.get("input").and_then(Json::as_str).unwrap()), "70");
    let cn = on_both_engines(&trim, &Case::new("chinese-whitespace", "\u{3000}\u{3000} 周报\u{3000}草稿  \t\n"), "70");
    files.insert(s("shortest/trim-basic.frames.tsv"), frames(&basic));
    files.insert(s("shortest/chinese-whitespace.frames.tsv"), frames(&cn));
    files.insert(s("shortest/expect.tsv"), tsv(&[
        vec![s("例"), s("end"), s("delivery"), s("counts"), s("剪贴板")],
        vec![s("trim-basic"), basic.end.clone(), s(basic.delivery), cs_harness::encode(&basic.counts_json()), format!("epoch {} {:?}", basic.clipboard.epoch, basic.clipboard.text)],
        vec![s("chinese-whitespace"), cn.end.clone(), s(cn.delivery), cs_harness::encode(&cn.counts_json()), format!("epoch {} {:?}", cn.clipboard.epoch, cn.clipboard.text)],
    ]));

    let mut prow = vec![vec![s("端口"), s("方法"), s("签名"), s("说明"), s("假平台调用名"), s("设计"), s("Windows 候选"), s("macOS 候选"), s("能力缺失分支"), s("云端"), s("Windows"), s("macOS")]];
    for [tr, name, sig, doc, call] in ports() {
        let (refs, win, mac) = native(&call);
        prow.push(vec![tr, name, sig, doc, call, s(refs), s(win), s(mac),
            s("Refused(CAPABILITY_MISSING 或 Q4 码) / Unknown 不自动重试；未登记即拒绝"), s("仅假平台（闭合默认，逐次计数）"), s("未验证"), s("未验证")]);
    }
    files.insert(s("ports.tsv"), tsv(&prow));
    files.insert(s("e04-four-cells.tsv"), tsv(&four_cells()));
    files.insert(s("checklist.tsv"), tsv(&checklist()));

    let ident = |rel: &str| vec![s(rel), sha256_hex(src(rel).as_bytes())];
    files.insert(s("identity.tsv"), tsv(&[
        vec![s("项"), s("值")],
        vec![s("设计"), s("CS-0.2-r1")], vec![s("格式"), s("1")], vec![s("SDK"), s("1.0")], vec![s("wire"), s("1")], vec![s("vectors"), s(VECTORS_VERSION)],
        vec![s("local.trim 包 sha256"), sha256_hex(trim.as_bytes())],
        ident("contract/src/ports.rs"), ident("contract/src/errors.rs"), ident("wire/src/msg.rs"), ident("wire/src/codec.rs"), ident("wire/src/session.rs"),
    ]));
    let n4 = four_cells().len() - 1;
    let nc = checklist().len() - 1;
    files.insert(s("README.md"), format!(
"# 双端同源探针包（工作单 70，自动生成，勿手改）

本包由 `labs/content-scripts/harness/tests/probe.rs` 从当前实验代码生成，`identity.tsv` 记录生成时的接口摘要。接口一变，测试即失败，须用 `CS_PROBE=write cargo test -p cs-harness --test probe` 重新生成，所以每轮接口调整都会同步修订本包。

所有平台项一律标“未验证”。云端只验证了宿主判定和假平台（闭合默认、逐次计数），不能据此宣称任一端通过。

## 文件

- `identity.tsv`：设计与协议版本、local.trim 包摘要、端口与协议源文件摘要。先核对与你手里的工程一致。
- `shortest/`：云端最短例逐帧记录（trim-basic、chinese-whitespace，QuickJS 与 V8 逐字节相同）。在原生宿主上复跑同一输入，逐帧比较 sha256，报告第一处分歧的序号与方向。
- `ports.tsv`：{np} 个平台端口方法，各端候选实现、设计出处和必须保留的能力缺失分支。
- `e04-four-cells.tsv`：E04 四格（Windows 与 macOS 的 copyText、replaceText）× 三个插入时机 × 五种干扰，共 {n4} 项，每项单独记末检、实际生效点和保护方。
- `checklist.tsv`：焦点、权限与早期子集（E01–E03、E05、E06、E11），两端各一行，共 {nc} 项。

## 交回

每项交回 S/U/X/A/M 证据及未测说明：系统、架构、构建参数、权限起点、真实目标见证、窗口变化、回退和已知限制。无法指出保护机制的格记未通过并留窗，自己串行排队不算保证。实机素材留本地，只共享脱敏结论。
", np = prow.len() - 1));
    files
}

#[test]
fn probe_package_is_generated_from_the_current_interfaces() {
    let dir = lab().join("harness/platform/probe");
    let want = package();
    // Every port has a native mapping; an unmapped new port must be added here first.
    for l in want["ports.tsv"].lines().skip(1) { assert!(!l.contains("\t—\t—\t—\t"), "port without a native mapping: {l}"); }
    assert_eq!(want["e04-four-cells.tsv"].lines().count() - 1, 4 * 3 * 5);
    if std::env::var("CS_PROBE").as_deref() == Ok("write") {
        let _ = std::fs::remove_dir_all(&dir);
        for (rel, text) in &want {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
    }
    let mut have = Vec::new();
    fn walk(d: &Path, base: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if e.file_type().unwrap().is_dir() { walk(&e.path(), base, out); } else { out.push(e.path().strip_prefix(base).unwrap().to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")); }
        }
    }
    walk(&dir, &dir, &mut have);
    have.sort();
    assert_eq!(have, want.keys().cloned().collect::<Vec<_>>(), "probe files differ; regenerate with CS_PROBE=write");
    for (rel, text) in &want {
        assert_eq!(&std::fs::read_to_string(dir.join(rel)).unwrap(), text, "{rel} is stale; regenerate with CS_PROBE=write");
    }
}
