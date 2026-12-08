//! Platform-independent display model. No OS calls here.

mod capabilities;
mod config;
mod id;

pub use capabilities::{Capabilities, Setting, Support};
pub use config::{Change, Configuration, DisplaySettings, Invalid};
pub use id::DisplayId;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mode {
    /// Logical ("looks like") size.
    pub width: usize,
    pub height: usize,
    /// Size of the rendered framebuffer in pixels.
    pub pixel_width: usize,
    pub pixel_height: usize,
    /// 0.0 when the OS does not report it.
    pub refresh_hz: f64,
}

impl Mode {
    pub fn scale(&self) -> f64 {
        if self.width == 0 {
            1.0
        } else {
            self.pixel_width as f64 / self.width as f64
        }
    }
}

/// Clockwise rotation of the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rotation {
    #[default]
    Deg0,
    Deg90,
    Deg180,
    Deg270,
}

impl Rotation {
    /// Accepts any multiple of 90, including negative ones.
    pub fn from_degrees(degrees: f64) -> Option<Self> {
        if degrees.fract() != 0.0 || degrees % 90.0 != 0.0 {
            return None;
        }
        match (degrees as i64).rem_euclid(360) {
            0 => Some(Rotation::Deg0),
            90 => Some(Rotation::Deg90),
            180 => Some(Rotation::Deg180),
            270 => Some(Rotation::Deg270),
            _ => None,
        }
    }

    pub fn degrees(self) -> u16 {
        match self {
            Rotation::Deg0 => 0,
            Rotation::Deg90 => 90,
            Rotation::Deg180 => 180,
            Rotation::Deg270 => 270,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Display {
    pub id: DisplayId,
    pub name: String,
    pub is_main: bool,
    pub rotation: Rotation,
    /// Physical width and height in millimetres, if reported.
    pub size_mm: Option<(f64, f64)>,
    pub current: Option<Mode>,
    pub modes: Vec<Mode>,
}

/// Pixels per inch from the diagonal, so it is unaffected by rotation.
pub fn ppi(pixels: (usize, usize), size_mm: (f64, f64)) -> Option<f64> {
    let diagonal_inches = size_mm.0.hypot(size_mm.1) / 25.4;
    if diagonal_inches <= 0.0 {
        return None;
    }
    Some((pixels.0 as f64).hypot(pixels.1 as f64) / diagonal_inches)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidpi_mode_has_scale_two() {
        let mode = Mode {
            width: 1920,
            height: 1080,
            pixel_width: 3840,
            pixel_height: 2160,
            refresh_hz: 60.0,
        };
        assert_eq!(mode.scale(), 2.0);
    }

    #[test]
    fn ppi_of_a_27_inch_4k_panel() {
        let value = ppi((3840, 2160), (597.7, 336.2)).unwrap();
        assert!((value - 163.2).abs() < 0.5, "{value}");
    }

    #[test]
    fn rotation_from_degrees() {
        assert_eq!(Rotation::from_degrees(0.0), Some(Rotation::Deg0));
        assert_eq!(Rotation::from_degrees(270.0), Some(Rotation::Deg270));
        assert_eq!(Rotation::from_degrees(-90.0), Some(Rotation::Deg270));
        assert_eq!(Rotation::from_degrees(450.0), Some(Rotation::Deg90));
        assert_eq!(Rotation::from_degrees(45.0), None);
        assert_eq!(Rotation::from_degrees(90.5), None);
    }

    #[test]
    fn ppi_needs_a_physical_size() {
        assert_eq!(ppi((1920, 1080), (0.0, 0.0)), None);
    }
}
