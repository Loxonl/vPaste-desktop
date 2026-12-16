//! wire 1 (16-protocol Q1–Q3): framing, strict canonical bodies, per-kind shapes, and the
//! two ends' ordering rules. Pure in-memory; no processes, pipes or clocks here.

pub mod codec;
pub mod msg;
pub mod session;

pub use codec::{decode_body, encode, BodyError, Decoder, FrameError, MAX_BODY};
pub use msg::{Dir, Msg, ShapeError};
