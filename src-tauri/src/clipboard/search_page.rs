use super::item::{HistoryCursor, Page};

pub(super) fn collect<T>(
    mut cursor: HistoryCursor,
    limit: usize,
    is_current: &impl Fn() -> bool,
    mut fetch: impl FnMut(HistoryCursor, usize) -> Result<Option<Page<T>>, String>,
) -> Result<Option<Page<T>>, String> {
    let mut result = Page {
        list: Vec::new(),
        consumed: 0_u128,
        has_more: false,
        next_id: cursor.id,
        next_time: cursor.time,
        next_pinned: cursor.pinned,
        next_pinned_at: cursor.pinned_at,
    };
    while result.list.len() < limit {
        if !is_current() {
            return Ok(None);
        }
        let Some(page) = fetch(cursor, limit - result.list.len())? else {
            return Ok(None);
        };
        if !is_current() {
            return Ok(None);
        }
        let next = HistoryCursor {
            pinned: page.next_pinned,
            pinned_at: if page.next_pinned {
                page.next_pinned_at
            } else {
                0
            },
            time: page.next_time,
            id: page.next_id,
        };
        result.list.extend(page.list);
        result.consumed = result.consumed.saturating_add(page.consumed);
        result.has_more = page.has_more && !next.is_start() && next != cursor;
        result.next_id = next.id;
        result.next_time = next.time;
        result.next_pinned = next.pinned;
        result.next_pinned_at = next.pinned_at;
        if !result.has_more {
            break;
        }
        cursor = next;
    }
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn cursor(id: u64, time: u64) -> HistoryCursor {
        HistoryCursor {
            pinned: false,
            pinned_at: 0,
            time,
            id,
        }
    }

    fn page(list: Vec<i32>, has_more: bool, next: HistoryCursor) -> Page<i32> {
        Page {
            list,
            consumed: 1,
            has_more,
            next_id: next.id,
            next_time: next.time,
            next_pinned: next.pinned,
            next_pinned_at: next.pinned_at,
        }
    }

    #[test]
    fn filtered_batches_fill_one_logical_page_and_preserve_the_scan_cursor() {
        let mut requests = Vec::new();
        let result = collect(
            HistoryCursor::default(),
            2,
            &|| true,
            |current, remaining| {
                requests.push((current.id, current.time, remaining));
                Ok(Some(match current.id {
                    0 => page(vec![10], true, cursor(7, 70)),
                    7 => page(vec![], true, cursor(4, 40)),
                    4 => page(vec![3], true, cursor(2, 20)),
                    _ => panic!("unexpected cursor"),
                }))
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(requests, [(0, 0, 2), (7, 70, 1), (4, 40, 1)]);
        assert_eq!(result.list, [10, 3]);
        assert_eq!((result.next_id, result.next_time), (2, 20));
        assert!(result.has_more);
    }

    #[test]
    fn filtered_batches_cross_pinned_to_unpinned_boundary() {
        let mut requests = Vec::new();
        let pin_cursor = HistoryCursor {
            pinned: true,
            pinned_at: 500,
            time: 100,
            id: 2,
        };
        let unpinned_cursor = cursor(9, 900);
        let result = collect(
            HistoryCursor::default(),
            3,
            &|| true,
            |current, remaining| {
                requests.push((current, remaining));
                Ok(Some(if current.is_start() {
                    page(vec![100], true, pin_cursor)
                } else if current == pin_cursor {
                    page(vec![99, 98], true, unpinned_cursor)
                } else {
                    panic!("unexpected cursor");
                }))
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(requests, [(HistoryCursor::default(), 3), (pin_cursor, 2)]);
        assert_eq!(result.list, [100, 99, 98]);
        assert_eq!(result.next_id, 9);
        assert_eq!(result.next_time, 900);
        assert!(!result.next_pinned);
        assert_eq!(result.next_pinned_at, 0);
        assert!(result.has_more);
    }

    #[test]
    fn stalled_and_terminal_cursors_do_not_loop() {
        for next in [cursor(9, 90), HistoryCursor::default()] {
            let mut requests = 0;
            let result = collect(cursor(9, 90), 36, &|| true, |_, _| {
                requests += 1;
                Ok(Some(page(vec![], true, next)))
            })
            .unwrap()
            .unwrap();
            assert_eq!(requests, 1);
            assert!(!result.has_more);
        }
    }

    #[test]
    fn cancellation_drops_a_batch_instead_of_returning_a_partial_stale_page() {
        let current = Cell::new(true);
        let result = collect(HistoryCursor::default(), 36, &|| current.get(), |_, _| {
            current.set(false);
            Ok(Some(page(vec![1], true, cursor(1, 10))))
        })
        .unwrap();
        assert!(result.is_none());
    }
}
