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

use std::{collections::BTreeMap, sync::Arc, time::SystemTime};

use amaru_kernel::{HasEra, HasTransactionId, MempoolTransactionId, Point, TransactionId};
use amaru_ouroboros_traits::{
    Mempool, MempoolEntry, MempoolRead, MempoolSeqNo, TxInsertResult, TxOrigin, TxRejectReason,
};
use parking_lot::RwLockReadGuard;
use tokio::sync::broadcast;

use super::MempoolConfig;

/// Shared event history. Slow subscribers receive an explicit lag error.
const MAX_MEMPOOL_QUEUED_EVENTS: usize = 64;

/// Owned membership, order, and counters captured under the pool's lock.
///
/// This capture does not wait for ledger revalidation or establish validity against
/// a particular ledger point. Entries awaiting revalidation remain stored until removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MempoolSnapshot<Tx, State = ()> {
    pub entries: Vec<Arc<MempoolEntry<Tx, State>>>,
    pub transaction_count: u64,
    pub total_size_bytes: u64,
    pub capacity_bytes: u64,
}

/// One complete committed membership change. Removals are atomic batches.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MempoolEvent<Tx, State = ()> {
    Inserted(Arc<MempoolEntry<Tx, State>>),
    /// Committed removal, including transactions that failed automatic revalidation.
    /// Removal alone does not establish chain inclusion or confirmation.
    Removed(Vec<TransactionId>),
}

/// A temporary in-memory mempool implementation to support the transaction submission protocol.
///
/// It stores transactions in memory, indexed by their TransactionId and by a sequence number assigned
/// at insertion time.
///
#[derive(Clone)]
pub struct InMemoryMempool<Tx, State = ()> {
    config: MempoolConfig,
    inner: Arc<parking_lot::RwLock<InMemoryMempoolInner<Tx, State>>>,
}

impl<Tx: 'static> Default for InMemoryMempool<Tx, ()> {
    fn default() -> Self {
        Self::new(MempoolConfig::default())
    }
}

impl<Tx, State> InMemoryMempool<Tx, State> {
    /// Create an empty mempool with the supplied capacity configuration.
    pub fn new(config: MempoolConfig) -> Self {
        InMemoryMempool { config, inner: Arc::new(parking_lot::RwLock::new(InMemoryMempoolInner::default())) }
    }
}

#[derive(Debug)]
struct InMemoryMempoolInner<Tx, State> {
    next_seq: u64,
    current_bytes: u64,
    tip: Point,
    entries_by_id: BTreeMap<TransactionId, MempoolSeqNo>,
    entries_by_seq: BTreeMap<MempoolSeqNo, Arc<MempoolEntry<Tx, State>>>,
    changes: broadcast::Sender<Arc<MempoolEvent<Tx, State>>>,
}

impl<Tx, State> Default for InMemoryMempoolInner<Tx, State> {
    fn default() -> Self {
        InMemoryMempoolInner {
            next_seq: 1,
            current_bytes: 0,
            tip: Point::Origin,
            entries_by_id: Default::default(),
            entries_by_seq: Default::default(),
            changes: broadcast::channel(MAX_MEMPOOL_QUEUED_EVENTS).0,
        }
    }
}

impl<Tx: HasTransactionId + HasEra + AsRef<[u8]>, State> InMemoryMempoolInner<Tx, State> {
    /// Inserts a new transaction into the mempool.
    /// The transaction id is a hash of the transaction body.
    fn insert(
        &mut self,
        config: &MempoolConfig,
        tx: Tx,
        state: State,
        tx_origin: TxOrigin,
    ) -> Result<(TransactionId, MempoolSeqNo), TxRejectReason> {
        let tx_size = tx.as_ref().len() as u32;
        let tx_id = tx.tx_id();

        if self.entries_by_id.contains_key(&tx_id) {
            return Err(TxRejectReason::Duplicate);
        }

        if self.current_bytes.saturating_add(tx_size as u64) > config.max_bytes {
            return Err(TxRejectReason::MempoolFull);
        }

        let seq_no = MempoolSeqNo(self.next_seq);
        self.next_seq += 1;

        let entry = Arc::new(MempoolEntry {
            seq_no,
            tx_id,
            tx,
            state,
            tx_size,
            origin: tx_origin,
            admitted_at: SystemTime::now(),
        });

        self.entries_by_id.insert(tx_id, seq_no);
        self.entries_by_seq.insert(seq_no, entry);
        self.current_bytes = self.current_bytes.saturating_add(tx_size as u64);
        if self.changes.receiver_count() > 0 {
            let _ = self.changes.send(Arc::new(MempoolEvent::Inserted(self.entries_by_seq[&seq_no].clone())));
        }
        Ok((tx_id, seq_no))
    }

    /// Return transaction ids from `from_seq` (inclusive), up to `limit` entries.
    ///
    /// The sequence-indexed map makes the result insertion-ordered. Removed transactions are
    /// skipped, while sequence numbers remain monotonic and are never reused.
    fn slice(&self, from_seq: MempoolSeqNo, limit: u16) -> Vec<(MempoolTransactionId, u32, MempoolSeqNo)> {
        self.entries_by_seq
            .range(from_seq..)
            .take(limit as usize)
            .map(|(seq, entry)| (entry.mempool_transaction_id(), entry.tx_size, *seq))
            .collect()
    }

    /// Remove transactions by id and release their accounted CBOR size.
    fn remove(&mut self, ids: &[TransactionId]) {
        let mut removed = Vec::new();
        for tx_id in ids {
            if let Some(seq_no) = self.entries_by_id.remove(tx_id)
                && let Some(entry) = self.entries_by_seq.remove(&seq_no)
            {
                self.current_bytes = self.current_bytes.saturating_sub(entry.tx_size as u64);
                removed.push(*tx_id);
            }
        }
        if !removed.is_empty() {
            let _ = self.changes.send(Arc::new(MempoolEvent::Removed(removed)));
        }
    }
}

struct InMemoryMempoolRead<'a, Tx, State> {
    inner: RwLockReadGuard<'a, InMemoryMempoolInner<Tx, State>>,
}

impl<Tx: Send + Sync + 'static, State: Send + Sync + 'static> MempoolRead<Tx, State>
    for InMemoryMempoolRead<'_, Tx, State>
{
    fn get(&self, ids: &[TransactionId]) -> Vec<(&Tx, &State)> {
        let mut entries: Vec<&Arc<MempoolEntry<Tx, State>>> = ids
            .iter()
            .filter_map(|tx_id| {
                self.inner.entries_by_id.get(tx_id).and_then(|seq_no| self.inner.entries_by_seq.get(seq_no))
            })
            .collect();
        entries.sort_by_key(|entry| entry.seq_no);
        entries.into_iter().map(|entry| (&entry.tx, &entry.state)).collect()
    }

    /// Iterate over shared entries in insertion order without cloning their contents.
    fn iter(&self) -> Box<dyn Iterator<Item = Arc<MempoolEntry<Tx, State>>> + '_> {
        Box::new(self.inner.entries_by_seq.values().cloned())
    }
}

impl<Tx, State> InMemoryMempool<Tx, State> {
    fn snapshot_inner(&self, inner: &InMemoryMempoolInner<Tx, State>) -> MempoolSnapshot<Tx, State> {
        MempoolSnapshot {
            entries: inner.entries_by_seq.values().cloned().collect(),
            transaction_count: inner.entries_by_id.len() as u64,
            total_size_bytes: inner.current_bytes,
            capacity_bytes: self.config.max_bytes,
        }
    }

    /// Capture membership, insertion order, and counters in one read.
    pub fn snapshot(&self) -> MempoolSnapshot<Tx, State> {
        self.snapshot_inner(&self.inner.read())
    }

    /// Atomically capture an initial snapshot and register for all later membership changes.
    pub fn subscribe(&self) -> (MempoolSnapshot<Tx, State>, broadcast::Receiver<Arc<MempoolEvent<Tx, State>>>) {
        let inner = self.inner.read();
        (self.snapshot_inner(&inner), inner.changes.subscribe())
    }
}

impl<Tx, State> Mempool<Tx, State> for InMemoryMempool<Tx, State>
where
    Tx: Send + Sync + 'static + HasTransactionId + HasEra + AsRef<[u8]>,
    State: Send + Sync + 'static,
{
    fn insert(&self, tx: Tx, state: State, tx_origin: TxOrigin) -> TxInsertResult {
        let tx_id = tx.tx_id();
        let mut inner = self.inner.write();
        let res = inner.insert(&self.config, tx, state, tx_origin);
        match res {
            Ok((tx_id, seq_no)) => TxInsertResult::accepted(tx_id, seq_no),
            Err(reason) => TxInsertResult::rejected(tx_id, reason),
        }
    }

    fn read(&self) -> Box<dyn MempoolRead<Tx, State> + '_> {
        Box::new(InMemoryMempoolRead { inner: self.inner.read() })
    }

    fn read_at(&self, tip: Point) -> Option<Box<dyn MempoolRead<Tx, State> + '_>> {
        let inner = self.inner.read();
        (inner.tip == tip).then(|| Box::new(InMemoryMempoolRead { inner }) as Box<dyn MempoolRead<Tx, State>>)
    }

    fn slice(&self, from_seq: MempoolSeqNo, limit: u16) -> Vec<(MempoolTransactionId, u32, MempoolSeqNo)> {
        self.inner.read().slice(from_seq, limit)
    }

    fn remove(&self, ids: &[TransactionId]) {
        self.inner.write().remove(ids)
    }

    fn last(&self) -> MempoolSeqNo {
        MempoolSeqNo(self.inner.read().next_seq - 1)
    }

    fn is_near_capacity(&self, additional_bytes: u64) -> bool {
        let current = self.inner.read().current_bytes;
        current.saturating_add(additional_bytes) > self.config.max_bytes
    }

    fn state(&self) -> amaru_ouroboros_traits::MempoolState {
        let inner = self.inner.read();
        amaru_ouroboros_traits::MempoolState {
            tx_count: inner.entries_by_id.len() as u64,
            size_bytes: inner.current_bytes,
        }
    }

    fn set_tip(&self, tip: Point) {
        self.inner.write().tip = tip;
    }
}

#[cfg(test)]
mod tests {
    use std::{ops::Deref, slice, str::FromStr};

    use amaru_kernel::{EraName, Hash, Hasher, Peer, Point, cbor, cbor as minicbor, size::TRANSACTION_BODY, to_cbor};
    use amaru_ouroboros_traits::TxRejectReason;

    use super::*;

    #[tokio::test]
    async fn insert_a_transaction() -> anyhow::Result<()> {
        let mempool = InMemoryMempool::<Tx, ()>::new(MempoolConfig::default());
        let tx = Tx::from_str("tx1").unwrap();
        let TxInsertResult::Accepted { tx_id, seq_no: seq_nb } =
            mempool.insert(tx.clone(), (), TxOrigin::Remote(Peer::for_test(3005)))
        else {
            panic!("transaction should be accepted")
        };

        let read = mempool.read();
        assert_eq!(read.get(slice::from_ref(&tx_id)), vec![(&tx, &())]);
        assert_eq!(
            mempool.slice(seq_nb, 100),
            vec![(MempoolTransactionId { era: EraName::Conway, id: tx_id }, 3, seq_nb)]
        );
        assert_eq!(mempool.last(), seq_nb);
        Ok(())
    }

    #[test]
    fn iterates_transactions_in_insertion_order_without_cloning() {
        let mempool = InMemoryMempool::<Tx, ()>::new(MempoolConfig::default());
        let first = Tx::from_str("first").unwrap();
        let second = Tx::from_str("second").unwrap();
        let first_id = first.tx_id();
        let second_id = second.tx_id();

        assert!(matches!(mempool.insert(first, (), TxOrigin::Local), TxInsertResult::Accepted { .. }));
        assert!(matches!(mempool.insert(second, (), TxOrigin::Local), TxInsertResult::Accepted { .. }));

        let ids = mempool.read().iter().map(|entry| entry.tx.tx_id()).collect::<Vec<_>>();
        assert_eq!(ids, vec![first_id, second_id]);
    }

    #[test]
    fn read_at_rejects_a_stale_tip_without_exposing_a_view() {
        let mempool = InMemoryMempool::<Tx, ()>::new(MempoolConfig::default());
        let tip = Point::Specific(1.into(), Hash::new([1u8; 32]), 1.into());
        let tx = Tx::from_str("tx").unwrap();
        mempool.insert(tx.clone(), (), TxOrigin::Local);
        mempool.set_tip(tip);

        assert!(mempool.read_at(Point::Origin).is_none());
        assert_eq!(
            mempool.read_at(tip).unwrap().iter().map(|entry| entry.tx.tx_id()).collect::<Vec<_>>(),
            vec![tx.tx_id()]
        );
    }

    #[test]
    fn rejects_when_bytes_capacity_exceeded() {
        let first = Tx::from_str("a").unwrap();
        let max_bytes = first.as_ref().len() as u64;
        let mempool = InMemoryMempool::<Tx, ()>::new(MempoolConfig::default().with_max_bytes(max_bytes));

        assert!(matches!(mempool.insert(first, (), TxOrigin::Local), TxInsertResult::Accepted { .. }));

        let TxInsertResult::Rejected { reason, .. } = mempool.insert(Tx::from_str("b").unwrap(), (), TxOrigin::Local)
        else {
            panic!("transaction should be rejected as full");
        };
        assert!(matches!(reason, TxRejectReason::MempoolFull), "unexpected reason: {reason:?}");
    }

    #[test]
    fn duplicate_on_full_mempool_reports_duplicate_not_full() {
        let first = Tx::from_str("a").unwrap();
        let max_bytes = first.as_ref().len() as u64;
        let mempool = InMemoryMempool::<Tx, ()>::new(MempoolConfig::default().with_max_bytes(max_bytes));

        assert!(matches!(mempool.insert(first.clone(), (), TxOrigin::Local), TxInsertResult::Accepted { .. }));

        let TxInsertResult::Rejected { reason, .. } = mempool.insert(first, (), TxOrigin::Local) else {
            panic!("transaction should be rejected");
        };
        assert!(matches!(reason, TxRejectReason::Duplicate), "unexpected reason: {reason:?}");
    }

    #[test]
    fn remove_frees_bytes_capacity() {
        let first = Tx::from_str("a").unwrap();
        let max_bytes = first.as_ref().len() as u64;
        let mempool = InMemoryMempool::<Tx, ()>::new(MempoolConfig::default().with_max_bytes(max_bytes));

        let TxInsertResult::Accepted { tx_id, .. } = mempool.insert(first, (), TxOrigin::Local) else {
            panic!("first insert should succeed");
        };

        mempool.remove(&[tx_id]);

        let second = Tx::from_str("b").unwrap();
        assert!(matches!(mempool.insert(second, (), TxOrigin::Local), TxInsertResult::Accepted { .. }));
    }

    // HELPERS
    #[derive(Debug, PartialEq, Eq, Clone, cbor::Encode, cbor::Decode)]
    struct Tx(#[n(0)] String);

    impl Deref for Tx {
        type Target = String;
        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    impl AsRef<[u8]> for Tx {
        fn as_ref(&self) -> &[u8] {
            self.0.as_bytes()
        }
    }

    impl FromStr for Tx {
        type Err = ();
        fn from_str(s: &str) -> Result<Self, Self::Err> {
            Ok(Tx(s.to_string()))
        }
    }

    impl HasEra for Tx {
        fn era(&self) -> EraName {
            EraName::Conway
        }
    }

    impl HasTransactionId for Tx {
        fn tx_id(&self) -> TransactionId {
            TransactionId::new(Hasher::<{ TRANSACTION_BODY * 8 }>::hash(&to_cbor(self)))
        }
    }
}
