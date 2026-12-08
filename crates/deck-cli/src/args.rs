//! Command-line parsing and the choices `set` makes, kept free of I/O so they
//! can be tested.

use deck_core::{Display, Mode, Rotation};

pub const USAGE: &str = "\
usage: deck-cli [--mock] [list|modes]
       deck-cli [--mock] set <display> [--res WxH] [--hz RATE] [--scale N] [--rotate DEG]

<display> is the number shown by `list`, a display ID, or a unique name.
--scale takes a factor (1.5) or a percentage (150%). On Windows it sets the
desktop scale; on macOS it picks a HiDPI mode.
Options left out keep their current value. After the change you have 15 s
to type y to keep it; anything else, or no answer, restores the old settings.";

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    List { modes: bool },
    Set(SetArgs),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SetArgs {
    pub display: String,
    pub resolution: Option<(usize, usize)>,
    pub hz: Option<f64>,
    pub scale: Option<f64>,
    pub rotation: Option<Rotation>,
}

impl SetArgs {
    fn changes_mode(&self) -> bool {
        self.resolution.is_some() || self.hz.is_some() || self.scale.is_some()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Args {
    pub mock: bool,
    pub command: Command,
}

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut mock = false;
    let mut words = Vec::new();
    for arg in args {
        if arg == "--mock" {
            mock = true;
        } else {
            words.push(arg);
        }
    }
    let mut words = words.into_iter();
    let command = match words.next().as_deref() {
        None | Some("list") => Command::List { modes: false },
        Some("modes") => Command::List { modes: true },
        Some("set") => Command::Set(parse_set(&mut words)?),
        Some(other) => return Err(format!("unknown command {other:?}")),
    };
    if let Some(extra) = words.next() {
        return Err(format!("unexpected argument {extra:?}"));
    }
    Ok(Args { mock, command })
}

fn parse_set(words: &mut impl Iterator<Item = String>) -> Result<SetArgs, String> {
    let mut set = SetArgs {
        display: words.next().ok_or("set needs a display")?,
        ..SetArgs::default()
    };
    if set.display.starts_with("--") {
        return Err("set needs a display before its options".into());
    }
    while let Some(flag) = words.next() {
        let mut value = || words.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--res" => set.resolution = Some(resolution(&value()?)?),
            "--hz" => set.hz = Some(number(&value()?, "refresh rate")?),
            "--scale" => set.scale = Some(scale(&value()?)?),
            "--rotate" => {
                let text = value()?;
                set.rotation = Some(
                    text.parse()
                        .ok()
                        .and_then(Rotation::from_degrees)
                        .ok_or(format!("rotation must be 0, 90, 180 or 270, not {text}"))?,
                );
            }
            _ => return Err(format!("unknown option {flag:?}")),
        }
    }
    if !set.changes_mode() && set.rotation.is_none() {
        return Err("set needs at least one of --res, --hz, --scale, --rotate".into());
    }
    Ok(set)
}

fn resolution(text: &str) -> Result<(usize, usize), String> {
    let bad = || format!("resolution must look like 1920x1080, not {text:?}");
    let (w, h) = text.split_once(['x', 'X', '×']).ok_or_else(bad)?;
    Ok((
        w.trim().parse().map_err(|_| bad())?,
        h.trim().parse().map_err(|_| bad())?,
    ))
}

/// "1.5" or "150%".
fn scale(text: &str) -> Result<f64, String> {
    let value = match text.strip_suffix('%') {
        Some(percent) => number(percent.trim(), "scale")? / 100.0,
        None => number(text, "scale")?,
    };
    if value > 0.0 {
        Ok(value)
    } else {
        Err("scale must be above 0".into())
    }
}

fn number(text: &str, what: &str) -> Result<f64, String> {
    text.parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .ok_or(format!("{what} must be a number, not {text:?}"))
}

/// Finds a display by its 1-based number in `list`, its ID, or its name.
pub fn find_display<'a>(displays: &'a [Display], selector: &str) -> Result<&'a Display, String> {
    if let Ok(number) = selector.parse::<usize>() {
        return number
            .checked_sub(1)
            .and_then(|i| displays.get(i))
            .ok_or(format!("there is no display number {number}"));
    }
    if let Some(display) = displays.iter().find(|d| d.id.as_str() == selector) {
        return Ok(display);
    }
    let named: Vec<_> = displays
        .iter()
        .filter(|d| d.name.eq_ignore_ascii_case(selector))
        .collect();
    match named.as_slice() {
        [one] => Ok(one),
        [] => Err(format!("no display is called {selector:?}")),
        _ => Err(format!(
            "{} displays are called {selector:?}; use the number or ID from `list`",
            named.len()
        )),
    }
}

/// Rates within this of each other count as the same, so "59.94" and "60"
/// can be typed as shown.
const HZ_TOLERANCE: f64 = 0.05;
const SCALE_TOLERANCE: f64 = 0.01;

/// The listed mode `set` should switch to, or `None` if only rotation
/// changes. Settings not asked for stay as close to the current ones as the
/// display allows.
/// On a display with a desktop scale, `--scale` is that scale (see
/// [`desktop_scale`]) and plays no part here.
pub fn choose_mode(display: &Display, set: &SetArgs) -> Result<Option<Mode>, String> {
    let mode_scale = if display.desktop_scale.is_some() {
        None
    } else {
        set.scale
    };
    if set.resolution.is_none() && set.hz.is_none() && mode_scale.is_none() {
        return Ok(None);
    }
    let current = display
        .current
        .ok_or("the display reports no current mode")?;
    let resolution = set.resolution.unwrap_or((current.width, current.height));
    let at_resolution: Vec<Mode> = display
        .modes
        .iter()
        .copied()
        .filter(|m| (m.width, m.height) == resolution)
        .collect();
    if at_resolution.is_empty() {
        return Err(format!(
            "{}x{} is not offered; run `modes` to see the list",
            resolution.0, resolution.1
        ));
    }
    let matching: Vec<Mode> = at_resolution
        .iter()
        .copied()
        .filter(|m| {
            set.hz
                .is_none_or(|hz| (m.refresh_hz - hz).abs() < HZ_TOLERANCE)
        })
        .filter(|m| mode_scale.is_none_or(|s| (m.scale() - s).abs() < SCALE_TOLERANCE))
        .collect();
    let want_scale = mode_scale.unwrap_or(current.scale());
    let want_hz = set.hz.unwrap_or(current.refresh_hz);
    let best = matching.into_iter().min_by(|a, b| {
        let key = |m: &Mode| {
            (
                (m.scale() - want_scale).abs(),
                (m.refresh_hz - want_hz).abs(),
            )
        };
        let (ka, kb) = (key(a), key(b));
        ka.0.total_cmp(&kb.0).then(ka.1.total_cmp(&kb.1))
    });
    best.map(Some).ok_or_else(|| {
        let mut offered: Vec<String> = at_resolution
            .iter()
            .map(|m| format!("{:.2} Hz at scale {:.2}", m.refresh_hz, m.scale()))
            .collect();
        offered.dedup();
        format!(
            "{}x{} is offered only as: {}",
            resolution.0,
            resolution.1,
            offered.join(", ")
        )
    })
}

/// The desktop scale to ask for: `--scale` on displays that have one,
/// matched to an offered value within 1 %.
pub fn desktop_scale(display: &Display, set: &SetArgs) -> Result<Option<f64>, String> {
    let (Some(wanted), Some(desktop)) = (set.scale, &display.desktop_scale) else {
        return Ok(None);
    };
    desktop
        .offered
        .iter()
        .copied()
        .find(|o| (o - wanted).abs() < SCALE_TOLERANCE)
        .map(Some)
        .ok_or_else(|| {
            let offered: Vec<String> = desktop
                .offered
                .iter()
                .map(|o| format!("{}%", (o * 100.0).round()))
                .collect();
            format!(
                "scale {}% is not offered; choose from {}",
                (wanted * 100.0).round(),
                offered.join(", ")
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_platform::{DisplayBackend, MockBackend};

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(String::from).collect()
    }

    fn displays() -> Vec<Display> {
        MockBackend::new().displays().unwrap()
    }

    fn set_args(line: &str) -> SetArgs {
        match parse(words(line)).unwrap().command {
            Command::Set(set) => set,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn parses_list_modes_and_mock() {
        let args = parse(words("--mock modes")).unwrap();
        assert!(args.mock);
        assert_eq!(args.command, Command::List { modes: true });
        assert_eq!(
            parse(words("")).unwrap().command,
            Command::List { modes: false }
        );
        assert!(parse(words("list extra")).is_err());
        assert!(parse(words("frobnicate")).is_err());
    }

    #[test]
    fn parses_set_options() {
        let set = set_args("set 2 --res 2560x1440 --hz 59.94 --scale 1 --rotate 90");
        assert_eq!(set.display, "2");
        assert_eq!(set.resolution, Some((2560, 1440)));
        assert_eq!(set.hz, Some(59.94));
        assert_eq!(set.scale, Some(1.0));
        assert_eq!(set.rotation, Some(Rotation::Deg90));
        assert_eq!(
            set_args("set 1 --rotate -90").rotation,
            Some(Rotation::Deg270)
        );
    }

    #[test]
    fn rejects_bad_set_lines() {
        for line in [
            "set",
            "set 1",
            "set --res 1x1",
            "set 1 --res 1920",
            "set 1 --hz fast",
            "set 1 --hz",
            "set 1 --rotate 45",
            "set 1 --colour red",
        ] {
            assert!(parse(words(line)).is_err(), "{line}");
        }
    }

    #[test]
    fn finds_displays_by_number_id_and_name() {
        let list = displays();
        assert_eq!(find_display(&list, "2").unwrap().id, list[1].id);
        assert_eq!(
            find_display(&list, list[0].id.as_str()).unwrap().id,
            list[0].id
        );
        assert_eq!(
            find_display(&list, "mock 27\" 4k").unwrap().id,
            list[1].id,
            "names ignore case"
        );
        assert!(find_display(&list, "0").is_err());
        assert!(find_display(&list, "3").is_err());
        assert!(find_display(&list, "nope").is_err());

        let mut same = list.clone();
        same[1].name = same[0].name.clone();
        let error = find_display(&same, &same[0].name).unwrap_err();
        assert!(error.contains("2 displays"), "{error}");
    }

    #[test]
    fn chooses_the_closest_mode() {
        let list = displays();
        let monitor = &list[1]; // 2560x1440 @ 60 now

        let set = set_args("set 2 --res 3840x2160 --hz 30");
        let mode = choose_mode(monitor, &set).unwrap().unwrap();
        assert_eq!((mode.width, mode.refresh_hz), (3840, 30.0));

        // Keeps the current rate (60) when only the resolution is given.
        let mode = choose_mode(monitor, &set_args("set 2 --res 3840x2160"))
            .unwrap()
            .unwrap();
        assert_eq!(mode.refresh_hz, 60.0);

        // Keeps scale 1 at a resolution that also has a 2x mode.
        let mode = choose_mode(monitor, &set_args("set 2 --res 1920x1080"))
            .unwrap()
            .unwrap();
        assert_eq!(mode.scale(), 1.0);
        let mode = choose_mode(monitor, &set_args("set 2 --res 1920x1080 --scale 2"))
            .unwrap()
            .unwrap();
        assert_eq!(mode.pixel_width, 3840);

        assert_eq!(
            choose_mode(monitor, &set_args("set 2 --rotate 90")).unwrap(),
            None
        );
    }

    #[test]
    fn scale_is_the_desktop_scale_where_there_is_one() {
        let list = MockBackend::with_desktop_scale().displays().unwrap();
        let monitor = &list[1];
        let set = set_args("set 2 --scale 125%");
        assert_eq!(set.scale, Some(1.25));
        assert_eq!(choose_mode(monitor, &set).unwrap(), None, "mode untouched");
        assert_eq!(desktop_scale(monitor, &set).unwrap(), Some(1.25));
        let error = desktop_scale(monitor, &set_args("set 2 --scale 300%")).unwrap_err();
        assert!(error.contains("100%, 125%, 150%, 175%, 200%"), "{error}");
        assert!(parse(words("set 2 --scale 0")).is_err());

        // Without a desktop scale (macOS kind), --scale picks a mode instead.
        let mac = &displays()[1];
        assert_eq!(
            desktop_scale(mac, &set_args("set 2 --scale 2")).unwrap(),
            None
        );
    }

    #[test]
    fn explains_modes_that_are_not_offered() {
        let monitor = &displays()[1];
        let error = choose_mode(monitor, &set_args("set 2 --res 800x600")).unwrap_err();
        assert!(error.contains("not offered"), "{error}");
        let error = choose_mode(monitor, &set_args("set 2 --res 3840x2160 --hz 144")).unwrap_err();
        assert!(
            error.contains("60.00 Hz") && error.contains("30.00 Hz"),
            "{error}"
        );
    }
}
