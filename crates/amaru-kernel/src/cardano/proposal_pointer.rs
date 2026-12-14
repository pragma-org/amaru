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
use proptest::prelude::{Arbitrary, BoxedStrategy, Strategy, any, any_with};

#[cfg(any(test, feature = "test-utils"))]
use crate::SlotUpperBound;
use crate::{
    Slot, TransactionPointer, cbor,
    cbor::{DecoderExt, EncoderExt},
};

#[derive(Debug, Copy, Clone, PartialEq, Eq, Default, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct ProposalPointer {
    pub transaction: TransactionPointer,
    pub proposal_index: usize,
}

impl ProposalPointer {
    pub fn slot(&self) -> Slot {
        self.transaction.slot
    }
}

impl cbor::encode::Encode<cbor::Storage> for ProposalPointer {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?;
        e.encode_stored(self.transaction, storage)?;
        e.encode_stored(self.proposal_index, storage)?;
        Ok(())
    }
}

impl<'b> cbor::decode::Decode<'b, cbor::Storage> for ProposalPointer {
    fn decode(d: &mut cbor::Decoder<'b>, storage: &mut cbor::Storage) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(2)?;
            Ok(ProposalPointer { transaction: d.decode_stored(storage)?, proposal_index: d.decode_stored(storage)? })
        })
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for ProposalPointer {
    type Parameters = SlotUpperBound;
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(bound: Self::Parameters) -> Self::Strategy {
        (any_with::<TransactionPointer>(bound), any::<usize>())
            .prop_map(|(transaction, proposal_index)| ProposalPointer { transaction, proposal_index })
            .boxed()
    }
}
