//! Turns the raw GDI mode list into the clean list the core expects.

use deck_core::{Mode, Rotation};

/// One entry from EnumDisplaySettings, before cleaning.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RawMode {
    pub width: u32,
    pub height: u32,
    pub bits_per_pixel: u32,
    /// Whole hertz. GDI reports 0 or 1 for "hardware default".
    pub hz: u32,
    /// DMDO_DEFAULT (0) to DMDO_270 (3).
    pub orientation: u32,
}

pub fn rotation(orientation: u32) -> Rotation {
    match orientation {
        1 => Rotation::Deg90,
        2 => Rotation::Deg180,
        3 => Rotation::Deg270,
        _ => Rotation::Deg0,
    }
}

fn is_portrait(orientation: u32) -> bool {
    orientation % 2 == 1
}

/// Converts one raw mode to the unrotated size the core expects (see
/// [`Mode`]): GDI reports a rotated display's modes as the desktop sees them,
/// so width and height are swapped back. Windows has no per-mode scale, so
/// scale is always 1.
pub fn convert(raw: &RawMode) -> Mode {
    let (width, height) = if is_portrait(raw.orientation) {
        (raw.height, raw.width)
    } else {
        (raw.width, raw.height)
    };
    Mode {
        width: width as usize,
        height: height as usize,
        pixel_width: width as usize,
        pixel_height: height as usize,
        refresh_hz: refresh_hz(raw.hz),
    }
}

/// GDI rounds fractional "NTSC" rates down (59.94 Hz is reported as 59).
/// Windows Settings shows the fractional value, so restore it: a rate one
/// below a common video rate is that rate times 1000/1001.
pub fn refresh_hz(hz: u32) -> f64 {
    const NTSC_BASES: [u32; 6] = [24, 30, 48, 60, 120, 240];
    match hz {
        0 | 1 => 0.0,
        _ if NTSC_BASES.contains(&(hz + 1)) => {
            // Rounded to 3 decimals, as Settings shows at most 3.
            ((hz + 1) as f64 * 1000.0 / 1001.0 * 1000.0).round() / 1000.0
        }
        _ => hz as f64,
    }
}

/// Keeps one entry per size and refresh rate, using only the deepest colour
/// depth on offer (GDI repeats every mode for 8, 16 and 32 bits, and again for
/// each stretch setting). Sorted largest and fastest first. The current mode
/// is always included, so a snapshot of it validates.
pub fn clean(raw: &[RawMode], current: &RawMode) -> Vec<Mode> {
    let depth = raw
        .iter()
        .map(|m| m.bits_per_pixel)
        .max()
        .unwrap_or(current.bits_per_pixel)
        .max(current.bits_per_pixel);
    let mut modes: Vec<Mode> = Vec::new();
    let wanted = raw.iter().filter(|m| m.bits_per_pixel == depth);
    for mode in wanted.chain(std::iter::once(current)) {
        let mode = convert(mode);
        if !modes.contains(&mode) {
            modes.push(mode);
        }
    }
    modes.sort_by(|a, b| {
        (b.width * b.height)
            .cmp(&(a.width * a.height))
            .then(b.width.cmp(&a.width))
            .then(b.refresh_hz.total_cmp(&a.refresh_hz))
    });
    modes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(width: u32, height: u32, bits: u32, hz: u32, orientation: u32) -> RawMode {
        RawMode {
            width,
            height,
            bits_per_pixel: bits,
            hz,
            orientation,
        }
    }

    #[test]
    fn drops_low_depths_and_duplicates() {
        let list = [
            raw(1920, 1080, 8, 60, 0),
            raw(1920, 1080, 16, 60, 0),
            raw(1920, 1080, 32, 60, 0),
            raw(1920, 1080, 32, 60, 0), // repeated for another stretch mode
            raw(1920, 1080, 32, 144, 0),
            raw(2560, 1440, 32, 60, 0),
        ];
        let modes = clean(&list, &raw(1920, 1080, 32, 60, 0));
        let summary: Vec<_> = modes
            .iter()
            .map(|m| (m.width, m.height, m.refresh_hz))
            .collect();
        assert_eq!(
            summary,
            [(2560, 1440, 60.0), (1920, 1080, 144.0), (1920, 1080, 60.0)]
        );
        assert!(modes.iter().all(|m| m.scale() == 1.0));
    }

    #[test]
    fn rotated_display_lists_unrotated_sizes() {
        // GDI lists a 90-degree display's modes in portrait, mixed with
        // landscape entries; all come out unrotated, once each.
        let list = [
            raw(1080, 1920, 32, 60, 1),
            raw(1920, 1080, 32, 60, 0),
            raw(720, 1280, 32, 60, 3),
        ];
        let current = raw(1080, 1920, 32, 60, 1);
        let modes = clean(&list, &current);
        assert_eq!((modes[0].width, modes[0].height), (1920, 1080));
        assert_eq!((modes[1].width, modes[1].height), (1280, 720));
        assert_eq!(modes.len(), 2, "current mode must not appear twice");
        assert_eq!(convert(&current), modes[0]);
        let rotation = rotation(current.orientation);
        assert_eq!(rotation, Rotation::Deg90);
        assert_eq!(modes[0].desktop_size(rotation), (1080, 1920));
    }

    #[test]
    fn rounded_down_ntsc_rates_are_restored() {
        assert_eq!(refresh_hz(59), 59.94);
        assert_eq!(refresh_hz(29), 29.97);
        assert_eq!(refresh_hz(119), 119.88);
        assert_eq!(refresh_hz(23), 23.976);
        assert_eq!(refresh_hz(60), 60.0);
        assert_eq!(refresh_hz(143), 143.0);
        assert_eq!(refresh_hz(56), 56.0);
    }

    #[test]
    fn current_mode_is_always_listed() {
        let modes = clean(&[], &raw(1024, 768, 32, 1, 0));
        assert_eq!(modes.len(), 1);
        assert_eq!(modes[0].refresh_hz, 0.0, "1 Hz means hardware default");
    }
}
