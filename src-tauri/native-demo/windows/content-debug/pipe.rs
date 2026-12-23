//! Private stdin/stdout for the WinUI Debug experiment. No script or text input.
#[cfg(not(all(windows, debug_assertions)))]
compile_error!("Windows Debug only");

mod cards;
mod history;
mod host;
mod session;

use std::{
    io::{self, BufRead, Write},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

// XAML selection offsets count UTF-16 code units. Reject split surrogate pairs.
fn selection(text: &str, start: usize, len: usize) -> Option<(String, String, String)> {
    if len == 0 && start == 0 {
        return Some((String::new(), text.into(), String::new()));
    }
    let units: Vec<_> = text.encode_utf16().collect();
    let end = start.checked_add(len)?;
    if len == 0 || end > units.len() {
        return None;
    }
    Some((
        String::from_utf16(&units[..start]).ok()?,
        String::from_utf16(&units[start..end]).ok()?,
        String::from_utf16(&units[end..]).ok()?,
    ))
}
#[test]
fn unicode_range() {
    assert_eq!(
        selection("a🌿春", 1, 2).unwrap(),
        ("a".into(), "🌿".into(), "春".into())
    );
    assert!(selection("a🌿春", 2, 1).is_none());
    assert!(selection("a", usize::MAX, 2).is_none());
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().nth(1).as_deref() != Some("--trim-pipe") {
        std::process::exit(2);
    }
    let exe = std::env::current_exe()?.with_file_name("cs-executor.exe");
    let mut session = session::Session::new();
    let mut current = 0;
    let mut enabled = [true; 3];
    let mut order = cs_personal::order::OrderData::default();
    let mut db = history::open()?;
    let (stored, rev): (String, i64) =
        db.query_row("SELECT mask,rev FROM tools WHERE id=1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    if stored.len() != 3 || !stored.bytes().all(|b| matches!(b, b'0'..=b'3')) {
        return Err("invalid configuration".into());
    }
    order.rev = rev;
    for (i, b) in stored.bytes().enumerate() {
        enabled[i] = b & 1 != 0;
        if b >= b'2' {
            order.pins.push(cards::IDS[i].into());
        }
    }
    let mut rows = Vec::<history::Row>::new();
    let mut frozen = None::<history::Row>;
    let mut base = None::<String>;
    let mut undo = Vec::<String>::new();
    let mut paste = false;
    let mut saves = 0;
    let mut focus = 0;
    let mut workers = Vec::<thread::JoinHandle<_>>::new();
    let (tx, rx) = mpsc::channel();
    let mut last = String::new();
    for command in io::stdin().lock().lines() {
        let Ok(command) = command else { break };
        let now = Instant::now();
        workers.retain(|w| !w.is_finished());
        let mut parts = command.split(':');
        let op = parts.next().unwrap();
        let id = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let card = parts
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(99);
        let tool = parts
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(99);
        session.check(focus, now);
        if session.ready() && !frozen.as_ref().is_some_and(|r| r.unchanged(&db)) {
            session.stop("原文已变化或不可读，请重新选择");
        }
        let same = frozen.as_ref().is_some_and(|r| r.id == card as i64);
        let parent = parts.next().and_then(|v| v.parse::<u64>().ok());
        match op {
            "trimPreview" | "trimApply" | "trimUndo" | "trimDiscard"
                if same && session.ready() && id > current && parent == Some(current) =>
            {
                let text = session.result.as_ref().unwrap().text.clone();
                if op == "trimPreview"
                    && base.is_none()
                    && (enabled.get(tool).copied().unwrap_or(false) || matches!(tool, 3 | 4))
                    && workers.len() < 4
                    && undo.len() < 32
                {
                    let range = parts
                        .next()
                        .and_then(|x| x.parse().ok())
                        .zip(parts.next().and_then(|x| x.parse().ok()));
                    if let Some((left, input, right)) =
                        range.and_then(|(a, b)| selection(&text, a, b))
                    {
                        current = id;
                        base = Some(text);
                        let ticket = session.start(focus, now);
                        let tx = tx.clone();
                        let exe = exe.clone();
                        workers.push(thread::spawn(move || {
                            let reply = host::frozen(&exe, &input, tool, true).map(|mut r| {
                                r.text = format!("{left}{}{right}", r.text);
                                r
                            });
                            let _ = tx.send((ticket, reply));
                        }));
                    } else {
                        session.stop("选区无效，请重跑");
                        current = id;
                    }
                } else if op == "trimApply" && base.is_some() {
                    undo.push(base.take().unwrap());
                    current = id;
                    session.status = "已应用 · 可撤销".into();
                } else if op == "trimDiscard" && base.is_some() {
                    session.result.as_mut().unwrap().text = base.take().unwrap();
                    current = id;
                    session.status = "已放弃预览".into();
                } else if op == "trimUndo" && base.is_none() && !undo.is_empty() {
                    session.result.as_mut().unwrap().text = undo.pop().unwrap();
                    current = id;
                    session.status = "已撤销".into();
                } else {
                    current = id;
                    session.stop("无法继续，请重新运行");
                }
            }
            "trimPreview" | "trimApply" | "trimUndo" | "trimDiscard"
                if same && !session.ready() && id > current && parent == Some(current) =>
            {
                session.stop("修订失效，请重新运行");
                current = id;
            }
            "query" => {
                let (snapshot, items) = history::query(&db)?;
                rows = snapshot;
                println!(
                    r#"history:{{"op":"query","id":{id},"data":{{"hasMore":false,"items":[{items}]}}}}"#
                );
            }
            "trimSave"
                if id == current
                    && base.is_none()
                    && session.ready()
                    && frozen.as_ref().is_some_and(|r| r.id == card as i64) =>
            {
                let row = frozen.as_ref().unwrap();
                session.status = if row.temporary() {
                    "临时内容不能另存"
                } else if history::save(&mut db, row, &session.result.as_ref().unwrap().text)
                    .is_ok()
                {
                    saves += 1;
                    session.finish();
                    "已另存为新记录 · 原文保留"
                } else {
                    "写入失败 · 原文保留，可重试"
                }
                .into();
            }
            "trimRun" | "trimDelay" if id > current => {
                current = id;
                paste = false;
                session.stop("已替换");
                base = None;
                undo.clear();
                let source = rows.iter().find(|r| r.id == card as i64);
                if workers.len() >= 4
                    || !source.is_some_and(|r| r.allows(tool) && r.unchanged(&db))
                    || !enabled[tool]
                {
                    session.status = "无法运行，请检查工具状态或稍后重试".into();
                    session.result = None;
                } else {
                    let row = source.unwrap().clone();
                    frozen = Some(row.clone());
                    let ticket = session.start(focus, now);
                    let tx = tx.clone();
                    let exe = exe.clone();
                    let delay = op == "trimDelay";
                    workers.push(thread::spawn(move || {
                        let started = Instant::now();
                        let reply = host::frozen(&exe, &row.text, tool, row.temporary());
                        // Keep the processing indicator visible for at least 450 ms.
                        let wait = if delay {
                            Duration::from_secs(3)
                        } else {
                            Duration::from_millis(450).saturating_sub(started.elapsed())
                        };
                        thread::sleep(wait);
                        let _ = tx.send((ticket, reply));
                    }));
                }
            }
            "trimPin" if tool < enabled.len() => {
                let key = cards::IDS[tool].to_owned();
                if order.pins.contains(&key) {
                    order.pins.retain(|k| k != &key);
                } else {
                    order.pins.push(key);
                }
                order.rev += 1;
            }
            "trimToggle" if tool < enabled.len() => {
                session.stop("工具状态已改变");
                enabled[tool] = !enabled[tool];
                order.rev += 1;
            }
            "trimCancel" if id == current => session.stop("已取消"),
            "trimCopy" if id == current => session.clip.user_copy("B"),
            "panelBlur" => focus += 1,
            "trimConfirm" if id == current && same && base.is_none() => session.confirm(focus, now),
            "trimPaste" if id == current && same && base.is_none() && session.ready() => {
                session.finish();
                paste = true;
                session.status = "正在核对目标".into();
            }
            _ => {}
        }
        session.check(focus, now);
        for (ticket, reply) in rx.try_iter() {
            session.receive(ticket, reply, focus, Instant::now());
        }
        let mask: String = cards::IDS
            .iter()
            .enumerate()
            .map(
                |(i, key)| match (enabled[i], order.pins.iter().any(|k| k == key)) {
                    (true, false) => '1',
                    (true, true) => '3',
                    (false, true) => '2',
                    _ => '0',
                },
            )
            .collect();
        if matches!(op, "trimToggle" | "trimPin") && tool < 3 {
            if db.execute(
                "UPDATE tools SET mask=?,rev=? WHERE id=1 AND rev=?",
                rusqlite::params![mask, order.rev, order.rev - 1],
            )? != 1
            {
                return Err("configuration conflict".into());
            }
        }
        if session.ready() && !frozen.as_ref().is_some_and(|r| r.unchanged(&db)) {
            session.stop("原文已变化或不可读，请重新选择");
        }
        let output: String = db.query_row(
            "SELECT json_object('text',?1,'base',?2,'undo',?3,'paste',?4)",
            rusqlite::params![
                session.result.as_ref().map_or("", |r| r.text.as_str()),
                base,
                undo.len(),
                paste
            ],
            |r| r.get(0),
        )?;
        let line = format!(
            "{current}\t{mask}\t{}\t{}\t{}\t{}\t{saves}\t内存 ⟦{}⟧ 交付 {} 丢弃 {} PID {}",
            order.rev,
            session.ready(),
            output,
            session.status,
            session.clip.text.replace('\n', "↵"),
            session.writes,
            session.ignored,
            session.result.as_ref().map_or(0, |r| r.pid)
        );
        if line != last {
            last = line;
            if writeln!(io::stdout(), "{last}").is_err() {
                break;
            }
        }
    }
    session.stop("关闭");
    for worker in workers {
        let _ = worker.join();
    }
    Ok(())
}

// Exercise the shipping package bodies on this host. "macos" selects the
// script context only; native worker and UI acceptance still require a Mac.
#[test]
fn shared_actions() {
    use cs_contract::{
        json::{parse, Json, ParseOptions},
        package::{import_text, StructuralOnly},
        settings,
    };
    use cs_engine::{quickjs::QuickJs, Limits, Runner, Step};
    let cases = parse(
        include_str!("../../../../labs/content-scripts/examples/text/shared-actions.json"),
        &ParseOptions::WIRE,
    )
    .unwrap();
    let exe = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("cs-executor.exe");
    for case in cases.as_arr().unwrap() {
        let fields = case.as_arr().unwrap();
        let [action, input, expected] = std::array::from_fn(|i| fields[i].as_str().unwrap());
        let (tool, package, options) = match action {
            "trim" => (0, include_str!("../../../src/text_scripts/text.vps"), Json::obj([("action", Json::str("trim"))])),
            "dedupe" => (1, include_str!("../../../../labs/content-scripts/examples/text/packages/example.dedupe.vps"), Json::obj([])),
            "blank.collapse" | "blank.delete" => (2, include_str!("../../../../labs/content-scripts/examples/text/packages/example.blanklines.vps"),
                Json::obj([("mode", Json::str(if action == "blank.delete" { "删除全部空行" } else { "合并连续空行" }))])),
            _ => panic!("unknown action"),
        };
        if action != "blank.delete" {
            assert_eq!(
                host::frozen(&exe, input, tool, true).unwrap().text,
                expected,
                "{action}"
            );
        }
        let pkg = import_text(package, &StructuralOnly).unwrap();
        let fields = pkg.manifest.get("settings").unwrap().as_arr().unwrap();
        let settings = settings::resolve(fields, &options).unwrap();
        let value = Json::obj([("type", Json::str("text")), ("text", Json::str(input))]);
        let mut runner = Runner::new(QuickJs::new(Limits::default()), 1000);
        let steps = runner.start(&pkg.body, &value, &settings, "macos", &[]);
        let [Step::Result(v)] = steps.as_slice() else {
            panic!("{action}")
        };
        assert_eq!(cs_core::k4::text(v).as_deref(), Some(expected), "{action}");
    }
}
