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
    BytesExt, EraName, HasEra, HasTransactionId, Transaction, TransactionBody, TransactionId, cbor,
    cbor::{DecoderExt, WithOriginalBytes},
};

/// A transaction paired with its wire era. Translation from a pre-Alonzo era inserts
/// `is_valid = true` while preserving the original body, witnesses and auxiliary data.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MempoolTransaction {
    era: EraName,
    tx: WithOriginalBytes<Transaction>,
}

impl MempoolTransaction {
    pub fn new(era: EraName, tx: WithOriginalBytes<Transaction>) -> Self {
        Self { era, tx }
    }

    /// Local submissions use the current era. Peers supply an era tag with each transaction.
    pub fn from_bytes(bytes: &[u8], era: EraName) -> Result<Self, cbor::decode::Error> {
        Ok(Self::new(era, bytes.decode_versioned_no_leftovers(&era.transaction_protocol_version())?))
    }

    /// Translate the transaction to a later (or the same) era.
    ///
    /// A transaction from before Alonzo gets the `is_valid` field that later eras expect.
    pub fn translate_to(self, current_era: EraName) -> Result<Self, cbor::decode::Error> {
        if self.era > current_era {
            return Err(cbor::decode::Error::message(format!(
                "cannot translate a {} transaction to the earlier {current_era} era",
                self.era
            )));
        }
        if self.era == current_era {
            return Ok(self);
        }
        let source = self.era.transaction_protocol_version();
        let target = current_era.transaction_protocol_version();
        if !source.requires_transaction_validity_flag() && target.requires_transaction_validity_flag() {
            return Self::from_bytes(&add_validity_flag(self.tx.as_bytes())?, current_era);
        }
        // Even when the shape is unchanged, the target may enforce stricter rules, e.g. for pointer addresses.
        Self::from_bytes(self.tx.as_bytes(), current_era)
    }

    /// The era the transaction was created in.
    pub fn era(&self) -> EraName {
        self.era
    }

    /// The transaction id, tagged with the era of the transaction.
    pub fn mempool_transaction_id(&self) -> MempoolTransactionId {
        MempoolTransactionId { era: self.era, id: self.tx_id() }
    }

    /// The id of the transaction, which does not depend on its era.
    pub fn tx_id(&self) -> TransactionId {
        self.tx.tx_id()
    }

    /// The body of the transaction.
    pub fn body(&self) -> &TransactionBody {
        &self.tx.body
    }

    /// The transaction, without its era.
    pub fn transaction(&self) -> &Transaction {
        &self.tx
    }

    /// The size in bytes of the transaction alone, as it was received.
    pub fn size_bytes(&self) -> usize {
        self.tx.len()
    }

    /// Drop the era and the original bytes.
    pub fn into_inner(self) -> Transaction {
        self.tx.into_inner()
    }

    /// Drop the era, and keep the original bytes.
    pub fn into_parts(self) -> (EraName, WithOriginalBytes<Transaction>) {
        (self.era, self.tx)
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Transaction {
    /// Encode a transaction built in memory using the rules for the given era.
    pub fn in_era(self, era: EraName) -> MempoolTransaction {
        let mut version = era.transaction_protocol_version();
        MempoolTransaction::new(era, WithOriginalBytes::new_with(self, &mut version))
    }
}

/// Tests build transactions without caring for their era, and use the current one.
#[cfg(any(test, feature = "test-utils"))]
impl From<Transaction> for MempoolTransaction {
    fn from(tx: Transaction) -> Self {
        tx.in_era(EraName::Conway)
    }
}

impl HasEra for MempoolTransaction {
    fn era(&self) -> EraName {
        self.era
    }
}

impl HasTransactionId for MempoolTransaction {
    fn tx_id(&self) -> TransactionId {
        MempoolTransaction::tx_id(self)
    }
}

/// The original bytes of the transaction alone, without the era.
impl AsRef<[u8]> for MempoolTransaction {
    fn as_ref(&self) -> &[u8] {
        self.tx.as_bytes()
    }
}

impl cbor::Encode<()> for MempoolTransaction {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut (),
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?.u16(self.era.header_variant() as u16)?.tag(cbor::IanaTag::Cbor)?.bytes(self.tx.as_bytes())?;
        Ok(())
    }
}

impl<'b> cbor::Decode<'b, ()> for MempoolTransaction {
    fn decode(d: &mut cbor::Decoder<'b>, _ctx: &mut ()) -> Result<Self, cbor::decode::Error> {
        let era = decode_era_tag(d)?;
        let tag = d.tag()?;
        if tag != cbor::IanaTag::Cbor.tag() {
            return Err(cbor::decode::Error::message(format!(
                "unexpected tag for txsubmission transaction: expected {}, got {}",
                cbor::IanaTag::Cbor.tag(),
                tag
            )));
        }
        // Conformance: the Haskell node unwraps CBOR-in-CBOR with cborg's `decodeBytes`,
        // which rejects indefinite-length byte strings, so we reject them too.
        #[allow(clippy::disallowed_methods)]
        let bytes = d.bytes()?;
        MempoolTransaction::from_bytes(bytes, era)
    }
}

/// Turn `[body, witnesses, auxiliary_data]` into `[body, witnesses, true, auxiliary_data]`, keeping the
/// bytes of each element as they are.
fn add_validity_flag(bytes: &[u8]) -> Result<Vec<u8>, cbor::decode::Error> {
    let mut d = cbor::Decoder::new(bytes);
    let indefinite = d.array()?.is_none();
    let body_start = d.position();
    d.skip()?;
    d.skip()?;
    let witnesses_end = d.position();
    d.skip()?;
    let auxiliary_data_end = d.position();
    debug_assert!(!indefinite || bytes.get(auxiliary_data_end) == Some(&0xff));
    Ok([&[0x84][..], &bytes[body_start..witnesses_end], &[0xf5], &bytes[witnesses_end..auxiliary_data_end]].concat())
}

/// A transaction id paired with the era it was created in. Encoded on the wire as
/// `[era_index, tx_id]`, matching the Haskell hard-fork combinator's `GenTxId` shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct MempoolTransactionId {
    pub era: EraName,
    pub id: TransactionId,
}

impl cbor::Encode<()> for MempoolTransactionId {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut (),
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?.u16(self.era.header_variant() as u16)?.encode(self.id)?;
        Ok(())
    }
}

impl<'b> cbor::Decode<'b, ()> for MempoolTransactionId {
    fn decode(d: &mut cbor::Decoder<'b>, _ctx: &mut ()) -> Result<Self, cbor::decode::Error> {
        let era = decode_era_tag(d)?;
        let id = d.decode_versioned(&era.transaction_protocol_version())?;
        Ok(MempoolTransactionId { era, id })
    }
}

/// Decode the `[era_index, _]` prefix of a transaction or a transaction id on the wire, and return the era.
/// Leaves the decoder positioned at the inner payload of the 2-element array.
///
/// Shelley to Conway are accepted, because the ledger decides whether a transaction from an older era
/// is still valid. Byron uses a different wire format, and Dijkstra is not yet supported.
pub fn decode_era_tag(d: &mut cbor::Decoder<'_>) -> Result<EraName, cbor::decode::Error> {
    let len = d.array()?;
    cbor::check_tagged_array_length(0, len, 2)?;
    let variant: u8 = d.u16()?.try_into().map_err(|_| cbor::decode::Error::message("invalid txsubmission era tag"))?;
    let era_name = EraName::from_header_variant(variant).map_err(|e| cbor::decode::Error::message(format!("{e}")))?;
    match era_name {
        EraName::Byron | EraName::Dijkstra => {
            Err(cbor::decode::Error::message(format!("unsupported era tag {variant}: {era_name} is not supported")))
        }
        EraName::Shelley | EraName::Allegra | EraName::Mary | EraName::Alonzo | EraName::Babbage | EraName::Conway => {
            Ok(era_name)
        }
    }
}
