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
use amaru_kernel::{
    CertificatePointer, Credential, DRep, Lovelace, PoolId, cbor,
    cbor::{DecoderExt, EncoderExt},
};

use crate::state::volatile::Resettable;

/// Iterator used to browse rows from the Accounts column. Meant to be referenced using qualified imports.
pub type Iter<'a, 'b> = IterBorrow<'a, 'b, Key, Option<Row>>;

pub enum Value {
    /// Register an account, providing its mandatory deposit and its opening rewards balance.
    Create {
        pool: Resettable<(PoolId, CertificatePointer)>,
        drep: Resettable<(DRep, CertificatePointer)>,
        deposit: Lovelace,
        rewards: Lovelace,
    },
    /// Change the delegations of an account known to be registered; its deposit and rewards
    /// balance are left untouched.
    Update { pool: Resettable<(PoolId, CertificatePointer)>, drep: Resettable<(DRep, CertificatePointer)> },
}

pub type Key = Credential;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Row {
    pub pool: Option<(PoolId, CertificatePointer)>,
    pub deposit: Lovelace,
    pub drep: Option<(DRep, CertificatePointer)>,
    pub rewards: Lovelace,
}

impl cbor::encode::Encode<cbor::Storage> for Row {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(4)?;
        e.encode_stored(self.pool.as_ref(), storage)?;
        e.encode_stored(self.deposit, storage)?;
        e.encode_stored(self.drep.as_ref(), storage)?;
        e.encode_stored(self.rewards, storage)?;
        Ok(())
    }
}

impl<'a> cbor::decode::Decode<'a, cbor::Storage> for Row {
    fn decode(d: &mut cbor::Decoder<'a>, storage: &mut cbor::Storage) -> Result<Self, cbor::decode::Error> {
        d.array()?;
        Ok(Row {
            pool: d.decode_stored(storage)?,
            deposit: d.decode_stored(storage)?,
            drep: d.decode_stored(storage)?,
            rewards: d.decode_stored(storage)?,
        })
    }
}

#[cfg(any(test, feature = "test-utils"))]
pub mod tests {
    use amaru_kernel::{CertificatePointer, DRep, Lovelace, PoolId, Slot, SlotUpperBound};
    use proptest::{option, prelude::*, prop_compose};

    use super::Row;

    prop_compose! {
        pub fn any_row(max_slot: u64)(
            pool in option::of(any::<PoolId>()),
            pool_delegation_at in any_with::<CertificatePointer>(SlotUpperBound(Slot::from(max_slot))),
            deposit in any::<Lovelace>(),
            drep in option::of(any::<DRep>()),
            drep_delegation_at in any_with::<CertificatePointer>(SlotUpperBound(Slot::from(max_slot))),
            rewards in any::<Lovelace>(),
        ) -> Row {
            Row {
                pool: pool.map(|pool| (pool, pool_delegation_at)),
                deposit,
                drep: drep.map(|drep| (drep, drep_delegation_at)),
                rewards,
            }
        }
    }
}
