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
    AuxiliaryData, BlockHeight, ConwayBlock, DijkstraBlock, Hash, Header, HeaderHash, Point, Slot, Transaction,
    TransactionBody, TransactionIndex, TransactionRef, WitnessSet, cbor, protocol_version::PROTOCOL_VERSION_12,
    size::BLOCK_BODY,
};

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Conway(ConwayBlock),
    Dijkstra(DijkstraBlock),
}

impl Block {
    /// Get the hash of the block's body
    pub fn body_hash(&self) -> Hash<BLOCK_BODY> {
        match self {
            Block::Conway(b) => b.body_hash(),
            Block::Dijkstra(b) => b.body_hash(),
        }
    }

    pub fn body_len(&self) -> u64 {
        match self {
            Block::Conway(b) => b.body_len(),
            Block::Dijkstra(b) => b.body_len(),
        }
    }

    /// Get the block header
    pub fn header(&self) -> &Header {
        match self {
            Block::Conway(b) => &b.header,
            Block::Dijkstra(b) => b.header(),
        }
    }

    /// Get the size in bytes of the serialised block's header
    pub fn header_len(&self) -> u64 {
        match self {
            Block::Conway(b) => b.header_len(),
            Block::Dijkstra(b) => b.header_len(),
        }
    }

    pub fn header_hash(&self) -> HeaderHash {
        match self {
            Block::Conway(b) => b.header_hash(),
            Block::Dijkstra(b) => b.header_hash(),
        }
    }

    pub fn parent_hash(&self) -> Option<HeaderHash> {
        match self {
            Block::Conway(b) => b.parent_hash(),
            Block::Dijkstra(b) => b.parent_hash(),
        }
    }

    pub fn point(&self) -> Point {
        match self {
            Block::Conway(b) => b.point(),
            Block::Dijkstra(b) => b.point(),
        }
    }

    pub fn slot(&self) -> Slot {
        match self {
            Block::Conway(b) => b.slot(),
            Block::Dijkstra(b) => b.slot(),
        }
    }

    pub fn block_height(&self) -> BlockHeight {
        match self {
            Block::Conway(b) => b.block_height(),
            Block::Dijkstra(b) => b.block_height(),
        }
    }

    pub fn transaction_bodies(&self) -> Vec<&TransactionBody> {
        match self {
            Block::Conway(b) => b.transaction_bodies.iter().collect(),
            Block::Dijkstra(b) => b.transaction_bodies(),
        }
    }

    pub fn transaction_witnesses(&self) -> Vec<WithSize<&WitnessSet>> {
        match self {
            Block::Conway(b) => b.transaction_witnesses.iter().map(WithSize::as_ref).collect(),
            Block::Dijkstra(b) => b.transaction_witnesses(),
        }
    }

    pub fn auxiliary_data(&self) -> BTreeMap<TransactionIndex, &AuxiliaryData> {
        match self {
            Block::Conway(b) => b.auxiliary_data.iter().map(|(index, data)| (*index, data)).collect(),
            Block::Dijkstra(b) => b.auxiliary_data(),
        }
    }

    pub fn invalid_transactions(&self) -> BTreeSet<TransactionIndex> {
        match self {
            Block::Conway(b) => b.invalid_transactions.clone(),
            Block::Dijkstra(b) => b.invalid_transactions(),
        }
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_header(&mut self, header: Header) {
        match self {
            Block::Conway(b) => b.header = header,
            Block::Dijkstra(b) => b.set_header(header),
        }
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn header_mut(&mut self) -> &mut Header {
        match self {
            Block::Conway(b) => &mut b.header,
            Block::Dijkstra(b) => b.header_mut(),
        }
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn clear(&mut self) {
        match self {
            Block::Conway(b) => b.clear(),
            Block::Dijkstra(b) => b.clear(),
        }
    }

    /// Replace the transactions of a Dijkstra block. A Conway block keeps its own layout and is not supported.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_transactions(&mut self, transactions: Vec<Transaction>) {
        match self {
            Block::Conway(_) => unimplemented!("test blocks are Dijkstra blocks"),
            Block::Dijkstra(b) => b.set_transactions(transactions),
        }
    }
}

impl IntoIterator for Block {
    type Item = (TransactionIndex, Transaction);
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        match self {
            Block::Conway(b) => b.into_iter(),
            Block::Dijkstra(b) => b.into_iter(),
        }
    }
}

impl<'a> IntoIterator for &'a Block {
    type Item = (u16, TransactionRef<'a>);
    type IntoIter = Box<dyn Iterator<Item = Self::Item> + 'a>;

    fn into_iter(self) -> Self::IntoIter {
        match self {
            Block::Conway(b) => b.into_iter(),
            Block::Dijkstra(b) => b.into_iter(),
        }
    }
}

/// A block is encoded as the body of its era, without any variant tag. The era is known from the
/// protocol version when decoding, so the encoding mirrors [`cbor::Decode`].
impl<C: cbor::HasProtocolVersion> cbor::Encode<C> for Block {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        match self {
            Block::Conway(b) => b.encode(e, ctx),
            Block::Dijkstra(b) => b.encode(e, ctx),
        }
    }
}

impl<'b, C: cbor::HasProtocolVersion> cbor::Decode<'b, C> for Block {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        if ctx.protocol_version() < PROTOCOL_VERSION_12 {
            Ok(Block::Conway(ConwayBlock::decode(d, ctx)?))
        } else {
            Ok(Block::Dijkstra(DijkstraBlock::decode(d, ctx)?))
        }
    }
}
