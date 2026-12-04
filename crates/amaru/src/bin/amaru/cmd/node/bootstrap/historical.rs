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

use std::path::PathBuf;

use amaru_bootstrap::{BootstrapObserver, BootstrapProgress};
use amaru_kernel::{HeaderHash, NetworkName, Point, RawBlock};
use amaru_ledger::store::ReadStore;
use amaru_mithril::HistoricalSnapshot;
use amaru_ouroboros::BaseReadChainStore;
use amaru_progress_bar::{ProgressBar, TerminalProgressBar};
use amaru_stores::rocksdb::{ReadOnlyRocksDB, RocksDbConfig, consensus::RocksDBStore};
use anyhow::{Context, ensure};

struct Progress {
    bar: TerminalProgressBar,
}

impl Drop for Progress {
    fn drop(&mut self) {
        self.bar.clear_shared();
    }
}

impl BootstrapObserver for Progress {
    fn on_progress(&self, _: BootstrapProgress) {}

    fn on_historical_block(&self, _: HeaderHash, _: &RawBlock) {
        self.bar.increment();
    }
}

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
        let through = store
            .load_point(&ledger_tip.hash())
            .filter(|point| *point != Point::Origin && point.slot() == ledger_tip.slot())
            .with_context(|| format!("the chain database is missing the bootstrap header at {ledger_tip}"))?;
        ensure!(store.has_block(&through.hash())?, "the chain database is missing the bootstrap block at {through}");
        Ok::<_, anyhow::Error>((store, through))
    })
    .await??;
    let observer = Progress {
        bar: TerminalProgressBar::new(
            0_u64,
            "{spinner:.green} Downloading and importing historical blocks {human_pos} ({per_sec})",
        ),
    };
    let snapshot = HistoricalSnapshot::fetch(network, through).await?;
    tokio::task::spawn_blocking(move || {
        amaru_bootstrap::bootstrap::import_historical_blocks(&store, snapshot.into_blocks()?, through, &observer)
    })
    .await?
}
