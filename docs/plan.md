# deck-core-rust implementation plan

Based on [ADR-0001](adr/0001-cross-platform-architecture.md). Written 2026-12-08.

## Approach: agree the contract first, then work in parallel

| Option | Strength | Weakness |
|---|---|---|
| A. Finish macOS end to end, then other OSes | Simple, early demo | Others wait; the model may not fit Windows or Linux |
| **B. Shared model, trait and mock backend first (chosen)** | UI and backends progress in parallel, testable without monitors | A few days before visible features; the contract may still change |

To limit B's weakness, do the read-only Windows and Linux listing (W1, L1) early.

Size: **S** up to half a day, **M** 1-2 days, **L** 3-5 days. These are rough guesses.
Each task should be one pull request.

## Phase 0: Foundation

| ID | Task | Size | Needs | Done when |
|---|---|---|---|---|
| F1 | Run `list` and `modes` on a real Mac; fix what breaks | S | - | Output matches System Settings |
| F2 | Git repository and CI on macOS, Windows, Linux (fmt, clippy, test) | S | - | All three are green |

## Phase 1: Contract (blocks the parallel tracks)

| ID | Task | Size | Needs | Done when |
|---|---|---|---|---|
| C1 | Stable `DisplayId` (not just the OS number) | S | F1 | Type used by model and trait |
| C2 | `Capabilities`: supported / unofficial / unavailable per setting | S | C1 | Unit tests |
| C3 | `Change` and `Configuration` types with validation | M | C2 | Invalid modes are rejected in tests |
| C4 | Extend `DisplayBackend`: capabilities, snapshot, apply | S | C3 | macOS crate still builds |
| C5 | `MockBackend` with two fake displays | S | C4 | CLI runs against it on any OS |
| C6 | Safe apply: apply, confirm, revert after 15 s | M | C5 | Tests cover keep, reject, timeout, failure |

## Track A: macOS

| ID | Task | Size | Needs | Done when |
|---|---|---|---|---|
| M1 | Friendly names (NSScreen `localizedName`) | S | F1 | Names match System Settings |
| M2 | Stable ID from the display UUID | S | C1 | Same ID after reconnect and reboot |
| M3 | Clean mode list: remove duplicates and unusable modes | S | F1 | No repeated lines |
| M4 | Set resolution and refresh rate | M | C4 | Change applies and restores |
| M5 | `deck-cli set` with safe apply | S | C6, M4 | Unanswered prompt restores the old mode |
| M6 | Spike: rotation (private API) | M | M4 | Written go / no-go |
| M7 | Spike: color profile (ColorSync) | M | M2 | List and switch profiles on one display |

## Track B: App UI (egui, built on the mock)

| ID | Task | Size | Needs | Done when |
|---|---|---|---|---|
| U1 | `deck-app` window with display picker | M | C5 | Select a display by name |
| U2 | Resolution, refresh rate and scale controls | M | U1 | Only supported options appear |
| U3 | Keep / Revert dialog with countdown | S | U2, C6 | Timeout reverts |
| U4 | Connect the macOS backend | S | U3, M1, M4 | Real change from the window |
| U5 | Errors, display plug / unplug refresh | M | U4 | Unplugging does not crash |

## Track C: Windows

| ID | Task | Size | Needs | Done when |
|---|---|---|---|---|
| W1 | List displays, names, modes | M | C4 | Matches Windows Settings |
| W2 | Resolution, refresh rate, rotation | M | W1, C6 | Safe apply works |
| W3 | Spike: scale (undocumented parameters) | M | W1 | Go / no-go and tested Windows builds |
| W4 | Color profile | M | W1 | List and switch |

## Track D: Linux (one desktop first)

| ID | Task | Size | Needs | Done when |
|---|---|---|---|---|
| L0 | Choose the first desktop: **GNOME on Wayland** (decided 2026-12-11) | S | - | Decision recorded |
| L1 | List displays and modes over Mutter D-Bus | M | C4, L0 | Matches GNOME Settings |
| L2 | Resolution, refresh rate, scale, rotation | L | L1, C6 | Safe apply works |
| L3 | Color profile through colord | M | L1 | List and switch |
| L4 | Next backend: **X11 (RandR)** (chosen 2026-12-11; KDE Wayland later) | L | L2 | Same checks pass |

## Phase 2: Release

| ID | Task | Size | Needs | Done when |
|---|---|---|---|---|
| R1 | Saved profiles | M | U4 | Save and restore a layout |
| R2 | Tray menu | M | R1 | Switch profile from the tray |
| R3 | macOS signing, notarization, DMG | M | U5 | Installs on a clean Mac |
| R4 | Windows and Linux packages | M | W2, L2 | Installs on clean machines |

## Milestones

| Milestone | Tasks | Result |
|---|---|---|
| 1. Trustworthy listing | F1, F2, M1, M3 | Correct names and modes on macOS |
| 2. Safe change from CLI | C1-C6, M2, M4, M5 | Resolution changes with auto-revert |
| 3. macOS app | U1-U5 | Usable window |
| 4. Windows and Linux | W1, W2, L0-L2 | Core settings on three OSes |
| 5. Release | M6, M7, W3, W4, L3, R1-R4 | Installable v1 (spike results decide extras) |

## Working in parallel

- One developer: F, then C, M1-M5, U, W, L, R.
- Two or three: after C5, split into macOS, UI, and Windows or Linux.
- F2 and L0 can start right away alongside F1; M1 and M3 follow F1.
- Each backend owner needs real hardware; CI cannot test monitor changes.

## Status (2026-12-11)

- [ ] F1: waiting for a run on a real Mac.
- [ ] F2: workflow written (`.github/workflows/ci.yml`) and the repository has a remote, but `main` has not been pushed since the first commit, so CI has not run on C, U or W work yet.
- [x] C1-C6: implemented and unit-tested on Linux; the macOS crate passes `cargo clippy --target aarch64-apple-darwin` but has not run on a Mac.
  - C1 `DisplayId` is opaque (`backend:key`). macOS uses an interim `macos-cg:<number>` until M2.
  - C4 macOS reports no capabilities and `apply` returns an error until M4.
  - C5 `deck-cli --mock`.
  - C6 `PendingApply` (start / poll / keep / revert) for the UI, `apply_with_confirm` for the CLI. A failed apply restores the snapshot before it returns.
- [x] U1-U3: `deck-app` (egui 0.38) on the mock backend. Logic in `model.rs`, unit-tested; `ui.rs` tested headlessly with `egui_kittest`, which also checks accessibility. Launched under WSLg; not yet tried on macOS or Windows.
  - U1: picker on the left. Repeated names get " (2)", " (3)".
  - U2: offers only modes reachable through settings the backend can change; unavailable settings are hidden; unofficial ones are marked.
  - U3: modal Keep / Revert with a countdown; the picker is locked while it is open.
- [x] W1: `deck-platform-windows`, read-only. Checked on real hardware (Windows 11 build 26320, ASUS PA279 4K + ARZOPA portable rotated 90°), cross-built from WSL with cargo-zigbuild: names, main display, rotation and modes agree with what Windows reports.
  - ID: the monitor device path (EDID vendor/product + connector UID).
  - Modes: deepest colour depth only, de-duplicated, rotated to match the desktop; GDI's rounded-down rates (59, 119) are restored to 59.94, 119.88 Hz. This is a heuristic; W2 can read exact rates for the current mode from DisplayConfig.
  - Not yet: physical size (needs EDID), so no PPI line; `deck-app` still uses the mock.
- [x] Pre-W2 review fixes:
  - `Mode` sizes are always unrotated; `Mode::desktop_size(rotation)` gives what the desktop sees. Windows now converts GDI's rotated modes back (checked on the rotated ARZOPA); macOS is assumed to match (check in F1).
  - A failed revert no longer loses the old settings: `PendingApply` comes back inside `RevertFailed` and is retried every `RETRY_AFTER` (1 s) by `poll`; `apply_with_confirm` retries once. `deck-app` keeps retrying and says so in the dialog.
  - `deck-app` reads capabilities once per reload instead of several times a frame.
  - Windows skips a display it cannot read instead of failing the whole list.
- [~] W2: code done; real-hardware run still to do with the user. `deck-platform-windows` can now change resolution, refresh rate and rotation.
  - Uses `ChangeDisplaySettingsEx`: every changed display is checked with `CDS_TEST`, saved with `CDS_NORESET`, then switched in one call; unchanged displays are left alone. `modes::to_raw` reverses `modes::clean`, so 59.94 Hz goes back as GDI's 59. Scale (W3) will need DisplayConfig.
  - `deck-backends` picks the OS backend for both binaries. `deck-cli set <display> [--res WxH] [--hz N] [--scale N] [--rotate DEG]` uses safe apply with a 15 s stdin prompt. `list` numbers the displays for `set`.
  - `deck-app` uses the real backend on macOS and Windows (fake displays with `--mock` or on Linux) and has a Rotation control.
  - Tried once by accident: switching the ASUS to 800x600 and reverting worked. Still to check: keep, timeout, rotating the ARZOPA, and the window on Windows.
- [~] W3: reading the scale works on both monitors; the core has a separate `DesktopScale` setting, wired into Windows `apply`, safe apply, `deck-app` and `deck-cli set --scale`. Setting it on real hardware has not run yet. See [spikes/w3-windows-scale.md](spikes/w3-windows-scale.md) for results, checks still to do and the contract question.
- [~] W4: code done; reading checked on real hardware, switching not yet run.
  - Core: `Display::color_profiles` (`current` + `offered`, each with an id and a name), `color_profile` in `DisplaySettings` and `Change`, `Invalid::UnsupportedProfile`. Safe apply restores it like any other setting. The mock has two profiles per display.
  - Windows uses the documented WCS display association calls (`ColorProfileGetDisplayList` / `…Default` / `…SetDisplayDefaultAssociation` / `…Add…` / `…Remove…`, Windows 10 2004+), in the scope Windows reports for the display. Only standard (SDR) profiles: a display in advanced colour (HDR) reports none.
  - Usually no profile is associated, and Windows assumes sRGB. That state is offered as the profile `none`, so a change from it reverts exactly (the added association is removed). Choosing `none` removes every association of that display. Installed `.icm`/`.icc` monitor profiles are offered too; picking one that is not associated adds it.
  - Names come from the profile's ICC `desc` tag (`icc.rs`, v2 and v4), else the file name. The choice and step logic is in `profiles.rs`; both are unit-tested on every OS. `examples/colors.rs` lists each display's profiles or why there are none.
  - On the ASUS and the ARZOPA: no association (scope system-wide); offered `none` and "sRGB IEC61966-2.1".
  - `deck-cli set <display> --profile NAME` (name or file name); `list` shows the profile; `deck-app` has a Colour profile control.
  - Still to check: switching to sRGB and reverting; whether a system-wide association needs administrator rights; how Settings shows the result.
- [~] U5: done on the mock and built for Windows; unplugging a real monitor not yet tried. Started before U4, using the Windows backend in its place.
  - `DisplayBackend::fingerprint`: a cheap value that changes when displays come, go or change mode. `deck-app` asks for it every 2 s (`CHECK_EVERY`) and reads displays again only when it changes. Windows hashes `QueryDisplayConfig` plus the desktop scale: under 0.1 ms on the ASUS + ARZOPA, against about 300 ms for `displays` (600 ms with capabilities), which is too slow to poll on the UI thread. Changes to the colour profile alone are not noticed. macOS returns `None` for now, so it only reloads on Refresh.
  - The selection moves to another display if its display is unplugged. Edits that have not been applied survive when a different display comes or goes. The message says "X disconnected." / "X connected.", added to a Keep / Revert result rather than replacing it. Applying to a display unplugged since the last check says it is no longer connected.
  - Safe apply restores only displays that are still connected (`Configuration::retain_connected`), so unplugging during the countdown no longer makes the revert fail and retry forever. A monitor plugged back in may come back with the changed settings, as Windows remembers them per monitor.
  - Mock: `unplug`, `plug_all` and a fingerprint, for tests.
  - Still to check on Windows: unplug and replug the ARZOPA while `deck-app` is open, with and without a pending change.
- [~] R1: done on the mock; saving and planning checked on real hardware, restoring a changed layout not yet run. Called "layouts" in code and UI, so they are not confused with colour profiles.
  - New crate `deck-layouts`: `Layout::capture` saves every display's settings with its name; `Layout::plan` turns a layout back into a configuration through `with_change`, so the usual checks apply. Displays not connected are skipped and named. A mode or profile no longer offered, or a setting that cannot be changed, fails with the display's name. A saved scale or profile is skipped on a display that no longer reports one.
  - `Store`: `layouts.json` (format version 1) in `%APPDATA%\deck`, `~/Library/Application Support/deck` or `$XDG_CONFIG_HOME/deck`; `DECK_CONFIG_DIR` overrides. `--mock` uses `layouts-mock.json`. Names are matched ignoring case; saving a name again replaces that layout in place. Written through a temporary file and renamed. A damaged file or one from a newer format is reported and never overwritten. File tests also pass as a Windows build.
  - `deck-cli layout list|save NAME|apply NAME|delete NAME`; `apply` prints from/to per display and uses the 15 s prompt. `DisplayId::parse` reads saved IDs back.
  - `deck-app`: a Layouts section under the display list (Restore, Delete, save current settings as a name). Restoring opens the Keep / Revert dialog; skipped displays are mentioned with the result.
  - On the ASUS + ARZOPA (file in a scratch folder): both displays saved with desktop scale and colour profile, and planning that layout straight away is a no-op, so restoring an unchanged setup does nothing.
  - Still to check: change a setting, restore the layout, keep and revert.
- [~] R2: built and lint-clean for Windows and macOS; not yet run. Uses `tray-icon` 0.28 on Windows and macOS only: on Linux it needs GTK and AppIndicator, and GNOME shows no tray icons without an extension, so the Linux tray waits for L0.
  - The menu lists saved layouts, ticks the one the displays already match (`Layout::matches`), then Open Deck and Quit. Layouts are disabled while a change awaits Keep / Revert. What the menu shows (`tray::items`) is plain data, tested on every OS; the menu is rebuilt only when it changes.
  - Choosing a layout restores it and brings the window forward, because the Keep / Revert dialog has to be seen to be answered. On Windows a left click on the icon opens the window and a right click opens the menu; on macOS any click opens the menu.
  - With a tray, closing the window hides it; Quit exits. Model ticks moved to `App::logic`, which eframe 0.38 also calls while the window is hidden, so the revert countdown and display checks go on in the tray.
  - Fixed while here: quitting with a change awaiting an answer now reverts it (`on_exit`). Before, closing the window during the countdown left the change applied.
  - Still to check on Windows: icon and menu appear, restoring from the tray, hide on close and reopen, Quit. Then on a Mac.
- [x] L0: GNOME on Wayland first (decided 2026-12-11). Reasons: the most used Linux desktop, and Mutter offers one documented D-Bus interface (`org.gnome.Mutter.DisplayConfig`) that covers resolution, refresh rate, per-display scale and rotation, with a "verify" step like Windows' `CDS_TEST`. KDE (KScreen) or X11 (RandR) is L4. The backend lives in the `deck-platform-linux` crate the ADR names, so L4 adds a module next to it.
- [~] L1: done against a fake Mutter; not yet run on a real GNOME session (none here: WSLg is not GNOME). `GnomeBackend` reads `GetCurrentState` over the session bus with `zbus` 5 (already in the lockfile through eframe).
  - Each connected, enabled monitor is a display. A monitor that is turned off is not listed, since it has no current mode. Name: Mutter's `display-name` (what GNOME Settings shows), else vendor and product, else the connector. Main display: the primary logical monitor. Physical size from `width-mm` / `height-mm`.
  - ID: `gnome:<vendor>:<product>:<serial>`, as GNOME itself recognises a monitor, so it survives changing ports. The connector is added only when two monitors would share an ID (same model, or no serial).
  - Modes: Mutter's modes are physical pixels and unrotated, which is what the core expects. Interlaced and variable-refresh (VRR) copies are left out, except the current mode. Scale is a separate `DesktopScale` (like Windows): the logical monitor's scale, offered from the current mode's `supported-scales`, recommended from its `preferred-scale`.
  - `fingerprint` is Mutter's configuration serial, which it raises on every change, hot-plug included.
  - If Mutter does not answer, the CLI says so and suggests `--mock`; `deck-app` falls back to fake displays and shows why.
- [~] L2: done against a fake Mutter; not yet run on real GNOME. `apply` sends the whole layout to `ApplyMonitorsConfig`, first with method *verify* (nothing changes if Mutter refuses, and its reason is shown), then *temporary*.
  - Mutter turns off any monitor left out, so every logical monitor is always sent, with the current settings for displays the configuration does not name. Underscanning and colour mode are passed back unchanged, and so is the layout mode where Mutter lets it change.
  - Neighbours move when a display changes size (`mutter::relayout`): what lies wholly to its right moves by its change in width, what lies wholly below by its change in height, then the layout starts at 0, 0 again. Rows and columns stay joined; an unusual layout may still be refused by verify.
  - Rotation is the transform modulo 4; a flipped transform stays flipped. Mirrored displays share one logical monitor, so a change that gives them different rotations or scales is refused with a message. A scale the new mode does not offer is refused before anything is sent. With `global-scale-required` (Mutter on X11) the scale is not offered.
  - Tests: the conversion and planning logic run on every OS. On Linux, a fake Mutter served over a peer-to-peer D-Bus connection checks the real message types: reading, verify then apply, a refused verify, and safe apply's revert.
  - **Kept changes are not saved yet.** *Temporary* is lost at logout and may be replaced when a monitor is plugged in. Mutter's *persistent* method saves to `monitors.xml`, but GNOME Shell then shows its own "Keep changes?" dialog with its own timer, which would compete with deck's. Options: call *persistent* once the user keeps the change (a second dialog, but only GNOME's own) through a new optional trait call made by `PendingApply::keep`; or write `monitors.xml` ourselves (unsupported). Decide after trying on real GNOME.
  - Still to check on real GNOME: names and IDs match GNOME Settings; which way transform 1 turns compared with the core's clockwise `Deg90` (Mutter says only "90°"); a scale change moves the neighbour correctly; verify errors read well; the fingerprint changes on hot-plug.
- [~] L3: done against a fake colord; not yet run on real GNOME. Colour profiles come from colord on the system bus (`org.freedesktop.ColorManager`), the service GNOME Settings' Colour panel uses; GNOME's settings daemon loads a device's default profile into the display.
  - A Mutter monitor is matched to colord's display device by the connector GNOME records in the device's metadata (`XRANDR_name`, the same key on Wayland), else by a serial only one device has.
  - Same model as W4 (`colord.rs`, tested on every OS): the profile ID is colord's `ProfileId`, the name its title, else the file name. Offered: `none` first, then the device's profiles (the first is the one in use), then installed display profiles. Choosing an associated profile calls `MakeProfileDefault`; an installed one is added (`AddProfile`, relation "hard") and then made default; `none` removes every association, so a change from `none` reverts exactly. Going from one associated profile to an added one and back leaves the added one associated but not in use, as on Windows.
  - `apply` no longer calls Mutter when the layout would not change, so a profile change alone (or reverting one) causes no mode set.
  - If the system bus or colord does not answer, the setting is just unavailable; the rest works.
  - Tests: the fake colord, served over a peer-to-peer connection like the fake Mutter, checks reading, matching by serial, and switching to an installed profile and back through safe apply.
  - Still to check on real GNOME: devices match (metadata key, serials); whether polkit lets an active session change a device without a password prompt (deck does not ask for interactive authorisation yet); that GNOME Settings shows the change and the display really changes.
- [~] L4: X11 through RandR 1.3+, done against plain data; reading checked on WSLg's Xwayland, changing not yet run on a real X11 desktop. Chosen over KDE because it covers every X11 desktop (Xfce, Cinnamon, MATE, KDE on X11, i3...) with one documented API, and Xwayland here lets reading be checked. KDE on Wayland (KScreen's Wayland protocols) stays for later.
  - `deck-backends` tries GNOME first (Mutter answers on X11 too, with per-display scale where it can), then `X11Backend` if `$DISPLAY` is set. `x11rb` 0.13 (already in the lockfile through winit), pure-Rust connection.
  - Plain Rust in `randr.rs`, tested on every OS; `x11.rs` only reads and sends. Each connected output shown by a CRTC is a display. Name: the EDID monitor name, else the connector. ID: `x11:<vendor>:<product>:<serial>` from the EDID (`edid.rs`), the connector added when two would share one or there is no serial; with no EDID, `x11:<connector>`. Main display: the RandR primary, else the one at the top left.
  - Modes: the output's mode list, preferred first; interlaced and double-scan modes left out except the current one; repeats (same size and rate, other timings) shown once, keeping the current timings when they match. Refresh is worked out from the timings, as `xrandr` does. RandR turns counter-clockwise, so the core's 90° is RandR's 270°; reflection bits are kept.
  - Scale is not offered: X11 has one DPI for the whole screen. Rotation only where the CRTC supports all four turns.
  - `apply`: `State::steps` plans every request (tested): neighbours move as on GNOME (`layout::relayout`, now shared), CRTCs whose old place would not fit the new screen are turned off first, then `RRSetScreenSize` (DPI kept), then each changed CRTC. Sent with the server grabbed. A layout larger than the server allows, a rotation the CRTC lacks, or mirrored outputs given different settings are refused before anything is sent.
  - Colour profiles through colord as on GNOME (`colord_bus::Profiles`, now shared by both backends); X11 is where colord's `XRANDR_name` comes from.
  - `fingerprint`: a hash of the screen resources' two timestamps, one round trip that does not probe hardware.
  - Xwayland (another Wayland desktop, or WSLg here): displays are listed but nothing is offered and `apply` refuses. On WSLg `deck-cli list` shows the two RDP outputs, read-only.
  - Still to check on a real X11 desktop: names and IDs; that 90° turns clockwise; a resolution change moving the neighbour; keep, revert and timeout; hot-plug changing the fingerprint; colord matching.
- [~] R4: packages build; the Linux packages and the Windows zip are checked, the MSI is written but not yet built. All binaries are cross-built with cargo-zigbuild, as in development, so one path is tested.
  - `packaging/build-linux.sh`: `deck_<version>_amd64.deb` and `deck-<version>-x86_64-linux.tar.gz` (`bin/`, `share/`), with a desktop entry (`deck-app.desktop`) and an SVG icon. Built against glibc 2.31, so it runs on Debian 11, Ubuntu 20.04 and later (the binary needs `GLIBC_2.30` at most). The display libraries are opened at run time, so the `.deb` names them: `libxkbcommon0`, `libegl1`, Wayland or X11, and `colord` recommended. The maintainer address is a placeholder (`deck@example.invalid`).
  - `packaging/build-windows.sh`: `deck-<version>-x86_64-windows.zip` (portable), and with `--msi` a per-user MSI from `packaging/windows/deck.wxs` (WiX 4+): `%LOCALAPPDATA%\Programs\Deck`, Start menu shortcut, the folder on the user's PATH for `deck-cli`, no administrator rights; upgrades replace older versions (fixed UpgradeCode); saved layouts are kept on uninstall.
  - The icon is drawn in code (`deck-app/src/icon.rs`) and shared by the window, the tray and the installer's `.ico` (`cargo run -p deck-app --example write_ico`); the SVG draws the same shapes. The window now has the icon and the app ID `deck-app`, matching the desktop entry.
  - Windows release builds of `deck-app` no longer open a console window. Release binaries are stripped.
  - `.github/workflows/release.yml`: on a `v*` tag, builds everything on Ubuntu, the MSI on a Windows runner (`dotnet tool install wix`), and attaches all of it to a draft release. Not run yet (F2: nothing is pushed).
  - Checked: `.deb` contents and control file; binaries unpacked from it run (`deck-cli` lists displays, `deck-app` opens under WSLg); the zipped `deck-cli.exe` lists the real monitors; `deck-app.exe` is a GUI-subsystem program.
  - Still to check: build and install the MSI on Windows (shortcut, PATH, uninstall, upgrade); install the `.deb` with `apt` on a clean Debian 11 or Ubuntu; the `.exe` files carry no embedded icon yet (needs a resource compiler), so Explorer shows the default icon for the file itself; the installers are unsigned, so SmartScreen will warn.
- Next: M1-M5 need a Mac (then U4). R3 needs a Mac. L1-L4 need a GNOME machine and an X11 desktop to check. R2 could add a Linux tray for X11 desktops, which show tray icons.
