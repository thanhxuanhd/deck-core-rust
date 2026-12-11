//! Picks the display backend for the OS this program runs on, so the CLI and
//! the app choose it the same way.

use deck_platform::{DisplayBackend, Error, MockBackend};

/// The real backend for this OS, or an error naming what is missing.
#[cfg(target_os = "macos")]
pub fn os_backend() -> Result<Box<dyn DisplayBackend>, Error> {
    Ok(Box::new(deck_platform_macos::MacBackend))
}

/// The real backend for this OS, or an error naming what is missing.
#[cfg(windows)]
pub fn os_backend() -> Result<Box<dyn DisplayBackend>, Error> {
    Ok(Box::new(deck_platform_windows::WindowsBackend))
}

/// The real backend for this OS, or an error naming what is missing. On
/// Linux: GNOME (Wayland or X11) through Mutter, else any X11 desktop
/// through RandR. Under another Wayland desktop the X11 backend reaches
/// Xwayland, which lists displays but cannot change them.
#[cfg(target_os = "linux")]
pub fn os_backend() -> Result<Box<dyn DisplayBackend>, Error> {
    let gnome = match deck_platform_linux::GnomeBackend::connect() {
        Ok(backend) => return Ok(Box::new(backend)),
        Err(e) => e,
    };
    if std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty()) {
        match deck_platform_linux::X11Backend::connect() {
            Ok(backend) => return Ok(Box::new(backend)),
            Err(x11) => {
                return Err(Error(format!(
                    "{gnome}; X11: {x11}; use --mock for fake displays"
                )))
            }
        }
    }
    Err(Error(format!(
        "{gnome}; no X display either; use --mock for fake displays"
    )))
}

/// The real backend for this OS, or an error naming what is missing.
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub fn os_backend() -> Result<Box<dyn DisplayBackend>, Error> {
    Err(Error(
        "only macOS, Windows and GNOME on Linux are supported so far; \
         use --mock for fake displays"
            .into(),
    ))
}

/// The mock when `mock` is set, otherwise [`os_backend`].
pub fn backend(mock: bool) -> Result<Box<dyn DisplayBackend>, Error> {
    if mock {
        Ok(Box::new(MockBackend::new()))
    } else {
        os_backend()
    }
}
