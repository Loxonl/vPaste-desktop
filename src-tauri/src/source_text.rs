//! Test helpers for the few guards that still inspect source text.
//!
//! Slicing a fixed number of bytes after a signature breaks as soon as the
//! body grows and can split a UTF-8 character. These helpers return the whole
//! braced item instead.

/// Returns the first item whose line starts with `signature`, from the
/// signature through its matching closing brace. Leading indentation is
/// allowed, so blocks such as `if ready() {` and `case WM_SIZE: {` work too.
///
/// Matching at the start of a line skips the test's own string literal.
/// Strings, character literals and comments are skipped when braces are
/// counted.
pub(crate) fn item_body<'a>(source: &'a str, signature: &str) -> &'a str {
    let start = line_start_match(source, signature)
        .unwrap_or_else(|| panic!("`{signature}` should start a line in the source"));
    let open = start
        + signature.len()
        + source[start + signature.len()..]
            .find('{')
            .unwrap_or_else(|| panic!("`{signature}` should open a braced body"));
    let end = matching_brace(source, open)
        .unwrap_or_else(|| panic!("`{signature}` should close its braced body"));
    &source[start..=end]
}

fn line_start_match(source: &str, signature: &str) -> Option<usize> {
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
        if line[indent..].starts_with(signature) {
            return Some(offset + indent);
        }
        offset += line.len();
    }
    None
}

fn matching_brace(source: &str, open: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut depth = 0usize;
    let mut index = open;
    while index < bytes.len() {
        match bytes[index] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                index = source[index..]
                    .find('\n')
                    .map_or(bytes.len(), |end| index + end);
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index = source[index + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |end| index + 2 + end + 1);
            }
            b'r' if raw_string_hashes(bytes, index).is_some() => {
                let hashes = raw_string_hashes(bytes, index)?;
                let closing = format!("\"{}", "#".repeat(hashes));
                let body = index + 2 + hashes;
                index = source[body..]
                    .find(&closing)
                    .map_or(bytes.len(), |end| body + end + closing.len() - 1);
            }
            b'"' => index = skip_quoted(bytes, index, b'"'),
            b'\'' if is_char_literal(bytes, index) => index = skip_quoted(bytes, index, b'\''),
            _ => {}
        }
        index += 1;
    }
    None
}

/// `r"`, `r#"`, `r##"` and so on, but not identifiers that end in `r`.
fn raw_string_hashes(bytes: &[u8], index: usize) -> Option<usize> {
    if index > 0 && (bytes[index - 1].is_ascii_alphanumeric() || bytes[index - 1] == b'_') {
        return None;
    }
    let hashes = bytes[index + 1..]
        .iter()
        .take_while(|byte| **byte == b'#')
        .count();
    (bytes.get(index + 1 + hashes) == Some(&b'"')).then_some(hashes)
}

/// Distinguishes `'{'` and `'\''` from Rust lifetimes such as `'a`.
fn is_char_literal(bytes: &[u8], index: usize) -> bool {
    match bytes.get(index + 1) {
        Some(b'\\') => true,
        Some(_) => bytes.get(index + 2) == Some(&b'\''),
        None => false,
    }
}

/// Returns the index of the closing quote.
fn skip_quoted(bytes: &[u8], open: usize, quote: u8) -> usize {
    let mut index = open + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 1,
            byte if byte == quote => return index,
            _ => {}
        }
        index += 1;
    }
    index
}

#[cfg(test)]
mod tests {
    use super::item_body;

    #[test]
    fn returns_the_whole_item_and_skips_braces_in_literals_and_comments() {
        let source = concat!(
            "fn other() {}\n",
            "    fn target(value: &str) -> String {\n",
            "        // } in a comment\n",
            "        /* { in a block comment */\n",
            "        let text = format!(\"{{}} {value}\");\n",
            "        let raw = r#\"} \"quoted\" {\"#;\n",
            "        let open = '{';\n",
            "        let escaped = '\\'';\n",
            "        fn lifetime<'a>(value: &'a str) -> &'a str { value }\n",
            "        if true { text } else { raw.into() }\n",
            "    }\n",
            "fn after() { panic!() }\n",
        );
        let body = item_body(source, "fn target(");
        assert!(body.starts_with("fn target(value: &str)"));
        assert!(body.ends_with("else { raw.into() }\n    }"));
        assert!(!body.contains("fn after"));
    }

    #[test]
    fn ignores_signatures_that_do_not_start_a_line() {
        let source = "let probe = item_body(source, \"fn target(\");\nfn target() { 1 }\n";
        assert_eq!(item_body(source, "fn target("), "fn target() { 1 }");
    }

    #[test]
    #[should_panic(expected = "should start a line")]
    fn reports_a_missing_signature() {
        item_body("fn other() {}", "fn target(");
    }
}
