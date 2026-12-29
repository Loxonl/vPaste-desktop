use scraper::{ElementRef, Html, Selector};

pub(super) fn non_body(name: &str) -> bool {
    matches!(
        name,
        "head" | "style" | "script" | "title" | "template" | "noscript"
    )
}

fn is_cell_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "pre"
    )
}

fn contains_ascii_case_insensitive(haystack: &str, needle: &str) -> bool {
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

fn extract_cell_text(cell: ElementRef<'_>) -> String {
    let mut value = String::new();
    let mut pending_space = false;
    let mut pending_break = false;
    let mut has_line_content = false;
    let mut stack = vec![(cell.children(), "")];

    while let Some((children, tag)) = stack.last_mut() {
        let Some(node) = children.next() else {
            if is_cell_block(tag) && has_line_content {
                pending_break = true;
                pending_space = false;
                has_line_content = false;
            }
            stack.pop();
            continue;
        };
        if let Some(element) = node.value().as_element() {
            let name = element.name();
            if non_body(name) {
                continue;
            }
            if name == "br" {
                // 显式 <br> 产生真实单元格换行。
                value.push_str("\r\n");
                pending_space = false;
                pending_break = false;
                has_line_content = false;
                continue;
            }
            if is_cell_block(name) && has_line_content {
                pending_break = true;
                pending_space = false;
                has_line_content = false;
            }
            stack.push((node.children(), name));
        } else if let Some(text) = node.value().as_text() {
            for ch in text.chars() {
                // 折叠 HTML 常规 ASCII 空白并剔除行首尾源码缩进换行，保留显式 &nbsp; (\u{00A0})。
                if matches!(ch, ' ' | '\t' | '\r' | '\n' | '\x0C') {
                    if has_line_content {
                        pending_space = true;
                    }
                } else {
                    if pending_break {
                        value.push_str("\r\n");
                        pending_break = false;
                        pending_space = false;
                    } else if pending_space {
                        value.push(' ');
                        pending_space = false;
                    }
                    value.push(ch);
                    has_line_content = true;
                }
            }
        }
    }
    value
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

fn extract_single_table_text(document: &Html, selector: &Selector) -> Option<String> {
    let mut tables = document.select(selector);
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
    let mut seen_row = false;
    for (row, tr) in table.select(&Selector::parse("tr").ok()?).enumerate() {
        seen_row = true;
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
            let value = extract_cell_text(cell);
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
    (seen_row && !output.is_empty()).then_some(output)
}

// Only reconstruct a single Excel table when the source supplied no usable TSV.
// Leave arbitrary HTML and nested tables to the platform's existing extractor.
pub(super) fn table_text(fragment: &str) -> Option<String> {
    let selector = Selector::parse("table").ok()?;
    let document = Html::parse_document(fragment);
    if document.select(&selector).next().is_some() {
        // 真实 HTML DOM 已含 <table> 元素，直接按单表规则提取。
        return extract_single_table_text(&document, &selector);
    }
    // 真实 DOM 无 <table> 时（含注释中出现 <!-- <table> --> 的场景），仅存在行列候选标签才包装重试。
    let has_row_or_cell = contains_ascii_case_insensitive(fragment, "<tr")
        || contains_ascii_case_insensitive(fragment, "<td")
        || contains_ascii_case_insensitive(fragment, "<th");
    if !has_row_or_cell {
        return None;
    }
    let wrapped = Html::parse_document(&format!("<table>{fragment}</table>"));
    extract_single_table_text(&wrapped, &selector)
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
        Some("\t02")
    );
    assert_eq!(
        table_text("<table><tr><td>0<a>02</a></td><td>a&quot;b</td></tr></table>").as_deref(),
        Some("002\t\"a\"\"b\"")
    );
    assert!(table_text("<p>before</p><table><tr><td>01</td></tr></table>").is_none());
    assert!(table_text("<table><tr><td colspan='987654321'>A</td></tr></table>").is_none());
}

#[cfg(test)]
#[test]
fn excel_table_collapses_html_source_whitespace_and_separates_cell_blocks() {
    // 源码缩进换行不应误加 CSV 双引号。
    assert_eq!(
        table_text("<table><tr><td>\r\n  001\r\n</td><td>\n\thello   world\n</td></tr></table>")
            .as_deref(),
        Some("001\thello world")
    );
    // 显式 &nbsp; 与 <br> 必须保留。
    assert_eq!(
        table_text("<table><tr><td>&nbsp;</td><td>L1<br>L2</td></tr></table>").as_deref(),
        Some("\u{00A0}\t\"L1\r\nL2\"")
    );
    // 单格内相邻块级元素 <p> / <div> / <li> 用 \r\n 分隔并正确双引号转义。
    assert_eq!(
        table_text(
            "<table><tr><td><p>001</p><p>002</p></td><td><div>A</div><div>B</div></td><td><ul><li>X</li><li>Y</li></ul></td></tr></table>"
        )
        .as_deref(),
        Some("\"001\r\n002\"\t\"A\r\nB\"\t\"X\r\nY\"")
    );
    // 行内拆字仍无缝输出 002。
    assert_eq!(
        table_text("<table><tr><td>0<a>02</a></td></tr></table>").as_deref(),
        Some("002")
    );
    // 无 <table> 外壳的 <tr><td> 片段自动包装解析。
    assert_eq!(
        table_text("<tr><td>A</td><td>B</td></tr>").as_deref(),
        Some("A\tB")
    );
}

#[cfg(test)]
#[test]
fn excel_table_ignores_table_tag_inside_html_comment_and_rejects_commented_rows() {
    // 注释中的 <!-- <table> --> 不应阻止外层包裹解析真实 <tr><td> 片段。
    assert_eq!(
        table_text("<!-- <table> --><tr><td>A</td><td>B</td></tr>").as_deref(),
        Some("A\tB")
    );
    // 表外夹带正文时即使无 <table> 外壳也必须拒绝。
    assert!(table_text("<p>outside</p><tr><td>A</td></tr>").is_none());
    // 仅注释里含 <tr><td> 时不可伪造空表。
    assert!(table_text("<!-- <tr><td>fake</td></tr> -->").is_none());
}
