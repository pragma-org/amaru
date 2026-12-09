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
    path::PathBuf,
    time::Duration,
};

use amaru_bootstrap::{DownloadProgress, bootstrap::import_historical_blocks};
use amaru_kernel::{IsHeader, NetworkName, Point};
use amaru_ledger::store::ReadStore;
use amaru_mithril::HistoricalSnapshot;
use amaru_observability::info;
use amaru_ouroboros::BaseReadChainStore;
use amaru_stores::rocksdb::{ReadOnlyRocksDB, RocksDbConfig, consensus::RocksDBStore};
use anyhow::{Context, ensure};

const LOG_INTERVAL: Duration = Duration::from_secs(30);

pub(super) async fn bootstrap(network: NetworkName, chain_dir: PathBuf, ledger_dir: PathBuf) -> anyhow::Result<()> {
    let (store, through) = tokio::task::spawn_blocking(move || {
        let store = RocksDBStore::open(&RocksDbConfig::new(chain_dir)).context("open bootstrapped chain database")?;
        ensure!(
            store.get_anchor_point() == Point::Origin && store.get_best_chain_tip() == Point::Origin,
            "the chain database has already been initialized by the node"
        );
        let ledger =
            ReadOnlyRocksDB::new(&RocksDbConfig::new(ledger_dir)).context("open bootstrapped ledger database")?;
        let ledger_tip = ledger.tip().context("read the stored bootstrap point")?;
        let header = store
            .load_header(&ledger_tip.hash())
            .filter(|header| header.slot() == ledger_tip.slot())
            .with_context(|| format!("the chain database is missing the bootstrap header at {ledger_tip}"))?;
        let through = header.point();
        ensure!(store.has_block(&through.hash())?, "the chain database is missing the bootstrap block at {through}");
        store.prepare_historical_import(&header)?;
        Ok::<_, anyhow::Error>((store, through))
    })
    .await??;
    let snapshot = HistoricalSnapshot::fetch(network, through).await?;
    let total_chunks = snapshot.chunk_count();
    let terminal = io::stdout().is_terminal() && io::stderr().is_terminal();
    let mut progress = DownloadProgress::new(
        terminal,
        total_chunks,
        "{spinner:.green} Downloading historical blocks {bar:40.green} [{human_pos}/{human_len} chunks] ({eta} remaining)",
        LOG_INTERVAL,
    );
    tokio::task::spawn_blocking(move || {
        let report = |downloaded_chunks, completed| {
            info!(bootstrap::progress::HISTORICAL_BLOCKS, downloaded_chunks, total_chunks, completed);
        };
        let blocks = snapshot.into_blocks_with_progress(|| {
            progress.advance(1, false, |downloaded_chunks| report(downloaded_chunks, false));
        });
        let result = blocks.and_then(|blocks| import_historical_blocks(&store, blocks, through, &()));
        let downloaded_chunks = progress.clear();
        if !terminal && result.is_ok() {
            report(downloaded_chunks, true);
        }
        result
    })
    .await?
}
