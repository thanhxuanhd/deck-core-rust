//! Which colour profiles a display offers and what to call to switch (W4).
//! Plain Rust, so it is tested on every OS.
//!
//! Windows keeps, per display, a list of associated profiles and a default
//! among them. Usually the list is empty, and Windows assumes sRGB. That
//! state is offered as the profile [`NONE`], so a change from it can be
//! reverted exactly.

/// The id of "no profile associated".
pub const NONE: &str = "none";
pub const NONE_NAME: &str = "None (Windows assumes sRGB)";

/// One call to the WCS association API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Make an associated profile the default.
    SetDefault(String),
    /// Associate a profile and make it the default.
    Add(String),
    /// Remove a profile from the display's list.
    Remove(String),
}

/// The current profile's id and every id to offer: [`NONE`] first, then the
/// associated profiles, then installed ones not yet associated. File names
/// are compared ignoring case, as Windows does.
pub fn choices(
    default: Option<&str>,
    associated: &[String],
    installed: &[String],
) -> (String, Vec<String>) {
    let mut ids = vec![NONE.to_string()];
    for name in associated
        .iter()
        .chain(installed)
        .map(String::as_str)
        .chain(default)
    {
        if !ids.iter().any(|id| id.eq_ignore_ascii_case(name)) {
            ids.push(name.to_string());
        }
    }
    let current = default.map_or(NONE.to_string(), |d| {
        ids.iter()
            .find(|id| id.eq_ignore_ascii_case(d))
            .cloned()
            .unwrap_or_else(|| d.to_string())
    });
    (current, ids)
}

/// The calls that make `target` the display's profile. Choosing [`NONE`]
/// removes every association, which is also how a change from "none" is
/// undone.
pub fn steps(target: &str, associated: &[String]) -> Vec<Step> {
    if target == NONE {
        return associated.iter().cloned().map(Step::Remove).collect();
    }
    match associated.iter().find(|a| a.eq_ignore_ascii_case(target)) {
        Some(name) => vec![Step::SetDefault(name.clone())],
        None => vec![Step::Add(target.to_string())],
    }
}

/// True for ICC profile files. EnumColorProfiles also returns WCS colour
/// model files (.cdmp, .camp, .gmmp), which are not display profiles.
pub fn is_icc(file_name: &str) -> bool {
    std::path::Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("icm") || e.eq_ignore_ascii_case("icc"))
}

/// Splits a buffer of NUL-terminated strings ending in an empty one, as
/// EnumColorProfiles returns.
pub fn multi_sz(buffer: &[u16]) -> Vec<String> {
    buffer
        .split(|&c| c == 0)
        .take_while(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn nothing_associated_offers_none_and_installed() {
        let (current, ids) = choices(None, &[], &names(&["sRGB Color Space Profile.icm"]));
        assert_eq!(current, NONE);
        assert_eq!(ids, ["none", "sRGB Color Space Profile.icm"]);
    }

    #[test]
    fn associated_come_first_without_repeats() {
        let (current, ids) = choices(
            Some("CAL.ICM"),
            &names(&["cal.icm", "b.icm"]),
            &names(&["a.icm", "B.icm", "cal.icm"]),
        );
        assert_eq!(current, "cal.icm");
        assert_eq!(ids, ["none", "cal.icm", "b.icm", "a.icm"]);
    }

    #[test]
    fn a_default_missing_from_the_lists_is_still_offered() {
        let (current, ids) = choices(Some("odd.icm"), &[], &[]);
        assert_eq!(current, "odd.icm");
        assert_eq!(ids, ["none", "odd.icm"]);
    }

    #[test]
    fn steps_for_each_kind_of_target() {
        let associated = names(&["cal.icm", "b.icm"]);
        assert_eq!(
            steps("B.ICM", &associated),
            [Step::SetDefault("b.icm".into())]
        );
        assert_eq!(steps("new.icm", &associated), [Step::Add("new.icm".into())]);
        assert_eq!(
            steps(NONE, &associated),
            [Step::Remove("cal.icm".into()), Step::Remove("b.icm".into())]
        );
        assert_eq!(steps(NONE, &[]), []);
    }

    #[test]
    fn none_to_a_profile_and_back_round_trips() {
        // Apply: nothing associated, so the profile is added.
        assert_eq!(steps("s.icm", &[]), [Step::Add("s.icm".into())]);
        // Revert: the only association is removed again.
        assert_eq!(
            steps(NONE, &names(&["s.icm"])),
            [Step::Remove("s.icm".into())]
        );
    }

    #[test]
    fn only_icc_files_count() {
        assert!(is_icc("sRGB Color Space Profile.icm"));
        assert!(is_icc("Display.ICC"));
        assert!(!is_icc("wsRGB.cdmp"));
        assert!(!is_icc("D50.camp"));
        assert!(!is_icc("Photo.gmmp"));
        assert!(!is_icc("icm"));
    }

    #[test]
    fn splits_multi_sz() {
        let buffer: Vec<u16> = "a.icm\0b.icm\0\0junk".encode_utf16().collect();
        assert_eq!(multi_sz(&buffer), ["a.icm", "b.icm"]);
        assert!(multi_sz(&[0, 0]).is_empty());
        assert!(multi_sz(&[]).is_empty());
    }
}
