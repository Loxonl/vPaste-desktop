//! P33 (研究 02): pins, aliases and the manual order, keyed by stable identity (a script by
//! its install identity, a preset by "preset:<id>"). The whole order has one revision; a write
//! names the revision it was made on and is refused when another window saved first, so the
//! newer order is read again instead of being overwritten (P33-04). Nothing here decides
//! whether a row may run (P33-02): the selector and the start checks do.
use crate::{Error, Personal};
use rusqlite::params;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct OrderData { pub rev: i64, pub order: Vec<String>, pub pins: Vec<String>, pub aliases: Vec<(String, String)> }

#[derive(Debug, PartialEq, Eq)]
pub enum OrderError { Off, Stale(OrderData), Store(String) }
impl From<rusqlite::Error> for OrderError { fn from(e: rusqlite::Error) -> Self { OrderError::Store(e.to_string()) } }
impl From<Error> for OrderError { fn from(e: Error) -> Self { match e { Error::Store(s) => OrderError::Store(s), _ => OrderError::Off } } }

pub const ALIAS_MAX: usize = 20;

impl Personal {
    pub fn order_read(&self) -> Result<OrderData, OrderError> {
        let rev: i64 = self.conn.query_row("SELECT revision FROM pl_order WHERE id=1", [], |r| r.get(0))?;
        let mut st = self.conn.prepare("SELECT kind, ref, pinned, alias, position FROM pl_items ORDER BY position IS NULL, position, kind, ref")?;
        let rows: Vec<(String, String, i64, Option<String>, Option<i64>)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<rusqlite::Result<_>>()?;
        let key = |k: &str, r: &str| if k == "preset" { format!("preset:{r}") } else { r.to_string() };
        Ok(OrderData {
            rev,
            order: rows.iter().filter(|x| x.4.is_some()).map(|x| key(&x.0, &x.1)).collect(),
            pins: rows.iter().filter(|x| x.2 == 1).map(|x| key(&x.0, &x.1)).collect(),
            aliases: rows.iter().filter_map(|x| x.3.clone().map(|a| (key(&x.0, &x.1), a))).collect(),
        })
    }
    /// Replace the order, pins and aliases in one transaction if `expect` is still the current
    /// revision. Returns the new revision.
    pub fn order_write(&mut self, expect: i64, d: &OrderData) -> Result<i64, OrderError> {
        if !self.on.order { return Err(OrderError::Off); }
        for (_, a) in &d.aliases { if a.trim().is_empty() || a.chars().count() > ALIAS_MAX { return Err(OrderError::Store("alias".into())); } }
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let rev: i64 = tx.query_row("SELECT revision FROM pl_order WHERE id=1", [], |r| r.get(0))?;
        if rev != expect { drop(tx); return Err(OrderError::Stale(self.order_read()?)); }
        tx.execute("DELETE FROM pl_items", [])?;
        let split = |k: &str| match k.strip_prefix("preset:") { Some(id) => ("preset".to_string(), id.to_string()), None => ("script".to_string(), k.to_string()) };
        let mut keys: Vec<String> = d.order.clone();
        for k in d.pins.iter().chain(d.aliases.iter().map(|(k, _)| k)) { if !keys.contains(k) { keys.push(k.clone()); } }
        for k in keys {
            let (kind, r) = split(&k);
            let pos = d.order.iter().position(|x| *x == k).map(|p| p as i64);
            let alias = d.aliases.iter().find(|(x, _)| *x == k).map(|(_, a)| a.trim().to_string());
            tx.execute("INSERT INTO pl_items(kind, ref, pinned, alias, position) VALUES (?1,?2,?3,?4,?5)", params![kind, r, d.pins.contains(&k) as i64, alias, pos])?;
        }
        tx.execute("UPDATE pl_order SET revision=revision+1 WHERE id=1", [])?;
        tx.commit()?;
        Ok(expect + 1)
    }
    /// The rows that belong to an install that no longer exists (P43 cleans them).
    pub fn order_forget(&mut self, key: &str) -> Result<(), OrderError> {
        let (kind, r) = match key.strip_prefix("preset:") { Some(id) => ("preset", id), None => ("script", key) };
        self.conn.execute("DELETE FROM pl_items WHERE kind=?1 AND ref=?2", params![kind, r])?;
        Ok(())
    }
}
