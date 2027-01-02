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
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use amaru::lifecycle::{Runnable, RuntimeKind};
use amaru_kernel::{BlockHeight, Epoch, Header, HeaderHash, IsHeader, NetworkName, Nonce, Point, PoolId, Slot};
use amaru_observability::warn;
use amaru_ouroboros::{BaseReadChainStore, DiagnosticChainStore};
use amaru_stores::rocksdb::{RocksDBHistoricalStores, RocksDbConfig, consensus::RocksDBStore};
use anyhow::Context;
use serde::Serialize;

use crate::cmd::pool::leadership::epoch_leadership;

/// Report what happened to every slot led by a pool in one epoch: whether a block was forged,
/// whether it is on the best chain and at what depth, and which competing blocks exist. Like
/// `pool schedule inspect`, this can only go back up to the available ledger snapshots, and
/// outcomes are only as complete as the chain database of this node.
#[derive(Debug, clap::Args)]
pub struct InspectArgs {
    /// Network whose chain and ledger databases should be read.
    #[command(flatten)]
    network: amaru::args::Network,

    /// Epoch for which to report led slots. Defaults to the epoch containing the current time.
    #[arg(long, value_name = amaru::value_names::UINT)]
    epoch: Option<Epoch>,

    /// VRF signing key, as raw bytes or an unencrypted cardano-cli envelope.
    #[arg(
        long,
        value_name = amaru::value_names::FILEPATH,
        env = amaru::env_vars::OPERATOR_VRF,
    )]
    operator_vrf: PathBuf,

    /// Emit UTC timestamps instead of timestamps in the configured local timezone.
    #[arg(long, action)]
    time_utc: bool,

    /// Chain database containing the epoch nonce, headers and best chain.
    #[command(flatten, next_help_heading = "Storage options")]
    db_chain: amaru::args::DbChain,

    /// Ledger database containing pool registrations and delegated stake.
    #[command(flatten, next_help_heading = "Storage options")]
    db_ledger: amaru::args::DbLedger,
}

/// What the chain database says about one led slot.
///
/// `Absent` means the database covers the slot but holds no block of the pool for it, without
/// telling a missed leadership check apart from a failed forge. `Unknown` means the database does
/// not cover the slot, because it lies before the history connected to the tip or past the tip.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Forged,
    Absent,
    Unknown,
}

/// The pool's own block at a led slot.
#[derive(Debug, Serialize, PartialEq, Eq)]
struct BlockEntry {
    hash: HeaderHash,
    height: BlockHeight,
    parent: Option<HeaderHash>,
    /// Raw VRF output of the header, the value chain selection breaks ties on.
    vrf_output: String,
    on_best_chain: bool,
    /// False marks a forge that failed before storing its block.
    has_block: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    depth: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid: Option<bool>,
}

/// A block of another pool: either at the same slot, or the best-chain block at the same height.
#[derive(Debug, Serialize, PartialEq, Eq)]
struct OtherBlockEntry {
    hash: HeaderHash,
    slot: Slot,
    height: BlockHeight,
    #[serde(serialize_with = "bech32_pool_id")]
    pool_id: PoolId,
    parent: Option<HeaderHash>,
    /// Raw VRF output of the header, the value chain selection breaks ties on.
    vrf_output: String,
    on_best_chain: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct SlotEntry {
    slot: Slot,
    relative_slot: u64,
    time: String,
    outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    block: Option<BlockEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    competing: Vec<OtherBlockEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    best_chain_at_height: Option<OtherBlockEntry>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct BlocksReport {
    epoch: Epoch,
    #[serde(serialize_with = "bech32_pool_id")]
    pool_id: PoolId,
    nonce: Nonce,
    speculative_nonce: bool,
    /// Start of the observed history connected to the tip; earlier slots report unknown.
    coverage_from_slot: Option<Slot>,
    tip_slot: Slot,
    slots: Vec<SlotEntry>,
}

/// Serialize a pool id in its bech32 form, as `pool schedule inspect` does.
fn bech32_pool_id<S: serde::Serializer>(pool_id: &PoolId, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(pool_id)
}

impl InspectArgs {
    pub fn into_runnable(self) -> Runnable {
        Runnable::exit_on_signal(RuntimeKind::Simple, move || async move { self.run() })
    }

    #[expect(clippy::print_stdout)]
    pub fn run(self) -> anyhow::Result<()> {
        let network = NetworkName::from(self.network);

        let global_parameters = network
            .as_global_parameters()
            .context("led slot reports require a built-in network with known global parameters")?;

        let era_history =
            network.as_era_history().context("led slot reports require a built-in network with known era history")?;

        let db_chain = self.db_chain.into_path_buf(network);
        let db_ledger = self.db_ledger.into_path_buf(network);

        let chain = RocksDBStore::open_for_readonly(&RocksDbConfig::new(db_chain.clone()))
            .with_context(|| format!("failed to open chain database at {}", db_chain.display()))?;

        let ledger_config = RocksDbConfig::new(db_ledger.clone());
        let ledger = RocksDBHistoricalStores::new(&ledger_config, 0);

        let leadership =
            epoch_leadership(&chain, &ledger, &self.operator_vrf, self.epoch, network, global_parameters, era_history)?;

        if leadership.speculative_nonce {
            let epoch = leadership.epoch;
            warn!(cli::pool::blocks::SPECULATIVE_NONCE, epoch);
        }

        let system_start = global_parameters.system_start();
        let classified = classify(
            &chain,
            leadership.pool_id,
            &leadership.led_slots,
            leadership.epoch_start,
            leadership.epoch_end,
            |slot| era_history.format_time(slot, system_start, self.time_utc),
        )?;

        println!(
            "{}",
            serde_json::to_string_pretty(&BlocksReport {
                epoch: leadership.epoch,
                pool_id: leadership.pool_id,
                nonce: leadership.nonce,
                speculative_nonce: leadership.speculative_nonce,
                coverage_from_slot: classified.coverage_from_slot,
                tip_slot: chain.get_best_chain_tip().slot_or_default(),
                slots: classified.slots,
            })?
        );

        Ok(())
    }
}

struct Classified {
    coverage_from_slot: Option<Slot>,
    slots: Vec<SlotEntry>,
}

fn classify<C: DiagnosticChainStore>(
    chain: &C,
    pool_id: PoolId,
    led_slots: &[Slot],
    epoch_start: Slot,
    epoch_end: Slot,
    format_time: impl Fn(Slot) -> anyhow::Result<String>,
) -> anyhow::Result<Classified> {
    let tip = chain.get_best_chain_tip();
    let led: BTreeSet<Slot> = led_slots.iter().copied().collect();

    let best_chain = best_chain_view(chain, &tip, epoch_start, epoch_end);

    let mut headers_at_led_slot: BTreeMap<Slot, Vec<Header>> = BTreeMap::new();
    for header in chain.load_headers() {
        if led.contains(&header.slot()) {
            headers_at_led_slot.entry(header.slot()).or_default().push(header);
        }
    }

    let covers = |slot: Slot| best_chain.floor.is_some_and(|from| slot >= from) && slot <= tip.slot_or_default();

    let slots = led_slots
        .iter()
        .map(|slot| {
            let headers = headers_at_led_slot.remove(slot).unwrap_or_default();
            let (ours, others): (Vec<_>, Vec<_>) = headers.into_iter().partition(|h| h.pool_id() == pool_id);
            let our_block = ours.iter().find(|h| chain.is_on_best_chain(h.point().into())).or_else(|| ours.first());

            let (outcome, block, best_chain_at_height) = match our_block {
                Some(header) => {
                    let entry = block_entry(chain, header, &tip)?;
                    let at_height = (!entry.on_best_chain)
                        .then(|| {
                            best_chain
                                .by_height
                                .get(&header.block_height().as_u64())
                                .cloned()
                                .or_else(|| best_chain_block_at_height(chain, header))
                        })
                        .flatten()
                        .map(|winner| other_block_entry(chain, &winner));
                    (Outcome::Forged, Some(entry), at_height)
                }
                None if covers(*slot) => (Outcome::Absent, None, None),
                None => (Outcome::Unknown, None, None),
            };

            Ok(SlotEntry {
                slot: *slot,
                relative_slot: slot.elapsed_from(epoch_start)?,
                time: format_time(*slot)?,
                outcome,
                block,
                competing: others.iter().map(|header| other_block_entry(chain, header)).collect(),
                best_chain_at_height,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;

    Ok(Classified { coverage_from_slot: best_chain.floor, slots })
}

struct BestChainView {
    /// Oldest slot reachable from the tip through parent links.
    floor: Option<Slot>,
    /// Best-chain headers of the inspected epoch, by block height.
    by_height: BTreeMap<u64, Header>,
}

/// Walk the best chain backwards from the tip until the epoch start, the genesis, or a missing
/// parent. Isolated headers without stored ancestry, such as bootstrap snapshot tips, never
/// extend the walk.
fn best_chain_view<C: DiagnosticChainStore>(
    chain: &C,
    tip: &Point,
    epoch_start: Slot,
    epoch_end: Slot,
) -> BestChainView {
    let mut floor = None;
    let mut by_height = BTreeMap::new();

    let mut current = tip.hash();
    while let Some(header) = chain.load_header(&current) {
        let slot = header.slot();
        let parent = header.parent();
        floor = Some(slot);
        if slot >= epoch_start && slot < epoch_end {
            by_height.insert(header.block_height().as_u64(), header);
        }
        if slot < epoch_start {
            break;
        }
        match parent {
            Some(parent) => current = parent,
            None => break,
        }
    }

    BestChainView { floor, by_height }
}

fn block_entry<C: DiagnosticChainStore>(chain: &C, header: &Header, tip: &Point) -> anyhow::Result<BlockEntry> {
    let on_best_chain = chain.is_on_best_chain(header.point().into());
    Ok(BlockEntry {
        hash: header.hash(),
        height: header.block_height(),
        parent: header.parent(),
        vrf_output: hex::encode(header.vrf_output()),
        on_best_chain,
        has_block: chain.has_block(&header.hash())?,
        depth: on_best_chain.then(|| tip.block_height() - header.block_height()),
        valid: chain.load_header_with_validity(&header.hash()).and_then(|(_, valid)| valid),
    })
}

fn other_block_entry<C: DiagnosticChainStore>(chain: &C, header: &Header) -> OtherBlockEntry {
    OtherBlockEntry {
        hash: header.hash(),
        slot: header.slot(),
        height: header.block_height(),
        pool_id: header.pool_id(),
        parent: header.parent(),
        vrf_output: hex::encode(header.vrf_output()),
        on_best_chain: chain.is_on_best_chain(header.point().into()),
    }
}

/// The best-chain block at the height of a block that lost chain selection, found by walking back
/// to the nearest best-chain ancestor and forward again along the best chain.
fn best_chain_block_at_height<C: DiagnosticChainStore>(chain: &C, lost: &Header) -> Option<Header> {
    let mut back = chain.load_header(&lost.parent()?)?;
    while !chain.is_on_best_chain(back.point().into()) {
        back = chain.load_header(&back.parent()?)?;
    }

    let mut point = back.point();
    while point.block_height() < lost.block_height() {
        point = chain.next_best_chain(&point)?;
    }

    if point.block_height() == lost.block_height() { chain.load_header(&point.hash()) } else { None }
}

#[cfg(test)]
mod tests {
    use amaru_kernel::{RawBlock, make_header};
    use amaru_ouroboros::{InMemoryChainStore, WriteChainStore};

    use super::*;

    const OUR_ISSUER: [u8; 32] = [1; 32];
    const RIVAL_ISSUER: [u8; 32] = [2; 32];

    fn header(height: u64, slot: u64, parent: Option<&Header>, issuer: [u8; 32]) -> Header {
        let mut header = make_header(height, slot, parent.map(IsHeader::hash));
        header.body_mut().issuer_verification_key = issuer.into();
        header
    }

    fn other_entry(header: &Header, on_best_chain: bool) -> OtherBlockEntry {
        OtherBlockEntry {
            hash: header.hash(),
            slot: header.slot(),
            height: header.block_height(),
            pool_id: header.pool_id(),
            parent: header.parent(),
            vrf_output: hex::encode(header.vrf_output()),
            on_best_chain,
        }
    }

    #[test]
    fn classify_reports_every_outcome() {
        let stray = header(1, 2, None, RIVAL_ISSUER);
        let root = header(1, 10, None, RIVAL_ISSUER);
        let fork_root = header(1, 12, None, RIVAL_ISSUER);
        let won = header(2, 20, Some(&root), OUR_ISSUER);
        let slot_rival = header(2, 20, Some(&fork_root), RIVAL_ISSUER);
        let lost = header(3, 25, Some(&won), OUR_ISSUER);
        let height_rival = header(3, 30, Some(&won), RIVAL_ISSUER);
        let tip = header(4, 40, Some(&height_rival), RIVAL_ISSUER);

        let chain = InMemoryChainStore::new();
        for h in [&stray, &root, &fork_root, &won, &slot_rival, &lost, &height_rival, &tip] {
            chain.store_header(h).unwrap();
        }
        for h in [&root, &won, &height_rival, &tip] {
            chain.roll_forward_chain(&h.point()).unwrap();
        }
        chain.set_block_valid(&won.hash(), true).unwrap();
        chain.store_block(&won.hash(), &RawBlock::from(&[0u8][..])).unwrap();

        let pool_id = won.pool_id();
        let led_slots: Vec<Slot> = [5u64, 20, 25, 35, 50].into_iter().map(Slot::from).collect();

        let classified =
            classify(&chain, pool_id, &led_slots, Slot::from(0), Slot::from(1000), |_| Ok(String::new())).unwrap();

        assert_eq!(classified.coverage_from_slot, Some(Slot::from(10)));
        assert_eq!(
            classified.slots,
            vec![
                SlotEntry {
                    slot: Slot::from(5),
                    relative_slot: 5,
                    time: String::new(),
                    outcome: Outcome::Unknown,
                    block: None,
                    competing: vec![],
                    best_chain_at_height: None,
                },
                SlotEntry {
                    slot: Slot::from(20),
                    relative_slot: 20,
                    time: String::new(),
                    outcome: Outcome::Forged,
                    block: Some(BlockEntry {
                        hash: won.hash(),
                        height: BlockHeight::from(2),
                        parent: Some(root.hash()),
                        vrf_output: String::new(),
                        on_best_chain: true,
                        has_block: true,
                        depth: Some(2),
                        valid: Some(true),
                    }),
                    competing: vec![other_entry(&slot_rival, false)],
                    best_chain_at_height: None,
                },
                SlotEntry {
                    slot: Slot::from(25),
                    relative_slot: 25,
                    time: String::new(),
                    outcome: Outcome::Forged,
                    block: Some(BlockEntry {
                        hash: lost.hash(),
                        height: BlockHeight::from(3),
                        parent: Some(won.hash()),
                        vrf_output: String::new(),
                        on_best_chain: false,
                        has_block: false,
                        depth: None,
                        valid: None,
                    }),
                    competing: vec![],
                    best_chain_at_height: Some(other_entry(&height_rival, true)),
                },
                SlotEntry {
                    slot: Slot::from(35),
                    relative_slot: 35,
                    time: String::new(),
                    outcome: Outcome::Absent,
                    block: None,
                    competing: vec![],
                    best_chain_at_height: None,
                },
                SlotEntry {
                    slot: Slot::from(50),
                    relative_slot: 50,
                    time: String::new(),
                    outcome: Outcome::Unknown,
                    block: None,
                    competing: vec![],
                    best_chain_at_height: None,
                },
            ]
        );
    }
}
