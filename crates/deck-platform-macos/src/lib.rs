//! macOS backend using public Core Graphics functions. Read-only for now:
//! `apply` arrives with M4.
#![cfg(target_os = "macos")]

use std::ffi::c_void;
use std::ptr;

use deck_core::{Capabilities, Configuration, Display, DisplayId, Mode, Rotation};
use deck_platform::{DisplayBackend, Error};

type Ref = *const c_void;

#[repr(C)]
struct CGSize {
    width: f64,
    height: f64,
}

#[cfg_attr(target_os = "macos", link(name = "CoreGraphics", kind = "framework"))]
extern "C" {
    static kCGDisplayShowDuplicateLowResolutionModes: Ref;
    fn CGGetActiveDisplayList(max: u32, ids: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayIsBuiltin(id: u32) -> i32;
    fn CGDisplayIsMain(id: u32) -> i32;
    fn CGDisplayVendorNumber(id: u32) -> u32;
    fn CGDisplayModelNumber(id: u32) -> u32;
    fn CGDisplayRotation(id: u32) -> f64;
    fn CGDisplayScreenSize(id: u32) -> CGSize;
    fn CGDisplayCopyDisplayMode(id: u32) -> Ref;
    fn CGDisplayCopyAllDisplayModes(id: u32, options: Ref) -> Ref;
    fn CGDisplayModeGetWidth(mode: Ref) -> usize;
    fn CGDisplayModeGetHeight(mode: Ref) -> usize;
    fn CGDisplayModeGetPixelWidth(mode: Ref) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: Ref) -> usize;
    fn CGDisplayModeGetRefreshRate(mode: Ref) -> f64;
    fn CGDisplayModeRelease(mode: Ref);
}

#[cfg_attr(target_os = "macos", link(name = "CoreFoundation", kind = "framework"))]
extern "C" {
    static kCFBooleanTrue: Ref;
    // Opaque callback structs: only their addresses are used.
    static kCFTypeDictionaryKeyCallBacks: u8;
    static kCFTypeDictionaryValueCallBacks: u8;
    fn CFDictionaryCreate(
        allocator: Ref,
        keys: *const Ref,
        values: *const Ref,
        count: isize,
        key_callbacks: *const u8,
        value_callbacks: *const u8,
    ) -> Ref;
    fn CFArrayGetCount(array: Ref) -> isize;
    fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
    fn CFRelease(object: Ref);
}

pub struct MacBackend;

impl DisplayBackend for MacBackend {
    fn displays(&self) -> Result<Vec<Display>, Error> {
        let mut ids = [0u32; 32];
        let mut count = 0u32;
        // SAFETY: `ids` has room for the maximum passed in.
        let status =
            unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
        if status != 0 {
            return Err(Error(format!("CGGetActiveDisplayList failed: {status}")));
        }
        Ok(ids[..count as usize].iter().map(|&id| read(id)).collect())
    }

    fn capabilities(&self, id: &DisplayId) -> Result<Capabilities, Error> {
        if !self.displays()?.iter().any(|d| &d.id == id) {
            return Err(Error(format!("unknown display {id}")));
        }
        // Nothing can be changed until M4.
        Ok(Capabilities::default())
    }

    fn apply(&mut self, _config: &Configuration) -> Result<(), Error> {
        Err(Error(
            "changing settings is not implemented on macOS yet".into(),
        ))
    }
}

/// Interim ID from the Core Graphics display number, which macOS can reassign
/// after a reconnect. M2 replaces it with the display UUID.
fn display_id(id: u32) -> DisplayId {
    DisplayId::new("macos-cg", id)
}

fn read(id: u32) -> Display {
    // SAFETY: `id` came from CGGetActiveDisplayList; these calls only read.
    unsafe {
        let name = if CGDisplayIsBuiltin(id) != 0 {
            "Built-in display".to_string()
        } else {
            format!(
                "External display (vendor {:04x}, model {:04x})",
                CGDisplayVendorNumber(id),
                CGDisplayModelNumber(id)
            )
        };
        let size = CGDisplayScreenSize(id);

        let current_ref = CGDisplayCopyDisplayMode(id);
        let current = (!current_ref.is_null()).then(|| {
            let mode = read_mode(current_ref);
            CGDisplayModeRelease(current_ref);
            mode
        });

        Display {
            id: display_id(id),
            name,
            is_main: CGDisplayIsMain(id) != 0,
            rotation: Rotation::from_degrees(CGDisplayRotation(id)).unwrap_or_default(),
            size_mm: (size.width > 0.0 && size.height > 0.0).then_some((size.width, size.height)),
            current,
            modes: read_all_modes(id),
            // macOS scale is part of each mode.
            desktop_scale: None,
            // ColorSync profiles are M7.
            color_profiles: None,
        }
    }
}

/// Core Graphics reports mode sizes unrotated, as [`Mode`] requires (to be
/// confirmed on a rotated display during F1).
///
/// SAFETY: `mode` must be a valid CGDisplayModeRef.
unsafe fn read_mode(mode: Ref) -> Mode {
    Mode {
        width: CGDisplayModeGetWidth(mode),
        height: CGDisplayModeGetHeight(mode),
        pixel_width: CGDisplayModeGetPixelWidth(mode),
        pixel_height: CGDisplayModeGetPixelHeight(mode),
        refresh_hz: CGDisplayModeGetRefreshRate(mode),
    }
}

fn read_all_modes(id: u32) -> Vec<Mode> {
    // SAFETY: every created object is released once; array items are borrowed.
    unsafe {
        // Ask for HiDPI variants too, which are left out by default.
        let keys = [kCGDisplayShowDuplicateLowResolutionModes];
        let values = [kCFBooleanTrue];
        let options = CFDictionaryCreate(
            ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            ptr::addr_of!(kCFTypeDictionaryKeyCallBacks),
            ptr::addr_of!(kCFTypeDictionaryValueCallBacks),
        );
        let array = CGDisplayCopyAllDisplayModes(id, options);
        if !options.is_null() {
            CFRelease(options);
        }
        if array.is_null() {
            return Vec::new();
        }
        let modes = (0..CFArrayGetCount(array))
            .map(|i| read_mode(CFArrayGetValueAtIndex(array, i)))
            .collect();
        CFRelease(array);
        modes
    }
}
