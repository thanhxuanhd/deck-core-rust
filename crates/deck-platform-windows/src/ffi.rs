//! Win32 calls. Settings are changed with ChangeDisplaySettingsEx (W2),
//! colour profiles with the WCS display association calls (W4).

use deck_core::{
    Capabilities, ColorProfile, ColorProfiles, Configuration, DesktopScale, Display, DisplayId,
    Setting, Support,
};
use deck_platform::{DisplayBackend, Error};
use windows::core::PCWSTR;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE, DISPLAYCONFIG_MODE_INFO_TYPE_TARGET,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{
    LocalFree, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HLOCAL,
};
use windows::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplaySettingsW, CDS_NORESET, CDS_TEST, CDS_TYPE,
    CDS_UPDATEREGISTRY, DEVMODEW, DEVMODE_DISPLAY_ORIENTATION, DISP_CHANGE, DISP_CHANGE_SUCCESSFUL,
    DM_BITSPERPEL, DM_DISPLAYFREQUENCY, DM_DISPLAYORIENTATION, DM_PELSHEIGHT, DM_PELSWIDTH,
    ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_MODE,
};
use windows::Win32::UI::ColorSystem::{
    ColorProfileAddDisplayAssociation, ColorProfileGetDisplayDefault, ColorProfileGetDisplayList,
    ColorProfileGetDisplayUserScope, ColorProfileRemoveDisplayAssociation,
    ColorProfileSetDisplayDefaultAssociation, EnumColorProfilesW, GetColorDirectoryW,
    CPST_STANDARD_DISPLAY_COLOR_MODE, CPT_ICC, ENUMTYPEW, ENUM_TYPE_VERSION, ET_CLASS,
    WCS_PROFILE_MANAGEMENT_SCOPE,
};

use crate::modes::{self, RawMode};
use crate::profiles;

pub struct WindowsBackend;

impl DisplayBackend for WindowsBackend {
    fn displays(&self) -> Result<Vec<Display>, Error> {
        let (paths, mode_infos) = query()?;
        let mut displays = Vec::new();
        for path in &paths {
            // One unreadable display (some virtual or indirect ones have no
            // GDI modes) must not hide the others.
            match read(path, &mode_infos) {
                Ok(display) => displays.push(display),
                Err(error) => eprintln!("deck: skipping a display: {error}"),
            }
        }
        if displays.is_empty() && !paths.is_empty() {
            return Err(Error("no display could be read".into()));
        }
        Ok(displays)
    }

    fn capabilities(&self, id: &DisplayId) -> Result<Capabilities, Error> {
        // Identifying the paths is enough; listing every mode is not needed.
        let (paths, _) = query()?;
        let path = paths
            .iter()
            .find(|p| identify(p).is_ok_and(|i| &i.id == id))
            .ok_or_else(|| Error(format!("unknown display {id}")))?;
        let mut caps = Capabilities::default();
        caps.set(Setting::Resolution, Support::Supported)
            .set(Setting::RefreshRate, Support::Supported)
            .set(Setting::Rotation, Support::Supported);
        if desktop_scale(path).is_some() {
            caps.set(Setting::Scale, Support::Unofficial);
        }
        if color_profiles(path).is_some() {
            caps.set(Setting::ColorProfile, Support::Supported);
        }
        Ok(caps)
    }

    /// Hashes what QueryDisplayConfig reports (which monitors, on which
    /// connectors, with what mode, position and rotation) plus the desktop
    /// scale. Measured at under 0.1 ms, against about 300 ms for `displays`,
    /// because no mode list or colour profile is read.
    fn fingerprint(&self) -> Option<u64> {
        use std::hash::{Hash, Hasher};

        let (paths, infos) = query().ok()?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for path in &paths {
            let (source, target) = (&path.sourceInfo, &path.targetInfo);
            identify(path).ok().map(|i| i.id).hash(&mut hasher);
            (
                source.adapterId.LowPart,
                source.adapterId.HighPart,
                source.id,
            )
                .hash(&mut hasher);
            (
                target.adapterId.LowPart,
                target.adapterId.HighPart,
                target.id,
            )
                .hash(&mut hasher);
            (
                target.rotation.0,
                target.scaling.0,
                target.outputTechnology.0,
            )
                .hash(&mut hasher);
            (target.refreshRate.Numerator, target.refreshRate.Denominator).hash(&mut hasher);
            path.flags.hash(&mut hasher);
            desktop_scale(path)
                .map(|s| s.current.to_bits())
                .hash(&mut hasher);
        }
        for info in &infos {
            (info.infoType.0, info.id, info.adapterId.LowPart).hash(&mut hasher);
            if info.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
                // SAFETY: infoType says the union holds a source mode.
                let mode = unsafe { info.Anonymous.sourceMode };
                (mode.width, mode.height, mode.pixelFormat.0).hash(&mut hasher);
                (mode.position.x, mode.position.y).hash(&mut hasher);
            } else if info.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET {
                // SAFETY: infoType says the union holds a target mode.
                let signal = unsafe { info.Anonymous.targetMode.targetVideoSignalInfo };
                (signal.activeSize.cx, signal.activeSize.cy).hash(&mut hasher);
                (signal.vSyncFreq.Numerator, signal.vSyncFreq.Denominator).hash(&mut hasher);
            }
        }
        Some(hasher.finish())
    }

    /// Tests every changed display first, then stores them all and switches
    /// in one step, so a mode Windows refuses changes nothing. Desktop scale
    /// is set afterwards, as what Windows offers depends on the mode, and the
    /// colour profile last.
    fn apply(&mut self, config: &Configuration) -> Result<(), Error> {
        let displays = self.displays()?;
        config.validate(&displays)?;
        let (paths, _) = query()?;

        let mut staged = Vec::new();
        for entry in &config.displays {
            let display = displays.iter().find(|d| d.id == entry.id);
            if display
                .is_some_and(|d| d.current == Some(entry.mode) && d.rotation == entry.rotation)
            {
                continue; // Unchanged: leave it alone so it does not flicker.
            }
            let gdi_name = paths
                .iter()
                .filter_map(|p| identify(p).ok())
                .find(|i| i.id == entry.id)
                .map(|i| i.gdi_name)
                .ok_or_else(|| Error(format!("unknown display {}", entry.id)))?;
            let device = wide(&gdi_name);
            let current = gdi_devmode(&device, ENUM_CURRENT_SETTINGS)
                .ok_or_else(|| Error(format!("no current mode for {gdi_name}")))?;
            let raw: Vec<RawMode> = (0..)
                .map_while(|i| gdi_mode(&device, ENUM_DISPLAY_SETTINGS_MODE(i)))
                .collect();
            let target = modes::to_raw(&raw, &raw_mode(&current), &entry.mode, entry.rotation)
                .ok_or_else(|| Error(format!("{} has no matching Windows mode", entry.id)))?;

            let mut mode = current;
            mode.dmPelsWidth = target.width;
            mode.dmPelsHeight = target.height;
            mode.dmBitsPerPel = target.bits_per_pixel;
            mode.dmDisplayFrequency = target.hz;
            mode.Anonymous1.Anonymous2.dmDisplayOrientation =
                DEVMODE_DISPLAY_ORIENTATION(target.orientation);
            mode.dmFields = DM_PELSWIDTH
                | DM_PELSHEIGHT
                | DM_BITSPERPEL
                | DM_DISPLAYFREQUENCY
                | DM_DISPLAYORIENTATION;
            change(Some(&device), Some(&mode), CDS_TEST)
                .map_err(|e| Error(format!("Windows refused the mode for {gdi_name}: {e}")))?;
            staged.push((device, mode));
        }

        for (device, mode) in &staged {
            change(Some(device), Some(mode), CDS_UPDATEREGISTRY | CDS_NORESET)?;
        }
        if !staged.is_empty() {
            // Switches every display stored above at once.
            change(None, None, CDS_TYPE(0))?;
        }

        for entry in &config.displays {
            let Some(scale) = entry.desktop_scale else {
                continue;
            };
            let display = displays.iter().find(|d| d.id == entry.id);
            if display
                .and_then(|d| d.desktop_scale.as_ref())
                .map(|s| s.current)
                == Some(scale)
            {
                continue;
            }
            set_desktop_scale(&entry.id, scale)?;
        }

        for entry in &config.displays {
            let Some(profile) = &entry.color_profile else {
                continue;
            };
            let display = displays.iter().find(|d| d.id == entry.id);
            if display
                .and_then(|d| d.color_profiles.as_ref())
                .is_some_and(|p| &p.current == profile)
            {
                continue;
            }
            set_color_profile(&find_path(&entry.id)?, profile)?;
        }
        Ok(())
    }
}

/// One ChangeDisplaySettingsEx call. `None` for both applies stored changes.
fn change(device: Option<&[u16]>, mode: Option<&DEVMODEW>, flags: CDS_TYPE) -> Result<(), Error> {
    let name = device.map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr()));
    // SAFETY: `device` is NUL-terminated and `mode` has dmSize set.
    let status =
        unsafe { ChangeDisplaySettingsExW(name, mode.map(|m| m as *const _), None, flags, None) };
    if status == DISP_CHANGE_SUCCESSFUL {
        Ok(())
    } else {
        Err(Error(disp_change_text(status).into()))
    }
}

fn disp_change_text(status: DISP_CHANGE) -> &'static str {
    match status.0 {
        1 => "a restart is needed",
        -1 => "the driver failed",
        -2 => "the mode is not supported",
        -3 => "the settings could not be saved",
        -4 => "invalid flags",
        -5 => "invalid parameter",
        -6 => "not possible with this display layout",
        _ => "unknown error",
    }
}

/// Active paths (one per lit display) and the mode table they index into.
fn query() -> Result<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>), Error> {
    // The configuration can change between the two calls; retry if it grew.
    for _ in 0..5 {
        let (mut path_count, mut mode_count) = (0u32, 0u32);
        // SAFETY: both pointers are valid for writes.
        let status = unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
        };
        if status != ERROR_SUCCESS {
            return Err(Error(format!(
                "GetDisplayConfigBufferSizes failed: {status:?}"
            )));
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut infos = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        // SAFETY: the arrays have the lengths passed in.
        let status = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                infos.as_mut_ptr(),
                None,
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if status != ERROR_SUCCESS {
            return Err(Error(format!("QueryDisplayConfig failed: {status:?}")));
        }
        paths.truncate(path_count as usize);
        infos.truncate(mode_count as usize);
        return Ok((paths, infos));
    }
    Err(Error("display configuration kept changing".into()))
}

/// Who a path's display is, without reading its modes.
struct Identity {
    id: DisplayId,
    name: String,
    gdi_name: String,
}

fn identify(path: &DISPLAYCONFIG_PATH_INFO) -> Result<Identity, Error> {
    let target = target_name(path)?;
    let gdi_name = source_gdi_name(path)?;

    let friendly = utf16(&target.monitorFriendlyDeviceName);
    let device_path = utf16(&target.monitorDevicePath);
    let name = if !friendly.is_empty() {
        friendly
    } else if target.outputTechnology == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL {
        "Built-in display".into()
    } else {
        format!("Display {}", gdi_name.trim_start_matches(r"\\.\DISPLAY"))
    };
    // The device path holds the EDID vendor and product and the connector
    // instance, and survives reboots. Some virtual displays have none.
    let id = if device_path.is_empty() {
        let luid = path.targetInfo.adapterId;
        DisplayId::new(
            "windows",
            format_args!(
                "adapter-{:08x}{:08x}-target-{}",
                luid.HighPart, luid.LowPart, path.targetInfo.id
            ),
        )
    } else {
        DisplayId::new("windows", device_path)
    };
    Ok(Identity { id, name, gdi_name })
}

fn read(
    path: &DISPLAYCONFIG_PATH_INFO,
    infos: &[DISPLAYCONFIG_MODE_INFO],
) -> Result<Display, Error> {
    let Identity { id, name, gdi_name } = identify(path)?;

    // SAFETY: without QDC_VIRTUAL_MODE_AWARE the union holds modeInfoIdx.
    let index = unsafe { path.sourceInfo.Anonymous.modeInfoIdx } as usize;
    let is_main = infos
        .get(index)
        .filter(|info| info.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
        // SAFETY: infoType says the union holds a source mode.
        .map(|info| unsafe { info.Anonymous.sourceMode.position })
        .is_some_and(|p| p.x == 0 && p.y == 0);

    let wide = wide(&gdi_name);
    let current = gdi_mode(&wide, ENUM_CURRENT_SETTINGS)
        .ok_or_else(|| Error(format!("no current mode for {gdi_name}")))?;
    let raw: Vec<RawMode> = (0..)
        .map_while(|i| gdi_mode(&wide, ENUM_DISPLAY_SETTINGS_MODE(i)))
        .collect();

    Ok(Display {
        id,
        name,
        is_main,
        rotation: modes::rotation(current.orientation),
        // Physical size needs EDID parsing; added with the stable-ID work.
        size_mm: None,
        current: Some(modes::convert(&current)),
        modes: modes::clean(&raw, &current),
        desktop_scale: desktop_scale(path),
        color_profiles: color_profiles(path),
    })
}

fn target_name(path: &DISPLAYCONFIG_PATH_INFO) -> Result<DISPLAYCONFIG_TARGET_DEVICE_NAME, Error> {
    let mut request = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: header::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            path.targetInfo.adapterId,
            path.targetInfo.id,
        ),
        ..Default::default()
    };
    // SAFETY: the header's size matches the struct it starts.
    let status = unsafe { DisplayConfigGetDeviceInfo(&mut request.header) };
    if status != 0 {
        return Err(Error(format!("reading the monitor name failed: {status}")));
    }
    Ok(request)
}

fn source_gdi_name(path: &DISPLAYCONFIG_PATH_INFO) -> Result<String, Error> {
    let mut request = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: header::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            path.sourceInfo.adapterId,
            path.sourceInfo.id,
        ),
        ..Default::default()
    };
    // SAFETY: the header's size matches the struct it starts.
    let status = unsafe { DisplayConfigGetDeviceInfo(&mut request.header) };
    if status != 0 {
        return Err(Error(format!("reading the source name failed: {status}")));
    }
    Ok(utf16(&request.viewGdiDeviceName))
}

fn header<T>(
    kind: windows::Win32::Devices::Display::DISPLAYCONFIG_DEVICE_INFO_TYPE,
    adapter: windows::Win32::Foundation::LUID,
    id: u32,
) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: std::mem::size_of::<T>() as u32,
        adapterId: adapter,
        id,
    }
}

fn gdi_devmode(device: &[u16], which: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let mut mode = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: `device` is NUL-terminated and `mode.dmSize` is set.
    let ok = unsafe { EnumDisplaySettingsW(PCWSTR(device.as_ptr()), which, &mut mode) };
    ok.as_bool().then_some(mode)
}

fn gdi_mode(device: &[u16], which: ENUM_DISPLAY_SETTINGS_MODE) -> Option<RawMode> {
    gdi_devmode(device, which).map(|mode| raw_mode(&mode))
}

fn raw_mode(mode: &DEVMODEW) -> RawMode {
    // SAFETY: for displays the union holds the display fields.
    let orientation = unsafe { mode.Anonymous1.Anonymous2.dmDisplayOrientation };
    RawMode {
        width: mode.dmPelsWidth,
        height: mode.dmPelsHeight,
        bits_per_pixel: mode.dmBitsPerPel,
        hz: mode.dmDisplayFrequency,
        orientation: orientation.0,
    }
}

fn utf16(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Undocumented DisplayConfig request types for display scaling (W3 spike).
#[cfg(feature = "unofficial")]
mod dpi {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE,
    };

    pub const GET: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(-3);
    pub const SET: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(-4);

    #[repr(C)]
    pub struct Get {
        pub header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        pub min_rel: i32,
        pub current_rel: i32,
        pub max_rel: i32,
    }

    #[repr(C)]
    pub struct Set {
        pub header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        pub rel: i32,
    }
}

#[cfg(feature = "unofficial")]
impl WindowsBackend {
    /// Scale in percent, straight from Windows (for the W3 spike tool).
    pub fn scale(&self, id: &DisplayId) -> Result<crate::scale::ScaleInfo, Error> {
        read_scale(&find_path(id)?)
    }

    /// Sets the scale in percent at once, without safe apply (spike tool).
    pub fn set_scale(&mut self, id: &DisplayId, percent: u32) -> Result<(), Error> {
        set_desktop_scale(id, f64::from(percent) / 100.0)
    }
}

#[cfg(feature = "unofficial")]
fn read_scale(path: &DISPLAYCONFIG_PATH_INFO) -> Result<crate::scale::ScaleInfo, Error> {
    let mut request = dpi::Get {
        header: header::<dpi::Get>(dpi::GET, path.sourceInfo.adapterId, path.sourceInfo.id),
        min_rel: 0,
        current_rel: 0,
        max_rel: 0,
    };
    // SAFETY: the header's size matches the struct it starts.
    let status = unsafe { DisplayConfigGetDeviceInfo(&mut request.header) };
    if status != 0 {
        return Err(Error(format!("reading the scale failed: {status}")));
    }
    crate::scale::from_relative(request.min_rel, request.current_rel, request.max_rel).ok_or_else(
        || {
            Error(format!(
                "unexpected scale reply: min {} current {} max {}",
                request.min_rel, request.current_rel, request.max_rel
            ))
        },
    )
}

/// The display's scale in core terms, or `None` if it cannot be read or the
/// `unofficial` feature is off.
fn desktop_scale(path: &DISPLAYCONFIG_PATH_INFO) -> Option<DesktopScale> {
    #[cfg(feature = "unofficial")]
    {
        let factor = |percent: u32| f64::from(percent) / 100.0;
        read_scale(path).ok().map(|info| DesktopScale {
            current: factor(info.current),
            recommended: Some(factor(info.recommended)),
            offered: info.offered.into_iter().map(factor).collect(),
        })
    }
    #[cfg(not(feature = "unofficial"))]
    {
        let _ = path;
        None
    }
}

#[cfg(feature = "unofficial")]
fn set_desktop_scale(id: &DisplayId, scale: f64) -> Result<(), Error> {
    let path = find_path(id)?;
    let info = read_scale(&path)?;
    let percent = (scale * 100.0).round() as u32;
    let rel = crate::scale::to_relative(&info, percent).ok_or_else(|| {
        Error(format!(
            "{percent} % is not offered for {id}; choose from {:?}",
            info.offered
        ))
    })?;
    let request = dpi::Set {
        header: header::<dpi::Set>(dpi::SET, path.sourceInfo.adapterId, path.sourceInfo.id),
        rel,
    };
    // SAFETY: the header's size matches the struct it starts.
    let status =
        unsafe { windows::Win32::Devices::Display::DisplayConfigSetDeviceInfo(&request.header) };
    if status != 0 {
        return Err(Error(format!("setting the scale failed: {status}")));
    }
    Ok(())
}

/// Without the feature no display has a desktop scale, so validation
/// refuses any scale before this is reached.
#[cfg(not(feature = "unofficial"))]
fn set_desktop_scale(id: &DisplayId, _scale: f64) -> Result<(), Error> {
    Err(Error(format!(
        "changing the scale of {id} needs the `unofficial` feature"
    )))
}

fn find_path(id: &DisplayId) -> Result<DISPLAYCONFIG_PATH_INFO, Error> {
    let (paths, _) = query()?;
    paths
        .into_iter()
        .find(|p| identify(p).is_ok_and(|i| &i.id == id))
        .ok_or_else(|| Error(format!("unknown display {id}")))
}

/// Whether Windows shows this display in advanced colour (HDR). Its profiles
/// are then a separate set, which this backend does not handle yet.
fn advanced_color(path: &DISPLAYCONFIG_PATH_INFO) -> bool {
    let mut request = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
        header: header::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(
            DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
            path.targetInfo.adapterId,
            path.targetInfo.id,
        ),
        ..Default::default()
    };
    // SAFETY: the header's size matches the struct it starts.
    let status = unsafe { DisplayConfigGetDeviceInfo(&mut request.header) };
    // SAFETY: both union members are the same u32. Bit 1 is advancedColorEnabled.
    status == 0 && unsafe { request.Anonymous.value } & 0b10 != 0
}

/// The display's associated standard (SDR) colour profiles and the default.
/// `None` in advanced colour, or when Windows reports no default.
fn color_profiles(path: &DISPLAYCONFIG_PATH_INFO) -> Option<ColorProfiles> {
    read_color_profiles(path).ok()
}

/// A display's name and its colour profiles, or why they cannot be read.
pub type ColorReport = (String, Result<ColorProfiles, String>);

impl WindowsBackend {
    /// Each display's colour profiles, or why they cannot be read (W4 checks).
    pub fn color_report(&self) -> Result<Vec<ColorReport>, Error> {
        let (paths, _) = query()?;
        Ok(paths
            .iter()
            .map(|path| {
                let name = identify(path).map_or_else(|e| e.0, |i| i.name);
                (name, read_color_profiles(path))
            })
            .collect())
    }
}

fn read_color_profiles(path: &DISPLAYCONFIG_PATH_INFO) -> Result<ColorProfiles, String> {
    if advanced_color(path) {
        return Err("advanced colour (HDR) is on; only SDR profiles are handled".into());
    }
    let scope = profile_scope(path)?;
    let associated = associated_profiles(path, scope)?;
    let default = default_profile(path, scope)?;
    let installed = installed_monitor_profiles();
    let (current, ids) = profiles::choices(default.as_deref(), &associated, &installed);

    let directory = color_directory();
    let offered = ids
        .into_iter()
        .map(|id| ColorProfile {
            name: if id == profiles::NONE {
                profiles::NONE_NAME.into()
            } else {
                profile_name(directory.as_deref(), &id)
            },
            id,
        })
        .collect();
    Ok(ColorProfiles { current, offered })
}

/// Whether Windows uses system-wide or per-user associations for this
/// display; Settings reads and writes the same scope.
fn profile_scope(path: &DISPLAYCONFIG_PATH_INFO) -> Result<WCS_PROFILE_MANAGEMENT_SCOPE, String> {
    // SAFETY: plain values in, one value out.
    unsafe { ColorProfileGetDisplayUserScope(path.targetInfo.adapterId, path.sourceInfo.id) }
        .map_err(|e| format!("reading the colour profile scope failed: {e}"))
}

/// The default standard (SDR) profile, or `None` when none is associated.
fn default_profile(
    path: &DISPLAYCONFIG_PATH_INFO,
    scope: WCS_PROFILE_MANAGEMENT_SCOPE,
) -> Result<Option<String>, String> {
    // SAFETY: Windows allocates the name; it is copied, then freed once.
    unsafe {
        let name = match ColorProfileGetDisplayDefault(
            scope,
            path.targetInfo.adapterId,
            path.sourceInfo.id,
            CPT_ICC,
            CPST_STANDARD_DISPLAY_COLOR_MODE,
        ) {
            Ok(name) => name,
            Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => return Ok(None),
            Err(e) => return Err(format!("reading the default colour profile failed: {e}")),
        };
        let text = name.to_string();
        let _ = LocalFree(Some(HLOCAL(name.0.cast())));
        text.map(Some)
            .map_err(|e| format!("bad colour profile name: {e}"))
    }
}

/// Profiles associated with the display, in Windows' order.
fn associated_profiles(
    path: &DISPLAYCONFIG_PATH_INFO,
    scope: WCS_PROFILE_MANAGEMENT_SCOPE,
) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    let mut list: *mut windows::core::PWSTR = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: Windows allocates the array in one block of `count` pointers
    // followed by the strings; it is read, then freed once.
    unsafe {
        ColorProfileGetDisplayList(
            scope,
            path.targetInfo.adapterId,
            path.sourceInfo.id,
            &mut list,
            &mut count,
        )
        .map_err(|e| format!("listing colour profiles failed: {e}"))?;
        if !list.is_null() {
            for name in std::slice::from_raw_parts(list, count as usize) {
                if let Ok(text) = name.to_string() {
                    names.push(text);
                }
            }
            let _ = LocalFree(Some(HLOCAL(list.cast())));
        }
    }
    Ok(names)
}

/// Installed ICC profiles of the monitor class, as file names.
/// (The class filter does not exclude WCS files, so they are removed here.)
fn installed_monitor_profiles() -> Vec<String> {
    /// The ICC class signature 'mntr'.
    const CLASS_MONITOR: u32 = u32::from_be_bytes(*b"mntr");
    let filter = ENUMTYPEW {
        dwSize: std::mem::size_of::<ENUMTYPEW>() as u32,
        dwVersion: ENUM_TYPE_VERSION,
        dwFields: ET_CLASS,
        dwClass: CLASS_MONITOR,
        ..Default::default()
    };
    let mut size = 0u32;
    // SAFETY: the first call only asks for the size; the second gets a
    // buffer of that many bytes.
    unsafe {
        let _ = EnumColorProfilesW(PCWSTR::null(), &filter, None, &mut size, None);
        if size == 0 {
            return Vec::new();
        }
        let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
        if !EnumColorProfilesW(
            PCWSTR::null(),
            &filter,
            Some(buffer.as_mut_ptr().cast()),
            &mut size,
            None,
        )
        .as_bool()
        {
            return Vec::new();
        }
        let mut names = profiles::multi_sz(&buffer);
        names.retain(|n| profiles::is_icc(n));
        names
    }
}

fn set_color_profile(path: &DISPLAYCONFIG_PATH_INFO, profile: &str) -> Result<(), Error> {
    let scope = profile_scope(path).map_err(Error)?;
    let associated = associated_profiles(path, scope).map_err(Error)?;
    let (adapter, source) = (path.targetInfo.adapterId, path.sourceInfo.id);
    for step in profiles::steps(profile, &associated) {
        // SAFETY: each name is NUL-terminated and outlives its call.
        let result = unsafe {
            match &step {
                profiles::Step::SetDefault(name) => ColorProfileSetDisplayDefaultAssociation(
                    scope,
                    PCWSTR(wide(name).as_ptr()),
                    CPT_ICC,
                    CPST_STANDARD_DISPLAY_COLOR_MODE,
                    adapter,
                    source,
                ),
                profiles::Step::Add(name) => ColorProfileAddDisplayAssociation(
                    scope,
                    PCWSTR(wide(name).as_ptr()),
                    adapter,
                    source,
                    true,
                    false,
                ),
                profiles::Step::Remove(name) => ColorProfileRemoveDisplayAssociation(
                    scope,
                    PCWSTR(wide(name).as_ptr()),
                    adapter,
                    source,
                    false,
                ),
            }
        };
        result.map_err(|e| Error(format!("colour profile change {step:?} failed: {e}")))?;
    }
    Ok(())
}

/// Where Windows keeps installed profiles (…\spool\drivers\color).
fn color_directory() -> Option<std::path::PathBuf> {
    let mut buffer = [0u16; 260];
    let mut size = std::mem::size_of_val(&buffer) as u32;
    // SAFETY: `size` is the buffer's size in bytes.
    let ok = unsafe {
        GetColorDirectoryW(
            PCWSTR::null(),
            Some(windows::core::PWSTR(buffer.as_mut_ptr())),
            &mut size,
        )
    };
    ok.as_bool().then(|| utf16(&buffer).into())
}

/// The description inside the profile file, else the file name without
/// its extension.
fn profile_name(directory: Option<&std::path::Path>, id: &str) -> String {
    let file = std::path::Path::new(id);
    let path = match directory {
        Some(directory) if file.is_relative() => directory.join(file),
        _ => file.to_path_buf(),
    };
    std::fs::read(&path)
        .ok()
        .and_then(|data| crate::icc::description(&data))
        .unwrap_or_else(|| {
            file.file_stem()
                .map_or(id.to_string(), |s| s.to_string_lossy().into_owned())
        })
}
