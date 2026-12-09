//! Windows backend.
//!
//! Display names, identity and layout come from the DisplayConfig API
//! (QueryDisplayConfig); modes come from EnumDisplaySettings and are changed
//! with ChangeDisplaySettingsEx. Converting raw modes is plain Rust in
//! [`modes`], so it is tested on every OS.
//!
//! Colour profiles (W4) use the documented WCS display association calls
//! (Windows 10 2004 and later); see [`profiles`]. Names come from the files,
//! see [`icc`].
//!
//! With the `unofficial` feature (on by default), [`WindowsBackend`] can also
//! read and set display scaling through undocumented calls; see [`scale`].

pub mod icc;
pub mod modes;
pub mod profiles;
pub mod scale;

#[cfg(windows)]
mod ffi;

#[cfg(windows)]
pub use ffi::WindowsBackend;
