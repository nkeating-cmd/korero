//! Kōrero 1.59: who has the speech engine.
//!
//! There is one engine and several jobs that want it: a dictation, the rebuild
//! of a finished call, an import, a History retry. Up to 1.58 a job took the
//! engine out of an `Option` while it worked, so a second job found `None` and
//! failed with "Model is not loaded". A dictation made while a call was being
//! rebuilt was not pasted.
//!
//! Here a second job waits its turn. Rules:
//! * First come, first served: two dictations are pasted in the order they were
//!   made, and a job that works in many pieces can't jump back in ahead of them.
//! * An engine that comes back from a job is kept only if nothing replaced or
//!   unloaded it meanwhile (the `generation`), so a model switched mid-job is
//!   not overwritten by the old one.
//! * A job that ends without giving its engine back (it panicked) leaves the
//!   slot empty and wakes the others, who load it again.
//! * `take_if_idle` never waits and never takes an engine somebody is using or
//!   waiting for. Unloading on a timer uses that one.
//!
//! Generic over the engine, so the rules are tested without a model.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

enum State<E> {
    Empty,
    Ready(E),
    Busy,
}

struct Inner<E> {
    state: State<E>,
    /// Goes up each time the engine is replaced or unloaded.
    generation: u64,
    /// Who is waiting, in the order they asked.
    queue: VecDeque<u64>,
    next_ticket: u64,
}

pub(crate) struct EngineSlot<E> {
    inner: Mutex<Inner<E>>,
    changed: Condvar,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NoEngine {
    /// Nothing is loaded.
    Empty,
    /// Another job kept the engine for the whole wait.
    TimedOut,
}

impl<E> EngineSlot<E> {
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                state: State::Empty,
                generation: 0,
                queue: VecDeque::new(),
                next_ticket: 0,
            }),
            changed: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner<E>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// An engine is loaded, whether or not a job has it right now.
    pub(crate) fn is_loaded(&self) -> bool {
        !matches!(self.lock().state, State::Empty)
    }

    pub(crate) fn is_busy(&self) -> bool {
        matches!(self.lock().state, State::Busy)
    }

    /// Put a newly loaded engine in. A job still running on the old one keeps
    /// it until it finishes; the old one is then dropped.
    pub(crate) fn set(&self, engine: E) {
        let old = {
            let mut g = self.lock();
            g.generation += 1;
            std::mem::replace(&mut g.state, State::Ready(engine))
        };
        self.changed.notify_all();
        // Outside the lock: freeing a model can take a while.
        drop(old);
    }

    /// Unload now, because the person asked or the engine must change.
    pub(crate) fn clear(&self) {
        let old = {
            let mut g = self.lock();
            g.generation += 1;
            std::mem::replace(&mut g.state, State::Empty)
        };
        self.changed.notify_all();
        drop(old);
    }

    /// Take the engine out for good, only if no job has it or is waiting.
    pub(crate) fn take_if_idle(&self) -> Option<E> {
        let mut g = self.lock();
        if !g.queue.is_empty() || !matches!(g.state, State::Ready(_)) {
            return None;
        }
        g.generation += 1;
        match std::mem::replace(&mut g.state, State::Empty) {
            State::Ready(e) => Some(e),
            _ => None,
        }
    }

    /// Join the queue. The place is kept until the job has the engine or gives up,
    /// so jobs that wait for a model to load are still served in order.
    fn join(&self) -> Place<'_, E> {
        let mut g = self.lock();
        let ticket = g.next_ticket;
        g.next_ticket += 1;
        g.queue.push_back(ticket);
        Place { slot: self, ticket }
    }

    /// Borrow the engine for one job, waiting its turn while others have it, and
    /// loading it if it isn't there: never loaded, unloaded, or lost to another
    /// job's panic. `wait_for_load` returns once no load is running; `load` starts one.
    pub(crate) fn borrow(
        &self,
        limit: Duration,
        wait_for_load: impl Fn(),
        load: impl Fn(),
    ) -> Result<Lease<'_, E>, NoEngine> {
        let place = self.join();
        wait_for_load();
        // Twice, because the person can unload it between the load and our turn.
        for _ in 0..2 {
            match place.checkout(limit) {
                Err(NoEngine::Empty) => {}
                done => return done,
            }
            load();
            wait_for_load();
            if !self.is_loaded() {
                // It can't be loaded. Trying again would only say so again.
                return Err(NoEngine::Empty);
            }
        }
        place.checkout(limit)
    }

    #[cfg(test)]
    fn checkout(&self, limit: Duration) -> Result<Lease<'_, E>, NoEngine> {
        self.join().checkout(limit)
    }

    /// End a job. True if the slot was still this job's to change.
    fn finish(&self, generation: u64, engine: Option<E>) -> bool {
        let mut g = self.lock();
        if g.generation != generation {
            drop(g);
            drop(engine);
            return false;
        }
        g.state = match engine {
            Some(e) => State::Ready(e),
            None => State::Empty,
        };
        drop(g);
        self.changed.notify_all();
        true
    }
}

/// A place in the queue. Dropping it lets the next one through.
struct Place<'a, E> {
    slot: &'a EngineSlot<E>,
    ticket: u64,
}

impl<'a, E> Place<'a, E> {
    /// Wait for this place's turn. An empty slot is reported at once, whoever is
    /// first, so that somebody loads the engine.
    fn checkout(&self, limit: Duration) -> Result<Lease<'a, E>, NoEngine> {
        let deadline = Instant::now() + limit;
        let mut g = self.slot.lock();
        loop {
            if matches!(g.state, State::Empty) {
                return Err(NoEngine::Empty);
            }
            if g.queue.front() == Some(&self.ticket) && matches!(g.state, State::Ready(_)) {
                if let State::Ready(engine) = std::mem::replace(&mut g.state, State::Busy) {
                    return Ok(Lease {
                        slot: self.slot,
                        engine: Some(engine),
                        generation: g.generation,
                    });
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(NoEngine::TimedOut);
            }
            g = self
                .slot
                .changed
                .wait_timeout(g, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

impl<E> Drop for Place<'_, E> {
    fn drop(&mut self) {
        self.slot.lock().queue.retain(|t| *t != self.ticket);
        self.slot.changed.notify_all();
    }
}

/// One job's hold on the engine. Dropping it without `give_back` means the
/// engine can't be trusted any more, and leaves the slot empty.
pub(crate) struct Lease<'a, E> {
    slot: &'a EngineSlot<E>,
    engine: Option<E>,
    generation: u64,
}

impl<E> Lease<'_, E> {
    pub(crate) fn engine(&mut self) -> &mut E {
        self.engine.as_mut().expect("a lease holds its engine")
    }

    pub(crate) fn give_back(mut self) {
        let engine = self.engine.take();
        self.slot.finish(self.generation, engine);
        std::mem::forget(self);
    }

    /// Drop the engine. True if it was still the current one, so the caller
    /// knows whether "unloaded" is true of the app as a whole.
    pub(crate) fn discard(mut self) -> bool {
        drop(self.engine.take());
        let current = self.slot.finish(self.generation, None);
        std::mem::forget(self);
        current
    }
}

impl<E> Drop for Lease<'_, E> {
    fn drop(&mut self) {
        drop(self.engine.take());
        self.slot.finish(self.generation, None);
    }
}

// ---------------------------------------------------------------------------
// Dictation first
// ---------------------------------------------------------------------------

static PERSON_WAITING: AtomicUsize = AtomicUsize::new(0);

/// Held while a person waits for words at their cursor or on screen. Long
/// background jobs check `person_waiting` between pieces and let them go first.
/// It says nothing about who has the engine, so a job can't wait for itself.
pub(crate) struct PersonWaiting(());

impl PersonWaiting {
    pub(crate) fn new() -> Self {
        PERSON_WAITING.fetch_add(1, Ordering::SeqCst);
        PersonWaiting(())
    }
}

impl Drop for PersonWaiting {
    fn drop(&mut self) {
        PERSON_WAITING.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) fn person_waiting() -> bool {
    PERSON_WAITING.load(Ordering::SeqCst) > 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Arc};

    const LONG: Duration = Duration::from_secs(10);

    fn wait_for_a_waiter<E>(s: &EngineSlot<E>) {
        let t = Instant::now();
        while s.lock().queue.is_empty() {
            assert!(t.elapsed() < LONG, "nobody started waiting");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// N1: the second job used to fail with "Model is not loaded".
    #[test]
    fn a_second_job_waits_and_then_gets_the_engine() {
        let s = Arc::new(EngineSlot::new());
        s.set(7);
        let first = s.checkout(LONG).ok().unwrap();
        let s2 = s.clone();
        let (tx, rx) = mpsc::channel();
        let h = std::thread::spawn(move || {
            let mut l = s2.checkout(LONG).ok().expect("waits, never fails");
            tx.send(*l.engine()).unwrap();
            l.give_back();
        });
        wait_for_a_waiter(&s);
        assert!(rx.try_recv().is_err(), "one job at a time");
        first.give_back();
        assert_eq!(rx.recv_timeout(LONG), Ok(7));
        h.join().unwrap();
        assert!(s.is_loaded() && !s.is_busy());
    }

    /// Dictations are pasted in the order they were made.
    #[test]
    fn jobs_are_served_in_the_order_they_asked() {
        for _ in 0..20 {
            let s = Arc::new(EngineSlot::new());
            s.set(Vec::<usize>::new());
            let first = s.checkout(LONG).ok().unwrap();
            let mut jobs = vec![];
            for n in 0..4 {
                let s2 = s.clone();
                jobs.push(std::thread::spawn(move || {
                    let mut l = s2.checkout(LONG).ok().unwrap();
                    l.engine().push(n);
                    l.give_back();
                }));
                let t = Instant::now();
                while s.lock().queue.len() <= n {
                    assert!(t.elapsed() < LONG);
                    std::thread::yield_now();
                }
            }
            first.give_back();
            // A job that comes straight back for its next piece goes to the end.
            let mut l = s.checkout(LONG).ok().unwrap();
            assert_eq!(*l.engine(), [0, 1, 2, 3]);
            l.give_back();
            jobs.into_iter().for_each(|j| j.join().unwrap());
        }
    }

    /// Two dictations made while the model loads are pasted in the order they were made.
    #[test]
    fn jobs_that_wait_for_a_load_keep_their_order() {
        for _ in 0..20 {
            let s = Arc::new(EngineSlot::<Vec<usize>>::new());
            let loading = Arc::new((Mutex::new(true), Condvar::new()));
            let mut jobs = vec![];
            for n in 0..4usize {
                let (s2, l2) = (s.clone(), loading.clone());
                jobs.push(std::thread::spawn(move || {
                    let wait = || {
                        let mut on = l2.0.lock().unwrap();
                        while *on {
                            on = l2.1.wait(on).unwrap();
                        }
                        drop(on);
                        // The later a job asked, the sooner it is back from the wait.
                        std::thread::sleep(Duration::from_millis(3 * (4 - n as u64)));
                    };
                    let mut l = s2.borrow(LONG, wait, || {}).ok().unwrap();
                    l.engine().push(n);
                    l.give_back();
                }));
                let t = Instant::now();
                while s.lock().queue.len() <= n {
                    assert!(t.elapsed() < LONG);
                    std::thread::yield_now();
                }
            }
            s.set(vec![]);
            *loading.0.lock().unwrap() = false;
            loading.1.notify_all();
            jobs.into_iter().for_each(|j| j.join().unwrap());
            assert_eq!(*s.checkout(LONG).ok().unwrap().engine(), [0, 1, 2, 3]);
        }
    }

    #[test]
    fn an_empty_slot_is_loaded_once_and_a_load_that_fails_is_not_repeated() {
        let s = EngineSlot::new();
        let loads = AtomicUsize::new(0);
        let failing = || drop(loads.fetch_add(1, Ordering::SeqCst));
        assert_eq!(s.borrow(LONG, || {}, failing).err(), Some(NoEngine::Empty));
        assert_eq!(loads.load(Ordering::SeqCst), 1);
        assert!(s.lock().queue.is_empty(), "no place left behind");
        let l = s.borrow(LONG, || {}, || s.set(5)).ok().unwrap();
        assert!(s.lock().queue.is_empty());
        l.give_back();
        assert!(s.is_loaded());
    }

    #[test]
    fn giving_up_a_place_in_the_queue_lets_the_next_one_through() {
        let s = Arc::new(EngineSlot::new());
        s.set(1);
        let l = s.checkout(LONG).ok().unwrap();
        let s2 = s.clone();
        let quitter = std::thread::spawn(move || s2.checkout(Duration::from_millis(80)).err());
        wait_for_a_waiter(&s);
        let s2 = s.clone();
        let next = std::thread::spawn(move || s2.checkout(LONG).ok().map(Lease::give_back));
        assert_eq!(quitter.join().unwrap(), Some(NoEngine::TimedOut));
        l.give_back();
        assert_eq!(next.join().unwrap(), Some(()));
    }

    #[test]
    fn a_job_that_panics_wakes_the_waiter_to_an_empty_slot() {
        let s = Arc::new(EngineSlot::new());
        s.set(1);
        let l = s.checkout(LONG).ok().unwrap();
        let s2 = s.clone();
        let h = std::thread::spawn(move || s2.checkout(LONG).err());
        wait_for_a_waiter(&s);
        let started = Instant::now();
        drop(l);
        assert_eq!(h.join().unwrap(), Some(NoEngine::Empty));
        assert!(started.elapsed() < LONG / 2, "woken, not timed out");
    }

    #[test]
    fn a_model_switched_mid_job_is_not_overwritten_by_the_old_one() {
        let s = EngineSlot::new();
        s.set("old");
        let l = s.checkout(LONG).ok().unwrap();
        s.set("new");
        l.give_back();
        let mut l = s.checkout(LONG).ok().unwrap();
        assert_eq!(*l.engine(), "new");
        assert!(l.discard(), "this one was current");
    }

    #[test]
    fn an_old_job_ending_does_not_disturb_the_job_on_the_new_model() {
        let s = EngineSlot::new();
        s.set("old");
        let old = s.checkout(LONG).ok().unwrap();
        s.set("new");
        let new = s.checkout(LONG).ok().unwrap();
        assert!(!old.discard(), "the old engine is no longer the app's");
        assert!(s.is_busy());
        new.give_back();
        assert!(s.is_loaded() && !s.is_busy());
    }

    #[test]
    fn unloading_mid_job_leaves_the_slot_empty() {
        let s = EngineSlot::new();
        s.set(1);
        let l = s.checkout(LONG).ok().unwrap();
        s.clear();
        l.give_back();
        assert!(!s.is_loaded());
    }

    #[test]
    fn the_timer_never_takes_an_engine_in_use_or_waited_for() {
        let s = EngineSlot::new();
        assert!(s.take_if_idle().is_none());
        s.set(1);
        let l = s.checkout(LONG).ok().unwrap();
        assert!(s.take_if_idle().is_none(), "in use");
        l.give_back();
        s.lock().queue.push_back(99);
        assert!(s.take_if_idle().is_none(), "waited for");
        s.lock().queue.clear();
        assert_eq!(s.take_if_idle(), Some(1));
        assert!(!s.is_loaded());
    }

    #[test]
    fn a_wait_has_an_end_and_leaves_the_running_job_alone() {
        let s = EngineSlot::new();
        s.set(1);
        let l = s.checkout(LONG).ok().unwrap();
        let r = s.checkout(Duration::from_millis(20)).err();
        assert_eq!(r, Some(NoEngine::TimedOut));
        assert!(s.is_busy());
        l.give_back();
        assert!(s.take_if_idle().is_some(), "no waiter left behind");
    }
}
