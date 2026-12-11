//! GNOME's display settings as Mutter reports them over D-Bus
//! (`org.gnome.Mutter.DisplayConfig`), and back. No OS calls here.
//!
//! Mutter describes physical **monitors** (each with its own modes, in
//! physical pixels and unrotated) and **logical monitors**: a rectangle of
//! the desktop with a position, scale and transform, shown on one monitor or
//! on several mirrored ones. Each connected, enabled monitor becomes one
//! [`Display`]; its rotation and desktop scale come from its logical monitor.
//!
//! `ApplyMonitorsConfig` replaces the whole layout: a monitor left out is
//! turned off. So [`State::plan`] always sends every logical monitor, with
//! the requested settings for the displays a configuration names, and moves
//! neighbours so the layout stays joined when a display changes size
//! ([`relayout`]).

use deck_core::{
    Capabilities, Configuration, DesktopScale, Display, DisplayId, Mode, Rotation, Setting, Support,
};

pub use crate::layout::relayout;

/// Prefix of every [`DisplayId`] this backend makes.
pub const ID_PREFIX: &str = "gnome";

/// How Mutter names a monitor: `(connector, vendor, product, serial)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorSpec {
    pub connector: String,
    pub vendor: String,
    pub product: String,
    pub serial: String,
}

/// One entry of a monitor's mode list.
#[derive(Debug, Clone, PartialEq)]
pub struct RawMode {
    /// Mutter's mode ID, passed back to apply the mode.
    pub id: String,
    /// Physical pixels, unrotated.
    pub width: i32,
    pub height: i32,
    pub refresh: f64,
    pub preferred_scale: f64,
    /// Scales Mutter accepts with this mode.
    pub supported_scales: Vec<f64>,
    pub is_current: bool,
    pub is_preferred: bool,
    pub is_interlaced: bool,
    /// `"refresh-rate-mode"` is `"variable"` (VRR).
    pub is_variable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub spec: MonitorSpec,
    pub modes: Vec<RawMode>,
    /// `"display-name"`, as GNOME Settings shows it.
    pub display_name: Option<String>,
    pub is_builtin: bool,
    /// `"width-mm"` and `"height-mm"`, when both are above zero.
    pub size_mm: Option<(i32, i32)>,
    /// `"is-underscanning"`: absent where underscanning is not supported.
    pub underscanning: Option<bool>,
    /// `"color-mode"`: absent on Mutter versions without colour modes.
    pub color_mode: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogicalMonitor {
    pub x: i32,
    pub y: i32,
    pub scale: f64,
    /// 0-3: 0°, 90°, 180°, 270°; 4-7: the same, flipped.
    pub transform: u32,
    pub primary: bool,
    pub monitors: Vec<MonitorSpec>,
}

/// How a logical monitor's size follows from its mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutMode {
    /// Mode size divided by the scale (`layout-mode` 1, and the default).
    #[default]
    Logical,
    /// Mode size, whatever the scale (`layout-mode` 2).
    Physical,
}

impl LayoutMode {
    pub fn from_raw(value: u32) -> Self {
        if value == 2 {
            LayoutMode::Physical
        } else {
            LayoutMode::Logical
        }
    }

    pub fn raw(self) -> u32 {
        match self {
            LayoutMode::Logical => 1,
            LayoutMode::Physical => 2,
        }
    }
}

/// The reply of `GetCurrentState`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct State {
    /// Passed back to `ApplyMonitorsConfig`, which refuses a stale one.
    pub serial: u32,
    pub monitors: Vec<Monitor>,
    pub logical_monitors: Vec<LogicalMonitor>,
    pub layout_mode: LayoutMode,
    /// `"supports-changing-layout-mode"`: only then may apply name the mode.
    pub layout_mode_changeable: bool,
    /// `"global-scale-required"`: every logical monitor must share one scale.
    pub global_scale_required: bool,
}

/// One logical monitor for `ApplyMonitorsConfig`.
#[derive(Debug, Clone, PartialEq)]
pub struct LogicalMonitorConfig {
    pub x: i32,
    pub y: i32,
    pub scale: f64,
    pub transform: u32,
    pub primary: bool,
    pub monitors: Vec<MonitorConfig>,
}

/// One monitor of a [`LogicalMonitorConfig`].
#[derive(Debug, Clone, PartialEq)]
pub struct MonitorConfig {
    pub connector: String,
    pub mode_id: String,
    /// Sent as `"underscanning"` only when the monitor reported it.
    pub underscanning: Option<bool>,
    /// Sent as `"color-mode"` only when the monitor reported it.
    pub color_mode: Option<u32>,
}

/// Scales are factors from Mutter's own list; this only absorbs rounding.
const SCALE_TOLERANCE: f64 = 1e-6;

fn same_scale(a: f64, b: f64) -> bool {
    (a - b).abs() < SCALE_TOLERANCE
}

pub fn rotation(transform: u32) -> Rotation {
    match transform % 4 {
        1 => Rotation::Deg90,
        2 => Rotation::Deg180,
        3 => Rotation::Deg270,
        _ => Rotation::Deg0,
    }
}

/// `rotation` as a transform, keeping whether `current` is flipped.
pub fn transform(current: u32, rotation: Rotation) -> u32 {
    let turn = match rotation {
        Rotation::Deg0 => 0,
        Rotation::Deg90 => 1,
        Rotation::Deg180 => 2,
        Rotation::Deg270 => 3,
    };
    (current & 4) | turn
}

fn to_mode(raw: &RawMode) -> Mode {
    let (width, height) = (raw.width.max(0) as usize, raw.height.max(0) as usize);
    Mode {
        width,
        height,
        pixel_width: width,
        pixel_height: height,
        refresh_hz: raw.refresh,
    }
}

/// Modes worth offering: not interlaced, fixed refresh rate. The current
/// mode is always kept, so a snapshot can be restored.
fn offered(monitor: &Monitor) -> impl Iterator<Item = &RawMode> {
    monitor
        .modes
        .iter()
        .filter(|m| m.is_current || (!m.is_interlaced && !m.is_variable))
}

/// The monitor's modes for the core: Mutter's order, repeats removed.
pub fn modes(monitor: &Monitor) -> Vec<Mode> {
    let mut modes: Vec<Mode> = Vec::new();
    for raw in offered(monitor) {
        let mode = to_mode(raw);
        if !modes.contains(&mode) {
            modes.push(mode);
        }
    }
    modes
}

/// The raw mode to apply for `mode`: the current one if it matches, else
/// the first offered one that does.
pub fn find_mode<'a>(monitor: &'a Monitor, mode: &Mode) -> Option<&'a RawMode> {
    let mut matching = offered(monitor).filter(|raw| to_mode(raw) == *mode);
    let first = matching.next()?;
    if first.is_current {
        return Some(first);
    }
    Some(matching.find(|raw| raw.is_current).unwrap_or(first))
}

fn current_mode(monitor: &Monitor) -> Option<&RawMode> {
    monitor.modes.iter().find(|m| m.is_current)
}

pub fn name(monitor: &Monitor) -> String {
    if let Some(name) = monitor.display_name.as_deref().filter(|n| !n.is_empty()) {
        return name.to_string();
    }
    let spec = &monitor.spec;
    let made = format!("{} {}", spec.vendor, spec.product);
    let made = made.trim();
    if made.is_empty() {
        spec.connector.clone()
    } else {
        made.to_string()
    }
}

/// The desktop size of a logical monitor showing `mode` with this scale and
/// transform.
fn logical_size(mode: &RawMode, scale: f64, transform: u32, layout: LayoutMode) -> (i32, i32) {
    let (width, height) = if transform % 2 == 1 {
        (mode.height, mode.width)
    } else {
        (mode.width, mode.height)
    };
    match layout {
        LayoutMode::Physical => (width, height),
        LayoutMode::Logical if scale > 0.0 => (
            (width as f64 / scale).round() as i32,
            (height as f64 / scale).round() as i32,
        ),
        LayoutMode::Logical => (width, height),
    }
}

impl State {
    /// A [`DisplayId`] per monitor, in the order of `monitors`. Built from
    /// vendor, product and serial, as GNOME itself recognises a monitor
    /// again, so the ID survives changing ports. The connector is added only
    /// when two monitors would otherwise share an ID (same model, no serial).
    pub fn ids(&self) -> Vec<DisplayId> {
        let key = |spec: &MonitorSpec| format!("{}:{}:{}", spec.vendor, spec.product, spec.serial);
        self.monitors
            .iter()
            .map(|monitor| {
                let spec = &monitor.spec;
                let shared = self
                    .monitors
                    .iter()
                    .filter(|other| key(&other.spec) == key(spec))
                    .count()
                    > 1;
                if shared || spec.serial.is_empty() {
                    DisplayId::new(ID_PREFIX, format!("{}:{}", key(spec), spec.connector))
                } else {
                    DisplayId::new(ID_PREFIX, key(spec))
                }
            })
            .collect()
    }

    /// The monitor behind the display `id`.
    pub fn spec(&self, id: &DisplayId) -> Option<&MonitorSpec> {
        let index = self.ids().iter().position(|i| i == id)?;
        Some(&self.monitors[index].spec)
    }

    fn monitor_index(&self, spec: &MonitorSpec) -> Option<usize> {
        self.monitors.iter().position(|m| m.spec == *spec)
    }

    /// The logical monitor showing `monitor`; `None` if it is turned off.
    fn logical_of(&self, monitor: &Monitor) -> Option<&LogicalMonitor> {
        self.logical_monitors
            .iter()
            .find(|lm| lm.monitors.contains(&monitor.spec))
    }

    /// Connected monitors that are turned on. A monitor that is off has no
    /// current mode, so it could not be part of a configuration.
    pub fn displays(&self) -> Vec<Display> {
        let ids = self.ids();
        self.monitors
            .iter()
            .zip(ids)
            .filter_map(|(monitor, id)| {
                let logical = self.logical_of(monitor)?;
                let current = current_mode(monitor);
                Some(Display {
                    id,
                    name: name(monitor),
                    is_main: logical.primary,
                    rotation: rotation(logical.transform),
                    size_mm: monitor.size_mm.map(|(w, h)| (w as f64, h as f64)),
                    current: current.map(to_mode),
                    modes: modes(monitor),
                    desktop_scale: current.map(|mode| {
                        let mut offered = mode.supported_scales.clone();
                        offered.sort_by(f64::total_cmp);
                        DesktopScale {
                            current: logical.scale,
                            recommended: (mode.preferred_scale > 0.0)
                                .then_some(mode.preferred_scale),
                            offered,
                        }
                    }),
                    color_profiles: None,
                })
            })
            .collect()
    }

    /// What can be changed on the display `id`; `None` if it is not shown.
    pub fn capabilities(&self, id: &DisplayId) -> Option<Capabilities> {
        let index = self.ids().iter().position(|i| i == id)?;
        self.logical_of(&self.monitors[index])?;
        let mut caps = Capabilities::default();
        caps.set(Setting::Resolution, Support::Supported)
            .set(Setting::RefreshRate, Support::Supported)
            .set(Setting::Rotation, Support::Supported);
        if !self.global_scale_required {
            caps.set(Setting::Scale, Support::Supported);
        }
        Some(caps)
    }

    /// The logical monitors to send to `ApplyMonitorsConfig` so the displays
    /// in `config` get its settings and every other display keeps its own.
    pub fn plan(&self, config: &Configuration) -> Result<Vec<LogicalMonitorConfig>, String> {
        let ids = self.ids();
        for entry in &config.displays {
            let index = ids
                .iter()
                .position(|id| *id == entry.id)
                .ok_or_else(|| format!("display {} is not connected", entry.id))?;
            if self.logical_of(&self.monitors[index]).is_none() {
                return Err(format!("{} is turned off", name(&self.monitors[index])));
            }
        }

        let mut planned = Vec::new();
        let mut old_rects = Vec::new();
        let mut new_sizes = Vec::new();
        for logical in &self.logical_monitors {
            let mut scale: Option<f64> = None;
            let mut transform_out: Option<u32> = None;
            let mut monitors = Vec::new();
            let mut sizes = None;
            for spec in &logical.monitors {
                let index = self
                    .monitor_index(spec)
                    .ok_or_else(|| format!("monitor on {} is not listed", spec.connector))?;
                let monitor = &self.monitors[index];
                let label = name(monitor);
                let current = current_mode(monitor)
                    .ok_or_else(|| format!("{label} reports no current mode"))?;
                let (mode, wanted_scale, wanted_transform) = match config.get(&ids[index]) {
                    Some(entry) => (
                        find_mode(monitor, &entry.mode).ok_or_else(|| {
                            format!(
                                "{label} does not offer {}x{} @ {:.2} Hz",
                                entry.mode.width, entry.mode.height, entry.mode.refresh_hz
                            )
                        })?,
                        entry.desktop_scale.unwrap_or(logical.scale),
                        transform(logical.transform, entry.rotation),
                    ),
                    None => (current, logical.scale, logical.transform),
                };
                match scale {
                    Some(s) if !same_scale(s, wanted_scale) => {
                        return Err(format!(
                            "{label} mirrors another display, so they must share one scale"
                        ))
                    }
                    _ => scale = Some(wanted_scale),
                }
                match transform_out {
                    Some(t) if t != wanted_transform => {
                        return Err(format!(
                            "{label} mirrors another display, so they must share one rotation"
                        ))
                    }
                    _ => transform_out = Some(wanted_transform),
                }
                if !mode
                    .supported_scales
                    .iter()
                    .any(|&s| same_scale(s, wanted_scale))
                {
                    return Err(format!(
                        "{label} does not offer scale {:.0} % at {}x{}",
                        wanted_scale * 100.0,
                        mode.width,
                        mode.height
                    ));
                }
                if sizes.is_none() {
                    sizes = Some((
                        logical_size(current, logical.scale, logical.transform, self.layout_mode),
                        logical_size(mode, wanted_scale, wanted_transform, self.layout_mode),
                    ));
                }
                monitors.push(MonitorConfig {
                    connector: spec.connector.clone(),
                    mode_id: mode.id.clone(),
                    underscanning: monitor.underscanning,
                    color_mode: monitor.color_mode,
                });
            }
            let ((old_width, old_height), new_size) =
                sizes.ok_or_else(|| "a logical monitor shows no monitor".to_string())?;
            old_rects.push((logical.x, logical.y, old_width, old_height));
            new_sizes.push(new_size);
            planned.push(LogicalMonitorConfig {
                x: logical.x,
                y: logical.y,
                scale: scale.unwrap_or(logical.scale),
                transform: transform_out.unwrap_or(logical.transform),
                primary: logical.primary,
                monitors,
            });
        }
        for (entry, (x, y)) in planned.iter_mut().zip(relayout(&old_rects, &new_sizes)) {
            entry.x = x;
            entry.y = y;
        }
        Ok(planned)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use deck_core::{Change, DisplaySettings};

    fn spec(connector: &str, product: &str, serial: &str) -> MonitorSpec {
        MonitorSpec {
            connector: connector.into(),
            vendor: "ACM".into(),
            product: product.into(),
            serial: serial.into(),
        }
    }

    fn raw(id: &str, width: i32, height: i32, refresh: f64, scales: &[f64]) -> RawMode {
        RawMode {
            id: id.into(),
            width,
            height,
            refresh,
            preferred_scale: scales[0],
            supported_scales: scales.to_vec(),
            is_current: false,
            is_preferred: false,
            is_interlaced: false,
            is_variable: false,
        }
    }

    fn current(mut mode: RawMode) -> RawMode {
        mode.is_current = true;
        mode
    }

    /// A 4K monitor at 150 % on the left and a 1080p portable turned to
    /// portrait on its right, like the ASUS + ARZOPA used for Windows.
    pub(crate) fn two_monitors() -> State {
        let big = Monitor {
            spec: spec("DP-1", "Big 4K", "1234"),
            modes: vec![
                current(raw("3840x2160@60", 3840, 2160, 60.0, &[1.0, 1.5, 2.0])),
                raw("3840x2160@30", 3840, 2160, 30.0, &[1.0, 1.5, 2.0]),
                raw("2560x1440@60", 2560, 1440, 59.951, &[1.0, 1.25]),
                raw("1920x1080@60", 1920, 1080, 60.0, &[1.0, 2.0]),
                RawMode {
                    is_interlaced: true,
                    ..raw("1920x1080i", 1920, 1080, 60.0, &[1.0])
                },
            ],
            display_name: Some("Big 27\"".into()),
            is_builtin: false,
            size_mm: Some((597, 336)),
            underscanning: None,
            color_mode: Some(0),
        };
        let portable = Monitor {
            spec: spec("HDMI-1", "Portable", "5678"),
            modes: vec![
                current(raw("1920x1080@144", 1920, 1080, 144.0, &[1.0, 1.25])),
                raw("1920x1080@60", 1920, 1080, 60.0, &[1.0, 1.25]),
                RawMode {
                    is_variable: true,
                    ..raw("1920x1080@144v", 1920, 1080, 144.0, &[1.0, 1.25])
                },
            ],
            display_name: Some("Portable 16\"".into()),
            is_builtin: false,
            size_mm: None,
            underscanning: Some(false),
            color_mode: None,
        };
        State {
            serial: 7,
            monitors: vec![big.clone(), portable.clone()],
            logical_monitors: vec![
                LogicalMonitor {
                    x: 0,
                    y: 0,
                    scale: 1.5,
                    transform: 0,
                    primary: true,
                    monitors: vec![big.spec],
                },
                LogicalMonitor {
                    x: 2560,
                    y: 0,
                    scale: 1.0,
                    transform: 1,
                    primary: false,
                    monitors: vec![portable.spec],
                },
            ],
            layout_mode: LayoutMode::Logical,
            layout_mode_changeable: true,
            global_scale_required: false,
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
    fn lists_enabled_monitors_with_names_and_rotation() {
        let displays = two_monitors().displays();
        assert_eq!(displays.len(), 2);
        assert_eq!(displays[0].name, "Big 27\"");
        assert!(displays[0].is_main);
        assert_eq!(displays[0].size_mm, Some((597.0, 336.0)));
        assert_eq!(displays[1].rotation, Rotation::Deg90);
        assert!(!displays[1].is_main);
        assert_eq!(displays[0].id.as_str(), "gnome:ACM:Big 4K:1234");
    }

    #[test]
    fn modes_skip_interlaced_and_variable_and_stay_unrotated() {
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
        // The portrait display still lists landscape modes, and the VRR copy
        // of 144 Hz is not listed twice.
        assert_eq!(displays[1].modes.len(), 2);
        assert_eq!(displays[1].current.unwrap().width, 1920);
    }

    #[test]
    fn desktop_scale_comes_from_the_logical_monitor() {
        let scale = two_monitors().displays()[0].desktop_scale.clone().unwrap();
        assert_eq!(scale.current, 1.5);
        assert_eq!(scale.offered, vec![1.0, 1.5, 2.0]);
        assert_eq!(scale.recommended, Some(1.0));
    }

    #[test]
    fn a_monitor_that_is_off_is_not_listed() {
        let mut state = two_monitors();
        state.logical_monitors.pop();
        assert_eq!(state.displays().len(), 1);
        let id = state.ids()[1].clone();
        assert_eq!(state.capabilities(&id), None);
    }

    #[test]
    fn ids_add_the_connector_only_when_needed() {
        let mut state = two_monitors();
        state.monitors[1].spec.product = "Big 4K".into();
        state.monitors[1].spec.serial = "1234".into();
        let ids = state.ids();
        assert_eq!(ids[0].as_str(), "gnome:ACM:Big 4K:1234:DP-1");
        assert_eq!(ids[1].as_str(), "gnome:ACM:Big 4K:1234:HDMI-1");

        state.monitors[1].spec.serial = String::new();
        assert_eq!(state.ids()[0].as_str(), "gnome:ACM:Big 4K:1234");
        assert_eq!(state.ids()[1].as_str(), "gnome:ACM:Big 4K::HDMI-1");
    }

    #[test]
    fn name_falls_back_to_vendor_and_product_then_connector() {
        let mut monitor = two_monitors().monitors[0].clone();
        monitor.display_name = None;
        assert_eq!(name(&monitor), "ACM Big 4K");
        monitor.spec.vendor.clear();
        monitor.spec.product.clear();
        assert_eq!(name(&monitor), "DP-1");
    }

    #[test]
    fn transform_keeps_the_flip() {
        assert_eq!(rotation(5), Rotation::Deg90);
        assert_eq!(transform(5, Rotation::Deg180), 6);
        assert_eq!(transform(1, Rotation::Deg0), 0);
    }

    #[test]
    fn planning_the_snapshot_changes_nothing() {
        let state = two_monitors();
        let config = Configuration::from_displays(&state.displays()).unwrap();
        let planned = state.plan(&config).unwrap();
        assert_eq!(planned.len(), 2);
        assert_eq!((planned[0].x, planned[0].y, planned[0].scale), (0, 0, 1.5));
        assert_eq!(planned[0].monitors[0].mode_id, "3840x2160@60");
        assert_eq!(planned[0].monitors[0].color_mode, Some(0));
        assert_eq!((planned[1].x, planned[1].y), (2560, 0));
        assert_eq!(planned[1].transform, 1);
        assert_eq!(planned[1].monitors[0].mode_id, "1920x1080@144");
        assert_eq!(planned[1].monitors[0].underscanning, Some(false));
    }

    #[test]
    fn an_empty_configuration_keeps_every_display() {
        let state = two_monitors();
        let planned = state.plan(&Configuration::default()).unwrap();
        let snapshot = state
            .plan(&Configuration::from_displays(&state.displays()).unwrap())
            .unwrap();
        assert_eq!(planned, snapshot);
    }

    #[test]
    fn a_smaller_scale_moves_the_neighbour_right() {
        let state = two_monitors();
        let config = change(&state, 0, |c| c.desktop_scale = Some(2.0));
        let planned = state.plan(&config).unwrap();
        assert_eq!(planned[0].scale, 2.0);
        // 3840 / 2 = 1920 wide now, so the portable moves from 2560 to 1920.
        assert_eq!((planned[1].x, planned[1].y), (1920, 0));
    }

    #[test]
    fn rotating_changes_the_logical_size() {
        let state = two_monitors();
        let config = change(&state, 0, |c| c.rotation = Some(Rotation::Deg270));
        let planned = state.plan(&config).unwrap();
        assert_eq!(planned[0].transform, 3);
        // Portrait 2160 / 1.5 = 1440 wide.
        assert_eq!(planned[1].x, 1440);
    }

    #[test]
    fn a_mode_change_picks_the_mode_id() {
        let state = two_monitors();
        let mode = state.displays()[1].modes[1];
        let config = change(&state, 1, |c| c.mode = Some(mode));
        let planned = state.plan(&config).unwrap();
        assert_eq!(planned[1].monitors[0].mode_id, "1920x1080@60");
        assert_eq!(planned[1].x, 2560);
    }

    #[test]
    fn a_scale_the_new_mode_lacks_is_refused() {
        let state = two_monitors();
        let mode = state.displays()[0].modes[2]; // 2560x1440 offers 1.0, 1.25
        let config = change(&state, 0, |c| c.mode = Some(mode));
        let error = state.plan(&config).unwrap_err();
        assert!(error.contains("scale 150 %"), "{error}");
    }

    #[test]
    fn an_unknown_display_is_refused() {
        let state = two_monitors();
        let mut config = Configuration::from_displays(&state.displays()).unwrap();
        config.displays[0].id = DisplayId::new(ID_PREFIX, "gone");
        assert!(state.plan(&config).unwrap_err().contains("not connected"));
    }

    #[test]
    fn mirrored_displays_must_agree() {
        let mut state = two_monitors();
        // Show both monitors in the first logical monitor.
        let portable = state.logical_monitors.pop().unwrap();
        state.logical_monitors[0].monitors.extend(portable.monitors);
        for mode in &mut state.monitors[1].modes {
            mode.supported_scales = vec![1.0, 1.5, 2.0];
        }
        let displays = state.displays();
        assert!(displays[1].is_main);
        let mut config = Configuration::from_displays(&displays).unwrap();
        assert!(state.plan(&config).is_ok());
        config.displays[1] = DisplaySettings {
            rotation: Rotation::Deg90,
            ..config.displays[1].clone()
        };
        let error = state.plan(&config).unwrap_err();
        assert!(error.contains("share one rotation"), "{error}");
    }

    #[test]
    fn physical_layout_ignores_the_scale() {
        let mut state = two_monitors();
        state.layout_mode = LayoutMode::Physical;
        state.logical_monitors[1].x = 3840;
        let config = change(&state, 0, |c| c.desktop_scale = Some(2.0));
        assert_eq!(state.plan(&config).unwrap()[1].x, 3840);
    }

    #[test]
    fn global_scale_hides_the_scale_setting() {
        let mut state = two_monitors();
        state.global_scale_required = true;
        let caps = state.capabilities(&state.ids()[0]).unwrap();
        assert!(!caps.scale.is_available());
        assert!(caps.resolution.is_available());
    }
}
