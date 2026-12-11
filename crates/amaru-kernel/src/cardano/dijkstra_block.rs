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

use amaru_minicbor_extra::WithSize;

use crate::{
    AuxiliaryData, BlockHeight, BlockTransaction, Bytes, Hash, Hasher, Header, HeaderHash, Point, Slot, Transaction,
    TransactionBody, TransactionIndex, TransactionRef, WitnessSet, cardano::transaction::encode_block_transaction,
    cbor, size::BLOCK_BODY, traits::is_header::IsHeader,
};

/// block =
//   [ header
//   , block_body
//   ]
//
// block_body =
//   [ transactions : [* block_transaction]
//   ]
//
// block_transaction =
//   [transaction_body, transaction_witness_set, auxiliary_data/ nil, bool]
#[derive(Debug, Clone, PartialEq, cbor::Encode)]
#[cbor(context_bound = "crate::cbor::HasProtocolVersion")]
pub struct DijkstraBlock {
    #[cbor(skip)]
    original_body_size: u64,

    #[cbor(skip)]
    original_header_size: u64,

    #[cbor(skip)]
    hash: Hash<BLOCK_BODY>,

    #[n(0)]
    header: Header,

    #[n(1)]
    body: BlockBody,
}

impl DijkstraBlock {
    /// Number of top-level CBOR fields in a serialized block.
    pub const CBOR_FIELD_COUNT: u64 = 2;

    /// Get the hash of the block's body
    pub fn body_hash(&self) -> Hash<BLOCK_BODY> {
        self.hash
    }

    /// Get the size in bytes of the serialised block.
    pub fn body_len(&self) -> u64 {
        self.original_body_size
    }

    /// Get the size in bytes of the serialised block's header
    pub fn header_len(&self) -> u64 {
        self.original_header_size
    }

    pub fn header_hash(&self) -> HeaderHash {
        self.header.hash()
    }

    pub fn parent_hash(&self) -> Option<HeaderHash> {
        self.header.parent_hash()
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    pub fn point(&self) -> Point {
        self.header.point()
    }

    pub fn slot(&self) -> Slot {
        self.header.slot()
    }

    pub fn block_height(&self) -> BlockHeight {
        self.header.block_height()
    }

    pub fn transactions(&self) -> &[Transaction] {
        self.body.transactions.as_slice()
    }

    pub fn transaction_bodies(&self) -> Vec<&TransactionBody> {
        self.transactions().iter().map(Transaction::body).collect()
    }

    pub fn transaction_witnesses(&self) -> Vec<WithSize<&WitnessSet>> {
        self.transactions().iter().map(Transaction::witnesses).collect()
    }

    pub fn auxiliary_data(&self) -> BTreeMap<TransactionIndex, &AuxiliaryData> {
        (0..)
            .zip(self.transactions())
            .filter_map(|(index, transaction)| transaction.auxiliary_data().map(|data| (index, data)))
            .collect()
    }

    pub fn invalid_transactions(&self) -> BTreeSet<TransactionIndex> {
        (0..)
            .zip(self.transactions())
            .filter_map(|(index, transaction)| (!transaction.is_expected_valid()).then_some(index))
            .collect()
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_header(&mut self, header: Header) {
        self.header = header
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn header_mut(&mut self) -> &mut Header {
        &mut self.header
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn clear(&mut self) {
        self.body.clear();
    }

    /// Replace the transactions of the block.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_transactions(&mut self, transactions: Vec<Transaction>) {
        self.body = BlockBody::new(transactions);
    }
}

impl IntoIterator for DijkstraBlock {
    type Item = (TransactionIndex, Transaction);
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        (0..).zip(self.body.transactions).collect::<Vec<_>>().into_iter()
    }
}

impl<'a> IntoIterator for &'a DijkstraBlock {
    type Item = (u16, TransactionRef<'a>);
    type IntoIter = Box<dyn Iterator<Item = Self::Item> + 'a>;

    fn into_iter(self) -> Self::IntoIter {
        Box::new((0u16..).zip(self.transactions()).map(|(i, transaction)| (i, transaction.tx_ref())))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BlockBody {
    transactions: Vec<Transaction>,
    /// This field is unused for now
    leios_certificate: Option<LeiosCertificate>,
    /// This field is unused for now
    peras_certificate: Option<PerasCertificate>,
}

/// The CDDL gives the body exactly three entries, `nil` standing for an absent certificate, whereas the derived
/// decoder accepts fewer entries, and more.
impl<'b, C: cbor::HasProtocolVersion> cbor::Decode<'b, C> for BlockBody {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array_v12(d, ctx, 3, |d, ctx| {
            Ok(Self {
                transactions: decode_transactions(d, ctx)?,
                leios_certificate: d.decode_with(ctx)?,
                peras_certificate: d.decode_with(ctx)?,
            })
        })
    }
}

fn decode_transactions<C: cbor::HasProtocolVersion>(
    d: &mut cbor::Decoder<'_>,
    ctx: &mut C,
) -> Result<Vec<Transaction>, cbor::decode::Error> {
    let transactions: Vec<BlockTransaction> = d.decode_with(ctx)?;
    Ok(transactions.into_iter().map(|BlockTransaction(transaction)| transaction).collect())
}

/// The CDDL requires both certificate slots to be present, with `nil` standing for an absent certificate,
/// whereas the derived encoder leaves out a trailing `None`.
impl<C: cbor::HasProtocolVersion> cbor::Encode<C> for BlockBody {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(3)?;
        e.array(self.transactions.len() as u64)?;
        for transaction in &self.transactions {
            encode_block_transaction(transaction, e, ctx)?;
        }
        match &self.leios_certificate {
            Some(certificate) => e.encode_with(certificate, ctx)?,
            None => e.null()?,
        };
        match &self.peras_certificate {
            Some(certificate) => e.encode_with(certificate, ctx)?,
            None => e.null()?,
        };
        Ok(())
    }
}

/// `[signers, signature]`: a bitfield of the voters, of at most 8192 bytes, and their aggregated 48-byte signature.
#[derive(Debug, Clone, PartialEq, cbor::Encode)]
#[cbor(context_bound = "crate::cbor::HasProtocolVersion")]
struct LeiosCertificate {
    #[n(0)]
    signers: Bytes,
    #[n(1)]
    signature: Bytes,
}

impl LeiosCertificate {
    const MAX_SIGNERS_SIZE: usize = 8192;
    const SIGNATURE_SIZE: usize = 48;
}

impl<'b, C: cbor::HasProtocolVersion> cbor::Decode<'b, C> for LeiosCertificate {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array_v12(d, ctx, 2, |d, ctx| {
            let signers: Bytes = d.decode_with(ctx)?;
            if signers.len() > Self::MAX_SIGNERS_SIZE {
                return Err(cbor::decode::Error::message(format!(
                    "the signers of a Leios certificate have at most {} bytes, not {}",
                    Self::MAX_SIGNERS_SIZE,
                    signers.len()
                )));
            }
            let signature: Bytes = d.decode_with(ctx)?;
            if signature.len() != Self::SIGNATURE_SIZE {
                return Err(cbor::decode::Error::message(format!(
                    "the signature of a Leios certificate has {} bytes, not {}",
                    Self::SIGNATURE_SIZE,
                    signature.len()
                )));
            }
            Ok(Self { signers, signature })
        })
    }
}

#[derive(Debug, Clone, PartialEq, cbor::Encode, cbor::Decode)]
#[cbor(transparent)]
#[cbor(context_bound = "crate::cbor::HasProtocolVersion")]
struct PerasCertificate(#[n(0)] Bytes);

impl BlockBody {
    pub fn new(transactions: Vec<Transaction>) -> Self {
        Self { transactions, leios_certificate: None, peras_certificate: None }
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn clear(&mut self) {
        self.transactions.clear();
    }
}

impl<'b, C: cbor::HasProtocolVersion> cbor::Decode<'b, C> for DijkstraBlock {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(DijkstraBlock::CBOR_FIELD_COUNT)?;

            let (header, header_bytes) = cbor::tee(d, |d| d.decode_with(ctx))?;
            let (body, body_bytes) = cbor::tee(d, |d| d.decode_with::<_, BlockBody>(ctx))?;

            Ok(DijkstraBlock {
                original_body_size: body_bytes.len() as u64,
                original_header_size: header_bytes.len() as u64,
                hash: Hasher::<{ 8 * BLOCK_BODY }>::hash(body_bytes),
                header,
                body,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;
    use crate::{EraName, protocol_version::PROTOCOL_VERSION_12, size::HEADER};

    fn decode_body(bytes: &[u8]) -> Result<BlockBody, cbor::decode::Error> {
        let protocol_version = PROTOCOL_VERSION_12;
        cbor::from_versioned_cbor_no_leftovers(bytes, protocol_version)
    }

    /// `[[], nil, nil]`
    #[test_case("83 80 f6 f6" => matches Ok(_)  ; "three entries")]
    #[test_case("82 80 f6"    => matches Err(_) ; "two entries")]
    #[test_case("84 80 f6 f6 f6" => matches Err(_) ; "four entries")]
    #[test_case("81 80"       => matches Err(_) ; "one entry")]
    fn a_body_has_three_entries(hex: &str) -> Result<BlockBody, cbor::decode::Error> {
        decode_body(&hex::decode(hex.replace(' ', "")).unwrap())
    }

    /// `[[], [signers, signature], nil]`
    #[test_case(0, 48    => matches Ok(_)  ; "no signers and a 48-byte signature")]
    #[test_case(8192, 48 => matches Ok(_)  ; "8192 signers bytes")]
    #[test_case(8193, 48 => matches Err(_) ; "8193 signers bytes")]
    #[test_case(1, 47    => matches Err(_) ; "a signature of 47 bytes")]
    #[test_case(1, 49    => matches Err(_) ; "a signature of 49 bytes")]
    fn a_leios_certificate_has_bounded_sizes(
        signers_size: usize,
        signature_size: usize,
    ) -> Result<BlockBody, cbor::decode::Error> {
        let mut encoder = cbor::Encoder::new(Vec::new());
        encoder.array(3).unwrap().array(0).unwrap().array(2).unwrap();
        encoder.bytes(&vec![0; signers_size]).unwrap().bytes(&vec![0; signature_size]).unwrap().null().unwrap();
        decode_body(&encoder.into_writer())
    }

    macro_rules! fixture {
        ($id:expr) => {{
            let mut protocol_version = PROTOCOL_VERSION_12;
            (
                Hash::try_from(&hex::decode($id).unwrap()[..]).unwrap(),
                cbor::decode_with(
                    include_bytes!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/tests/data/cbor.decode/block/dijkstra/",
                        $id,
                        "/sample.cbor"
                    )),
                    &mut protocol_version,
                ),
            )
        }};
    }

    #[test_case(
        11859820874102652398,
        fixture!("3ac8cd05bc28366b8875bb1272d86f645222a5db3ca62d7849629d9a0af37580")
    )]
    #[test_case(
        6775761691644855306,
        fixture!("5092cc7b73f1b8e67d9d2cb60306922951b93888324826c8b69d88683f906ce5")
    )]
    #[test_case(
        15139995304144030348,
        fixture!("59df924dbcbe41767227c8c20c12b9950524a9b64522ed4f9611305e00687fe5")
    )]
    #[test_case(
        12134956128776886068,
        fixture!("42f0e07b8cddf5c02e44ee0ebec5cfd47376f82492fc594d3b5a5cc1c2730b91")
    )]
    #[test_case(
        7090075431304089856,
        fixture!("72bf15bc1191797b586228f1903d134e8df737d232be6ecb493f608275790f64")
    )]
    #[test_case(
        12995964992624989691,
        fixture!("79190ab87bbba71683548af37e51982122850a9a4e55545ab53f8778c20db186")
    )]
    #[test_case(
        5344856894631873421,
        fixture!("911bf13a834fab02a7adb47360152ce4283f59f95c2856f0d293d8ed789ec820")
    )]
    fn decode_wellformed(
        slot: u64,
        (id, result): (Hash<HEADER>, Result<(EraName, DijkstraBlock), cbor::decode::Error>),
    ) {
        match result {
            Err(err) => panic!("{err}"),
            Ok((era_version, block)) => {
                assert_eq!(era_version, EraName::Dijkstra);

                assert_eq!(block.header.hash(), id);
                assert_eq!(block.header.slot().as_u64(), slot);
            }
        }
    }
}
