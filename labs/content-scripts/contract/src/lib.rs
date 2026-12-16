//! Shared contract layer for the content-scripts lab (experimental, not product code).
pub mod errors;
pub mod json;
pub mod package;
pub mod settings;
pub mod ports;

use sha2::{Digest, Sha256};

pub fn sha256_hex(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    d.iter().map(|b| format!("{b:02x}")).collect()
}
