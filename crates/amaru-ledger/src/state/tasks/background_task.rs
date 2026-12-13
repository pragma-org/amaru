// Copyright 2026 PRAGMA
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

use std::{
    fmt, mem,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
};

use crate::state::StateError;

/// A background task can be spawned in the background to allow computations to execute while
/// the ledger still makes progress with new blocks. This is used for computing rewards and
/// stake distributions:
///
///  - [`Self::start`] runs a `Runnable` in a new thread.
///  - [`Self::join`] waits for the thread (if running), caches its result `R`, and returns a
///    reference to it. Subsequent calls return the cached result without re-running the task.
///  - [`Self::clear`] drops any cached result so the task is idle and can be started again.
///  - [`Self::cancel`] stops a running thread and discards its result.
pub struct BackgroundTask<R> {
    name: String,
    state: State<R>,
}

#[derive(Default)]
enum State<R> {
    #[default]
    NotStarted,
    Running {
        cancellable: Cancellable,
        handle: JoinHandle<Result<R, StateError>>,
    },
    Ready(R),
}

impl<R> fmt::Debug for BackgroundTask<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = match &self.state {
            State::NotStarted => "NotStarted",
            State::Running { .. } => "Running",
            State::Ready(_) => "Ready",
        };
        f.debug_struct("BackgroundTask").field("name", &self.name).field("state", &state).finish()
    }
}

impl<R: Send + 'static> BackgroundTask<R> {
    /// A task that is not started yet.
    pub fn new(name: &str) -> Self {
        Self { name: name.into(), state: State::NotStarted }
    }

    /// A task seeded with an already-computed result, ready to be joined immediately.
    pub fn ready(name: &str, value: R) -> Self {
        Self { name: name.into(), state: State::Ready(value) }
    }

    /// Run a `Runnable` in the background.
    pub fn start(&mut self, task: impl Runnable<R> + Send + 'static) {
        debug_assert!(self.is_idle(), "cannot start task while not idle: {self:?}");
        let cancellable = Cancellable::default();
        let cancellable_clone = cancellable.clone();
        let dispatch = tracing::dispatcher::get_default(|dispatch| dispatch.clone());
        let handle =
            std::thread::spawn(move || tracing::dispatcher::with_default(&dispatch, || task.run(cancellable_clone)));
        self.state = State::Running { cancellable, handle };
    }

    /// Wait for the running task (if any), cache its result, and return a reference to it.
    /// Subsequent calls return the cached result until [`Self::clear`] or [`Self::cancel`] is
    /// called. Returns `None` if the task was never started.
    pub fn join(&mut self) -> Result<Option<&R>, StateError> {
        if matches!(self.state, State::Running { .. })
            && let State::Running { handle, .. } = mem::take(&mut self.state)
        {
            let value = Self::wait(&self.name, handle)?;
            self.state = State::Ready(value);
        }

        match &self.state {
            State::Ready(value) => Ok(Some(value)),
            State::NotStarted | State::Running { .. } => Ok(None),
        }
    }

    fn wait(name: &str, handle: JoinHandle<Result<R, StateError>>) -> Result<R, StateError> {
        handle.join().map_err(|_| StateError::BackgroundTaskFailed { task: name.to_string() })?
    }

    /// Drop any cached result, returning the task to the idle state so a new computation can start.
    pub fn clear(&mut self) {
        debug_assert!(!self.is_running(), "cannot clear a running task: {self:?}");
        self.state = State::NotStarted;
    }

    /// Stop the running task, if any, and wait for it. Its result is discarded; a panic in a thread
    /// that this call waits for is a bug and propagates, unless this thread is already unwinding.
    pub fn cancel(&mut self) {
        if matches!(self.state, State::Running { .. })
            && let State::Running { cancellable, handle } = mem::take(&mut self.state)
        {
            cancellable.cancel();
            if let Err(panic) = handle.join()
                && !std::thread::panicking()
            {
                std::panic::resume_unwind(panic);
            }
        }
    }

    /// Whether the task has neither started nor holds a cached result.
    pub fn is_idle(&self) -> bool {
        matches!(self.state, State::NotStarted)
    }

    /// Whether a background thread is currently running and has not been joined or cancelled yet.
    pub fn is_running(&self) -> bool {
        matches!(self.state, State::Running { .. })
    }

    /// Whether the task holds a cached result ready to be read.
    #[cfg(test)]
    pub fn is_ready(&self) -> bool {
        matches!(self.state, State::Ready(_))
    }
}

pub trait Runnable<R> {
    fn run(self, cancellable: Cancellable) -> Result<R, StateError>;
}

impl<F, R> Runnable<R> for F
where
    F: FnOnce(Cancellable) -> Result<R, StateError>,
{
    fn run(self, cancellable: Cancellable) -> Result<R, StateError> {
        self(cancellable)
    }
}

#[derive(Default, Debug, Clone)]
pub struct Cancellable {
    cancelled: Arc<AtomicBool>,
}

impl Cancellable {
    pub fn check_cancelled(&self) -> Result<(), StateError> {
        if self.cancelled.load(Ordering::Relaxed) { Err(StateError::BackgroundTaskCancelled) } else { Ok(()) }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver};

    use super::*;

    struct WaitFor(Receiver<u64>);

    impl Runnable<u64> for WaitFor {
        fn run(self, _cancellable: Cancellable) -> Result<u64, StateError> {
            self.0.recv().map_err(|_| StateError::BackgroundTaskCancelled)
        }
    }

    #[test]
    fn a_joined_task_caches_its_result_until_cleared() {
        let (sender, receiver) = mpsc::channel();
        let mut task = BackgroundTask::new("test");
        task.start(WaitFor(receiver));
        sender.send(42).unwrap();

        assert!(task.is_running());
        assert!(matches!(task.join(), Ok(Some(&42))));
        assert!(!task.is_running());
        assert!(task.is_ready());
        assert!(matches!(task.join(), Ok(Some(&42))), "subsequent joins reuse the cached result");

        task.clear();
        assert!(task.is_idle());
        assert!(matches!(task.join(), Ok(None)), "a cleared task has no result left");
    }

    #[test]
    fn a_cancelled_task_is_idle() {
        let (sender, receiver) = mpsc::channel();
        let mut task = BackgroundTask::new("test");
        task.start(WaitFor(receiver));
        drop(sender);
        task.cancel();

        assert!(task.is_idle());
        assert!(matches!(task.join(), Ok(None)));
    }
}
