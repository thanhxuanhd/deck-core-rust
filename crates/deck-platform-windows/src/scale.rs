//! Windows display scaling ("Scale" in Settings), W3 spike.
//!
//! Windows has no documented API for this. DisplayConfigGetDeviceInfo and
//! DisplayConfigSetDeviceInfo accept two undocumented request types that
//! Settings itself uses. They report the scale as *steps relative to the
//! recommended value* in a fixed table of percentages, so this module turns
//! those steps into percentages and back.

/// Every scale Windows Settings can offer, in percent, in step order.
pub const STEPS: [u32; 12] = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

/// Scale of one display, as Windows reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScaleInfo {
    pub current: u32,
    /// The value Settings marks "(Recommended)".
    pub recommended: u32,
    /// What Settings offers for the current mode, smallest first.
    pub offered: Vec<u32>,
}

/// Converts the raw reply: `min`, `current` and `max` are steps relative to
/// the recommended scale. `min` is how far below it 100% is, so it is never
/// positive. `None` if the reply does not fit the table.
pub fn from_relative(min: i32, current: i32, max: i32) -> Option<ScaleInfo> {
    let recommended = usize::try_from(min.checked_neg()?).ok()?;
    let index = |rel: i32| -> Option<usize> {
        usize::try_from(i64::try_from(recommended).ok()? + i64::from(rel)).ok()
    };
    let top = index(max)?;
    if top >= STEPS.len() || min > max {
        return None;
    }
    // Windows can report a current value outside the range it offers (for
    // example a custom scale); clamp it, as Settings does.
    let current = index(current.clamp(min, max))?;
    Some(ScaleInfo {
        current: STEPS[current],
        recommended: STEPS[recommended],
        offered: STEPS[..=top].to_vec(),
    })
}

/// The relative step to send for `percent`, given the recommended scale.
/// `None` if `percent` is not one of `info.offered`.
pub fn to_relative(info: &ScaleInfo, percent: u32) -> Option<i32> {
    if !info.offered.contains(&percent) {
        return None;
    }
    let target = STEPS.iter().position(|&s| s == percent)?;
    let recommended = STEPS.iter().position(|&s| s == info.recommended)?;
    i32::try_from(target)
        .ok()?
        .checked_sub(i32::try_from(recommended).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typical_4k_monitor() {
        // 27" 4K: recommended 150%, offered 100-300%, set to 175%.
        let info = from_relative(-2, 1, 5).unwrap();
        assert_eq!(info.recommended, 150);
        assert_eq!(info.current, 175);
        assert_eq!(info.offered, [100, 125, 150, 175, 200, 225, 250, 300]);
    }

    #[test]
    fn recommended_100_percent() {
        let info = from_relative(0, 0, 1).unwrap();
        assert_eq!((info.current, info.recommended), (100, 100));
        assert_eq!(info.offered, [100, 125]);
    }

    #[test]
    fn out_of_range_current_is_clamped() {
        assert_eq!(from_relative(-2, 9, 3).unwrap().current, 225);
        assert_eq!(from_relative(-2, -5, 3).unwrap().current, 100);
    }

    #[test]
    fn nonsense_replies_are_refused() {
        assert_eq!(from_relative(1, 0, 2), None, "100% above recommended");
        assert_eq!(from_relative(-2, 0, 20), None, "past the table");
        assert_eq!(from_relative(0, 0, -1), None, "max below min");
        assert_eq!(from_relative(i32::MIN, 0, 0), None);
    }

    #[test]
    fn percent_round_trips_through_steps() {
        let info = from_relative(-2, 0, 5).unwrap();
        for &percent in &info.offered {
            let rel = to_relative(&info, percent).unwrap();
            assert_eq!(from_relative(-2, rel, 5).unwrap().current, percent);
        }
        assert_eq!(to_relative(&info, 150), Some(0));
        assert_eq!(to_relative(&info, 110), None, "not a step");
        assert_eq!(to_relative(&info, 400), None, "not offered here");
    }
}
