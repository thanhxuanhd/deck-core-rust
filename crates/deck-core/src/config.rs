//! Desired display settings and their validation (C3).

use std::fmt;

use crate::{Capabilities, Display, DisplayId, Mode, Rotation, Setting};

/// The settings of one display that a backend can apply.
#[derive(Debug, Clone, PartialEq)]
pub struct DisplaySettings {
    pub id: DisplayId,
    pub mode: Mode,
    pub rotation: Rotation,
    /// `None` where the display has no [`DesktopScale`](crate::DesktopScale).
    pub desktop_scale: Option<f64>,
    /// [`ColorProfile::id`](crate::ColorProfile::id) of the profile to use;
    /// `None` where the display reports no [`ColorProfiles`](crate::ColorProfiles).
    pub color_profile: Option<String>,
}

/// Settings for every display. A snapshot of the current state, or a target.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Configuration {
    pub displays: Vec<DisplaySettings>,
}

/// A requested change to one display. `None` leaves a setting as it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub id: DisplayId,
    pub mode: Option<Mode>,
    pub rotation: Option<Rotation>,
    pub desktop_scale: Option<f64>,
    /// A [`ColorProfile::id`](crate::ColorProfile::id).
    pub color_profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Invalid {
    UnknownDisplay(DisplayId),
    DuplicateDisplay(DisplayId),
    /// The display has no current mode, so it cannot be part of a configuration.
    NoCurrentMode(DisplayId),
    /// The mode is not one the display reports.
    UnsupportedMode(DisplayId, Mode),
    /// The desktop scale is not one the display offers.
    UnsupportedScale(DisplayId, f64),
    /// The colour profile is not one associated with the display.
    UnsupportedProfile(DisplayId, String),
    /// The backend cannot change this setting on this display.
    Unavailable(DisplayId, Setting),
}

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Invalid::UnknownDisplay(id) => write!(f, "unknown display {id}"),
            Invalid::DuplicateDisplay(id) => write!(f, "display {id} listed twice"),
            Invalid::NoCurrentMode(id) => write!(f, "display {id} reports no current mode"),
            Invalid::UnsupportedMode(id, mode) => write!(
                f,
                "display {id} does not support {}x{} (pixels {}x{}) @ {:.2} Hz",
                mode.width, mode.height, mode.pixel_width, mode.pixel_height, mode.refresh_hz
            ),
            Invalid::UnsupportedScale(id, scale) => {
                write!(
                    f,
                    "display {id} does not offer scale {:.0} %",
                    scale * 100.0
                )
            }
            Invalid::UnsupportedProfile(id, profile) => {
                write!(f, "display {id} has no colour profile {profile:?}")
            }
            Invalid::Unavailable(id, setting) => {
                write!(f, "{setting:?} cannot be changed on display {id}")
            }
        }
    }
}

impl std::error::Error for Invalid {}

impl Configuration {
    /// The current state of the given displays.
    pub fn from_displays(displays: &[Display]) -> Result<Self, Invalid> {
        let displays = displays
            .iter()
            .map(|display| {
                Ok(DisplaySettings {
                    id: display.id.clone(),
                    mode: display
                        .current
                        .ok_or_else(|| Invalid::NoCurrentMode(display.id.clone()))?,
                    rotation: display.rotation,
                    desktop_scale: display.desktop_scale.as_ref().map(|s| s.current),
                    color_profile: display.color_profiles.as_ref().map(|p| p.current.clone()),
                })
            })
            .collect::<Result<_, Invalid>>()?;
        Ok(Self { displays })
    }

    pub fn get(&self, id: &DisplayId) -> Option<&DisplaySettings> {
        self.displays.iter().find(|entry| &entry.id == id)
    }

    /// Drops the entries of displays that are not in `displays`, such as one
    /// unplugged since this snapshot was taken, and returns their ids.
    pub fn retain_connected(&mut self, displays: &[Display]) -> Vec<DisplayId> {
        let mut gone = Vec::new();
        self.displays.retain(|entry| {
            let connected = displays.iter().any(|d| d.id == entry.id);
            if !connected {
                gone.push(entry.id.clone());
            }
            connected
        });
        gone
    }

    /// Checks that every entry names a known display, once, with one of its modes.
    pub fn validate(&self, displays: &[Display]) -> Result<(), Invalid> {
        for (index, entry) in self.displays.iter().enumerate() {
            if self.displays[..index].iter().any(|e| e.id == entry.id) {
                return Err(Invalid::DuplicateDisplay(entry.id.clone()));
            }
            let display = displays
                .iter()
                .find(|d| d.id == entry.id)
                .ok_or_else(|| Invalid::UnknownDisplay(entry.id.clone()))?;
            if !display.modes.contains(&entry.mode) {
                return Err(Invalid::UnsupportedMode(entry.id.clone(), entry.mode));
            }
            if let Some(scale) = entry.desktop_scale {
                if !offers(display, scale) {
                    return Err(Invalid::UnsupportedScale(entry.id.clone(), scale));
                }
            }
            if let Some(profile) = &entry.color_profile {
                if !offers_profile(display, profile) {
                    return Err(Invalid::UnsupportedProfile(
                        entry.id.clone(),
                        profile.clone(),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Returns a new configuration with `change` applied, after checking it
    /// against what `display` reports and what the backend can change.
    pub fn with_change(
        &self,
        change: &Change,
        display: &Display,
        caps: &Capabilities,
    ) -> Result<Self, Invalid> {
        let id = &change.id;
        if &display.id != id {
            return Err(Invalid::UnknownDisplay(id.clone()));
        }
        let mut next = self.clone();
        let entry = next
            .displays
            .iter_mut()
            .find(|entry| &entry.id == id)
            .ok_or_else(|| Invalid::UnknownDisplay(id.clone()))?;
        let unavailable = |setting| {
            if caps.get(setting).is_available() {
                Ok(())
            } else {
                Err(Invalid::Unavailable(id.clone(), setting))
            }
        };

        if let Some(mode) = change.mode {
            if !display.modes.contains(&mode) {
                return Err(Invalid::UnsupportedMode(id.clone(), mode));
            }
            let old = entry.mode;
            if (mode.width, mode.height) != (old.width, old.height) {
                unavailable(Setting::Resolution)?;
            }
            if mode.refresh_hz != old.refresh_hz {
                unavailable(Setting::RefreshRate)?;
            }
            if mode.scale() != old.scale() {
                unavailable(Setting::Scale)?;
            }
            entry.mode = mode;
        }
        if let Some(rotation) = change.rotation {
            if rotation != entry.rotation {
                unavailable(Setting::Rotation)?;
            }
            entry.rotation = rotation;
        }
        if let Some(scale) = change.desktop_scale {
            if entry.desktop_scale != Some(scale) {
                if !offers(display, scale) {
                    return Err(Invalid::UnsupportedScale(id.clone(), scale));
                }
                unavailable(Setting::Scale)?;
            }
            entry.desktop_scale = Some(scale);
        }
        if let Some(profile) = &change.color_profile {
            if entry.color_profile.as_ref() != Some(profile) {
                if !offers_profile(display, profile) {
                    return Err(Invalid::UnsupportedProfile(id.clone(), profile.clone()));
                }
                unavailable(Setting::ColorProfile)?;
            }
            entry.color_profile = Some(profile.clone());
        }
        Ok(next)
    }
}

/// Offered scales are compared with this tolerance, as they are factors.
fn offers(display: &Display, scale: f64) -> bool {
    display
        .desktop_scale
        .as_ref()
        .is_some_and(|s| s.offered.iter().any(|o| (o - scale).abs() < 1e-6))
}

fn offers_profile(display: &Display, id: &str) -> bool {
    display
        .color_profiles
        .as_ref()
        .is_some_and(|p| p.get(id).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Support;

    fn mode(width: usize, height: usize, scale: usize, hz: f64) -> Mode {
        Mode {
            width,
            height,
            pixel_width: width * scale,
            pixel_height: height * scale,
            refresh_hz: hz,
        }
    }

    fn display() -> Display {
        Display {
            id: DisplayId::new("test", "a"),
            name: "Test".into(),
            is_main: true,
            rotation: Rotation::Deg0,
            size_mm: None,
            current: Some(mode(1920, 1080, 1, 60.0)),
            modes: vec![
                mode(1920, 1080, 1, 60.0),
                mode(1920, 1080, 1, 120.0),
                mode(1280, 720, 1, 60.0),
                mode(1920, 1080, 2, 60.0),
            ],
            desktop_scale: None,
            color_profiles: None,
        }
    }

    fn all_supported() -> Capabilities {
        let mut caps = Capabilities::default();
        for setting in Setting::ALL {
            caps.set(setting, Support::Supported);
        }
        caps
    }

    fn change(mode: Option<Mode>, rotation: Option<Rotation>) -> Change {
        Change {
            id: DisplayId::new("test", "a"),
            mode,
            rotation,
            desktop_scale: None,
            color_profile: None,
        }
    }

    #[test]
    fn snapshot_reflects_current_state() {
        let config = Configuration::from_displays(&[display()]).unwrap();
        assert_eq!(config.displays.len(), 1);
        assert_eq!(config.displays[0].mode, mode(1920, 1080, 1, 60.0));
        config.validate(&[display()]).unwrap();
    }

    #[test]
    fn retain_connected_drops_unplugged_displays() {
        let mut other = display();
        other.id = DisplayId::new("test", "b");
        let mut config = Configuration::from_displays(&[display(), other.clone()]).unwrap();
        let gone = config.retain_connected(&[other]);
        assert_eq!(gone, vec![DisplayId::new("test", "a")]);
        assert_eq!(config.displays.len(), 1);
        assert_eq!(config.displays[0].id, DisplayId::new("test", "b"));
    }

    #[test]
    fn snapshot_needs_a_current_mode() {
        let mut d = display();
        d.current = None;
        assert!(matches!(
            Configuration::from_displays(&[d]),
            Err(Invalid::NoCurrentMode(_))
        ));
    }

    #[test]
    fn valid_change_is_applied() {
        let d = display();
        let config = Configuration::from_displays(std::slice::from_ref(&d)).unwrap();
        let target = mode(1280, 720, 1, 60.0);
        let next = config
            .with_change(
                &change(Some(target), Some(Rotation::Deg90)),
                &d,
                &all_supported(),
            )
            .unwrap();
        assert_eq!(next.displays[0].mode, target);
        assert_eq!(next.displays[0].rotation, Rotation::Deg90);
        // The original is untouched.
        assert_eq!(config.displays[0].mode, mode(1920, 1080, 1, 60.0));
    }

    #[test]
    fn mode_not_in_list_is_rejected() {
        let d = display();
        let config = Configuration::from_displays(std::slice::from_ref(&d)).unwrap();
        let bogus = mode(7680, 4320, 1, 240.0);
        assert_eq!(
            config.with_change(&change(Some(bogus), None), &d, &all_supported()),
            Err(Invalid::UnsupportedMode(d.id.clone(), bogus))
        );
    }

    #[test]
    fn unavailable_setting_is_rejected() {
        let d = display();
        let config = Configuration::from_displays(std::slice::from_ref(&d)).unwrap();
        let mut caps = all_supported();
        caps.set(Setting::RefreshRate, Support::Unavailable)
            .set(Setting::Rotation, Support::Unavailable)
            .set(Setting::Scale, Support::Unavailable);

        let faster = mode(1920, 1080, 1, 120.0);
        assert_eq!(
            config.with_change(&change(Some(faster), None), &d, &caps),
            Err(Invalid::Unavailable(d.id.clone(), Setting::RefreshRate))
        );
        let hidpi = mode(1920, 1080, 2, 60.0);
        assert_eq!(
            config.with_change(&change(Some(hidpi), None), &d, &caps),
            Err(Invalid::Unavailable(d.id.clone(), Setting::Scale))
        );
        assert_eq!(
            config.with_change(&change(None, Some(Rotation::Deg180)), &d, &caps),
            Err(Invalid::Unavailable(d.id.clone(), Setting::Rotation))
        );
        // Asking for the current value is not a change, so it is allowed.
        config
            .with_change(&change(None, Some(Rotation::Deg0)), &d, &caps)
            .unwrap();
    }

    #[test]
    fn unknown_display_is_rejected() {
        let d = display();
        let config = Configuration::default();
        assert!(matches!(
            config.with_change(&change(None, None), &d, &all_supported()),
            Err(Invalid::UnknownDisplay(_))
        ));
        let stranger = DisplaySettings {
            id: DisplayId::new("test", "zzz"),
            mode: mode(1920, 1080, 1, 60.0),
            rotation: Rotation::Deg0,
            desktop_scale: None,
            color_profile: None,
        };
        let config = Configuration {
            displays: vec![stranger],
        };
        assert!(matches!(
            config.validate(&[d]),
            Err(Invalid::UnknownDisplay(_))
        ));
    }

    fn windows_like() -> Display {
        let mut d = display();
        d.desktop_scale = Some(crate::DesktopScale {
            current: 1.5,
            recommended: Some(1.5),
            offered: vec![1.0, 1.25, 1.5, 1.75],
        });
        d
    }

    #[test]
    fn desktop_scale_is_validated() {
        let d = windows_like();
        let config = Configuration::from_displays(std::slice::from_ref(&d)).unwrap();
        assert_eq!(config.displays[0].desktop_scale, Some(1.5));
        let scale = |s| Change {
            desktop_scale: Some(s),
            ..change(None, None)
        };

        let next = config
            .with_change(&scale(1.25), &d, &all_supported())
            .unwrap();
        assert_eq!(next.displays[0].desktop_scale, Some(1.25));
        next.validate(std::slice::from_ref(&d)).unwrap();

        assert_eq!(
            config.with_change(&scale(3.0), &d, &all_supported()),
            Err(Invalid::UnsupportedScale(d.id.clone(), 3.0))
        );
        let mut caps = all_supported();
        caps.set(Setting::Scale, Support::Unavailable);
        assert_eq!(
            config.with_change(&scale(1.25), &d, &caps),
            Err(Invalid::Unavailable(d.id.clone(), Setting::Scale))
        );
        config.with_change(&scale(1.5), &d, &caps).unwrap();
    }

    #[test]
    fn scale_on_a_display_without_desktop_scale_is_rejected() {
        let d = display();
        let config = Configuration::from_displays(std::slice::from_ref(&d)).unwrap();
        assert_eq!(config.displays[0].desktop_scale, None);
        let change = Change {
            desktop_scale: Some(1.0),
            ..change(None, None)
        };
        assert!(matches!(
            config.with_change(&change, &d, &all_supported()),
            Err(Invalid::UnsupportedScale(..))
        ));
    }

    fn with_profiles() -> Display {
        let profile = |id: &str| crate::ColorProfile {
            id: id.into(),
            name: id.trim_end_matches(".icm").into(),
        };
        let mut d = display();
        d.color_profiles = Some(crate::ColorProfiles {
            current: "sRGB.icm".into(),
            offered: vec![profile("sRGB.icm"), profile("Calibrated.icm")],
        });
        d
    }

    #[test]
    fn color_profile_is_validated() {
        let d = with_profiles();
        let config = Configuration::from_displays(std::slice::from_ref(&d)).unwrap();
        assert_eq!(
            config.displays[0].color_profile.as_deref(),
            Some("sRGB.icm")
        );
        let profile = |p: &str| Change {
            color_profile: Some(p.into()),
            ..change(None, None)
        };

        let next = config
            .with_change(&profile("Calibrated.icm"), &d, &all_supported())
            .unwrap();
        assert_eq!(
            next.displays[0].color_profile.as_deref(),
            Some("Calibrated.icm")
        );
        next.validate(std::slice::from_ref(&d)).unwrap();

        assert_eq!(
            config.with_change(&profile("Missing.icm"), &d, &all_supported()),
            Err(Invalid::UnsupportedProfile(
                d.id.clone(),
                "Missing.icm".into()
            ))
        );
        let mut caps = all_supported();
        caps.set(Setting::ColorProfile, Support::Unavailable);
        assert_eq!(
            config.with_change(&profile("Calibrated.icm"), &d, &caps),
            Err(Invalid::Unavailable(d.id.clone(), Setting::ColorProfile))
        );
        // Asking for the profile in use is not a change.
        config.with_change(&profile("sRGB.icm"), &d, &caps).unwrap();

        let mut bad = config.clone();
        bad.displays[0].color_profile = Some("Missing.icm".into());
        assert!(matches!(
            bad.validate(&[d]),
            Err(Invalid::UnsupportedProfile(..))
        ));
    }

    #[test]
    fn profile_on_a_display_without_profiles_is_rejected() {
        let d = display();
        let config = Configuration::from_displays(std::slice::from_ref(&d)).unwrap();
        assert_eq!(config.displays[0].color_profile, None);
        let change = Change {
            color_profile: Some("sRGB.icm".into()),
            ..change(None, None)
        };
        assert!(matches!(
            config.with_change(&change, &d, &all_supported()),
            Err(Invalid::UnsupportedProfile(..))
        ));
    }

    #[test]
    fn duplicate_entry_is_rejected() {
        let d = display();
        let mut config = Configuration::from_displays(std::slice::from_ref(&d)).unwrap();
        config.displays.push(config.displays[0].clone());
        assert!(matches!(
            config.validate(&[d]),
            Err(Invalid::DuplicateDisplay(_))
        ));
    }
}
