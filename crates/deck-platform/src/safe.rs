//! Safe apply: apply, ask "Keep changes?", revert if not confirmed in time (C6).
//!
//! Two entry points over the same logic:
//! - [`PendingApply`] for event-loop UIs: start, then poll with the current time.
//! - [`apply_with_confirm`] for blocking callers such as the CLI.

use std::time::{Duration, Instant};

use deck_core::Configuration;

use crate::{DisplayBackend, Error};

/// How long the user has to confirm before the old settings come back.
pub const REVERT_AFTER: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Keep,
    Revert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Kept,
    /// The user chose to revert.
    Reverted,
    /// No answer before the deadline; reverted.
    TimedOut,
}

/// A configuration that has been applied and awaits confirmation.
#[must_use = "an unanswered change must be kept or reverted"]
#[derive(Debug)]
pub struct PendingApply {
    previous: Configuration,
    deadline: Instant,
}

impl PendingApply {
    /// Saves the current state and applies `config`. If applying fails, the
    /// saved state is restored before the error is returned.
    pub fn start(
        backend: &mut dyn DisplayBackend,
        config: &Configuration,
        timeout: Duration,
    ) -> Result<Self, Error> {
        let previous = backend.snapshot()?;
        if let Err(error) = backend.apply(config) {
            return Err(match backend.apply(&previous) {
                Ok(()) => Error(format!("{error}; previous settings restored")),
                Err(restore) => Error(format!(
                    "{error}; restoring previous settings also failed: {restore}"
                )),
            });
        }
        Ok(Self {
            previous,
            deadline: Instant::now() + timeout,
        })
    }

    pub fn previous(&self) -> &Configuration {
        &self.previous
    }

    /// Time left to answer, for a countdown.
    pub fn remaining(&self, now: Instant) -> Duration {
        self.deadline.saturating_duration_since(now)
    }

    pub fn is_expired(&self, now: Instant) -> bool {
        now >= self.deadline
    }

    pub fn keep(self) -> Outcome {
        Outcome::Kept
    }

    pub fn revert(self, backend: &mut dyn DisplayBackend) -> Result<Outcome, Error> {
        backend.apply(&self.previous)?;
        Ok(Outcome::Reverted)
    }

    /// Call regularly from an event loop. Reverts once the deadline passes;
    /// otherwise hands the pending change back.
    pub fn poll(
        self,
        backend: &mut dyn DisplayBackend,
        now: Instant,
    ) -> Result<Result<Outcome, Self>, Error> {
        if !self.is_expired(now) {
            return Ok(Err(self));
        }
        backend.apply(&self.previous)?;
        Ok(Ok(Outcome::TimedOut))
    }
}

/// Applies `config`, then calls `ask` with the time allowed to answer.
/// `ask` returns `None` when that time runs out; the old settings then return.
pub fn apply_with_confirm(
    backend: &mut dyn DisplayBackend,
    config: &Configuration,
    timeout: Duration,
    ask: impl FnOnce(Duration) -> Option<Answer>,
) -> Result<Outcome, Error> {
    let pending = PendingApply::start(backend, config, timeout)?;
    match ask(pending.remaining(Instant::now())) {
        Some(Answer::Keep) => Ok(pending.keep()),
        Some(Answer::Revert) => pending.revert(backend),
        None => {
            backend.apply(&pending.previous)?;
            Ok(Outcome::TimedOut)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MockBackend;

    /// The mock with a config that moves the external monitor to 4K.
    fn setup() -> (MockBackend, Configuration, Configuration) {
        let backend = MockBackend::new();
        let before = backend.snapshot().unwrap();
        let mut target = before.clone();
        target.displays[1].mode = backend.displays().unwrap()[1].modes[0];
        (backend, before, target)
    }

    #[test]
    fn keep_leaves_new_settings() {
        let (mut backend, _, target) = setup();
        let outcome =
            apply_with_confirm(&mut backend, &target, REVERT_AFTER, |_| Some(Answer::Keep))
                .unwrap();
        assert_eq!(outcome, Outcome::Kept);
        assert_eq!(backend.snapshot().unwrap(), target);
    }

    #[test]
    fn reject_restores_old_settings() {
        let (mut backend, before, target) = setup();
        let outcome = apply_with_confirm(&mut backend, &target, REVERT_AFTER, |_| {
            Some(Answer::Revert)
        })
        .unwrap();
        assert_eq!(outcome, Outcome::Reverted);
        assert_eq!(backend.snapshot().unwrap(), before);
    }

    #[test]
    fn no_answer_restores_old_settings() {
        let (mut backend, before, target) = setup();
        let mut offered = None;
        let outcome = apply_with_confirm(&mut backend, &target, REVERT_AFTER, |time| {
            offered = Some(time);
            None
        })
        .unwrap();
        assert_eq!(outcome, Outcome::TimedOut);
        assert_eq!(backend.snapshot().unwrap(), before);
        let offered = offered.unwrap();
        assert!(offered <= REVERT_AFTER && offered > REVERT_AFTER - Duration::from_secs(1));
    }

    #[test]
    fn poll_waits_then_reverts_at_deadline() {
        let (mut backend, before, target) = setup();
        let start = Instant::now();
        let pending = PendingApply::start(&mut backend, &target, REVERT_AFTER).unwrap();
        assert_eq!(backend.snapshot().unwrap(), target);

        let pending = match pending.poll(&mut backend, start).unwrap() {
            Err(pending) => pending,
            Ok(outcome) => panic!("finished early: {outcome:?}"),
        };
        assert!(pending.remaining(start) > Duration::ZERO);
        assert_eq!(backend.snapshot().unwrap(), target);

        let later = start + REVERT_AFTER + Duration::from_secs(1);
        assert_eq!(pending.remaining(later), Duration::ZERO);
        let outcome = pending.poll(&mut backend, later).unwrap();
        assert!(matches!(outcome, Ok(Outcome::TimedOut)));
        assert_eq!(backend.snapshot().unwrap(), before);
    }

    #[test]
    fn failed_apply_restores_and_reports() {
        let (mut backend, before, mut target) = setup();
        // Change both displays so the mock fails part way through.
        target.displays[0].mode = backend.displays().unwrap()[0].modes[1];
        backend.fail_applies = 1;
        let mut asked = false;
        let error = apply_with_confirm(&mut backend, &target, REVERT_AFTER, |_| {
            asked = true;
            Some(Answer::Keep)
        })
        .unwrap_err();
        assert!(!asked, "must not ask after a failed apply");
        assert!(error.0.contains("previous settings restored"), "{error}");
        assert_eq!(backend.snapshot().unwrap(), before);
    }

    #[test]
    fn failed_apply_and_failed_restore_says_so() {
        let (mut backend, _, mut target) = setup();
        target.displays[0].mode = backend.displays().unwrap()[0].modes[1];
        backend.fail_applies = 2;
        let error = PendingApply::start(&mut backend, &target, REVERT_AFTER).unwrap_err();
        assert!(error.0.contains("also failed"), "{error}");
    }

    #[test]
    fn failed_revert_is_reported() {
        let (mut backend, _, target) = setup();
        let pending = PendingApply::start(&mut backend, &target, REVERT_AFTER).unwrap();
        backend.fail_applies = 1;
        assert!(pending.revert(&mut backend).is_err());
    }
}
