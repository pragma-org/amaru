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

use std::fmt;

#[cfg(any(test, feature = "test-utils"))]
use proptest::prelude::{Arbitrary, BoxedStrategy, Strategy, any, prop_oneof};

use crate::{
    Hash, PoolId, cbor,
    cbor::EncoderExt,
    size::{KEY, SCRIPT},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum Voter {
    ConstitutionalCommitteeScript(Hash<{ SCRIPT }>),
    ConstitutionalCommitteeKey(Hash<{ KEY }>),
    DRepScript(Hash<{ SCRIPT }>),
    DRepKey(Hash<{ KEY }>),
    StakePoolKey(PoolId),
}

impl fmt::Display for Voter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ConstitutionalCommitteeScript(hash) => write!(f, "constitutional-committee(script({hash}))"),
            Self::ConstitutionalCommitteeKey(hash) => write!(f, "constitutional-committee(key({hash}))"),
            Self::DRepScript(hash) => write!(f, "drep(script({hash}))"),
            Self::DRepKey(hash) => write!(f, "drep(key({hash}))"),
            Self::StakePoolKey(pool) => write!(f, "stake-pool({pool})"),
        }
    }
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as a voter in a transaction's voting procedures.
/// - To decode data stored in the database: as part of a ballot key.
impl<'b, C: cbor::HasDecodingContext> cbor::decode::Decode<'b, C> for Voter {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(2)?;
            let variant = d.u16()?;
            match variant {
                0 => Ok(Self::ConstitutionalCommitteeKey(d.decode_with(ctx)?)),
                1 => Ok(Self::ConstitutionalCommitteeScript(d.decode_with(ctx)?)),
                2 => Ok(Self::DRepKey(d.decode_with(ctx)?)),
                3 => Ok(Self::DRepScript(d.decode_with(ctx)?)),
                4 => Ok(Self::StakePoolKey(d.decode_with(ctx)?)),
                _ => Err(cbor::decode::Error::message("invalid variant id for Voter")),
            }
        })
    }
}

impl cbor::encode::Encode<cbor::Storage> for Voter {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?;

        match self {
            Self::ConstitutionalCommitteeKey(h) => {
                e.encode_stored(0, storage)?;
                e.encode_stored(h, storage)?;
            }

            Self::ConstitutionalCommitteeScript(h) => {
                e.encode_stored(1, storage)?;
                e.encode_stored(h, storage)?;
            }

            Self::DRepKey(h) => {
                e.encode_stored(2, storage)?;
                e.encode_stored(h, storage)?;
            }

            Self::DRepScript(h) => {
                e.encode_stored(3, storage)?;
                e.encode_stored(h, storage)?;
            }

            Self::StakePoolKey(h) => {
                e.encode_stored(4, storage)?;
                e.encode_stored(h, storage)?;
            }
        }

        Ok(())
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for Voter {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        prop_oneof![
            any::<Hash<KEY>>().prop_map(Voter::ConstitutionalCommitteeKey),
            any::<Hash<SCRIPT>>().prop_map(Voter::ConstitutionalCommitteeScript),
            any::<Hash<KEY>>().prop_map(Voter::DRepKey),
            any::<Hash<SCRIPT>>().prop_map(Voter::DRepScript),
            any::<PoolId>().prop_map(Voter::StakePoolKey),
        ]
        .boxed()
    }
}
