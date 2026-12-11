// Copyright 2025 PRAGMA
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

use super::*;
use crate::{EraHistory, Header, HeaderHash, IsHeader};

/// A network-block blob together with the header actually encoded in it.
///
/// `make_block_with_header` rewrites `block_body_hash`, so a seed header is not a valid
/// content address for the resulting blob. Tests that store blocks must use this header
/// (and key the blob by `header.hash()`), not the seed they started from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedTestBlock {
    pub header: Header,
    pub raw: RawBlock,
}

impl EncodedTestBlock {
    /// Encode `seed` as a network block and take the header from that encoding.
    #[expect(clippy::expect_used)]
    pub fn from_seed(seed: &Header, era_history: &EraHistory) -> Self {
        let raw = make_encoded_block(seed, era_history);
        let header = raw.decode_header().expect("encoded test block must contain a header");
        Self { header, raw }
    }
}

/// Encode `seeds` as a parent-linked chain of network blocks.
///
/// Each header is taken from its encoded block. Block `n+1`'s `prev_hash` is block `n`'s
/// header hash (the first seed keeps its original parent).
pub fn make_encoded_chain(seeds: impl IntoIterator<Item = Header>, era_history: &EraHistory) -> Vec<EncodedTestBlock> {
    let mut parent: Option<HeaderHash> = None;
    let mut first = true;
    seeds
        .into_iter()
        .map(|mut seed| {
            if first {
                first = false;
            } else {
                seed.body_mut().set_prev_hash(parent);
            }
            let block = EncodedTestBlock::from_seed(&seed, era_history);
            parent = Some(block.header.hash());
            block
        })
        .collect()
}

/// Create a network block with the era tag of the test block, which is a Dijkstra block.
pub fn make_network_block(header: &Header, _era_history: &EraHistory) -> NetworkBlock {
    NetworkBlock::from_block(&make_block_with_header(header))
}

/// Create an encoded block with the correct era tag based on the header's slot and era history.
///
/// The header encoded in the blob may hash differently from `header` because
/// [`make_block_with_header`] rewrites `block_body_hash`. Prefer [`EncodedTestBlock::from_seed`]
/// when the result will be stored under a header hash.
pub fn make_encoded_block(header: &Header, era_history: &EraHistory) -> RawBlock {
    let network_block = make_network_block(header, era_history);
    RawBlock::from(to_cbor(&network_block).as_slice())
}

#[expect(clippy::expect_used)]
pub fn make_block_with_header(header: &Header) -> Block {
    let mut block = make_block();
    block.set_header(header.clone());
    // Re-encode and decode to rebuild the cached metadata fields.
    let bytes = to_cbor(&block);
    let mut block = crate::from_cbor_no_leftovers::<Block>(bytes.as_slice()).expect("block encoding should round-trip");
    let body_hash = block.body_hash();
    block.header_mut().body_mut().set_block_body_hash(body_hash);
    crate::from_cbor_no_leftovers(&to_cbor(&block)).expect("block encoding should round-trip")
}

#[expect(clippy::expect_used)]
pub fn make_block() -> Block {
    // A Dijkstra block of the CBOR dataset: https://github.com/r2rationality/cardano-cbor-dataset
    let bytes = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/cbor.decode/block/dijkstra/5092cc7b73f1b8e67d9d2cb60306922951b93888324826c8b69d88683f906ce5/sample.cbor"
    ));
    let (_, block): (u16, Block) =
        crate::from_cbor_no_leftovers(bytes.as_slice()).expect("Failed to parse the Dijkstra block");
    block
}

#[cfg(test)]
mod encoded_test_block {
    use super::*;
    use crate::{IsHeader, make_header};

    #[test]
    fn extracted_header_addresses_the_blob() {
        let era = EraHistory::default();
        let block = EncodedTestBlock::from_seed(&make_header(1, 0, None), &era);
        assert_eq!(block.header, block.raw.decode_header().unwrap());
        assert_eq!(block.header.block_body_hash(), block.raw.decode().unwrap().body_hash());

        let again = EncodedTestBlock::from_seed(&block.header, &era);
        assert_eq!(again.header.hash(), block.header.hash());
        assert_eq!(again.raw, block.raw);
    }

    #[test]
    fn chain_parent_hashes_match_extracted_headers() {
        let era = EraHistory::default();
        let seeds = (0..3).map(|i| make_header(i + 1, i + 1, None));
        let chain = make_encoded_chain(seeds, &era);
        assert_eq!(chain[1].header.parent(), Some(chain[0].header.hash()));
        assert_eq!(chain[2].header.parent(), Some(chain[1].header.hash()));
    }
}
