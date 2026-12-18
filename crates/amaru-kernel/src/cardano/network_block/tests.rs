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
use crate::{BytesExt, EraHistory, Header, HeaderHash};

/// Preprod block at slot 70175999, height 2671560.
#[expect(clippy::expect_used)]
pub static PREPROD_BLOCK_70175999: LazyLock<NetworkBlock> = LazyLock::new(|| {
    let bytes = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/cbor.decode/block/",
        "b9bef52dd8dedf992837d20c18399a284d80fde0ae9435f2a33649aaee7c5698",
        "/sample.cbor"
    ));
    bytes.decode_no_leftovers().expect("valid preprod block")
});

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

/// Create a network block with the correct era tag based on the header's slot and era history.
#[expect(clippy::expect_used)]
pub fn make_network_block(header: &Header, era_history: &EraHistory) -> NetworkBlock {
    let block = make_block_with_header(header);
    NetworkBlock::new(era_history, &block).expect("make network block")
}

/// Create an encoded block with the correct era tag based on the header's slot and era history.
///
/// The header encoded in the blob may hash differently from `header` because
/// [`make_block_with_header`] rewrites `block_body_hash`. Prefer [`EncodedTestBlock::from_seed`]
/// when the result will be stored under a header hash.
pub fn make_encoded_block(header: &Header, era_history: &EraHistory) -> RawBlock {
    make_network_block(header, era_history).raw_block()
}

#[expect(clippy::expect_used)]
pub fn make_block_with_header(header: &Header) -> Block {
    let mut block = make_block();
    block.set_header(header.clone());
    // Re-encode and decode to rebuild the cached metadata fields.
    let bytes = block.encode_versioned_default();
    let mut block = bytes.decode_versioned_default_no_leftovers::<Block>().expect("block encoding should round-trip");
    let hash = block.body_hash();
    block.header_mut().body_mut().set_block_body_hash(hash);
    block.encode_versioned_default().decode_versioned_default_no_leftovers().expect("block encoding should round-trip")
}

#[expect(clippy::expect_used)]
pub fn make_block() -> Block {
    NETWORK_BLOCK.decode_block().expect("Failed to parse Conway3.block")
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
