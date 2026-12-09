//! The interface every OS backend implements.

mod mock;
mod safe;

use deck_core::{Capabilities, Configuration, Display, DisplayId, Invalid};

pub use mock::MockBackend;
pub use safe::{
    apply_with_confirm, Answer, Outcome, PendingApply, RevertFailed, RETRY_AFTER, REVERT_AFTER,
};

#[derive(Debug)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<Invalid> for Error {
    fn from(invalid: Invalid) -> Self {
        Error(invalid.to_string())
    }
}

pub trait DisplayBackend {
    /// Lists connected displays and their modes.
    fn displays(&self) -> Result<Vec<Display>, Error>;

    /// What this backend can change on one display.
    fn capabilities(&self, id: &DisplayId) -> Result<Capabilities, Error>;

    /// The current settings of every display, for restoring later.
    fn snapshot(&self) -> Result<Configuration, Error> {
        Ok(Configuration::from_displays(&self.displays()?)?)
    }

    /// A value that changes when a display is connected or disconnected, or
    /// its mode, position or rotation changes. Much cheaper than
    /// [`displays`](Self::displays), so callers can poll it and read
    /// displays again only when it changes. Settings outside the mode (scale,
    /// colour profile) may change without it. `None` when the backend has no
    /// cheap check or it failed; callers then reload only when asked.
    fn fingerprint(&self) -> Option<u64> {
        None
    }

    /// Applies `config`. Displays it does not mention are left alone.
    /// On error the state may be partly changed; callers restore a snapshot.
    fn apply(&mut self, config: &Configuration) -> Result<(), Error>;
}
