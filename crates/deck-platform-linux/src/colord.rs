//! Colour profiles through colord (L3), as GNOME Settings' Colour panel
//! uses them. No OS calls here.
//!
//! colord (system bus, `org.freedesktop.ColorManager`) keeps a device per
//! display, each with a list of profiles; the first is the default, and
//! GNOME's settings daemon loads it into the display. A device with no
//! profile gets no colour correction: that state is offered as the profile
//! [`NONE`], so a change from it can be reverted exactly, as on Windows.

use deck_core::{ColorProfile, ColorProfiles};

/// The id of "no profile associated".
pub const NONE: &str = "none";
pub const NONE_NAME: &str = "None (no colour correction)";

/// A colord display device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// D-Bus object path.
    pub path: String,
    /// The connector GNOME recorded in the device's metadata
    /// (`XRANDR_name`, kept under that name on Wayland too).
    pub connector: Option<String>,
    pub serial: String,
    /// Object paths of the associated profiles, the default first.
    pub profiles: Vec<String>,
}

/// A colord profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// D-Bus object path.
    pub path: String,
    /// colord's `ProfileId`, stable across runs: used as
    /// [`ColorProfile::id`].
    pub id: String,
    pub title: String,
    pub filename: String,
}

impl Profile {
    pub fn name(&self) -> String {
        if !self.title.is_empty() {
            return self.title.clone();
        }
        let file = std::path::Path::new(&self.filename)
            .file_name()
            .and_then(|f| f.to_str())
            .unwrap_or_default();
        if file.is_empty() {
            self.id.clone()
        } else {
            file.to_string()
        }
    }
}

/// The colord device of the monitor on `connector` with this `serial`: the
/// one whose metadata names the connector, else the only one with the serial.
pub fn find_device<'a>(devices: &'a [Device], connector: &str, serial: &str) -> Option<&'a Device> {
    if let Some(device) = devices
        .iter()
        .find(|d| d.connector.as_deref() == Some(connector))
    {
        return Some(device);
    }
    if serial.is_empty() {
        return None;
    }
    let mut matching = devices.iter().filter(|d| d.serial == serial);
    let first = matching.next()?;
    matching.next().is_none().then_some(first)
}

/// The profiles to offer: [`NONE`] first, then the associated ones in
/// colord's order, then installed display profiles not yet associated. The
/// current one is the device's default, or [`NONE`].
pub fn choices(associated: &[Profile], installed: &[Profile]) -> ColorProfiles {
    let mut offered = vec![ColorProfile {
        id: NONE.into(),
        name: NONE_NAME.into(),
    }];
    for profile in associated.iter().chain(installed) {
        if !offered.iter().any(|p| p.id == profile.id) {
            offered.push(ColorProfile {
                id: profile.id.clone(),
                name: profile.name(),
            });
        }
    }
    ColorProfiles {
        current: associated
            .first()
            .map_or_else(|| NONE.to_string(), |p| p.id.clone()),
        offered,
    }
}

/// One call on a colord device. Each names a profile's object path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// `AddProfile("hard", path)`: associate it, chosen by the user.
    Add(String),
    /// `MakeProfileDefault(path)`.
    MakeDefault(String),
    /// `RemoveProfile(path)`.
    Remove(String),
}

/// The calls that make the profile `target` (a [`Profile::id`]) the device's
/// default. Choosing [`NONE`] removes every association. `None` if `target`
/// is neither associated nor installed.
pub fn steps(target: &str, associated: &[Profile], installed: &[Profile]) -> Option<Vec<Step>> {
    if target == NONE {
        return Some(
            associated
                .iter()
                .map(|p| Step::Remove(p.path.clone()))
                .collect(),
        );
    }
    if let Some(profile) = associated.iter().find(|p| p.id == target) {
        return Some(vec![Step::MakeDefault(profile.path.clone())]);
    }
    let profile = installed.iter().find(|p| p.id == target)?;
    Some(vec![
        Step::Add(profile.path.clone()),
        Step::MakeDefault(profile.path.clone()),
    ])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn profile(id: &str, title: &str) -> Profile {
        Profile {
            path: format!("/org/freedesktop/ColorManager/profiles/{id}"),
            id: id.into(),
            title: title.into(),
            filename: format!("/usr/share/color/icc/{id}.icc"),
        }
    }

    fn device(path: &str, connector: Option<&str>, serial: &str) -> Device {
        Device {
            path: path.into(),
            connector: connector.map(Into::into),
            serial: serial.into(),
            profiles: Vec::new(),
        }
    }

    #[test]
    fn devices_match_by_connector_then_unique_serial() {
        let devices = [
            device("/a", Some("DP-1"), "1234"),
            device("/b", None, "5678"),
            device("/c", None, "dup"),
            device("/d", None, "dup"),
        ];
        assert_eq!(find_device(&devices, "DP-1", "x").unwrap().path, "/a");
        assert_eq!(find_device(&devices, "HDMI-1", "5678").unwrap().path, "/b");
        assert_eq!(find_device(&devices, "HDMI-2", "dup"), None);
        assert_eq!(find_device(&devices, "HDMI-2", ""), None);
    }

    #[test]
    fn choices_list_none_then_associated_then_installed() {
        let edid = profile("icc-edid", "Big 27\" (from EDID)");
        let srgb = profile("icc-srgb", "sRGB");
        let p3 = profile("icc-p3", "");
        let profiles = choices(&[edid.clone(), srgb.clone()], &[srgb, p3]);
        assert_eq!(profiles.current, "icc-edid");
        let ids: Vec<_> = profiles.offered.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["none", "icc-edid", "icc-srgb", "icc-p3"]);
        assert_eq!(profiles.offered[3].name, "icc-p3.icc");
        assert_eq!(choices(&[], &[]).current, NONE);
    }

    #[test]
    fn steps_make_default_add_or_remove() {
        let edid = profile("icc-edid", "EDID");
        let srgb = profile("icc-srgb", "sRGB");
        let associated = [edid.clone()];
        let installed = [edid.clone(), srgb.clone()];
        assert_eq!(
            steps("icc-edid", &associated, &installed),
            Some(vec![Step::MakeDefault(edid.path.clone())])
        );
        assert_eq!(
            steps("icc-srgb", &associated, &installed),
            Some(vec![
                Step::Add(srgb.path.clone()),
                Step::MakeDefault(srgb.path.clone())
            ])
        );
        assert_eq!(
            steps(NONE, &associated, &installed),
            Some(vec![Step::Remove(edid.path)])
        );
        assert_eq!(steps("missing", &associated, &installed), None);
    }
}
