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

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use amaru_kernel::{
    HasTransactionId, Transaction, VerificationKeyWitness, WitnessSet, WitnessVec,
    cbor::{WithOriginalBytes, WithSize},
    to_cbor,
};
use amaru_ledger::state::volatile::VolatileFragment;
use amaru_mempool::InMemoryMempool;
use amaru_metrics::mempool::{MempoolMetricEvent, MempoolMetrics, TxInsertionOrigin, TxInsertionResult};
use amaru_observability::tracing::Level;
use amaru_ouroboros::{
    MempoolMsg, MempoolSeqNo, MempoolState, TransactionValidationError, TxInsertResult, TxOrigin, TxRejectReason,
};
use amaru_ouroboros_traits::{Mempool, in_memory_chain_store::InMemoryChainStore};
use amaru_pure_stage::StageRef;

use crate::stages::{
    mempool::{
        MempoolStageState,
        stage::{InvalidTxsCache, tx_digest},
        test_setup::{
            TestPrep, create_transaction, setup, te_insert, te_iter, te_mempool_state, te_record_metrics, te_send,
            te_validate_tx, te_volatile_tip,
        },
    },
    test_utils::{assert_trace_no_clock, te_input, te_state},
};

#[test]
fn insert_batch_returns_one_result_per_transaction() {
    let batch_example = make_insert_batch_example();
    let expected_msg = batch_example.msg.clone();
    let (running, _guards, mut logs) = setup(&batch_example);

    let MempoolMsg::InsertBatch { txs, .. } = batch_example.msg else { unreachable!() };
    // After tx[0] is accepted the mempool holds exactly one transaction; tx[1] is rejected by the
    // validator and tx[2] is a duplicate of tx[0], so neither changes the state.
    let state = MempoolState { size_bytes: to_cbor(&txs[0]).len() as u64, tx_count: 1 };
    assert_trace_no_clock(
        &running,
        &[
            te_state("mempool-1", &MempoolStageState::default()),
            te_input("mempool-1", &expected_msg),
            te_iter("mempool-1"),
            te_volatile_tip("mempool-1"),
            te_validate_tx("mempool-1", &txs[0], &[]),
            te_insert("mempool-1", &txs[0], VolatileFragment::default(), TxOrigin::Local),
            te_mempool_state("mempool-1"),
            te_record_metrics("mempool-1", insertion_metric(state, TxInsertionResult::Accepted)),
            te_iter("mempool-1"),
            te_volatile_tip("mempool-1"),
            te_validate_tx("mempool-1", &txs[1], &[VolatileFragment::default()]),
            te_mempool_state("mempool-1"),
            te_record_metrics("mempool-1", insertion_metric(state, TxInsertionResult::RejectedInvalid)),
            te_iter("mempool-1"),
            te_mempool_state("mempool-1"),
            te_record_metrics("mempool-1", insertion_metric(state, TxInsertionResult::RejectedDuplicate)),
            te_send("mempool-1", "caller", expected_results(&txs)),
            te_state(
                "mempool-1",
                &MempoolStageState::with_invalid_txs_cache(InvalidTxsCache::of([(
                    tx_digest(&txs[1]),
                    expected_results(&txs).remove(1),
                )])),
            ),
        ],
    );

    logs.assert_and_remove(Level::INFO, &["transaction.accepted"])
        .assert_and_remove(Level::INFO, &["transaction.rejected", "invalid", "transaction rejected for testing"])
        .assert_and_remove(Level::INFO, &["transaction.rejected", "duplicate"])
        .assert_and_remove(Level::DEBUG, &["state.update", "tx_count=1", "size_bytes=51"])
        .assert_and_remove(Level::DEBUG, &["transaction.received", r#"origin="local""#])
        .assert_and_remove(Level::DEBUG, &["transaction.received", r#"origin="local""#])
        .assert_and_remove(Level::DEBUG, &["transaction.received", r#"origin="local""#])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn accepted_transaction_state_is_passed_to_the_next_validation() {
    let caller = StageRef::named_for_tests("caller");
    let first = create_transaction(0);
    let second = create_transaction(1);
    let mempool =
        Arc::new(InMemoryMempool::<WithOriginalBytes<Transaction>, VolatileFragment>::new(Default::default()));
    let prep = TestPrep {
        msg: MempoolMsg::InsertBatch { txs: vec![first.clone(), second.clone()], origin: TxOrigin::Local, caller },
        rt: crate::stages::test_utils::test_runtime(),
        mempool: mempool.clone(),
        validator: Arc::new(|_: Transaction, fragments: Arc<Vec<VolatileFragment>>| {
            if fragments.is_empty() {
                Ok(VolatileFragment { fees: 1, ..Default::default() })
            } else if fragments.len() == 1 && fragments[0].fees == 1 {
                Ok(VolatileFragment::default())
            } else {
                Err(anyhow::anyhow!("previous transaction state was not preserved").into())
            }
        }),
        chain_store: Arc::new(InMemoryChainStore::default()),
    };

    let (_running, _guards, _logs) = setup(&prep);

    assert_eq!(
        mempool.read().iter().map(|entry| entry.tx.tx_id()).collect::<Vec<_>>(),
        vec![first.tx_id(), second.tx_id()]
    );
}

#[test]
fn new_tip_invalidates_transactions_against_current_ledger_state() {
    let tx_0 = create_transaction(0);
    let tx_1 = create_transaction(1);
    let tx_2 = create_transaction(2);
    let mempool =
        Arc::new(InMemoryMempool::<WithOriginalBytes<Transaction>, VolatileFragment>::new(Default::default()));
    mempool.insert(tx_0.clone(), VolatileFragment::default(), TxOrigin::Local);
    mempool.insert(tx_1.clone(), VolatileFragment::default(), TxOrigin::Local);
    mempool.insert(tx_2.clone(), VolatileFragment::default(), TxOrigin::Local);
    let prep = TestPrep {
        msg: MempoolMsg::NewTip(amaru_kernel::Point::Origin),
        rt: crate::stages::test_utils::test_runtime(),
        mempool: mempool.clone(),
        validator: Arc::new(reject_tx_1),
        chain_store: Arc::new(InMemoryChainStore::default()),
    };

    let (_running, _guards, mut logs) = setup(&prep);

    assert_eq!(
        mempool.read().iter().map(|entry| entry.tx.tx_id()).collect::<Vec<_>>(),
        vec![tx_0.tx_id(), tx_2.tx_id()]
    );
    logs.assert_and_remove(Level::INFO, &["transaction.evicted", "evicted_after_new_tip"]);
    logs.assert_and_remove(Level::DEBUG, &["transaction.revalidation_detail", "total_before=3", "evicted_count=1"]);
    logs.assert_and_remove(Level::DEBUG, &["state.update", "tx_count=2", "size_bytes=102"]);
    logs.assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn the_oldest_result_is_dropped_when_too_many_invalid_transactions_are_cached() {
    let result = |index: u16| {
        let tx = create_transaction(index);
        (
            tx_digest(&tx),
            TxInsertResult::rejected(tx.tx_id(), TxRejectReason::Invalid(anyhow::anyhow!("invalid").into())),
        )
    };
    let mut rejected = InvalidTxsCache::default();

    for index in 0..=InvalidTxsCache::CAPACITY as u16 {
        let (digest, result) = result(index);
        rejected.remember(digest, &result);
    }

    assert_eq!(rejected.get(&tx_digest(&create_transaction(0))), None);
    assert!(rejected.get(&tx_digest(&create_transaction(1))).is_some());
    assert!(rejected.get(&tx_digest(&create_transaction(InvalidTxsCache::CAPACITY as u16))).is_some());
}

#[test]
fn an_invalid_transaction_is_validated_only_once_per_tip() {
    let caller = StageRef::named_for_tests("caller");
    let tx_1 = create_transaction(1);
    let validations = Arc::new(AtomicUsize::new(0));
    let counter = validations.clone();
    let prep = TestPrep {
        msg: MempoolMsg::InsertBatch { txs: vec![tx_1.clone(), tx_1.clone()], origin: TxOrigin::Local, caller },
        rt: crate::stages::test_utils::test_runtime(),
        mempool: Arc::new(InMemoryMempool::<WithOriginalBytes<Transaction>, VolatileFragment>::new(Default::default())),
        validator: Arc::new(move |tx: Transaction, _fragments: Arc<Vec<VolatileFragment>>| {
            counter.fetch_add(1, Ordering::SeqCst);
            reject_tx_1(tx, Arc::new(Vec::new()))
        }),
        chain_store: Arc::new(InMemoryChainStore::default()),
    };

    let (_running, _guards, _logs) = setup(&prep);

    assert_eq!(validations.load(Ordering::SeqCst), 1);
}

#[test]
fn an_invalid_transaction_does_not_reject_the_same_body_with_other_witnesses() {
    let caller = StageRef::named_for_tests("caller");
    let invalid_witness = create_transaction_with_signature(2, 0xAA);
    let valid_witness = create_transaction_with_signature(2, 0xBB);
    assert_eq!(invalid_witness.tx_id(), valid_witness.tx_id());

    let mempool =
        Arc::new(InMemoryMempool::<WithOriginalBytes<Transaction>, VolatileFragment>::new(Default::default()));
    let prep = TestPrep {
        msg: MempoolMsg::InsertBatch {
            txs: vec![invalid_witness.clone(), valid_witness.clone()],
            origin: TxOrigin::Local,
            caller,
        },
        rt: crate::stages::test_utils::test_runtime(),
        mempool: mempool.clone(),
        validator: Arc::new(|tx: Transaction, _fragments: Arc<Vec<VolatileFragment>>| {
            let signature = tx
                .witnesses()
                .into_inner()
                .verification_key_witness
                .as_ref()
                .and_then(|witnesses| witnesses.first())
                .map(|witness| witness.signature);
            if signature == Some([0xAA; 64].into()) {
                Err(anyhow::anyhow!("invalid witness").into())
            } else {
                Ok(VolatileFragment::default())
            }
        }),
        chain_store: Arc::new(InMemoryChainStore::default()),
    };

    let (_running, _guards, _logs) = setup(&prep);

    assert_eq!(
        mempool.read().get(&[valid_witness.tx_id()]).into_iter().map(|(tx, _)| tx).collect::<Vec<_>>(),
        vec![&valid_witness]
    );
}

#[test]
fn new_tip_reports_transactions_included_in_the_adopted_block() {
    use amaru_kernel::{IsHeader, cardano::network_block::EncodedTestBlock, make_header};
    use amaru_ouroboros_traits::{WriteChainStore, in_memory_chain_store::InMemoryChainStore};

    let encoded = EncodedTestBlock::from_seed(&make_header(1, 1, None), &amaru_kernel::EraHistory::default());
    let (_, mut block): (u16, amaru_kernel::Block) = amaru_kernel::from_cbor_no_leftovers(&encoded.raw).unwrap();

    // The mempool holds the transaction carried by the adopted block (identified by its body
    // alone) and an unrelated one, both invalidated by the new tip.
    let included_tx = create_transaction(7);
    block.set_transactions(vec![(*included_tx).clone()]);
    // Round-trip to compute the body size and hash, and announce them in the header, so that the
    // header commits to the body of the block.
    let mut block: amaru_kernel::Block = amaru_kernel::from_cbor_no_leftovers(&to_cbor(&block)).unwrap();
    let (body_size, body_hash) = (block.body_len() as u32, block.body_hash());
    block.header_mut().body_mut().set_block_body_size(body_size);
    block.header_mut().body_mut().set_block_body_hash(body_hash);
    let block: amaru_kernel::Block = amaru_kernel::from_cbor_no_leftovers(&to_cbor(&block)).unwrap();
    let header = block.header().clone();
    let raw = amaru_kernel::RawBlock::from(
        to_cbor(&amaru_kernel::cardano::network_block::NetworkBlock::from_block(&block)).as_slice(),
    );
    let evicted_tx = create_transaction(0);
    let mempool =
        Arc::new(InMemoryMempool::<WithOriginalBytes<Transaction>, VolatileFragment>::new(Default::default()));
    mempool.insert(included_tx.clone(), VolatileFragment::default(), TxOrigin::Local);
    mempool.insert(evicted_tx.clone(), VolatileFragment::default(), TxOrigin::Local);

    let chain_store = Arc::new(InMemoryChainStore::default());
    chain_store.store_block(&header.hash(), &raw).unwrap();

    let tip = amaru_kernel::Point::Specific(1.into(), header.hash(), 1.into());
    let prep = TestPrep {
        msg: MempoolMsg::NewTip(tip),
        rt: crate::stages::test_utils::test_runtime(),
        mempool: mempool.clone(),
        validator: Arc::new(|_: Transaction, _fragments: Arc<Vec<VolatileFragment>>| {
            Err(anyhow::anyhow!("invalid after tip").into())
        }),
        chain_store,
    };

    let (_running, _guards, mut logs) = setup(&prep);

    assert!(mempool.read_at(tip).is_some());
    assert!(mempool.read().iter().next().is_none());
    logs.assert_and_remove(Level::INFO, &["transaction.evicted", "included_in_adopted_block"])
        .assert_and_remove(Level::INFO, &["transaction.evicted", "evicted_after_new_tip"])
        .assert_no_remaining_at([Level::INFO, Level::WARN, Level::ERROR]);
}

pub fn make_insert_batch_example() -> TestPrep {
    let caller = StageRef::named_for_tests("caller");
    let tx_0 = create_transaction(0);
    let tx_1 = create_transaction(1);
    let txs = vec![tx_0.clone(), tx_1.clone(), tx_0.clone()];

    TestPrep {
        msg: MempoolMsg::InsertBatch { txs, origin: TxOrigin::Local, caller },
        rt: crate::stages::test_utils::test_runtime(),
        mempool: Arc::new(InMemoryMempool::<WithOriginalBytes<Transaction>, VolatileFragment>::new(Default::default())),
        validator: Arc::new(reject_tx_1),
        chain_store: Arc::new(InMemoryChainStore::default()),
    }
}

/// Return a transaction as invalid if its index is 1
/// Return a transaction with the same body as `create_transaction(input_index)`, and a witness that only
/// differs by its signature.
fn create_transaction_with_signature(input_index: u16, signature: u8) -> WithOriginalBytes<Transaction> {
    let witness = VerificationKeyWitness { verification_key: [0; 32].into(), signature: [signature; 64].into() };
    let witnesses = WithSize::new(
        WitnessSet { verification_key_witness: Some(WitnessVec::singleton(witness)), ..WitnessSet::default() },
        1,
    );
    (*create_transaction(input_index)).clone().set_witnesses(witnesses).into()
}

fn reject_tx_1(
    tx: Transaction,
    _fragments: Arc<Vec<VolatileFragment>>,
) -> Result<VolatileFragment, TransactionValidationError> {
    if tx.body().inputs.first().is_some_and(|input| input.index == 1) {
        Err(anyhow::anyhow!("transaction rejected for testing").into())
    } else {
        Ok(VolatileFragment::default())
    }
}

fn insertion_metric(state: MempoolState, result: TxInsertionResult) -> MempoolMetrics {
    MempoolMetrics {
        size_bytes: state.size_bytes,
        tx_count: state.tx_count,
        event: MempoolMetricEvent::TxInsertion { origin: TxInsertionOrigin::Local, result },
    }
}

fn expected_results(txs: &[WithOriginalBytes<Transaction>]) -> Vec<TxInsertResult> {
    vec![
        TxInsertResult::accepted(txs[0].tx_id(), MempoolSeqNo(1)),
        TxInsertResult::rejected(
            txs[1].tx_id(),
            TxRejectReason::Invalid(anyhow::anyhow!("transaction rejected for testing").into()),
        ),
        TxInsertResult::rejected(txs[2].tx_id(), TxRejectReason::Duplicate),
    ]
}
