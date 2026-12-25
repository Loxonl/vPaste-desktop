use scraper::{ElementRef, Html, Selector};

pub(super) fn non_body(name: &str) -> bool {
    matches!(
        name,
        "head" | "style" | "script" | "title" | "template" | "noscript"
    )
}

pub(super) fn body_text(root: ElementRef<'_>) -> impl Iterator<Item = &str> {
    root.descendants().filter_map(|node| {
        let text = node.value().as_text()?;
        (!node
            .ancestors()
            .filter_map(ElementRef::wrap)
            .any(|e| non_body(e.value().name())))
        .then_some(text.as_ref())
    })
}

// Only reconstruct a single Excel table when the source supplied no usable TSV.
// Leave arbitrary HTML and nested tables to the platform's existing extractor.
pub(super) fn table_text(fragment: &str) -> Option<String> {
    let document = Html::parse_document(fragment);
    let selector = Selector::parse("table").ok()?;
    let mut tables = document.select(&selector);
    let table = tables.next()?;
    if tables.next().is_some()
        || !body_text(document.root_element())
            .filter(|s| !s.trim().is_empty())
            .eq(body_text(table).filter(|s| !s.trim().is_empty()))
    {
        return None;
    }
    let mut output = String::new();
    let mut occupied_until = Vec::new();
    for (row, tr) in table.select(&Selector::parse("tr").ok()?).enumerate() {
        if row > 0 {
            output.push_str("\r\n");
        }
        let mut column = 0;
        for cell in tr
            .child_elements()
            .filter(|e| matches!(e.value().name(), "td" | "th"))
        {
            while occupied_until.get(column).is_some_and(|end| *end > row) {
                if column > 0 {
                    output.push('\t');
                }
                column += 1;
            }
            let span = |name| {
                cell.attr(name)
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .max(1)
            };
            let end = column.checked_add(span("colspan"))?;
            if end > 16_384 {
                return None;
            }
            occupied_until.resize(occupied_until.len().max(end), 0);
            occupied_until[column..end].fill(row.saturating_add(span("rowspan")));
            if column > 0 {
                output.push('\t');
            }
            let mut value = String::new();
            for node in cell.descendants() {
                if node
                    .ancestors()
                    .filter_map(ElementRef::wrap)
                    .any(|e| non_body(e.value().name()))
                {
                    continue;
                }
                if let Some(text) = node.value().as_text() {
                    value.push_str(text);
                } else if ElementRef::wrap(node).is_some_and(|e| e.value().name() == "br") {
                    value.push_str("\r\n");
                }
            }
            if value.contains(['\r', '\n', '\t', '"']) {
                output.push('"');
                output.push_str(&value.replace('"', "\"\""));
                output.push('"');
            } else {
                output.push_str(&value);
            }
            output.extend(std::iter::repeat_n('\t', end - column - 1));
            column = end;
        }
        while occupied_until.get(column).is_some_and(|end| *end > row) {
            if column > 0 {
                output.push('\t');
            }
            column += 1;
        }
        if output.len() > crate::clipboard_budget::TEXT_CAPTURE_BYTES {
            return Some(output); // The capture budget rejects the entire record.
        }
    }
    (!output.is_empty()).then_some(output)
}

#[cfg(test)]
#[test]
fn excel_table_preserves_quotes_and_declines_ambiguous_fragments() {
    assert_eq!(table_text("<html><head><style>td{color:red}</style></head><body><table><tr><td>01</td><td>02</td></tr></table></body></html>").as_deref(),Some("01\t02"));
    assert_eq!(
        table_text(
            "<script>x</script><table><tr><td> <style>x</style></td><td>02</td></tr></table>"
        )
        .as_deref(),
        Some(" \t02")
    );
    assert_eq!(
        table_text("<table><tr><td>0<a>02</a></td><td>a&quot;b</td></tr></table>").as_deref(),
        Some("002\t\"a\"\"b\"")
    );
    assert!(table_text("<p>before</p><table><tr><td>01</td></tr></table>").is_none());
    assert!(table_text("<table><tr><td colspan='987654321'>A</td></tr></table>").is_none());
}
