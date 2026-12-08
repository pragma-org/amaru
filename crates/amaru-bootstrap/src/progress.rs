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
    io::{self, IsTerminal},
    sync::Mutex,
    time::{Duration, Instant},
};

use amaru_kernel::{Epoch, HeaderHash, NetworkPoint, RawBlock};
use amaru_observability::info;
use amaru_progress_bar::{NoProgressBar, ProgressBar, ProgressBarFactory, TerminalProgressBar};

const STRUCTURED_DOWNLOAD_INTERVAL: Duration = Duration::from_secs(5);

/// A high-level stage in the bootstrap process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum BootstrapStage {
    /// Discover the snapshots available for the selected network.
    DiscoveringSnapshots,
    /// Choose and inspect the three-snapshot bootstrap window.
    SelectingSnapshots,
    /// Download or reuse the selected snapshot archives.
    DownloadingSnapshots,
    /// Import the selected snapshots into the ledger store.
    ImportingSnapshots,
    /// Seed the chain store from the imported snapshot state.
    InitializingChainStore,
}

impl BootstrapStage {
    fn as_str(self) -> &'static str {
        match self {
            Self::DiscoveringSnapshots => "discovering_snapshots",
            Self::SelectingSnapshots => "selecting_snapshots",
            Self::DownloadingSnapshots => "downloading_snapshots",
            Self::ImportingSnapshots => "importing_snapshots",
            Self::InitializingChainStore => "initializing_chain_store",
        }
    }
}

/// Canonical progress reported by a bootstrap operation.
///
/// Download counters are absolute across all selected snapshots and include archives reused from
/// the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum BootstrapProgress {
    /// Bootstrap moved to a new high-level stage.
    StageChanged { stage: BootstrapStage },
    /// The bootstrap snapshot window was selected.
    SnapshotsSelected {
        snapshot_count: usize,
        /// Sum of compressed archive sizes when every selected size is known.
        total_bytes: Option<u64>,
    },
    /// Absolute download state across the selected snapshot window.
    DownloadProgress { downloaded_bytes: u64, completed_snapshots: usize },
    /// Bootstrap completed successfully.
    Completed { epoch: Epoch, point: NetworkPoint },
}

/// Receives canonical bootstrap progress and historical blocks.
///
/// Observers are passive: return values cannot influence snapshot selection, downloads, imports,
/// cancellation, or completion.
pub trait BootstrapObserver: Send + Sync {
    fn on_progress(&self, progress: BootstrapProgress);

    /// Receives the indexed hash and borrowed raw block after its database batch commits,
    /// in archive order. Runs synchronously; clone any data needed after this call returns.
    /// Reimporting the same history emits the callbacks again. Failed or uncommitted batches
    /// emit no callbacks. Historical blocks are stored without ledger replay or adoption events.
    fn on_historical_block(&self, _hash: HeaderHash, _raw_block: &RawBlock) {}
}

impl BootstrapObserver for () {
    fn on_progress(&self, _: BootstrapProgress) {}
}

/// Render download progress as a terminal bar or throttled log updates.
pub struct DownloadProgress {
    bar: Option<TerminalProgressBar>,
    position: u64,
    log_interval: Duration,
    last_log_at: Option<Instant>,
}

impl DownloadProgress {
    /// Start tracking a download. A total of zero indicates an unknown length.
    pub fn new(terminal: bool, total: u64, template: &str, log_interval: Duration) -> Self {
        let bar = terminal.then(|| TerminalProgressBar::new(total, template));
        Self { bar, position: 0, log_interval, last_log_at: None }
    }

    /// Advance the download. In log mode, report the first update, then at most once per
    /// configured interval. A milestone always logs immediately.
    pub fn advance(&mut self, amount: u64, milestone: bool, report: impl FnOnce(u64)) {
        self.position = self.position.saturating_add(amount);
        if let Some(bar) = &self.bar {
            bar.tick(usize::try_from(amount).unwrap_or(usize::MAX));
        } else {
            let now = Instant::now();
            if milestone || self.last_log_at.is_none_or(|last| now.duration_since(last) >= self.log_interval) {
                self.last_log_at = Some(now);
                report(self.position);
            }
        }
    }

    /// Clear the terminal indicator and return the final position.
    pub fn clear(self) -> u64 {
        if let Some(bar) = &self.bar {
            bar.clear_shared();
        }
        self.position
    }
}

/// The standard bootstrap observer used by [`crate::bootstrap`].
///
/// It renders an aggregate download bar on an interactive terminal and emits structured telemetry
/// otherwise. Renderer selection does not affect the events produced by bootstrap.
pub(crate) struct DefaultBootstrapObserver(Mutex<Renderer>);

impl DefaultBootstrapObserver {
    pub(crate) fn new() -> Self {
        Self(Mutex::new(Renderer { terminal: io::stderr().is_terminal(), ..Renderer::default() }))
    }
}

impl BootstrapObserver for DefaultBootstrapObserver {
    fn on_progress(&self, progress: BootstrapProgress) {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).render(progress);
    }
}

#[derive(Default)]
struct Renderer {
    terminal: bool,
    total_bytes: Option<u64>,
    completed_snapshots: usize,
    download: Option<DownloadProgress>,
}

impl Renderer {
    fn render(&mut self, progress: BootstrapProgress) {
        match progress {
            BootstrapProgress::SnapshotsSelected { snapshot_count, total_bytes } => {
                self.total_bytes = total_bytes;
                if !self.terminal {
                    info!(bootstrap::progress::SNAPSHOTS_SELECTED, snapshot_count, total_bytes = @total_bytes);
                }
            }
            BootstrapProgress::StageChanged { stage } => {
                if stage == BootstrapStage::DownloadingSnapshots {
                    self.download = Some(DownloadProgress::new(
                        self.terminal,
                        self.total_bytes.unwrap_or(0),
                        "{spinner:.green} Downloading snapshots {bytes_per_sec:>10} {bar:40.green} [{bytes:>10}/{total_bytes:<10}] ({eta} remaining)",
                        STRUCTURED_DOWNLOAD_INTERVAL,
                    ));
                } else {
                    self.finish_download();
                }
                if !self.terminal {
                    info!(bootstrap::progress::STAGE, stage = stage.as_str().to_owned());
                }
            }
            BootstrapProgress::DownloadProgress { downloaded_bytes, completed_snapshots } => {
                if let Some(progress) = &mut self.download {
                    progress.advance(
                        downloaded_bytes.saturating_sub(progress.position),
                        completed_snapshots > self.completed_snapshots,
                        |downloaded_bytes| {
                            info!(bootstrap::progress::DOWNLOAD, downloaded_bytes, completed_snapshots);
                        },
                    );
                }
                self.completed_snapshots = completed_snapshots;
            }
            BootstrapProgress::Completed { epoch, point } => {
                self.finish_download();
                if !self.terminal {
                    info!(bootstrap::progress::COMPLETE, epoch, point = point.to_string());
                }
            }
        }
    }

    fn finish_download(&mut self) {
        if let Some(progress) = self.download.take() {
            let downloaded_bytes = progress.clear();
            info!(
                bootstrap::progress::PHASE_COMPLETED,
                phase = "download_snapshots",
                downloaded_bytes,
                completed_snapshots = self.completed_snapshots
            );
        }
    }
}

/// Keeps detailed import progress terminal-only. Canonical bootstrap state is reported through
/// [`BootstrapObserver`], independently from this lower-level decoder progress.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BootstrapProgressFactory;

impl ProgressBarFactory for BootstrapProgressFactory {
    fn create_for(&self, _phase: &'static str, length: usize, template: &str) -> Box<dyn ProgressBar> {
        if io::stderr().is_terminal() {
            TerminalProgressBar::new(length as u64, template).boxed()
        } else {
            Box::new(NoProgressBar {})
        }
    }
}
