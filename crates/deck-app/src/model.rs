//! Window state and logic, kept free of egui so it can be tested directly.

use std::time::{Duration, Instant};

use deck_core::{Capabilities, Change, ColorProfile, Display, DisplayId, Mode, Rotation, Setting};
use deck_layouts::{Layout, Store};
use deck_platform::{DisplayBackend, Outcome, PendingApply, RevertFailed, REVERT_AFTER};

pub type Resolution = (usize, usize);

/// How often to ask the backend whether displays changed.
pub const CHECK_EVERY: Duration = Duration::from_secs(2);

pub struct Model {
    backend: Box<dyn DisplayBackend>,
    displays: Vec<Display>,
    /// Read once per reload: backends may enumerate every display to answer.
    caps: Vec<(DisplayId, Capabilities)>,
    selected: Option<DisplayId>,
    /// The mode being edited for the selected display.
    draft: Option<Mode>,
    /// The rotation being edited for the selected display.
    draft_rotation: Rotation,
    /// The desktop scale being edited, for displays that have one.
    draft_desktop_scale: Option<f64>,
    /// The colour profile being edited, for displays that report one.
    draft_color_profile: Option<String>,
    pending: Option<PendingApply>,
    /// Shown with the pending change's result, such as skipped displays.
    pending_note: Option<String>,
    timeout: Duration,
    /// The backend's fingerprint when displays were last read.
    fingerprint: Option<u64>,
    /// When `tick` next asks for the fingerprint.
    next_check: Instant,
    /// Where layouts are saved; `None` hides them.
    store: Option<Store>,
    /// Read from `store` with the displays.
    layouts: Vec<Layout>,
    /// The name typed for saving a layout.
    pub layout_name: String,
    /// The last result or error, shown under the settings.
    pub message: Option<String>,
}

impl Model {
    /// Without saved layouts.
    #[cfg(test)]
    pub fn new(backend: Box<dyn DisplayBackend>) -> Self {
        Self::with_store(backend, None)
    }

    /// With saved layouts read from and written to `store`.
    pub fn with_store(backend: Box<dyn DisplayBackend>, store: Option<Store>) -> Self {
        let mut model = Self {
            backend,
            displays: Vec::new(),
            caps: Vec::new(),
            selected: None,
            draft: None,
            draft_rotation: Rotation::Deg0,
            draft_desktop_scale: None,
            draft_color_profile: None,
            pending: None,
            pending_note: None,
            timeout: REVERT_AFTER,
            fingerprint: None,
            next_check: Instant::now() + CHECK_EVERY,
            store,
            layouts: Vec::new(),
            layout_name: String::new(),
            message: None,
        };
        model.load(false);
        model
    }

    /// Reads displays again, keeping the selection if that display is still
    /// there. Unapplied edits are discarded.
    pub fn reload(&mut self) {
        if let Some(news) = self.load(false) {
            self.message = Some(news);
        }
    }

    /// Reads displays again. With `keep_draft`, unapplied edits survive if
    /// the selected display is unchanged. Returns which displays came and went.
    fn load(&mut self, keep_draft: bool) -> Option<String> {
        let mut news = None;
        if let Some(store) = &self.store {
            match store.load() {
                Ok(layouts) => self.layouts = layouts,
                Err(error) => {
                    self.layouts.clear();
                    news = Some(format!("Could not read layouts: {error}"));
                }
            }
        }
        // Read before the displays, so a change in between is seen next time.
        self.fingerprint = self.backend.fingerprint();
        let before = self.selected().cloned();
        match self.backend.displays() {
            Ok(displays) => {
                news = connection_news(&self.displays, &displays).or(news);
                self.displays = displays;
            }
            Err(error) => {
                self.displays.clear();
                self.message = Some(format!("Could not read displays: {error}"));
                // Try again at the next check.
                self.fingerprint = None;
            }
        }
        self.caps = self
            .displays
            .iter()
            .filter_map(|d| Some((d.id.clone(), self.backend.capabilities(&d.id).ok()?)))
            .collect();
        let keep = self
            .selected
            .as_ref()
            .filter(|id| self.displays.iter().any(|d| &d.id == *id))
            .cloned();
        let fallback = || {
            self.displays
                .iter()
                .find(|d| d.is_main)
                .or(self.displays.first())
                .map(|d| d.id.clone())
        };
        self.selected = keep.or_else(fallback);
        if !(keep_draft && before.as_ref() == self.selected()) {
            self.reset_draft();
        }
        news
    }

    /// Display names for the picker. Repeated names get " (2)", " (3)", ...
    pub fn labels(&self) -> Vec<(DisplayId, String)> {
        self.displays
            .iter()
            .enumerate()
            .map(|(index, display)| {
                let earlier = self.displays[..index]
                    .iter()
                    .filter(|d| d.name == display.name)
                    .count();
                let label = if earlier == 0 {
                    display.name.clone()
                } else {
                    format!("{} ({})", display.name, earlier + 1)
                };
                (display.id.clone(), label)
            })
            .collect()
    }

    pub fn selected(&self) -> Option<&Display> {
        let id = self.selected.as_ref()?;
        self.displays.iter().find(|d| &d.id == id)
    }

    pub fn select(&mut self, id: &DisplayId) {
        if self.pending.is_some() || !self.displays.iter().any(|d| &d.id == id) {
            return;
        }
        self.selected = Some(id.clone());
        self.reset_draft();
        self.message = None;
    }

    pub fn capabilities(&self) -> Capabilities {
        let Some(id) = self.selected.as_ref() else {
            return Capabilities::default();
        };
        self.caps
            .iter()
            .find(|(c, _)| c == id)
            .map(|&(_, caps)| caps)
            .unwrap_or_default()
    }

    pub fn draft(&self) -> Option<Mode> {
        self.draft
    }

    pub fn draft_rotation(&self) -> Rotation {
        self.draft_rotation
    }

    fn reset_draft(&mut self) {
        let (mode, rotation, scale) =
            self.selected()
                .map_or((None, Rotation::default(), None), |d| {
                    (
                        d.current,
                        d.rotation,
                        d.desktop_scale.as_ref().map(|s| s.current),
                    )
                });
        self.draft = mode;
        self.draft_rotation = rotation;
        self.draft_desktop_scale = scale;
        self.draft_color_profile = self
            .selected()
            .and_then(|d| d.color_profiles.as_ref())
            .map(|p| p.current.clone());
    }

    /// Rotations offered: all four if the backend can rotate, else the current one.
    pub fn rotations(&self) -> Vec<Rotation> {
        if self.capabilities().get(Setting::Rotation).is_available() {
            Rotation::ALL.to_vec()
        } else {
            vec![self.draft_rotation]
        }
    }

    pub fn set_rotation(&mut self, rotation: Rotation) {
        if self.rotations().contains(&rotation) {
            self.draft_rotation = rotation;
        }
    }

    /// Colour profiles to choose from: all associated ones if the backend can
    /// switch them, else only the one in use. Empty if the display reports none.
    pub fn color_profiles(&self) -> Vec<ColorProfile> {
        let Some(profiles) = self.selected().and_then(|d| d.color_profiles.as_ref()) else {
            return Vec::new();
        };
        if self
            .capabilities()
            .get(Setting::ColorProfile)
            .is_available()
        {
            profiles.offered.clone()
        } else {
            profiles
                .offered
                .iter()
                .filter(|p| p.id == profiles.current)
                .cloned()
                .collect()
        }
    }

    /// [`ColorProfile::id`] of the profile shown in the control.
    pub fn draft_color_profile(&self) -> Option<&str> {
        self.draft_color_profile.as_deref()
    }

    pub fn set_color_profile(&mut self, id: &str) {
        if self.color_profiles().iter().any(|p| p.id == id) {
            self.draft_color_profile = Some(id.to_string());
        }
    }

    /// Modes reachable from the current one using only settings the backend
    /// can change.
    fn allowed_modes(&self) -> Vec<Mode> {
        let (Some(display), caps) = (self.selected(), self.capabilities()) else {
            return Vec::new();
        };
        let Some(current) = display.current else {
            return Vec::new();
        };
        let ok = |setting| caps.get(setting).is_available();
        display
            .modes
            .iter()
            .copied()
            .filter(|m| {
                ((m.width, m.height) == (current.width, current.height) || ok(Setting::Resolution))
                    && (m.refresh_hz == current.refresh_hz || ok(Setting::RefreshRate))
                    && (m.scale() == current.scale() || ok(Setting::Scale))
            })
            .collect()
    }

    /// Largest first.
    pub fn resolutions(&self) -> Vec<Resolution> {
        let mut list = Vec::new();
        for m in self.allowed_modes() {
            push_unique(&mut list, (m.width, m.height));
        }
        list.sort_by_key(|&(w, h)| std::cmp::Reverse(w * h));
        list
    }

    /// Scales offered at the draft's resolution, smallest first.
    /// With a desktop scale (Windows), the scales the OS offers instead.
    pub fn scales(&self) -> Vec<f64> {
        if let Some(desktop) = self.selected().and_then(|d| d.desktop_scale.as_ref()) {
            return if self.capabilities().get(Setting::Scale).is_available() {
                desktop.offered.clone()
            } else {
                vec![desktop.current]
            };
        }
        let Some(draft) = self.draft else {
            return Vec::new();
        };
        let mut list = Vec::new();
        for m in self.allowed_modes() {
            if (m.width, m.height) == (draft.width, draft.height) {
                push_unique(&mut list, m.scale());
            }
        }
        list.sort_by(f64::total_cmp);
        list
    }

    /// Refresh rates offered at the draft's resolution and scale, fastest first.
    pub fn refresh_rates(&self) -> Vec<f64> {
        let Some(draft) = self.draft else {
            return Vec::new();
        };
        let mut list = Vec::new();
        for m in self.allowed_modes() {
            if (m.width, m.height) == (draft.width, draft.height) && m.scale() == draft.scale() {
                push_unique(&mut list, m.refresh_hz);
            }
        }
        list.sort_by(|a, b| b.total_cmp(a));
        list
    }

    pub fn set_resolution(&mut self, resolution: Resolution) {
        self.pick(resolution, None, None);
    }

    /// The scale shown in the Scale control.
    pub fn draft_scale(&self) -> Option<f64> {
        self.draft_desktop_scale.or(self.draft.map(|d| d.scale()))
    }

    /// True when scale is a separate desktop setting (Windows), not a mode.
    pub fn has_desktop_scale(&self) -> bool {
        self.draft_desktop_scale.is_some()
    }

    /// The scale the OS recommends, where it says.
    pub fn recommended_scale(&self) -> Option<f64> {
        self.selected()?.desktop_scale.as_ref()?.recommended
    }

    pub fn set_scale(&mut self, scale: f64) {
        if self.draft_desktop_scale.is_some() {
            if self.scales().contains(&scale) {
                self.draft_desktop_scale = Some(scale);
            }
        } else if let Some(d) = self.draft {
            self.pick((d.width, d.height), Some(scale), None);
        }
    }

    pub fn set_refresh(&mut self, hz: f64) {
        if let Some(d) = self.draft {
            self.pick((d.width, d.height), Some(d.scale()), Some(hz));
        }
    }

    /// Chooses the allowed mode at `resolution` closest to the wanted scale
    /// and refresh rate, defaulting to the draft's.
    fn pick(&mut self, resolution: Resolution, scale: Option<f64>, hz: Option<f64>) {
        let Some(draft) = self.draft else { return };
        let scale = scale.unwrap_or(draft.scale());
        let hz = hz.unwrap_or(draft.refresh_hz);
        let best = self
            .allowed_modes()
            .into_iter()
            .filter(|m| (m.width, m.height) == resolution)
            .min_by(|a, b| {
                let key = |m: &Mode| ((m.scale() - scale).abs(), (m.refresh_hz - hz).abs());
                let (ka, kb) = (key(a), key(b));
                ka.0.total_cmp(&kb.0).then(ka.1.total_cmp(&kb.1))
            });
        if let Some(mode) = best {
            self.draft = Some(mode);
        }
    }

    /// True when the draft differs from what the display shows now.
    pub fn is_dirty(&self) -> bool {
        let Some(display) = self.selected() else {
            return false;
        };
        self.draft.is_some()
            && (self.draft != display.current
                || self.draft_rotation != display.rotation
                || self.draft_desktop_scale != display.desktop_scale.as_ref().map(|s| s.current)
                || self.draft_color_profile
                    != display.color_profiles.as_ref().map(|p| p.current.clone()))
    }

    pub fn discard(&mut self) {
        self.reset_draft();
    }

    /// Applies the draft and starts the Keep / Revert countdown.
    pub fn apply(&mut self) {
        if self.pending.is_some() || !self.is_dirty() {
            return;
        }
        let result = (|| {
            let display = self.selected().ok_or("no display selected")?;
            let change = Change {
                id: display.id.clone(),
                mode: self.draft,
                rotation: Some(self.draft_rotation),
                desktop_scale: self.draft_desktop_scale,
                color_profile: self.draft_color_profile.clone(),
            };
            let caps = self.capabilities();
            let snapshot = self.backend.snapshot().map_err(|e| e.to_string())?;
            if snapshot.get(&display.id).is_none() {
                return Err(format!("{} is no longer connected", display.name));
            }
            snapshot
                .with_change(&change, display, &caps)
                .map_err(|e| e.to_string())
        })();
        self.start(result, None);
    }

    /// Applies `config` and opens the Keep / Revert dialog, or shows why not.
    /// `note` is shown with the dialog's result, such as skipped displays.
    fn start(&mut self, config: Result<deck_core::Configuration, String>, note: Option<String>) {
        let result = config.and_then(|config| {
            PendingApply::start(self.backend.as_mut(), &config, self.timeout)
                .map_err(|e| e.to_string())
        });
        match result {
            Ok(pending) => {
                self.pending = Some(pending);
                self.pending_note = note;
                self.message = None;
            }
            Err(error) => self.message = Some(format!("Could not apply: {error}")),
        }
        self.reload_after_change();
    }

    /// Saved layouts, in the order saved. Empty without a store.
    pub fn layouts(&self) -> &[Layout] {
        &self.layouts
    }

    /// True when the displays already have this layout's settings.
    pub fn layout_is_active(&self, layout: &Layout) -> bool {
        layout.matches(&self.displays)
    }

    pub fn has_layouts(&self) -> bool {
        self.store.is_some()
    }

    /// Saves every display's current settings as `layout_name`.
    pub fn save_layout(&mut self) {
        let Some(store) = &self.store else { return };
        let result = Layout::capture(&self.layout_name, &self.displays).and_then(|layout| {
            let name = layout.name.clone();
            store.put(layout).map(|replaced| (name, replaced))
        });
        self.message = Some(match result {
            Ok((name, replaced)) => {
                self.layout_name.clear();
                let verb = if replaced { "Replaced" } else { "Saved" };
                format!("{verb} layout \u{201c}{name}\u{201d}.")
            }
            Err(error) => format!("Could not save the layout: {error}"),
        });
        self.reload_layouts();
    }

    pub fn delete_layout(&mut self, name: &str) {
        let Some(store) = &self.store else { return };
        self.message = Some(match store.remove(name) {
            Ok(layout) => format!("Deleted layout \u{201c}{}\u{201d}.", layout.name),
            Err(error) => format!("Could not delete the layout: {error}"),
        });
        self.reload_layouts();
    }

    /// Restores a saved layout through the Keep / Revert dialog.
    pub fn apply_layout(&mut self, name: &str) {
        if self.pending.is_some() {
            return;
        }
        let Some(layout) = self.layouts.iter().find(|l| l.name == name).cloned() else {
            return;
        };
        let plan = (|| -> Result<_, String> {
            let displays = self.backend.displays().map_err(|e| e.to_string())?;
            let current = self.backend.snapshot().map_err(|e| e.to_string())?;
            let backend = &self.backend;
            let caps = |id: &DisplayId| backend.capabilities(id).unwrap_or_default();
            let plan = layout
                .plan(&displays, &current, caps)
                .map_err(|e| e.to_string())?;
            Ok((plan, current))
        })();
        let (plan, current) = match plan {
            Ok(found) => found,
            Err(error) => {
                self.message = Some(format!("Could not apply: {error}"));
                return;
            }
        };
        let skipped = (!plan.missing.is_empty())
            .then(|| format!("Skipped, not connected: {}.", plan.missing.join(", ")));
        if plan.config == current {
            let done = format!(
                "The displays already match \u{201c}{}\u{201d}.",
                layout.name
            );
            self.message = Some(match skipped {
                Some(skipped) => format!("{done} {skipped}"),
                None => done,
            });
            return;
        }
        self.start(Ok(plan.config), skipped);
    }

    fn reload_layouts(&mut self) {
        if let Some(store) = &self.store {
            match store.load() {
                Ok(layouts) => self.layouts = layouts,
                Err(error) => {
                    self.layouts.clear();
                    self.message = Some(format!("Could not read layouts: {error}"));
                }
            }
        }
    }

    /// Seconds left to confirm, while a change awaits an answer.
    pub fn countdown(&self, now: Instant) -> Option<Duration> {
        self.pending.as_ref().map(|p| p.remaining(now))
    }

    pub fn keep(&mut self) {
        if let Some(pending) = self.pending.take() {
            self.finish(Ok(pending.keep()));
        }
    }

    pub fn revert(&mut self) {
        if let Some(pending) = self.pending.take() {
            let result = pending.revert(self.backend.as_mut());
            self.finish(result);
        }
    }

    /// True while a change awaits Keep or Revert.
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// True while a failed revert waits to be tried again.
    pub fn is_reverting(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.is_reverting())
    }

    /// Call every frame: reverts once the countdown runs out, and every
    /// [`CHECK_EVERY`] reads displays again if the backend says they changed.
    pub fn tick(&mut self, now: Instant) {
        let Some(pending) = self.pending.take() else {
            self.check(now);
            return;
        };
        match pending.poll(self.backend.as_mut(), now) {
            Ok(Err(still_pending)) => self.pending = Some(still_pending),
            Ok(Ok(outcome)) => self.finish(Ok(outcome)),
            Err(failed) => self.finish(Err(failed)),
        }
    }

    /// Reloads if the fingerprint changed. Not while a change awaits an
    /// answer: finishing it reloads anyway, and the dialog covers the window.
    fn check(&mut self, now: Instant) {
        if now < self.next_check {
            return;
        }
        self.next_check = now + CHECK_EVERY;
        let fingerprint = self.backend.fingerprint();
        if fingerprint.is_some() && fingerprint != self.fingerprint {
            if let Some(news) = self.load(true) {
                self.message = Some(news);
            }
        }
    }

    /// A failed revert keeps the change pending, so `tick` retries it.
    fn finish(&mut self, result: Result<Outcome, RevertFailed>) {
        let text = match result {
            Ok(Outcome::Kept) => "Changes kept.".into(),
            Ok(Outcome::Reverted) => "Previous settings restored.".into(),
            Ok(Outcome::TimedOut) => "No answer in time; previous settings restored.".into(),
            Err(failed) => {
                let text = format!(
                    "Could not restore previous settings, retrying: {}",
                    failed.error
                );
                self.pending = Some(failed.pending);
                text
            }
        };
        // Kept for the retry while a revert has failed.
        let note = if self.pending.is_some() {
            None
        } else {
            self.pending_note.take()
        };
        self.message = Some(match note {
            Some(note) => format!("{text} {note}"),
            None => text,
        });
        self.reload_after_change();
    }

    /// Reloads after an apply, keep or revert. Unlike [`reload`](Self::reload),
    /// news of displays coming or going is added to the result message.
    fn reload_after_change(&mut self) {
        let news = self.load(false);
        self.message = match (self.message.take(), news) {
            (Some(result), Some(news)) => {
                let stop = if result.ends_with('.') { "" } else { "." };
                Some(format!("{result}{stop} {news}"))
            }
            (result, news) => result.or(news),
        };
    }
}

/// "X disconnected." / "Y connected." when the set of displays changed.
fn connection_news(old: &[Display], new: &[Display]) -> Option<String> {
    if old.is_empty() {
        return None; // The first read, or recovering from an error.
    }
    let missing = |from: &[Display], to: &[Display]| -> Vec<String> {
        from.iter()
            .filter(|d| !to.iter().any(|t| t.id == d.id))
            .map(|d| d.name.clone())
            .collect()
    };
    let mut news = Vec::new();
    for name in missing(old, new) {
        news.push(format!("{name} disconnected."));
    }
    for name in missing(new, old) {
        news.push(format!("{name} connected."));
    }
    (!news.is_empty()).then(|| news.join(" "))
}

fn push_unique<T: PartialEq>(list: &mut Vec<T>, value: T) {
    if !list.contains(&value) {
        list.push(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_platform::MockBackend;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    fn model() -> Model {
        Model::new(Box::new(MockBackend::new()))
    }

    fn monitor(model: &Model) -> DisplayId {
        model.labels()[1].0.clone()
    }

    #[test]
    fn starts_on_main_display_and_selects_by_name() {
        let mut m = model();
        assert_eq!(m.selected().unwrap().name, "Mock Built-in Retina");
        let (id, _) = m
            .labels()
            .into_iter()
            .find(|(_, label)| label == "Mock 27\" 4K")
            .unwrap();
        m.select(&id);
        assert_eq!(m.selected().unwrap().id, id);
        assert_eq!(m.draft(), m.selected().unwrap().current);
    }

    #[test]
    fn repeated_names_are_numbered() {
        // Two identical monitors are the reason IDs exist.
        let mut backend = MockBackend::new();
        backend.rename_all("Same Monitor");
        let m = Model::new(Box::new(backend));
        let labels: Vec<String> = m.labels().into_iter().map(|(_, l)| l).collect();
        assert_eq!(labels, ["Same Monitor", "Same Monitor (2)"]);
    }

    #[test]
    fn options_follow_the_draft() {
        let mut m = model();
        let id = monitor(&m);
        m.select(&id);
        assert_eq!(
            m.resolutions(),
            vec![(3840, 2160), (2560, 1440), (1920, 1080)]
        );
        assert_eq!(m.refresh_rates(), vec![60.0]);

        m.set_resolution((3840, 2160));
        assert_eq!(m.refresh_rates(), vec![60.0, 30.0]);
        m.set_refresh(30.0);
        assert_eq!(m.draft().unwrap().refresh_hz, 30.0);

        m.set_resolution((1920, 1080));
        assert_eq!(m.scales(), vec![1.0, 2.0]);
        // Keeps scale 1 and the closest refresh rate (60, as 30 is not offered).
        assert_eq!(m.draft().unwrap().scale(), 1.0);
        assert_eq!(m.draft().unwrap().refresh_hz, 60.0);
        m.set_scale(2.0);
        assert_eq!(m.draft().unwrap().pixel_width, 3840);
    }

    #[test]
    fn unavailable_settings_are_not_offered() {
        let mut backend = MockBackend::new();
        backend.set_support(Setting::RefreshRate, deck_core::Support::Unavailable);
        backend.set_support(Setting::Scale, deck_core::Support::Unavailable);
        let mut m = Model::new(Box::new(backend));
        // Built-in: 1512x982 @ 2x 120 Hz. 60 Hz and the 1x mode disappear.
        assert_eq!(m.refresh_rates(), vec![120.0]);
        assert!(!m.resolutions().contains(&(3024, 1964)));
        m.set_resolution((1800, 1169));
        assert_eq!(m.scales(), vec![2.0]);
    }

    #[test]
    fn apply_then_keep() {
        let mut m = model();
        m.set_resolution((1800, 1169));
        assert!(m.is_dirty());
        m.apply();
        assert!(m.countdown(Instant::now()).is_some(), "{:?}", m.message);
        assert_eq!(m.selected().unwrap().current.unwrap().width, 1800);
        m.keep();
        assert!(m.countdown(Instant::now()).is_none());
        assert_eq!(m.selected().unwrap().current.unwrap().width, 1800);
        assert!(!m.is_dirty());
    }

    #[test]
    fn rotation_is_offered_only_where_supported() {
        let mut m = model();
        // The built-in display cannot rotate.
        assert_eq!(m.rotations(), vec![Rotation::Deg0]);
        m.set_rotation(Rotation::Deg90);
        assert!(!m.is_dirty());

        let id = monitor(&m);
        m.select(&id);
        assert_eq!(m.rotations().len(), 4);
        m.set_rotation(Rotation::Deg90);
        assert!(m.is_dirty());
        m.apply();
        assert_eq!(m.selected().unwrap().rotation, Rotation::Deg90);
        m.revert();
        assert_eq!(m.selected().unwrap().rotation, Rotation::Deg0);
        assert_eq!(m.draft_rotation(), Rotation::Deg0);
    }

    #[test]
    fn desktop_scale_is_its_own_setting() {
        let mut m = Model::new(Box::new(MockBackend::with_desktop_scale()));
        let id = monitor(&m);
        m.select(&id);
        assert_eq!(m.scales(), vec![1.0, 1.25, 1.5, 1.75, 2.0]);
        assert_eq!(m.draft_scale(), Some(1.5));
        assert_eq!(m.recommended_scale(), Some(1.5));

        // Changing the scale keeps the mode; a scale not offered is ignored.
        let mode = m.draft();
        m.set_scale(3.0);
        assert!(!m.is_dirty());
        m.set_scale(1.25);
        assert_eq!(m.draft(), mode);
        assert!(m.is_dirty());

        m.apply();
        let applied = m
            .selected()
            .unwrap()
            .desktop_scale
            .as_ref()
            .unwrap()
            .current;
        assert_eq!(applied, 1.25);
        m.revert();
        assert_eq!(m.draft_scale(), Some(1.5));
    }

    #[test]
    fn color_profile_applies_and_reverts() {
        let mut m = model();
        let id = monitor(&m);
        m.select(&id);
        let ids: Vec<String> = m.color_profiles().into_iter().map(|p| p.id).collect();
        assert_eq!(ids, ["srgb.icc", "calibrated.icc"]);
        assert_eq!(m.draft_color_profile(), Some("srgb.icc"));

        m.set_color_profile("missing.icc");
        assert!(!m.is_dirty());
        let mode = m.draft();
        m.set_color_profile("calibrated.icc");
        assert!(m.is_dirty());
        assert_eq!(m.draft(), mode);

        m.apply();
        let current = |m: &Model| {
            let profiles = m.selected().unwrap().color_profiles.clone();
            profiles.unwrap().current
        };
        assert_eq!(current(&m), "calibrated.icc");
        m.revert();
        assert_eq!(current(&m), "srgb.icc");
        assert_eq!(m.draft_color_profile(), Some("srgb.icc"));
    }

    #[test]
    fn color_profile_without_capability_offers_only_current() {
        let mut backend = MockBackend::new();
        backend.set_support(Setting::ColorProfile, deck_core::Support::Unavailable);
        let mut m = Model::new(Box::new(backend));
        let id = monitor(&m);
        m.select(&id);
        let ids: Vec<String> = m.color_profiles().into_iter().map(|p| p.id).collect();
        assert_eq!(ids, ["srgb.icc"]);
        m.set_color_profile("calibrated.icc");
        assert!(!m.is_dirty());
    }

    #[test]
    fn apply_then_revert() {
        let mut m = model();
        m.set_resolution((1800, 1169));
        m.apply();
        m.revert();
        assert_eq!(m.selected().unwrap().current.unwrap().width, 1512);
        assert_eq!(m.message.as_deref(), Some("Previous settings restored."));
    }

    #[test]
    fn countdown_timeout_reverts() {
        let mut m = model();
        m.set_resolution((1800, 1169));
        m.apply();
        let start = Instant::now();
        m.tick(start);
        assert!(m.countdown(start).is_some());
        m.tick(start + REVERT_AFTER + Duration::from_secs(1));
        assert!(m.countdown(start).is_none());
        assert_eq!(m.selected().unwrap().current.unwrap().width, 1512);
        assert!(m.message.as_deref().unwrap().starts_with("No answer"));
    }

    #[test]
    fn failed_apply_shows_error() {
        let mut backend = MockBackend::new();
        backend.fail_applies = 1;
        let mut m = Model::new(Box::new(backend));
        m.set_resolution((1800, 1169));
        m.apply();
        assert!(m.countdown(Instant::now()).is_none());
        assert!(m.message.as_deref().unwrap().starts_with("Could not apply"));
        assert_eq!(m.selected().unwrap().current.unwrap().width, 1512);
    }

    #[test]
    fn failed_revert_is_retried_until_it_works() {
        let mut backend = MockBackend::new();
        backend.fail_after = 1; // the apply works, the first revert fails
        backend.fail_applies = 1;
        let mut m = Model::new(Box::new(backend));
        m.set_resolution((1800, 1169));
        m.apply();
        m.revert();
        assert!(m.is_reverting(), "{:?}", m.message);
        assert!(m.message.as_deref().unwrap().contains("retrying"));
        // Not retried before RETRY_AFTER.
        m.tick(Instant::now());
        assert!(m.is_reverting());

        m.tick(Instant::now() + deck_platform::RETRY_AFTER);
        assert!(m.countdown(Instant::now()).is_none());
        assert_eq!(m.selected().unwrap().current.unwrap().width, 1512);
        assert_eq!(m.message.as_deref(), Some("Previous settings restored."));
    }

    /// A mock the test can still reach after handing it to the model.
    #[derive(Clone)]
    struct Shared(Rc<RefCell<MockBackend>>);

    impl DisplayBackend for Shared {
        fn displays(&self) -> Result<Vec<Display>, deck_platform::Error> {
            self.0.borrow().displays()
        }
        fn capabilities(&self, id: &DisplayId) -> Result<Capabilities, deck_platform::Error> {
            self.0.borrow().capabilities(id)
        }
        fn fingerprint(&self) -> Option<u64> {
            self.0.borrow().fingerprint()
        }
        fn apply(&mut self, config: &deck_core::Configuration) -> Result<(), deck_platform::Error> {
            self.0.borrow_mut().apply(config)
        }
    }

    fn shared() -> (Model, Shared) {
        let backend = Shared(Rc::new(RefCell::new(MockBackend::new())));
        (Model::new(Box::new(backend.clone())), backend)
    }

    fn unplug(backend: &Shared, id: &DisplayId) {
        backend.0.borrow_mut().unplug(id);
    }

    #[test]
    fn unplugging_the_selected_display_selects_another() {
        let (mut m, backend) = shared();
        let id = monitor(&m);
        m.select(&id);
        unplug(&backend, &id);

        // Not noticed before the next check.
        m.tick(Instant::now());
        assert_eq!(m.labels().len(), 2);

        m.tick(Instant::now() + CHECK_EVERY);
        assert_eq!(m.labels().len(), 1);
        assert_eq!(m.selected().unwrap().name, "Mock Built-in Retina");
        assert_eq!(m.message.as_deref(), Some("Mock 27\" 4K disconnected."));

        backend.0.borrow_mut().plug_all();
        m.tick(Instant::now() + CHECK_EVERY * 2);
        assert_eq!(m.labels().len(), 2);
        assert_eq!(m.selected().unwrap().name, "Mock Built-in Retina");
        assert_eq!(m.message.as_deref(), Some("Mock 27\" 4K connected."));
    }

    #[test]
    fn edits_survive_another_display_coming_and_going() {
        let (mut m, backend) = shared();
        m.set_resolution((1800, 1169));
        unplug(&backend, &monitor(&m));
        m.tick(Instant::now() + CHECK_EVERY);
        assert!(m.is_dirty());
        assert_eq!(m.draft().unwrap().width, 1800);
    }

    #[test]
    fn nothing_is_read_again_while_the_fingerprint_is_the_same() {
        let (mut m, _backend) = shared();
        m.set_resolution((1800, 1169));
        m.message = Some("kept".into());
        m.tick(Instant::now() + CHECK_EVERY);
        assert!(m.is_dirty());
        assert_eq!(m.message.as_deref(), Some("kept"));
    }

    #[test]
    fn applying_to_an_unplugged_display_says_so() {
        let (mut m, backend) = shared();
        let id = monitor(&m);
        m.select(&id);
        m.set_rotation(Rotation::Deg90);
        unplug(&backend, &id);
        m.apply();
        assert!(m.countdown(Instant::now()).is_none());
        assert_eq!(
            m.message.as_deref(),
            Some(
                "Could not apply: Mock 27\" 4K is no longer connected. \
                 Mock 27\" 4K disconnected."
            )
        );
        assert_eq!(m.selected().unwrap().name, "Mock Built-in Retina");
    }

    #[test]
    fn unplugging_while_confirming_still_reverts_the_rest() {
        let (mut m, backend) = shared();
        let id = monitor(&m);
        m.select(&id);
        m.set_rotation(Rotation::Deg90);
        m.apply();
        assert!(m.countdown(Instant::now()).is_some());
        unplug(&backend, &id);
        m.tick(Instant::now() + REVERT_AFTER + Duration::from_secs(1));
        assert!(m.countdown(Instant::now()).is_none());
        assert!(!m.is_reverting());
        assert_eq!(
            m.message.as_deref(),
            Some("No answer in time; previous settings restored. Mock 27\" 4K disconnected.")
        );
    }

    /// A model on a shared mock, saving layouts in a fresh folder.
    fn with_layouts(test: &str) -> (Model, Shared) {
        let dir = std::env::temp_dir().join(format!("deck-app-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let backend = Shared(Rc::new(RefCell::new(MockBackend::new())));
        let store = Store::new(dir.join("layouts.json"));
        let model = Model::with_store(Box::new(backend.clone()), Some(store));
        (model, backend)
    }

    /// Applies the draft and keeps it.
    fn apply_and_keep(m: &mut Model) {
        m.apply();
        m.keep();
        assert_eq!(m.message.as_deref(), Some("Changes kept."));
    }

    #[test]
    fn layout_is_restored_through_the_dialog() {
        let (mut m, _backend) = with_layouts("restore");
        m.layout_name = "Desk".into();
        m.save_layout();
        assert_eq!(
            m.message.as_deref(),
            Some("Saved layout \u{201c}Desk\u{201d}.")
        );
        assert!(m.layout_name.is_empty());

        let id = monitor(&m);
        m.select(&id);
        m.set_rotation(Rotation::Deg90);
        apply_and_keep(&mut m);

        m.apply_layout("Desk");
        assert!(m.is_pending());
        m.keep();
        assert_eq!(m.selected().unwrap().rotation, Rotation::Deg0);
        assert_eq!(m.message.as_deref(), Some("Changes kept."));
    }

    #[test]
    fn layout_skips_an_unplugged_display_and_says_so() {
        let (mut m, backend) = with_layouts("skip");
        m.layout_name = "Desk".into();
        m.save_layout();
        unplug(&backend, &monitor(&m));
        m.set_resolution((1800, 1169));
        apply_and_keep(&mut m);

        m.apply_layout("Desk");
        assert!(m.is_pending());
        m.revert();
        assert_eq!(
            m.message.as_deref(),
            Some("Previous settings restored. Skipped, not connected: Mock 27\" 4K.")
        );
        assert_eq!(m.selected().unwrap().current.unwrap().width, 1800);
    }

    #[test]
    fn saving_needs_a_name() {
        let (mut m, _backend) = with_layouts("unnamed");
        m.layout_name = "  ".into();
        m.save_layout();
        assert!(m.layouts().is_empty());
        assert!(m.message.as_deref().unwrap().contains("needs a name"));
    }

    #[test]
    fn backend_without_fingerprint_is_not_polled() {
        let reads = Rc::new(Cell::new(0));
        let mut m = Model::new(Box::new(Counting(MockBackend::new(), reads.clone())));
        m.tick(Instant::now() + CHECK_EVERY * 10);
        assert_eq!(reads.get(), 2, "no reload without a fingerprint");
    }

    /// Counts capability reads, which are slow on real backends.
    struct Counting(MockBackend, Rc<Cell<usize>>);

    impl DisplayBackend for Counting {
        fn displays(&self) -> Result<Vec<Display>, deck_platform::Error> {
            self.0.displays()
        }
        fn capabilities(&self, id: &DisplayId) -> Result<Capabilities, deck_platform::Error> {
            self.1.set(self.1.get() + 1);
            self.0.capabilities(id)
        }
        fn apply(&mut self, config: &deck_core::Configuration) -> Result<(), deck_platform::Error> {
            self.0.apply(config)
        }
    }

    #[test]
    fn capabilities_are_read_once_per_reload() {
        let reads = Rc::new(Cell::new(0));
        let mut m = Model::new(Box::new(Counting(MockBackend::new(), reads.clone())));
        assert_eq!(reads.get(), 2, "one per display");
        for _ in 0..10 {
            m.resolutions();
            m.scales();
            m.refresh_rates();
            m.set_resolution((1800, 1169));
        }
        assert_eq!(reads.get(), 2);
        m.reload();
        assert_eq!(reads.get(), 4);
    }

    #[test]
    fn selection_is_locked_while_confirming() {
        let mut m = model();
        let first = m.selected().unwrap().id.clone();
        m.set_resolution((1800, 1169));
        m.apply();
        let id = monitor(&m);
        m.select(&id);
        assert_eq!(m.selected().unwrap().id, first);
    }
}
