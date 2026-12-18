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

use amaru_iter_borrow::IterBorrow;
use amaru_kernel::{
    Epoch, Proposal, ProposalId, ProposalPointer, cbor,
    cbor::{DecoderExt, EncoderExt},
};

/// Iterator used to browse rows from the proposals column. Meant to be referenced using qualified imports.
pub type Iter<'a, 'b> = IterBorrow<'a, 'b, Key, Option<Row>>;

pub type Key = ProposalId;

pub type Value = Row;

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub proposed_in: ProposalPointer,
    pub valid_until: Epoch,
    pub proposal: Proposal,
}

impl cbor::encode::Encode<cbor::Storage> for Row {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(3)?;
        e.encode_stored(self.proposed_in, storage)?;
        e.encode_stored(self.valid_until, storage)?;
        e.encode_stored(&self.proposal, storage)?;
        Ok(())
    }
}

impl<'a> cbor::decode::Decode<'a, cbor::Storage> for Row {
    fn decode(d: &mut cbor::Decoder<'a>, storage: &mut cbor::Storage) -> Result<Self, cbor::decode::Error> {
        d.array()?;
        Ok(Row {
            proposed_in: d.decode_stored(storage)?,
            valid_until: d.decode_stored(storage)?,
            proposal: d.decode_stored(storage)?,
        })
    }
}

#[cfg(any(test, feature = "test-utils"))]
pub mod tests {
    use amaru_kernel::{Slot, SlotUpperBound};
    use proptest::{prelude::*, prop_compose};

    use super::*;

    prop_compose! {
        pub fn any_row(max_slot: u64)(
            proposed_in in any_with::<ProposalPointer>(SlotUpperBound(Slot::from(max_slot))),
            valid_until in any::<Epoch>(),
            proposal in any::<Proposal>(),
        ) -> Row {
            Row {
                proposed_in,
                valid_until,
                proposal,
            }
        }
    }
}
