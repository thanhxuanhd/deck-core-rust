use std::process::ExitCode;

use deck_core::{ppi, Display, Mode, Setting, Support};
use deck_platform::{DisplayBackend, Error, MockBackend};

#[cfg(target_os = "macos")]
fn os_backend() -> Result<Box<dyn DisplayBackend>, Error> {
    Ok(Box::new(deck_platform_macos::MacBackend))
}

#[cfg(windows)]
fn os_backend() -> Result<Box<dyn DisplayBackend>, Error> {
    Ok(Box::new(deck_platform_windows::WindowsBackend))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn os_backend() -> Result<Box<dyn DisplayBackend>, Error> {
    Err(Error(
        "only macOS and Windows are supported so far; use --mock for fake displays".into(),
    ))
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

fn changeable(backend: &dyn DisplayBackend, display: &Display) -> String {
    let Ok(caps) = backend.capabilities(&display.id) else {
        return "unknown".into();
    };
    let list: Vec<String> = Setting::ALL
        .into_iter()
        .filter_map(|setting| match caps.get(setting) {
            Support::Supported => Some(format!("{setting:?}")),
            Support::Unofficial => Some(format!("{setting:?} (unofficial)")),
            Support::Unavailable => None,
        })
        .collect();
    if list.is_empty() {
        "nothing yet".into()
    } else {
        list.join(", ")
    }
}

fn print(backend: &dyn DisplayBackend, display: &Display, show_modes: bool) {
    let main = if display.is_main { " [main]" } else { "" };
    println!("{}{}", display.name, main);
    println!("  id:       {}", display.id);
    match (display.rotation.degrees(), &display.current) {
        (0, _) | (_, None) => println!("  rotation: {}", display.rotation.degrees()),
        (degrees, Some(mode)) => {
            let (w, h) = mode.desktop_size(display.rotation);
            println!("  rotation: {degrees} (desktop {w}x{h})");
        }
    }
    if let Some(mode) = &display.current {
        println!("  current:  {}", describe(mode));
        let pixels = (mode.pixel_width, mode.pixel_height);
        if let Some(value) = display.size_mm.and_then(|size| ppi(pixels, size)) {
            // Based on the framebuffer, which can differ from the panel's pixels.
            println!("  rendered PPI: {value:.0}");
        }
    }
    println!("  can change: {}", changeable(backend, display));
    if show_modes {
        println!("  modes:");
        for mode in &display.modes {
            println!("    {}", describe(mode));
        }
    }
}

fn main() -> ExitCode {
    let mut mock = false;
    let mut command = None;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--mock" => mock = true,
            "list" | "modes" if command.is_none() => command = Some(arg),
            _ => {
                eprintln!("usage: deck-cli [--mock] [list|modes]");
                return ExitCode::from(2);
            }
        }
    }
    let show_modes = command.as_deref() == Some("modes");

    let backend: Result<Box<dyn DisplayBackend>, Error> = if mock {
        Ok(Box::new(MockBackend::new()))
    } else {
        os_backend()
    };
    let result = backend.and_then(|backend| {
        for display in &backend.displays()? {
            print(backend.as_ref(), display, show_modes);
        }
        Ok(())
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
