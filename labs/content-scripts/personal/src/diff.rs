//! P36 (研究 A05): changes between two texts the same task legitimately holds (the input and
//! the result), computed by the host and shown by the result window, the personal samples
//! and the version pages.
//!
//! Lines keep their own line ends and are compared byte for byte, so a CRLF/LF change is a
//! change; nothing is normalised for display. Short modified lines get a character view.
//! A budget (lines, edit distance, time, cancel flag) turns a too-costly comparison into a
//! summary that says so: it never claims "same" and never offers its truncated text as a copy.
use cs_contract::json::Json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub struct Budget { pub max_lines: usize, pub max_edits: usize, pub char_line_max: usize, pub char_edits: usize, pub time: Duration }
impl Default for Budget {
    fn default() -> Self { Budget { max_lines: 50_000, max_edits: 4_000, char_line_max: 400, char_edits: 200, time: Duration::from_millis(200) } }
}

/// One line with its own end ("\n", "\r\n", "\r" or "" for an unterminated last line).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line<'a> { pub body: &'a str, pub eol: &'a str }

pub fn lines(t: &str) -> Vec<Line<'_>> {
    let b = t.as_bytes();
    let (mut out, mut at, mut i) = (Vec::new(), 0, 0);
    while i < b.len() {
        match b[i] {
            b'\n' => { out.push(Line { body: &t[at..i], eol: &t[i..i + 1] }); i += 1; at = i; }
            b'\r' => { let e = if b.get(i + 1) == Some(&b'\n') { 2 } else { 1 }; out.push(Line { body: &t[at..i], eol: &t[i..i + e] }); i += e; at = i; }
            _ => i += 1,
        }
    }
    if at < b.len() { out.push(Line { body: &t[at..], eol: "" }); }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seg { Same(String), Del(String), Add(String) }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// `n` equal lines starting at a-index `a` and b-index `b` (0-based).
    Same { a: usize, b: usize, n: usize },
    Del { a: usize },
    Add { b: usize },
    /// A changed line, with a character view when it is short enough.
    Mod { a: usize, b: usize, chars: Option<Vec<Seg>> },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats { pub same: usize, pub added: usize, pub removed: usize, pub changed: usize }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Diff {
    Same { lines: usize },
    Changes { ops: Vec<Op>, stats: Stats },
    /// Over budget: what is known for certain, and why there is no full view.
    Summary { why: &'static str, a_lines: usize, b_lines: usize, same_head: usize, same_tail: usize },
    Cancelled,
}

struct Clock<'c> { start: Instant, limit: Duration, cancel: &'c AtomicBool, n: usize }
impl Clock<'_> {
    fn ok(&mut self) -> Result<(), &'static str> {
        self.n += 1;
        if self.n % 256 == 0 {
            if self.cancel.load(Ordering::Relaxed) { return Err("cancelled"); }
            if self.start.elapsed() > self.limit { return Err("time"); }
        }
        Ok(())
    }
}

pub fn diff(a: &str, b: &str, budget: Budget, cancel: &AtomicBool) -> Diff {
    if a == b { return Diff::Same { lines: lines(a).len() }; }
    let (la, lb) = (lines(a), lines(b));
    let head = la.iter().zip(&lb).take_while(|(x, y)| x == y).count();
    let tail = la[head..].iter().rev().zip(lb[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let summary = |why| Diff::Summary { why, a_lines: la.len(), b_lines: lb.len(), same_head: head, same_tail: tail };
    if la.len() + lb.len() > budget.max_lines { return summary("lines"); }
    let mut clock = Clock { start: Instant::now(), limit: budget.time, cancel, n: 0 };
    // Intern the middle lines, then Myers on ids.
    let mut ids: HashMap<(&str, &str), u32> = HashMap::new();
    let mut ma: Vec<u32> = Vec::new();
    for l in &la[head..la.len() - tail] { let n = ids.len() as u32; ma.push(*ids.entry((l.body, l.eol)).or_insert(n)); }
    let mut mb: Vec<u32> = Vec::new();
    for l in &lb[head..lb.len() - tail] { let n = ids.len() as u32; mb.push(*ids.entry((l.body, l.eol)).or_insert(n)); }
    let script = match myers(&ma, &mb, budget.max_edits, &mut clock) {
        Ok(Some(s)) => s,
        Ok(None) => return summary("edits"),
        Err("cancelled") => return Diff::Cancelled,
        Err(_) => return summary("time"),
    };
    // Build ops: equal head, middle (runs of deletes then adds are paired as changes), equal tail.
    let mut ops = Vec::new();
    let mut stats = Stats { same: head + tail, ..Stats::default() };
    if head > 0 { ops.push(Op::Same { a: 0, b: 0, n: head }); }
    let (mut i, mut k) = (0usize, 0usize);
    let mut dels: Vec<usize> = Vec::new();
    let mut adds: Vec<usize> = Vec::new();
    let flush = |dels: &mut Vec<usize>, adds: &mut Vec<usize>, ops: &mut Vec<Op>, stats: &mut Stats, clock: &mut Clock| -> Result<(), &'static str> {
        // Pair removed and added lines that are alike (monotonic, best total likeness); the
        // rest stay plain removals and additions, each side in its own order.
        let xs: Vec<&Line> = dels.iter().map(|&d| &la[head + d]).collect();
        let ys: Vec<&Line> = adds.iter().map(|&d| &lb[head + d]).collect();
        let pairs = pair(&xs, &ys, clock)?;
        let (mut i, mut j) = (0, 0);
        let emit_mod = |pi: usize, pj: usize, ops: &mut Vec<Op>, stats: &mut Stats, clock: &mut Clock| -> Result<(), &'static str> {
            let (x, y) = (xs[pi], ys[pj]);
            let chars = if x.body.chars().count() <= budget.char_line_max && y.body.chars().count() <= budget.char_line_max { char_view(x, y, budget.char_edits, clock)? } else { None };
            ops.push(Op::Mod { a: head + dels[pi], b: head + adds[pj], chars });
            stats.changed += 1;
            Ok(())
        };
        for (pi, pj) in pairs {
            while i < pi { ops.push(Op::Del { a: head + dels[i] }); stats.removed += 1; i += 1; }
            while j < pj { ops.push(Op::Add { b: head + adds[j] }); stats.added += 1; j += 1; }
            emit_mod(pi, pj, ops, stats, clock)?;
            i += 1; j += 1;
        }
        while i < dels.len() { ops.push(Op::Del { a: head + dels[i] }); stats.removed += 1; i += 1; }
        while j < adds.len() { ops.push(Op::Add { b: head + adds[j] }); stats.added += 1; j += 1; }
        dels.clear(); adds.clear();
        Ok(())
    };
    for e in script {
        if let Err(w) = clock.ok() { return if w == "cancelled" { Diff::Cancelled } else { summary("time") }; }
        match e {
            Edit::Keep => {
                if let Err(w) = flush(&mut dels, &mut adds, &mut ops, &mut stats, &mut clock) { return if w == "cancelled" { Diff::Cancelled } else { summary("time") }; }
                match ops.last_mut() { Some(Op::Same { a, n, .. }) if *a + *n == head + i => *n += 1, _ => ops.push(Op::Same { a: head + i, b: head + k, n: 1 }) }
                stats.same += 1; i += 1; k += 1;
            }
            Edit::Del => { dels.push(i); i += 1; }
            Edit::Add => { adds.push(k); k += 1; }
        }
    }
    if let Err(w) = flush(&mut dels, &mut adds, &mut ops, &mut stats, &mut clock) { return if w == "cancelled" { Diff::Cancelled } else { summary("time") }; }
    if tail > 0 {
        let (a0, b0) = (la.len() - tail, lb.len() - tail);
        match ops.last_mut() { Some(Op::Same { a, n, .. }) if *a + *n == a0 => *n += tail, _ => ops.push(Op::Same { a: a0, b: b0, n: tail }) }
    }
    Diff::Changes { ops, stats }
}

/// How alike two lines are, 0..=1: shared characters (ignoring spaces) over their lengths.
/// Two lines that differ only in their line end are fully alike.
fn alike(x: &Line, y: &Line) -> f64 {
    if x.body == y.body { return 1.0; }
    let cx: Vec<char> = x.body.chars().filter(|c| !c.is_whitespace()).collect();
    let cy: Vec<char> = y.body.chars().filter(|c| !c.is_whitespace()).collect();
    if cx.is_empty() || cy.is_empty() { return if cx.is_empty() && cy.is_empty() { 1.0 } else { 0.0 }; }
    let mut m: HashMap<char, isize> = HashMap::new();
    for c in &cx { *m.entry(*c).or_default() += 1; }
    let mut common = 0;
    for c in &cy { if let Some(n) = m.get_mut(c) { if *n > 0 { *n -= 1; common += 1; } } }
    2.0 * common as f64 / (cx.len() + cy.len()) as f64
}
const PAIR_MIN: f64 = 0.4;
const PAIR_BLOCK: usize = 64;

/// Monotonic pairing with the best total likeness (only pairs at least PAIR_MIN alike).
/// Large blocks fall back to pairing by position.
fn pair(xs: &[&Line], ys: &[&Line], clock: &mut Clock) -> Result<Vec<(usize, usize)>, &'static str> {
    let (n, m) = (xs.len(), ys.len());
    if n == 0 || m == 0 { return Ok(vec![]); }
    if n > PAIR_BLOCK || m > PAIR_BLOCK { return Ok((0..n.min(m)).map(|i| (i, i)).collect()); }
    let mut best = vec![vec![0.0f64; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            clock.ok()?;
            let s = alike(xs[i], ys[j]);
            let take = if s >= PAIR_MIN { s + best[i + 1][j + 1] } else { f64::MIN };
            best[i][j] = take.max(best[i + 1][j]).max(best[i][j + 1]);
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < n && j < m {
        let s = alike(xs[i], ys[j]);
        if s >= PAIR_MIN && (s + best[i + 1][j + 1] - best[i][j]).abs() < 1e-9 { out.push((i, j)); i += 1; j += 1; }
        else if (best[i + 1][j] - best[i][j]).abs() < 1e-9 { i += 1 } else { j += 1 }
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edit { Keep, Del, Add }

/// Myers' O(ND) shortest edit script, giving up past `max_d` edits.
fn myers<T: PartialEq>(a: &[T], b: &[T], max_d: usize, clock: &mut Clock) -> Result<Option<Vec<Edit>>, &'static str> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = ((n + m) as usize).min(max_d) as isize;
    let off = max + 1;
    let mut v = vec![0isize; (2 * max + 3) as usize];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    for d in 0..=max {
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            clock.ok()?;
            let down = k == -d || (k != d && v[(k - 1 + off) as usize] < v[(k + 1 + off) as usize]);
            let mut x = if down { v[(k + 1 + off) as usize] } else { v[(k - 1 + off) as usize] + 1 };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] { x += 1; y += 1; }
            v[(k + off) as usize] = x;
            if x >= n && y >= m {
                // Walk back.
                let mut out = Vec::new();
                let (mut x, mut y) = (n, m);
                for dd in (1..=d).rev() {
                    let vv = &trace[dd as usize];
                    let k = x - y;
                    let down = k == -dd || (k != dd && vv[(k - 1 + off) as usize] < vv[(k + 1 + off) as usize]);
                    let pk = if down { k + 1 } else { k - 1 };
                    let px = vv[(pk + off) as usize];
                    let py = px - pk;
                    while x > px && y > py { out.push(Edit::Keep); x -= 1; y -= 1; }
                    out.push(if down { Edit::Add } else { Edit::Del });
                    x = px; y = py;
                }
                while x > 0 && y > 0 { out.push(Edit::Keep); x -= 1; y -= 1; }
                out.reverse();
                return Ok(Some(out));
            }
            k += 2;
        }
    }
    Ok(None)
}

fn char_view(x: &Line, y: &Line, max_d: usize, clock: &mut Clock) -> Result<Option<Vec<Seg>>, &'static str> {
    let (a, b): (Vec<char>, Vec<char>) = (format!("{}{}", x.body, x.eol).chars().collect(), format!("{}{}", y.body, y.eol).chars().collect());
    let Some(s) = myers(&a, &b, max_d, clock)? else { return Ok(None) };
    let (mut i, mut k, mut out): (usize, usize, Vec<Seg>) = (0, 0, Vec::new());
    for e in s {
        let (kind, c) = match e { Edit::Keep => { i += 1; k += 1; (0, a[i - 1]) } Edit::Del => { i += 1; (1, a[i - 1]) } Edit::Add => { k += 1; (2, b[k - 1]) } };
        match (out.last_mut(), kind) {
            (Some(Seg::Same(t)), 0) | (Some(Seg::Del(t)), 1) | (Some(Seg::Add(t)), 2) => t.push(c),
            _ => out.push(match kind { 0 => Seg::Same(c.to_string()), 1 => Seg::Del(c.to_string()), _ => Seg::Add(c.to_string()) }),
        }
    }
    Ok(Some(out))
}

/// What the view shows: lines with their numbers, collapsed runs of equal lines (keeping
/// `context` on each side), and the line ends named. Text is exact; display marks are added by
/// the view, not here.
pub fn to_json(a: &str, b: &str, d: &Diff, context: usize) -> Json {
    let (la, lb) = (lines(a), lines(b));
    let eol = |e: &str| Json::str(match e { "\n" => "LF", "\r\n" => "CRLF", "\r" => "CR", _ => "无" });
    let line = |k: &'static str, a: Option<usize>, b: Option<usize>| {
        let mut kv = vec![("k", Json::str(k))];
        if let Some(i) = a { kv.extend([("a", Json::Int(i as i64 + 1)), ("at", Json::str(la[i].body)), ("ae", eol(la[i].eol))]); }
        if let Some(i) = b { kv.extend([("b", Json::Int(i as i64 + 1)), ("bt", Json::str(lb[i].body)), ("be", eol(lb[i].eol))]); }
        kv
    };
    match d {
        Diff::Same { lines } => Json::obj(vec![("state", Json::str("same")), ("lines", Json::Int(*lines as i64))]),
        Diff::Cancelled => Json::obj(vec![("state", Json::str("cancelled"))]),
        Diff::Summary { why, a_lines, b_lines, same_head, same_tail } => Json::obj(vec![("state", Json::str("summary")), ("why", Json::str(*why)),
            ("aLines", Json::Int(*a_lines as i64)), ("bLines", Json::Int(*b_lines as i64)), ("sameHead", Json::Int(*same_head as i64)), ("sameTail", Json::Int(*same_tail as i64))]),
        Diff::Changes { ops, stats } => {
            let mut rows = Vec::new();
            let last = ops.len().saturating_sub(1);
            for (oi, op) in ops.iter().enumerate() {
                match op {
                    Op::Same { a, b, n } => {
                        let keep_head = if oi == 0 { 0 } else { context.min(*n) };
                        let keep_tail = if oi == last { 0 } else { context.min(n - keep_head) };
                        for j in 0..keep_head { rows.push(Json::obj(line("same", Some(a + j), Some(b + j)))); }
                        if n - keep_head - keep_tail > 0 { rows.push(Json::obj(vec![("k", Json::str("skip")), ("n", Json::Int((n - keep_head - keep_tail) as i64))])); }
                        for j in n - keep_tail..*n { rows.push(Json::obj(line("same", Some(a + j), Some(b + j)))); }
                    }
                    Op::Del { a } => rows.push(Json::obj(line("del", Some(*a), None))),
                    Op::Add { b } => rows.push(Json::obj(line("add", None, Some(*b)))),
                    Op::Mod { a, b, chars } => {
                        let mut kv = line("mod", Some(*a), Some(*b));
                        if la[*a].body == lb[*b].body { kv.push(("note", Json::str("只差换行符"))); }
                        if let Some(cs) = chars {
                            kv.push(("chars", Json::Arr(cs.iter().map(|s| match s {
                                Seg::Same(t) => Json::Arr(vec![Json::str("="), Json::str(t)]), Seg::Del(t) => Json::Arr(vec![Json::str("-"), Json::str(t)]), Seg::Add(t) => Json::Arr(vec![Json::str("+"), Json::str(t)]),
                            }).collect())));
                        }
                        rows.push(Json::obj(kv));
                    }
                }
            }
            Json::obj(vec![("state", Json::str("changes")),
                ("stats", Json::obj(vec![("same", Json::Int(stats.same as i64)), ("added", Json::Int(stats.added as i64)), ("removed", Json::Int(stats.removed as i64)), ("changed", Json::Int(stats.changed as i64))])),
                ("rows", Json::Arr(rows))])
        }
    }
}

/// Rebuild both sides from the ops (tests: nothing is lost or normalised).
pub fn sides(a: &str, b: &str, ops: &[Op]) -> (String, String) {
    let (la, lb) = (lines(a), lines(b));
    let (mut x, mut y) = (String::new(), String::new());
    let w = |s: &mut String, l: &Line| { s.push_str(l.body); s.push_str(l.eol); };
    for op in ops {
        match op {
            Op::Same { a, b, n } => for j in 0..*n { w(&mut x, &la[a + j]); w(&mut y, &lb[b + j]); },
            Op::Del { a } => w(&mut x, &la[*a]),
            Op::Add { b } => w(&mut y, &lb[*b]),
            Op::Mod { a, b, chars } => {
                w(&mut x, &la[*a]); w(&mut y, &lb[*b]);
                if let Some(cs) = chars {
                    let (cx, cy): (String, String) = (cs.iter().filter_map(|s| match s { Seg::Same(t) | Seg::Del(t) => Some(t.as_str()), _ => None }).collect(),
                        cs.iter().filter_map(|s| match s { Seg::Same(t) | Seg::Add(t) => Some(t.as_str()), _ => None }).collect());
                    assert_eq!((cx.as_str(), cy.as_str()), (format!("{}{}", la[*a].body, la[*a].eol).as_str(), format!("{}{}", lb[*b].body, lb[*b].eol).as_str()));
                }
            }
        }
    }
    (x, y)
}
