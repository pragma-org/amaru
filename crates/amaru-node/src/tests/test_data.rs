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

use std::sync::Arc;

use amaru_kernel::{
    Hash, Transaction, TransactionBody, TransactionInput, WitnessSet,
    cbor::{WithOriginalBytes, WithSize},
    size::TRANSACTION_BODY,
};
use amaru_mempool::InMemoryMempool;
use amaru_ouroboros::{Mempool, TxInsertResult, TxOrigin};

pub fn create_transactions(number: u16) -> Vec<WithOriginalBytes<Transaction>> {
    (0..number).map(create_transaction).collect()
}

pub fn create_transactions_in_mempool<State>(
    mempool: Arc<InMemoryMempool<WithOriginalBytes<Transaction>, State>>,
    number: u16,
) -> Vec<WithOriginalBytes<Transaction>>
where
    State: Default + Send + Sync + 'static,
{
    let mut txs = vec![];
    for i in 0..number {
        let tx = create_transaction(i);
        txs.push(tx.clone());
        let result = mempool.insert(tx.clone(), State::default(), TxOrigin::Local);
        assert!(matches!(result, TxInsertResult::Accepted { .. }), "transaction {tx:?} was rejected: {result:?}");
    }
    txs
}

/// Create a transaction with a unique input based on the given id.
pub fn create_transaction(id: u16) -> WithOriginalBytes<Transaction> {
    let tx_input = TransactionInput { transaction_id: Hash::new([1; TRANSACTION_BODY]), index: id };

    let body = TransactionBody::new([tx_input], [], 0);

    let transaction = Transaction::new(body, WithSize::<WitnessSet>::default().with_size(1), true, None);
    WithOriginalBytes::new_with(transaction, &mut { amaru_kernel::protocol_version::DEFAULT })
}
