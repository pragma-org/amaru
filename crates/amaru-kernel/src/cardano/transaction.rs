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
    AuxiliaryData, TransactionBody, TransactionId, TransactionRef, WitnessSet, cbor,
    cbor::{WithOriginalBytes, WithSize},
    protocol_version,
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Transaction {
    body: TransactionBody,
    witnesses: WithSize<WitnessSet>,
    is_expected_valid: bool,
    auxiliary_data: Option<AuxiliaryData>,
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

    #[expect(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        TransactionRef {
            body: &self.body,
            witnesses: self.witnesses.as_ref(),
            is_expected_valid: self.is_expected_valid,
            auxiliary_data: self.auxiliary_data.as_ref(),
        }
        .len()
    }

    pub fn body(&self) -> &TransactionBody {
        &self.body
    }

    pub fn body_mut(&mut self) -> &mut TransactionBody {
        &mut self.body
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

    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_body(mut self, body: TransactionBody) -> Self {
        self.body = body;
        self
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_witnesses(mut self, witnesses: WithSize<WitnessSet>) -> Self {
        self.witnesses = witnesses;
        self
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_auxiliary_data(mut self, auxiliary_data: AuxiliaryData) -> Self {
        self.auxiliary_data = Some(auxiliary_data);
        self
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_is_expected_valid(mut self, expected_valid: bool) -> Self {
        self.is_expected_valid = expected_valid;
        self
    }
}

// NOTE: Do not macro-derive the CBOR instances.
//
// minicbor omits a trailing 'None' Option when serialising an array, whereas the CDDL
// explicitly requires the auxiliary_data slot to always be present as a null marker.
impl<C: cbor::HasProtocolVersion> cbor::Encode<C> for Transaction {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(4)?;
        e.encode_with(&self.body, ctx)?;
        e.encode_with(&self.witnesses, ctx)?;
        e.encode_with(self.is_expected_valid, ctx)?;
        match &self.auxiliary_data {
            Some(auxiliary_data) => e.encode_with(auxiliary_data, ctx)?,
            None => e.null()?,
        };
        Ok(())
    }
}

impl<'d, C: cbor::HasProtocolVersion> cbor::decode::Decode<'d, C> for Transaction {
    fn decode(d: &mut cbor::Decoder<'d>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(4)?;
            Ok(Self {
                body: d.decode_with(ctx)?,
                witnesses: d.decode_with(ctx)?,
                is_expected_valid: d.decode_with(ctx)?,
                auxiliary_data: d.decode_with(ctx)?,
            })
        })
    }
}

/// A transaction as it appears in a Dijkstra block: `[body, witnesses, auxiliary_data / nil, is_valid]`.
///
/// The block producer sets the trailing `is_valid` flag, which is why it comes after the fields supplied by the
/// transaction author. [`Transaction`] keeps the order used for submitted transactions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockTransaction(pub Transaction);

impl<C: cbor::HasProtocolVersion> cbor::Encode<C> for BlockTransaction {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        encode_block_transaction(&self.0, e, ctx)
    }
}

/// Write a transaction in the layout of a Dijkstra block, without taking ownership of it.
pub(crate) fn encode_block_transaction<C: cbor::HasProtocolVersion, W: cbor::encode::Write>(
    transaction: &Transaction,
    e: &mut cbor::Encoder<W>,
    ctx: &mut C,
) -> Result<(), cbor::encode::Error<W::Error>> {
    let Transaction { body, witnesses, is_expected_valid, auxiliary_data } = transaction;
    e.array(4)?;
    e.encode_with(body, ctx)?;
    e.encode_with(witnesses, ctx)?;
    match auxiliary_data {
        Some(auxiliary_data) => e.encode_with(auxiliary_data, ctx)?,
        None => e.null()?,
    };
    e.encode_with(is_expected_valid, ctx)?;
    Ok(())
}

impl<'d, C: cbor::HasProtocolVersion> cbor::decode::Decode<'d, C> for BlockTransaction {
    fn decode(d: &mut cbor::Decoder<'d>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(4)?;
            Ok(Self(Transaction {
                body: d.decode_with(ctx)?,
                witnesses: d.decode_with(ctx)?,
                auxiliary_data: d.decode_with(ctx)?,
                is_expected_valid: d.decode_with(ctx)?,
            }))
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

/// A transaction that is submitted or relayed keeps the bytes it is encoded to at the default protocol version.
impl From<Transaction> for WithOriginalBytes<Transaction> {
    fn from(transaction: Transaction) -> Self {
        WithOriginalBytes::new_with(transaction, &mut { protocol_version::DEFAULT })
    }
}

#[cfg(test)]
mod tests {
    use crate::{PROTOCOL_VERSION_11, Transaction, include_cbor, to_versioned_cbor};

    #[test]
    fn size_without_reencoding() {
        // A transaction constructed using Eternl, whose choice of encoding differs in a few aspects
        // (indefinite vs definite, ...). So it's a good candidate for size/re-encoding validations.
        let transaction: Transaction = include_cbor!(
            "transaction.len/99949da314af224cff611d22feece9e6f150ad232f6b421e9294c74aae0d5d81.cbor",
            crate::PROTOCOL_VERSION_11
        );
        assert_eq!(transaction.len(), 293);
        assert_eq!(to_versioned_cbor(&transaction, PROTOCOL_VERSION_11).len(), 294);
    }
}
