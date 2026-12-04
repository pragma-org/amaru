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

//! Regression test for DRep expiry across a bootstrap taken during dormant governance.
//!
//! A node bootstrapped from a snapshot carries an imported `numDormantEpochs` counter. The
//! effective expiry surfaced by [`GovernanceSummary`] is `stored valid_until +
//! consecutive_dormant_epochs`, so the imported counter must survive the import.
//!
//! Bootstrap imports in two steps: an authoritative save (`save_point`) that carries the counter,
//! then a governance-less UTxO import (`import_utxo_from_tvar`). This test reproduces that exact
//! two-save sequence at the store -> `GovernanceSummary` boundary: the follow-up UTxO save must not
//! clobber the counter recorded by the first. A single-save test cannot expose that; only the
//! second save does.

use amaru_kernel::{
    BlockHeight, CertificatePointer, Credential, DRep, DRepRegistration, Hash, PREPROD_DEFAULT_PROTOCOL_PARAMETERS,
    PREPROD_ERA_HISTORY, Point, Slot, TransactionPointer,
};
use amaru_ledger::{
    epoch_transition::GovernanceActivity,
    state::volatile::Resettable,
    store::{Columns, EpochTransitionProgress, ReadStore, Store, TransactionalContext, columns::dreps},
    summary::governance::GovernanceSummary,
};
use amaru_stores::rocksdb::{RocksDB, RocksDBHistoricalStores, RocksDbConfig};

const DORMANT_EPOCHS: u32 = 19;

#[test]
fn bootstrap_preserves_dormant_epochs_across_utxo_import() {
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let cfg = RocksDbConfig::new(tmp_dir.path().into());

    // A snapshot always sits at the last slot of an epoch; pick any preprod slot.
    let slot = Slot::from(50_000_000u64);
    let point = Point::Specific(slot, Hash::from([0u8; 32]), BlockHeight::from(1u64));
    let epoch = PREPROD_ERA_HISTORY.slot_to_epoch(slot, slot).expect("slot_to_epoch");

    let drep_hash = Hash::from([1u8; 28]);
    let drep_key = Credential::KeyHash(drep_hash);
    let registered_at = CertificatePointer {
        transaction: TransactionPointer { slot: Slot::from(0), transaction_index: 0 },
        certificate_index: 0,
    };

    let raw_valid_until = {
        // `RocksDB::empty` is the bootstrap/import mode.
        let store = RocksDB::empty(&cfg).expect("open empty store");

        // 1. Authoritative import, as `save_point` performs it: a DRep together with the imported
        //    dormant-epoch counter.
        {
            let context = store.create_transaction();
            context
                .save(
                    &PREPROD_ERA_HISTORY,
                    &PREPROD_DEFAULT_PROTOCOL_PARAMETERS,
                    Default::default(),
                    None,
                    &point,
                    None,
                    Columns {
                        utxo: std::iter::empty(),
                        pools: std::iter::empty(),
                        accounts: std::iter::empty(),
                        dreps: std::iter::once((
                            drep_key,
                            dreps::Value::Create {
                                registration: DRepRegistration {
                                    deposit: 500_000_000,
                                    registered_at,
                                    valid_until: epoch,
                                },
                                anchor: Resettable::Unchanged,
                            },
                        )),
                        cc_members: std::iter::empty(),
                        proposals: std::iter::empty(),
                        votes: std::iter::empty(),
                    },
                    Columns::empty(),
                    std::iter::empty(),
                )
                .expect("import save");
            context
                .set_governance_activity(GovernanceActivity { consecutive_dormant_epochs: DORMANT_EPOCHS })
                .expect("set GovernanceActivity");
            context.commit().expect("commit");
        }

        // 2. Follow-up UTxO import, as `import_utxo_from_tvar` performs it: it carries no governance
        //    state and passes a placeholder `GovernanceActivity::default()`, which must not clobber
        //    the counter recorded above.
        {
            let context = store.create_transaction();
            context
                .save(
                    &PREPROD_ERA_HISTORY,
                    &PREPROD_DEFAULT_PROTOCOL_PARAMETERS,
                    Default::default(),
                    None,
                    &point,
                    None,
                    Columns::empty(),
                    Columns::empty(),
                    std::iter::empty(),
                )
                .expect("utxo import save");
            context.commit().expect("commit");
        }

        // The raw expiry actually persisted for the DRep (before the summary re-applies dormancy).
        let raw_valid_until = store
            .iter_dreps()
            .expect("iter dreps")
            .find(|(k, _)| k == &drep_key)
            .map(|(_, row)| row.valid_until)
            .expect("drep persisted");

        store.next_snapshot(epoch).expect("snapshot");
        store
            .with_transaction(|batch| batch.try_epoch_transition(None, Some(EpochTransitionProgress::SnapshotTaken)))
            .expect("epoch transition");

        raw_valid_until
    };

    // Re-open the epoch snapshot and compute the governance summary the conformance test uses.
    let snapshot = RocksDBHistoricalStores::for_epoch_with(&cfg, epoch).expect("open snapshot");
    let summary = GovernanceSummary::new(&snapshot, &PREPROD_ERA_HISTORY).expect("governance summary");

    let reported = summary.dreps.get(&DRep::Key(drep_hash)).expect("drep present in summary").valid_until;

    assert_eq!(
        reported,
        Some(raw_valid_until + DORMANT_EPOCHS as u64),
        "the imported dormant-epoch counter must survive the follow-up UTxO import and be re-applied \
         to DRep expiry (raw valid_until={raw_valid_until:?}, dormant_epochs={DORMANT_EPOCHS})",
    );
}

/// Dormant epochs pause the activity clock for DReps that are still active, but they must not revive
/// a DRep that stays expired even after the extension. `GovernanceSummary` therefore extends a DRep's
/// expiry by `consecutive_dormant_epochs` only when the result remains at/after the current epoch,
/// matching the store's bake-in guard. Without that guard, an already-expired DRep is reported with
/// an inflated expiry and diverges from the Haskell node.
#[test]
fn dormant_epochs_do_not_revive_expired_dreps() {
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let cfg = RocksDbConfig::new(tmp_dir.path().into());

    let slot = Slot::from(50_000_000u64);
    let point = Point::Specific(slot, Hash::from([0u8; 32]), BlockHeight::from(1u64));
    let epoch = PREPROD_ERA_HISTORY.slot_to_epoch(slot, slot).expect("slot_to_epoch");

    let registered_at = CertificatePointer {
        transaction: TransactionPointer { slot: Slot::from(0), transaction_index: 0 },
        certificate_index: 0,
    };

    // Active: raw expiry at the current epoch, so raw + dormant stays at/after it.
    let active_hash = Hash::from([1u8; 28]);
    let active_raw = epoch;
    // Expired: raw expiry far enough in the past that even raw + dormant stays below the current epoch.
    let expired_hash = Hash::from([2u8; 28]);
    let expired_raw = epoch - (DORMANT_EPOCHS as u64 + 5);

    {
        let store = RocksDB::empty(&cfg).expect("open empty store");
        {
            let context = store.create_transaction();
            let governance_activity = GovernanceActivity { consecutive_dormant_epochs: DORMANT_EPOCHS };
            context
                .save(
                    &PREPROD_ERA_HISTORY,
                    &PREPROD_DEFAULT_PROTOCOL_PARAMETERS,
                    governance_activity,
                    None,
                    &point,
                    None,
                    Columns {
                        utxo: std::iter::empty(),
                        pools: std::iter::empty(),
                        accounts: std::iter::empty(),
                        dreps: [
                            (
                                Credential::KeyHash(active_hash),
                                dreps::Value::Create {
                                    anchor: Resettable::Unchanged,
                                    registration: DRepRegistration {
                                        deposit: 500_000_000,
                                        registered_at,
                                        valid_until: active_raw,
                                    },
                                },
                            ),
                            (
                                Credential::KeyHash(expired_hash),
                                dreps::Value::Create {
                                    anchor: Resettable::Unchanged,
                                    registration: DRepRegistration {
                                        deposit: 500_000_000,
                                        registered_at,
                                        valid_until: expired_raw,
                                    },
                                },
                            ),
                        ]
                        .into_iter(),
                        cc_members: std::iter::empty(),
                        proposals: std::iter::empty(),
                        votes: std::iter::empty(),
                    },
                    Columns::empty(),
                    std::iter::empty(),
                )
                .expect("import save");
            context.set_governance_activity(governance_activity).expect("set GovernanceActivity");
            context.commit().expect("commit");
        }
        store.next_snapshot(epoch).expect("snapshot");
        store
            .with_transaction(|batch| batch.try_epoch_transition(None, Some(EpochTransitionProgress::SnapshotTaken)))
            .expect("epoch transition");
    }

    let snapshot = RocksDBHistoricalStores::for_epoch_with(&cfg, epoch).expect("open snapshot");
    let summary = GovernanceSummary::new(&snapshot, &PREPROD_ERA_HISTORY).expect("governance summary");

    // The active DRep is extended by the dormant epochs.
    assert_eq!(
        summary.dreps.get(&DRep::Key(active_hash)).expect("active drep in summary").valid_until,
        Some(active_raw + DORMANT_EPOCHS as u64),
        "an active DRep's expiry must be extended by the dormant epochs",
    );

    // The expired DRep is NOT revived: it keeps its raw expiry.
    assert_eq!(
        summary.dreps.get(&DRep::Key(expired_hash)).expect("expired drep in summary").valid_until,
        Some(expired_raw),
        "dormant epochs must not revive a DRep that stays expired even after the extension",
    );
}
