# Spike W3: Windows display scaling

**Date:** 2026-12-08. **Status:** reading works; setting is built but not yet run.
**Verdict so far:** go, as an `Unofficial` setting, if the checks below pass.

## What Windows offers

No documented API changes per-monitor scale. Windows Settings uses two
undocumented request types of the documented `DisplayConfigGetDeviceInfo` /
`DisplayConfigSetDeviceInfo` calls, addressed to the path's *source*:

| Type | Struct after the header | Meaning |
|---|---|---|
| -3 (get) | `i32 min, current, max` | Steps relative to the recommended scale |
| -4 (set) | `i32 rel` | Step relative to the recommended scale |

Steps index a fixed table: 100, 125, 150, 175, 200, 225, 250, 300, 350, 400,
450, 500 %. `-min` is the index of the recommended value, so 100 % is always
`min` steps below it. Third-party tools that change the scale (for example
SetDpi and the windows-DPI-scaling-sample project) rely on the same table.

## What was built

- `deck-platform-windows::scale`: step and percentage conversion, unit-tested on every OS.
- `WindowsBackend::scale` / `set_scale`, behind the `unofficial` cargo feature
  (on by default; `--no-default-features` removes the undocumented calls), per ADR rule 4.
- `examples/scale.rs`: `scale` lists, `scale set <n> <percent>` changes and
  restores the old value unless `y` is typed within 15 s.

## Results on Windows 11 build 26320

| Display | Current | Recommended | Offered (tool) |
|---|---|---|---|
| ASUS PA279, 3840x2160 | 150 % | 150 % | 100-350 % |
| ARZOPA, 2560x1440, rotated 90° | 200 % | 200 % | 100-225 % |

## Still to check (needs the user)

1. Compare the "Offered" column with the Scale list in Settings. If Settings
   stops at 300 % on the ASUS, the meaning of `max` is off by one and the table
   or the formula must change before any set is trusted.
2. `scale set 2 175`, then answer nothing: Settings shows 175 %, then 200 % again.
3. Whether the change survives sign-out (Settings' own changes do).
4. A custom scale (Settings > Advanced scaling) and how `current` reports it.

## Contract question for integration

Windows scale is per monitor and independent of the mode; macOS scale is part
of the mode (HiDPI modes). The `Mode` model only covers the macOS kind.
Recommendation: add `scale: Option<f64>` to `Change` and `DisplaySettings`. On
macOS the backend turns it into the matching HiDPI mode; on Windows it is the
DPI value above. The UI keeps one Scale control. Decide this before W3 is wired
into `apply` and safe apply.
