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

use super::block_body_parts::{BlockBodyParts, TransactionIndex};
use crate::{
    BlockBodyBuilderError, BlockBuilderConstraints, ConwayBlockBodyBuilder, DijkstraBlockBodyBuilder, ExUnits,
    ToVersionedCbor, Transaction, TransactionId, traits::HasExUnits,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockBodyBuilder<'a> {
    constraints: &'a BlockBuilderConstraints,
    body: Body<'a>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Body<'a> {
    Conway(ConwayBlockBodyBuilder<'a>),
    Dijkstra(DijkstraBlockBodyBuilder<'a>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlockBodyBuilderSizes {
    pub(super) index: TransactionIndex,
    pub(super) serialization: u32,
    ex_units: ExUnits,
    ref_scripts: u64,
}

impl BlockBodyBuilderSizes {
    pub(super) fn new(serialization: u32) -> Self {
        Self { serialization, ..Default::default() }
    }
    pub fn add(&mut self, rhs: &Self) {
        self.serialization += rhs.serialization;
        self.ex_units = &self.ex_units + &rhs.ex_units;
        self.ref_scripts += rhs.ref_scripts;
    }
}

impl<'a> BlockBodyBuilder<'a> {
    /// Select the body layout and keep the same constraints through finalization.
    pub fn new(constraints: &'a BlockBuilderConstraints) -> Self {
        let body = if constraints.protocol_version >= crate::protocol_version::PROTOCOL_VERSION_12 {
            Body::Dijkstra(Default::default())
        } else {
            Body::Conway(Default::default())
        };
        Self { constraints, body }
    }
    pub fn push(&mut self, transaction: &'a Transaction, sizes: BlockBodyBuilderSizes) {
        match &mut self.body {
            Body::Conway(b) => b.push(transaction, sizes),
            Body::Dijkstra(b) => b.push(transaction, sizes),
        }
    }
    pub fn finalize(self) -> Result<(BlockBodyParts, Vec<TransactionId>), BlockBodyBuilderError> {
        let version = &self.constraints.protocol_version;
        match self.body {
            Body::Conway(b) => b.finalize(version),
            Body::Dijkstra(b) => b.finalize(version),
        }
    }
    fn sizes(&self) -> &BlockBodyBuilderSizes {
        match &self.body {
            Body::Conway(builder) => builder.sizes(),
            Body::Dijkstra(builder) => builder.sizes(),
        }
    }

    pub fn len(&self) -> usize {
        match &self.body {
            Body::Conway(builder) => builder.len(),
            Body::Dijkstra(builder) => builder.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn serialization_size(&self) -> u32 {
        self.sizes().serialization
    }

    pub fn ex_units(&self) -> ExUnits {
        self.sizes().ex_units
    }

    pub fn ref_scripts_size(&self) -> u64 {
        self.sizes().ref_scripts
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn sizes_mut(&mut self) -> &mut BlockBodyBuilderSizes {
        match &mut self.body {
            Body::Conway(builder) => builder.sizes_mut(),
            Body::Dijkstra(builder) => builder.sizes_mut(),
        }
    }

    /// Build a body while deriving each transaction's reference-script bound from its fee.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn try_from_iter(
        transactions: impl IntoIterator<Item = &'a Transaction>,
        constraints: &'a BlockBuilderConstraints,
    ) -> Result<Self, BlockBodyBuilderError> {
        let mut builder = Self::new(constraints);
        for transaction in transactions {
            if !builder.try_push(transaction)? {
                return Err(BlockBodyBuilderError::SizeOverflow);
            }
        }
        Ok(builder)
    }

    /// Check whether a transaction can fit in the block, according to the given constraints.
    pub fn try_fit(&self, transaction: &Transaction) -> Result<Option<BlockBodyBuilderSizes>, BlockBodyBuilderError> {
        let constraints = self.constraints;
        let index = TransactionIndex::try_from(self.len()).map_err(|_| BlockBodyBuilderError::TooManyTransactions)?;

        let witnesses = transaction.witnesses.as_ref();
        let witnesses_size = u64::try_from(witnesses.count_bytes_versioned(&constraints.protocol_version))
            .map_err(|_| BlockBodyBuilderError::SizeOverflow)?;
        let serialization_size = match self.body {
            Body::Conway(_) => ConwayBlockBodyBuilder::transaction_size(transaction, index, witnesses_size),
            Body::Dijkstra(_) => DijkstraBlockBodyBuilder::transaction_size(transaction, witnesses_size),
        }
        .ok_or(BlockBodyBuilderError::SizeOverflow)?;
        let ex_units = witnesses.total_ex_units();

        let ref_scripts_size = constraints.ref_scripts_size_upper_bound(transaction);

        let next_serialization_size = u64::from(self.serialization_size())
            .checked_add(serialization_size)
            .ok_or(BlockBodyBuilderError::SizeOverflow)?;
        let next_ex_units = self.ex_units().checked_add(&ex_units).ok_or(BlockBodyBuilderError::SizeOverflow)?;
        let next_ref_scripts_size =
            self.ref_scripts_size().checked_add(ref_scripts_size).ok_or(BlockBodyBuilderError::SizeOverflow)?;

        if next_serialization_size > u64::from(constraints.max_size)
            || next_ex_units.mem > constraints.max_ex_units.mem
            || next_ex_units.steps > constraints.max_ex_units.steps
            || next_ref_scripts_size > u64::from(constraints.max_ref_scripts_size)
        {
            return Ok(None);
        }

        Ok(Some(BlockBodyBuilderSizes {
            index,
            serialization: serialization_size as u32,
            ex_units,
            ref_scripts: ref_scripts_size,
        }))
    }

    /// Combination of try_fit + push, does not change the builder if the transaction cannot fit. Returns Ok(true) when it was added.
    pub fn try_push(&mut self, transaction: &'a Transaction) -> Result<bool, BlockBodyBuilderError> {
        Ok(if let Some(sizes) = self.try_fit(transaction)? {
            self.push(transaction, sizes);
            true
        } else {
            false
        })
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::{
        AuxiliaryData, BytesExt, EraHistory, Header, PREPROD_DEFAULT_PROTOCOL_PARAMETERS, PROTOCOL_VERSION_11,
        Redeemers, ReferenceInputs, ToCbor, TransactionBody, WitnessSet, cbor::WithSize, protocol_version,
        protocol_version::PROTOCOL_VERSION_12, utils::tests::run_strategy,
    };

    #[test]
    fn try_push_returns_false_without_mutating_when_size_limit_is_reached() {
        let mut constraints = BlockBuilderConstraints::unlimited();
        constraints.max_size = BlockBodyParts::EMPTY_SIZE;
        let mut builder = BlockBodyBuilder::new(&constraints);
        let initial_size = builder.serialization_size();
        let initial_ex_units = builder.ex_units();
        let transaction = default_transaction();

        assert!(!builder.try_push(&transaction).unwrap());

        assert_eq!(builder.serialization_size(), initial_size);
        assert_eq!(builder.ex_units(), initial_ex_units);
        assert_eq!(builder.finalize().unwrap().0.commitment().size, initial_size);
    }

    #[test]
    fn try_push_returns_false_without_mutating_when_execution_limit_is_reached() {
        let mut constraints = BlockBuilderConstraints::unlimited();
        constraints.max_ex_units = ExUnits { mem: 0, steps: 0 };
        let mut builder = BlockBodyBuilder::new(&constraints);
        let initial_size = builder.serialization_size();
        let initial_ex_units = builder.ex_units();
        let transaction = transaction_with_ex_units();

        assert!(!builder.try_push(&transaction).unwrap());

        assert_eq!(builder.serialization_size(), initial_size);
        assert_eq!(builder.ex_units(), initial_ex_units);
        assert_eq!(builder.finalize().unwrap().0.commitment().size, initial_size);
    }

    #[test]
    fn try_push_tracks_auxiliary_data_and_invalid_transaction_entries() {
        let transaction = Transaction {
            auxiliary_data: Some(AuxiliaryData::default()),
            is_expected_valid: false,
            ..default_transaction()
        };
        let expected_size = BlockBodyParts::EMPTY_SIZE
            + u32::try_from(transaction.body.len()).unwrap()
            + u32::try_from(transaction.witnesses.len()).unwrap()
            + 1
            + u32::try_from(transaction.auxiliary_data.as_ref().unwrap().len()).unwrap()
            + 1;

        let constraints = BlockBuilderConstraints::unlimited();
        let mut builder = BlockBodyBuilder::new(&constraints);
        let expected_ref_scripts_size = constraints.ref_scripts_size_upper_bound(&transaction);
        assert!(builder.try_push(&transaction).unwrap());
        assert_eq!(builder.serialization_size(), expected_size);
        assert_eq!(builder.ref_scripts_size(), expected_ref_scripts_size);

        let parts = builder.finalize().expect("tracked size matches encoded body").0;
        let commitment = parts.commitment();
        let mut header = run_strategy(any::<Header>());
        header.body_mut().set_block_body_hash(commitment.hash);
        header.body_mut().set_block_body_size(commitment.size);

        let block = parts
            .try_into_block(&header, &EraHistory::default())
            .expect("matching commitment")
            .decode()
            .expect("spliced block");
        assert_eq!(block.transaction_bodies().len(), 1);
        assert_eq!(block.auxiliary_data().len(), 1);
        assert!(block.invalid_transactions().contains(&0));
    }

    #[test]
    fn try_push_derives_a_reference_script_bound_from_fee_headroom() {
        let protocol_version = protocol_version::DEFAULT;
        let mut encoded_reference_input = vec![0x81, 0x82, 0x58, 0x20];
        encoded_reference_input.extend([0; 32]);
        encoded_reference_input.push(0);
        let reference_inputs: ReferenceInputs =
            encoded_reference_input.decode_versioned_no_leftovers(&protocol_version).expect("valid reference input");
        let mut transaction = default_transaction();
        transaction.body.reference_inputs = Some(reference_inputs);
        transaction.body.fee = 1_000_000_000;

        let constraints = BlockBuilderConstraints::from(&*PREPROD_DEFAULT_PROTOCOL_PARAMETERS);
        let estimated = constraints.ref_scripts_size_upper_bound(&transaction);
        assert!(estimated > 0);

        let mut builder = BlockBodyBuilder::new(&constraints);
        assert!(builder.try_push(&transaction).unwrap());
        assert_eq!(builder.ref_scripts_size(), estimated);
    }

    #[test]
    fn try_push_accumulates_execution_units() {
        let transaction = transaction_with_ex_units();
        let expected = transaction.witnesses.total_ex_units();
        let mut constraints = BlockBuilderConstraints::unlimited();
        constraints.max_ex_units = expected;
        let mut builder = BlockBodyBuilder::new(&constraints);

        assert!(builder.try_push(&transaction).unwrap());
        assert_eq!(builder.ex_units(), expected);
        assert_eq!(builder.ref_scripts_size(), 0);
        builder.finalize().expect("tracked size matches encoded body");
    }

    #[test]
    fn try_push_accounts_for_multi_byte_transaction_indices() {
        let transactions = std::iter::repeat_with(|| Transaction { is_expected_valid: false, ..default_transaction() })
            .take(25)
            .collect::<Vec<_>>();

        let constraints = BlockBuilderConstraints::unlimited();
        let builder = BlockBodyBuilder::try_from_iter(transactions.iter(), &constraints).unwrap();
        let size = builder.serialization_size();
        let parts = builder.finalize().unwrap().0;
        assert_eq!(size, parts.commitment().size);
    }

    #[test]
    fn finalize_uses_the_reencoded_witness_size() {
        // An indefinite witness map can be decoded into the same value as a definite map. The
        // block encoder emits the latter, so the input size retained by WithSize is not the size
        // that the block body will contain.
        let protocol_version = protocol_version::DEFAULT;
        let witnesses: WithSize<WitnessSet> =
            [0xbf, 0xff].decode_versioned_no_leftovers(&protocol_version).expect("indefinite witness map");
        let transaction = Transaction { witnesses, ..default_transaction() };
        let constraints = BlockBuilderConstraints::unlimited();
        let mut builder = BlockBodyBuilder::new(&constraints);

        assert!(builder.try_push(&transaction).unwrap());
        assert!(builder.finalize().is_ok());
    }

    proptest! {
        #[test]
        fn forging_never_increases_witness_size(
            key_tag in any::<bool>(),
            script_tag in any::<bool>(),
            script_count in 1u8..=32,
            script_field in prop::sample::select(vec![3u8, 6, 7]),
        ) {
            // Build the submitted bytes independently of the encoder used by the block builder.
            let mut e = crate::cbor::Encoder::new(Vec::new());
            e.map(2)?.u8(0)?;
            if key_tag {
                e.tag(crate::cbor::TAG_SET_258)?;
            }
            e.array(1)?.array(2)?.bytes(&[0; 32])?.bytes(&[0; 64])?;
            e.u8(script_field)?;
            if script_tag {
                e.tag(crate::cbor::TAG_SET_258)?;
            }
            e.array(u64::from(script_count))?;
            for i in 0..script_count {
                e.bytes(&[i])?;
            }
            let submitted = e.into_writer();

            for version in [PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
                let witnesses = submitted.decode_versioned_no_leftovers(&version)?;
                let transaction = Transaction { witnesses, ..default_transaction() };
                let mut constraints = BlockBuilderConstraints::unlimited();
                constraints.protocol_version = version;
                let mut builder = BlockBodyBuilder::new(&constraints);
                prop_assert!(builder.try_push(&transaction)?);
                let (parts, _) = builder.finalize()?;
                let forged: Vec<WithSize<WitnessSet>> = if version < PROTOCOL_VERSION_12 {
                    parts.encoded[1].decode_versioned_no_leftovers(&version)?
                } else {
                    let body: crate::BlockBody = parts.encoded[0].decode_versioned_no_leftovers(&version)?;
                    body.transactions.into_iter().map(|tx| tx.witnesses).collect()
                };
                prop_assert_eq!(forged.len(), 1);
                prop_assert!(forged[0].len() <= submitted.len());
                prop_assert_eq!(&*forged[0], &*transaction.witnesses);
            }
        }
    }

    #[test]
    fn dijkstra_block_preserves_commitment_and_transaction_order() {
        use std::time::Duration;

        use crate::{Block, Epoch, EraBound, EraName, EraParams, EraSummary, Slot};

        let eras = [EraSummary {
            start: EraBound { time: Duration::ZERO, slot: Slot::from(0), epoch: Epoch::from(0) },
            end: None,
            params: EraParams {
                epoch_size_slots: 86400,
                slot_length: Duration::from_secs(1),
                era_name: EraName::Dijkstra,
            },
        }];
        let history = EraHistory::new(&eras, Slot::new(25920));
        let (_, seed): (EraName, Block) = crate::include_cbor!(
            "cbor.decode/block/dijkstra/3ac8cd05bc28366b8875bb1272d86f645222a5db3ca62d7849629d9a0af37580/sample.cbor",
            PROTOCOL_VERSION_12
        );
        let transactions = [
            default_transaction(),
            Transaction {
                body: TransactionBody::new([], [], 42),
                auxiliary_data: Some(AuxiliaryData::default()),
                is_expected_valid: false,
                ..default_transaction()
            },
        ];
        let mut constraints = BlockBuilderConstraints::unlimited();
        constraints.protocol_version = PROTOCOL_VERSION_12;
        let builder = BlockBodyBuilder::try_from_iter(&transactions, &constraints).unwrap();
        let (parts, ids) = builder.finalize().unwrap();
        let commitment = parts.commitment();
        let mut body = seed.header().body().clone();
        body.set_slot(1);
        body.set_block_body_hash(commitment.hash);
        body.set_block_body_size(commitment.size);
        let header = Header::new(body, *seed.header().signature());
        let raw = parts.try_into_block(&header, &history).unwrap();
        assert_eq!(raw.decode_header().unwrap(), header);
        let block = raw.decode().unwrap();
        assert_eq!(block.body_hash(), commitment.hash);
        assert_eq!(block.body_len(), u64::from(commitment.size));
        assert_eq!(ids, transactions.each_ref().map(Transaction::tx_id));
        let Block::Dijkstra(block) = block else { panic!("expected a Dijkstra block") };
        assert_eq!(block.transactions(), transactions);
    }

    #[test]
    fn empty_body_matches_the_builder_at_each_version() {
        for version in [PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            let mut constraints = BlockBuilderConstraints::unlimited();
            constraints.protocol_version = version;
            let (parts, ids) = BlockBodyBuilder::new(&constraints).finalize().unwrap();
            assert!(ids.is_empty());
            assert_eq!(parts, BlockBodyParts::empty(version));
        }
    }

    #[test]
    fn finalize_preserves_the_original_auxiliary_data_size() {
        // An indefinite metadata map can be decoded into the same value as a definite map. The
        // auxiliary-data bytes are committed by the transaction body, so re-serialization must
        // preserve the original encoding.
        let auxiliary_data: AuxiliaryData =
            [0xbf, 0xff].decode_versioned_default_no_leftovers().expect("indefinite metadata map");
        assert_eq!(auxiliary_data.encode(), [0xbf, 0xff]);
        let transaction = Transaction { auxiliary_data: Some(auxiliary_data), ..default_transaction() };
        let constraints = BlockBuilderConstraints::unlimited();
        let mut builder = BlockBodyBuilder::new(&constraints);

        assert!(builder.try_push(&transaction).unwrap());
        let parts = builder.finalize().expect("original auxiliary data encoding is preserved").0;
        assert_eq!(parts.commitment().size, BlockBodyParts::EMPTY_SIZE + transaction.body.len() as u32 + 1 + 1 + 2);
    }

    #[test]
    fn try_push_returns_false_when_reference_script_limit_is_reached() {
        let mut transaction = default_transaction();
        transaction.body.fee = 1_000_000_000;
        let mut constraints = BlockBuilderConstraints::from(&*PREPROD_DEFAULT_PROTOCOL_PARAMETERS);
        let estimated = constraints.ref_scripts_size_upper_bound(&transaction);
        constraints.max_ref_scripts_size = u32::try_from(estimated - 1).unwrap();
        let mut builder = BlockBodyBuilder::new(&constraints);
        let initial_size = builder.serialization_size();

        assert!(!builder.try_push(&transaction).unwrap());

        assert_eq!(builder.serialization_size(), initial_size);
        assert_eq!(builder.ref_scripts_size(), 0);
        builder.finalize().expect("unchanged builder remains valid");
    }

    #[test]
    fn finalize_rejects_an_inconsistent_tracked_size() {
        let constraints = BlockBuilderConstraints::unlimited();
        let mut builder = BlockBodyBuilder::new(&constraints);
        builder.sizes_mut().serialization += 1;

        assert!(matches!(builder.finalize(), Err(BlockBodyBuilderError::SizeMismatch { .. })));
    }

    #[test]
    fn finalize_commitment_matches_the_indefinite_body_encoding() {
        let parts = BlockBodyParts::empty(PROTOCOL_VERSION_11);
        let commitment = parts.commitment();
        let mut header = run_strategy(any::<Header>());
        header.body_mut().set_block_body_hash(commitment.hash);
        header.body_mut().set_block_body_size(commitment.size);

        let raw = parts.try_into_block(&header, &EraHistory::default()).expect("matching commitment");
        let block = raw.decode().expect("spliced block");
        assert_eq!(block.body_hash(), commitment.hash);
        assert_eq!(block.body_len(), commitment.size as u64);
        assert_eq!(block.transaction_bodies().len(), 0);
    }

    #[test]
    fn try_into_block_rejects_a_header_with_a_different_commitment() {
        let parts = BlockBodyParts::empty(PROTOCOL_VERSION_11);
        let header = run_strategy(any::<Header>());
        assert!(parts.try_into_block(&header, &EraHistory::default()).is_err());
    }

    fn default_transaction() -> Transaction {
        let body = TransactionBody::new(
            std::iter::empty::<crate::TransactionInput>(),
            std::iter::empty::<crate::MemoizedTransactionOutput>(),
            0,
        );
        let witnesses = WitnessSet::default();
        let protocol_version = protocol_version::DEFAULT;
        let witness_size = witnesses.encode_versioned(&protocol_version).len();
        Transaction {
            body,
            witnesses: WithSize::new(witnesses, witness_size),
            is_expected_valid: true,
            auxiliary_data: None,
        }
    }

    fn transaction_with_ex_units() -> Transaction {
        let protocol_version = protocol_version::DEFAULT;
        let redeemers: Redeemers = [0x81, 0x84, 0x00, 0x00, 0x00, 0x82, 0x07, 0x0b]
            .decode_versioned_no_leftovers(&protocol_version)
            .expect("valid redeemer");
        let witnesses = WitnessSet { redeemer: Some(redeemers), ..WitnessSet::default() };
        let witness_size = witnesses.encode_versioned(&protocol_version).len();
        Transaction { witnesses: WithSize::new(witnesses, witness_size), ..default_transaction() }
    }
}
