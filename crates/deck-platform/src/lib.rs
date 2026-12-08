//! The interface every OS backend implements.

use deck_core::Display;

#[derive(Debug)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub trait DisplayBackend {
    /// Read-only: lists connected displays and their modes.
    fn displays(&self) -> Result<Vec<Display>, Error>;
}
