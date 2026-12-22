use crate::host::Reply;
use cs_core::output::{explicit_commit, explicit_confirm, Clipboard, Explicit};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Ticket {
    id: u64,
    focus: u64,
    epoch: u64,
    deadline: Instant,
}

pub struct Session {
    pub clip: Clipboard,
    pub writes: u64,
    pub ignored: u64,
    pub status: String,
    pub result: Option<Reply>,
    next: u64,
    active: Option<Ticket>,
}

impl Session {
    pub fn new() -> Self {
        Self {
            clip: Clipboard::new(17, "A"),
            writes: 0,
            ignored: 0,
            status: "选择运行方式".into(),
            result: None,
            next: 0,
            active: None,
        }
    }

    pub fn start(&mut self, focus: u64, now: Instant) -> Ticket {
        self.next += 1;
        self.result = None;
        self.status = "正在处理…".into();
        let ticket = Ticket {
            id: self.next,
            focus,
            epoch: self.clip.epoch,
            deadline: now + Duration::from_secs(10),
        };
        self.active = Some(ticket);
        ticket
    }

    pub fn stop(&mut self, reason: &str) {
        if self.active.take().is_some() {
            self.result = None;
            self.status = reason.into();
        }
    }

    pub fn check(&mut self, focus: u64, now: Instant) {
        if let Some(t) = self.active {
            if now >= t.deadline {
                self.stop("已超时");
            } else if t.focus != focus || t.epoch != self.clip.epoch {
                self.active = None;
                self.status = "目标或模拟剪贴板已变化，拒绝交付".into();
            }
        }
    }

    pub fn receive(
        &mut self,
        ticket: Ticket,
        reply: Result<Reply, String>,
        focus: u64,
        now: Instant,
    ) {
        self.check(focus, now);
        if self.active != Some(ticket) || self.result.is_some() {
            self.ignored += 1;
            return;
        }
        match reply {
            Ok(r) => {
                self.result = Some(r);
                self.status = "结果已就绪，等待确认".into();
            }
            Err(e) => {
                eprintln!("tool error {e}");
                self.stop("运行失败，请检查本地执行器后重试");
            }
        }
    }

    pub fn finish(&mut self) {
        self.active = None;
    }
    pub fn ready(&self) -> bool {
        self.active.is_some() && self.result.is_some()
    }

    pub fn confirm(&mut self, focus: u64, now: Instant) {
        self.check(focus, now);
        if !self.ready() {
            return;
        }
        let t = self.active.take().unwrap();
        let intent = explicit_confirm(&self.result.as_ref().unwrap().text, t.id, &self.clip);
        if matches!(
            explicit_commit(&intent, &mut self.clip),
            Explicit::Written { .. }
        ) {
            self.writes += 1;
            self.status = "已确认 · 结果已写入模拟内存".into();
        } else {
            self.status = "无法确认，未重试".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reply() -> Result<Reply, String> {
        Ok(Reply {
            text: "a  b".into(),
            pid: 42,
            records: 1,
        })
    }
    #[test]
    fn once_and_superseded() {
        let mut s = Session::new();
        let now = Instant::now();
        let old = s.start(1, now);
        let t = s.start(1, now);
        s.receive(old, reply(), 1, now);
        assert!(!s.ready());
        s.receive(t, reply(), 1, now);
        s.confirm(1, now);
        s.confirm(1, now);
        assert_eq!((s.writes, s.ignored, s.clip.text.as_str()), (1, 1, "a  b"));
    }
    #[test]
    fn cancellation_revocation_timeout_and_conflicts() {
        for scenario in 0..5 {
            let mut s = Session::new();
            let now = Instant::now();
            let t = s.start(1, now);
            let mut focus = 1;
            let mut at = now;
            match scenario {
                0 => s.stop("cancel"),
                1 => s.stop("revoke"),
                2 => at = t.deadline,
                3 => focus += 1,
                _ => s.clip.user_copy("B"),
            }
            s.receive(t, reply(), focus, at);
            s.confirm(focus, at);
            assert_eq!((s.writes, s.ignored), (0, 1));
            assert_eq!(s.clip.text, if scenario == 4 { "B" } else { "A" });
        }
    }
}
