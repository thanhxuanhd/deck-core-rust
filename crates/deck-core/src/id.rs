//! Stable display identity (C1).

use std::fmt;

/// Identifies a display across reconnects and reboots.
///
/// Backends build it from data that survives those events (EDID, display
/// UUID, connector), never from a number the OS reassigns. The value is
/// opaque: compare it, store it, show it in debug output, but do not parse it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DisplayId(String);

impl DisplayId {
    /// `backend` names the source ("macos", "mock", ...) so IDs from different
    /// backends never collide; `key` is the backend's stable key.
    pub fn new(backend: &str, key: impl fmt::Display) -> Self {
        Self(format!("{backend}:{key}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DisplayId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_prefix_keeps_ids_apart() {
        assert_ne!(DisplayId::new("macos", "1"), DisplayId::new("mock", "1"));
        assert_eq!(DisplayId::new("mock", "a").as_str(), "mock:a");
    }
}
