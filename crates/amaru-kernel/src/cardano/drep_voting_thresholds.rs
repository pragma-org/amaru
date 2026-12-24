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
use proptest::prelude::{Arbitrary, BoxedStrategy, Strategy, any};

use crate::{UnitRationalNumber, cbor, cbor::EncoderExt};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DRepVotingThresholds {
    pub motion_no_confidence: UnitRationalNumber,
    pub committee_normal: UnitRationalNumber,
    pub committee_no_confidence: UnitRationalNumber,
    pub update_constitution: UnitRationalNumber,
    pub hard_fork_initiation: UnitRationalNumber,
    pub pp_network_group: UnitRationalNumber,
    pub pp_economic_group: UnitRationalNumber,
    pub pp_technical_group: UnitRationalNumber,
    pub pp_governance_group: UnitRationalNumber,
    pub treasury_withdrawal: UnitRationalNumber,
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as DRep voting thresholds in a parameter update.
/// - To decode data stored in the database: as part of the current protocol parameters.
impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for DRepVotingThresholds {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(10)?;
            Ok(Self {
                motion_no_confidence: d.decode_with(ctx)?,
                committee_normal: d.decode_with(ctx)?,
                committee_no_confidence: d.decode_with(ctx)?,
                update_constitution: d.decode_with(ctx)?,
                hard_fork_initiation: d.decode_with(ctx)?,
                pp_network_group: d.decode_with(ctx)?,
                pp_economic_group: d.decode_with(ctx)?,
                pp_technical_group: d.decode_with(ctx)?,
                pp_governance_group: d.decode_with(ctx)?,
                treasury_withdrawal: d.decode_with(ctx)?,
            })
        })
    }
}

impl cbor::Encode<cbor::Storage> for DRepVotingThresholds {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(10)?;

        e.encode_stored(self.motion_no_confidence, storage)?;
        e.encode_stored(self.committee_normal, storage)?;
        e.encode_stored(self.committee_no_confidence, storage)?;
        e.encode_stored(self.update_constitution, storage)?;
        e.encode_stored(self.hard_fork_initiation, storage)?;
        e.encode_stored(self.pp_network_group, storage)?;
        e.encode_stored(self.pp_economic_group, storage)?;
        e.encode_stored(self.pp_technical_group, storage)?;
        e.encode_stored(self.pp_governance_group, storage)?;
        e.encode_stored(self.treasury_withdrawal, storage)?;

        Ok(())
    }
}

impl fmt::Display for DRepVotingThresholds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // NOTE: destructuring for completeness static checks
        let DRepVotingThresholds {
            motion_no_confidence,
            committee_normal,
            committee_no_confidence,
            update_constitution,
            hard_fork_initiation,
            pp_network_group,
            pp_economic_group,
            pp_technical_group,
            pp_governance_group,
            treasury_withdrawal,
        } = self;

        write!(
            f,
            "{{ \
            committee_normal={committee_normal}, \
            committee_no_confidence={committee_no_confidence}, \
            motion_no_confidence={motion_no_confidence}, \
            treasury_withdrawal={treasury_withdrawal}, \
            update_constitution={update_constitution}, \
            pp_network_group={pp_network_group}, \
            pp_economic_group={pp_economic_group}, \
            pp_technical_group={pp_technical_group}, \
            pp_governance_group={pp_governance_group}, \
            hard_fork_initiation={hard_fork_initiation} \
            }}",
        )
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for DRepVotingThresholds {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        any::<[UnitRationalNumber; 10]>()
            .prop_map(
                |[
                    motion_no_confidence,
                    committee_normal,
                    committee_no_confidence,
                    update_constitution,
                    hard_fork_initiation,
                    pp_network_group,
                    pp_economic_group,
                    pp_technical_group,
                    pp_governance_group,
                    treasury_withdrawal,
                ]| DRepVotingThresholds {
                    motion_no_confidence,
                    committee_normal,
                    committee_no_confidence,
                    update_constitution,
                    hard_fork_initiation,
                    pp_network_group,
                    pp_economic_group,
                    pp_technical_group,
                    pp_governance_group,
                    treasury_withdrawal,
                },
            )
            .boxed()
    }
}
