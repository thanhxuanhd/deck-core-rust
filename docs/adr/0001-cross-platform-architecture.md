# ADR-0001: Cross-platform display settings manager

**Status:** Proposed
**Date:** 2026-12-08
**Deciders:** Trang Tran

## Context

A Rust desktop app for Windows, macOS and Linux. The user picks a display by name
and changes its resolution, refresh rate, scale, rotation, color profile and
related settings, including options the OS settings screen hides or limits.

Forces:
- Every OS exposes these settings differently; some only through unofficial APIs.
- A bad mode can leave a screen black, so every change must be reversible.
- Display names are not unique (two identical monitors), so identity needs more than the name.

## Decision

A Cargo workspace: platform-independent core, one backend per OS behind a trait,
and a thin UI (egui/eframe for the first version).

```
crates/
  deck-core/              display model, validation, profiles, revert logic; no OS calls
  deck-platform/          DisplayBackend trait
  deck-platform-macos/    Core Graphics / ColorSync
  deck-platform-windows/  windows crate (DisplayConfig, GDI)
  deck-platform-linux/    GNOME over Mutter's D-Bus API (zbus), other X11 desktops over RandR (x11rb), colord
  deck-cli/               list / modes now, set later
  deck-app/               display picker and settings window (egui)
```

Design rules:
1. **Capabilities, not assumptions.** Each backend reports, per display and per
   setting: supported, unofficial, or unavailable. The UI shows only what works.
2. **Safe apply.** Save the current configuration, apply, ask "Keep changes?",
   and revert automatically after 15 seconds.
3. **Stable identity.** Show the friendly name; match on EDID data and connector.
4. **Unofficial APIs are isolated** behind a feature flag and fail gracefully.

Shape of the trait (implemented in `deck-platform`; `snapshot` has a default):

```rust
trait DisplayBackend {
    fn displays(&self) -> Result<Vec<Display>>;
    fn capabilities(&self, id: &DisplayId) -> Result<Capabilities>;
    fn snapshot(&self) -> Result<Configuration>;
    fn apply(&mut self, config: &Configuration) -> Result<()>;
}
```

## UI options considered

| Option | Complexity | Strength | Weakness |
|---|---|---|---|
| A. egui/eframe (chosen) | Low | Pure Rust, one toolchain | Does not look native |
| B. Tauri 2 | Medium | Polished web UI, installer bundling | Adds JS toolchain and webview differences |
| C. Slint | Medium | Declarative native UI | Separate UI language; check licence terms |
| D. Native UI per OS | High | Best OS integration | Three UIs to maintain |

## Feasibility by OS (verify each in a spike)

| Setting | macOS | Windows | Linux |
|---|---|---|---|
| Resolution, refresh rate | Public Core Graphics | Public (SetDisplayConfig, ChangeDisplaySettingsEx) | GNOME: Mutter DisplayConfig D-Bus; other X11: RandR; other Wayland desktops each their own |
| Scale | Choose among HiDPI modes | Undocumented DisplayConfig calls | GNOME: per logical monitor (Mutter); not offered on other X11 desktops (one DPI per screen) |
| Rotation | Private API | Public | GNOME: Mutter transform; RandR |
| Color profile | ColorSync | Windows color system APIs | colord; varies by desktop |
| Extra HiDPI modes (virtual display) | Private API | Out of scope (driver) | Out of scope |

## Consequences

- Easier: adding settings or an OS without touching the UI.
- Harder: testing needs real hardware; unofficial APIs can break on OS updates.
- Private macOS APIs rule out the Mac App Store.
- Revisit: UI toolkit after v1; which Linux desktops follow GNOME (chosen first
  in L0) and X11 through RandR (L4), see docs/plan.md.

## Action items (macOS first)

1. [ ] Install Rust (rustup) and Xcode Command Line Tools.
2. [ ] Create the workspace and CI for the three OSes.
3. [ ] `cli list` and `cli modes`: names, IDs, current and available modes (read-only).
4. [ ] `cli set`: resolution and refresh rate, with auto-revert.
5. [ ] Spike rotation, then color profile.
6. [ ] Build the egui window: display picker, settings, Keep/Revert dialog.
7. [ ] Add the Windows backend, then Linux (one desktop at a time).
8. [ ] Later: saved profiles, tray menu, brightness/contrast over DDC/CI.
9. [ ] Package and sign.
