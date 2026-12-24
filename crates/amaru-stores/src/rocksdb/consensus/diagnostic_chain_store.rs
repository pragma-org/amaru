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

use amaru_kernel::{BytesExt, Hash, Header, HeaderHash, PoolId, RawBlock, Slot, size, size::HEADER};
use amaru_ouroboros_traits::{DiagnosticChainStore, Nonces, block_addressed_by, header_addressed_by};
use rocksdb::{Direction, IteratorMode, PrefixRange, ReadOptions};

use crate::rocksdb::{
    SCAN_READAHEAD_BYTES,
    consensus::{
        OPCERT_PREFIX, RocksDBStore,
        base_read_chain_store::decode_opcert_key,
        util::{BLOCK_PREFIX, CHILD_PREFIX, CONSENSUS_PREFIX_LEN, HEADER_PREFIX, NONCES_PREFIX},
    },
};

fn scan_opts(prefix: &[u8]) -> ReadOptions {
    let mut opts = ReadOptions::default();
    opts.set_prefix_same_as_start(true);
    opts.fill_cache(false);
    opts.set_readahead_size(SCAN_READAHEAD_BYTES);
    opts.set_iterate_range(PrefixRange(prefix));
    opts
}

impl DiagnosticChainStore for RocksDBStore {
    #[allow(clippy::panic)]
    fn load_headers(&self) -> Box<dyn Iterator<Item = Header> + '_> {
        let opts = scan_opts(&HEADER_PREFIX);
        Box::new(self.db.iterator_opt(IteratorMode::From(&HEADER_PREFIX, Direction::Forward), opts).filter_map(
            |item| match item {
                Ok((k, v)) => {
                    // Header values are keyed `heade || hash`; validity flags append an extra byte.
                    if k.len() != CONSENSUS_PREFIX_LEN + HEADER {
                        return None;
                    }
                    let hash = Hash::try_from(&k[CONSENSUS_PREFIX_LEN..]).ok()?;
                    v.decode_stored_no_leftovers(&self.storage).ok().map(|header| header_addressed_by(header, &hash))
                }
                Err(err) => panic!("error iterating over headers: {}", err),
            },
        ))
    }

    #[allow(clippy::panic)]
    fn load_nonces(&self) -> Box<dyn Iterator<Item = (HeaderHash, Nonces)> + '_> {
        let opts = scan_opts(&NONCES_PREFIX);
        Box::new(self.db.iterator_opt(IteratorMode::From(&NONCES_PREFIX, Direction::Forward), opts).filter_map(
            |item| match item {
                Ok((k, v)) => {
                    let hash = Hash::try_from(&k[CONSENSUS_PREFIX_LEN..]).ok()?;
                    v.decode_stored_no_leftovers(&self.storage).ok().map(|nonces| (hash, nonces))
                }
                Err(err) => panic!("error iterating over nonces: {}", err),
            },
        ))
    }

    #[allow(clippy::panic)]
    fn load_opcert_sequence_numbers(&self) -> Box<dyn Iterator<Item = (PoolId, Slot, HeaderHash, u64)> + '_> {
        let opts = scan_opts(&OPCERT_PREFIX);
        Box::new(self.db.iterator_opt(IteratorMode::From(&OPCERT_PREFIX, Direction::Forward), opts).filter_map(
            |item| match item {
                Ok((k, v)) => {
                    let pool_id =
                        PoolId::try_from(&k[CONSENSUS_PREFIX_LEN..CONSENSUS_PREFIX_LEN + size::POOL_COLD_KEY])
                            .unwrap_or_else(|e| panic!("malformed opcert key: {e}"));
                    let (slot, hash) = decode_opcert_key(&k).unwrap_or_else(|_| panic!("can't decode the opcert key"));
                    v.decode_stored_no_leftovers(&self.storage).ok().map(|seq: u64| (pool_id, slot, hash, seq))
                }
                Err(err) => panic!("error iterating over opcert entries: {}", err),
            },
        ))
    }

    #[allow(clippy::panic)]
    fn load_blocks(&self) -> Box<dyn Iterator<Item = (HeaderHash, RawBlock)> + '_> {
        let mut opts = ReadOptions::default();
        opts.fill_cache(false);
        opts.set_readahead_size(SCAN_READAHEAD_BYTES);
        opts.set_iterate_range(PrefixRange(&BLOCK_PREFIX[..]));
        Box::new(self.db.iterator_opt(IteratorMode::Start, opts).map(|item| match item {
            Ok((k, v)) => {
                let hash =
                    Hash::try_from(&k[CONSENSUS_PREFIX_LEN..]).unwrap_or_else(|e| panic!("malformed block key: {e}"));
                let block = RawBlock::from(v);
                (hash, block_addressed_by(block, &hash))
            }
            Err(err) => panic!("error iterating over blocks: {}", err),
        }))
    }

    #[allow(clippy::expect_used)]
    fn load_parents_children(&self) -> Box<dyn Iterator<Item = (HeaderHash, Vec<HeaderHash>)> + '_> {
        let mut groups: Vec<(HeaderHash, Vec<HeaderHash>)> = Vec::new();
        let mut current_parent: Option<HeaderHash> = None;
        let mut current_children: Vec<HeaderHash> = Vec::new();
        let mut opts = ReadOptions::default();
        opts.fill_cache(false);
        opts.set_readahead_size(SCAN_READAHEAD_BYTES);
        opts.set_iterate_range(PrefixRange(&CHILD_PREFIX[..]));

        for kv in self.db.iterator_opt(IteratorMode::Start, opts) {
            let (k, _v) = kv.expect("error iterating over children keys");

            //Key layout: [CHILD_PREFIX][parent][child]
            let parent_start = CONSENSUS_PREFIX_LEN;
            let parent_end = parent_start + HEADER;
            let child_start = parent_end;
            let child_end = child_start + HEADER;

            let mut parent_arr = [0u8; HEADER];
            parent_arr.copy_from_slice(&k[parent_start..parent_end]);
            let parent_hash = Hash::from(parent_arr);

            let mut child_arr = [0u8; HEADER];

            child_arr.copy_from_slice(&k[child_start..child_end]);
            let child_hash = Hash::from(child_arr);

            match &current_parent {
                Some(p) if p == &parent_hash => {
                    current_children.push(child_hash);
                }
                Some(prev_parent) => {
                    groups.push((*prev_parent, std::mem::take(&mut current_children)));
                    current_parent = Some(parent_hash);
                    current_children.push(child_hash);
                }
                None => {
                    current_parent = Some(parent_hash);
                    current_children.push(child_hash);
                }
            }
        }

        if let Some(p) = current_parent {
            groups.push((p, current_children));
        }

        Box::new(groups.into_iter())
    }
}
