//! PATCH(devx): what the stream worker reports and when it waits, see PATCH.md.
//! Only `std` here, so that the game's test run includes this file.

/// Distinct failures reported while no audio moves; more would say nothing new.
const MAX_REPORTS: usize = 4;

/// The failures since audio last moved.
#[derive(Default)]
pub(crate) struct Failures {
    failing: bool,
    reported: Vec<String>,
}

/// What to do about one failure.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Answer {
    /// Tell the error callback.
    pub report: bool,
    /// Sleep before going on.
    pub wait: bool,
}

impl Failures {
    /// The first failure is retried at once, so that one underrun costs no extra silence.
    /// Every further one waits until audio has moved again, so no failure can spin the thread.
    pub(crate) fn failed(&mut self, what: String) -> Answer {
        let wait = std::mem::replace(&mut self.failing, true);
        let report = self.reported.len() < MAX_REPORTS && !self.reported.contains(&what);
        if report {
            self.reported.push(what);
        }
        Answer { report, wait }
    }

    /// A period was transferred: the next failure is news again.
    pub(crate) fn moved(&mut self) {
        self.failing = false;
        self.reported.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(report: bool, wait: bool) -> Answer {
        Answer { report, wait }
    }

    #[test]
    fn one_underrun_is_reported_and_retried_at_once_each_time_audio_moved_between() {
        let mut failures = Failures::default();
        for _ in 0..3 {
            assert_eq!(failures.failed("underrun".into()), answer(true, false));
            failures.moved();
        }
    }

    #[test]
    fn a_failure_that_stays_is_reported_once_and_always_waits() {
        let mut failures = Failures::default();
        assert_eq!(failures.failed("gone".into()), answer(true, false));
        for _ in 0..1000 {
            assert_eq!(failures.failed("gone".into()), answer(false, true));
        }
    }

    #[test]
    fn alternating_and_ever_changing_failures_stop_being_reported() {
        let mut failures = Failures::default();
        assert!(failures.failed("underrun".into()).report);
        assert!(failures.failed("prepare failed".into()).report);
        assert!(!failures.failed("underrun".into()).report);
        let reports = (0..100)
            .filter(|time| failures.failed(format!("at {time}")).report)
            .count();
        assert_eq!(reports, MAX_REPORTS - 2);
        failures.moved();
        assert!(failures.failed("underrun".into()).report);
    }
}
