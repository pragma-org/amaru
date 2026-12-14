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
    Anchor, CertificatePointer, Credential, DRepRegistration, Epoch, Lovelace, cbor,
    cbor::{DecoderExt, EncoderExt},
};

use crate::state::volatile::Resettable;

/// Iterator used to browse rows from the DRep column. Meant to be referenced using qualified imports.
pub type Iter<'a, 'b> = IterBorrow<'a, 'b, Key, Option<Row>>;

pub enum Value {
    Create { registration: DRepRegistration, anchor: Resettable<Box<Anchor>> },
    Update { anchor: Resettable<Box<Anchor>> },
}

pub type Key = Credential;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Row {
    pub deposit: Lovelace,
    pub anchor: Option<Box<Anchor>>,
    pub registered_at: CertificatePointer,
    pub valid_until: Epoch,
}

impl cbor::encode::Encode<cbor::Storage> for Row {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(4)?;
        e.encode_stored(self.deposit, storage)?;
        e.encode_stored(self.anchor.clone(), storage)?;
        e.encode_stored(self.registered_at, storage)?;
        e.encode_stored(self.valid_until, storage)?;
        Ok(())
    }
}

impl<'a> cbor::decode::Decode<'a, cbor::Storage> for Row {
    fn decode(d: &mut cbor::Decoder<'a>, storage: &mut cbor::Storage) -> Result<Self, cbor::decode::Error> {
        d.array()?;
        Ok(Row {
            deposit: d.decode_stored(storage)?,
            anchor: d.decode_stored(storage)?,
            registered_at: d.decode_stored(storage)?,
            valid_until: d.decode_stored(storage)?,
        })
    }
}

#[cfg(any(test, feature = "test-utils"))]
pub mod tests {
    use amaru_kernel::{Slot, SlotUpperBound};
    use proptest::{option, prelude::*, prop_compose};

    use super::*;

    prop_compose! {
        pub fn any_row(max_slot: u64)(
            deposit in any::<Lovelace>(),
            anchor in option::of(any::<Anchor>()),
            registered_at in any_with::<CertificatePointer>(SlotUpperBound(Slot::from(max_slot))),
            valid_until in any::<Epoch>(),
        ) -> Row {
            Row {
                deposit,
                anchor: anchor.map(Box::new),
                registered_at,
                valid_until,
            }
        }
    }
}
