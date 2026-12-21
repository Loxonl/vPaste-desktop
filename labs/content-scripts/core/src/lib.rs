//! Shared host core. Everything here talks to the platform only through the ports in
//! `cs_contract::ports`; nothing reads a real selection, clipboard or file.
pub mod input;
pub mod k4;
pub mod policy;
pub mod output;
pub mod run;
pub mod start;
