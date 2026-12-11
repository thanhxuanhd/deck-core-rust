//! The X11 side of the RandR backend: reads the screen resources and sends
//! the [`Step`]s that [`State::steps`] plans.

use std::hash::{Hash, Hasher};

use deck_core::{Capabilities, Configuration, Display, DisplayId, Setting, Support};
use deck_platform::{DisplayBackend, Error};
use x11rb::connection::{Connection as _, RequestConnection as _};
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;

use crate::colord_bus::Profiles;
use crate::edid;
use crate::randr::{refresh, Crtc, ModeInfo, Output, State, Step};

/// `CurrentTime`: let the server pick the request's time.
const CURRENT_TIME: u32 = 0;
/// EDID is at most 256 bytes for the parts read here: 64 32-bit units.
const EDID_UNITS: u32 = 64;

/// Display settings on an X11 desktop, through RandR 1.3 or later; colour
/// profiles through colord when it answers on the system bus.
pub struct X11Backend {
    connection: RustConnection,
    root: Window,
    edid_atom: Option<u32>,
    xwayland: bool,
    /// From the screen's size at connection, to keep its DPI on a resize.
    mm_per_pixel: (f64, f64),
    profiles: Profiles,
}

fn x_error(e: impl std::fmt::Display) -> Error {
    Error(format!("X11: {e}"))
}

impl X11Backend {
    /// Connects to the X server in `$DISPLAY` and checks it has RandR 1.3.
    pub fn connect() -> Result<Self, Error> {
        let (connection, screen) = RustConnection::connect(None)
            .map_err(|e| Error(format!("cannot open the X display: {e}")))?;
        let setup_screen = &connection.setup().roots[screen];
        let root = setup_screen.root;
        let mm_per_pixel = (
            ratio(
                setup_screen.width_in_millimeters,
                setup_screen.width_in_pixels,
            ),
            ratio(
                setup_screen.height_in_millimeters,
                setup_screen.height_in_pixels,
            ),
        );
        if connection
            .extension_information(randr::X11_EXTENSION_NAME)
            .map_err(x_error)?
            .is_none()
        {
            return Err(Error("the X server has no RandR extension".into()));
        }
        let version = connection
            .randr_query_version(1, 3)
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?;
        if (version.major_version, version.minor_version) < (1, 3) {
            return Err(Error(format!(
                "the X server has RandR {}.{}; 1.3 or later is needed",
                version.major_version, version.minor_version
            )));
        }
        let edid_atom = connection
            .intern_atom(true, b"EDID")
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?
            .atom;
        let xwayland = connection
            .query_extension(b"XWAYLAND")
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?
            .present;
        Ok(Self {
            connection,
            root,
            edid_atom: (edid_atom != u32::from(AtomEnum::NONE)).then_some(edid_atom),
            xwayland,
            mm_per_pixel,
            profiles: Profiles::new(zbus::blocking::Connection::system().ok()),
        })
    }

    /// Whether the server is Xwayland, where nothing can be changed.
    pub fn is_xwayland(&self) -> bool {
        self.xwayland
    }

    fn edid(&self, output: u32) -> Option<edid::Edid> {
        let atom = self.edid_atom?;
        let reply = self
            .connection
            .randr_get_output_property(output, atom, AtomEnum::ANY, 0, EDID_UNITS, false, false)
            .ok()?
            .reply()
            .ok()?;
        edid::parse(&reply.data)
    }

    /// The screen's current state.
    pub fn state(&self) -> Result<State, Error> {
        let c = &self.connection;
        let resources = c
            .randr_get_screen_resources_current(self.root)
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?;
        let stamp = resources.config_timestamp;

        let mut names = resources.names.as_slice();
        let modes = resources
            .modes
            .iter()
            .map(|m| {
                let len = usize::from(m.name_len).min(names.len());
                let (name, rest) = names.split_at(len);
                names = rest;
                let interlaced =
                    u32::from(m.mode_flags) & u32::from(randr::ModeFlag::INTERLACE) != 0;
                let double_scan =
                    u32::from(m.mode_flags) & u32::from(randr::ModeFlag::DOUBLE_SCAN) != 0;
                ModeInfo {
                    id: m.id,
                    name: String::from_utf8_lossy(name).into_owned(),
                    width: u32::from(m.width),
                    height: u32::from(m.height),
                    refresh: refresh(m.dot_clock, m.htotal, m.vtotal, interlaced, double_scan),
                    interlaced,
                    double_scan,
                }
            })
            .collect();

        let mut outputs = Vec::new();
        for &id in &resources.outputs {
            let info = c
                .randr_get_output_info(id, stamp)
                .map_err(x_error)?
                .reply()
                .map_err(x_error)?;
            let connected = info.connection == randr::Connection::CONNECTED;
            outputs.push(Output {
                id,
                name: String::from_utf8_lossy(&info.name).into_owned(),
                connected,
                crtc: info.crtc,
                size_mm: (info.mm_width > 0 && info.mm_height > 0)
                    .then_some((info.mm_width, info.mm_height)),
                modes: info.modes,
                preferred: usize::from(info.num_preferred),
                edid: if connected { self.edid(id) } else { None },
            });
        }

        let mut crtcs = Vec::new();
        for &id in &resources.crtcs {
            let info = c
                .randr_get_crtc_info(id, stamp)
                .map_err(x_error)?
                .reply()
                .map_err(x_error)?;
            crtcs.push(Crtc {
                id,
                x: i32::from(info.x),
                y: i32::from(info.y),
                width: u32::from(info.width),
                height: u32::from(info.height),
                mode: info.mode,
                rotation: u16::from(info.rotation),
                rotations: u16::from(info.rotations),
                outputs: info.outputs,
            });
        }

        let primary = c
            .randr_get_output_primary(self.root)
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?
            .output;
        let range = c
            .randr_get_screen_size_range(self.root)
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?;
        let geometry = c
            .get_geometry(self.root)
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?;

        Ok(State {
            config_timestamp: stamp,
            screen: (u32::from(geometry.width), u32::from(geometry.height)),
            mm_per_pixel: self.mm_per_pixel,
            min_screen: (u32::from(range.min_width), u32::from(range.min_height)),
            max_screen: (u32::from(range.max_width), u32::from(range.max_height)),
            primary,
            outputs,
            crtcs,
            modes,
            xwayland: self.xwayland,
        })
    }

    fn device_key(state: &State) -> impl Fn(&DisplayId) -> Option<(String, String)> + '_ {
        |id| {
            let output = state.output(id)?;
            let serial = output.edid.as_ref().map(|e| e.serial.clone());
            Some((output.name.clone(), serial.unwrap_or_default()))
        }
    }

    fn run(&self, state: &State, step: &Step) -> Result<(), Error> {
        let c = &self.connection;
        let set_crtc = |crtc: u32, x: i32, y: i32, mode: u32, rotation: u16, outputs: &[u32]| {
            let (x, y) = (to_i16(x)?, to_i16(y)?);
            let reply = c
                .randr_set_crtc_config(
                    crtc,
                    CURRENT_TIME,
                    state.config_timestamp,
                    x,
                    y,
                    mode,
                    randr::Rotation::from(rotation),
                    outputs,
                )
                .map_err(x_error)?
                .reply()
                .map_err(x_error)?;
            match reply.status {
                randr::SetConfig::SUCCESS => Ok(()),
                randr::SetConfig::INVALID_CONFIG_TIME => {
                    Err(Error("displays changed while applying; try again".into()))
                }
                status => Err(Error(format!(
                    "the X server refused to set CRTC {crtc} ({status:?})"
                ))),
            }
        };
        match step {
            Step::Disable(crtc) => set_crtc(*crtc, 0, 0, 0, crate::randr::ROTATE_0, &[]),
            Step::ScreenSize {
                width,
                height,
                mm_width,
                mm_height,
            } => c
                .randr_set_screen_size(
                    self.root,
                    to_u16(*width)?,
                    to_u16(*height)?,
                    *mm_width,
                    *mm_height,
                )
                .map_err(x_error)?
                .check()
                .map_err(|e| {
                    Error(format!(
                        "the X server refused a {width}x{height} screen: {e}"
                    ))
                }),
            Step::Crtc {
                crtc,
                x,
                y,
                mode,
                rotation,
                outputs,
            } => set_crtc(*crtc, *x, *y, *mode, *rotation, outputs),
        }
    }
}

fn ratio(mm: u16, pixels: u16) -> f64 {
    if mm == 0 || pixels == 0 {
        25.4 / 96.0
    } else {
        f64::from(mm) / f64::from(pixels)
    }
}

fn to_i16(value: i32) -> Result<i16, Error> {
    i16::try_from(value).map_err(|_| Error(format!("position {value} is out of X11's range")))
}

fn to_u16(value: u32) -> Result<u16, Error> {
    u16::try_from(value).map_err(|_| Error(format!("size {value} is out of X11's range")))
}

impl DisplayBackend for X11Backend {
    fn displays(&self) -> Result<Vec<Display>, Error> {
        let state = self.state()?;
        let mut displays = state.displays();
        if !self.xwayland {
            self.profiles.fill(&mut displays, &Self::device_key(&state));
        }
        Ok(displays)
    }

    fn capabilities(&self, id: &DisplayId) -> Result<Capabilities, Error> {
        let state = self.state()?;
        let mut caps = state
            .capabilities(id)
            .ok_or_else(|| Error(format!("display {id} is not connected")))?;
        if !self.xwayland && self.profiles.available(id, &Self::device_key(&state)) {
            caps.set(Setting::ColorProfile, Support::Supported);
        }
        Ok(caps)
    }

    /// The screen resources' timestamps: the server raises one on every
    /// change and the other on plugging and unplugging. One round trip that
    /// does not probe the hardware.
    fn fingerprint(&self) -> Option<u64> {
        let resources = self
            .connection
            .randr_get_screen_resources_current(self.root)
            .ok()?
            .reply()
            .ok()?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (resources.timestamp, resources.config_timestamp).hash(&mut hasher);
        Some(hasher.finish())
    }

    /// Sends the planned steps with the server grabbed, so other clients do
    /// not see the half-changed layout. Colour profiles are set last, through
    /// colord.
    fn apply(&mut self, config: &Configuration) -> Result<(), Error> {
        let state = self.state()?;
        let steps = state.steps(config).map_err(Error)?;
        if !steps.is_empty() {
            self.connection.grab_server().map_err(x_error)?;
            let result = steps.iter().try_for_each(|step| self.run(&state, step));
            let ungrab = self
                .connection
                .ungrab_server()
                .map_err(x_error)
                .and_then(|_| self.connection.flush().map_err(x_error));
            result?;
            ungrab?;
        }
        let key = Self::device_key(&state);
        self.profiles.apply(config, &key)
    }
}
