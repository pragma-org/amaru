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

use super::block_body_parts::TransactionIndex;
use crate::{
    BlockBodyParts, ConwayBlockBodyBuilder, DijkstraBlockBodyBuilder, ExUnits, HasExUnits, Hash, Hasher,
    ProtocolVersion, Transaction, TransactionId, cardano::block_body_constraints::BlockBuilderConstraints, cbor,
    protocol_version::PROTOCOL_VERSION_12, size::BLOCK_BODY,
};

pub enum BlockBodyBuilder<'a> {
    Conway(ConwayBlockBodyBuilder<'a>),
    Dijkstra(DijkstraBlockBodyBuilder<'a>),
}

impl<'a> BlockBodyBuilder<'a> {
    pub fn new(protocol_version: ProtocolVersion) -> Self {
        if protocol_version < PROTOCOL_VERSION_12 {
            BlockBodyBuilder::Conway(ConwayBlockBodyBuilder::default())
        } else {
            BlockBodyBuilder::Dijkstra(DijkstraBlockBodyBuilder::default())
        }
    }

    pub fn push(&mut self, transaction: &'a Transaction, sizes: BlockBodyBuilderSizes) {
        match self {
            BlockBodyBuilder::Conway(builder) => builder.push(transaction, sizes),
            BlockBodyBuilder::Dijkstra(builder) => builder.push(transaction, sizes),
        }
    }

    /// Combination of try_fit + push, does not change the builder if the transaction cannot fit. Returns Ok(true) when it was added.
    pub fn try_push(
        &mut self,
        transaction: &'a Transaction,
        constraints: &BlockBuilderConstraints,
    ) -> Result<bool, BlockBodyBuilderError> {
        Ok(if let Some(sizes) = self.try_fit(transaction, constraints)? {
            self.push(transaction, sizes);
            true
        } else {
            false
        })
    }

    /// Build a body while deriving each transaction's reference-script bound from its fee.
    pub fn try_from_iter(
        mut self,
        transactions: impl IntoIterator<Item = &'a Transaction>,
        constraints: &BlockBuilderConstraints,
    ) -> Result<Self, BlockBodyBuilderError> {
        for transaction in transactions {
            if !self.try_push(transaction, constraints)? {
                return Err(BlockBodyBuilderError::SizeOverflow);
            }
        }
        Ok(self)
    }

    /// Seal the block builder and construct the relevant block body parts for signature. Also
    /// returns the id of all selected transactions in the block.
    pub fn finalize(self) -> Result<(BlockBodyParts, Vec<TransactionId>), BlockBodyBuilderError> {
        match self {
            BlockBodyBuilder::Conway(builder) => builder.finalize(),
            BlockBodyBuilder::Dijkstra(builder) => builder.finalize(),
        }
    }

    fn sizes(&self) -> &BlockBodyBuilderSizes {
        match self {
            BlockBodyBuilder::Conway(builder) => builder.sizes(),
            BlockBodyBuilder::Dijkstra(builder) => builder.sizes(),
        }
    }

    pub fn len(&self) -> usize {
        match self {
            BlockBodyBuilder::Conway(builder) => builder.len(),
            BlockBodyBuilder::Dijkstra(builder) => builder.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn sizes_mut(&mut self) -> &mut BlockBodyBuilderSizes {
        match self {
            BlockBodyBuilder::Conway(builder) => builder.sizes_mut(),
            BlockBodyBuilder::Dijkstra(builder) => builder.sizes_mut(),
        }
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn protocol_version(&self) -> ProtocolVersion {
        self.sizes().protocol_version
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn serialization_size(&self) -> u32 {
        self.sizes().serialization
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn ex_units(&self) -> ExUnits {
        self.sizes().ex_units
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn ref_scripts_size(&self) -> u64 {
        self.sizes().ref_scripts
    }
}

impl<'a> BlockBodyBuilder<'a> {
    /// Check whether a transaction can fit in the block, according to the given constraints.
    pub fn try_fit(
        &self,
        transaction: &'a Transaction,
        constraints: &BlockBuilderConstraints,
    ) -> Result<Option<BlockBodyBuilderSizes>, BlockBodyBuilderError> {
        if !self.is_empty() && self.sizes().protocol_version != constraints.protocol_version {
            return Err(BlockBodyBuilderError::ProtocolVersionMismatch {
                expected: self.sizes().protocol_version,
                actual: constraints.protocol_version,
            });
        }

        let index = TransactionIndex::try_from(self.len()).map_err(|_| BlockBodyBuilderError::TooManyTransactions)?;

        let witnesses = transaction.witnesses();

        let mut protocol_version = constraints.protocol_version;
        let sizes = self.sizes();

        // Compute sizes and check whether the transaction pushes us off limit.
        let witnesses_size = u64::try_from(cbor::to_cbor_with(&witnesses, &mut protocol_version).len())
            .map_err(|_| BlockBodyBuilderError::SizeOverflow)?;
        let serialization_size = match self {
            BlockBodyBuilder::Conway(_) => ConwayBlockBodyBuilder::transaction_size(transaction, index, witnesses_size),
            BlockBodyBuilder::Dijkstra(_) => DijkstraBlockBodyBuilder::transaction_size(transaction, witnesses_size),
        }
        .ok_or(BlockBodyBuilderError::SizeOverflow)?;

        let ex_units = witnesses.total_ex_units();

        let ref_scripts_size = constraints.ref_scripts_size_upper_bound(transaction);

        let next_serialization_size = u64::from(sizes.serialization)
            .checked_add(serialization_size)
            .ok_or(BlockBodyBuilderError::SizeOverflow)?;
        let next_ex_units = sizes.ex_units.checked_add(&ex_units).ok_or(BlockBodyBuilderError::SizeOverflow)?;
        let next_ref_scripts_size =
            sizes.ref_scripts.checked_add(ref_scripts_size).ok_or(BlockBodyBuilderError::SizeOverflow)?;

        if next_serialization_size > u64::from(constraints.max_size)
            || next_ex_units.mem > constraints.max_ex_units.mem
            || next_ex_units.steps > constraints.max_ex_units.steps
            || next_ref_scripts_size > u64::from(constraints.max_ref_scripts_size)
        {
            return Ok(None);
        }

        Ok(Some(BlockBodyBuilderSizes {
            index,
            protocol_version,
            serialization: serialization_size as u32,
            ex_units,
            ref_scripts: ref_scripts_size,
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BlockBodyBuilderSizes {
    pub index: TransactionIndex,
    pub protocol_version: ProtocolVersion,
    pub serialization: u32,
    pub ex_units: ExUnits,
    pub ref_scripts: u64,
}

impl BlockBodyBuilderSizes {
    pub fn new(serialization: u32) -> Self {
        Self { serialization, ..Default::default() }
    }

    pub fn add(&mut self, rhs: &Self) {
        self.protocol_version = rhs.protocol_version;
        self.serialization += rhs.serialization;
        self.ex_units = &self.ex_units + &rhs.ex_units;
        self.ref_scripts += rhs.ref_scripts;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, serde::Serialize, serde::Deserialize)]
pub enum BlockBodyBuilderError {
    #[error("a block cannot contain more than 65536 transactions")]
    TooManyTransactions,
    #[error("serialized block body exceeds the u32 size limit")]
    SizeOverflow,
    #[error("serialized block body size mismatch: counted {counted} bytes, encoded {encoded} bytes")]
    SizeMismatch { counted: u32, encoded: u32 },
    #[error("block body builder protocol version changed from {expected} to {actual}")]
    ProtocolVersionMismatch { expected: ProtocolVersion, actual: ProtocolVersion },
}

/// Hash the CBOR body components as committed by a Cardano header.
pub(crate) fn hash_body_cbor(components: &[Vec<u8>]) -> Hash<BLOCK_BODY> {
    let mut concat = vec![0u8; components.len() * BLOCK_BODY];
    for (i, component) in components.iter().enumerate() {
        let part = Hasher::<{ 8 * BLOCK_BODY }>::hash(component);
        concat[i * BLOCK_BODY..(i + 1) * BLOCK_BODY].copy_from_slice(part.as_ref());
    }
    Hasher::<{ 8 * BLOCK_BODY }>::hash(concat.as_slice())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use amaru_minicbor_extra::WithSize;
    use proptest::prelude::*;

    use super::*;
    use crate::{
        AuxiliaryData, Epoch, EraBound, EraHistory, EraName, EraParams, EraSummary, Header,
        PREPROD_DEFAULT_PROTOCOL_PARAMETERS, PROTOCOL_VERSION_11, ProtocolVersion, Redeemers, ReferenceInputs, Slot,
        TransactionBody, WitnessSet, cardano::block_body_constraints::BlockBuilderConstraints, cbor,
        utils::tests::run_strategy,
    };

    #[test]
    fn try_push_returns_false_without_mutating_when_size_limit_is_reached() {
        for protocol_version in &[PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            let mut builder = BlockBodyBuilder::new(*protocol_version);
            let initial_size = builder.serialization_size();
            let mut constraints = BlockBuilderConstraints::unlimited();
            constraints.max_size = initial_size;
            let initial_ex_units = builder.ex_units();
            let transaction = default_transaction();

            assert!(!builder.try_push(&transaction, &constraints).unwrap());

            assert_eq!(builder.serialization_size(), initial_size);
            assert_eq!(builder.ex_units(), initial_ex_units);
            assert_eq!(builder.finalize().unwrap().0.commitment().size, initial_size);
        }
    }

    #[test]
    fn try_push_returns_false_without_mutating_when_execution_limit_is_reached() {
        for protocol_version in &[PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            let mut builder = BlockBodyBuilder::new(*protocol_version);

            let mut constraints = BlockBuilderConstraints::unlimited();
            constraints.max_ex_units = ExUnits { mem: 0, steps: 0 };
            let initial_size = builder.serialization_size();
            let initial_ex_units = builder.ex_units();
            let transaction = transaction_with_ex_units();

            assert!(!builder.try_push(&transaction, &constraints).unwrap());

            assert_eq!(builder.serialization_size(), initial_size);
            assert_eq!(builder.ex_units(), initial_ex_units);
            assert_eq!(builder.finalize().unwrap().0.commitment().size, initial_size);
        }
    }

    #[test]
    fn try_push_tracks_auxiliary_data_and_invalid_transaction_entries() {
        let transaction =
            default_transaction().set_auxiliary_data(AuxiliaryData::default()).set_is_expected_valid(false);
        let transaction_components = u32::try_from(
            transaction.body().len()
                + transaction.witnesses().len() as u64
                + transaction.auxiliary_data().unwrap().len(),
        )
        .unwrap();

        for protocol_version in &[PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            // Conway adds one index key for the auxiliary data and one invalid index. Dijkstra adds the
            // transaction array header and the validity flag.
            let expected_size = fixed_overhead(*protocol_version) + transaction_components + 2;
            let mut builder = BlockBodyBuilder::new(*protocol_version);

            let constraints = BlockBuilderConstraints::unlimited();
            let expected_ref_scripts_size = constraints.ref_scripts_size_upper_bound(&transaction);
            assert!(builder.try_push(&transaction, &constraints).unwrap());
            assert_eq!(builder.serialization_size(), expected_size);
            assert_eq!(builder.ref_scripts_size(), expected_ref_scripts_size);

            let parts = builder.finalize().expect("tracked size matches encoded body").0;
            let commitment = parts.commitment();
            let mut header = run_strategy(any::<Header>());
            header.body_mut().block_body_hash = commitment.hash;
            header.body_mut().block_body_size = commitment.size;

            let block = parts
                .try_into_block(&header, &era_history_for(*protocol_version))
                .expect("matching commitment")
                .decode()
                .expect("spliced block");
            assert_eq!(block.transaction_bodies().len(), 1);
            assert_eq!(block.auxiliary_data().len(), 1);
            assert!(block.invalid_transactions().contains(&0));
        }
    }

    #[test]
    fn try_push_derives_a_reference_script_bound_from_fee_headroom() {
        let mut protocol_version = ProtocolVersion::default();
        let mut encoded_reference_input = vec![0x81, 0x82, 0x58, 0x20];
        encoded_reference_input.extend([0; 32]);
        encoded_reference_input.push(0);
        let reference_inputs: ReferenceInputs =
            cbor::from_cbor_no_leftovers_with(&encoded_reference_input, &mut protocol_version)
                .expect("valid reference input");
        let mut transaction = default_transaction();
        transaction.body_mut().reference_inputs = Some(reference_inputs);
        transaction.body_mut().fee = 1_000_000_000;

        let constraints = BlockBuilderConstraints::from(&*PREPROD_DEFAULT_PROTOCOL_PARAMETERS);
        let estimated = constraints.ref_scripts_size_upper_bound(&transaction);
        assert!(estimated > 0);

        for protocol_version in &[PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            let mut builder = BlockBodyBuilder::new(*protocol_version);
            assert!(builder.try_push(&transaction, &constraints).unwrap());
            assert_eq!(builder.ref_scripts_size(), estimated);
        }
    }

    #[test]
    fn try_push_accumulates_execution_units() {
        let transaction = transaction_with_ex_units();
        let expected = transaction.witnesses().total_ex_units();
        let mut constraints = BlockBuilderConstraints::unlimited();
        constraints.max_ex_units = expected;

        for protocol_version in &[PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            let mut builder = BlockBodyBuilder::new(*protocol_version);

            assert!(builder.try_push(&transaction, &constraints).unwrap());
            assert_eq!(builder.ex_units(), expected);
            assert_eq!(builder.ref_scripts_size(), 0);
            builder.finalize().expect("tracked size matches encoded body");
        }
    }

    #[test]
    fn try_push_accounts_for_multi_byte_transaction_indices() {
        let transactions =
            std::iter::repeat_with(|| default_transaction().set_is_expected_valid(false)).take(25).collect::<Vec<_>>();

        let constraints = BlockBuilderConstraints::unlimited();
        for protocol_version in &[PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            let builder = BlockBodyBuilder::new(*protocol_version);

            let builder = builder.try_from_iter(transactions.iter(), &constraints).unwrap();
            let size = builder.serialization_size();
            let parts = builder.finalize().unwrap().0;
            assert_eq!(size, parts.commitment().size);
        }
    }

    #[test]
    fn finalize_uses_the_reencoded_witness_size() {
        // An indefinite witness map can be decoded into the same value as a definite map. The
        // block encoder emits the latter, so the input size retained by WithSize is not the size
        // that the block body will contain.
        let mut protocol_version = ProtocolVersion::default();
        let witnesses: WithSize<WitnessSet> =
            cbor::from_cbor_no_leftovers_with(&[0xbf, 0xff], &mut protocol_version).expect("indefinite witness map");
        let transaction = default_transaction().set_witnesses(witnesses);
        let constraints = BlockBuilderConstraints::unlimited();
        for protocol_version in &[PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            let mut builder = BlockBodyBuilder::new(*protocol_version);
            assert!(builder.try_push(&transaction, &constraints).unwrap());
            assert!(builder.finalize().is_ok());
        }
    }

    #[test]
    fn finalize_uses_the_protocol_version_from_the_constraints() {
        let witnesses = WitnessSet {
            verification_key_witness: Some(crate::NonEmptyVec::singleton(crate::VerificationKeyWitness {
                verification_key: crate::VerificationKey::zeroes(),
                signature: crate::Ed25519Signature::zeroes(),
            })),
            ..WitnessSet::default()
        };
        let witness_size = cbor::to_cbor_with(&witnesses, &mut ProtocolVersion::new(12, 0)).len();
        let transaction = default_transaction().set_witnesses(WithSize::new(witnesses, witness_size));
        let mut constraints = BlockBuilderConstraints::unlimited();
        constraints.protocol_version = ProtocolVersion::new(12, 0);
        for protocol_version in &[PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            let mut builder = BlockBodyBuilder::new(*protocol_version);
            assert!(builder.try_push(&transaction, &constraints).unwrap());
            assert!(builder.finalize().is_ok());
        }
    }

    #[test]
    fn try_push_rejects_mixed_protocol_versions() {
        let transaction = default_transaction();
        for protocol_version in &[PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            let mut builder = BlockBodyBuilder::new(*protocol_version);

            assert!(builder.try_push(&transaction, &make_constraints_for(*protocol_version)).unwrap());
            let other_protocol_version =
                if *protocol_version == PROTOCOL_VERSION_11 { PROTOCOL_VERSION_12 } else { PROTOCOL_VERSION_11 };
            assert!(matches!(
                builder.try_push(&transaction, &make_constraints_for(other_protocol_version)),
                Err(BlockBodyBuilderError::ProtocolVersionMismatch {
                    expected: ProtocolVersion { .. },
                    actual: ProtocolVersion { .. },
                })
            ));
        }
    }

    #[test]
    fn finalize_preserves_the_original_auxiliary_data_size() {
        // An indefinite metadata map can be decoded into the same value as a definite map. The
        // auxiliary-data bytes are committed by the transaction body, so re-serialization must
        // preserve the original encoding.
        let auxiliary_data: AuxiliaryData =
            cbor::from_cbor_no_leftovers(&[0xbf, 0xff]).expect("indefinite metadata map");
        assert_eq!(cbor::to_cbor(&auxiliary_data), [0xbf, 0xff]);
        let transaction = default_transaction().set_auxiliary_data(auxiliary_data);
        for protocol_version in &[PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            let mut builder = BlockBodyBuilder::new(*protocol_version);
            let constraints = make_constraints_for(*protocol_version);

            assert!(builder.try_push(&transaction, &constraints).unwrap());
            let parts = builder.finalize().expect("original auxiliary data encoding is preserved").0;
            // The witnesses take 1 byte and the auxiliary data 2. Conway adds one index key for the
            // auxiliary data. Dijkstra adds the transaction array header and the validity flag.
            let per_transaction_overhead = if *protocol_version < PROTOCOL_VERSION_12 { 1 } else { 2 };
            assert_eq!(
                parts.commitment().size,
                fixed_overhead(*protocol_version) + transaction.body().len() as u32 + 1 + 2 + per_transaction_overhead
            );
        }
    }

    #[test]
    fn try_push_returns_false_when_reference_script_limit_is_reached() {
        for protocol_version in &[PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            let mut builder = BlockBodyBuilder::new(*protocol_version);

            let initial_size = builder.serialization_size();
            let mut transaction = default_transaction();
            transaction.body_mut().fee = 1_000_000_000;
            let mut constraints = BlockBuilderConstraints::from(&*PREPROD_DEFAULT_PROTOCOL_PARAMETERS);
            let estimated = constraints.ref_scripts_size_upper_bound(&transaction);
            constraints.max_ref_scripts_size = u32::try_from(estimated - 1).unwrap();

            assert!(!builder.try_push(&transaction, &constraints).unwrap());

            assert_eq!(builder.serialization_size(), initial_size);
            assert_eq!(builder.ref_scripts_size(), 0);
            builder.finalize().expect("unchanged builder remains valid");
        }
    }

    #[test]
    fn finalize_rejects_an_inconsistent_tracked_size() {
        for protocol_version in &[PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            let mut builder = BlockBodyBuilder::new(*protocol_version);
            builder.sizes_mut().serialization += 1;
            assert!(matches!(builder.finalize(), Err(BlockBodyBuilderError::SizeMismatch { .. })));
        }
    }

    #[test]
    fn finalize_commitment_matches_the_indefinite_body_encoding() {
        let parts = ConwayBlockBodyBuilder::default().finalize().unwrap().0;
        let commitment = parts.commitment();
        let mut header = run_strategy(any::<Header>());
        header.body_mut().block_body_hash = commitment.hash;
        header.body_mut().block_body_size = commitment.size;

        let raw = parts.try_into_block(&header, &EraHistory::default()).expect("matching commitment");
        let block = raw.decode().expect("spliced block");
        assert_eq!(block.body_hash(), commitment.hash);
        assert_eq!(block.body_len(), commitment.size as u64);
        assert_eq!(block.transaction_bodies().len(), 0);
    }

    #[test]
    fn try_into_block_rejects_a_header_with_a_different_commitment() {
        let parts = ConwayBlockBodyBuilder::default().finalize().unwrap().0;
        let header = run_strategy(any::<Header>());
        assert!(parts.try_into_block(&header, &EraHistory::default()).is_err());
    }

    // HELPERS

    /// An era history whose only era matches the protocol version, so that spliced blocks get the right era tag.
    fn era_history_for(protocol_version: ProtocolVersion) -> EraHistory {
        let era_name = if protocol_version < PROTOCOL_VERSION_12 { EraName::Conway } else { EraName::Dijkstra };
        let eras = [EraSummary {
            start: EraBound { time: Duration::from_secs(0), slot: Slot::from(0), epoch: Epoch::from(0) },
            end: None,
            params: EraParams { epoch_size_slots: 86400, slot_length: Duration::from_secs(1), era_name },
        }];
        EraHistory::new(&eras, Slot::new(25920))
    }

    fn fixed_overhead(protocol_version: ProtocolVersion) -> u32 {
        if protocol_version < PROTOCOL_VERSION_12 {
            ConwayBlockBodyBuilder::FIXED_CBOR_OVERHEAD
        } else {
            DijkstraBlockBodyBuilder::FIXED_CBOR_OVERHEAD
        }
    }

    fn default_transaction() -> Transaction {
        let body = TransactionBody::new(
            std::iter::empty::<crate::TransactionInput>(),
            std::iter::empty::<crate::MemoizedTransactionOutput>(),
            0,
        );
        let witnesses = WitnessSet::default();
        let mut protocol_version = ProtocolVersion::default();
        let witness_size = cbor::to_vec_with(&witnesses, &mut protocol_version).expect("valid witness set").len();
        Transaction::new(body, WithSize::new(witnesses, witness_size), true, None)
    }

    fn transaction_with_ex_units() -> Transaction {
        let mut protocol_version = ProtocolVersion::default();
        let redeemers: Redeemers =
            cbor::from_cbor_no_leftovers_with(&[0x81, 0x84, 0x00, 0x00, 0x00, 0x82, 0x07, 0x0b], &mut protocol_version)
                .expect("valid redeemer");
        let witnesses = WitnessSet { redeemer: Some(redeemers), ..WitnessSet::default() };
        let witness_size = cbor::to_vec_with(&witnesses, &mut protocol_version).expect("valid witness set").len();
        default_transaction().set_witnesses(WithSize::new(witnesses, witness_size))
    }

    fn make_constraints_for(protocol_version: ProtocolVersion) -> BlockBuilderConstraints {
        let mut constraints = BlockBuilderConstraints::unlimited();
        constraints.protocol_version = protocol_version;
        constraints
    }
}
