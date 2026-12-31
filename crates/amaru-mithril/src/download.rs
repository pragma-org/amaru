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
    collections::BTreeMap,
    fs,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
};

use amaru_kernel::{Hash, NetworkName, NetworkPoint, Point, Slot};
use amaru_observability::{info, warn};
use amaru_progress_bar::{ProgressBar, ProgressBarExt};
use anyhow::{Context, anyhow, ensure};
use async_trait::async_trait;
use itertools::Itertools;
use mithril_client::{
    CardanoDatabaseSnapshot, Client, ClientBuilder, MessageBuilder, MithrilCertificate,
    cardano_database_client::{CardanoDatabaseClient, DownloadUnpackOptions, ImmutableFileRange, VerifiedDigests},
    common::{CompressionAlgorithm, ImmutablesLocation, MultiFilesUri, SignedEntityTypeDiscriminants},
    feedback::{FeedbackReceiver, MithrilEvent, MithrilEventCardanoDatabase},
    file_downloader::FileDownloadRetryPolicy,
};
use reqwest::{StatusCode, blocking::Client as HttpClient};
use sha2::{Digest, Sha256};
use tar::Archive;
use thiserror::Error;

use crate::immutable::{
    ImmutableChunkSize, chunk_for_slot, immutable_chunk_is_complete, immutable_trio_names, iter_indexed_chunks,
    read_chunk_blocks, validate_immutable_files, validate_immutable_resume_point, validated_download_boundary,
    verify_indexed_blocks,
};

type ProgressFactory = Arc<dyn Fn(usize, &str) -> Box<dyn ProgressBar + Send + Sync> + Send + Sync>;

/// A phase of snapshot download and verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MithrilDownloadStage {
    FetchingSnapshot,
    ValidatingCertificate,
    Downloading { files: u64 },
    VerifyingDatabase { from_chunk: u64, through_chunk: u64, files: u64 },
    DatabaseVerified,
}

impl MithrilDownloadStage {
    fn as_str(self) -> &'static str {
        match self {
            Self::FetchingSnapshot => "fetching_snapshot",
            Self::ValidatingCertificate => "validating_certificate",
            Self::Downloading { .. } => "downloading",
            Self::VerifyingDatabase { .. } => "verifying_database",
            Self::DatabaseVerified => "database_verified",
        }
    }
}

/// Renderer-independent progress produced by a Mithril database download.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MithrilDownloadProgress {
    StageChanged { stage: MithrilDownloadStage },
    CertificateValidated,
    SnapshotSelected { hash: String, through_chunk: u64 },
    Downloaded { downloaded_bytes: u64, completed_files: u64, total_files: u64, total_bytes: Option<u64> },
}

/// Passive consumer of canonical Mithril download progress.
pub trait MithrilDownloadObserver: Send + Sync {
    fn on_progress(&self, progress: MithrilDownloadProgress);
}

/// Result of a verified resume-aware Mithril download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MithrilDownloadReport {
    pub immutable_dir: PathBuf,
    /// Downloaded snapshot, or `None` when a verified immutable cache was reused.
    pub snapshot_hash: Option<String>,
}

/// Actionable outcomes from snapshot selection, download, cache validation, and verification.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum MithrilDownloadError {
    #[error("Mithril download cancelled")]
    Cancelled,
    #[error("historical tip {from} conflicts with bootstrap point {through}")]
    InvalidRange { from: NetworkPoint, through: Point },
    #[error("bootstrap point {0} was not found in the Mithril snapshot")]
    MissingBootstrapPoint(Point),
    #[error("no applicable Mithril snapshot is available")]
    Unavailable {
        #[source]
        source: anyhow::Error,
    },
    #[error("latest Mithril snapshot ends at chunk {through_chunk}, before required chunk {required_chunk}")]
    Inapplicable { through_chunk: u64, required_chunk: u64 },
    #[error("immutable cache validation failed after bounded repair")]
    InvalidCache {
        #[source]
        source: anyhow::Error,
    },
    #[error("Mithril certificate or database verification failed")]
    Validation {
        #[source]
        source: anyhow::Error,
    },
    #[error("Mithril download failed: {0}")]
    Download(#[from] anyhow::Error),
}

#[derive(Default)]
struct MonotonicDownloadState {
    downloaded_bytes: u64,
    completed_files: u64,
    total_files: u64,
    total_bytes: Option<u64>,
}

struct MonotonicDownloadObserver {
    inner: Arc<dyn MithrilDownloadObserver>,
    state: Mutex<MonotonicDownloadState>,
}

impl MonotonicDownloadObserver {
    fn new(inner: Arc<dyn MithrilDownloadObserver>) -> Self {
        Self { inner, state: Mutex::new(MonotonicDownloadState::default()) }
    }
}

impl MithrilDownloadObserver for MonotonicDownloadObserver {
    fn on_progress(&self, progress: MithrilDownloadProgress) {
        let progress = match progress {
            other @ (MithrilDownloadProgress::SnapshotSelected { .. }
            | MithrilDownloadProgress::StageChanged { .. }
            | MithrilDownloadProgress::CertificateValidated) => other,
            MithrilDownloadProgress::Downloaded { downloaded_bytes, completed_files, total_files, total_bytes } => {
                let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                state.downloaded_bytes = state.downloaded_bytes.max(downloaded_bytes);
                state.completed_files = state.completed_files.max(completed_files);
                state.total_files = state.total_files.max(total_files);
                state.total_bytes = state.total_bytes.max(total_bytes);
                MithrilDownloadProgress::Downloaded {
                    downloaded_bytes: state.downloaded_bytes,
                    completed_files: state.completed_files,
                    total_files: state.total_files,
                    total_bytes: state.total_bytes,
                }
            }
        };
        self.inner.on_progress(progress);
    }
}

struct ProgressBarObserver {
    with_progress: ProgressFactory,
    state: Mutex<ProgressBarState>,
}

#[derive(Default)]
struct ProgressBarState {
    progress: Option<(MithrilDownloadStage, Box<dyn ProgressBar>)>,
    completed_files: u64,
}

impl Drop for ProgressBarState {
    fn drop(&mut self) {
        if let Some((_, progress)) = self.progress.take() {
            progress.clear();
        }
    }
}

impl MithrilDownloadObserver for ProgressBarObserver {
    fn on_progress(&self, progress: MithrilDownloadProgress) {
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match progress {
            MithrilDownloadProgress::StageChanged { stage } => {
                if let Some((phase, progress)) = state.progress.take() {
                    progress.finish(|| {
                        if matches!(phase, MithrilDownloadStage::Downloading { .. }) {
                            info!(
                                mithril::progress::PHASE_COMPLETED,
                                phase = phase.as_str(),
                                completed_files = state.completed_files
                            );
                        } else {
                            info!(mithril::progress::PHASE_COMPLETED, phase = phase.as_str());
                        }
                    });
                }
                let (length, template) = match stage {
                    MithrilDownloadStage::FetchingSnapshot => {
                        (0, "{spinner:.green} {elapsed_precise} fetching Mithril snapshot metadata".to_string())
                    }
                    MithrilDownloadStage::ValidatingCertificate => (
                        0,
                        "{spinner:.green} {elapsed_precise} validating Mithril certificate chain ({pos} certificates)"
                            .to_string(),
                    ),
                    MithrilDownloadStage::Downloading { files } => {
                        state.completed_files = 0;
                        (files, "{spinner:.green} Downloading Mithril files {bytes_per_sec:>10} {bar:40.green} [{pos}/{len}] ({eta} remaining)".to_string())
                    }
                    MithrilDownloadStage::VerifyingDatabase { from_chunk, through_chunk, files } => (
                        0,
                        format!(
                            "{{spinner:.green}} {{elapsed_precise}} verifying immutable chunks {from_chunk}..={through_chunk} ({files} files)"
                        ),
                    ),
                    MithrilDownloadStage::DatabaseVerified => return,
                };
                state.progress =
                    Some((stage, (self.with_progress)(usize::try_from(length).unwrap_or(usize::MAX), &template)));
            }
            MithrilDownloadProgress::CertificateValidated => {
                if let Some((_, progress)) = &state.progress {
                    progress.increment();
                }
            }
            MithrilDownloadProgress::Downloaded { completed_files, .. } => {
                if let Some((_, progress)) = &state.progress {
                    progress.tick(
                        usize::try_from(completed_files.saturating_sub(state.completed_files)).unwrap_or(usize::MAX),
                    );
                }
                state.completed_files = completed_files;
            }
            MithrilDownloadProgress::SnapshotSelected { .. } => {}
        }
    }
}

#[derive(Default)]
struct CanonicalDownloadState {
    cached_bytes: u64,
    cached_files: u64,
    requested_files: u64,
    files: BTreeMap<u64, (u64, u64, bool)>,
    known_bytes: u64,
    downloaded_bytes: u64,
    completed_files: u64,
}

impl CanonicalDownloadState {
    fn update_file(&mut self, name: u64, size: u64, downloaded: u64) {
        if let Some((old_size, old_downloaded, was_completed)) = self.files.insert(name, (size, downloaded, false)) {
            self.known_bytes = self.known_bytes.saturating_sub(old_size);
            self.downloaded_bytes = self.downloaded_bytes.saturating_sub(old_downloaded);
            self.completed_files -= u64::from(was_completed);
        }
        self.known_bytes = self.known_bytes.saturating_add(size);
        self.downloaded_bytes = self.downloaded_bytes.saturating_add(downloaded);
    }

    fn complete_file(&mut self, name: &u64) {
        if let Some((size, downloaded, completed)) = self.files.get_mut(name) {
            self.downloaded_bytes = self.downloaded_bytes.saturating_sub(*downloaded).saturating_add(*size);
            if !*completed {
                self.completed_files += 1;
            }
            *downloaded = *size;
            *completed = true;
        }
    }
}

struct CanonicalFeedbackReceiver {
    observer: Arc<dyn MithrilDownloadObserver>,
    state: Mutex<CanonicalDownloadState>,
}

impl CanonicalFeedbackReceiver {
    fn new(observer: Arc<dyn MithrilDownloadObserver>, cached_bytes: u64, cached_files: u64) -> Self {
        Self {
            observer,
            state: Mutex::new(CanonicalDownloadState {
                cached_bytes,
                cached_files,
                ..CanonicalDownloadState::default()
            }),
        }
    }

    fn report(&self, state: &CanonicalDownloadState) {
        let all_sizes_known = state.files.len() as u64 == state.requested_files;
        let total_bytes = all_sizes_known.then(|| state.cached_bytes.saturating_add(state.known_bytes));
        self.observer.on_progress(MithrilDownloadProgress::Downloaded {
            downloaded_bytes: state.cached_bytes.saturating_add(state.downloaded_bytes),
            completed_files: state.cached_files + state.completed_files,
            total_files: state.cached_files.saturating_add(state.requested_files),
            total_bytes,
        });
    }
}

#[async_trait]
#[allow(clippy::wildcard_enum_match_arm)]
impl FeedbackReceiver for CanonicalFeedbackReceiver {
    async fn handle_event(&self, event: MithrilEvent) {
        let event = match event {
            MithrilEvent::CardanoDatabase(event) => event,
            MithrilEvent::CertificateValidated { .. } | MithrilEvent::CertificateFetchedFromCache { .. } => {
                self.observer.on_progress(MithrilDownloadProgress::CertificateValidated);
                return;
            }
            _ => return,
        };
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match event {
            MithrilEventCardanoDatabase::Started { total_immutable_files, .. } => {
                state.requested_files = total_immutable_files;
                self.observer.on_progress(MithrilDownloadProgress::StageChanged {
                    stage: MithrilDownloadStage::Downloading { files: state.cached_files + state.requested_files },
                });
            }
            MithrilEventCardanoDatabase::ImmutableDownloadStarted { immutable_file_number, size, .. } => {
                state.update_file(immutable_file_number, size, 0);
            }
            MithrilEventCardanoDatabase::ImmutableDownloadProgress {
                immutable_file_number,
                downloaded_bytes,
                size,
                ..
            } => {
                state.update_file(immutable_file_number, size, downloaded_bytes);
            }
            MithrilEventCardanoDatabase::ImmutableDownloadCompleted { immutable_file_number, .. } => {
                state.complete_file(&immutable_file_number);
            }
            _ => return,
        }
        self.report(&state);
    }
}

async fn build_client(
    network: NetworkName,
    feedback: Option<Arc<dyn FeedbackReceiver>>,
) -> Result<Client, MithrilDownloadError> {
    const TESTNET_GENESIS_KEY: &str = "5b3132372c37332c3132342c3136312c362c3133372c3133312c3231332c3230372c3131372c3139382c38352c3137362c3139392c3136322c3234312c36382c3132332c3131392c3134352c31332c3233322c3234332c34392c3232392c322c3234392c3230352c3230352c33392c3233352c34345d";
    let (mithril_network, verification_key) = match network {
        NetworkName::Mainnet => (
            "release-mainnet",
            "5b3139312c36362c3134302c3138352c3133382c31312c3233372c3230372c3235302c3134342c32372c322c3138382c33302c31322c38312c3135352c3230342c31302c3137392c37352c32332c3133382c3139362c3231372c352c31342c32302c35372c37392c33392c3137365d",
        ),
        NetworkName::Preprod => ("release-preprod", TESTNET_GENESIS_KEY),
        NetworkName::Preview => ("pre-release-preview", TESTNET_GENESIS_KEY),
        NetworkName::Testnet(_) => {
            return Err(anyhow!("Mithril is only supported on mainnet, preprod and preview").into());
        }
    };
    let mut builder = ClientBuilder::automatic(mithril_network, verification_key)
        .with_capabilities(SignedEntityTypeDiscriminants::CardanoDatabase.into())
        .with_origin_tag(Some("AMARU".to_string()));
    if let Some(feedback) = feedback {
        builder = builder.add_feedback_receiver(feedback);
    }

    // The SDK blocks during discovery. Build off the executor even on a current-thread runtime.
    tokio::task::spawn_blocking(move || builder.build())
        .await
        .map_err(anyhow::Error::from)?
        .map_err(|source| MithrilDownloadError::Unavailable { source })
}

async fn certified_snapshot(
    client: &Client,
    from_chunk: u64,
    required_chunk: u64,
    observer: Option<&dyn MithrilDownloadObserver>,
) -> Result<(String, CardanoDatabaseSnapshot, MithrilCertificate), MithrilDownloadError> {
    let database_client = client.cardano_database_v2();
    let unavailable = |source| MithrilDownloadError::Unavailable { source };
    let snapshots = database_client.list().await.map_err(unavailable)?;
    let selected = snapshots
        .into_iter()
        .max_by(|left, right| left.beacon.cmp(&right.beacon))
        .ok_or_else(|| unavailable(anyhow!("no Mithril cardano-db snapshot found")))?;
    info!(mithril::snapshot::FETCH, hash = selected.hash, from_chunk);
    let snapshot = database_client
        .get(&selected.hash)
        .await
        .map_err(unavailable)?
        .ok_or_else(|| unavailable(anyhow!("Mithril snapshot not found: {}", selected.hash)))?;
    let through_chunk = snapshot.beacon.immutable_file_number;
    if required_chunk > through_chunk {
        return Err(MithrilDownloadError::Inapplicable { through_chunk, required_chunk });
    }
    if let Some(observer) = observer {
        observer.on_progress(MithrilDownloadProgress::SnapshotSelected { hash: selected.hash.clone(), through_chunk });
        observer
            .on_progress(MithrilDownloadProgress::StageChanged { stage: MithrilDownloadStage::ValidatingCertificate });
    }
    let certificate = client
        .certificate()
        .verify_chain(&snapshot.certificate_hash)
        .await
        .context("verify the Mithril certificate chain")
        .map_err(|source| MithrilDownloadError::Validation { source })?;
    Ok((selected.hash, snapshot, certificate))
}

async fn verify_snapshot_digests(
    database_client: &CardanoDatabaseClient,
    certificate: &MithrilCertificate,
    snapshot: &CardanoDatabaseSnapshot,
) -> Result<VerifiedDigests, MithrilDownloadError> {
    database_client
        .download_and_verify_digests(certificate, snapshot)
        .await
        .context("verify the Mithril immutable digests")
        .map_err(|source| MithrilDownloadError::Validation { source })
}

pub async fn download_from_mithril(
    network: NetworkName,
    target_dir: PathBuf,
    from_chunk: u64,
    with_progress: ProgressFactory,
) -> Result<(), MithrilDownloadError> {
    let observer = Arc::new(ProgressBarObserver { with_progress, state: Mutex::default() });
    download_from_mithril_with_chunk_range(network, target_dir, from_chunk, None, None, observer, (0, 0))
        .await
        .map(|_| ())
}

async fn download_from_mithril_with_chunk_range(
    network: NetworkName,
    target_dir: PathBuf,
    from_chunk: u64,
    resume_chunk: Option<u64>,
    requested_through_chunk: Option<u64>,
    observer: Arc<dyn MithrilDownloadObserver>,
    cached: (u64, u64),
) -> Result<String, MithrilDownloadError> {
    observer.on_progress(MithrilDownloadProgress::StageChanged { stage: MithrilDownloadStage::FetchingSnapshot });
    let feedback = Arc::new(CanonicalFeedbackReceiver::new(observer.clone(), cached.0, cached.1));
    let client = build_client(network, Some(feedback)).await?;
    let database_client = client.cardano_database_v2();
    let required_chunk = resume_chunk.into_iter().chain(requested_through_chunk).fold(from_chunk, u64::max);
    let (snapshot_hash, snapshot, certificate) =
        certified_snapshot(&client, from_chunk, required_chunk, Some(observer.as_ref())).await?;
    let through_chunk = requested_through_chunk.unwrap_or(snapshot.beacon.immutable_file_number);

    let immutable_file_range = requested_through_chunk.map_or(ImmutableFileRange::From(from_chunk), |through_chunk| {
        ImmutableFileRange::Range(from_chunk, through_chunk)
    });
    let download_unpack_options =
        DownloadUnpackOptions { allow_override: true, include_ancillary: false, ..DownloadUnpackOptions::default() };
    let immutable_file_count = immutable_file_range.length(through_chunk) * 3;
    let reuse_cache = cached_range_covers_snapshot(&target_dir.join("immutable"), from_chunk, through_chunk)?;
    info!(mithril::snapshot::VERIFY_DIGESTS, target_dir = target_dir.display().to_string());
    let verified_digests = verify_snapshot_digests(&database_client, &certificate, &snapshot).await?;
    let download = async || {
        info!(mithril::snapshot::DOWNLOAD, target_dir = target_dir.display().to_string(), from_chunk, through_chunk);
        database_client
            .download_unpack(&snapshot, &immutable_file_range, &target_dir, download_unpack_options)
            .await
            .map_err(MithrilDownloadError::Download)
    };
    let verify_database = async || {
        observer.on_progress(MithrilDownloadProgress::StageChanged {
            stage: MithrilDownloadStage::VerifyingDatabase { from_chunk, through_chunk, files: immutable_file_count },
        });
        info!(mithril::snapshot::VERIFY_DATABASE, target_dir = target_dir.display().to_string());
        database_client
            .verify_cardano_database(
                &certificate,
                &snapshot,
                &immutable_file_range,
                false,
                &target_dir,
                &verified_digests,
            )
            .await
    };
    if !reuse_cache {
        download().await?;
    }
    let (merkle_proof, reused_cache) = match verify_database().await {
        Ok(proof) => (proof, reuse_cache),
        Err(source) if reuse_cache => {
            warn!(mithril::snapshot::REDOWNLOAD_CACHE, from_chunk, through_chunk, reason = source.to_string());
            download().await?;
            let proof =
                verify_database().await.map_err(|source| MithrilDownloadError::Validation { source: source.into() })?;
            (proof, false)
        }
        Err(source) => return Err(MithrilDownloadError::Validation { source: source.into() }),
    };
    let message = MessageBuilder::new()
        .compute_cardano_database_message(&certificate, &merkle_proof)
        .await
        .map_err(|source| MithrilDownloadError::Validation { source })?;

    if !certificate.match_message(&message) {
        return Err(MithrilDownloadError::Validation {
            source: anyhow::anyhow!("Mithril certificate verification failed"),
        });
    }

    if reused_cache {
        info!(mithril::snapshot::REUSE_CACHE, from_chunk, through_chunk);
    }

    observer.on_progress(MithrilDownloadProgress::StageChanged { stage: MithrilDownloadStage::DatabaseVerified });
    info!(mithril::snapshot::READY, target_dir = target_dir.display().to_string());

    Ok(snapshot_hash)
}

fn cached_range_covers_snapshot(
    immutable_dir: &Path,
    from_chunk: u64,
    through_chunk: u64,
) -> Result<bool, MithrilDownloadError> {
    let last_chunk = match validate_immutable_files(immutable_dir) {
        Ok(last_chunk) => last_chunk,
        Err(source)
            if source
                .downcast_ref::<io::Error>()
                .is_none_or(|error| matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidData)) =>
        {
            warn!(mithril::snapshot::REDOWNLOAD_CACHE, from_chunk, through_chunk, reason = source.to_string());
            return Ok(false);
        }
        Err(source) => return Err(MithrilDownloadError::InvalidCache { source }),
    };
    Ok(last_chunk == Some(through_chunk)
        && immutable_chunk_is_complete(immutable_dir, from_chunk)
            .map_err(|source| MithrilDownloadError::Download(source.into()))?)
}

/// Downloads a verified Mithril database from `resume_point` through the immutable chunk containing `until_slot`.
///
/// When `until_slot` is `None`, the download continues through the selected snapshot's latest immutable chunk.
pub async fn download_from_mithril_for_range_with_observer(
    network: NetworkName,
    target_dir: PathBuf,
    resume_point: Point,
    until_slot: Option<Slot>,
    observer: Arc<dyn MithrilDownloadObserver>,
) -> Result<MithrilDownloadReport, MithrilDownloadError> {
    let immutable_dir = target_dir.join("immutable");
    let resume_chunk = chunk_for_slot(network, resume_point.slot_or_default())?;
    let requested_through_chunk =
        until_slot.map(|slot| chunk_for_slot(network, slot).map(|chunk| chunk.max(resume_chunk))).transpose()?;
    let observer = Arc::new(MonotonicDownloadObserver::new(observer));
    let mut rebuilt = false;
    let mut repair = |source: anyhow::Error| {
        if rebuilt {
            return Err(MithrilDownloadError::InvalidCache {
                source: source.context("immutable cache validation failed after rebuild"),
            });
        }
        rebuild_immutable_cache(&immutable_dir, &source)?;
        rebuilt = true;
        Ok(())
    };

    loop {
        let from_chunk = match validated_download_boundary(&immutable_dir, network, resume_point) {
            Ok(from_chunk) => from_chunk,
            Err(error) => {
                repair(error)?;
                continue;
            }
        };

        let snapshot_hash = match download_from_mithril_with_chunk_range(
            network,
            target_dir.clone(),
            from_chunk,
            Some(resume_chunk),
            requested_through_chunk,
            observer.clone(),
            cached_download_state(&immutable_dir, Some(from_chunk))?,
        )
        .await
        {
            Ok(snapshot_hash) => snapshot_hash,
            Err(source @ MithrilDownloadError::Inapplicable { .. }) => {
                return reuse_immutable_cache(immutable_dir, network, resume_point, observer.as_ref(), source);
            }
            Err(source) => return Err(source),
        };

        match validate_immutable_resume_point(&immutable_dir, network, resume_point) {
            Ok(()) => return Ok(MithrilDownloadReport { immutable_dir, snapshot_hash: Some(snapshot_hash) }),
            Err(error) => repair(error)?,
        }
    }
}

fn reuse_immutable_cache(
    immutable_dir: PathBuf,
    network: NetworkName,
    resume_point: Point,
    observer: &dyn MithrilDownloadObserver,
    inapplicable: MithrilDownloadError,
) -> Result<MithrilDownloadReport, MithrilDownloadError> {
    validated_download_boundary(&immutable_dir, network, resume_point).map_err(|source| {
        MithrilDownloadError::InvalidCache { source: source.context("immutable cache validation failed") }
    })?;
    validate_immutable_resume_point(&immutable_dir, network, resume_point).map_err(|_| inapplicable)?;
    let (downloaded_bytes, completed_files) = cached_download_state(&immutable_dir, None)?;
    observer.on_progress(MithrilDownloadProgress::Downloaded {
        downloaded_bytes,
        completed_files,
        total_files: completed_files,
        total_bytes: Some(downloaded_bytes),
    });
    Ok(MithrilDownloadReport { immutable_dir, snapshot_hash: None })
}

/// Count cache files below the download boundary, or the entire cache when no download is needed.
fn cached_download_state(immutable_dir: &Path, before_chunk: Option<u64>) -> anyhow::Result<(u64, u64)> {
    let mut entries = match fs::read_dir(immutable_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(error) => return Err(error.into()),
    };
    entries.try_fold((0_u64, 0_u64), |(bytes, chunks), entry| {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            return Ok((bytes, chunks));
        }
        let path = entry.path();
        let is_cached = before_chunk.is_none_or(|before_chunk| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.parse::<u64>().ok())
                .is_some_and(|chunk| chunk < before_chunk)
        });
        if !is_cached {
            return Ok((bytes, chunks));
        }
        let is_chunk = path.extension().and_then(|extension| extension.to_str()) == Some("chunk");
        Ok((bytes.saturating_add(entry.metadata()?.len()), chunks.saturating_add(u64::from(is_chunk))))
    })
}

fn rebuild_immutable_cache(immutable_dir: &Path, reason: &anyhow::Error) -> anyhow::Result<()> {
    warn!(
        mithril::snapshot::REBUILD_CACHE,
        immutable_dir = immutable_dir.display().to_string(),
        reason = reason.to_string()
    );
    match fs::remove_dir_all(immutable_dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

const MAX_CHUNK_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TAR_OVERHEAD: u64 = 64 * 1024;

/// A certified Mithril snapshot for importing block history without writing an immutable store.
pub struct HistoricalSnapshot {
    chunk_size: ImmutableChunkSize,
    first_chunk: u64,
    through: Point,
    locations: Vec<MultiFilesUri>,
    digests: BTreeMap<String, String>,
}

impl HistoricalSnapshot {
    /// Fetch and authenticate the digest manifest once for the block import.
    pub async fn fetch(network: NetworkName, through: Point) -> Result<Self, MithrilDownloadError> {
        Self::fetch_from(network, NetworkPoint::Origin, through).await
    }

    /// Begin the verified stream at the start of the chunk containing the last committed block.
    pub async fn fetch_from(
        network: NetworkName,
        from: NetworkPoint,
        through: Point,
    ) -> Result<Self, MithrilDownloadError> {
        let chunk_size = ImmutableChunkSize::for_network(network)?;
        if from != NetworkPoint::Origin && from.slot_or_default() >= through.slot_or_default() {
            return Err(MithrilDownloadError::InvalidRange { from, through });
        }
        let first_chunk = chunk_size.chunk_for_slot(from.slot_or_default());
        let through_chunk = chunk_size.chunk_for_slot(through.slot_or_default());
        let client = build_client(network, None).await?;
        let database_client = client.cardano_database_v2();
        let (_, snapshot, certificate) = certified_snapshot(&client, 0, through_chunk, None).await?;
        let snapshot_through = snapshot.beacon.immutable_file_number;
        let digests = verify_snapshot_digests(&database_client, &certificate, &snapshot).await?.digests;
        // The signed Merkle root commits to the digest values in filename order.
        // Require the canonical filenames so each position identifies exactly one file.
        if digests.len() as u64 != snapshot_through.saturating_add(1).saturating_mul(3)
            || (0..=snapshot_through).flat_map(immutable_trio_names).any(|name| !digests.contains_key(&name))
        {
            return Err(MithrilDownloadError::Validation {
                source: anyhow!("Mithril digest manifest does not cover the canonical immutable file range"),
            });
        }
        let locations = snapshot
            .immutables
            .locations
            .into_iter()
            .filter_map(|location| match location {
                ImmutablesLocation::CloudStorage {
                    uri,
                    compression_algorithm: Some(CompressionAlgorithm::Zstandard),
                } => Some(uri),
                ImmutablesLocation::CloudStorage { .. } | ImmutablesLocation::Unknown => None,
            })
            .sorted()
            .collect_vec();
        if locations.is_empty() {
            return Err(MithrilDownloadError::Unavailable {
                source: anyhow!("Mithril snapshot has no Zstandard immutable download locations"),
            });
        }
        Ok(Self { chunk_size, first_chunk, through, locations, digests })
    }

    /// Number of immutable chunks in the import range, including the bootstrap point's chunk.
    pub fn chunk_count(&self) -> u64 {
        self.chunk_size.chunk_for_slot(self.through.slot_or_default()) + 1 - self.first_chunk
    }

    /// Verify that the snapshot contains the bootstrap point, then stream verified blocks in chain order.
    /// Create and consume the iterator on a blocking thread. Only the current chunk is held in memory.
    /// Calls back after each import chunk is downloaded and its
    /// files are verified. The initial download to check the bootstrap point is excluded.
    pub fn into_blocks_with_progress(
        self,
        mut on_chunk_downloaded: impl FnMut(),
        is_cancelled: impl Fn() -> bool + Copy,
    ) -> Result<impl Iterator<Item = Result<(NetworkPoint, Vec<u8>), MithrilDownloadError>>, MithrilDownloadError> {
        let http = HttpClient::builder().build().context("create Mithril HTTP client")?;
        let archive_error = |source: anyhow::Error| {
            source
                .downcast::<MithrilDownloadError>()
                .unwrap_or_else(|source| MithrilDownloadError::Validation { source })
        };
        let chunk_size = self.chunk_size;
        let through = self.through;
        let first_chunk = self.first_chunk;
        let last_chunk = chunk_size.chunk_for_slot(through.slot_or_default());
        let read_chunk = move |chunk| {
            let (blocks, secondary) = self.download_chunk(&http, chunk, is_cancelled)?;
            read_chunk_blocks(chunk, Cursor::new(blocks), &secondary)
                .with_context(|| format!("invalid secondary index for Mithril chunk {chunk}"))
        };
        verify_indexed_blocks(read_chunk(last_chunk).map_err(archive_error)?, chunk_size)
            .filter_ok(|(point, _)| *point == through.to_network_point())
            .next()
            .transpose()
            .map_err(archive_error)?
            .ok_or(MithrilDownloadError::MissingBootstrapPoint(through))?;
        let chunks = iter_indexed_chunks(first_chunk..=last_chunk, move |chunk| {
            read_chunk(chunk).inspect(|_| on_chunk_downloaded())
        });
        Ok(verify_indexed_blocks(chunks, chunk_size).map(move |block| {
            if is_cancelled() { Err(MithrilDownloadError::Cancelled) } else { block.map_err(archive_error) }
        }))
    }

    fn download_chunk(
        &self,
        http: &HttpClient,
        chunk: u64,
        is_cancelled: impl Fn() -> bool,
    ) -> Result<(Vec<u8>, Vec<u8>), MithrilDownloadError> {
        let retry = FileDownloadRetryPolicy::default();
        let mut last_error = None;
        for uri in &self.locations {
            let location = uri.expand_for_immutable_file_number(chunk);
            let download = || {
                let response = http.get(&location.0).send().map_err(reqwest::Error::without_url)?;
                ensure!(response.status() == StatusCode::OK, "Mithril archive returned HTTP {}", response.status());
                read_verified_archive(zstd::Decoder::new(response)?, chunk, &self.digests)
            };
            for attempt in 1..=retry.attempts {
                if is_cancelled() {
                    return Err(MithrilDownloadError::Cancelled);
                }
                match download() {
                    Ok(files) => return Ok(files),
                    Err(error) => last_error = Some(error),
                }
                if attempt < retry.attempts && !is_cancelled() {
                    thread::sleep(retry.delay_between_attempts);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no compatible immutable download location")))
            .with_context(|| format!("download and verify Mithril immutable chunk {chunk}"))
            .map_err(MithrilDownloadError::Download)
    }
}

fn read_verified_archive(
    reader: impl Read,
    chunk: u64,
    digests: &BTreeMap<String, String>,
) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
    let mut files = immutable_trio_names(chunk).map(|name| (name, None));
    let mut bytes_remaining = MAX_CHUNK_BYTES;
    let mut archive = Archive::new(reader.take(MAX_CHUNK_BYTES + MAX_TAR_OVERHEAD));
    for entry in archive.entries()?.raw(true) {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            continue;
        }
        let path = entry.path()?;
        let (name, data) = files
            .iter_mut()
            .find(|(name, _)| path.file_name().is_some_and(|file| file == name.as_str()))
            .with_context(|| format!("unexpected immutable archive entry {}", path.display()))?;
        ensure!(kind.is_file() && data.is_none(), "invalid or repeated immutable file {name}");
        bytes_remaining =
            bytes_remaining.checked_sub(entry.size()).context("Mithril chunk exceeds the in-memory size limit")?;
        let mut bytes = vec![0; usize::try_from(entry.size())?];
        entry.read_exact(&mut bytes)?;
        let digest = Hash::<32>::new(Sha256::digest(&bytes).into()).to_string();
        ensure!(digests.get(name) == Some(&digest), "Mithril digest mismatch for {name}");
        *data = Some(bytes);
    }
    let [(_, Some(blocks)), (_, Some(_)), (_, Some(secondary))] = files else {
        anyhow::bail!("Mithril archive is missing immutable files for chunk {chunk}");
    };
    Ok((blocks, secondary))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use amaru_kernel::Point;

    use super::*;
    use crate::immutable::tests::immutable_store;

    #[derive(Default)]
    struct RecordingObserver(Mutex<Vec<MithrilDownloadProgress>>);

    impl MithrilDownloadObserver for RecordingObserver {
        fn on_progress(&self, progress: MithrilDownloadProgress) {
            self.0.lock().unwrap().push(progress);
        }
    }

    fn inapplicable() -> MithrilDownloadError {
        MithrilDownloadError::Inapplicable { through_chunk: 1, required_chunk: 2 }
    }

    #[test]
    fn inapplicable_snapshot_reuses_a_verified_cache() {
        let (dir, blocks) = immutable_store();
        let observer = RecordingObserver::default();
        let (downloaded_bytes, completed_files) = cached_download_state(dir.path(), None).unwrap();

        let report = reuse_immutable_cache(
            dir.path().to_path_buf(),
            NetworkName::Preprod,
            blocks[1].0,
            &observer,
            inapplicable(),
        )
        .unwrap();

        assert_eq!(report.immutable_dir, dir.path());
        assert_eq!(report.snapshot_hash, None);
        assert_eq!(
            observer.0.lock().unwrap().as_slice(),
            [MithrilDownloadProgress::Downloaded {
                downloaded_bytes,
                completed_files,
                total_files: completed_files,
                total_bytes: Some(downloaded_bytes),
            }]
        );
    }

    #[test]
    fn inapplicable_snapshot_rejects_a_cache_with_the_wrong_hash() {
        let (dir, blocks) = immutable_store();
        let resume_point = Point::Specific(blocks[1].0.slot_or_default(), [0; 32].into(), blocks[1].0.block_height());

        assert!(matches!(
            reuse_immutable_cache(
                dir.path().to_path_buf(),
                NetworkName::Preprod,
                resume_point,
                &RecordingObserver::default(),
                inapplicable()
            ),
            Err(MithrilDownloadError::Inapplicable { .. })
        ));
    }

    #[test]
    fn inapplicable_snapshot_rejects_a_discontinuous_cache() {
        let (dir, blocks) = immutable_store();
        fs::remove_file(dir.path().join("00001.primary")).unwrap();

        assert!(matches!(
            reuse_immutable_cache(
                dir.path().to_path_buf(),
                NetworkName::Preprod,
                blocks[1].0,
                &RecordingObserver::default(),
                inapplicable()
            ),
            Err(MithrilDownloadError::InvalidCache { .. })
        ));
    }

    #[test]
    fn progress_remains_monotonic_across_a_cache_retry() {
        let recording = Arc::new(RecordingObserver::default());
        let observer = MonotonicDownloadObserver::new(recording.clone());

        observer.on_progress(MithrilDownloadProgress::Downloaded {
            downloaded_bytes: 100,
            completed_files: 2,
            total_files: 4,
            total_bytes: Some(200),
        });
        observer.on_progress(MithrilDownloadProgress::Downloaded {
            downloaded_bytes: 25,
            completed_files: 0,
            total_files: 4,
            total_bytes: None,
        });

        assert_eq!(
            recording.0.lock().unwrap().last(),
            Some(&MithrilDownloadProgress::Downloaded {
                downloaded_bytes: 100,
                completed_files: 2,
                total_files: 4,
                total_bytes: Some(200),
            })
        );
    }
}
