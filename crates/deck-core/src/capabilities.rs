//! What a backend can change on a display (C2).

/// How a setting can be changed on one display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Support {
    /// Through a documented OS API.
    Supported,
    /// Works, but through a private or undocumented API that may break.
    Unofficial,
    /// Cannot be changed. The UI hides it.
    #[default]
    Unavailable,
}

impl Support {
    pub fn is_available(self) -> bool {
        self != Support::Unavailable
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Setting {
    Resolution,
    RefreshRate,
    Scale,
    Rotation,
    ColorProfile,
}

impl Setting {
    pub const ALL: [Setting; 5] = [
        Setting::Resolution,
        Setting::RefreshRate,
        Setting::Scale,
        Setting::Rotation,
        Setting::ColorProfile,
    ];
}

/// Per-display support for each setting. The default is "nothing can change".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Capabilities {
    pub resolution: Support,
    pub refresh_rate: Support,
    pub scale: Support,
    pub rotation: Support,
    pub color_profile: Support,
}

impl Capabilities {
    pub fn get(&self, setting: Setting) -> Support {
        match setting {
            Setting::Resolution => self.resolution,
            Setting::RefreshRate => self.refresh_rate,
            Setting::Scale => self.scale,
            Setting::Rotation => self.rotation,
            Setting::ColorProfile => self.color_profile,
        }
    }

    pub fn set(&mut self, setting: Setting, support: Support) -> &mut Self {
        match setting {
            Setting::Resolution => self.resolution = support,
            Setting::RefreshRate => self.refresh_rate = support,
            Setting::Scale => self.scale = support,
            Setting::Rotation => self.rotation = support,
            Setting::ColorProfile => self.color_profile = support,
        }
        self
    }

    /// Settings the UI should offer, in display order.
    pub fn available(&self) -> impl Iterator<Item = Setting> + '_ {
        Setting::ALL
            .into_iter()
            .filter(|&setting| self.get(setting).is_available())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_offers_nothing() {
        let caps = Capabilities::default();
        assert_eq!(caps.available().count(), 0);
        for setting in Setting::ALL {
            assert_eq!(caps.get(setting), Support::Unavailable);
        }
    }

    #[test]
    fn set_and_get_round_trip() {
        let mut caps = Capabilities::default();
        caps.set(Setting::Rotation, Support::Unofficial)
            .set(Setting::Resolution, Support::Supported);
        assert_eq!(caps.get(Setting::Rotation), Support::Unofficial);
        assert_eq!(caps.get(Setting::Resolution), Support::Supported);
        assert_eq!(caps.get(Setting::Scale), Support::Unavailable);
    }

    #[test]
    fn unofficial_counts_as_available() {
        let mut caps = Capabilities::default();
        caps.set(Setting::Scale, Support::Unofficial);
        assert_eq!(caps.available().collect::<Vec<_>>(), vec![Setting::Scale]);
    }
}
