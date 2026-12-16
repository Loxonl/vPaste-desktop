use cs_contract::json::{self, Json, ParseOptions};

pub const MAX_BODY: usize = 16_777_216;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// Header announces 0 or more than 16 MiB. Nothing is allocated.
    LengthOutOfRange(u32),
    /// EOF inside a header or a body.
    Truncated { have: usize, need: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyError { Utf8, Json(json::JsonErrorKind), NotObject, NotCanonical }

/// 4-byte big-endian length + JCS body.
pub fn encode(msg: &Json) -> Vec<u8> {
    let body = json::encode_jcs(msg);
    let mut out = (body.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(body.as_bytes());
    out
}

/// Strict receive: UTF-8, strict JSON (dup keys, depth 24, safe ints), object root,
/// and canonical re-encoding equal to the received bytes.
pub fn decode_body(body: &[u8]) -> Result<Json, BodyError> {
    let text = std::str::from_utf8(body).map_err(|_| BodyError::Utf8)?;
    let v = json::parse(text, &ParseOptions::WIRE).map_err(|e| BodyError::Json(e.kind))?;
    if v.as_obj().is_none() { return Err(BodyError::NotObject); }
    if json::encode_jcs(&v) != text { return Err(BodyError::NotCanonical); }
    Ok(v)
}

/// Streaming splitter: accepts arbitrary chunking, checks the header before buffering a body.
#[derive(Default)]
pub struct Decoder { buf: Vec<u8>, failed: bool }

impl Decoder {
    pub fn new() -> Self { Self::default() }
    pub fn push(&mut self, bytes: &[u8]) { if !self.failed { self.buf.extend_from_slice(bytes); } }

    /// Next complete body, if any. After an error the decoder stays failed (no resync).
    pub fn next(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        if self.failed { return Ok(None); }
        if self.buf.len() < 4 { return Ok(None); }
        let n = u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]);
        if n == 0 || n as usize > MAX_BODY { self.failed = true; return Err(FrameError::LengthOutOfRange(n)); }
        let need = 4 + n as usize;
        if self.buf.len() < need { return Ok(None); }
        let body = self.buf[4..need].to_vec();
        self.buf.drain(..need);
        Ok(Some(body))
    }

    /// EOF: clean only between frames.
    pub fn eof(&mut self) -> Result<(), FrameError> {
        if self.failed || self.buf.is_empty() { return Ok(()); }
        let need = if self.buf.len() < 4 { 4 } else {
            4 + u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize
        };
        self.failed = true;
        Err(FrameError::Truncated { have: self.buf.len(), need })
    }

    pub fn buffered(&self) -> usize { self.buf.len() }
}
