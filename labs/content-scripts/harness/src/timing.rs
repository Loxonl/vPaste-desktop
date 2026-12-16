//! 14-experiments "可复算与漏样": the arithmetic an E06/E0 timing report must follow.
//! A quantile is the ascending `ceil(p*n)`-th value (1-based); the readable total is
//! returned + timeout + invalid + missing, each counted once; a set where every readable
//! case is missing or timed out cannot pass on a fast Enter alone. No timing is measured
//! here; this only fixes how measured samples are summarised.

/// The ascending `ceil(p_percent * n / 100)`-th value, 1-based. None for an empty set.
pub fn quantile(samples: &[u64], p_percent: u64) -> Option<u64> {
    if samples.is_empty() || p_percent == 0 || p_percent > 100 { return None; }
    let mut s = samples.to_vec();
    s.sort_unstable();
    let n = s.len() as u64;
    let k = (p_percent * n).div_ceil(100).max(1);
    Some(s[(k - 1) as usize])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readable { Returned, Timeout, Invalid, Missing }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub control_p95: u64,
    pub candidate_p95: u64,
    pub delta_ms: i64,
    pub eligible: usize,
    pub returned: usize,
    pub timeout: usize,
    pub invalid: usize,
    pub missing: usize,
}

impl Report {
    /// A missing sample must be re-evidenced first; nothing that never returned can pass.
    pub fn may_pass(&self) -> bool { self.missing == 0 && self.returned > 0 && self.eligible == self.returned + self.timeout + self.invalid + self.missing }
}

pub fn report(control_ms: &[u64], candidate_ms: &[u64], readable: &[Readable]) -> Option<Report> {
    let (c, k) = (quantile(control_ms, 95)?, quantile(candidate_ms, 95)?);
    let count = |w: Readable| readable.iter().filter(|r| **r == w).count();
    Some(Report {
        control_p95: c,
        candidate_p95: k,
        delta_ms: k as i64 - c as i64,
        eligible: readable.len(),
        returned: count(Readable::Returned),
        timeout: count(Readable::Timeout),
        invalid: count(Readable::Invalid),
        missing: count(Readable::Missing),
    })
}
