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

use amaru_kernel::{Epoch, NetworkPoint};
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
    /// Verified chunks in the historical import. Completion follows the final store write.
    HistoricalBlocks { downloaded_chunks: u64, total_chunks: u64, completed: bool },
    /// Bootstrap completed successfully.
    Completed { epoch: Epoch, point: NetworkPoint },
}

/// Receives canonical bootstrap progress.
///
/// Observers are passive: return values cannot influence snapshot selection, downloads, imports,
/// cancellation, or completion.
pub trait BootstrapObserver: Send + Sync {
    fn on_progress(&self, progress: BootstrapProgress);
}

/// The standard bootstrap observer used by [`crate::bootstrap()`].
///
/// It renders an aggregate download bar on an interactive terminal and emits structured telemetry
/// otherwise. Renderer selection does not affect the events produced by bootstrap.
pub struct DefaultBootstrapObserver(Mutex<Renderer>);

impl DefaultBootstrapObserver {
    pub fn new(terminal: bool) -> Self {
        Self(Mutex::new(Renderer { terminal, ..Renderer::default() }))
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
    downloaded_bytes: u64,
    completed_snapshots: usize,
    download_progress: Option<Box<dyn ProgressBar>>,
    last_download_at: Option<Instant>,
    stage: Option<BootstrapStage>,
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
                    if self.terminal {
                        self.download_progress = Some(TerminalProgressBar::new(
                            self.total_bytes.unwrap_or(0),
                            "{spinner:.green} Downloading snapshots {bytes_per_sec:>10} {bar:40.green} [{bytes:>10}/{total_bytes:<10}] ({eta} remaining)",
                        ).boxed());
                    }
                } else {
                    self.finish_download();
                }
                self.stage = Some(stage);
                if !self.terminal {
                    info!(bootstrap::progress::STAGE, stage = stage.as_str().to_owned());
                }
            }
            BootstrapProgress::DownloadProgress { downloaded_bytes, completed_snapshots } => {
                if let Some(progress) = &self.download_progress {
                    progress.tick(
                        usize::try_from(downloaded_bytes.saturating_sub(self.downloaded_bytes)).unwrap_or(usize::MAX),
                    );
                }
                let now = Instant::now();
                if !self.terminal
                    && (completed_snapshots > self.completed_snapshots
                        || self
                            .last_download_at
                            .is_none_or(|last| now.duration_since(last) >= STRUCTURED_DOWNLOAD_INTERVAL))
                {
                    self.last_download_at = Some(now);
                    info!(bootstrap::progress::DOWNLOAD, downloaded_bytes, completed_snapshots);
                }
                self.downloaded_bytes = downloaded_bytes;
                self.completed_snapshots = completed_snapshots;
            }
            BootstrapProgress::HistoricalBlocks { downloaded_chunks, total_chunks, completed } => {
                if self.terminal {
                    if completed {
                        self.finish_download();
                    } else if downloaded_chunks == 0 {
                        self.download_progress = Some(TerminalProgressBar::new(
                            total_chunks,
                            "{spinner:.green} Downloading historical blocks {bar:40.green} [{human_pos}/{human_len} chunks] ({eta} remaining)",
                        ).boxed());
                    } else if let Some(bar) = &self.download_progress {
                        bar.increment();
                    }
                } else if completed
                    || downloaded_chunks == 0
                    || self.last_download_at.is_none_or(|last| last.elapsed() >= Duration::from_secs(30))
                {
                    self.last_download_at = Some(Instant::now());
                    info!(bootstrap::progress::HISTORICAL_BLOCKS, downloaded_chunks, total_chunks, completed);
                }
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
        if let Some(progress) = self.download_progress.take() {
            progress.clear();
        }
        if self.stage.take() == Some(BootstrapStage::DownloadingSnapshots) {
            info!(
                bootstrap::progress::PHASE_COMPLETED,
                phase = "download_snapshots",
                downloaded_bytes = self.downloaded_bytes,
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
