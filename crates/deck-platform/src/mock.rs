//! A fake backend with two displays, for tests and for running on any OS (C5).

use deck_core::{
    Capabilities, ColorProfile, ColorProfiles, Configuration, DesktopScale, Display, DisplayId,
    Mode, Rotation, Setting, Support,
};

use crate::{DisplayBackend, Error};

#[derive(Debug, Clone)]
pub struct MockBackend {
    displays: Vec<Display>,
    caps: Vec<Capabilities>,
    /// How many upcoming `apply` calls fail. A failing call changes the first
    /// display it touches and then errors, like a partly applied configuration.
    pub fail_applies: usize,
    /// How many `apply` calls succeed before `fail_applies` takes effect.
    pub fail_after: usize,
    /// Every configuration passed to `apply`, in order.
    pub applied: Vec<Configuration>,
    /// Displays taken away by [`unplug`](Self::unplug), with their capabilities.
    unplugged: Vec<(Display, Capabilities)>,
    /// Bumped by every change, as [`DisplayBackend::fingerprint`].
    generation: u64,
}

fn mode(width: usize, height: usize, scale: usize, hz: f64) -> Mode {
    Mode {
        width,
        height,
        pixel_width: width * scale,
        pixel_height: height * scale,
        refresh_hz: hz,
    }
}

fn profiles(current: &str, offered: &[(&str, &str)]) -> Option<ColorProfiles> {
    Some(ColorProfiles {
        current: current.into(),
        offered: offered
            .iter()
            .map(|(id, name)| ColorProfile {
                id: (*id).into(),
                name: (*name).into(),
            })
            .collect(),
    })
}

impl Default for MockBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MockBackend {
    pub fn new() -> Self {
        let laptop = Display {
            id: DisplayId::new("mock", "builtin"),
            name: "Mock Built-in Retina".into(),
            is_main: true,
            rotation: Rotation::Deg0,
            size_mm: Some((302.0, 196.0)),
            current: Some(mode(1512, 982, 2, 120.0)),
            modes: vec![
                mode(1512, 982, 2, 120.0),
                mode(1512, 982, 2, 60.0),
                mode(1352, 878, 2, 120.0),
                mode(1800, 1169, 2, 120.0),
                mode(3024, 1964, 1, 120.0),
            ],
            desktop_scale: None,
            color_profiles: profiles(
                "builtin.icc",
                &[
                    ("builtin.icc", "Mock Built-in Retina"),
                    ("srgb.icc", "sRGB IEC61966-2.1"),
                    ("p3.icc", "Display P3"),
                ],
            ),
        };
        let monitor = Display {
            id: DisplayId::new("mock", "external-4k"),
            name: "Mock 27\" 4K".into(),
            is_main: false,
            rotation: Rotation::Deg0,
            size_mm: Some((597.7, 336.2)),
            current: Some(mode(2560, 1440, 1, 60.0)),
            modes: vec![
                mode(3840, 2160, 1, 60.0),
                mode(3840, 2160, 1, 30.0),
                mode(2560, 1440, 1, 60.0),
                mode(1920, 1080, 2, 60.0),
                mode(1920, 1080, 1, 60.0),
            ],
            desktop_scale: None,
            color_profiles: profiles(
                "srgb.icc",
                &[
                    ("srgb.icc", "sRGB IEC61966-2.1"),
                    ("calibrated.icc", "Mock 27\" 4K (calibrated)"),
                ],
            ),
        };

        let mut laptop_caps = Capabilities::default();
        laptop_caps
            .set(Setting::Resolution, Support::Supported)
            .set(Setting::RefreshRate, Support::Supported)
            .set(Setting::Scale, Support::Supported)
            .set(Setting::ColorProfile, Support::Supported);
        let mut monitor_caps = laptop_caps;
        monitor_caps.set(Setting::Rotation, Support::Unofficial);

        Self {
            displays: vec![laptop, monitor],
            caps: vec![laptop_caps, monitor_caps],
            fail_applies: 0,
            fail_after: 0,
            applied: Vec::new(),
            unplugged: Vec::new(),
            generation: 0,
        }
    }

    /// Disconnects a display, as if its cable were pulled.
    pub fn unplug(&mut self, id: &DisplayId) {
        if let Ok(index) = self.index(id) {
            let display = self.displays.remove(index);
            let caps = self.caps.remove(index);
            self.unplugged.push((display, caps));
            self.generation += 1;
        }
    }

    /// Reconnects every unplugged display, with the settings it had.
    pub fn plug_all(&mut self) {
        for (display, caps) in self.unplugged.drain(..) {
            self.displays.push(display);
            self.caps.push(caps);
            self.generation += 1;
        }
    }

    /// Gives every display the same name, as with two identical monitors.
    pub fn rename_all(&mut self, name: &str) {
        for display in &mut self.displays {
            display.name = name.into();
        }
    }

    /// Makes the external monitor behave like Windows: no HiDPI modes, and a
    /// separate desktop scale (150 % of 100-200 %), changeable unofficially.
    pub fn with_desktop_scale() -> Self {
        let mut mock = Self::new();
        let monitor = &mut mock.displays[1];
        monitor.modes.retain(|m| m.scale() == 1.0);
        monitor.desktop_scale = Some(DesktopScale {
            current: 1.5,
            recommended: Some(1.5),
            offered: vec![1.0, 1.25, 1.5, 1.75, 2.0],
        });
        mock.caps[1].set(Setting::Scale, Support::Unofficial);
        mock
    }

    /// Sets one setting's support on every display.
    pub fn set_support(&mut self, setting: Setting, support: Support) {
        for caps in &mut self.caps {
            caps.set(setting, support);
        }
    }

    fn index(&self, id: &DisplayId) -> Result<usize, Error> {
        self.displays
            .iter()
            .position(|d| &d.id == id)
            .ok_or_else(|| Error(format!("unknown display {id}")))
    }
}

impl DisplayBackend for MockBackend {
    fn displays(&self) -> Result<Vec<Display>, Error> {
        Ok(self.displays.clone())
    }

    fn capabilities(&self, id: &DisplayId) -> Result<Capabilities, Error> {
        Ok(self.caps[self.index(id)?])
    }

    fn fingerprint(&self) -> Option<u64> {
        Some(self.generation)
    }

    fn apply(&mut self, config: &Configuration) -> Result<(), Error> {
        self.applied.push(config.clone());
        config.validate(&self.displays)?;
        let fail = if self.fail_after > 0 {
            self.fail_after -= 1;
            false
        } else {
            let fail = self.fail_applies > 0;
            self.fail_applies = self.fail_applies.saturating_sub(1);
            fail
        };
        self.generation += 1;
        for entry in &config.displays {
            let index = self.index(&entry.id)?;
            let display = &mut self.displays[index];
            display.current = Some(entry.mode);
            display.rotation = entry.rotation;
            if let (Some(scale), Some(desktop)) = (entry.desktop_scale, &mut display.desktop_scale)
            {
                desktop.current = scale;
            }
            if let (Some(profile), Some(profiles)) =
                (&entry.color_profile, &mut display.color_profiles)
            {
                profiles.current = profile.clone();
            }
            if fail {
                return Err(Error(format!("mock failure after changing {}", entry.id)));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_core::Change;

    #[test]
    fn has_two_displays_with_valid_current_modes() {
        let backend = MockBackend::new();
        let displays = backend.displays().unwrap();
        assert_eq!(displays.len(), 2);
        backend.snapshot().unwrap().validate(&displays).unwrap();
    }

    #[test]
    fn apply_changes_state() {
        let mut backend = MockBackend::new();
        let displays = backend.displays().unwrap();
        let monitor = &displays[1];
        let target = monitor.modes[0];
        let next = backend
            .snapshot()
            .unwrap()
            .with_change(
                &Change {
                    id: monitor.id.clone(),
                    mode: Some(target),
                    rotation: Some(Rotation::Deg90),
                    desktop_scale: None,
                    color_profile: Some("calibrated.icc".into()),
                },
                monitor,
                &backend.capabilities(&monitor.id).unwrap(),
            )
            .unwrap();
        backend.apply(&next).unwrap();
        let after = &backend.displays().unwrap()[1];
        assert_eq!(after.current, Some(target));
        assert_eq!(after.rotation, Rotation::Deg90);
        assert_eq!(
            after.color_profiles.as_ref().unwrap().current,
            "calibrated.icc"
        );
    }

    #[test]
    fn apply_rejects_invalid_config() {
        let mut backend = MockBackend::new();
        let mut config = backend.snapshot().unwrap();
        config.displays[0].mode = mode(9999, 9999, 1, 1.0);
        assert!(backend.apply(&config).is_err());
        assert_eq!(
            backend.snapshot().unwrap(),
            MockBackend::new().snapshot().unwrap()
        );
    }

    #[test]
    fn desktop_scale_variant_applies_scale() {
        let mut backend = MockBackend::with_desktop_scale();
        let mut config = backend.snapshot().unwrap();
        assert_eq!(config.displays[1].desktop_scale, Some(1.5));
        config.displays[1].desktop_scale = Some(1.25);
        backend.apply(&config).unwrap();
        let monitor = &backend.displays().unwrap()[1];
        assert_eq!(monitor.desktop_scale.as_ref().unwrap().current, 1.25);
        assert!(monitor.modes.iter().all(|m| m.scale() == 1.0));
    }

    #[test]
    fn unplug_and_plug_change_the_fingerprint() {
        let mut backend = MockBackend::new();
        let start = backend.fingerprint();
        let monitor = backend.displays().unwrap()[1].clone();
        backend.unplug(&monitor.id);
        assert_eq!(backend.displays().unwrap().len(), 1);
        assert!(backend.capabilities(&monitor.id).is_err());
        let unplugged = backend.fingerprint();
        assert_ne!(unplugged, start);
        backend.plug_all();
        assert_eq!(backend.displays().unwrap()[1], monitor);
        assert_ne!(backend.fingerprint(), unplugged);
    }

    #[test]
    fn unknown_id_has_no_capabilities() {
        assert!(MockBackend::new()
            .capabilities(&DisplayId::new("mock", "nope"))
            .is_err());
    }
}
