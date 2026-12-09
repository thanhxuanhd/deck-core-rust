//! W4 check tool: shows each display's colour profiles, or why Windows
//! reports none. Read-only.
//!
//! Build from WSL with:
//!     cargo zigbuild -p deck-platform-windows --example colors --target x86_64-pc-windows-gnu

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    let report = match deck_platform_windows::WindowsBackend.color_report() {
        Ok(report) => report,
        Err(error) => {
            eprintln!("error: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    for (name, profiles) in report {
        println!("{name}");
        match profiles {
            Ok(profiles) => {
                for p in &profiles.offered {
                    let mark = if p.id == profiles.current { "*" } else { " " };
                    println!("  {mark} {}  ({})", p.name, p.id);
                }
            }
            Err(why) => println!("  none: {why}"),
        }
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(not(windows))]
fn main() {
    eprintln!("this tool needs Windows");
}
