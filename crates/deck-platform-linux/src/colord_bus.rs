//! The D-Bus side of colour profiles: colord on the system bus.

use std::collections::HashMap;

use deck_core::{ColorProfiles, Configuration, Display, DisplayId};
use deck_platform::Error;
use zbus::blocking::Connection;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue};

use crate::colord::{self, Device, Profile, Step};

pub const COLORD: &str = "org.freedesktop.ColorManager";
pub const MANAGER_PATH: &str = "/org/freedesktop/ColorManager";
const DEVICE: &str = "org.freedesktop.ColorManager.Device";
const PROFILE: &str = "org.freedesktop.ColorManager.Profile";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// A connection to colord.
pub struct Colord {
    connection: Connection,
}

/// Everything read from colord for one listing.
pub struct Snapshot {
    pub devices: Vec<Device>,
    /// Installed display profiles.
    pub installed: Vec<Profile>,
    /// Every profile read, by object path.
    profiles: HashMap<String, Profile>,
}

impl Snapshot {
    /// The profiles associated with `device`, the default first. A profile
    /// colord cannot describe is left out.
    pub fn associated(&self, device: &Device) -> Vec<Profile> {
        device
            .profiles
            .iter()
            .filter_map(|path| self.profiles.get(path).cloned())
            .collect()
    }

    pub fn choices(&self, device: &Device) -> ColorProfiles {
        colord::choices(&self.associated(device), &self.installed)
    }
}

impl Colord {
    pub fn new(connection: Connection) -> Self {
        Self { connection }
    }

    fn call<B>(
        &self,
        path: &str,
        interface: &str,
        method: &str,
        body: &B,
    ) -> Result<zbus::Message, Error>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.connection
            .call_method(Some(COLORD), path, Some(interface), method, body)
            .map_err(|e| Error(format!("colord: {}", crate::dbus::error_text(e))))
    }

    fn get<T>(&self, path: &str, interface: &str, name: &str) -> Result<T, Error>
    where
        T: TryFrom<OwnedValue>,
        T::Error: std::fmt::Display,
    {
        let reply = self.call(path, PROPERTIES, "Get", &(interface, name))?;
        let value: OwnedValue = reply
            .body()
            .deserialize()
            .map_err(|e| Error(format!("colord: unreadable {name}: {e}")))?;
        T::try_from(value).map_err(|e| Error(format!("colord: unexpected {name}: {e}")))
    }

    fn paths(&self, method: &str, kind: &str) -> Result<Vec<String>, Error> {
        let reply = self.call(MANAGER_PATH, COLORD, method, &(kind,))?;
        let paths: Vec<OwnedObjectPath> = reply
            .body()
            .deserialize()
            .map_err(|e| Error(format!("colord: unexpected {method} reply: {e}")))?;
        Ok(paths.into_iter().map(|p| p.as_str().to_string()).collect())
    }

    fn device(&self, path: String) -> Result<Device, Error> {
        let profiles: Vec<OwnedObjectPath> = self.get(&path, DEVICE, "Profiles")?;
        let metadata: HashMap<String, String> = self.get(&path, DEVICE, "Metadata")?;
        let serial: String = self.get(&path, DEVICE, "Serial")?;
        Ok(Device {
            connector: metadata.get("XRANDR_name").cloned(),
            serial,
            profiles: profiles
                .into_iter()
                .map(|p| p.as_str().to_string())
                .collect(),
            path,
        })
    }

    fn profile(&self, path: &str) -> Result<Profile, Error> {
        Ok(Profile {
            path: path.to_string(),
            id: self.get(path, PROFILE, "ProfileId")?,
            title: self.get(path, PROFILE, "Title")?,
            filename: self.get(path, PROFILE, "Filename")?,
        })
    }

    /// Display devices, installed display profiles and every profile they
    /// name. A device or profile that cannot be read is skipped.
    pub fn snapshot(&self) -> Result<Snapshot, Error> {
        let devices: Vec<Device> = self
            .paths("GetDevicesByKind", "display")?
            .into_iter()
            .filter_map(|path| self.device(path).ok())
            .collect();
        let mut profiles = HashMap::new();
        let installed_paths = self.paths("GetProfilesByKind", "display-device")?;
        for path in devices
            .iter()
            .flat_map(|d| d.profiles.iter())
            .chain(&installed_paths)
        {
            if !profiles.contains_key(path) {
                if let Ok(profile) = self.profile(path) {
                    profiles.insert(path.clone(), profile);
                }
            }
        }
        let installed = installed_paths
            .iter()
            .filter_map(|path| profiles.get(path).cloned())
            .collect();
        Ok(Snapshot {
            devices,
            installed,
            profiles,
        })
    }

    /// Makes the profile with id `target` the default of `device`.
    pub fn set(&self, snapshot: &Snapshot, device: &Device, target: &str) -> Result<(), Error> {
        let steps = colord::steps(target, &snapshot.associated(device), &snapshot.installed)
            .ok_or_else(|| Error(format!("colord has no display profile {target:?}")))?;
        for step in steps {
            let (method, profile) = match &step {
                Step::Add(path) => ("AddProfile", path),
                Step::MakeDefault(path) => ("MakeProfileDefault", path),
                Step::Remove(path) => ("RemoveProfile", path),
            };
            let profile = ObjectPath::try_from(profile.as_str())
                .map_err(|e| Error(format!("colord: bad profile path {profile}: {e}")))?;
            match step {
                Step::Add(_) => self.call(&device.path, DEVICE, method, &("hard", profile))?,
                _ => self.call(&device.path, DEVICE, method, &(profile,))?,
            };
        }
        Ok(())
    }
}

/// How a backend finds a display's colord device: its connector and serial.
pub type DeviceKey<'a> = &'a dyn Fn(&DisplayId) -> Option<(String, String)>;

/// Colour profiles for a backend, through colord when it answers. Without
/// colord the setting is just unavailable.
pub struct Profiles {
    colord: Option<Colord>,
}

impl Profiles {
    pub fn new(system_bus: Option<Connection>) -> Self {
        Self {
            colord: system_bus.map(Colord::new),
        }
    }

    /// colord's devices and profiles, or `None` if it is not there.
    fn read(&self) -> Option<(&Colord, Snapshot)> {
        let colord = self.colord.as_ref()?;
        Some((colord, colord.snapshot().ok()?))
    }

    fn device<'s>(snapshot: &'s Snapshot, id: &DisplayId, key: DeviceKey) -> Option<&'s Device> {
        let (connector, serial) = key(id)?;
        colord::find_device(&snapshot.devices, &connector, &serial)
    }

    /// Fills in each display's colour profiles.
    pub fn fill(&self, displays: &mut [Display], key: DeviceKey) {
        if let Some((_, snapshot)) = self.read() {
            for display in displays {
                display.color_profiles =
                    Self::device(&snapshot, &display.id, key).map(|d| snapshot.choices(d));
            }
        }
    }

    /// Whether colord knows the display `id`.
    pub fn available(&self, id: &DisplayId, key: DeviceKey) -> bool {
        self.read()
            .is_some_and(|(_, snapshot)| Self::device(&snapshot, id, key).is_some())
    }

    /// Sets the colour profile of each display in `config` that names one
    /// different from its current profile.
    pub fn apply(&self, config: &Configuration, key: DeviceKey) -> Result<(), Error> {
        let mut wanted = config
            .displays
            .iter()
            .filter_map(|entry| Some((&entry.id, entry.color_profile.as_deref()?)))
            .peekable();
        if wanted.peek().is_none() {
            return Ok(());
        }
        let (colord, snapshot) = self
            .read()
            .ok_or_else(|| Error("colour profiles need colord, which did not answer".into()))?;
        for (id, target) in wanted {
            let device = Self::device(&snapshot, id, key)
                .ok_or_else(|| Error(format!("colord knows no device for display {id}")))?;
            if snapshot.choices(device).current != target {
                colord.set(&snapshot, device, target)?;
            }
        }
        Ok(())
    }
}
