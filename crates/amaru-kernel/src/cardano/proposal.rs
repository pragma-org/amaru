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

use crate::{Anchor, GovernanceAction, Lovelace, ProposalId, RewardAccount, cbor, cbor::EncoderExt};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Proposal {
    pub deposit: Lovelace,
    pub reward_account: RewardAccount,
    pub gov_action: GovernanceAction,
    pub anchor: Anchor,
}

impl Proposal {
    pub fn parent(&self) -> Option<&ProposalId> {
        use GovernanceAction::*;
        match &self.gov_action {
            ParameterChange(parent, _, _)
            | HardForkInitiation(parent, _)
            | NoConfidence(parent)
            | UpdateCommittee(parent, _, _, _)
            | NewConstitution(parent, _) => parent.as_ref(),
            TreasuryWithdrawals(..) | Information => None,
        }
    }
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as a proposal in a transaction body.
/// - To decode data stored in the database: as the proposal in a governance proposal row.
impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for Proposal {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array_v12(d, ctx, 4, |d, ctx| {
            Ok(Self {
                deposit: d.decode_with(ctx)?,
                reward_account: d.decode_with(ctx)?,
                gov_action: d.decode_with(ctx)?,
                anchor: d.decode_with(ctx)?,
            })
        })
    }
}

impl cbor::Encode<cbor::Storage> for Proposal {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(4)?;

        e.encode_stored(self.deposit, storage)?;
        e.encode_stored(self.reward_account, storage)?;
        e.encode_stored(&self.gov_action, storage)?;
        e.encode_stored(&self.anchor, storage)?;

        Ok(())
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for Proposal {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        (any::<Lovelace>(), any::<RewardAccount>(), any::<GovernanceAction>(), any::<Anchor>())
            .prop_map(|(deposit, reward_account, gov_action, anchor)| Proposal {
                deposit,
                reward_account,
                gov_action,
                anchor,
            })
            .boxed()
    }
}
