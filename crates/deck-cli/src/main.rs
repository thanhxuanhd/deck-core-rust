mod args;

use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

use args::{Args, Command, SetArgs};
use deck_core::{ppi, Change, Display, Mode, Setting, Support};
use deck_platform::{apply_with_confirm, Answer, DisplayBackend, Error, Outcome, REVERT_AFTER};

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

fn print(backend: &dyn DisplayBackend, number: usize, display: &Display, show_modes: bool) {
    let main = if display.is_main { " [main]" } else { "" };
    println!("{number}. {}{}", display.name, main);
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
    if let Some(scale) = &display.desktop_scale {
        let recommended = scale.recommended.map_or(String::new(), |r| {
            format!(", recommended {:.0}%", r * 100.0)
        });
        let offered: Vec<String> = scale
            .offered
            .iter()
            .map(|o| format!("{:.0}%", o * 100.0))
            .collect();
        println!(
            "  desktop scale: {:.0}%{recommended} (offered {})",
            scale.current * 100.0,
            offered.join(", ")
        );
    }
    println!("  can change: {}", changeable(backend, display));
    if show_modes {
        println!("  modes:");
        for mode in &display.modes {
            println!("    {}", describe(mode));
        }
    }
}

fn list(backend: &dyn DisplayBackend, show_modes: bool) -> Result<(), Error> {
    for (index, display) in backend.displays()?.iter().enumerate() {
        print(backend, index + 1, display, show_modes);
    }
    Ok(())
}

/// Waits up to `timeout` for a line on stdin. `None` when time runs out.
fn ask(timeout: Duration) -> Option<Answer> {
    eprint!(
        "Keep these settings? Type y and Enter within {} s; anything else reverts: ",
        timeout.as_secs_f64().round()
    );
    let _ = io::stderr().flush();
    let (send, receive) = mpsc::channel();
    // The reader may outlive a timeout; the process exits soon after anyway.
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = io::stdin().lock().read_line(&mut line);
        let _ = send.send(line);
    });
    let Ok(line) = receive.recv_timeout(timeout) else {
        eprintln!();
        return None;
    };
    if !line.ends_with('\n') {
        eprintln!(); // End of input: finish the prompt line.
    }
    let keep = matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes");
    Some(if keep { Answer::Keep } else { Answer::Revert })
}

fn set(backend: &mut dyn DisplayBackend, set: &SetArgs) -> Result<(), Error> {
    let displays = backend.displays()?;
    let display = args::find_display(&displays, &set.display).map_err(Error)?;
    let mode = args::choose_mode(display, set).map_err(Error)?;
    let change = Change {
        id: display.id.clone(),
        mode,
        rotation: set.rotation,
        desktop_scale: args::desktop_scale(display, set).map_err(Error)?,
    };
    let caps = backend.capabilities(&display.id)?;
    let before = backend.snapshot()?;
    let after = before.with_change(&change, display, &caps)?;
    if after == before {
        println!("{} already uses these settings.", display.name);
        return Ok(());
    }

    let (old, new) = (before.get(&display.id), after.get(&display.id));
    if let (Some(old), Some(new)) = (old, new) {
        println!("{}:", display.name);
        let scale = |s: Option<f64>| {
            s.map_or(String::new(), |s| {
                format!(", desktop scale {:.0}%", s * 100.0)
            })
        };
        println!(
            "  from {} rotation {}{}",
            describe(&old.mode),
            old.rotation.degrees(),
            scale(old.desktop_scale)
        );
        println!(
            "  to   {} rotation {}{}",
            describe(&new.mode),
            new.rotation.degrees(),
            scale(new.desktop_scale)
        );
    }
    let outcome = apply_with_confirm(backend, &after, REVERT_AFTER, ask)?;
    println!(
        "{}",
        match outcome {
            Outcome::Kept => "Changes kept.",
            Outcome::Reverted => "Previous settings restored.",
            Outcome::TimedOut => "No answer in time; previous settings restored.",
        }
    );
    Ok(())
}

fn main() -> ExitCode {
    let Args { mock, command } = match args::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("error: {error}\n\n{}", args::USAGE);
            return ExitCode::from(2);
        }
    };
    let result = deck_backends::backend(mock).and_then(|mut backend| match &command {
        Command::List { modes } => list(backend.as_ref(), *modes),
        Command::Set(args) => set(backend.as_mut(), args),
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
