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

use amaru_kernel::{Block, HeaderHash};
use amaru_ouroboros_traits::{BaseReadChainStore, ReadChainStore, StoreError, decode_block_addressed_by};
use rocksdb::DB;

use crate::rocksdb::consensus::RocksDBStore;

impl ReadChainStore for RocksDBStore<DB> {
    #[expect(clippy::panic)]
    fn load_decoded_block(&self, hash: &HeaderHash) -> Result<Option<Block>, StoreError> {
        let Some(bytes) = self.pinned_block(hash)? else { return Ok(None) };
        match decode_block_addressed_by(&bytes.as_ref().into(), hash) {
            Ok(block) => Ok(Some(block)),
            Err(error) if self.is_archive_only(hash)? => Err(StoreError::ReadError { error: error.to_string() }),
            Err(error) => panic!("chain-store integrity failure: {error}"),
        }
    }

    fn snapshot(&self) -> Box<dyn BaseReadChainStore + '_> {
        Box::new(RocksDBStore { basedir: self.basedir.clone(), db: self.db.snapshot() })
    }
}
