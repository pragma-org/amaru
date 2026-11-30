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

use super::block_body_parts::{BlockBodyCommitment, BlockBodyParts};
use crate::{
    BlockBodyBuilderError, Hasher, Transaction, TransactionId, block_body_builder::BlockBodyBuilderSizes,
    cardano::transaction::encode_block_transaction, cbor, size::BLOCK_BODY,
};

/// CBOR header of the definite array holding the three fields of a block body.
const BLOCK_BODY_ARRAY_HEADER: u8 = 0x83;

/// CBOR null, used for the absent leios and peras certificates.
const CBOR_NULL: u8 = 0xf6;

/// The transactions of a block, written as an indefinite-length array in the layout of a block transaction.
struct BlockTransactions<'a, 'b>(&'a [&'b Transaction]);

impl<C: cbor::HasProtocolVersion> cbor::Encode<C> for BlockTransactions<'_, '_> {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.begin_array()?;
        for transaction in self.0 {
            encode_block_transaction(transaction, e, ctx)?;
        }
        e.end()?;
        Ok(())
    }
}

/// A mutable block body under construction for the Dijkstra era.
///
/// The body is `[transactions, leios_certificate, peras_certificate]`, and the header commits to the
/// hash of its serialized bytes. The builder keeps the exact serialized size of the transactions as
/// they are added, so it can reject a transaction before mutating the body and verify the final
/// encoding on completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DijkstraBlockBodyBuilder<'a> {
    transactions: Vec<&'a Transaction>,
    sizes: BlockBodyBuilderSizes,
}

impl Default for DijkstraBlockBodyBuilder<'_> {
    fn default() -> Self {
        Self { transactions: Vec::new(), sizes: BlockBodyBuilderSizes::new(Self::FIXED_CBOR_OVERHEAD) }
    }
}

impl<'a> DijkstraBlockBodyBuilder<'a> {
    /// Size of the body array header (1), the indefinite transactions array (2) and the two absent
    /// certificates (1 each).
    pub(crate) const FIXED_CBOR_OVERHEAD: u32 = 5;

    /// Add a transaction with its associated size to the builder. The size is pre-computed
    /// independently using the `try_fit` method.
    pub fn push(&mut self, transaction: &'a Transaction, sizes: BlockBodyBuilderSizes) {
        self.transactions.push(transaction);
        self.sizes.add(&sizes);
    }

    /// Seal the block builder and construct the relevant block body parts for signature. Also
    /// returns the id of all selected transactions in the block.
    pub fn finalize(self) -> Result<(BlockBodyParts, Vec<TransactionId>), BlockBodyBuilderError> {
        let mut protocol_version = self.sizes.protocol_version;

        let mut body = vec![BLOCK_BODY_ARRAY_HEADER];
        body.extend(cbor::to_cbor_with(&BlockTransactions(&self.transactions), &mut protocol_version));
        body.extend([CBOR_NULL, CBOR_NULL]);

        let encoded_size = u32::try_from(body.len()).map_err(|_| BlockBodyBuilderError::SizeOverflow)?;
        if encoded_size != self.sizes.serialization {
            return Err(BlockBodyBuilderError::SizeMismatch {
                counted: self.sizes.serialization,
                encoded: encoded_size,
            });
        }

        let commitment = BlockBodyCommitment { hash: Hasher::<{ 8 * BLOCK_BODY }>::hash(&body), size: encoded_size };
        let transaction_ids = self.transactions.iter().map(|transaction| transaction.tx_id()).collect();

        Ok((BlockBodyParts::new(vec![body], commitment), transaction_ids))
    }

    /// Number of bytes that a transaction adds to the body, or `None` on overflow.
    ///
    /// A transaction is encoded as `[body, witnesses, auxiliary_data / nil, bool]`
    pub(super) fn transaction_size(transaction: &Transaction, witnesses_size: u64) -> Option<u64> {
        let auxiliary_data_size = transaction.auxiliary_data().map_or(1, |data| data.len());
        1u64.checked_add(transaction.body().len())?
            .checked_add(witnesses_size)?
            .checked_add(1)?
            .checked_add(auxiliary_data_size)
    }

    pub(super) fn sizes(&self) -> &BlockBodyBuilderSizes {
        &self.sizes
    }

    pub(super) fn len(&self) -> usize {
        self.transactions.len()
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn sizes_mut(&mut self) -> &mut BlockBodyBuilderSizes {
        &mut self.sizes
    }
}
