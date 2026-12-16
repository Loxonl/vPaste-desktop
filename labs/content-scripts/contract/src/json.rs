//! Strict JSON subset shared by the package format (K1/K2) and wire 1 (Q1).
//!
//! * Only safe integers (no fraction, exponent, or negative zero).
//! * Duplicate keys rejected (offset points at the opening quote of the second key).
//! * Depth counted with the root container as 1; scalars add nothing.
//! * Lone surrogates rejected. Strings are never normalised.
//! * `encode_jcs` produces RFC 8785 output for this subset.

use std::fmt;

pub const MAX_SAFE: i64 = 9_007_199_254_740_991;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    Arr(Vec<Json>),
    /// Keys in source order. Use [`Json::get`] for lookup.
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        if let Json::Str(s) = self { Some(s) } else { None }
    }
    pub fn as_int(&self) -> Option<i64> {
        if let Json::Int(i) = self { Some(*i) } else { None }
    }
    pub fn as_bool(&self) -> Option<bool> {
        if let Json::Bool(b) = self { Some(*b) } else { None }
    }
    pub fn as_arr(&self) -> Option<&[Json]> {
        if let Json::Arr(a) = self { Some(a) } else { None }
    }
    pub fn as_obj(&self) -> Option<&[(String, Json)]> {
        if let Json::Obj(o) = self { Some(o) } else { None }
    }
    pub fn str(s: impl Into<String>) -> Json { Json::Str(s.into()) }
    pub fn obj<I: IntoIterator<Item = (&'static str, Json)>>(it: I) -> Json {
        Json::Obj(it.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonErrorKind {
    Syntax,
    TrailingData,
    InvalidNumber,
    UnsafeInteger,
    NegativeZero,
    InvalidEscape,
    ControlInString,
    LoneSurrogate,
    DuplicateKey,
    ForbiddenKey,
    ForbiddenChar,
    TooDeep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsonError {
    pub kind: JsonErrorKind,
    /// Byte offset into the parsed text.
    pub offset: usize,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} at byte {}", self.kind, self.offset)
    }
}

#[derive(Clone, Debug)]
pub struct ParseOptions {
    pub max_depth: usize,
    /// Keys rejected anywhere (K1: constructor, prototype, __proto__).
    pub forbidden_keys: &'static [&'static str],
    /// Reject the K1 forbidden scalars inside decoded strings.
    pub check_forbidden_chars: bool,
}

impl ParseOptions {
    pub const WIRE: ParseOptions = ParseOptions { max_depth: 24, forbidden_keys: &[], check_forbidden_chars: false };
    pub const MANIFEST: ParseOptions = ParseOptions {
        max_depth: 12,
        forbidden_keys: &["constructor", "prototype", "__proto__"],
        check_forbidden_chars: true,
    };
}

/// K1 rule 1: U+FEFF, NUL, U+061C, U+200E–200F, U+202A–202E, U+2066–2069.
pub fn is_forbidden_scalar(c: char) -> bool {
    matches!(c as u32, 0xFEFF | 0x0000 | 0x061C | 0x200E..=0x200F | 0x202A..=0x202E | 0x2066..=0x2069)
}

pub fn parse(text: &str, opts: &ParseOptions) -> Result<Json, JsonError> {
    parse_inner(text, opts, false).map(|(v, _)| v)
}

/// Byte span of every value, keyed by JSON pointer ("" is the root, "/a/0" etc.).
/// `start` is the first byte of the value, `end` one past its last byte (for an
/// object that is just after the closing brace).
#[derive(Clone, Debug, Default)]
pub struct Spans(pub Vec<(String, usize, usize)>);

impl Spans {
    pub fn get(&self, pointer: &str) -> Option<(usize, usize)> {
        self.0.iter().find(|(p, _, _)| p == pointer).map(|(_, a, b)| (*a, *b))
    }
}

pub fn parse_with_spans(text: &str, opts: &ParseOptions) -> Result<(Json, Spans), JsonError> {
    parse_inner(text, opts, true)
}

fn parse_inner(text: &str, opts: &ParseOptions, spans: bool) -> Result<(Json, Spans), JsonError> {
    let mut p = Parser { s: text.as_bytes(), src: text, i: 0, opts, path: Vec::new(), spans: if spans { Some(Vec::new()) } else { None } };
    p.ws();
    let v = p.value(0)?;
    p.ws();
    if p.i != p.s.len() {
        return Err(p.err(JsonErrorKind::TrailingData));
    }
    Ok((v, Spans(p.spans.unwrap_or_default())))
}

struct Parser<'a> {
    s: &'a [u8],
    src: &'a str,
    i: usize,
    opts: &'a ParseOptions,
    path: Vec<String>,
    spans: Option<Vec<(String, usize, usize)>>,
}

impl<'a> Parser<'a> {
    fn err(&self, kind: JsonErrorKind) -> JsonError { JsonError { kind, offset: self.i } }
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn value(&mut self, depth: usize) -> Result<Json, JsonError> {
        let start = self.i;
        let v = self.value_inner(depth)?;
        if let Some(sp) = &mut self.spans {
            let ptr: String = self.path.iter().map(|k| format!("/{}", k.replace('~', "~0").replace('/', "~1"))).collect();
            sp.push((ptr, start, self.i));
        }
        Ok(v)
    }
    fn value_inner(&mut self, depth: usize) -> Result<Json, JsonError> {
        match self.s.get(self.i) {
            None => Err(self.err(JsonErrorKind::Syntax)),
            Some(b'{') => self.object(depth + 1),
            Some(b'[') => self.array(depth + 1),
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') => self.lit("true", Json::Bool(true)),
            Some(b'f') => self.lit("false", Json::Bool(false)),
            Some(b'n') => self.lit("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.err(JsonErrorKind::Syntax)),
        }
    }
    fn lit(&mut self, word: &str, v: Json) -> Result<Json, JsonError> {
        if self.s[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            Ok(v)
        } else {
            Err(self.err(JsonErrorKind::Syntax))
        }
    }
    fn number(&mut self) -> Result<Json, JsonError> {
        let start = self.i;
        let neg = self.s[self.i] == b'-';
        if neg { self.i += 1; }
        let digits_start = self.i;
        match self.s.get(self.i) {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.s.get(self.i), Some(b'0'..=b'9')) { self.i += 1; }
            }
            _ => return Err(JsonError { kind: JsonErrorKind::Syntax, offset: start }),
        }
        if matches!(self.s.get(self.i), Some(b'.' | b'e' | b'E')) {
            return Err(JsonError { kind: JsonErrorKind::InvalidNumber, offset: start });
        }
        if matches!(self.s.get(self.i), Some(b'0'..=b'9')) {
            // leading zero followed by digits
            return Err(JsonError { kind: JsonErrorKind::Syntax, offset: start });
        }
        let digits = &self.src[digits_start..self.i];
        if digits.len() > 16 {
            return Err(JsonError { kind: JsonErrorKind::UnsafeInteger, offset: start });
        }
        let mag: i64 = digits.parse().map_err(|_| JsonError { kind: JsonErrorKind::UnsafeInteger, offset: start })?;
        if mag > MAX_SAFE {
            return Err(JsonError { kind: JsonErrorKind::UnsafeInteger, offset: start });
        }
        if neg && mag == 0 {
            return Err(JsonError { kind: JsonErrorKind::NegativeZero, offset: start });
        }
        Ok(Json::Int(if neg { -mag } else { mag }))
    }
    fn hex4(&mut self) -> Result<u32, JsonError> {
        let h = self.s.get(self.i..self.i + 4).ok_or(self.err(JsonErrorKind::InvalidEscape))?;
        let mut v = 0u32;
        for &b in h {
            let d = (b as char).to_digit(16).ok_or(self.err(JsonErrorKind::InvalidEscape))?;
            v = v * 16 + d;
        }
        self.i += 4;
        Ok(v)
    }
    fn string(&mut self) -> Result<String, JsonError> {
        let open = self.i;
        self.i += 1;
        let mut out = String::new();
        loop {
            let at = self.i;
            let b = *self.s.get(self.i).ok_or(JsonError { kind: JsonErrorKind::Syntax, offset: open })?;
            match b {
                b'"' => { self.i += 1; return Ok(out); }
                b'\\' => {
                    self.i += 1;
                    let e = *self.s.get(self.i).ok_or(self.err(JsonErrorKind::InvalidEscape))?;
                    self.i += 1;
                    let c = match e {
                        b'"' => '"', b'\\' => '\\', b'/' => '/', b'b' => '\u{8}', b'f' => '\u{c}',
                        b'n' => '\n', b'r' => '\r', b't' => '\t',
                        b'u' => {
                            let hi = self.hex4()?;
                            if (0xD800..0xDC00).contains(&hi) {
                                if self.s.get(self.i..self.i + 2) != Some(b"\\u") {
                                    return Err(JsonError { kind: JsonErrorKind::LoneSurrogate, offset: at });
                                }
                                self.i += 2;
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return Err(JsonError { kind: JsonErrorKind::LoneSurrogate, offset: at });
                                }
                                char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)).unwrap()
                            } else if (0xDC00..0xE000).contains(&hi) {
                                return Err(JsonError { kind: JsonErrorKind::LoneSurrogate, offset: at });
                            } else {
                                char::from_u32(hi).unwrap()
                            }
                        }
                        _ => return Err(JsonError { kind: JsonErrorKind::InvalidEscape, offset: at }),
                    };
                    if self.opts.check_forbidden_chars && is_forbidden_scalar(c) {
                        return Err(JsonError { kind: JsonErrorKind::ForbiddenChar, offset: at });
                    }
                    out.push(c);
                }
                0x00..=0x1F => return Err(JsonError { kind: JsonErrorKind::ControlInString, offset: at }),
                _ => {
                    let c = self.src[self.i..].chars().next().unwrap();
                    if self.opts.check_forbidden_chars && is_forbidden_scalar(c) {
                        return Err(JsonError { kind: JsonErrorKind::ForbiddenChar, offset: at });
                    }
                    out.push(c);
                    self.i += c.len_utf8();
                }
            }
        }
    }
    fn array(&mut self, depth: usize) -> Result<Json, JsonError> {
        if depth > self.opts.max_depth { return Err(self.err(JsonErrorKind::TooDeep)); }
        self.i += 1;
        let mut items = Vec::new();
        self.ws();
        if self.s.get(self.i) == Some(&b']') { self.i += 1; return Ok(Json::Arr(items)); }
        loop {
            self.ws();
            self.path.push(items.len().to_string());
            let v = self.value(depth);
            self.path.pop();
            items.push(v?);
            self.ws();
            match self.s.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b']') => { self.i += 1; return Ok(Json::Arr(items)); }
                _ => return Err(self.err(JsonErrorKind::Syntax)),
            }
        }
    }
    fn object(&mut self, depth: usize) -> Result<Json, JsonError> {
        if depth > self.opts.max_depth { return Err(self.err(JsonErrorKind::TooDeep)); }
        self.i += 1;
        let mut members: Vec<(String, Json)> = Vec::new();
        self.ws();
        if self.s.get(self.i) == Some(&b'}') { self.i += 1; return Ok(Json::Obj(members)); }
        loop {
            self.ws();
            if self.s.get(self.i) != Some(&b'"') { return Err(self.err(JsonErrorKind::Syntax)); }
            let key_at = self.i;
            let key = self.string()?;
            if members.iter().any(|(k, _)| *k == key) {
                return Err(JsonError { kind: JsonErrorKind::DuplicateKey, offset: key_at });
            }
            if self.opts.forbidden_keys.contains(&key.as_str()) {
                return Err(JsonError { kind: JsonErrorKind::ForbiddenKey, offset: key_at });
            }
            self.ws();
            if self.s.get(self.i) != Some(&b':') { return Err(self.err(JsonErrorKind::Syntax)); }
            self.i += 1;
            self.ws();
            self.path.push(key.clone());
            let v = self.value(depth);
            self.path.pop();
            members.push((key, v?));
            self.ws();
            match self.s.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b'}') => { self.i += 1; return Ok(Json::Obj(members)); }
                _ => return Err(self.err(JsonErrorKind::Syntax)),
            }
        }
    }
}

/// RFC 8785 canonical encoding for the safe-integer subset.
pub fn encode_jcs(v: &Json) -> String {
    let mut out = String::new();
    write_jcs(v, &mut out);
    out
}

fn write_jcs(v: &Json, out: &mut String) {
    match v {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Int(i) => out.push_str(&i.to_string()),
        Json::Str(s) => write_str(s, out),
        Json::Arr(a) => {
            out.push('[');
            for (n, x) in a.iter().enumerate() {
                if n > 0 { out.push(','); }
                write_jcs(x, out);
            }
            out.push(']');
        }
        Json::Obj(m) => {
            let mut keys: Vec<&(String, Json)> = m.iter().collect();
            keys.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            out.push('{');
            for (n, (k, x)) in keys.into_iter().enumerate() {
                if n > 0 { out.push(','); }
                write_str(k, out);
                out.push(':');
                write_jcs(x, out);
            }
            out.push('}');
        }
    }
}

fn write_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// 1-based (line, column) counting Unicode scalars, Tab = 1 column, LF resets column.
pub fn line_col(text: &str, byte_offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col = 1;
    for (i, c) in text.char_indices() {
        if i >= byte_offset { break; }
        if c == '\n' { line += 1; col = 1; } else { col += 1; }
    }
    (line, col)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn w(s: &str) -> Result<Json, JsonError> { parse(s, &ParseOptions::WIRE) }

    #[test]
    fn integers() {
        assert_eq!(w("9007199254740991").unwrap(), Json::Int(MAX_SAFE));
        assert_eq!(w("-9007199254740991").unwrap(), Json::Int(-MAX_SAFE));
        assert_eq!(w("9007199254740992").unwrap_err().kind, JsonErrorKind::UnsafeInteger);
        assert_eq!(w("-0").unwrap_err().kind, JsonErrorKind::NegativeZero);
        assert_eq!(w("1.0").unwrap_err().kind, JsonErrorKind::InvalidNumber);
        assert_eq!(w("1e3").unwrap_err().kind, JsonErrorKind::InvalidNumber);
        assert_eq!(w("01").unwrap_err().kind, JsonErrorKind::Syntax);
    }

    #[test]
    fn duplicate_key_points_to_second_key() {
        let e = w(r#"{"a":1,"a":2}"#).unwrap_err();
        assert_eq!(e, JsonError { kind: JsonErrorKind::DuplicateKey, offset: 7 });
    }

    #[test]
    fn depth_counts_root_as_one() {
        let ok = "[".repeat(24) + &"]".repeat(24);
        assert!(w(&ok).is_ok());
        let bad = "[".repeat(25) + &"]".repeat(25);
        assert_eq!(w(&bad).unwrap_err().kind, JsonErrorKind::TooDeep);
        let m12 = "[".repeat(12) + &"]".repeat(12);
        assert!(parse(&m12, &ParseOptions::MANIFEST).is_ok());
        let m13 = "[".repeat(13) + &"]".repeat(13);
        assert!(parse(&m13, &ParseOptions::MANIFEST).is_err());
    }

    #[test]
    fn surrogates() {
        assert_eq!(w(r#""😀""#).unwrap(), Json::str("😀"));
        assert_eq!(w(r#""\ud83d""#).unwrap_err().kind, JsonErrorKind::LoneSurrogate);
        assert_eq!(w(r#""\ude00""#).unwrap_err().kind, JsonErrorKind::LoneSurrogate);
    }

    #[test]
    fn jcs_sorts_by_utf16_and_escapes() {
        let v = w(r#"{"b":1,"a":"x\u0001\n","😀":2,"｡":3}"#).unwrap();
        // U+FF61 (0xFF61) sorts after the surrogate pair (0xD83D) in UTF-16 order.
        assert_eq!(encode_jcs(&v), "{\"a\":\"x\\u0001\\n\",\"b\":1,\"😀\":2,\"｡\":3}");
    }

    #[test]
    fn manifest_forbidden() {
        let m = &ParseOptions::MANIFEST;
        assert_eq!(parse(r#"{"__proto__":1}"#, m).unwrap_err().kind, JsonErrorKind::ForbiddenKey);
        assert_eq!(parse("{\"a\":\"\u{202E}\"}", m).unwrap_err().kind, JsonErrorKind::ForbiddenChar);
        assert_eq!(parse("{\"a\":\"\\u202e\"}", m).unwrap_err().kind, JsonErrorKind::ForbiddenChar);
        assert!(parse("{\"a\":\"👩‍💻\"}", m).is_ok());
        assert_eq!(parse(r#"{"a":1,}"#, m).unwrap_err().kind, JsonErrorKind::Syntax);
        assert_eq!(parse(r#"{"a":1/*c*/}"#, m).unwrap_err().kind, JsonErrorKind::Syntax);
    }

    #[test]
    fn line_col_counts_scalars() {
        let line = "// @manifest {\"name\":\"🙂\",\"name\":\"x\"}";
        let text = format!("// @vpaste-script 1\n{line}\n");
        let json_start = text.find('{').unwrap();
        let e = parse(&text[json_start..text.len() - 1], &ParseOptions::MANIFEST).unwrap_err();
        assert_eq!(e.kind, JsonErrorKind::DuplicateKey);
        assert_eq!(line_col(&text, json_start + e.offset), (2, 26));
    }
}
