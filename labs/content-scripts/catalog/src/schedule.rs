//! Work order 51: when the device reads the catalog (L3). The first check runs as soon as
//! the user allows the catalog to go online, then every 24 hours; a check missed while
//! asleep runs once on resume; a failure retries after 1 hour; offline waits for the
//! network. The request is a fixed read of the public index with no task data.

pub const DAY: i64 = 24 * 3600;
pub const RETRY: i64 = 3600;
/// The only request the check makes: the read-only public index. No query, no body.
pub const INDEX_URL: &str = "https://catalog.invalid/vpaste/index.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event { Allow, Tick, Resume, Online, Offline, Manual, Result(bool) }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Schedule { pub allowed: bool, pub online: bool, pub due: Option<i64>, pub in_flight: bool, pub last_success: Option<i64>, pub waiting_network: bool }

impl Schedule {
    pub fn new(online: bool) -> Schedule { Schedule { online, ..Default::default() } }

    /// Feed an event; returns true when a check should start now.
    pub fn step(&mut self, now: i64, ev: Event) -> bool {
        match ev {
            Event::Allow => { self.allowed = true; self.due = Some(now); }
            Event::Offline => { self.online = false; }
            Event::Online => { self.online = true; if self.waiting_network { self.waiting_network = false; self.due = Some(now); } }
            Event::Manual => { if self.allowed && !self.in_flight && self.online { self.in_flight = true; return true; } return false; }
            Event::Result(ok) => {
                self.in_flight = false;
                if ok { self.last_success = Some(now); self.due = Some(now + DAY); }
                else if self.online { self.due = Some(now + RETRY); }
                else { self.waiting_network = true; self.due = None; }
                return false;
            }
            Event::Tick | Event::Resume => {}
        }
        if !self.allowed || self.in_flight { return false; }
        match self.due {
            Some(d) if now >= d => {
                if !self.online { self.waiting_network = true; self.due = None; return false; }
                self.in_flight = true;
                true
            }
            _ => false,
        }
    }
}

/// The transport the library uses. A test double records what was asked.
pub trait Fetch { fn get(&mut self, url: &str) -> Option<Vec<u8>>; }
