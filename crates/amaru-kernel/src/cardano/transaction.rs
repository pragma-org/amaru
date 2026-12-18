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
    AuxiliaryData, ProtocolVersion, TransactionBody, TransactionId, TransactionRef, WitnessSet, cbor,
    cbor::{DecoderExt, EncoderExt, WithSize},
};

// TODO:
//
// Think about what public API we wanna expose. Exposing
// all fields an internals doesn't sound like a good idea and will likely break people's code
// (including ours) over time.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Transaction {
    pub body: TransactionBody,
    pub witnesses: WithSize<WitnessSet>,
    pub is_expected_valid: bool,
    pub auxiliary_data: Option<AuxiliaryData>,
}

impl Transaction {
    pub fn new(
        body: TransactionBody,
        witnesses: WithSize<WitnessSet>,
        is_expected_valid: bool,
        auxiliary_data: Option<AuxiliaryData>,
    ) -> Self {
        Self { body, witnesses, is_expected_valid, auxiliary_data }
    }

    pub fn body(&self) -> &TransactionBody {
        &self.body
    }

    pub fn witnesses(&self) -> WithSize<&WitnessSet> {
        self.witnesses.as_ref()
    }

    pub fn auxiliary_data(&self) -> Option<&AuxiliaryData> {
        self.auxiliary_data.as_ref()
    }

    pub fn is_expected_valid(&self) -> bool {
        self.is_expected_valid
    }

    #[expect(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        TransactionRef {
            body: &self.body,
            auxiliary_data: self.auxiliary_data.as_ref(),
            witnesses: self.witnesses.as_ref(),
            is_expected_valid: self.is_expected_valid,
        }
        .len()
    }
}

/// A transaction as it appears in a Dijkstra block: `[body, witnesses, auxiliary_data / nil, is_valid]`.
///
/// The block producer sets the trailing `is_valid` flag, which is why it comes after the fields supplied by the
/// transaction author. [`Transaction`] keeps the order used for submitted transactions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockTransaction(pub Transaction);

impl cbor::Encode<ProtocolVersion> for BlockTransaction {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut ProtocolVersion,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        encode_block_transaction(&self.0, e, ctx)
    }
}

/// Write a transaction in the layout of a Dijkstra block, without taking ownership of it.
pub(crate) fn encode_block_transaction<W: cbor::encode::Write>(
    transaction: &Transaction,
    e: &mut cbor::Encoder<W>,
    ctx: &mut ProtocolVersion,
) -> Result<(), cbor::encode::Error<W::Error>> {
    let Transaction { body, witnesses, is_expected_valid, auxiliary_data } = transaction;
    e.array(4)?;
    e.encode(body)?;
    e.encode_versioned(witnesses, ctx)?;
    match auxiliary_data {
        Some(auxiliary_data) => e.encode(auxiliary_data)?,
        None => e.null()?,
    };
    e.bool(*is_expected_valid)?;
    Ok(())
}

impl<'d> cbor::decode::Decode<'d, ProtocolVersion> for BlockTransaction {
    fn decode(d: &mut cbor::Decoder<'d>, ctx: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(4)?;
            Ok(Self(Transaction {
                body: d.decode_versioned(ctx)?,
                witnesses: d.decode_versioned(ctx)?,
                auxiliary_data: d.decode_versioned(ctx)?,
                is_expected_valid: d.decode_versioned(ctx)?,
            }))
        })
    }
}

// NOTE: Do not macro-derive the CBOR instances.
//
// minicbor omits a trailing 'None' Option when serialising an array, whereas the CDDL
// explicitly requires the auxiliary_data slot to always be present as a null marker.
impl cbor::Encode<ProtocolVersion> for Transaction {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        version: &mut ProtocolVersion,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        let has_validity_flag = version.requires_transaction_validity_flag();
        e.array(if has_validity_flag { 4 } else { 3 })?;
        e.encode(&self.body)?;
        e.encode_versioned(&self.witnesses, version)?;
        if has_validity_flag {
            e.encode_versioned(self.is_expected_valid, version)?;
        }
        match &self.auxiliary_data {
            Some(auxiliary_data) => e.encode(auxiliary_data)?,
            None => e.null()?,
        };
        Ok(())
    }
}

impl<'d> cbor::decode::Decode<'d, ProtocolVersion> for Transaction {
    fn decode(d: &mut cbor::Decoder<'d>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            let has_validity_flag = version.requires_transaction_validity_flag();
            assert_len(if has_validity_flag { 4 } else { 3 })?;
            let body = d.decode_versioned(version)?;
            let witnesses = d.decode_versioned(version)?;
            let is_expected_valid = if has_validity_flag { d.decode_versioned(version)? } else { true };
            let auxiliary_data = d.decode_versioned(version)?;
            Ok(Self { body, witnesses, is_expected_valid, auxiliary_data })
        })
    }
}

impl Transaction {
    pub fn tx_id(&self) -> TransactionId {
        TransactionId::new(self.body.id())
    }

    pub fn tx_ref(&self) -> TransactionRef<'_> {
        TransactionRef {
            body: &self.body,
            witnesses: self.witnesses.as_ref(),
            is_expected_valid: self.is_expected_valid,
            auxiliary_data: self.auxiliary_data.as_ref(),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        BytesExt, PROTOCOL_VERSION_11, ToVersionedCbor, Transaction, include_cbor,
        protocol_version::{PROTOCOL_VERSION_4 as MARY, PROTOCOL_VERSION_5 as ALONZO},
    };

    #[test]
    fn validity_flag_is_required_from_alonzo() {
        // Empty inputs, outputs and witnesses, zero fee and no auxiliary data.
        let mary = hex::decode("83a3008001800200a0f6").unwrap();
        let alonzo = hex::decode("84a3008001800200a0f4f6").unwrap();
        let indefinite = |bytes: &[u8]| [&[0x9f], &bytes[1..], &[0xff]].concat();

        for bytes in [&mary, &indefinite(&mary)] {
            let tx: Transaction = bytes.decode_versioned_no_leftovers(&MARY).unwrap();
            assert!(tx.is_expected_valid);
            assert_eq!(tx.encode_versioned(&MARY), mary);
            assert!(bytes.decode_versioned_no_leftovers::<Transaction>(&ALONZO).is_err());
        }
        for bytes in [&alonzo, &indefinite(&alonzo)] {
            let tx: Transaction = bytes.decode_versioned_no_leftovers(&ALONZO).unwrap();
            assert!(!tx.is_expected_valid);
            assert_eq!(tx.encode_versioned(&ALONZO), alonzo);
            assert!(bytes.decode_versioned_no_leftovers::<Transaction>(&MARY).is_err());
        }
    }

    #[test]
    fn size_without_reencoding() {
        // A transaction constructed using Eternl, whose choice of encoding differs in a few aspects
        // (indefinite vs definite, ...). So it's a good candidate for size/re-encoding validations.
        let transaction: Transaction = include_cbor!(
            "transaction.len/99949da314af224cff611d22feece9e6f150ad232f6b421e9294c74aae0d5d81.cbor",
            crate::PROTOCOL_VERSION_11
        );
        assert_eq!(transaction.len(), 293);
        assert_eq!(transaction.encode_versioned(&PROTOCOL_VERSION_11).len(), 294);
    }
}
