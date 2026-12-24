// Copyright 2024 PRAGMA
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
use amaru_kernel::cbor::{DecoderExt, EncoderExt};
/// This modules captures blocks made by slot leaders throughout epochs.
use amaru_kernel::{
    cbor, {PoolId, Slot},
};

pub type Key = Slot;

pub type Value = Row;

/// Iterator used to browse rows from the Pools column. Meant to be referenced using qualified imports.
pub type Iter<'a, 'b> = IterBorrow<'a, 'b, Key, Option<Value>>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    pub slot_leader: PoolId,
}

impl Row {
    pub fn new(slot_leader: PoolId) -> Self {
        Self { slot_leader }
    }
}

impl cbor::encode::Encode<cbor::Storage> for Row {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.encode_stored(self.slot_leader, storage)?;
        Ok(())
    }
}

impl<'a> cbor::decode::Decode<'a, cbor::Storage> for Row {
    fn decode(d: &mut cbor::Decoder<'a>, storage: &mut cbor::Storage) -> Result<Self, cbor::decode::Error> {
        let slot_leader = d.decode_stored(storage)?;
        Ok(Row::new(slot_leader))
    }
}

#[cfg(any(test, feature = "test-utils"))]
pub mod tests {
    use amaru_kernel::{PoolId, Slot};
    use proptest::{prelude::*, prop_compose};

    use super::*;

    prop_compose! {
        pub fn any_slot()(
            n in 0u64..87782400,
        ) -> Slot {
            Slot::from(n)
        }
    }

    prop_compose! {
        pub fn any_row()(
            slot_leader in any::<[u8; 28]>().prop_map(PoolId::new),
        ) -> Row {
            Row::new(slot_leader)
        }
    }
}
