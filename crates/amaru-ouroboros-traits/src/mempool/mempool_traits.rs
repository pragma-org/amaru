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

use std::{sync::Arc, time::SystemTime};

use amaru_kernel::{HasEra, MempoolTransaction, MempoolTransactionId, Point, TransactionId};

use crate::mempool::{MempoolSeqNo, MempoolState, TxInsertResult, TxOrigin};

/// A transaction stored in a mempool together with its admission metadata and validation state.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MempoolEntry<Tx, State = ()> {
    pub seq_no: MempoolSeqNo,
    pub tx_id: TransactionId,
    pub tx: Tx,
    /// State produced while admitting the transaction.
    pub state: State,
    /// Serialized transaction size in bytes.
    pub tx_size: u32,
    /// The admitting origin. Duplicate offers do not update it.
    pub origin: TxOrigin,
    /// Wall-clock insertion time; use `seq_no` for ordering because wall-clock time can jump.
    pub admitted_at: SystemTime,
}

impl<Tx: HasEra, State> MempoolEntry<Tx, State> {
    /// The id of the transaction, tagged with the era of the transaction.
    pub fn mempool_transaction_id(&self) -> MempoolTransactionId {
        MempoolTransactionId { era: self.tx.era(), id: self.tx_id }
    }
}

impl<Tx: AsRef<[u8]>, State> MempoolEntry<Tx, State> {
    /// Return the transaction's serialized bytes.
    pub fn original_bytes(&self) -> Vec<u8> {
        self.tx.as_ref().to_vec()
    }
}

/// A mempool interface to:
///
/// - Retrieve transactions to be included in a new block.
/// - Support the transaction submission protocol to share transactions with peers.
///
pub trait Mempool<Tx: Send + Sync + 'static, State = ()>: Send + Sync
where
    State: Send + Sync + 'static,
{
    /// Insert a transaction and the state fragment produced while validating it.
    /// A `TxOrigin::Local` origin indicates the transaction was created on the current node. A
    /// `TxOrigin::Remote(origin_peer)` indicates that it was received from a remote peer.
    fn insert(&self, tx: Tx, state: State, tx_origin: TxOrigin) -> TxInsertResult;

    /// Borrow the current contents of the mempool.
    ///
    /// The read view holds the implementation's read lock, when one is needed, until it is
    /// dropped. Callers must finish using the view before mutating the mempool. Use [`Self::read_at`]
    /// when the view must match a previously observed ledger tip.
    fn read(&self) -> Box<dyn MempoolRead<Tx, State> + '_>;

    /// Borrow the mempool only if it is still at `tip`.
    ///
    /// The tip check and acquisition of the read view are one operation. A successful result
    /// therefore keeps the view aligned with the tip supplied by the caller for its entire
    /// lifetime; a failed result means the caller must retry against a newer tip.
    fn read_at(&self, tip: Point) -> Option<Box<dyn MempoolRead<Tx, State> + '_>>;

    /// Return true if the mempool contains a transaction with the given id.
    fn contains(&self, tx_id: &TransactionId) -> bool {
        !self.read().get(std::slice::from_ref(tx_id)).is_empty()
    }

    /// Return transaction ids from `from_seq` (inclusive), up to `limit` entries.
    ///
    /// Each id is tagged with the era of its transaction.
    /// Results are ordered by their insertion sequence number.
    fn slice(&self, from_seq: MempoolSeqNo, limit: u16) -> Vec<(MempoolTransactionId, u32, MempoolSeqNo)>;

    /// Remove the identified transactions from the active relay set.
    fn remove(&self, ids: &[TransactionId]);

    /// Return the last sequence number assigned by the mempool.
    ///
    /// The value is monotonic and is not reused when transactions are removed.
    fn last(&self) -> MempoolSeqNo;

    /// Returns `true` if accepting `additional_bytes` would push the
    /// mempool past its configured maximum byte size.
    fn is_near_capacity(&self, additional_bytes: u64) -> bool;

    /// Snapshot of the mempool's tx count and cumulative CBOR size, used
    /// to refresh observability gauges. Returned together so observers can
    /// avoid taking the underlying lock twice.
    fn state(&self) -> MempoolState;

    /// Record the ledger tip after the mempool has been revalidated against it.
    fn set_tip(&self, tip: Point);
}

/// Borrowed access to the transactions currently held by a mempool.
pub trait MempoolRead<Tx: Send + Sync + 'static, State = ()>
where
    State: Send + Sync + 'static,
{
    /// Retrieve the transactions for the given ids without cloning them.
    ///
    /// Results are ordered by insertion sequence, and unknown ids are omitted.
    fn get(&self, ids: &[TransactionId]) -> Vec<(&Tx, &State)>;

    /// Iterate over all active transactions and their state fragments in insertion order without cloning them.
    fn iter(&self) -> Box<dyn Iterator<Item = Arc<MempoolEntry<Tx, State>>> + '_>;
}

pub type ResourceMempool<State = ()> = Arc<dyn Mempool<MempoolTransaction, State>>;
