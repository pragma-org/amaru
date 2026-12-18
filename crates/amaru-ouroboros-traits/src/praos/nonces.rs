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

use amaru_kernel::{
    Epoch, Hasher, HeaderHash, Nonce, cbor,
    cbor::{DecoderExt, EncoderExt},
};

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, serde::Serialize, serde::Deserialize)]
pub struct Nonces {
    pub active: Nonce,
    pub evolving: Nonce,
    pub candidate: Nonce,
    pub tail: HeaderHash,
    pub epoch: Epoch,
}

impl Nonces {
    /// The active nonce for the epoch starting after these nonces, derived from the candidate
    /// (stable by then) and the parent hash of the last header of the previous epoch.
    pub fn next_active(&self, hash: HeaderHash) -> Nonce {
        Hasher::<256>::hash(&[&self.candidate[..], &hash[..]].concat())
    }

    /// Zeroed nonces, for tests that need a `Nonces` value whose contents they never inspect.
    #[cfg(feature = "test-utils")]
    pub fn for_tests() -> Self {
        let zero = Nonce::from([0u8; 32]);
        Nonces { active: zero, evolving: zero, candidate: zero, tail: zero, epoch: Epoch::from(0) }
    }
}

impl cbor::encode::Encode<cbor::Storage> for Nonces {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.begin_array()?;
        e.encode_stored(self.active, storage)?;
        e.encode_stored(self.evolving, storage)?;
        e.encode_stored(self.candidate, storage)?;
        e.encode_stored(self.tail, storage)?;
        e.encode_stored(self.epoch, storage)?;
        e.end()?;
        Ok(())
    }
}

impl<'b> cbor::decode::Decode<'b, cbor::Storage> for Nonces {
    fn decode(d: &mut cbor::Decoder<'b>, storage: &mut cbor::Storage) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(5)?;
            Ok(Nonces {
                active: d.decode_stored(storage)?,
                evolving: d.decode_stored(storage)?,
                candidate: d.decode_stored(storage)?,
                tail: d.decode_stored(storage)?,
                epoch: d.decode_stored(storage)?,
            })
        })
    }
}
