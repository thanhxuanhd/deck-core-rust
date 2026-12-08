use std::process::ExitCode;

use deck_core::{ppi, Display, Mode};
use deck_platform::{DisplayBackend, Error};

#[cfg(target_os = "macos")]
fn backend() -> Result<Box<dyn DisplayBackend>, Error> {
    Ok(Box::new(deck_platform_macos::MacBackend))
}

#[cfg(not(target_os = "macos"))]
fn backend() -> Result<Box<dyn DisplayBackend>, Error> {
    Err(Error("only macOS is supported so far".into()))
}

fn describe(mode: &Mode) -> String {
    format!(
        "{}x{} (pixels {}x{}, scale {:.2}) @ {:.2} Hz",
        mode.width,
        mode.height,
        mode.pixel_width,
        mode.pixel_height,
        mode.scale(),
        mode.refresh_hz
    )
}

fn print(display: &Display, show_modes: bool) {
    let main = if display.is_main { " [main]" } else { "" };
    println!("{}: {}{}", display.id, display.name, main);
    println!("  rotation: {}", display.rotation_degrees);
    if let Some(mode) = &display.current {
        println!("  current:  {}", describe(mode));
        let pixels = (mode.pixel_width, mode.pixel_height);
        if let Some(value) = display.size_mm.and_then(|size| ppi(pixels, size)) {
            // Based on the framebuffer, which can differ from the panel's pixels.
            println!("  rendered PPI: {value:.0}");
        }
    }
    if show_modes {
        println!("  modes:");
        for mode in &display.modes {
            println!("    {}", describe(mode));
        }
    }
}

fn main() -> ExitCode {
    let command = std::env::args().nth(1).unwrap_or_else(|| "list".into());
    if command != "list" && command != "modes" {
        eprintln!("usage: deck-cli [list|modes]");
        return ExitCode::from(2);
    }
    match backend().and_then(|backend| backend.displays()) {
        Ok(displays) => {
            for display in &displays {
                print(display, command == "modes");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
