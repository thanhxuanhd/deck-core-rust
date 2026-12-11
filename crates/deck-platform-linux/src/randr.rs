//! X11 display settings as RandR (1.3+) reports them, and the requests that
//! change them. No OS calls here.
//!
//! RandR describes **outputs** (connectors, each with a list of mode IDs and
//! an EDID), **CRTCs** (scan-out engines placed on the screen, each showing
//! one mode with one rotation on one or more outputs) and the **screen**, the
//! rectangle every CRTC must fit in. Each connected output shown by a CRTC
//! becomes one [`Display`].
//!
//! RandR has no per-output scale (X11 has one DPI for the whole screen), so
//! scale is not offered. Under Xwayland, RandR only reports what the Wayland
//! compositor shows; changes there go through the compositor, so nothing is
//! offered at all.

use deck_core::{
    Capabilities, Configuration, Display, DisplayId, Mode, Rotation, Setting, Support,
};

use crate::edid::Edid;
use crate::layout::relayout;

/// Prefix of every [`DisplayId`] this backend makes.
pub const ID_PREFIX: &str = "x11";

/// RandR rotation bits. RandR turns **counter-clockwise**, the core
/// clockwise, so the core's 90° is RandR's 270°.
pub const ROTATE_0: u16 = 1;
pub const ROTATE_90: u16 = 2;
pub const ROTATE_180: u16 = 4;
pub const ROTATE_270: u16 = 8;
const ROTATIONS: u16 = ROTATE_0 | ROTATE_90 | ROTATE_180 | ROTATE_270;

/// One entry of the screen's mode list.
#[derive(Debug, Clone, PartialEq)]
pub struct ModeInfo {
    pub id: u32,
    pub name: String,
    /// Pixels, unrotated.
    pub width: u32,
    pub height: u32,
    /// Hz, from the timings ([`refresh`]).
    pub refresh: f64,
    pub interlaced: bool,
    pub double_scan: bool,
}

/// The refresh rate of a mode's timings, as `xrandr` works it out.
pub fn refresh(
    dot_clock: u32,
    htotal: u16,
    vtotal: u16,
    interlaced: bool,
    double_scan: bool,
) -> f64 {
    let mut lines = f64::from(vtotal);
    if double_scan {
        lines *= 2.0;
    }
    if interlaced {
        lines /= 2.0;
    }
    let per_frame = f64::from(htotal) * lines;
    if per_frame == 0.0 {
        0.0
    } else {
        f64::from(dot_clock) / per_frame
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub id: u32,
    /// The connector, such as `DP-1`.
    pub name: String,
    pub connected: bool,
    /// The CRTC showing it; 0 when it is off.
    pub crtc: u32,
    /// When both are above zero.
    pub size_mm: Option<(u32, u32)>,
    /// IDs into [`State::modes`]; the first `preferred` are preferred.
    pub modes: Vec<u32>,
    pub preferred: usize,
    pub edid: Option<Edid>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Crtc {
    pub id: u32,
    pub x: i32,
    pub y: i32,
    /// Size on the screen: rotated.
    pub width: u32,
    pub height: u32,
    /// 0 when the CRTC is off.
    pub mode: u32,
    /// Rotation and reflection bits in use.
    pub rotation: u16,
    /// Rotation and reflection bits it supports.
    pub rotations: u16,
    pub outputs: Vec<u32>,
}

/// Everything read for one listing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct State {
    /// The screen resources' configuration timestamp; requests based on an
    /// older one are refused.
    pub config_timestamp: u32,
    pub screen: (u32, u32),
    /// Millimetres per pixel of the screen, to keep its DPI on a resize.
    pub mm_per_pixel: (f64, f64),
    pub min_screen: (u32, u32),
    pub max_screen: (u32, u32),
    /// The primary output; 0 when none is set.
    pub primary: u32,
    pub outputs: Vec<Output>,
    pub crtcs: Vec<Crtc>,
    pub modes: Vec<ModeInfo>,
    /// The server is Xwayland, which cannot change displays.
    pub xwayland: bool,
}

/// One request of a change, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Turn a CRTC off, so the screen can shrink past it.
    Disable(u32),
    /// `RRSetScreenSize`.
    ScreenSize {
        width: u32,
        height: u32,
        mm_width: u32,
        mm_height: u32,
    },
    /// `RRSetCrtcConfig`.
    Crtc {
        crtc: u32,
        x: i32,
        y: i32,
        mode: u32,
        rotation: u16,
        outputs: Vec<u32>,
    },
}

pub fn rotation(bits: u16) -> Rotation {
    match bits & ROTATIONS {
        ROTATE_90 => Rotation::Deg270,
        ROTATE_180 => Rotation::Deg180,
        ROTATE_270 => Rotation::Deg90,
        _ => Rotation::Deg0,
    }
}

/// `rotation` as RandR bits, keeping the reflection bits of `current`.
pub fn rotation_bits(current: u16, rotation: Rotation) -> u16 {
    let turn = match rotation {
        Rotation::Deg0 => ROTATE_0,
        Rotation::Deg90 => ROTATE_270,
        Rotation::Deg180 => ROTATE_180,
        Rotation::Deg270 => ROTATE_90,
    };
    (current & !ROTATIONS) | turn
}

fn to_mode(info: &ModeInfo) -> Mode {
    let (width, height) = (info.width as usize, info.height as usize);
    Mode {
        width,
        height,
        pixel_width: width,
        pixel_height: height,
        refresh_hz: info.refresh,
    }
}

fn rotated(width: u32, height: u32, bits: u16) -> (u32, u32) {
    if bits & (ROTATE_90 | ROTATE_270) != 0 {
        (height, width)
    } else {
        (width, height)
    }
}

pub fn name(output: &Output) -> String {
    output
        .edid
        .as_ref()
        .and_then(|e| e.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| output.name.clone())
}

impl State {
    fn mode(&self, id: u32) -> Option<&ModeInfo> {
        self.modes.iter().find(|m| m.id == id)
    }

    fn crtc(&self, id: u32) -> Option<&Crtc> {
        (id != 0).then(|| self.crtcs.iter().find(|c| c.id == id))?
    }

    /// The CRTC showing `output`, if it is connected and on.
    fn crtc_of(&self, output: &Output) -> Option<&Crtc> {
        if !output.connected {
            return None;
        }
        self.crtc(output.crtc).filter(|c| c.mode != 0)
    }

    /// Modes worth offering on `output`: not interlaced or double-scanned.
    /// The current mode is always kept, so a snapshot can be restored.
    fn offered<'a>(&'a self, output: &'a Output) -> impl Iterator<Item = &'a ModeInfo> + 'a {
        let current = self.crtc_of(output).map(|c| c.mode);
        output
            .modes
            .iter()
            .filter_map(|&id| self.mode(id))
            .filter(move |m| Some(m.id) == current || (!m.interlaced && !m.double_scan))
    }

    /// The output's modes for the core: the server's order (preferred
    /// first), repeats removed.
    pub fn modes_of(&self, output: &Output) -> Vec<Mode> {
        let mut modes: Vec<Mode> = Vec::new();
        for info in self.offered(output) {
            let mode = to_mode(info);
            if !modes.contains(&mode) {
                modes.push(mode);
            }
        }
        modes
    }

    /// The mode ID to set for `mode`: the current one if it matches, else
    /// the first offered one that does.
    pub fn find_mode(&self, output: &Output, mode: &Mode) -> Option<u32> {
        let current = self.crtc_of(output).map(|c| c.mode);
        let matching: Vec<u32> = self
            .offered(output)
            .filter(|info| to_mode(info) == *mode)
            .map(|info| info.id)
            .collect();
        matching
            .iter()
            .copied()
            .find(|&id| Some(id) == current)
            .or_else(|| matching.first().copied())
    }

    /// A [`DisplayId`] per output, in the order of `outputs`: EDID vendor,
    /// product and serial, so the ID survives changing ports. The connector
    /// is added only when two outputs would otherwise share an ID (same
    /// model, or no serial). Without an EDID the ID is the connector.
    pub fn ids(&self) -> Vec<DisplayId> {
        let key = |output: &Output| {
            output
                .edid
                .as_ref()
                .map(|e| format!("{}:{:04x}:{}", e.vendor, e.product, e.serial))
        };
        self.outputs
            .iter()
            .map(|output| {
                let Some(own) = key(output) else {
                    return DisplayId::new(ID_PREFIX, &output.name);
                };
                let shared = self
                    .outputs
                    .iter()
                    .filter(|other| other.connected && key(other).as_ref() == Some(&own))
                    .count()
                    > 1;
                if shared || own.ends_with(':') {
                    DisplayId::new(ID_PREFIX, format!("{own}:{}", output.name))
                } else {
                    DisplayId::new(ID_PREFIX, own)
                }
            })
            .collect()
    }

    /// The output behind the display `id`.
    pub fn output(&self, id: &DisplayId) -> Option<&Output> {
        let index = self.ids().iter().position(|i| i == id)?;
        Some(&self.outputs[index])
    }

    /// The main display: the primary output if it is on, else the one at the
    /// top left of the screen.
    fn main_output(&self) -> Option<u32> {
        let enabled = |o: &&Output| self.crtc_of(o).is_some();
        if let Some(primary) = self
            .outputs
            .iter()
            .filter(enabled)
            .find(|o| o.id == self.primary)
        {
            return Some(primary.id);
        }
        self.outputs
            .iter()
            .filter(enabled)
            .min_by_key(|o| {
                let crtc = self.crtc_of(o).expect("filtered on enabled");
                (crtc.y, crtc.x)
            })
            .map(|o| o.id)
    }

    /// Connected outputs that are turned on.
    pub fn displays(&self) -> Vec<Display> {
        let main = self.main_output();
        self.outputs
            .iter()
            .zip(self.ids())
            .filter_map(|(output, id)| {
                let crtc = self.crtc_of(output)?;
                Some(Display {
                    id,
                    name: name(output),
                    is_main: main == Some(output.id),
                    rotation: rotation(crtc.rotation),
                    size_mm: output.size_mm.map(|(w, h)| (f64::from(w), f64::from(h))),
                    current: self.mode(crtc.mode).map(to_mode),
                    modes: self.modes_of(output),
                    desktop_scale: None,
                    color_profiles: None,
                })
            })
            .collect()
    }

    /// What can be changed on the display `id`; `None` if it is not shown.
    pub fn capabilities(&self, id: &DisplayId) -> Option<Capabilities> {
        let crtc = self.crtc_of(self.output(id)?)?;
        let mut caps = Capabilities::default();
        if self.xwayland {
            return Some(caps);
        }
        caps.set(Setting::Resolution, Support::Supported)
            .set(Setting::RefreshRate, Support::Supported);
        if crtc.rotations & ROTATIONS == ROTATIONS {
            caps.set(Setting::Rotation, Support::Supported);
        }
        Some(caps)
    }

    /// The requests that give the displays in `config` its settings and
    /// leave every other display as it is; empty when nothing changes.
    ///
    /// Neighbours move so the layout stays joined ([`relayout`]), and the
    /// screen takes the size of the new layout. A CRTC that would no longer
    /// fit in the new screen is turned off before it is resized.
    pub fn steps(&self, config: &Configuration) -> Result<Vec<Step>, String> {
        if self.xwayland {
            return Err(
                "this is Xwayland: displays are set by the Wayland desktop, \
                        not through X11"
                    .into(),
            );
        }
        let ids = self.ids();
        for entry in &config.displays {
            let index = ids
                .iter()
                .position(|id| *id == entry.id)
                .ok_or_else(|| format!("display {} is not connected", entry.id))?;
            let output = &self.outputs[index];
            if self.crtc_of(output).is_none() {
                return Err(format!("{} is turned off", name(output)));
            }
        }

        // (crtc, mode, rotation) wanted for every CRTC that is on.
        let mut wanted = Vec::new();
        let mut old_rects = Vec::new();
        let mut new_sizes = Vec::new();
        for crtc in self.crtcs.iter().filter(|c| c.mode != 0) {
            let mut choice: Option<(u32, u16)> = None;
            for (index, output) in self.outputs.iter().enumerate() {
                if !crtc.outputs.contains(&output.id) || !output.connected {
                    continue;
                }
                let Some(entry) = config.get(&ids[index]) else {
                    continue;
                };
                let label = name(output);
                let mode = self.find_mode(output, &entry.mode).ok_or_else(|| {
                    format!(
                        "{label} does not offer {}x{} @ {:.2} Hz",
                        entry.mode.width, entry.mode.height, entry.mode.refresh_hz
                    )
                })?;
                let bits = rotation_bits(crtc.rotation, entry.rotation);
                if crtc.rotations & bits & ROTATIONS == 0 {
                    return Err(format!(
                        "{label} cannot be turned {}°",
                        entry.rotation.degrees()
                    ));
                }
                match choice {
                    Some(c) if c != (mode, bits) => {
                        return Err(format!(
                            "{label} mirrors another display, so they must share one mode \
                             and rotation"
                        ))
                    }
                    _ => choice = Some((mode, bits)),
                }
            }
            let (mode, bits) = choice.unwrap_or((crtc.mode, crtc.rotation));
            let info = self
                .mode(mode)
                .ok_or_else(|| format!("CRTC {} shows an unknown mode", crtc.id))?;
            let (width, height) = rotated(info.width, info.height, bits);
            old_rects.push((crtc.x, crtc.y, crtc.width as i32, crtc.height as i32));
            new_sizes.push((width as i32, height as i32));
            wanted.push((crtc, mode, bits));
        }

        let positions = relayout(&old_rects, &new_sizes);
        let changed: Vec<usize> = (0..wanted.len())
            .filter(|&i| {
                let (crtc, mode, bits) = wanted[i];
                (crtc.x, crtc.y) != positions[i] || crtc.mode != mode || crtc.rotation != bits
            })
            .collect();
        if changed.is_empty() {
            return Ok(Vec::new());
        }

        let width = positions
            .iter()
            .zip(&new_sizes)
            .map(|(p, s)| p.0 + s.0)
            .max()
            .unwrap_or(0) as u32;
        let height = positions
            .iter()
            .zip(&new_sizes)
            .map(|(p, s)| p.1 + s.1)
            .max()
            .unwrap_or(0) as u32;
        if width < self.min_screen.0
            || height < self.min_screen.1
            || width > self.max_screen.0
            || height > self.max_screen.1
        {
            return Err(format!(
                "the new layout needs a {width}x{height} screen; this X server allows \
                 {}x{} to {}x{}",
                self.min_screen.0, self.min_screen.1, self.max_screen.0, self.max_screen.1
            ));
        }

        let mut steps = Vec::new();
        for &i in &changed {
            let crtc = wanted[i].0;
            let right = crtc.x + crtc.width as i32;
            let bottom = crtc.y + crtc.height as i32;
            if right > width as i32 || bottom > height as i32 {
                steps.push(Step::Disable(crtc.id));
            }
        }
        if (width, height) != self.screen {
            steps.push(Step::ScreenSize {
                width,
                height,
                mm_width: (f64::from(width) * self.mm_per_pixel.0).round() as u32,
                mm_height: (f64::from(height) * self.mm_per_pixel.1).round() as u32,
            });
        }
        for &i in &changed {
            let (crtc, mode, rotation) = wanted[i];
            steps.push(Step::Crtc {
                crtc: crtc.id,
                x: positions[i].0,
                y: positions[i].1,
                mode,
                rotation,
                outputs: crtc.outputs.clone(),
            });
        }
        Ok(steps)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::edid;
    use deck_core::Change;

    fn info(id: u32, width: u32, height: u32, refresh: f64) -> ModeInfo {
        ModeInfo {
            id,
            name: format!("{width}x{height}"),
            width,
            height,
            refresh,
            interlaced: false,
            double_scan: false,
        }
    }

    fn edid(product: u16, name: &str, serial: &str) -> Option<Edid> {
        Some(Edid {
            vendor: "ACM".into(),
            product,
            serial: serial.into(),
            name: Some(name.into()),
        })
    }

    /// A 4K monitor on the left and a 1080p portable turned to portrait
    /// (clockwise, RandR's 270°) on its right, plus an unused connector.
    pub(crate) fn two_monitors() -> State {
        let mut interlaced = info(14, 1920, 1080, 60.0);
        interlaced.interlaced = true;
        State {
            config_timestamp: 42,
            screen: (3840 + 1080, 2160),
            mm_per_pixel: (0.25, 0.25),
            min_screen: (320, 200),
            max_screen: (16384, 16384),
            primary: 101,
            outputs: vec![
                Output {
                    id: 101,
                    name: "DP-1".into(),
                    connected: true,
                    crtc: 201,
                    size_mm: Some((597, 336)),
                    modes: vec![10, 11, 12, 13, 14],
                    preferred: 1,
                    edid: edid(0x27a1, "Big 4K", "1234"),
                },
                Output {
                    id: 102,
                    name: "HDMI-1".into(),
                    connected: true,
                    crtc: 202,
                    size_mm: None,
                    modes: vec![20, 21, 22],
                    preferred: 1,
                    edid: edid(0x0016, "Portable", "5678"),
                },
                Output {
                    id: 103,
                    name: "DP-2".into(),
                    connected: false,
                    crtc: 0,
                    size_mm: None,
                    modes: vec![],
                    preferred: 0,
                    edid: None,
                },
            ],
            crtcs: vec![
                Crtc {
                    id: 201,
                    x: 0,
                    y: 0,
                    width: 3840,
                    height: 2160,
                    mode: 10,
                    rotation: ROTATE_0,
                    rotations: ROTATIONS,
                    outputs: vec![101],
                },
                Crtc {
                    id: 202,
                    x: 3840,
                    y: 0,
                    width: 1080,
                    height: 1920,
                    mode: 20,
                    rotation: ROTATE_270,
                    rotations: ROTATIONS,
                    outputs: vec![102],
                },
                Crtc {
                    id: 203,
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                    mode: 0,
                    rotation: ROTATE_0,
                    rotations: ROTATIONS,
                    outputs: vec![],
                },
            ],
            modes: vec![
                info(10, 3840, 2160, 60.0),
                info(11, 3840, 2160, 30.0),
                info(12, 2560, 1440, 59.951),
                info(13, 1920, 1080, 60.0),
                interlaced,
                info(20, 1920, 1080, 144.0),
                info(21, 1920, 1080, 60.0),
                // Same size and rate as 21, other timings.
                info(22, 1920, 1080, 60.0),
            ],
            xwayland: false,
        }
    }

    fn change(state: &State, index: usize, edit: impl FnOnce(&mut Change)) -> Configuration {
        let displays = state.displays();
        let display = &displays[index];
        let mut change = Change {
            id: display.id.clone(),
            mode: None,
            rotation: None,
            desktop_scale: None,
            color_profile: None,
        };
        edit(&mut change);
        let caps = state.capabilities(&display.id).unwrap();
        Configuration::from_displays(&displays)
            .unwrap()
            .with_change(&change, display, &caps)
            .unwrap()
    }

    #[test]
    fn refresh_follows_the_timings() {
        // CEA 1080p60 and its 59.94 Hz twin.
        assert_eq!(refresh(148_500_000, 2200, 1125, false, false), 60.0);
        let ntsc = refresh(148_351_648, 2200, 1125, false, false);
        assert!((ntsc - 59.94).abs() < 0.001, "{ntsc}");
        assert_eq!(refresh(74_250_000, 2200, 1125, true, false), 60.0);
        assert_eq!(refresh(1, 0, 0, false, false), 0.0);
    }

    #[test]
    fn lists_connected_outputs_that_are_on() {
        let displays = two_monitors().displays();
        assert_eq!(displays.len(), 2);
        assert_eq!(displays[0].name, "Big 4K");
        assert!(displays[0].is_main);
        assert_eq!(displays[0].id.as_str(), "x11:ACM:27a1:1234");
        assert_eq!(displays[0].size_mm, Some((597.0, 336.0)));
        assert_eq!(displays[0].desktop_scale, None);
        // RandR's counter-clockwise 270° is the core's clockwise 90°.
        assert_eq!(displays[1].rotation, Rotation::Deg90);
        assert!(!displays[1].is_main);
    }

    #[test]
    fn modes_are_unrotated_without_interlaced_or_repeats() {
        let displays = two_monitors().displays();
        let sizes: Vec<_> = displays[0]
            .modes
            .iter()
            .map(|m| (m.width, m.height, m.refresh_hz))
            .collect();
        assert_eq!(
            sizes,
            vec![
                (3840, 2160, 60.0),
                (3840, 2160, 30.0),
                (2560, 1440, 59.951),
                (1920, 1080, 60.0),
            ]
        );
        assert_eq!(displays[1].modes.len(), 2);
        assert_eq!(displays[1].current.unwrap().width, 1920);
    }

    #[test]
    fn without_a_primary_the_top_left_display_is_main() {
        let mut state = two_monitors();
        state.primary = 0;
        state.crtcs[0].x = 1080;
        state.crtcs[1].x = 0;
        let displays = state.displays();
        assert!(!displays[0].is_main);
        assert!(displays[1].is_main);
    }

    #[test]
    fn ids_add_the_connector_only_when_needed() {
        let mut state = two_monitors();
        state.outputs[1].edid = state.outputs[0].edid.clone();
        let ids = state.ids();
        assert_eq!(ids[0].as_str(), "x11:ACM:27a1:1234:DP-1");
        assert_eq!(ids[1].as_str(), "x11:ACM:27a1:1234:HDMI-1");
        state.outputs[1].edid = None;
        assert_eq!(state.ids()[0].as_str(), "x11:ACM:27a1:1234");
        assert_eq!(state.ids()[1].as_str(), "x11:HDMI-1");
    }

    #[test]
    fn name_falls_back_to_the_connector() {
        let mut output = two_monitors().outputs[0].clone();
        output.edid.as_mut().unwrap().name = None;
        assert_eq!(name(&output), "DP-1");
        let bytes = edid::tests::block("ACM", 1, 1, Some("From EDID"), None);
        output.edid = edid::parse(&bytes);
        assert_eq!(name(&output), "From EDID");
    }

    #[test]
    fn rotation_bits_turn_the_other_way_and_keep_reflection() {
        assert_eq!(rotation(ROTATE_90), Rotation::Deg270);
        assert_eq!(rotation_bits(ROTATE_0, Rotation::Deg90), ROTATE_270);
        assert_eq!(
            rotation_bits(ROTATE_0 | 16, Rotation::Deg180),
            ROTATE_180 | 16
        );
        for r in Rotation::ALL {
            assert_eq!(rotation(rotation_bits(ROTATE_0, r)), r);
        }
    }

    #[test]
    fn capabilities() {
        let mut state = two_monitors();
        let id = state.ids()[0].clone();
        let caps = state.capabilities(&id).unwrap();
        assert!(caps.resolution.is_available());
        assert!(caps.rotation.is_available());
        assert!(!caps.scale.is_available());
        assert!(!caps.color_profile.is_available());
        // A CRTC that cannot turn every way offers no rotation.
        state.crtcs[0].rotations = ROTATE_0 | ROTATE_180;
        assert!(!state.capabilities(&id).unwrap().rotation.is_available());
        // Xwayland offers nothing, and the unused connector is not shown.
        state.xwayland = true;
        assert_eq!(state.capabilities(&id), Some(Capabilities::default()));
        assert_eq!(state.capabilities(&state.ids()[2].clone()), None);
    }

    #[test]
    fn the_snapshot_and_an_empty_configuration_change_nothing() {
        let state = two_monitors();
        let config = Configuration::from_displays(&state.displays()).unwrap();
        assert_eq!(state.steps(&config).unwrap(), vec![]);
        assert_eq!(state.steps(&Configuration::default()).unwrap(), vec![]);
    }

    #[test]
    fn a_smaller_mode_moves_the_neighbour_and_shrinks_the_screen() {
        let state = two_monitors();
        let mode = state.displays()[0].modes[2]; // 2560x1440
        let steps = state
            .steps(&change(&state, 0, |c| c.mode = Some(mode)))
            .unwrap();
        assert_eq!(
            steps,
            vec![
                // Both old places reach outside the new, smaller screen.
                Step::Disable(201),
                Step::Disable(202),
                Step::ScreenSize {
                    width: 2560 + 1080,
                    height: 1920,
                    mm_width: 910,
                    mm_height: 480,
                },
                Step::Crtc {
                    crtc: 201,
                    x: 0,
                    y: 0,
                    mode: 12,
                    rotation: ROTATE_0,
                    outputs: vec![101],
                },
                Step::Crtc {
                    crtc: 202,
                    x: 2560,
                    y: 0,
                    mode: 20,
                    rotation: ROTATE_270,
                    outputs: vec![102],
                },
            ]
        );
    }

    #[test]
    fn turning_to_landscape_grows_the_screen_first() {
        let state = two_monitors();
        let config = change(&state, 1, |c| c.rotation = Some(Rotation::Deg0));
        let steps = state.steps(&config).unwrap();
        assert_eq!(
            steps,
            vec![
                Step::ScreenSize {
                    width: 3840 + 1920,
                    height: 2160,
                    mm_width: 1440,
                    mm_height: 540,
                },
                Step::Crtc {
                    crtc: 202,
                    x: 3840,
                    y: 0,
                    mode: 20,
                    rotation: ROTATE_0,
                    outputs: vec![102],
                },
            ]
        );
    }

    #[test]
    fn a_refresh_change_keeps_the_current_timings_when_they_match() {
        let mut state = two_monitors();
        state.crtcs[1].mode = 22;
        let mode = state.displays()[1].modes[1]; // 1920x1080 @ 60
        let config = change(&state, 1, |c| c.mode = Some(mode));
        assert_eq!(state.steps(&config).unwrap(), vec![]);
        state.crtcs[1].mode = 20;
        let steps = state.steps(&config).unwrap();
        assert!(
            matches!(steps[..], [Step::Crtc { mode: 21, .. }]),
            "{steps:?}"
        );
    }

    #[test]
    fn refusals() {
        let mut state = two_monitors();
        let mut config = Configuration::from_displays(&state.displays()).unwrap();
        config.displays[0].id = DisplayId::new(ID_PREFIX, "gone");
        assert!(state.steps(&config).unwrap_err().contains("not connected"));

        let config = change(&state, 0, |c| c.rotation = Some(Rotation::Deg90));
        state.crtcs[0].rotations = ROTATE_0;
        let error = state.steps(&config).unwrap_err();
        assert!(error.contains("cannot be turned 90°"), "{error}");

        state.crtcs[0].rotations = ROTATIONS;
        state.max_screen = (4096, 3000);
        let error = state.steps(&config).unwrap_err();
        assert!(error.contains("allows"), "{error}");

        state.xwayland = true;
        assert!(state.steps(&config).unwrap_err().contains("Xwayland"));
    }

    #[test]
    fn mirrored_outputs_must_agree() {
        let mut state = two_monitors();
        // Show the portable on the big monitor's CRTC.
        state.crtcs.remove(1);
        state.crtcs[0].outputs.push(102);
        state.outputs[1].crtc = 201;
        state.outputs[1].modes.push(10);
        let displays = state.displays();
        assert_eq!(displays[1].rotation, Rotation::Deg0);
        let mut config = Configuration::from_displays(&displays).unwrap();
        assert_eq!(state.steps(&config).unwrap(), vec![]);
        config.displays[1].rotation = Rotation::Deg90;
        let error = state.steps(&config).unwrap_err();
        assert!(error.contains("mirrors another display"), "{error}");
    }
}
