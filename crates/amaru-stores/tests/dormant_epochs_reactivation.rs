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

//! A proposal ends a dormant period at once. Blocks saved later in the same epoch still get the
//! caller's dormant counter (it only catches up at the epoch boundary), so the store must not
//! subtract it again from the expiry of a DRep that votes, nor extend all DReps a second time.

use amaru_kernel::{
    Ballot, BallotId, BlockHeight, CertificatePointer, Credential, DRepRegistration, Epoch, Hash,
    PREPROD_DEFAULT_PROTOCOL_PARAMETERS, PREPROD_ERA_HISTORY, Point, ProposalId, Slot, TransactionPointer, Vote, Voter,
};
use amaru_ledger::{
    epoch_transition::GovernanceActivity,
    state::volatile::Resettable,
    store::{Columns, ReadStore, Store, TransactionalContext, columns::proposals},
};
use amaru_stores::rocksdb::{RocksDB, RocksDbConfig};
use proptest::{
    strategy::{Strategy, ValueTree},
    test_runner::TestRunner,
};

const DORMANT_EPOCHS: u32 = 19;

fn point(slot: u64) -> Point {
    Point::Specific(Slot::from(slot), Hash::from([slot as u8; 32]), BlockHeight::from(slot))
}

#[test]
fn votes_after_a_reactivating_proposal_ignore_the_stale_dormant_counter() {
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let cfg = RocksDbConfig::new(tmp_dir.path().into());

    let first = 50_000_000u64;
    let epoch = PREPROD_ERA_HISTORY.slot_to_epoch(Slot::from(first), Slot::from(first)).expect("epoch");
    let drep_expiry = u64::from(PREPROD_DEFAULT_PROTOCOL_PARAMETERS.drep_expiry);
    let stale = Some(GovernanceActivity { consecutive_dormant_epochs: DORMANT_EPOCHS });

    let voter_hash = Hash::from([1u8; 28]);
    let voter = Credential::KeyHash(voter_hash);
    let silent = Credential::KeyHash(Hash::from([2u8; 28]));
    let registration = |valid_until| {
        (
            Resettable::Unchanged,
            Some(DRepRegistration {
                deposit: 500_000_000,
                registered_at: CertificatePointer {
                    transaction: TransactionPointer { slot: Slot::from(0), transaction_index: 0 },
                    certificate_index: 0,
                },
                valid_until,
            }),
        )
    };

    // Import two DReps during a dormant period, with enough snapshots to reopen as a live node.
    {
        let store = RocksDB::empty(&cfg).expect("open empty store");
        let context = store.create_transaction();
        context
            .save(
                &PREPROD_ERA_HISTORY,
                &PREPROD_DEFAULT_PROTOCOL_PARAMETERS,
                stale,
                &point(first),
                None,
                Columns {
                    utxo: std::iter::empty(),
                    pools: std::iter::empty(),
                    accounts: std::iter::empty(),
                    dreps: [(voter, registration(epoch)), (silent, registration(epoch))].into_iter(),
                    cc_members: std::iter::empty(),
                    proposals: std::iter::empty(),
                    votes: std::iter::empty(),
                },
                Columns::empty(),
                std::iter::empty(),
            )
            .expect("import");
        context.commit().expect("commit");
        store.next_snapshot(epoch - 1).expect("snapshot");
        store.next_snapshot(epoch).expect("snapshot");
    }

    let store = RocksDB::new(&cfg).expect("reopen store");
    let valid_until = |store: &RocksDB, drep: &Credential| -> Epoch {
        store.iter_dreps().expect("iter dreps").find(|(k, _)| k == drep).map(|(_, row)| row.valid_until).expect("drep")
    };
    let proposal_id = ProposalId { transaction_id: Hash::from([7u8; 32]), proposal_index: 0 };
    let proposal_row =
        proposals::tests::any_row(1).new_tree(&mut TestRunner::deterministic()).expect("proposal").current();

    let save = |slot: u64, proposals: Vec<(ProposalId, proposals::Row)>, votes: Vec<(BallotId, Ballot)>| {
        let context = store.create_transaction();
        context
            .save(
                &PREPROD_ERA_HISTORY,
                &PREPROD_DEFAULT_PROTOCOL_PARAMETERS,
                stale,
                &point(slot),
                None,
                Columns {
                    utxo: std::iter::empty(),
                    pools: std::iter::empty(),
                    accounts: std::iter::empty(),
                    dreps: std::iter::empty(),
                    cc_members: std::iter::empty(),
                    proposals: proposals.into_iter(),
                    votes: votes.into_iter(),
                },
                Columns::empty(),
                std::iter::empty(),
            )
            .expect("save");
        context.commit().expect("commit");
    };

    // A proposal ends the dormant period: every active DRep is extended once.
    save(first + 1, vec![(proposal_id, proposal_row.clone())], Vec::new());
    assert_eq!(valid_until(&store, &silent), epoch + DORMANT_EPOCHS as u64);
    assert_eq!(store.governance_activity().expect("activity").consecutive_dormant_epochs, 0);

    // A later vote in the same epoch: a full activity period from now, not minus the stale counter.
    let ballot = (BallotId { proposal: proposal_id, voter: Voter::DRepKey(voter_hash) }, Ballot::new(Vote::Yes, None));
    save(first + 2, Vec::new(), vec![ballot]);
    assert_eq!(valid_until(&store, &voter), epoch + drep_expiry);

    // Another proposal in the same epoch does not extend the DReps again.
    let second = ProposalId { transaction_id: Hash::from([8u8; 32]), proposal_index: 0 };
    save(first + 3, vec![(second, proposal_row)], Vec::new());
    assert_eq!(valid_until(&store, &silent), epoch + DORMANT_EPOCHS as u64);
}
