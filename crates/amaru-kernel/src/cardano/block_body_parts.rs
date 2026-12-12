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
    BlockBodyBuilder, Hash, Header, ProtocolVersion, Slot,
    cardano::{era_history::EraHistory, raw_block::RawBlock},
    cbor,
    size::BLOCK_BODY,
};

/// The block body as the CBOR items the header commits to, encoded once.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BlockBodyParts {
    pub(crate) encoded: Vec<Vec<u8>>,
    pub(crate) commitment: BlockBodyCommitment,
}

/// Position of a transaction within a block.
/// There can only be a maximum of 65536 transactions in a block, so this is a `u16`.
pub type TransactionIndex = u16;

/// The hash and serialized size committed to by a forged header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BlockBodyCommitment {
    pub hash: Hash<BLOCK_BODY>,
    pub size: u32,
}

/// An error encountered while assembling a network block from finalized body parts.
#[derive(Debug, thiserror::Error)]
pub enum BlockBodyPartsError {
    #[error("forged header does not commit to the block body")]
    CommitmentMismatch,
    #[error("era for the forged slot is unknown: {0}")]
    Era(#[from] crate::EraHistoryError),
}

impl BlockBodyParts {
    pub(crate) fn new(encoded: Vec<Vec<u8>>, commitment: BlockBodyCommitment) -> Self {
        Self { encoded, commitment }
    }

    pub fn commitment(&self) -> BlockBodyCommitment {
        self.commitment
    }

    /// Return an encoded body containing no transactions.
    pub fn empty() -> Self {
        BlockBodyBuilder::new(ProtocolVersion::default())
            .finalize()
            .unwrap_or_else(|_| unreachable!("default BlockBodyBuilder can always be finalized"))
            .0
    }

    /// Assemble a raw block only when its header commits to these exact body parts.
    #[expect(clippy::expect_used)]
    pub fn try_into_block(&self, header: &Header, era_history: &EraHistory) -> Result<RawBlock, BlockBodyPartsError> {
        let commitment = self.commitment();
        if header.block_body_hash() != commitment.hash || header.block_body_size() != commitment.size {
            return Err(BlockBodyPartsError::CommitmentMismatch);
        }

        let era_tag = era_history.slot_to_era_tag(Slot::from(header.body().slot()))?;
        let header_bytes = cbor::to_cbor_with(header, &mut header.body().protocol_version());

        // The block is a definite array of the header followed by the body items:
        // four for Conway, three for Dijkstra.
        let mut out = Vec::with_capacity(self.encoded.len() + header_bytes.len() + commitment.size as usize);
        minicbor::Encoder::new(&mut out)
            .array(2)
            .and_then(|e| e.u8(u8::from(era_tag)))
            .and_then(|e| e.array(1 + self.encoded.len() as u64))
            .expect("encoding to a Vec cannot fail");
        out.extend_from_slice(&header_bytes);

        for part in &self.encoded {
            out.extend_from_slice(part);
        }
        Ok(RawBlock::from(out.into_boxed_slice()))
    }
}
