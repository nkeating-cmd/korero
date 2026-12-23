//! Kōrero 1.60: who has the dictation microphone, and handing it over.
//!
//! Stopping a recording takes time: the last samples have to arrive and the
//! microphone may have to close. Until 1.60 the state said "idle" while that was
//! still going on, so a dictation started in between could be cut off, or have the
//! microphone closed under it. `Stopping` covers that time, and a new recording waits
//! for it to end.

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// How long a new recording waits for the last one to let go. Far longer than a
/// normal stop (about 50 ms, plus the "extra recording" setting).
const HANDOVER: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq)]
pub enum RecordingState {
    Idle,
    Recording {
        binding_id: String,
    },
    /// Asked to stop. `collecting` once someone is fetching the samples.
    Stopping {
        binding_id: String,
        collecting: bool,
    },
}

#[derive(Debug)]
pub struct RecordingGate {
    state: Mutex<RecordingState>,
    changed: Condvar,
}

impl RecordingGate {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(RecordingState::Idle),
            changed: Condvar::new(),
        }
    }

    /// The state, locked. Hold it while opening or closing the microphone.
    pub fn lock(&self) -> MutexGuard<'_, RecordingState> {
        self.state.lock().unwrap()
    }

    /// The locked state once any recording that is stopping has let go. The caller
    /// still has to look: it can be `Recording`, or `Stopping` if that took too long.
    pub fn lock_after_stop(&self) -> MutexGuard<'_, RecordingState> {
        self.lock_after_stop_within(HANDOVER)
    }

    fn lock_after_stop_within(&self, limit: Duration) -> MutexGuard<'_, RecordingState> {
        self.changed
            .wait_timeout_while(self.lock(), limit, |s| {
                matches!(s, RecordingState::Stopping { .. })
            })
            .unwrap()
            .0
    }

    pub fn is_recording(&self) -> bool {
        matches!(*self.lock(), RecordingState::Recording { .. })
    }

    /// Whether this shortcut is what is recording. A note is not.
    pub fn is_recording_binding(&self, binding: &str) -> bool {
        matches!(&*self.lock(), RecordingState::Recording { binding_id } if binding_id == binding)
    }

    /// The person has asked to stop. Called before anything slow, so that a new
    /// recording waits rather than being refused.
    pub fn request_stop(&self, binding: &str) {
        let mut state = self.lock();
        if matches!(&*state, RecordingState::Recording { binding_id } if binding_id == binding) {
            *state = RecordingState::Stopping {
                binding_id: binding.to_string(),
                collecting: false,
            };
        }
    }

    /// True for the one caller that may collect this recording's samples. It must
    /// call `released` when the microphone is free again.
    pub fn claim_stop(&self, binding: &str) -> bool {
        let mut state = self.lock();
        let ours = match &*state {
            RecordingState::Recording { binding_id } => binding_id == binding,
            RecordingState::Stopping {
                binding_id,
                collecting,
            } => binding_id == binding && !collecting,
            RecordingState::Idle => false,
        };
        if ours {
            *state = RecordingState::Stopping {
                binding_id: binding.to_string(),
                collecting: true,
            };
        }
        ours
    }

    /// Like `claim_stop`, for Cancel: whatever is recording now. Not one that has
    /// already been asked to stop; those words are on their way.
    pub fn claim_cancel(&self) -> Option<String> {
        let mut state = self.lock();
        let RecordingState::Recording { binding_id } = &*state else {
            return None;
        };
        let binding_id = binding_id.clone();
        *state = RecordingState::Stopping {
            binding_id: binding_id.clone(),
            collecting: true,
        };
        Some(binding_id)
    }

    pub fn released(&self) {
        *self.lock() = RecordingState::Idle;
        self.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn a_note_is_not_mistaken_for_the_dictation_that_was_refused() {
        let gate = RecordingGate::new();
        *gate.lock() = RecordingState::Recording {
            binding_id: "note".into(),
        };
        assert!(gate.is_recording());
        assert!(!gate.is_recording_binding("transcribe"));
        assert!(gate.is_recording_binding("note"));
    }
    use std::time::Instant;

    fn recording(id: &str) -> Arc<RecordingGate> {
        let gate = Arc::new(RecordingGate::new());
        *gate.lock() = RecordingState::Recording {
            binding_id: id.to_string(),
        };
        gate
    }

    /// The bug: a dictation started while the last one was still handing over its
    /// samples took the microphone at once, and then had it closed.
    #[test]
    fn a_new_recording_waits_until_the_last_one_has_let_go() {
        let gate = recording("a");
        gate.request_stop("a");
        assert!(gate.claim_stop("a"));
        let closed = Arc::new(AtomicBool::new(false));
        let (g, c) = (gate.clone(), closed.clone());
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            c.store(true, Ordering::SeqCst);
            g.released();
        });
        let state = gate.lock_after_stop();
        assert!(closed.load(Ordering::SeqCst), "started before the last one closed");
        assert_eq!(*state, RecordingState::Idle);
        drop(state);
        stopper.join().unwrap();
    }

    /// The press can come before the stop has even begun to collect.
    #[test]
    fn it_also_waits_when_the_stop_has_only_been_asked_for() {
        let gate = recording("a");
        gate.request_stop("a");
        assert!(matches!(
            *gate.lock_after_stop_within(Duration::from_millis(20)),
            RecordingState::Stopping { .. }
        ));
        assert!(!gate.is_recording());
    }

    #[test]
    fn a_recording_in_progress_is_not_waited_for() {
        let gate = recording("a");
        let t = Instant::now();
        assert!(matches!(
            *gate.lock_after_stop(),
            RecordingState::Recording { .. }
        ));
        assert!(t.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn only_one_caller_collects() {
        let gate = recording("a");
        assert!(!gate.claim_stop("b"), "someone else's recording");
        assert!(gate.claim_stop("a"));
        assert!(!gate.claim_stop("a"));
        gate.released();
        assert!(!gate.claim_stop("a"));
    }

    #[test]
    fn cancel_leaves_words_that_are_already_on_their_way() {
        let gate = recording("a");
        gate.request_stop("a");
        assert_eq!(gate.claim_cancel(), None);
        assert!(gate.claim_stop("a"), "the stop still gets its samples");

        let gate = recording("n");
        assert_eq!(gate.claim_cancel().as_deref(), Some("n"));
        assert!(!gate.claim_stop("n"));
    }
}
