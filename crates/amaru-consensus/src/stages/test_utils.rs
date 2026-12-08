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

#![expect(clippy::panic, clippy::expect_used)]

use std::{any::type_name, collections::BTreeSet, fmt, io, sync::Arc, time::Duration};

use amaru_kernel::{Epoch, PREPROD_ERA_HISTORY, Slot};
use amaru_observability::{CborConsoleEventFormat, console_field_formatter};
use amaru_pure_stage::{
    DeserializerGuards, Effect, Instant, Name, Resources, SendData, StageGraph, TerminationReason,
    simulation::{Run, SimulationBuilder, SimulationRunning},
    trace_buffer::{TraceBuffer, TraceEntry},
};
use parking_lot::Mutex;
use tokio::runtime::{Builder, Handle, Runtime};

/// Current-thread runtime with IO and time, required to force pending external effects.
pub fn test_runtime() -> Runtime {
    Builder::new_current_thread().enable_all().build().expect("current-thread tokio runtime")
}
use amaru_observability::tracing::{Level, subscriber::DefaultGuard};
use tracing_subscriber::util::SubscriberInitExt;

pub struct BufferWriter {
    buffer: Arc<Mutex<Vec<u8>>>,
    guard: Option<DefaultGuard>,
}

impl BufferWriter {
    #[expect(clippy::new_without_default)]
    pub fn new() -> Self {
        Self { buffer: Arc::new(Mutex::new(Vec::new())), guard: None }
    }

    pub fn set_guard(&mut self, guard: DefaultGuard) {
        self.guard = Some(guard);
    }

    /// Extract a [`Logs`] container with all lines emitted during the test.
    pub fn logs(&self) -> Logs {
        let logs = String::from_utf8(self.buffer.lock().clone()).expect("log should be valid UTF-8");
        Logs::from_buffer(&logs)
    }
}

/// Capture test logs with the product console stack (EDR-033).
///
/// CBOR `record_bytes` payloads (hashes, points, …) decode to typed values; byte strings
/// render as lowercase hex instead of a raw CBOR array.
pub fn install_test_log_capture(writer: BufferWriter) -> BufferWriter {
    let mut logs = writer.clone();
    let sub = tracing_subscriber::fmt()
        .with_max_level(Level::DEBUG)
        .with_ansi(false)
        .event_format(CborConsoleEventFormat::new().with_ansi(false))
        .fmt_fields(console_field_formatter())
        .with_writer(move || writer.clone())
        .set_default();
    logs.set_guard(sub);
    logs
}

/// Parsed log entries extracted from a [`BufferWriter`], with level-aware assertion helpers.
pub struct Logs {
    entries: Vec<LogEntry>,
}

impl fmt::Display for Logs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for e in &self.entries {
            writeln!(f, "{}", e.line)?;
        }
        Ok(())
    }
}

#[derive(Clone)]
struct LogEntry {
    level: Level,
    line: String,
}

/// Level of a console-formatted tracing line, or `None` for continuations.
///
/// [`CborConsoleEventFormat`] emits `timestamp LEVEL target: …`. Debug of an `anyhow::Error`
/// (when a backtrace was captured) appends extra lines like `Stack backtrace:` into the same
/// writer; those are not log events.
fn parse_level(line: &str) -> Option<Level> {
    match line.split_whitespace().nth(1)? {
        "ERROR" => Some(Level::ERROR),
        "WARN" => Some(Level::WARN),
        "INFO" => Some(Level::INFO),
        "DEBUG" => Some(Level::DEBUG),
        "TRACE" => Some(Level::TRACE),
        _ => None,
    }
}

fn parse_target(line: &str) -> &str {
    line.split_whitespace().nth(2).unwrap_or("").trim_end_matches(':')
}

/// Whether a captured line is worth asserting on.
///
/// The simulation engine narrates every step it takes (`resuming stage`, `run effect`,
/// voluntary `terminated`, ...) at DEBUG. Keeping that noise would make `assert_no_remaining_at`
/// unusable at DEBUG, so engine chatter below INFO is discarded. INFO and above from the engine
/// (dropped messages, unsupervised child termination) is kept, since tests do rely on those.
/// A stage that aborts for an error still logs that error at INFO or above from the stage itself
/// before calling `Terminate`.
fn is_relevant(level: Level, target: &str) -> bool {
    level <= Level::INFO || !target.starts_with("amaru_pure_stage")
}

impl Logs {
    fn from_buffer(s: &str) -> Self {
        let entries = s
            .split('\n')
            .filter(|line| !line.is_empty())
            .filter_map(|line| {
                let level = parse_level(line)?;
                is_relevant(level, parse_target(line)).then(|| LogEntry { level, line: line.to_string() })
            })
            .collect();
        Self { entries }
    }

    /// Asserts that at least one log message exists at the given level containing the substring,
    /// removes the first matching message, and returns `self` for method chaining.
    #[track_caller]
    pub fn assert_and_remove(&mut self, level: Level, substring: &[&str]) -> &mut Self {
        let pos = self.entries.iter().position(|e| e.level == level && substring.iter().all(|s| e.line.contains(s)));
        match pos {
            Some(i) => {
                self.entries.remove(i);
                self
            }
            None => panic!(
                "expected log at {:?} containing {:?}; no such message found.\n\nLogs:\n{}",
                level, substring, self
            ),
        }
    }

    /// Asserts that no log messages remain at any of the given levels.
    #[track_caller]
    pub fn assert_no_remaining_at(&mut self, levels: impl IntoIterator<Item = Level>) -> &mut Self {
        let level_set: BTreeSet<_> = levels.into_iter().collect();
        let remaining: Vec<_> = self.entries.iter().filter(|e| level_set.contains(&e.level)).cloned().collect();
        if !remaining.is_empty() {
            panic!(
                "unexpected log messages at specified levels:\n\n{}\n\n(levels checked: {:?})",
                Logs { entries: remaining },
                level_set.iter().collect::<Vec<_>>()
            );
        }
        self
    }
}

impl Clone for BufferWriter {
    fn clone(&self) -> Self {
        Self { buffer: self.buffer.clone(), guard: None }
    }
}

impl io::Write for BufferWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut guard = self.buffer.lock();
        guard.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn te_state<T: SendData + Clone>(stage: impl AsRef<str>, state: &T) -> TraceEntry {
    TraceEntry::State { stage: Name::from(stage.as_ref()), state: Box::new(state.clone()) }
}

pub fn tm_state<'a, T: SendData>(
    at_stage: &'a str,
    prop: impl Fn(&T) -> bool + Send + 'a,
    property: &'a str,
) -> TraceMatch<'a> {
    TraceMatch::Property(
        Box::new(move |src| {
            let Some(TraceEntry::State { stage, state }) = src.entry() else {
                return false;
            };
            stage.as_str() == at_stage && state.cast_ref::<T>().is_ok_and(&prop)
        }),
        format!("state at {} of type {} with {}", at_stage, type_name::<T>(), property),
    )
}

pub fn te_input<T: SendData + Clone>(stage: impl AsRef<str>, msg: &T) -> TraceEntry {
    TraceEntry::Input { stage: Name::from(stage.as_ref()), input: Box::new(msg.clone()) }
}

pub fn te_send(from: impl AsRef<str>, to: impl AsRef<str>, msg: impl amaru_pure_stage::SendData) -> TraceEntry {
    TraceEntry::suspend(amaru_pure_stage::Effect::send(from, to, Box::new(msg)))
}

pub fn te_terminate(at_stage: impl AsRef<str>) -> TraceEntry {
    TraceEntry::suspend(Effect::Terminate { at_stage: Name::from(at_stage.as_ref()) })
}

pub fn te_clock_read(at_stage: impl AsRef<str>) -> TraceEntry {
    TraceEntry::suspend(Effect::clock(at_stage))
}

pub fn te_terminated(at_stage: impl AsRef<str>, reason: TerminationReason) -> TraceEntry {
    TraceEntry::Terminated { stage: Name::from(at_stage.as_ref()), reason }
}

fn collect_trace(running: &SimulationRunning, drop_clock: bool) -> Vec<TraceEntry> {
    let mut tb = running.trace_buffer().lock();
    let trace = tb
        .iter_entries()
        // .map(|(_, e)| e) // left here for ease of debugging: comment next line instead of this to see effect responses
        .filter_map(|(_, entry)| {
            let drop =
                matches!(entry, TraceEntry::Resume { .. }) || (drop_clock && matches!(entry, TraceEntry::Clock(_)));
            (!drop).then_some(entry)
        })
        .collect::<Vec<_>>();
    tb.clear();
    trace
}

#[track_caller]
pub fn assert_trace(running: &SimulationRunning, expected: &[TraceEntry]) {
    let trace = collect_trace(running, false);
    pretty_assertions::assert_eq!(trace, expected);
}

/// Like [`assert_trace`], ignoring simulated time.
///
/// Drops `Resume` entries and [`TraceEntry::Clock`] advances (including clock
/// literals left in `expected`). [`amaru_pure_stage::Instant`] values inside the
/// remaining entries compare equal at any distance, so a sampled effect duration
/// cannot fail a test that does not assert time. Tests that check a specific
/// instant keep using [`assert_trace`].
#[track_caller]
pub fn assert_trace_no_clock(running: &SimulationRunning, expected: &[TraceEntry]) {
    let _tolerance = amaru_pure_stage::Instant::with_tolerance_for_test(std::time::Duration::MAX);
    let actual = collect_trace(running, true);
    let actual = actual.iter().collect::<Vec<_>>();
    let expected = expected.iter().filter(|entry| !matches!(entry, TraceEntry::Clock(_))).collect::<Vec<_>>();
    pretty_assertions::assert_eq!(actual, expected);
}

/// How far the simulation is driven after overrides are installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimulationRunMode {
    /// Resolve external effects and auto-advance scheduled wakeups until the graph is idle
    /// (or otherwise blocked without a pending sleep). Default for most stage tests.
    UntilBlocked,
    /// Resolve external effects but stop at the first scheduled wakeup without advancing
    /// the clock. Use when a stage would otherwise re-arm a timer forever under a frozen
    /// external world (e.g. ledger height held constant).
    UntilSleeping,
    /// Resolve external effects and elapse sampled effect durations, then stop at the first
    /// stage timer without firing it. A sampled effect duration is not a stage sleep: the
    /// handler still has to finish, and only the timer the stage armed is left pending.
    UntilStageTimer,
    /// Like [`Self::UntilStageTimer`], then fire that one timer and stop at the next.
    ///
    /// A stage that re-arms a timer on every wake would not terminate under [`Self::UntilBlocked`].
    ThroughOneTimer,
}

/// Common simulation harness for stage unit tests.
///
/// This factors out the repetitive boilerplate of:
/// - setting up a `BufferWriter` + tracing subscriber for log capture,
/// - creating a `SimulationBuilder` with a trace buffer,
/// - installing resources and creating/wiring/preloading the stage(s),
/// - enabling virtual child stages (the recommended default per the README),
/// - installing external effect overrides, and
/// - running until blocked (auto-advancing scheduled wakeups).
///
/// The caller provides:
/// - `guards`: the deserializers required for the stage, its messages, child stages, and any
///   external effects (typically built by a per-stage `register_guards()` function).
/// - `build_network`: a closure that receives a fresh `SimulationBuilder` by value (so
///   builder options like [`SimulationBuilder::with_mailbox_size`] can be applied), installs
///   stage(s) (`network.stage(...)`), wires them up, preloads input messages, and returns
///   the builder. Resource installation should be done via the `setup_resources` closure
///   (see below).
/// - `setup_resources`: a function that will be called with `&Resources` (from the
///   `SimulationBuilder`) so the caller can put stores, validators, etc.
/// - `setup_overrides`: a function that will be called with `&mut SimulationRunning` after
///   the network has started (and virtual child stages have been enabled). Use it to call
///   `running.override_external_effect::<T>(...)`.
///
/// For a different run policy, use [`run_simulation_with`].
#[track_caller]
pub fn run_simulation<F, G>(
    rt: &Handle,
    guards: DeserializerGuards,
    build_network: impl FnOnce(SimulationBuilder) -> SimulationBuilder,
    setup_resources: F,
    setup_overrides: G,
) -> (SimulationRunning, DeserializerGuards, Logs)
where
    F: FnOnce(&Resources),
    G: FnOnce(&mut SimulationRunning),
{
    run_simulation_with(rt, guards, build_network, setup_resources, setup_overrides, SimulationRunMode::UntilBlocked)
}

/// Like [`run_simulation`], but chooses how far to drive the simulation after setup.
///
/// `build_network` receives the builder by value so callers can apply builder options
/// (e.g. [`SimulationBuilder::with_mailbox_size`]) before staging/wiring/preloading.
#[track_caller]
pub fn run_simulation_with<F, G>(
    rt: &Handle,
    guards: DeserializerGuards,
    build_network: impl FnOnce(SimulationBuilder) -> SimulationBuilder,
    setup_resources: F,
    setup_overrides: G,
    mode: SimulationRunMode,
) -> (SimulationRunning, DeserializerGuards, Logs)
where
    F: FnOnce(&Resources),
    G: FnOnce(&mut SimulationRunning),
{
    let logs = install_test_log_capture(BufferWriter::new());

    let since_network_start = start_in_era().relative_time;
    let network = SimulationBuilder::default()
        .with_trace_buffer(TraceBuffer::new_shared(100, 1000000))
        .with_global_epoch_offset(since_network_start)
        .with_initial_clock(Instant::at_offset(Duration::from_secs(10), since_network_start));

    setup_resources(network.resources());

    let network = build_network(network);

    let mut running = network.run(rt);
    running.use_virtual_child_stages(true);
    setup_overrides(&mut running);

    match mode {
        SimulationRunMode::UntilBlocked => {
            running.run(Run::skip_and_resolve());
        }
        SimulationRunMode::UntilSleeping => {
            while let amaru_pure_stage::simulation::Blocked::Busy { .. } = running.run(Run::default()) {
                rt.block_on(running.await_external_effect());
            }
        }
        SimulationRunMode::UntilStageTimer => drive_until_stage_timer(rt, &mut running),
        SimulationRunMode::ThroughOneTimer => {
            drive_until_stage_timer(rt, &mut running);
            if let Some(next_wakeup) = running.next_wakeup()
                && running.skip_to_next_wakeup(Some(next_wakeup))
            {
                drive_until_stage_timer(rt, &mut running);
            }
        }
    }

    (running, guards, logs.logs())
}

/// Resolve effects and elapse their sampled durations, stopping when a stage timer is next.
fn drive_until_stage_timer(rt: &Handle, running: &mut SimulationRunning) {
    use amaru_pure_stage::simulation::Blocked;
    loop {
        match running.run(Run::default()) {
            Blocked::Busy { external_effects, .. } if external_effects > 0 => {
                // A not-yet-due effect is left unpolled, so this await returns None while
                // some other stage is busy. Elapse that effect unless a stage timer is sooner.
                if rt.block_on(running.await_external_effect()).is_none() && !running.elapse_effect_wakeups() {
                    break;
                }
            }
            Blocked::Sleeping { .. } => {
                if !running.elapse_effect_wakeups() {
                    break;
                }
            }
            Blocked::Idle
            | Blocked::Deadlock(_)
            | Blocked::Breakpoint(_)
            | Blocked::Busy { .. }
            | Blocked::Terminated(_) => break,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StartTimes {
    pub relative_time: Duration,
    pub slot: Slot,
    pub epoch: Epoch,
}

#[expect(clippy::unwrap_used)]
pub fn start_in_era() -> StartTimes {
    let summary = PREPROD_ERA_HISTORY.current_era_summary();
    // need to place the simulation within the current era
    let relative_time = summary.start.time + Duration::from_hours(1);
    let slot = PREPROD_ERA_HISTORY.relative_time_to_slot(relative_time).unwrap();
    let epoch = PREPROD_ERA_HISTORY.slot_to_epoch(slot, slot).unwrap();
    StartTimes { relative_time, slot, epoch }
}

// Re-export TraceMatch (the type) so stage test_setup modules can use it without reaching into amaru_pure_stage.
pub use amaru_pure_stage::TraceMatch;
// Re-export the external effect matchers for convenient use in stage tests.
pub use amaru_pure_stage::{tm_external_effect, tm_external_effect_match};

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn logs_skip_backtrace_continuation_lines() {
        let mut writer = BufferWriter::new();
        writer
            .write_all(
                b"2026-09-01T00:00:00.000000Z  WARN amaru_consensus::stages::validate_block: block.invalid error=mock\n",
            )
            .unwrap();
        writer.write_all(b"Stack backtrace:\n").unwrap();
        writer.write_all(b"   0: anyhow::error::capture\n").unwrap();
        let mut logs = writer.logs();
        logs.assert_and_remove(Level::WARN, &["block.invalid"]).assert_no_remaining_at([
            Level::DEBUG,
            Level::INFO,
            Level::WARN,
            Level::ERROR,
        ]);
    }
}
