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

//! In-memory source of verified Mithril blocks for ingestion.

use std::{collections::BTreeMap, io::Read, thread};

use amaru_kernel::{Hash, NetworkName, NetworkPoint, Point};
use anyhow::{Context, Result, ensure};
use mithril_cardano_node_internal_database::immutable_trio_names;
use mithril_client::{
    common::{CompressionAlgorithm, ImmutablesLocation, MultiFilesUri},
    file_downloader::FileDownloadRetryPolicy,
};
use reqwest::{StatusCode, blocking::Client};
use sha2::{Digest, Sha256};
use tar::Archive;

use crate::{
    download::{
        build_client, latest_snapshot, validate_snapshot_range, verify_snapshot_certificate, verify_snapshot_digests,
    },
    immutable::{ImmutableChunkSize, iter_indexed_chunks, read_buffered_chunk, verify_indexed_blocks},
};

const MAX_CHUNK_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TAR_OVERHEAD: u64 = 64 * 1024;

/// A certified Mithril snapshot for importing block history without writing an immutable store.
pub struct HistoricalSnapshot {
    chunk_size: ImmutableChunkSize,
    through: Point,
    locations: Vec<MultiFilesUri>,
    digests: BTreeMap<String, String>,
}

impl HistoricalSnapshot {
    /// Fetch and authenticate the digest manifest once for the block import.
    pub async fn fetch(network: NetworkName, through: Point) -> Result<Self> {
        let chunk_size = ImmutableChunkSize::for_network(network)?;
        let through_chunk = chunk_size.chunk_for_slot(through.slot_or_default());
        let client = build_client(network, None).await?;
        let database_client = client.cardano_database_v2();
        let (_, snapshot) = latest_snapshot(&database_client, 0).await?;
        let snapshot_through = snapshot.beacon.immutable_file_number;
        validate_snapshot_range(through_chunk, snapshot_through)?;
        let certificate = verify_snapshot_certificate(&client, &snapshot).await?;
        let digests = verify_snapshot_digests(&database_client, &certificate, &snapshot).await?.digests;
        // The signed Merkle root commits to the digest values in filename order.
        // Require the canonical filenames so each position identifies exactly one file.
        ensure!(
            digests.len() as u64 == snapshot_through.saturating_add(1).saturating_mul(3)
                && (0..=snapshot_through).flat_map(immutable_trio_names).all(|name| digests.contains_key(&name)),
            "Mithril digest manifest does not cover the canonical immutable file range"
        );
        let mut locations = snapshot
            .immutables
            .locations
            .into_iter()
            .filter_map(|location| {
                let ImmutablesLocation::CloudStorage {
                    uri,
                    compression_algorithm: Some(CompressionAlgorithm::Zstandard),
                } = location
                else {
                    return None;
                };
                Some(uri)
            })
            .collect::<Vec<_>>();
        ensure!(!locations.is_empty(), "Mithril snapshot has no Zstandard immutable download locations");
        locations.sort();
        Ok(Self { chunk_size, through, locations, digests })
    }

    /// Number of immutable chunks in the import range, including the bootstrap point's chunk.
    pub fn chunk_count(&self) -> u64 {
        self.chunk_size.chunk_for_slot(self.through.slot_or_default()) + 1
    }

    /// Verify that the snapshot contains the bootstrap point, then stream verified blocks in chain order.
    /// Create and consume the iterator on a blocking thread. Only the current chunk is held in memory.
    pub fn into_blocks(self) -> Result<impl Iterator<Item = Result<(NetworkPoint, Vec<u8>)>>> {
        self.into_blocks_with_progress(|| {})
    }

    /// Like [`Self::into_blocks`], with a callback after each import chunk is downloaded and its
    /// files are verified. The initial download to check the bootstrap point is excluded.
    pub fn into_blocks_with_progress(
        self,
        mut on_chunk_downloaded: impl FnMut(),
    ) -> Result<impl Iterator<Item = Result<(NetworkPoint, Vec<u8>)>>> {
        let http = Client::builder().build()?;
        let chunk_size = self.chunk_size;
        let through = self.through;
        let chunk_count = self.chunk_count();
        let read_chunk = move |chunk| {
            let (blocks, secondary) = self.download_chunk(&http, chunk)?;
            read_buffered_chunk(chunk, blocks, &secondary)
        };
        let target = verify_indexed_blocks(read_chunk(chunk_count - 1)?, chunk_size)
            .find(|block| match block {
                Ok((point, _)) => through.matches_network_point(*point),
                Err(_) => true,
            })
            .transpose()?;
        ensure!(target.is_some(), "bootstrap point {through} was not found in the Mithril snapshot");
        let chunks = iter_indexed_chunks(0..chunk_count, move |chunk| {
            let blocks = read_chunk(chunk)?;
            on_chunk_downloaded();
            Ok(blocks)
        });
        Ok(verify_indexed_blocks(chunks, chunk_size))
    }

    fn download_chunk(&self, http: &Client, chunk: u64) -> Result<(Vec<u8>, Vec<u8>)> {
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
                match download() {
                    Ok(files) => return Ok(files),
                    Err(error) => last_error = Some(error),
                }
                if attempt < retry.attempts {
                    thread::sleep(retry.delay_between_attempts);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no compatible immutable download location")))
            .with_context(|| format!("download and verify Mithril immutable chunk {chunk}"))
    }
}

fn read_verified_archive(
    reader: impl Read,
    chunk: u64,
    digests: &BTreeMap<String, String>,
) -> Result<(Vec<u8>, Vec<u8>)> {
    let names: [String; 3] = immutable_trio_names(chunk).try_into().ok().context("expected three immutable files")?;
    let mut files = names.map(|name| (name, None));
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
