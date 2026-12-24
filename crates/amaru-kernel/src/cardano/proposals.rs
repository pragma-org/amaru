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

use minicbor::{Decoder, decode::Error};

#[cfg(feature = "test-utils")]
use crate::cbor::EncoderExt;
use crate::{NonEmptyUniqueVec, Proposal, ProtocolVersion, cbor, cbor::DecoderExt};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Proposals(NonEmptyUniqueVec<Proposal>);

impl AsRef<[Proposal]> for Proposals {
    fn as_ref(&self) -> &[Proposal] {
        self.0.as_ref()
    }
}

impl IntoIterator for Proposals {
    type Item = Proposal;
    type IntoIter = std::vec::IntoIter<Proposal>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'b> cbor::Decode<'b, ProtocolVersion> for Proposals {
    fn decode(d: &mut Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, Error> {
        d.decode_versioned(version).map(Self)
    }
}

#[cfg(feature = "test-utils")]
impl cbor::Encode<cbor::Storage> for Proposals {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.encode_stored(&self.0, storage)?.ok()
    }
}

impl Proposals {
    pub fn iter(&self) -> std::slice::Iter<'_, Proposal> {
        self.0.iter()
    }
}
