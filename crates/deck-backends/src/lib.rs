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

/// The real backend for this OS, or an error naming what is missing.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn os_backend() -> Result<Box<dyn DisplayBackend>, Error> {
    Err(Error(
        "only macOS and Windows are supported so far; use --mock for fake displays".into(),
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
