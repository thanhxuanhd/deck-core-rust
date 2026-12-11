//! The D-Bus side of the GNOME backend: `GetCurrentState` and
//! `ApplyMonitorsConfig` on `org.gnome.Mutter.DisplayConfig`.

use std::collections::HashMap;

use deck_core::{Capabilities, Configuration, Display, DisplayId, Setting, Support};
use deck_platform::{DisplayBackend, Error};
use zbus::blocking::Connection;
use zbus::zvariant::{OwnedValue, Value};

use crate::colord_bus::Profiles;
use crate::mutter::{
    LayoutMode, LogicalMonitor, LogicalMonitorConfig, Monitor, MonitorSpec, RawMode, State,
};

pub const BUS_NAME: &str = "org.gnome.Mutter.DisplayConfig";
pub const OBJECT_PATH: &str = "/org/gnome/Mutter/DisplayConfig";
const INTERFACE: &str = BUS_NAME;

/// `ApplyMonitorsConfig` methods.
const METHOD_VERIFY: u32 = 0;
/// Applied until changed, but not saved: GNOME's own "persistent" method
/// asks the user to confirm in a GNOME Shell dialog, which would compete with
/// deck's own Keep / Revert. See docs/plan.md, L2.
const METHOD_TEMPORARY: u32 = 1;

type Properties = HashMap<String, OwnedValue>;
type RawSpec = (String, String, String, String);
type RawModeTuple = (String, i32, i32, f64, f64, Vec<f64>, Properties);
type RawMonitor = (RawSpec, Vec<RawModeTuple>, Properties);
type RawLogical = (i32, i32, f64, u32, bool, Vec<RawSpec>, Properties);
type CurrentState = (u32, Vec<RawMonitor>, Vec<RawLogical>, Properties);

type ApplyMonitor<'a> = (String, String, HashMap<&'a str, Value<'a>>);
type ApplyLogical<'a> = (i32, i32, f64, u32, bool, Vec<ApplyMonitor<'a>>);

/// Display settings on GNOME (Wayland), through Mutter; colour profiles
/// through colord when it answers on the system bus.
pub struct GnomeBackend {
    connection: Connection,
    profiles: Profiles,
}

impl GnomeBackend {
    /// Connects to the session bus and checks that Mutter answers.
    pub fn connect() -> Result<Self, Error> {
        let connection = Connection::session()
            .map_err(|e| Error(format!("cannot reach the session D-Bus: {e}")))?;
        // Without colord the colour profile setting is just unavailable.
        let colord = Connection::system().ok();
        let backend = Self::with_connections(connection, colord);
        backend
            .state()
            .map_err(|e| Error(format!("GNOME's display service did not answer ({e})")))?;
        Ok(backend)
    }

    /// Uses existing connections, such as ones to test servers: one to
    /// Mutter and, if colour profiles are wanted, one to colord.
    pub fn with_connections(mutter: Connection, colord: Option<Connection>) -> Self {
        Self {
            connection: mutter,
            profiles: Profiles::new(colord),
        }
    }

    /// How colord's devices are found: by connector and serial.
    fn device_key(state: &State) -> impl Fn(&DisplayId) -> Option<(String, String)> + '_ {
        |id| {
            let spec = state.spec(id)?;
            Some((spec.connector.clone(), spec.serial.clone()))
        }
    }

    /// Mutter's current state.
    pub fn state(&self) -> Result<State, Error> {
        let reply = self
            .connection
            .call_method(
                Some(BUS_NAME),
                OBJECT_PATH,
                Some(INTERFACE),
                "GetCurrentState",
                &(),
            )
            .map_err(|e| Error(error_text(e)))?;
        let body: CurrentState = reply
            .body()
            .deserialize()
            .map_err(|e| Error(format!("unexpected GetCurrentState reply: {e}")))?;
        Ok(parse(body))
    }

    fn send(
        &self,
        state: &State,
        method: u32,
        planned: &[LogicalMonitorConfig],
    ) -> Result<(), Error> {
        let logical: Vec<ApplyLogical> = planned
            .iter()
            .map(|lm| {
                let monitors = lm
                    .monitors
                    .iter()
                    .map(|m| {
                        let mut properties = HashMap::new();
                        if let Some(on) = m.underscanning {
                            properties.insert("underscanning", Value::from(on));
                        }
                        if let Some(mode) = m.color_mode {
                            properties.insert("color-mode", Value::from(mode));
                        }
                        (m.connector.clone(), m.mode_id.clone(), properties)
                    })
                    .collect();
                (lm.x, lm.y, lm.scale, lm.transform, lm.primary, monitors)
            })
            .collect();
        let mut properties: HashMap<&str, Value> = HashMap::new();
        if state.layout_mode_changeable {
            // Left out, Mutter would use its default layout mode, which need
            // not be the current one.
            properties.insert("layout-mode", Value::from(state.layout_mode.raw()));
        }
        self.connection
            .call_method(
                Some(BUS_NAME),
                OBJECT_PATH,
                Some(INTERFACE),
                "ApplyMonitorsConfig",
                &(state.serial, method, logical, properties),
            )
            .map_err(|e| Error(error_text(e)))?;
        Ok(())
    }
}

impl DisplayBackend for GnomeBackend {
    fn displays(&self) -> Result<Vec<Display>, Error> {
        let state = self.state()?;
        let mut displays = state.displays();
        self.profiles.fill(&mut displays, &Self::device_key(&state));
        Ok(displays)
    }

    fn capabilities(&self, id: &DisplayId) -> Result<Capabilities, Error> {
        let state = self.state()?;
        let mut caps = state
            .capabilities(id)
            .ok_or_else(|| Error(format!("display {id} is not connected")))?;
        if self.profiles.available(id, &Self::device_key(&state)) {
            caps.set(Setting::ColorProfile, Support::Supported);
        }
        Ok(caps)
    }

    /// Mutter's configuration serial, which it raises on every change,
    /// plugging and unplugging included. One D-Bus round trip.
    fn fingerprint(&self) -> Option<u64> {
        let reply = self
            .connection
            .call_method(
                Some(BUS_NAME),
                OBJECT_PATH,
                Some(INTERFACE),
                "GetCurrentState",
                &(),
            )
            .ok()?;
        let body: CurrentState = reply.body().deserialize().ok()?;
        Some(u64::from(body.0))
    }

    /// Asks Mutter to verify the whole layout first, so nothing changes if
    /// it refuses, then applies it. Mutter is left alone when the layout
    /// would not change, as for a colour profile alone. Colour profiles are
    /// set last, through colord.
    fn apply(&mut self, config: &Configuration) -> Result<(), Error> {
        let state = self.state()?;
        let planned = state.plan(config).map_err(Error)?;
        let unchanged = state.plan(&Configuration::default()).map_err(Error)?;
        if planned != unchanged {
            self.send(&state, METHOD_VERIFY, &planned)
                .map_err(|e| Error(format!("GNOME refused the change: {e}")))?;
            self.send(&state, METHOD_TEMPORARY, &planned)?;
        }
        let key = Self::device_key(&state);
        self.profiles.apply(config, &key)
    }
}

/// A D-Bus error as text, with the service's own message first.
pub(crate) fn error_text(error: zbus::Error) -> String {
    match error {
        zbus::Error::MethodError(name, Some(message), _) => format!("{message} ({name})"),
        other => other.to_string(),
    }
}

fn spec((connector, vendor, product, serial): RawSpec) -> MonitorSpec {
    MonitorSpec {
        connector,
        vendor,
        product,
        serial,
    }
}

fn get<'a, T>(properties: &'a Properties, key: &str) -> Option<T>
where
    T: TryFrom<&'a Value<'a>>,
{
    let value: &'a Value<'a> = properties.get(key)?;
    T::try_from(value).ok()
}

fn flag(properties: &Properties, key: &str) -> bool {
    get::<bool>(properties, key).unwrap_or(false)
}

/// Turns the D-Bus reply into plain data. Unknown properties are ignored and
/// missing ones take Mutter's documented defaults.
fn parse((serial, monitors, logical_monitors, properties): CurrentState) -> State {
    let monitors = monitors
        .into_iter()
        .map(|(raw_spec, modes, props)| {
            let width = get::<i32>(&props, "width-mm").unwrap_or(0);
            let height = get::<i32>(&props, "height-mm").unwrap_or(0);
            Monitor {
                spec: spec(raw_spec),
                modes: modes
                    .into_iter()
                    .map(
                        |(id, width, height, refresh, preferred_scale, supported_scales, p)| {
                            RawMode {
                                id,
                                width,
                                height,
                                refresh,
                                preferred_scale,
                                supported_scales,
                                is_current: flag(&p, "is-current"),
                                is_preferred: flag(&p, "is-preferred"),
                                is_interlaced: flag(&p, "is-interlaced"),
                                is_variable: get::<&str>(&p, "refresh-rate-mode")
                                    == Some("variable"),
                            }
                        },
                    )
                    .collect(),
                display_name: get::<&str>(&props, "display-name").map(str::to_string),
                is_builtin: flag(&props, "is-builtin"),
                size_mm: (width > 0 && height > 0).then_some((width, height)),
                underscanning: get::<bool>(&props, "is-underscanning"),
                color_mode: get::<u32>(&props, "color-mode"),
            }
        })
        .collect();
    let logical_monitors = logical_monitors
        .into_iter()
        .map(
            |(x, y, scale, transform, primary, specs, _)| LogicalMonitor {
                x,
                y,
                scale,
                transform,
                primary,
                monitors: specs.into_iter().map(spec).collect(),
            },
        )
        .collect();
    State {
        serial,
        monitors,
        logical_monitors,
        layout_mode: get::<u32>(&properties, "layout-mode")
            .map(LayoutMode::from_raw)
            .unwrap_or_default(),
        layout_mode_changeable: flag(&properties, "supports-changing-layout-mode"),
        global_scale_required: flag(&properties, "global-scale-required"),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    use deck_core::{Change, Rotation};
    use deck_platform::{PendingApply, REVERT_AFTER};
    use zbus::blocking::connection::Builder;

    use super::*;
    use crate::mutter::tests::two_monitors;
    use crate::{colord, colord_bus};
    use zbus::zvariant::OwnedObjectPath;

    /// `ApplyMonitorsConfig` as the fake receives it.
    type Received = Vec<(i32, i32, f64, u32, bool, Vec<(String, String, Properties)>)>;
    type Applied = (u32, u32, Received, Properties);

    fn owned(value: Value) -> OwnedValue {
        value.try_to_owned().unwrap()
    }

    fn raw_spec(spec: &MonitorSpec) -> RawSpec {
        (
            spec.connector.clone(),
            spec.vendor.clone(),
            spec.product.clone(),
            spec.serial.clone(),
        )
    }

    /// The reply Mutter would send for `state`.
    fn reply(state: &State) -> CurrentState {
        let monitors = state
            .monitors
            .iter()
            .map(|m| {
                let modes = m
                    .modes
                    .iter()
                    .map(|mode| {
                        let mut p = Properties::new();
                        for (key, on) in [
                            ("is-current", mode.is_current),
                            ("is-preferred", mode.is_preferred),
                            ("is-interlaced", mode.is_interlaced),
                        ] {
                            if on {
                                p.insert(key.into(), owned(Value::from(true)));
                            }
                        }
                        if mode.is_variable {
                            p.insert("refresh-rate-mode".into(), owned(Value::from("variable")));
                        }
                        (
                            mode.id.clone(),
                            mode.width,
                            mode.height,
                            mode.refresh,
                            mode.preferred_scale,
                            mode.supported_scales.clone(),
                            p,
                        )
                    })
                    .collect();
                let mut p = Properties::new();
                if let Some(name) = &m.display_name {
                    p.insert("display-name".into(), owned(Value::from(name.as_str())));
                }
                if m.is_builtin {
                    p.insert("is-builtin".into(), owned(Value::from(true)));
                }
                if let Some((w, h)) = m.size_mm {
                    p.insert("width-mm".into(), owned(Value::from(w)));
                    p.insert("height-mm".into(), owned(Value::from(h)));
                }
                if let Some(on) = m.underscanning {
                    p.insert("is-underscanning".into(), owned(Value::from(on)));
                }
                if let Some(mode) = m.color_mode {
                    p.insert("color-mode".into(), owned(Value::from(mode)));
                }
                (raw_spec(&m.spec), modes, p)
            })
            .collect();
        let logical = state
            .logical_monitors
            .iter()
            .map(|lm| {
                (
                    lm.x,
                    lm.y,
                    lm.scale,
                    lm.transform,
                    lm.primary,
                    lm.monitors.iter().map(raw_spec).collect(),
                    Properties::new(),
                )
            })
            .collect();
        let mut p = Properties::new();
        p.insert(
            "layout-mode".into(),
            owned(Value::from(state.layout_mode.raw())),
        );
        if state.layout_mode_changeable {
            p.insert(
                "supports-changing-layout-mode".into(),
                owned(Value::from(true)),
            );
        }
        if state.global_scale_required {
            p.insert("global-scale-required".into(), owned(Value::from(true)));
        }
        (state.serial, monitors, logical, p)
    }

    /// Stands in for Mutter: answers from a [`State`], records every
    /// `ApplyMonitorsConfig` call and, for a temporary one, takes on the new
    /// layout and raises the serial.
    struct FakeMutter {
        state: Arc<Mutex<State>>,
        applied: Arc<Mutex<Vec<Applied>>>,
        refuse: Arc<Mutex<Option<String>>>,
    }

    #[zbus::interface(name = "org.gnome.Mutter.DisplayConfig")]
    impl FakeMutter {
        fn get_current_state(&self) -> CurrentState {
            reply(&self.state.lock().unwrap())
        }

        fn apply_monitors_config(
            &self,
            serial: u32,
            method: u32,
            logical: Received,
            properties: Properties,
        ) -> zbus::fdo::Result<()> {
            self.applied
                .lock()
                .unwrap()
                .push((serial, method, logical.clone(), properties));
            let mut state = self.state.lock().unwrap();
            if serial != state.serial {
                return Err(zbus::fdo::Error::AccessDenied(
                    "The requested configuration is based on stale information".into(),
                ));
            }
            if let Some(message) = self.refuse.lock().unwrap().clone() {
                return Err(zbus::fdo::Error::InvalidArgs(message));
            }
            if method == METHOD_TEMPORARY {
                let mut next = Vec::new();
                for (x, y, scale, transform, primary, monitors) in logical {
                    let mut specs = Vec::new();
                    for (connector, mode_id, _) in monitors {
                        let monitor = state
                            .monitors
                            .iter_mut()
                            .find(|m| m.spec.connector == connector)
                            .unwrap();
                        for mode in &mut monitor.modes {
                            mode.is_current = mode.id == mode_id;
                        }
                        specs.push(monitor.spec.clone());
                    }
                    next.push(LogicalMonitor {
                        x,
                        y,
                        scale,
                        transform,
                        primary,
                        monitors: specs,
                    });
                }
                state.logical_monitors = next;
                state.serial += 1;
            }
            Ok(())
        }
    }

    struct Fixture {
        backend: GnomeBackend,
        state: Arc<Mutex<State>>,
        applied: Arc<Mutex<Vec<Applied>>>,
        refuse: Arc<Mutex<Option<String>>>,
        /// Profile paths per colord device path, the default first.
        associations: Associations,
        /// colord calls, as "Method path".
        colord_calls: Arc<Mutex<Vec<String>>>,
        _servers: Vec<Connection>,
    }

    type Associations = Arc<Mutex<HashMap<String, Vec<OwnedObjectPath>>>>;

    const DEVICES: &str = "/org/freedesktop/ColorManager/devices";
    const PROFILES: &str = "/org/freedesktop/ColorManager/profiles";

    fn object(path: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(path.to_string()).unwrap()
    }

    /// A client and a server connection joined by a socket pair. `serve`
    /// adds the server's objects before it starts answering.
    // `unix_stream` with a std stream is deprecated only in favour of an
    // async-io stream, which would need another dependency just for tests.
    #[allow(deprecated)]
    fn p2p(serve: impl FnOnce(Builder) -> Builder + Send + 'static) -> (Connection, Connection) {
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let guid = zbus::Guid::generate();
        let server = std::thread::spawn(move || {
            serve(Builder::unix_stream(server_end).server(guid).unwrap().p2p())
                .build()
                .unwrap()
        });
        let client = Builder::unix_stream(client_end).p2p().build().unwrap();
        (client, server.join().unwrap())
    }

    struct FakeManager {
        devices: Vec<OwnedObjectPath>,
        profiles: Vec<OwnedObjectPath>,
    }

    #[zbus::interface(name = "org.freedesktop.ColorManager")]
    impl FakeManager {
        fn get_devices_by_kind(&self, kind: String) -> Vec<OwnedObjectPath> {
            if kind == "display" {
                self.devices.clone()
            } else {
                Vec::new()
            }
        }

        fn get_profiles_by_kind(&self, kind: String) -> Vec<OwnedObjectPath> {
            if kind == "display-device" {
                self.profiles.clone()
            } else {
                Vec::new()
            }
        }
    }

    struct FakeDevice {
        path: String,
        connector: Option<String>,
        serial: String,
        associations: Associations,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl FakeDevice {
        fn record(&self, method: &str, profile: &OwnedObjectPath) {
            let entry = format!("{method} {}", profile.as_str());
            self.calls.lock().unwrap().push(entry);
        }
    }

    #[zbus::interface(name = "org.freedesktop.ColorManager.Device")]
    impl FakeDevice {
        #[zbus(property)]
        fn profiles(&self) -> Vec<OwnedObjectPath> {
            self.associations.lock().unwrap()[&self.path].clone()
        }

        #[zbus(property)]
        fn metadata(&self) -> HashMap<String, String> {
            self.connector
                .iter()
                .map(|c| ("XRANDR_name".to_string(), c.clone()))
                .collect()
        }

        #[zbus(property)]
        fn serial(&self) -> String {
            self.serial.clone()
        }

        fn add_profile(&self, relation: String, profile: OwnedObjectPath) {
            assert_eq!(relation, "hard");
            self.record("AddProfile", &profile);
            let mut all = self.associations.lock().unwrap();
            all.get_mut(&self.path).unwrap().push(profile);
        }

        fn make_profile_default(&self, profile: OwnedObjectPath) -> zbus::fdo::Result<()> {
            self.record("MakeProfileDefault", &profile);
            let mut all = self.associations.lock().unwrap();
            let list = all.get_mut(&self.path).unwrap();
            let index = list
                .iter()
                .position(|p| *p == profile)
                .ok_or_else(|| zbus::fdo::Error::Failed("not associated".into()))?;
            let profile = list.remove(index);
            list.insert(0, profile);
            Ok(())
        }

        fn remove_profile(&self, profile: OwnedObjectPath) {
            self.record("RemoveProfile", &profile);
            let mut all = self.associations.lock().unwrap();
            all.get_mut(&self.path).unwrap().retain(|p| *p != profile);
        }
    }

    struct FakeProfile {
        id: String,
        title: String,
    }

    #[zbus::interface(name = "org.freedesktop.ColorManager.Profile")]
    impl FakeProfile {
        #[zbus(property)]
        fn profile_id(&self) -> String {
            self.id.clone()
        }

        #[zbus(property)]
        fn title(&self) -> String {
            self.title.clone()
        }

        #[zbus(property)]
        fn filename(&self) -> String {
            format!("/usr/share/color/icc/{}.icc", self.id)
        }
    }

    fn fixture() -> Fixture {
        fixture_with(false)
    }

    /// Mutter with [`two_monitors`] and, with `colord`, a colord that knows
    /// both: the big one by connector, with its EDID profile; the portable
    /// one only by serial, with no profile. sRGB is installed too.
    fn fixture_with(colord: bool) -> Fixture {
        let state = Arc::new(Mutex::new(two_monitors()));
        let applied = Arc::new(Mutex::new(Vec::new()));
        let refuse = Arc::new(Mutex::new(None));
        let fake = FakeMutter {
            state: state.clone(),
            applied: applied.clone(),
            refuse: refuse.clone(),
        };
        let (client, server) = p2p(move |b| b.serve_at(OBJECT_PATH, fake).unwrap());
        let mut servers = vec![server];

        let associations: Associations = Arc::new(Mutex::new(HashMap::new()));
        let colord_calls = Arc::new(Mutex::new(Vec::new()));
        let colord_client = colord.then(|| {
            let big = format!("{DEVICES}/xrandr_big");
            let portable = format!("{DEVICES}/xrandr_portable");
            let edid = object(&format!("{PROFILES}/icc_edid"));
            let srgb = object(&format!("{PROFILES}/icc_srgb"));
            associations.lock().unwrap().extend([
                (big.clone(), vec![edid.clone()]),
                (portable.clone(), vec![]),
            ]);
            let device = |path: &String, connector: Option<&str>, serial: &str| FakeDevice {
                path: path.clone(),
                connector: connector.map(Into::into),
                serial: serial.into(),
                associations: associations.clone(),
                calls: colord_calls.clone(),
            };
            let big_device = device(&big, Some("DP-1"), "1234");
            let portable_device = device(&portable, None, "5678");
            let manager = FakeManager {
                devices: vec![object(&big), object(&portable)],
                profiles: vec![edid.clone(), srgb.clone()],
            };
            let (client, server) = p2p(move |b| {
                b.serve_at(colord_bus::MANAGER_PATH, manager)
                    .unwrap()
                    .serve_at(object(&big).into_inner(), big_device)
                    .unwrap()
                    .serve_at(object(&portable).into_inner(), portable_device)
                    .unwrap()
                    .serve_at(
                        edid.into_inner(),
                        FakeProfile {
                            id: "icc-edid".into(),
                            title: "Big 27\" (EDID)".into(),
                        },
                    )
                    .unwrap()
                    .serve_at(
                        srgb.into_inner(),
                        FakeProfile {
                            id: "icc-srgb".into(),
                            title: "sRGB".into(),
                        },
                    )
                    .unwrap()
            });
            servers.push(server);
            client
        });
        Fixture {
            backend: GnomeBackend::with_connections(client, colord_client),
            state,
            applied,
            refuse,
            associations,
            colord_calls,
            _servers: servers,
        }
    }

    #[test]
    fn reads_colour_profiles_from_colord() {
        let f = fixture_with(true);
        let displays = f.backend.displays().unwrap();
        let big = displays[0].color_profiles.clone().unwrap();
        assert_eq!(big.current, "icc-edid");
        let ids: Vec<_> = big.offered.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["none", "icc-edid", "icc-srgb"]);
        assert_eq!(big.get("icc-edid").unwrap().name, "Big 27\" (EDID)");
        // Found by serial alone, with nothing associated.
        let portable = displays[1].color_profiles.clone().unwrap();
        assert_eq!(portable.current, colord::NONE);
        let caps = f.backend.capabilities(&displays[1].id).unwrap();
        assert!(caps.color_profile.is_available());
        // Without colord the setting is not offered.
        let plain = fixture();
        assert_eq!(plain.backend.displays().unwrap()[0].color_profiles, None);
        let caps = plain.backend.capabilities(&displays[1].id).unwrap();
        assert!(!caps.color_profile.is_available());
    }

    #[test]
    fn safe_apply_switches_a_profile_and_reverts_it() {
        let mut f = fixture_with(true);
        let before = f.backend.snapshot().unwrap();
        let mut target = before.clone();
        target.displays[1].color_profile = Some("icc-srgb".into());
        let pending = PendingApply::start(&mut f.backend, &target, REVERT_AFTER).unwrap();
        let portable = format!("{DEVICES}/xrandr_portable");
        let srgb = format!("{PROFILES}/icc_srgb");
        assert_eq!(
            f.associations.lock().unwrap()[&portable],
            vec![object(&srgb)]
        );
        assert_eq!(
            f.backend.displays().unwrap()[1]
                .color_profiles
                .as_ref()
                .unwrap()
                .current,
            "icc-srgb"
        );

        pending.revert(&mut f.backend).unwrap();
        assert_eq!(f.backend.snapshot().unwrap(), before);
        assert!(f.associations.lock().unwrap()[&portable].is_empty());
        assert_eq!(
            *f.colord_calls.lock().unwrap(),
            [
                format!("AddProfile {srgb}"),
                format!("MakeProfileDefault {srgb}"),
                format!("RemoveProfile {srgb}"),
            ]
        );
        // A profile change alone never reaches Mutter.
        assert!(f.applied.lock().unwrap().is_empty());
    }

    #[test]
    fn none_removes_a_profile_and_choosing_it_adds_it_back() {
        let mut f = fixture_with(true);
        let mut target = f.backend.snapshot().unwrap();
        target.displays[0].color_profile = Some(colord::NONE.into());
        f.backend.apply(&target).unwrap();
        // icc-edid is installed, so going back adds it and makes it default.
        target.displays[0].color_profile = Some("icc-edid".into());
        f.backend.apply(&target).unwrap();
        let big = format!("{DEVICES}/xrandr_big");
        let edid = format!("{PROFILES}/icc_edid");
        assert_eq!(f.associations.lock().unwrap()[&big], vec![object(&edid)]);
        assert_eq!(
            f.colord_calls.lock().unwrap()[0],
            format!("RemoveProfile {edid}")
        );
    }

    #[test]
    fn reads_displays_over_dbus() {
        let f = fixture();
        assert_eq!(f.backend.state().unwrap(), two_monitors());
        let displays = f.backend.displays().unwrap();
        assert_eq!(displays, two_monitors().displays());
        assert_eq!(f.backend.fingerprint(), Some(7));
        let caps = f.backend.capabilities(&displays[1].id).unwrap();
        assert!(caps.rotation.is_available());
        let gone = DisplayId::new("gnome", "gone");
        assert!(f.backend.capabilities(&gone).is_err());
    }

    #[test]
    fn apply_verifies_then_applies_temporarily() {
        let mut f = fixture();
        let displays = f.backend.displays().unwrap();
        let config = Configuration::from_displays(&displays)
            .unwrap()
            .with_change(
                &Change {
                    id: displays[0].id.clone(),
                    mode: None,
                    rotation: None,
                    desktop_scale: Some(2.0),
                    color_profile: None,
                },
                &displays[0],
                &f.backend.capabilities(&displays[0].id).unwrap(),
            )
            .unwrap();
        f.backend.apply(&config).unwrap();

        let applied = f.applied.lock().unwrap().clone();
        assert_eq!(applied.len(), 2);
        assert_eq!((applied[0].0, applied[0].1), (7, METHOD_VERIFY));
        assert_eq!((applied[1].0, applied[1].1), (7, METHOD_TEMPORARY));
        let logical = &applied[1].2;
        assert_eq!((logical[0].0, logical[0].1, logical[0].2), (0, 0, 2.0));
        assert_eq!(logical[0].5[0].0, "DP-1");
        assert_eq!(logical[0].5[0].1, "3840x2160@60");
        assert_eq!(logical[1].0, 1920);
        assert_eq!(logical[1].3, 1);
        let props = &applied[1].3;
        assert_eq!(u32::try_from(&props["layout-mode"] as &Value).unwrap(), 1);
        let monitor = &logical[1].5[0].2;
        assert!(!bool::try_from(&monitor["underscanning"] as &Value).unwrap());
        assert!(!logical[1].5[0].2.contains_key("color-mode"));

        let now = f.backend.displays().unwrap();
        assert_eq!(now[0].desktop_scale.as_ref().unwrap().current, 2.0);
        assert_eq!(f.backend.fingerprint(), Some(8));
    }

    #[test]
    fn a_refused_verify_changes_nothing() {
        let mut f = fixture();
        *f.refuse.lock().unwrap() = Some("Logical monitors not adjacent".into());
        let mut config = f.backend.snapshot().unwrap();
        config.displays[1].rotation = Rotation::Deg0;
        let error = f.backend.apply(&config).unwrap_err();
        assert!(error.0.contains("GNOME refused the change"), "{error}");
        assert!(error.0.contains("Logical monitors not adjacent"), "{error}");
        let applied = f.applied.lock().unwrap();
        assert_eq!(applied.len(), 1);
        assert_eq!(applied[0].1, METHOD_VERIFY);
    }

    #[test]
    fn an_unchanged_layout_is_not_sent() {
        let mut f = fixture();
        let config = f.backend.snapshot().unwrap();
        f.backend.apply(&config).unwrap();
        assert!(f.applied.lock().unwrap().is_empty());
    }

    #[test]
    fn safe_apply_reverts_over_dbus() {
        let mut f = fixture();
        let before = f.backend.snapshot().unwrap();
        let mut target = before.clone();
        target.displays[1].rotation = Rotation::Deg0;
        let pending = PendingApply::start(&mut f.backend, &target, REVERT_AFTER).unwrap();
        assert_eq!(f.backend.displays().unwrap()[1].rotation, Rotation::Deg0);
        pending.revert(&mut f.backend).unwrap();
        assert_eq!(f.backend.snapshot().unwrap(), before);
        let state = f.state.lock().unwrap();
        assert_eq!(state.logical_monitors, two_monitors().logical_monitors);
        assert_eq!(state.serial, 9);
    }
}
