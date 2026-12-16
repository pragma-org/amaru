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
    EraName, HasEra, HasTransactionId, Transaction, TransactionBody, TransactionId, cbor, cbor::WithOriginalBytes,
};

/// A transaction paired with an era.
///
/// A transaction decoded from a peer carries the era of the peer.
///
/// We use `translate_to` to move it to the current era of the chain.
/// The body and the witnesses keep their original bytes, so the transaction id and the script
/// hashes do not change.
///
/// However we add an `is_valid` field which is always == true to make the transaction a Conway transaction.
/// A peer can therefore always decode what we relay, whatever the era of the transaction was.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MempoolTransaction {
    era: EraName,
    tx: WithOriginalBytes<Transaction>,
}

impl MempoolTransaction {
    pub fn new(era: EraName, tx: WithOriginalBytes<Transaction>) -> Self {
        Self { era, tx }
    }

    /// Read a transaction that arrives without an era, for example from a local client, and
    /// translate it to the given era.
    pub fn from_untagged_bytes(bytes: &[u8], era: EraName) -> Result<Self, cbor::decode::Error> {
        let source = if has_validity_flag(bytes)? { era } else { EraName::Mary };
        Self::from_tagged_bytes(source, bytes)?.translate_to(era)
    }

    /// Read a transaction created in the given era.
    fn from_tagged_bytes(era: EraName, bytes: &[u8]) -> Result<Self, cbor::decode::Error> {
        check_transaction_shape(era, bytes)?;
        Ok(Self::new(era, cbor::from_cbor_no_leftovers_with(bytes, &mut ())?))
    }

    /// Translate the transaction to a later (or the same) era.
    ///
    /// A transaction from before Alonzo gets the `is_valid` field that later eras expect.
    pub fn translate_to(self, era: EraName) -> Result<Self, cbor::decode::Error> {
        if self.era > era {
            return Err(cbor::decode::Error::message(format!(
                "cannot translate a {} transaction to the earlier {era} era",
                self.era
            )));
        }
        if self.era < EraName::Alonzo && era >= EraName::Alonzo {
            let bytes = add_validity_flag(self.tx.as_bytes())?;
            return Ok(Self::new(era, cbor::from_cbor_no_leftovers_with(&bytes, &mut ())?));
        }
        Ok(Self { era, ..self })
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

impl Transaction {
    /// Tag this transaction with the era it was created in. The original bytes are the canonical encoding.
    pub fn in_era(self, era: EraName) -> MempoolTransaction {
        MempoolTransaction::new(era, self.into())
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

impl<C> cbor::Encode<C> for MempoolTransaction {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut C,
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
        MempoolTransaction::from_tagged_bytes(era, bytes)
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

/// Make sure that a transaction has the shape of the era it is tagged with: `[body, witnesses, auxiliary_data]`
/// before Alonzo, and `[body, witnesses, is_valid, auxiliary_data]` from Alonzo on.
fn check_transaction_shape(era: EraName, bytes: &[u8]) -> Result<(), cbor::decode::Error> {
    let expected = era >= EraName::Alonzo;
    if has_validity_flag(bytes)? == expected {
        Ok(())
    } else if expected {
        Err(cbor::decode::Error::message(format!("a {era} transaction must have an `is_valid` element")))
    } else {
        Err(cbor::decode::Error::message(format!("a {era} transaction must not have an `is_valid` element")))
    }
}

/// Return true if the transaction has an `is_valid` element after its witnesses.
///
/// This looks at the elements, and not at the length of the array, because the array can have an
/// indefinite length.
fn has_validity_flag(bytes: &[u8]) -> Result<bool, cbor::decode::Error> {
    let mut d = cbor::Decoder::new(bytes);
    d.array()?;
    d.skip()?; // body
    d.skip()?; // witnesses
    Ok(d.datatype()? == cbor::data::Type::Bool)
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
        let id = d.decode()?;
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
