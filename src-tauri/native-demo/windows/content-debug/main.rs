#![windows_subsystem = "windows"]
#[cfg(not(all(windows, debug_assertions)))]
compile_error!("This client is Windows Debug only.");

mod cards;
mod host;
mod session;

use session::Session;
use std::{
    cell::Cell,
    ptr::null_mut,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    Graphics::Gdi::{CreateFontW, DeleteObject, COLOR_BTNFACE},
    System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*},
};

thread_local! { static FOCUS: Cell<u64> = const { Cell::new(0) }; }
fn change_target() {
    FOCUS.set(FOCUS.get() + 1);
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

unsafe extern "system" fn window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_ACTIVATE if w as u16 == 0 => change_target(),
        WM_COMMAND if w >> 16 == 0 => {
            PostMessageW(hwnd, WM_APP, w, 0);
            return 0;
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, w, l)
}

fn main() {
    if std::env::args_os().skip(1).ne(["--synthetic-trim"]) {
        return;
    }
    // Disable the laboratory's optional file sinks before starting any threads.
    for name in ["CS_EXEC_LOG", "CS_BOUNDARY_DIR", "CS_EVIDENCE_DIR"] {
        std::env::remove_var(name);
    }
    // All HWNDs and GDI objects are owned by this thread. No Tauri bootstrap.
    unsafe { client() }
}

unsafe fn client() {
    let instance = GetModuleHandleW(null_mut());
    let class = wide("VPasteSyntheticTrim");
    let wc = WNDCLASSW {
        hInstance: instance,
        lpszClassName: class.as_ptr(),
        lpfnWndProc: Some(window),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: (COLOR_BTNFACE + 1) as _,
        ..Default::default()
    };
    assert_ne!(RegisterClassW(&wc), 0);
    let hwnd = CreateWindowExW(
        0,
        class.as_ptr(),
        wide("vPaste · 内容脚本 Debug").as_ptr(),
        WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        666,
        400,
        null_mut(),
        null_mut(),
        instance,
        null_mut(),
    );
    assert!(!hwnd.is_null());
    let font = CreateFontW(
        -17,
        0,
        0,
        0,
        400,
        0,
        0,
        0,
        1,
        0,
        0,
        5,
        0,
        wide("Microsoft YaHei UI").as_ptr(),
    );
    let add = |id: usize, label: &str, x, y, width, height| {
        let (kind, style) = if id < 10 {
            ("BUTTON", WS_TABSTOP)
        } else {
            ("STATIC", 0)
        };
        let h = CreateWindowExW(
            0,
            wide(kind).as_ptr(),
            wide(label).as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            x,
            y,
            width,
            height,
            hwnd,
            id as _,
            instance,
            null_mut(),
        );
        assert!(!h.is_null());
        SendMessageW(h, WM_SETFONT, font as usize, 1);
        h
    };
    add(
        10,
        "local.trim    /    QuickJS    ·    仅合成数据，交付只写内存",
        22,
        18,
        610,
        28,
    );
    add(
        11,
        &format!("模拟选区     「{}」", host::INPUT),
        22,
        54,
        610,
        28,
    );
    let result = add(12, "", 22, 89, 610, 28);
    let status = add(13, "", 22, 124, 610, 28);
    let ledger = add(14, "", 22, 159, 610, 28);
    let run = add(1, "运行", 22, 208, 140, 40);
    let temp = add(2, "临时运行", 176, 208, 140, 40);
    let slow = add(3, "延迟回调 3 秒", 330, 208, 140, 40);
    let confirm = add(4, "确认模拟交付", 484, 208, 140, 40);
    add(5, "取消", 22, 262, 140, 40);
    add(6, "撤销授权", 176, 262, 140, 40);
    add(7, "模拟复制 B", 330, 262, 140, 40);
    add(8, "模拟换窗", 484, 262, 140, 40);
    add(
        15,
        "每次运行单独授权，失焦或超过 10 秒后禁止交付。",
        22,
        317,
        610,
        28,
    );
    let mut s = Session::new();
    let mut jobs = Vec::new();
    let exe = std::env::current_exe()
        .unwrap()
        .with_file_name("cs-executor.exe");
    let render = |s: &Session, busy: bool| {
        let text = match &s.result {
            Some(r) => format!(
                "处理结果     「{}」     子进程 {} 已退出    历史 {} 条",
                r.text, r.pid, r.records
            ),
            None => "处理结果      —".into(),
        };
        SetWindowTextW(result, wide(&text).as_ptr());
        SetWindowTextW(status, wide(&s.status).as_ptr());
        SetWindowTextW(
            ledger,
            wide(&format!(
                "模拟剪贴板   「{}」     已交付 {} 次    丢弃迟到结果 {} 次",
                s.clip.text, s.writes, s.ignored
            ))
            .as_ptr(),
        );
        EnableWindow(confirm, s.ready() as i32);
        for button in [run, temp, slow] {
            EnableWindow(button, (!busy) as i32);
        }
    };
    render(&s, false);
    assert_ne!(SetTimer(hwnd, 1, 50, None), 0);
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        if msg.hwnd != hwnd || !matches!(msg.message, WM_APP | WM_TIMER) {
            if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            continue;
        }
        let before = s.status.clone();
        let now = Instant::now();
        let cmd = if msg.message == WM_APP { msg.wParam } else { 0 };
        match cmd {
            1..=3 if jobs.len() < 2 => {
                let ticket = s.start(FOCUS.get(), now);
                let path = exe.clone();
                let job = thread::spawn(move || host::execute(&path, cmd == 2));
                jobs.push((
                    ticket,
                    now + Duration::from_secs(if cmd == 3 { 3 } else { 0 }),
                    job,
                ));
            }
            4 => s.confirm(FOCUS.get(), now),
            5 => s.stop("已取消"),
            6 => s.stop("已撤权"),
            7 => s.clip.user_copy("B"),
            8 => change_target(),
            _ => {}
        }
        s.check(FOCUS.get(), now);
        let mut changed = cmd != 0;
        while let Some(i) = jobs
            .iter()
            .position(|(_, at, job)| now >= *at && job.is_finished())
        {
            let (ticket, _, job) = jobs.swap_remove(i);
            s.receive(
                ticket,
                job.join().unwrap_or_else(|_| Err("host stopped".into())),
                FOCUS.get(),
                Instant::now(),
            );
            changed = true;
        }
        if changed || before != s.status {
            render(&s, jobs.len() >= 2);
        }
    }
    s.stop("已关闭");
    for (_, _, job) in jobs {
        let _ = job.join();
    }
    DeleteObject(font);
}
