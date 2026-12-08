//! Win32 calls. Read-only until W2.

use deck_core::{Capabilities, Configuration, Display, DisplayId};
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
    EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_MODE,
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
        if !self.displays()?.iter().any(|d| &d.id == id) {
            return Err(Error(format!("unknown display {id}")));
        }
        // Nothing can be changed until W2.
        Ok(Capabilities::default())
    }

    fn apply(&mut self, _config: &Configuration) -> Result<(), Error> {
        Err(Error(
            "changing settings is not implemented on Windows yet".into(),
        ))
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

fn read(
    path: &DISPLAYCONFIG_PATH_INFO,
    infos: &[DISPLAYCONFIG_MODE_INFO],
) -> Result<Display, Error> {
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

fn gdi_mode(device: &[u16], which: ENUM_DISPLAY_SETTINGS_MODE) -> Option<RawMode> {
    let mut mode = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: `device` is NUL-terminated and `mode.dmSize` is set.
    let ok = unsafe { EnumDisplaySettingsW(PCWSTR(device.as_ptr()), which, &mut mode) };
    if !ok.as_bool() {
        return None;
    }
    // SAFETY: for displays the union holds the display fields.
    let orientation = unsafe { mode.Anonymous1.Anonymous2.dmDisplayOrientation };
    Some(RawMode {
        width: mode.dmPelsWidth,
        height: mode.dmPelsHeight,
        bits_per_pixel: mode.dmBitsPerPel,
        hz: mode.dmDisplayFrequency,
        orientation: orientation.0,
    })
}

fn utf16(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
