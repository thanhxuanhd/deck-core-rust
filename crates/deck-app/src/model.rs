//! Window state and logic, kept free of egui so it can be tested directly.

use std::time::{Duration, Instant};

use deck_core::{Capabilities, Change, Display, DisplayId, Mode, Rotation, Setting};
use deck_platform::{DisplayBackend, Outcome, PendingApply, RevertFailed, REVERT_AFTER};

pub type Resolution = (usize, usize);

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
    pending: Option<PendingApply>,
    timeout: Duration,
    /// The last result or error, shown under the settings.
    pub message: Option<String>,
}

impl Model {
    pub fn new(backend: Box<dyn DisplayBackend>) -> Self {
        let mut model = Self {
            backend,
            displays: Vec::new(),
            caps: Vec::new(),
            selected: None,
            draft: None,
            draft_rotation: Rotation::Deg0,
            draft_desktop_scale: None,
            pending: None,
            timeout: REVERT_AFTER,
            message: None,
        };
        model.reload();
        model
    }

    /// Reads displays again, keeping the selection if that display is still there.
    pub fn reload(&mut self) {
        match self.backend.displays() {
            Ok(displays) => self.displays = displays,
            Err(error) => {
                self.displays.clear();
                self.message = Some(format!("Could not read displays: {error}"));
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
        self.reset_draft();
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
                || self.draft_desktop_scale != display.desktop_scale.as_ref().map(|s| s.current))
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
            };
            let caps = self.capabilities();
            let config = self
                .backend
                .snapshot()
                .map_err(|e| e.to_string())?
                .with_change(&change, display, &caps)
                .map_err(|e| e.to_string())?;
            PendingApply::start(self.backend.as_mut(), &config, self.timeout)
                .map_err(|e| e.to_string())
        })();
        match result {
            Ok(pending) => {
                self.pending = Some(pending);
                self.message = None;
            }
            Err(error) => self.message = Some(format!("Could not apply: {error}")),
        }
        self.reload();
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

    /// True while a failed revert waits to be tried again.
    pub fn is_reverting(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.is_reverting())
    }

    /// Call every frame: reverts once the countdown runs out.
    pub fn tick(&mut self, now: Instant) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        match pending.poll(self.backend.as_mut(), now) {
            Ok(Err(still_pending)) => self.pending = Some(still_pending),
            Ok(Ok(outcome)) => self.finish(Ok(outcome)),
            Err(failed) => self.finish(Err(failed)),
        }
    }

    /// A failed revert keeps the change pending, so `tick` retries it.
    fn finish(&mut self, result: Result<Outcome, RevertFailed>) {
        self.message = Some(match result {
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
        });
        self.reload();
    }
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
    use std::cell::Cell;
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
