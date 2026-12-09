//! Saved layouts (R1): the settings of every display under a name, kept in a
//! JSON file, and restored later through safe apply.
//!
//! Called "layouts" rather than "profiles" so they are not confused with
//! colour profiles.

mod file;

use deck_core::{Capabilities, Change, Configuration, Display, DisplayId, DisplaySettings};

pub use file::{Store, FORMAT_VERSION};

#[derive(Debug, Clone, PartialEq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// Named settings for a set of displays.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub name: String,
    pub displays: Vec<SavedDisplay>,
}

/// One display's settings, with its name for messages when it is missing.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedDisplay {
    pub name: String,
    pub settings: DisplaySettings,
}

/// What restoring a layout would do now.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// The current configuration with the layout's settings on every
    /// connected display it names. Other displays keep their settings.
    pub config: Configuration,
    /// Names of saved displays that are not connected; they are skipped.
    pub missing: Vec<String>,
}

/// Trims a layout name and refuses an empty one.
pub fn check_name(name: &str) -> Result<&str, Error> {
    let name = name.trim();
    if name.is_empty() {
        Err(Error("a layout needs a name".into()))
    } else {
        Ok(name)
    }
}

impl Layout {
    /// The current settings of `displays`. Displays without a current mode
    /// are left out, as there is nothing to restore for them.
    pub fn capture(name: &str, displays: &[Display]) -> Result<Self, Error> {
        let name = check_name(name)?.to_string();
        let usable: Vec<Display> = displays
            .iter()
            .filter(|d| d.current.is_some())
            .cloned()
            .collect();
        if usable.is_empty() {
            return Err(Error("no display reports settings to save".into()));
        }
        let config = Configuration::from_displays(&usable).map_err(|e| Error(e.to_string()))?;
        let displays = usable
            .iter()
            .zip(config.displays)
            .map(|(display, settings)| SavedDisplay {
                name: display.name.clone(),
                settings,
            })
            .collect();
        Ok(Self { name, displays })
    }

    /// True when every connected display this layout names already has its
    /// saved settings, and at least one is connected. Settings a display no
    /// longer reports (scale, colour profile) are not compared, as in
    /// [`plan`](Self::plan).
    pub fn matches(&self, displays: &[Display]) -> bool {
        let mut any = false;
        for saved in &self.displays {
            let s = &saved.settings;
            let Some(display) = displays.iter().find(|d| d.id == s.id) else {
                continue;
            };
            any = true;
            let scale = display.desktop_scale.as_ref().map(|d| d.current);
            let profile = display.color_profiles.as_ref().map(|p| &p.current);
            let same = display.current == Some(s.mode)
                && display.rotation == s.rotation
                && (scale.is_none() || s.desktop_scale.is_none() || scale == s.desktop_scale)
                && (profile.is_none()
                    || s.color_profile.is_none()
                    || profile == s.color_profile.as_ref());
            if !same {
                return false;
            }
        }
        any
    }

    /// Works out the configuration that restores this layout on `displays`,
    /// starting from `current`. Fails, naming the display, if a saved
    /// setting is no longer offered or cannot be changed. A saved desktop
    /// scale or colour profile is skipped on a display that no longer
    /// reports one.
    pub fn plan(
        &self,
        displays: &[Display],
        current: &Configuration,
        caps: impl Fn(&DisplayId) -> Capabilities,
    ) -> Result<Plan, Error> {
        let mut config = current.clone();
        let mut missing = Vec::new();
        for saved in &self.displays {
            let settings = &saved.settings;
            let Some(display) = displays.iter().find(|d| d.id == settings.id) else {
                missing.push(saved.name.clone());
                continue;
            };
            let change = Change {
                id: settings.id.clone(),
                mode: Some(settings.mode),
                rotation: Some(settings.rotation),
                desktop_scale: settings
                    .desktop_scale
                    .filter(|_| display.desktop_scale.is_some()),
                color_profile: settings
                    .color_profile
                    .clone()
                    .filter(|_| display.color_profiles.is_some()),
            };
            config = config
                .with_change(&change, display, &caps(&settings.id))
                .map_err(|e| Error(format!("{}: {e}", display.name)))?;
        }
        if missing.len() == self.displays.len() {
            return Err(Error(format!(
                "none of the displays in {:?} is connected",
                self.name
            )));
        }
        Ok(Plan { config, missing })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_core::{ColorProfile, ColorProfiles, Mode, Rotation, Setting, Support};

    fn mode(width: usize, height: usize, hz: f64) -> Mode {
        Mode {
            width,
            height,
            pixel_width: width,
            pixel_height: height,
            refresh_hz: hz,
        }
    }

    fn display(key: &str, name: &str) -> Display {
        Display {
            id: DisplayId::new("test", key),
            name: name.into(),
            is_main: key == "a",
            rotation: Rotation::Deg0,
            size_mm: None,
            current: Some(mode(1920, 1080, 60.0)),
            modes: vec![mode(1920, 1080, 60.0), mode(1280, 720, 60.0)],
            desktop_scale: None,
            color_profiles: Some(ColorProfiles {
                current: "none".into(),
                offered: vec![ColorProfile {
                    id: "none".into(),
                    name: "None".into(),
                }],
            }),
        }
    }

    fn all(_: &DisplayId) -> Capabilities {
        let mut caps = Capabilities::default();
        for setting in Setting::ALL {
            caps.set(setting, Support::Supported);
        }
        caps
    }

    fn current(displays: &[Display]) -> Configuration {
        Configuration::from_displays(displays).unwrap()
    }

    #[test]
    fn capture_then_plan_on_the_same_state_changes_nothing() {
        let displays = [display("a", "Left"), display("b", "Right")];
        let layout = Layout::capture("  Desk ", &displays).unwrap();
        assert_eq!(layout.name, "Desk");
        assert_eq!(layout.displays[1].name, "Right");
        let plan = layout.plan(&displays, &current(&displays), all).unwrap();
        assert_eq!(plan.config, current(&displays));
        assert!(plan.missing.is_empty());
    }

    #[test]
    fn plan_restores_saved_settings() {
        let mut displays = [display("a", "Left"), display("b", "Right")];
        let layout = Layout::capture("Desk", &displays).unwrap();
        displays[1].current = Some(mode(1280, 720, 60.0));
        displays[1].rotation = Rotation::Deg90;
        let plan = layout.plan(&displays, &current(&displays), all).unwrap();
        let right = plan.config.get(&displays[1].id).unwrap();
        assert_eq!(right.mode, mode(1920, 1080, 60.0));
        assert_eq!(right.rotation, Rotation::Deg0);
    }

    #[test]
    fn missing_displays_are_skipped_and_named() {
        let both = [display("a", "Left"), display("b", "Right")];
        let layout = Layout::capture("Desk", &both).unwrap();
        let only_left = [display("a", "Left")];
        let plan = layout.plan(&only_left, &current(&only_left), all).unwrap();
        assert_eq!(plan.missing, vec!["Right".to_string()]);
        assert_eq!(plan.config.displays.len(), 1);

        let other = [display("c", "Other")];
        let error = layout.plan(&other, &current(&other), all).unwrap_err();
        assert!(error.0.contains("none of the displays"), "{error}");
    }

    #[test]
    fn a_mode_no_longer_offered_names_the_display() {
        let mut displays = [display("a", "Left")];
        displays[0].current = Some(mode(1280, 720, 60.0));
        let layout = Layout::capture("Small", &displays).unwrap();
        displays[0].current = Some(mode(1920, 1080, 60.0));
        displays[0].modes.retain(|m| m.width == 1920);
        let error = layout
            .plan(&displays, &current(&displays), all)
            .unwrap_err();
        assert!(error.0.starts_with("Left: "), "{error}");
    }

    #[test]
    fn a_setting_that_cannot_be_changed_is_refused() {
        let mut displays = [display("a", "Left")];
        let layout = Layout::capture("Desk", &displays).unwrap();
        displays[0].rotation = Rotation::Deg90;
        let error = layout
            .plan(&displays, &current(&displays), |_| Capabilities::default())
            .unwrap_err();
        assert!(error.0.contains("Rotation"), "{error}");
    }

    #[test]
    fn profile_is_skipped_where_the_display_has_none_now() {
        let mut displays = [display("a", "Left")];
        let layout = Layout::capture("Desk", &displays).unwrap();
        displays[0].color_profiles = None;
        let plan = layout.plan(&displays, &current(&displays), all).unwrap();
        assert_eq!(plan.config.displays[0].color_profile, None);
    }

    #[test]
    fn matches_follows_the_current_settings() {
        let mut displays = [display("a", "Left"), display("b", "Right")];
        let layout = Layout::capture("Desk", &displays).unwrap();
        assert!(layout.matches(&displays));
        displays[1].rotation = Rotation::Deg90;
        assert!(!layout.matches(&displays));
        // A missing display does not count against it...
        assert!(layout.matches(&displays[..1]));
        // ...but with none connected there is nothing to match.
        assert!(!layout.matches(&[display("c", "Other")]));
        displays[1].rotation = Rotation::Deg0;
        displays[0].color_profiles.as_mut().unwrap().current = "other".into();
        assert!(!layout.matches(&displays));
    }

    #[test]
    fn capture_needs_a_name_and_a_display() {
        assert!(Layout::capture(" ", &[display("a", "Left")]).is_err());
        let mut blank = display("a", "Left");
        blank.current = None;
        assert!(Layout::capture("Desk", &[blank]).is_err());
    }
}
