mod args;

use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

use args::{Args, Command, LayoutCommand, SetArgs};
use deck_core::{ppi, Change, Configuration, Display, DisplaySettings, Mode, Setting, Support};
use deck_layouts::{Layout, Store};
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
    if let Some(profiles) = &display.color_profiles {
        let name = |id: &str| profiles.get(id).map_or(id, |p| p.name.as_str()).to_string();
        println!("  colour profile: {}", name(&profiles.current));
        if profiles.offered.len() > 1 {
            let others: Vec<String> = profiles
                .offered
                .iter()
                .map(|p| format!("{} ({})", p.name, p.id))
                .collect();
            println!("    offered: {}", others.join("; "));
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
        color_profile: args::color_profile(display, set).map_err(Error)?,
    };
    let caps = backend.capabilities(&display.id)?;
    let before = backend.snapshot()?;
    let after = before.with_change(&change, display, &caps)?;
    if after == before {
        println!("{} already uses these settings.", display.name);
        return Ok(());
    }

    print_changes(&displays, &before, &after);
    confirm(backend, &after)
}

/// Settings of one display on one line, with profile names where known.
fn settings_text(display: Option<&Display>, settings: &DisplaySettings) -> String {
    let mut text = format!(
        "{} rotation {}",
        describe(&settings.mode),
        settings.rotation.degrees()
    );
    if let Some(scale) = settings.desktop_scale {
        text += &format!(", desktop scale {:.0}%", scale * 100.0);
    }
    if let Some(id) = settings.color_profile.as_deref() {
        let profiles = display.and_then(|d| d.color_profiles.as_ref());
        let name = profiles.and_then(|ps| ps.get(id)).map_or(id, |p| &p.name);
        text += &format!(", colour profile {name}");
    }
    text
}

/// "from ... to ..." for every display whose settings differ.
fn print_changes(displays: &[Display], before: &Configuration, after: &Configuration) {
    for new in &after.displays {
        let Some(old) = before.get(&new.id).filter(|old| *old != new) else {
            continue;
        };
        let display = displays.iter().find(|d| d.id == new.id);
        println!("{}:", display.map_or(new.id.as_str(), |d| &d.name));
        println!("  from {}", settings_text(display, old));
        println!("  to   {}", settings_text(display, new));
    }
}

/// Applies `config` and asks whether to keep it.
fn confirm(backend: &mut dyn DisplayBackend, config: &Configuration) -> Result<(), Error> {
    let outcome = apply_with_confirm(backend, config, REVERT_AFTER, ask)?;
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

fn layout(
    backend: &mut dyn DisplayBackend,
    store: &Store,
    command: &LayoutCommand,
) -> Result<(), Error> {
    let error = |e: deck_layouts::Error| Error(e.0);
    match command {
        LayoutCommand::List => {
            let layouts = store.load().map_err(error)?;
            if layouts.is_empty() {
                println!("No layouts saved. Save one with: deck-cli layout save NAME");
                return Ok(());
            }
            let displays = backend.displays().unwrap_or_default();
            for layout in layouts {
                println!("{}", layout.name);
                for saved in &layout.displays {
                    let display = displays.iter().find(|d| d.id == saved.settings.id);
                    let note = if display.is_some() {
                        ""
                    } else {
                        " (not connected)"
                    };
                    println!(
                        "  {}{note}: {}",
                        saved.name,
                        settings_text(display, &saved.settings)
                    );
                }
            }
            println!("({})", store.path().display());
        }
        LayoutCommand::Save(name) => {
            let layout = Layout::capture(name, &backend.displays()?).map_err(error)?;
            let (name, count) = (layout.name.clone(), layout.displays.len());
            let replaced = store.put(layout).map_err(error)?;
            let verb = if replaced { "Replaced" } else { "Saved" };
            let plural = if count == 1 { "" } else { "s" };
            println!("{verb} layout {name:?} ({count} display{plural}).");
        }
        LayoutCommand::Apply(name) => {
            let layout = store.get(name).map_err(error)?;
            let displays = backend.displays()?;
            let before = backend.snapshot()?;
            let caps = |id: &deck_core::DisplayId| backend.capabilities(id).unwrap_or_default();
            let plan = layout.plan(&displays, &before, caps).map_err(error)?;
            for name in &plan.missing {
                println!("Skipping {name}: not connected.");
            }
            if plan.config == before {
                println!("The displays already match layout {:?}.", layout.name);
                return Ok(());
            }
            print_changes(&displays, &before, &plan.config);
            confirm(backend, &plan.config)?;
        }
        LayoutCommand::Delete(name) => {
            let removed = store.remove(name).map_err(error)?;
            println!("Deleted layout {:?}.", removed.name);
        }
    }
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
        Command::Layout(command) => Store::default_location(mock)
            .map_err(|e| Error(e.0))
            .and_then(|store| layout(backend.as_mut(), &store, command)),
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
