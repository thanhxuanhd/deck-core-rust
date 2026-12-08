//! Win32 calls. Settings are changed with ChangeDisplaySettingsEx (W2).

use deck_core::{Capabilities, Configuration, DesktopScale, Display, DisplayId, Setting, Support};
use deck_platform::{DisplayBackend, Error};
use windows::core::PCWSTR;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
use windows::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplaySettingsW, CDS_NORESET, CDS_TEST, CDS_TYPE,
    CDS_UPDATEREGISTRY, DEVMODEW, DEVMODE_DISPLAY_ORIENTATION, DISP_CHANGE, DISP_CHANGE_SUCCESSFUL,
    DM_BITSPERPEL, DM_DISPLAYFREQUENCY, DM_DISPLAYORIENTATION, DM_PELSHEIGHT, DM_PELSWIDTH,
    ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_MODE,
};

use crate::modes::{self, RawMode};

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
        // Colour profiles are W4.
        let mut caps = Capabilities::default();
        caps.set(Setting::Resolution, Support::Supported)
            .set(Setting::RefreshRate, Support::Supported)
            .set(Setting::Rotation, Support::Supported);
        if desktop_scale(path).is_some() {
            caps.set(Setting::Scale, Support::Unofficial);
        }
        Ok(caps)
    }

    /// Tests every changed display first, then stores them all and switches
    /// in one step, so a mode Windows refuses changes nothing. Desktop scale
    /// is set afterwards, as what Windows offers depends on the mode.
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

#[cfg(feature = "unofficial")]
fn find_path(id: &DisplayId) -> Result<DISPLAYCONFIG_PATH_INFO, Error> {
    let (paths, _) = query()?;
    paths
        .into_iter()
        .find(|p| identify(p).is_ok_and(|i| &i.id == id))
        .ok_or_else(|| Error(format!("unknown display {id}")))
}
