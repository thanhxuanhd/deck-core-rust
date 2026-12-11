//! Linux backends. GNOME on Wayland comes first (L0): see [`mutter`], and
//! [`colord`] for colour profiles (L3). Other X11 desktops go through RandR
//! (L4): see [`randr`].
//!
//! Turning each service's state into displays and a configuration back into
//! its requests is plain Rust in [`mutter`] and [`randr`], so it is tested on
//! every OS. Only the D-Bus and X11 calls are Linux-only.

pub mod colord;
pub mod edid;
pub mod layout;
pub mod mutter;
pub mod randr;

#[cfg(target_os = "linux")]
mod colord_bus;
#[cfg(target_os = "linux")]
mod dbus;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(target_os = "linux")]
pub use dbus::{GnomeBackend, BUS_NAME, OBJECT_PATH};
#[cfg(target_os = "linux")]
pub use x11::X11Backend;
