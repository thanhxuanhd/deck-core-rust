//! W3 spike tool: read and set Windows display scaling.
//!
//!     scale                    show each display's scale
//!     scale set <n> <percent>  change display n; type y within 15 s to keep
//!
//! Build from WSL with:
//!     cargo zigbuild -p deck-platform-windows --example scale --target x86_64-pc-windows-gnu

#[cfg(all(windows, feature = "unofficial"))]
fn main() -> std::process::ExitCode {
    match spike::run(std::env::args().skip(1).collect()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(all(windows, feature = "unofficial")))]
fn main() {
    eprintln!("this tool needs Windows and the `unofficial` feature");
}

#[cfg(all(windows, feature = "unofficial"))]
mod spike {
    use std::io::{self, BufRead, Write};
    use std::sync::mpsc;
    use std::time::Duration;

    use deck_platform::DisplayBackend;
    use deck_platform_windows::WindowsBackend;

    const TIMEOUT: Duration = Duration::from_secs(15);

    pub fn run(args: Vec<String>) -> Result<(), String> {
        let mut backend = WindowsBackend;
        let displays = backend.displays().map_err(|e| e.to_string())?;
        match args
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice()
        {
            [] => {
                for (i, display) in displays.iter().enumerate() {
                    match backend.scale(&display.id) {
                        Ok(info) => println!(
                            "{}. {}: {}% (recommended {}%, offered {:?})",
                            i + 1,
                            display.name,
                            info.current,
                            info.recommended,
                            info.offered
                        ),
                        Err(e) => println!("{}. {}: {e}", i + 1, display.name),
                    }
                }
                Ok(())
            }
            ["set", number, percent] => {
                let display = number
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| displays.get(n.wrapping_sub(1)))
                    .ok_or("no such display number")?;
                let percent: u32 = percent.parse().map_err(|_| "percent must be a number")?;
                let before = backend.scale(&display.id).map_err(|e| e.to_string())?;
                backend
                    .set_scale(&display.id, percent)
                    .map_err(|e| e.to_string())?;
                let after = backend.scale(&display.id).map_err(|e| e.to_string())?;
                println!(
                    "{}: {}% -> {}% (read back)",
                    display.name, before.current, after.current
                );
                if ask() {
                    println!("Kept.");
                    return Ok(());
                }
                backend
                    .set_scale(&display.id, before.current)
                    .map_err(|e| format!("restoring {}% failed: {e}", before.current))?;
                let restored = backend.scale(&display.id).map_err(|e| e.to_string())?;
                println!("Restored {}%.", restored.current);
                Ok(())
            }
            _ => Err("usage: scale [set <n> <percent>]".into()),
        }
    }

    /// True only if the user types y within the timeout.
    fn ask() -> bool {
        eprint!("Keep? Type y and Enter within {} s: ", TIMEOUT.as_secs());
        let _ = io::stderr().flush();
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = io::stdin().lock().read_line(&mut line);
            let _ = send.send(line);
        });
        let answer = receive.recv_timeout(TIMEOUT).unwrap_or_default();
        eprintln!();
        matches!(answer.trim(), "y" | "Y" | "yes")
    }
}
