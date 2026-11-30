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

use std::collections::{BTreeMap, BTreeSet};

use amaru_minicbor_extra::{CborSizeOf, IndefiniteArray, IndefiniteMap};

use super::block_body_parts::{BlockBodyCommitment, BlockBodyParts, TransactionIndex};
use crate::{
    AuxiliaryData, BlockBodyBuilderError, Transaction, TransactionBody, TransactionId, WitnessSet,
    block_body_builder::{BlockBodyBuilderSizes, hash_body_cbor},
    cbor,
    cbor::WithSize,
};

/// A mutable block conway body under construction.
///
/// The builder keeps the exact serialized sizes of transaction components as they are added, so
/// it can reject a transaction before mutating the body and verify the final encoding on completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConwayBlockBodyBuilder<'a> {
    transaction_bodies: Vec<&'a TransactionBody>,
    transaction_witnesses: Vec<WithSize<&'a WitnessSet>>,
    auxiliary_data: BTreeMap<TransactionIndex, &'a AuxiliaryData>,
    invalid_transactions: BTreeSet<TransactionIndex>,
    sizes: BlockBodyBuilderSizes,
}

impl Default for ConwayBlockBodyBuilder<'_> {
    fn default() -> Self {
        Self {
            transaction_bodies: Vec::new(),
            transaction_witnesses: Vec::new(),
            auxiliary_data: BTreeMap::new(),
            invalid_transactions: BTreeSet::new(),
            sizes: BlockBodyBuilderSizes::new(Self::FIXED_CBOR_OVERHEAD),
        }
    }
}

impl<'a> ConwayBlockBodyBuilder<'a> {
    pub(crate) const FIXED_CBOR_OVERHEAD: u32 = 8;

    /// Add a transaction with its associated size to the builder. The size is pre-computed
    /// independently using the `try_fit` method.
    pub fn push(&mut self, transaction: &'a Transaction, sizes: BlockBodyBuilderSizes) {
        let auxiliary_data = transaction.auxiliary_data();

        // Push the transaction to the block when there's space
        self.transaction_bodies.push(transaction.body());
        self.transaction_witnesses.push(transaction.witnesses());

        if let Some(auxiliary_data) = auxiliary_data {
            self.auxiliary_data.insert(sizes.index, auxiliary_data);
        }

        if !transaction.is_expected_valid() {
            self.invalid_transactions.insert(sizes.index);
        }

        // Update the sizes
        self.sizes.add(&sizes);
    }

    /// Seal the block builder and construct the relevant block body parts for signature. Also
    /// returns the id of all selected transactions in the block.
    pub fn finalize(self) -> Result<(BlockBodyParts, Vec<TransactionId>), BlockBodyBuilderError> {
        let mut protocol_version = self.sizes.protocol_version;
        let encoded = vec![
            cbor::to_cbor_with(&IndefiniteArray(self.transaction_bodies.iter().copied()), &mut protocol_version),
            cbor::to_cbor_with(&IndefiniteArray(self.transaction_witnesses.iter().copied()), &mut protocol_version),
            cbor::to_cbor_with(
                &IndefiniteMap(self.auxiliary_data.iter().map(|(index, data)| (index, *data))),
                &mut protocol_version,
            ),
            cbor::to_cbor_with(&IndefiniteArray(self.invalid_transactions.iter()), &mut protocol_version),
        ];

        let encoded_size = encoded.iter().try_fold(0u32, |size, part| {
            let part_size = u32::try_from(part.len()).map_err(|_| BlockBodyBuilderError::SizeOverflow)?;
            size.checked_add(part_size).ok_or(BlockBodyBuilderError::SizeOverflow)
        })?;

        if encoded_size != self.sizes.serialization {
            return Err(BlockBodyBuilderError::SizeMismatch {
                counted: self.sizes.serialization,
                encoded: encoded_size,
            });
        }

        let commitment = BlockBodyCommitment { hash: hash_body_cbor(encoded.as_slice()), size: encoded_size };

        Ok((
            BlockBodyParts::new(encoded, commitment),
            self.transaction_bodies.iter().map(|body| TransactionId::new(body.id())).collect(),
        ))
    }

    /// Number of bytes that a transaction adds to the body at the given index, or `None` on overflow.
    ///
    /// A transaction adds:
    ///
    /// - Its body
    /// - An index key
    /// - Its witnesses
    /// - And an index when it is invalid.
    /// - The auxiliary data when presend
    pub(super) fn transaction_size(
        transaction: &Transaction,
        index: TransactionIndex,
        witnesses_size: u64,
    ) -> Option<u64> {
        let index_size = index.cbor_size_of() as u64;
        let invalid_size = if transaction.is_expected_valid() { 0 } else { index_size };
        let auxiliary_data_size = transaction.auxiliary_data().map_or(0, |data| index_size + data.len());
        transaction
            .body()
            .len()
            .checked_add(witnesses_size)?
            .checked_add(invalid_size)?
            .checked_add(auxiliary_data_size)
    }

    pub(super) fn sizes(&self) -> &BlockBodyBuilderSizes {
        &self.sizes
    }

    pub(super) fn len(&self) -> usize {
        self.transaction_bodies.len()
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn sizes_mut(&mut self) -> &mut BlockBodyBuilderSizes {
        &mut self.sizes
    }
}
