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

use crate::{
    AuxiliaryData, Certificates, Collateral, Hash, Hasher, Lovelace, MemoizedTransactionOutput, Mint, Network,
    NonEmptyBytes, PositiveCoin, Proposals, ProtocolVersion, ReferenceInputs, RequiredSigners, Set, Slot,
    TransactionInput, ValidityInterval, VotingProcedures, Withdrawals, cbor,
};

/// A multi-era transaction body. This type is meant to represent all transaction body in eras that
/// we may encounter.
///
///
// NOTE: Obsolete fields from previous eras:
//
// 6: governance updates, prior to Conway.
// 10: has somewhat never existed, or existed but was removed without having been used.
// 12: same
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TransactionBody {
    hash: Hash<{ TransactionBody::HASH_SIZE }>,

    original_bytes: NonEmptyBytes,

    pub inputs: Set<TransactionInput>,

    pub outputs: Vec<MemoizedTransactionOutput>,

    pub fee: Lovelace,

    pub validity_interval_end: Option<Slot>,

    pub certificates: Option<Certificates>,

    pub withdrawals: Option<Withdrawals>,

    pub auxiliary_data_hash: Option<Hash<{ AuxiliaryData::HASH_SIZE }>>,

    pub validity_interval_start: Option<Slot>,

    pub mint: Option<Mint>,

    pub script_data_hash: Option<Hash<32>>,

    pub collateral: Option<Collateral>,

    pub required_signers: Option<RequiredSigners>,

    pub network: Option<Network>,

    pub collateral_return: Option<Box<MemoizedTransactionOutput>>,

    pub total_collateral: Option<Lovelace>,

    pub reference_inputs: Option<ReferenceInputs>,

    pub votes: Option<VotingProcedures>,

    pub proposals: Option<Proposals>,

    pub treasury_value: Option<Lovelace>,

    pub donation: Option<PositiveCoin>,
}

#[derive(Default)]
struct OptionalFields {
    validity_interval_end: Option<Slot>,
    certificates: Option<Certificates>,
    withdrawals: Option<Withdrawals>,
    auxiliary_data_hash: Option<Hash<{ AuxiliaryData::HASH_SIZE }>>,
    validity_interval_start: Option<Slot>,
    mint: Option<Mint>,
    script_data_hash: Option<Hash<32>>,
    collateral: Option<Collateral>,
    required_signers: Option<RequiredSigners>,
    network: Option<Network>,
    collateral_return: Option<Box<MemoizedTransactionOutput>>,
    total_collateral: Option<Lovelace>,
    reference_inputs: Option<ReferenceInputs>,
    votes: Option<VotingProcedures>,
    proposals: Option<Proposals>,
    treasury_value: Option<Lovelace>,
    donation: Option<PositiveCoin>,
}

impl TransactionBody {
    // Hash digest size, in bytes.
    pub const HASH_SIZE: usize = 32;

    /// The original id (i.e. blake2b-256 hash digest) of the transaction body. Note that the hash
    /// computed from the original bytes and memoized; it is not re-computed from re-serialised
    /// data.
    pub fn id(&self) -> Hash<{ Self::HASH_SIZE }> {
        self.hash
    }

    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        self.original_bytes.len().get() as u64
    }

    pub fn validity_interval(&self) -> ValidityInterval {
        ValidityInterval::new(self.validity_interval_start, self.validity_interval_end)
    }

    /// Build a test transaction with the same original bytes and ID as a decoded body.
    #[cfg(any(test, feature = "test-utils"))]
    #[expect(clippy::expect_used)]
    pub fn new(
        inputs: impl IntoIterator<Item = TransactionInput>,
        outputs: impl IntoIterator<Item = MemoizedTransactionOutput>,
        fee: Lovelace,
    ) -> Self {
        use crate::cbor::EncoderExt;

        let inputs = inputs.into_iter().collect::<Set<_>>();
        let outputs = outputs.into_iter().collect::<Vec<_>>();
        let mut encoder = cbor::Encoder::new(Vec::new());
        let storage = cbor::Storage;
        encoder
            .begin_map()
            .and_then(|e| e.u8(0)?.encode_stored(&inputs, &storage))
            .and_then(|e| e.u8(1)?.encode_stored(&outputs, &storage))
            .and_then(|e| e.u8(2)?.encode_stored(fee, &storage)?.end())
            .expect("encoding a test transaction body into a Vec");
        let original_bytes = NonEmptyBytes::new(encoder.into_writer().into()).expect("a CBOR map is non-empty");
        Self::from_parts(inputs, outputs, fee, OptionalFields::default(), original_bytes)
    }

    fn from_parts(
        inputs: Set<TransactionInput>,
        outputs: Vec<MemoizedTransactionOutput>,
        fee: Lovelace,
        optional: OptionalFields,
        original_bytes: NonEmptyBytes,
    ) -> Self {
        Self {
            hash: Hasher::<{ Self::HASH_SIZE * 8 }>::hash(&original_bytes),
            original_bytes,
            inputs,
            outputs,
            fee,
            validity_interval_end: optional.validity_interval_end,
            certificates: optional.certificates,
            withdrawals: optional.withdrawals,
            auxiliary_data_hash: optional.auxiliary_data_hash,
            validity_interval_start: optional.validity_interval_start,
            mint: optional.mint,
            script_data_hash: optional.script_data_hash,
            collateral: optional.collateral,
            required_signers: optional.required_signers,
            network: optional.network,
            collateral_return: optional.collateral_return,
            total_collateral: optional.total_collateral,
            reference_inputs: optional.reference_inputs,
            votes: optional.votes,
            proposals: optional.proposals,
            treasury_value: optional.treasury_value,
            donation: optional.donation,
        }
    }
}

impl<C> cbor::Encode<C> for TransactionBody {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        // The transaction ID commits to the exact bytes received from the network.
        e.writer_mut().write_all(&self.original_bytes).map_err(cbor::encode::Error::write)
    }
}

// NOTE: Multi-era transaction decoding.
//
// Parsing of transactions must be done according to a specific era, and the exact decoding
// rules may vary per era.
//
// The following decoder assumes Conway as an era since that's all we support at the moment.
// Yet, this means that we will end up rejected perfectly well-formed transactions from other
// eras.
//
// For example, empty but present fields were generally allowed prior to Conway.
//
// Ultimately, we have to suppose multi-era decoders, and promote transactions into a common
// model.
impl<'b> cbor::Decode<'b, ProtocolVersion> for TransactionBody {
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        let mut inputs = None;
        let mut outputs = None;
        let mut fee = None;
        let start = d.position();
        let optional = cbor::heterogeneous_map(
            d,
            OptionalFields::default(),
            |d| d.u64(),
            |d, st, k| {
                match k {
                    0 => blanket(&mut inputs, k, d, version)?,
                    1 => blanket(&mut outputs, k, d, version)?,
                    2 => blanket(&mut fee, k, d, version)?,
                    3 => blanket(&mut st.validity_interval_end, k, d, version)?,
                    4 => blanket(&mut st.certificates, k, d, version)?,
                    5 => blanket(&mut st.withdrawals, k, d, version)?,
                    // 6: governance updates, obsolete in Conway
                    7 => blanket(&mut st.auxiliary_data_hash, k, d, version)?,
                    8 => blanket(&mut st.validity_interval_start, k, d, version)?,
                    // The emptiness a mint may not have is checked by `Mint` itself.
                    9 => blanket(&mut st.mint, k, d, version)?,
                    // 10: there's no 10, has never been used.
                    11 => blanket(&mut st.script_data_hash, k, d, version)?,
                    // 12: there's no 12, has never been used.
                    13 => blanket(&mut st.collateral, k, d, version)?,
                    14 => blanket(&mut st.required_signers, k, d, version)?,
                    15 => blanket(&mut st.network, k, d, version)?,
                    16 => blanket(&mut st.collateral_return, k, d, version)?,
                    17 => blanket(&mut st.total_collateral, k, d, version)?,
                    18 => blanket(&mut st.reference_inputs, k, d, version)?,
                    19 => blanket(&mut st.votes, k, d, version)?,
                    20 => blanket(&mut st.proposals, k, d, version)?,
                    21 => blanket(&mut st.treasury_value, k, d, version)?,
                    22 => blanket(&mut st.donation, k, d, version)?,
                    _ => {
                        let position = d.position();
                        return Err(cbor::decode::Error::message(format!("unrecognised field key: {k}")).at(position));
                    }
                };

                Ok(())
            },
        )?;

        let original_bytes =
            NonEmptyBytes::from_slice(&d.input()[start..d.position()]).map_err(cbor::decode::Error::message)?;
        Ok(Self::from_parts(
            expect_field(inputs, 0, "inputs")?,
            expect_field(outputs, 1, "outputs")?,
            expect_field(fee, 2, "fee")?,
            optional,
            original_bytes,
        ))
    }
}

fn blanket<'d, C, T>(
    field: &mut Option<T>,
    k: u64,
    d: &mut cbor::Decoder<'d>,
    ctx: &mut C,
) -> Result<(), cbor::decode::Error>
where
    T: cbor::Decode<'d, C>,
{
    if field.is_some() {
        return Err(cbor::decode::Error::message(format!("duplicate field entry with key {k}")));
    }

    *field = Some(d.decode_with(ctx)?);

    Ok(())
}

fn expect_field<T>(decoded: Option<T>, key: u64, name: &str) -> Result<T, cbor::decode::Error> {
    decoded.ok_or(cbor::decode::Error::message(format!("missing expected field '{name}' at key {key}")))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use test_case::test_case;

    use super::TransactionBody;
    use crate::{
        BytesExt, Collateral, PROTOCOL_VERSION_11, ReferenceInputs, RequiredSigners, ToVersionedCbor, Transaction,
        cardano::{network_block::PREPROD_BLOCK_70175999, value::any_mint},
        cbor,
        cbor::EncoderExt,
        hash,
    };

    #[test]
    fn rejects_unknown_network_id() {
        let body = [0xa4, 0x00, 0x80, 0x01, 0x80, 0x02, 0x00, 0x0f, 0x02];
        let error = body.decode_versioned_no_leftovers::<TransactionBody>(&PROTOCOL_VERSION_11).unwrap_err();
        assert!(error.is_unknown_variant());
        assert_eq!(error.position(), Some(8));
    }

    proptest! {
        #[test]
        fn decodes_optional_transaction_fields(
            mint in any_mint(),
            collateral in any::<Collateral>(),
            signers in any::<RequiredSigners>(),
            references in any::<ReferenceInputs>(),
        ) {
            let mut e = cbor::Encoder::new(Vec::new());
            e.map(7)?.u8(0)?.array(0)?.u8(1)?.array(0)?.u8(2)?.u8(42)?;
            e.u8(9)?.encode_stored_default(&mint)?;
            e.u8(13)?.encode_stored_default(&collateral)?;
            e.u8(14)?.encode_stored_default(&signers)?;
            e.u8(18)?.encode_stored_default(&references)?;

            let body: TransactionBody = e.into_writer().decode_versioned_no_leftovers(&PROTOCOL_VERSION_11)?;
            prop_assert_eq!(body.mint, Some(mint));
            prop_assert_eq!(body.collateral, Some(collateral));
            prop_assert_eq!(body.required_signers, Some(signers));
            prop_assert_eq!(body.reference_inputs, Some(references));
        }
    }

    #[test]
    fn body_id_matches_on_chain_hash() {
        let block = PREPROD_BLOCK_70175999.decode_block().unwrap();
        let (_, tx) = block.into_iter().next().unwrap();
        assert_eq!(tx.body.id(), hash!("43f396b0d5c55e34b507cfe9964672586370cc09912a4790488fba4079f96429"));
    }

    #[test]
    fn body_id_preserved_through_cbor_roundtrip() {
        let block = PREPROD_BLOCK_70175999.decode_block().unwrap();
        let (_, tx) = block.into_iter().next().unwrap();
        let round_tripped: Transaction = tx.encode_versioned_default().decode_versioned_default_no_leftovers().unwrap();
        assert_eq!(round_tripped.body.id(), tx.body.id());
    }

    macro_rules! fixture {
        // Allowed eras
        ("conway", $id:expr) => { fixture!(@inner "conway", $id) };

        // Catch-all: invalid era
        ($era:literal, $id:expr) => {
            compile_error!(
                "invalid era: expected one of: \"conway\""
            );
        };

        (@inner $era:literal, $id:expr) => {{
            $crate::try_include_cbor!(concat!(
                "cbor.decode/transaction_body/",
                $era,
                "/",
                $id,
                "/sample.cbor",
            ), crate::PROTOCOL_VERSION_11)
        }};
    }

    #[test_case(
        fixture!("conway", "70beb79b18459ff5b826ebeea82ecf566ab79e166ff5749f761ed402ad459466"), 86;
        "simple input -> output payout"
    )]
    #[test_case(
        fixture!("conway", "950bde838976daf2f0019ac6cc5a995e86d99f5ff1b2ffddaaa9ef44b558e4db"), 48;
        "present but empty inputs set"
    )]
    #[test_case(
        fixture!("conway", "ab17a2693346d625ea9afd9bdb9f9b357e60533b3e4cb7576e2c117b94d1c180"), 49;
        "present but empty outputs set"
    )]
    #[test_case(
        fixture!("conway", "c20c7e395ef81d8a6172510408446afc240d533bff18f9dca905e78187c2bcd8"), 80;
        "null fee"
    )]
    fn decode_wellformed(result: Result<TransactionBody, cbor::decode::Error>, expected_size: u64) {
        match result {
            Err(err) => panic!("{err}"),
            Ok(body) => assert_eq!(body.len(), expected_size),
        }
    }

    #[test_case(
        fixture!("conway", "d36a2619a672494604e11bb447cbcf5231e9f2ba25c2169177edc941bd50ad6c"),
        "decode error: missing expected field 'inputs' at key 0";
        "empty body"
    )]
    #[test_case(
        fixture!("conway", "b563891d222561e435b475632a3bdcca58cc3c8ec80ab6b51e0a5c96b6a35e1b"),
        "decode error: missing expected field 'outputs' at key 1";
        "missing outputs"
    )]
    #[test_case(
        fixture!("conway", "9d34025191e23c5996e20c2c0d1718f5cb1d9c4a37a5cb153cbd03c66b59128f"),
        "decode error: missing expected field 'fee' at key 2";
        "missing fee"
    )]
    #[test_case(
        fixture!("conway", "c5f2d5b7e9b8f615c52296e04b3050cf35ad4e8a457a25adaeb2a933de1bf624"),
        "decode error at position 81: empty set when expecting at least one element";
        "empty certificates"
    )]
    #[test_case(
        fixture!("conway", "3b5478c6446496b6ff71c738c83fbf251841dd45cda074b0ac935b1428a52f66"),
        "unexpected type map at position 81: expected array";
        "malformed certificates"
    )]
    #[test_case(
        fixture!("conway", "5123113da4c8e2829748dbcd913ac69f572516836731810c2fc1f8b86351bfee"),
        "decode error at position 87: empty map when expecting at least one key/value pair";
        "empty votes"
    )]
    #[test_case(
        fixture!("conway", "6c6596eda4e61f6f294b522c17f3c9fb6fbddcfac0e55af88ddc96747b3e0478"),
        "unexpected type array at position 87: expected map";
        "malformed votes"
    )]
    #[test_case(
        fixture!("conway", "402a8a9024d4160928e574c73aa66c66d92f9856c3fa2392242f7a92b8e9c347"),
        "decode error at position 81: a mint must carry at least one policy";
        "empty mint"
    )]
    #[test_case(
        fixture!("conway", "48d5440656ceefda1ac25506dcd175e77a486113733a89e48a5a2f401d2cbfda"),
        "decode error at position 87: empty set when expecting at least one element";
        "empty collateral inputs"
    )]
    #[test_case(
        fixture!("conway", "5cbed05f218d893dac6d9af847aa7429576019a1314b633e3fde55cb74e43be1"),
        "decode error at position 87: empty set when expecting at least one element";
        "empty required signers"
    )]
    #[test_case(
        fixture!("conway", "71d780bdcc0cf8d1a8dafc6641797d46f1be835be6dd63b2b4bb5651df808d79"),
        "decode error at position 81: empty map when expecting at least one key/value pair";
        "empty withdrawals"
    )]
    #[test_case(
        fixture!("conway", "477981b76e218802d5ce8c673abefe0b4031f09b0be5283a5b577ca109671771"),
        "decode error at position 87: empty set when expecting at least one element";
        "empty proposals"
    )]
    #[test_case(
        fixture!("conway", "675954a2fe5ad3638a360902a4c7307a598d6e13b977279df640a663023c14bd"),
        "decode error: decoding 0 as PositiveCoin";
        "null donation"
    )]
    #[test_case(
        fixture!("conway", "5280ac2b10897dd26c9d7377ae681a6ea1dc3eec197563ab5bf3ab7907e0e709"),
        "decode error: duplicate field entry with key 2";
        "duplicate fields keys"
    )]
    #[test_case(
        fixture!("conway", "a3e7c38f1afd5e47633610b2d477c567ee7b3f5cae32bec1116d47f8da769d6e"),
        "decode error at position 2: found duplicate elements when converting collection to a set";
        "duplicate inputs"
    )]
    #[test_case(
        fixture!("conway", "5d33de4097498f2b3bd437d37c6018bc84e3e3848a533b44dcfe8cfb7e9baedf"),
        "decode error at position 9: malformed reward account: 0000";
        "malformed reward account in withdrawals"
    )]
    fn decode_malformed(result: Result<TransactionBody, cbor::decode::Error>, expected_error: &str) {
        assert_eq!(result.map_err(|e| e.to_string()), Err(expected_error.to_string()));
    }
}
