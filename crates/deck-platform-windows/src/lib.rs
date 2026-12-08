//! Windows backend (W1: read-only listing).
//!
//! Display names, identity and layout come from the DisplayConfig API
//! (QueryDisplayConfig); modes come from EnumDisplaySettings. Converting raw
//! modes is plain Rust in [`modes`], so it is tested on every OS.

pub mod modes;

#[cfg(windows)]
mod ffi;

#[cfg(windows)]
pub use ffi::WindowsBackend;
