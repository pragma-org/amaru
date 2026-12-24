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

#[cfg(any(test, feature = "test-utils"))]
use proptest::prelude::{Arbitrary, BoxedStrategy, Strategy, any};

use crate::{
    ProposalId, Voter, cbor,
    cbor::{DecoderExt, EncoderExt},
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct BallotId {
    pub proposal: ProposalId,
    pub voter: Voter,
}

impl BallotId {
    /// Writes the prefix shared by all stored ballot keys for this proposal.
    pub fn encode_prefix<W: cbor::encode::Write>(
        proposal: &ProposalId,
        e: &mut cbor::Encoder<W>,
        storage: &cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?;
        e.encode_stored(proposal, storage)?;
        Ok(())
    }
}

impl cbor::encode::Encode<cbor::Storage> for BallotId {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        Self::encode_prefix(&self.proposal, e, storage)?;
        e.encode_stored(self.voter, storage)?;
        Ok(())
    }
}

impl<'d> cbor::decode::Decode<'d, cbor::Storage> for BallotId {
    fn decode(d: &mut cbor::Decoder<'d>, storage: &mut cbor::Storage) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(2)?;
            Ok(Self { proposal: d.decode_stored(storage)?, voter: d.decode_stored(storage)? })
        })
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for BallotId {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        (any::<ProposalId>(), any::<Voter>()).prop_map(|(proposal, voter)| BallotId { proposal, voter }).boxed()
    }
}
