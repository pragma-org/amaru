// Copyright 2025 PRAGMA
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

use std::{fs, io, path::Path};
#[cfg(feature = "mithril")]
use std::{io::IsTerminal, path::PathBuf, time::Duration};

use amaru::{
    aws::S3Config,
    bootstrap::bootstrap,
    default_snapshots_dir,
    lifecycle::{Runnable, RuntimeKind},
};
#[cfg(feature = "mithril")]
use amaru_bootstrap::bootstrap::{DownloadProgress, import_historical_blocks};
use amaru_kernel::{Epoch, GlobalParameters, NetworkName, utils::path::relative_path};
#[cfg(feature = "mithril")]
use amaru_kernel::{IsHeader, Point};
#[cfg(feature = "mithril")]
use amaru_ledger::store::ReadStore;
#[cfg(feature = "mithril")]
use amaru_mithril::HistoricalSnapshot;
use amaru_observability::{info, warn};
#[cfg(feature = "mithril")]
use amaru_ouroboros::BaseReadChainStore;
#[cfg(feature = "mithril")]
use amaru_stores::rocksdb::{ReadOnlyRocksDB, RocksDbConfig, consensus::RocksDBStore};
#[cfg(feature = "mithril")]
use anyhow::{Context, ensure};
use clap::Parser;

#[derive(Debug, Parser)]
pub struct Args {
    /// The target bootstrap epoch; this is the epoch Amaru will start from.
    ///
    /// At least 3 past epochs must exist. When omitted, this defaults the latest available epoch
    /// from known snapshots.
    #[arg(
        long = "epoch",
        value_name = amaru::value_names::UINT,
        env = amaru::env_vars::EPOCH,
    )]
    epoch: Option<Epoch>,

    #[command(flatten)]
    network: amaru::args::Network,

    #[command(flatten, next_help_heading = "Storage options")]
    db_chain: amaru::args::DbChain,

    #[command(flatten, next_help_heading = "Storage options")]
    db_ledger: amaru::args::DbLedger,

    /// Download and import all historical blocks through the bootstrap point from Mithril.
    ///
    /// Includes Byron blocks. Requires additional download time and chain database space.
    /// Before starting the node, rerun to retry the import through the stored bootstrap point.
    #[cfg(feature = "mithril")]
    #[arg(long, env = "AMARU_HISTORICAL_BLOCKS", default_value_t = false)]
    historical_blocks: bool,

    #[command(flatten)]
    s3: amaru::args::S3,

    /// Override network's global parameters for custom testnets / devnets.
    ///
    /// DO NOT override for known networks (e.g. mainnet, preprod, preview, ...), as these parameters are set in stone.
    #[command(flatten, next_help_heading = "Network global parameters")]
    global_parameters: GlobalParameters,

    /// Show global network parameter overrides, for custom testnets.
    #[arg(long)]
    pub(crate) help_global_parameters: bool,
}

pub(crate) fn runnable(args: Args) -> Runnable {
    Runnable::exit_on_signal(RuntimeKind::Io, move || run(args))
}

async fn run(args: Args) -> anyhow::Result<()> {
    let network = NetworkName::from(args.network);

    let global_parameters = network.as_global_parameters().cloned().unwrap_or(args.global_parameters);

    let db_ledger = args.db_ledger.into_path_buf(network);

    let db_chain = args.db_chain.into_path_buf(network);

    info!(
        cli::node::BOOTSTRAP,
        db_chain = relative_path(&db_chain)?.display().to_string(),
        db_ledger = relative_path(&db_ledger)?.display().to_string(),
        network,
        epoch = @args.epoch.map(|e| e.to_string()),
    );

    let ledger_db_populated = is_populated(&db_ledger)?;
    let chain_db_populated = is_populated(&db_chain)?;

    #[cfg(feature = "mithril")]
    if args.historical_blocks && ledger_db_populated && chain_db_populated {
        return import_history(network, db_chain, db_ledger).await;
    }

    if ledger_db_populated || chain_db_populated {
        let mut messages = Vec::new();

        if ledger_db_populated {
            let dir = relative_path(&db_ledger)?.display().to_string();
            let hint = "ledger directory already exists: use another location or remove it manually";
            warn!(cli::db_ledger::EXIST, dir, hint);
            messages.push(format!("{hint} ({dir})"));
        }

        if chain_db_populated {
            let dir = relative_path(&db_chain)?.display().to_string();
            let hint = "chain directory already exists: use another location or remove it manually";
            warn!(cli::db_chain::EXIST, dir, hint);
            messages.push(format!("{hint} ({dir})"));
        }

        anyhow::bail!("{}", messages.join("; "));
    }

    let chain = db_chain.clone();
    #[cfg(feature = "mithril")]
    let chain = if args.historical_blocks {
        amaru_bootstrap::bootstrap::BootstrapChain::WithHistory(chain)
    } else {
        chain.into()
    };

    bootstrap(
        network,
        &global_parameters,
        db_ledger.clone(),
        chain,
        default_snapshots_dir(network).into(),
        args.epoch,
        S3Config {
            bucket: args.s3.bucket,
            endpoint: args.s3.endpoint,
            region: args.s3.region,
            public_url: args.s3.public_url,
        },
        amaru_bootstrap::BootstrapCancellation::new(),
    )
    .await?;

    #[cfg(feature = "mithril")]
    if args.historical_blocks {
        import_history(network, db_chain, db_ledger).await?;
    }

    Ok(())
}

/// Whether `dir` holds anything. An empty directory is no more a database than a missing one, and
/// the build script keeps empty ledger directories around for cargo to watch.
///
/// A directory that cannot be read is not reported as empty: this guards existing databases, so it
/// must not let a bootstrap through on a failed inspection.
fn is_populated(dir: &Path) -> Result<bool, io::Error> {
    match fs::read_dir(dir) {
        Ok(mut entries) => Ok(entries.next().is_some()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(io::Error::new(err.kind(), format!("{}: {err}", dir.display()))),
    }
}

#[cfg(feature = "mithril")]
async fn import_history(network: NetworkName, chain_dir: PathBuf, ledger_dir: PathBuf) -> anyhow::Result<()> {
    let (store, through) = tokio::task::spawn_blocking(move || open_history_store(chain_dir, ledger_dir)).await??;
    let snapshot = HistoricalSnapshot::fetch(network, through).await?;
    let total_chunks = snapshot.chunk_count();
    let terminal = io::stdout().is_terminal() && io::stderr().is_terminal();
    let mut progress = DownloadProgress::new(
        terminal,
        total_chunks,
        "{spinner:.green} Downloading historical blocks {bar:40.green} [{human_pos}/{human_len} chunks] ({eta} remaining)",
        Duration::from_secs(30),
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

#[cfg(feature = "mithril")]
fn open_history_store(chain_dir: PathBuf, ledger_dir: PathBuf) -> anyhow::Result<(RocksDBStore, Point)> {
    let store = RocksDBStore::open(&RocksDbConfig::new(chain_dir)).context("open bootstrapped chain database")?;
    ensure!(
        store.get_anchor_point() == Point::Origin && store.get_best_chain_tip() == Point::Origin,
        "the chain database has already been initialized by the node"
    );
    let ledger = ReadOnlyRocksDB::new(&RocksDbConfig::new(ledger_dir)).context("open bootstrapped ledger database")?;
    let ledger_tip = ledger.tip().context("read the stored bootstrap point")?;
    let header = store
        .load_header(&ledger_tip.hash())
        .filter(|header| header.slot() == ledger_tip.slot())
        .with_context(|| format!("the chain database is missing the bootstrap header at {ledger_tip}"))?;
    let through = header.point();
    ensure!(store.has_block(&through.hash())?, "the chain database is missing the bootstrap block at {through}");
    store.prepare_historical_import(&header)?;
    Ok((store, through))
}
