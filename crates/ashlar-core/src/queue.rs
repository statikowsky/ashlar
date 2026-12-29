//! A work queue that follows the screen. The UI replaces the whole list of
//! wanted jobs when the visible range changes. Thus the jobs that scrolled
//! away disappear, and the workers always take the most important one.

use std::collections::{HashSet, VecDeque};
use std::hash::Hash;
use std::sync::{Condvar, Mutex, MutexGuard};

pub trait Job: Clone + Send {
    type Key: Copy + Eq + Hash + Send;
    fn key(&self) -> Self::Key;
}

struct State<J: Job, const LANES: usize> {
    lanes: [VecDeque<J>; LANES],
    /// The keys of the last [`Queue::replace`].
    wanted: HashSet<J::Key>,
    /// The jobs that a worker has now.
    busy: HashSet<J::Key>,
}

/// Jobs start in lane 0. A worker can [`pass`](Queue::pass) a job to a later
/// lane, for example from "read from the disk" to "download".
pub struct Queue<J: Job, const LANES: usize> {
    state: Mutex<State<J, LANES>>,
    ready: [Condvar; LANES],
}

impl<J: Job, const LANES: usize> Default for Queue<J, LANES> {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                lanes: std::array::from_fn(|_| VecDeque::new()),
                wanted: HashSet::new(),
                busy: HashSet::new(),
            }),
            ready: std::array::from_fn(|_| Condvar::new()),
        }
    }
}

impl<J: Job, const LANES: usize> Queue<J, LANES> {
    fn lock(&self) -> MutexGuard<'_, State<J, LANES>> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Makes `jobs` the wanted jobs, the most important one first. A job that
    /// is already in a later lane stays in that lane.
    pub fn replace(&self, jobs: Vec<J>) {
        let mut state = self.lock();
        let old: [HashSet<J::Key>; LANES] =
            std::array::from_fn(|lane| state.lanes[lane].iter().map(Job::key).collect());
        state.lanes.iter_mut().for_each(VecDeque::clear);
        state.wanted.clear();
        for job in jobs {
            let key = job.key();
            if state.wanted.insert(key) && !state.busy.contains(&key) {
                let lane = (1..LANES)
                    .find(|&lane| old[lane].contains(&key))
                    .unwrap_or(0);
                state.lanes[lane].push_back(job);
            }
        }
        for (lane, ready) in state.lanes.iter().zip(&self.ready) {
            if !lane.is_empty() {
                ready.notify_all();
            }
        }
    }

    /// Waits for a job in `lane`. The worker must [`finish`](Self::finish) or
    /// [`pass`](Self::pass) it.
    pub fn next(&self, lane: usize) -> J {
        let mut state = self.lock();
        loop {
            if let Some(job) = state.lanes[lane].pop_front() {
                state.busy.insert(job.key());
                return job;
            }
            state = self.ready[lane]
                .wait(state)
                .unwrap_or_else(|poison| poison.into_inner());
        }
    }

    /// False when nobody needs the job of a worker now.
    pub fn wants(&self, key: J::Key) -> bool {
        self.lock().wanted.contains(&key)
    }

    pub fn finish(&self, key: J::Key) {
        self.lock().busy.remove(&key);
    }

    /// Moves a job of a worker to `lane`, if the UI still wants it.
    pub fn pass(&self, job: J, lane: usize) {
        let mut state = self.lock();
        let key = job.key();
        state.busy.remove(&key);
        if state.wanted.contains(&key) {
            state.lanes[lane].push_back(job);
            self.ready[lane].notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Job for u32 {
        type Key = u32;
        fn key(&self) -> u32 {
            *self
        }
    }

    #[test]
    fn replace_drops_old_jobs_and_keeps_the_lane() {
        let queue = Queue::<u32, 2>::default();
        queue.replace(vec![1, 2, 3]);
        assert_eq!(queue.next(0), 1);
        queue.pass(1, 1);
        // 2 scrolled away; 1 waits in lane 1 and must not start again.
        queue.replace(vec![4, 1, 3]);
        assert_eq!(queue.next(1), 1);
        assert_eq!((queue.next(0), queue.next(0)), (4, 3));
        assert!(queue.lock().lanes.iter().all(VecDeque::is_empty));
    }

    #[test]
    fn a_busy_job_is_not_queued_twice() {
        let queue = Queue::<u32, 1>::default();
        queue.replace(vec![1]);
        assert_eq!(queue.next(0), 1);
        queue.replace(vec![1, 2]);
        assert_eq!(queue.lock().lanes[0], [2]);
        queue.finish(1);
        queue.replace(vec![1]);
        assert_eq!(queue.next(0), 1);
    }

    #[test]
    fn a_passed_job_that_nobody_wants_is_dropped() {
        let queue = Queue::<u32, 2>::default();
        queue.replace(vec![1]);
        let job = queue.next(0);
        queue.replace(vec![2]);
        queue.pass(job, 1);
        assert!(queue.lock().lanes[1].is_empty());
    }
}
