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

use std::collections::BTreeMap;

#[cfg(any(test, feature = "test-utils"))]
use proptest::{
    collection,
    prelude::{Arbitrary, BoxedStrategy, Just, Strategy, any, prop_oneof},
};

use crate::{
    Constitution, Credential, Epoch, Hash, KeyValuePairs, Lovelace, ProposalId, ProtocolParamUpdate, ProtocolVersion,
    RewardAccount, Set, UnitRationalNumber, cbor, cbor::EncoderExt, hash,
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GovernanceAction {
    ParameterChange(Option<ProposalId>, Box<ProtocolParamUpdate>, Option<Hash<{ hash::size::SCRIPT }>>),
    HardForkInitiation(Option<ProposalId>, ProtocolVersion),
    TreasuryWithdrawals(BTreeMap<RewardAccount, Lovelace>, Option<Hash<{ hash::size::SCRIPT }>>),
    NoConfidence(Option<ProposalId>),
    // TODO: align types with ConstitutionalCommitteeUpdate
    UpdateCommittee(Option<ProposalId>, Set<Credential>, KeyValuePairs<Credential, Epoch>, UnitRationalNumber),
    NewConstitution(Option<ProposalId>, Constitution),
    Information,
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as the action proposed in a transaction body.
/// - To decode data stored in the database: as the action in a stored proposal.
impl<'b, C: cbor::HasDecodingContext> cbor::decode::Decode<'b, C> for GovernanceAction {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            let variant = d.u16()?;

            match variant {
                0 => {
                    assert_len(4)?;
                    let a = d.decode_with(ctx)?;
                    let b = d.decode_with(ctx)?;
                    let c = d.decode_with(ctx)?;
                    Ok(Self::ParameterChange(a, b, c))
                }

                1 => {
                    assert_len(3)?;
                    let a = d.decode_with(ctx)?;
                    let b = d.decode_with(ctx)?;
                    Ok(Self::HardForkInitiation(a, b))
                }

                2 => {
                    assert_len(3)?;
                    // The ledger holds the withdrawals in a `Map`, so they are kept in key order
                    // rather than in the order they arrived in, and a repeated key is an error.
                    let a = cbor::btree_map_with_unique_keys(d, ctx)?;
                    let b = d.decode_with(ctx)?;
                    Ok(Self::TreasuryWithdrawals(a, b))
                }

                3 => {
                    assert_len(2)?;
                    let a = d.decode_with(ctx)?;
                    Ok(Self::NoConfidence(a))
                }

                4 => {
                    assert_len(5)?;
                    let a = d.decode_with(ctx)?;
                    let b = d.decode_with(ctx)?;
                    let c = d.decode_with(ctx)?;
                    let d = d.decode_with(ctx)?;
                    Ok(Self::UpdateCommittee(a, b, c, d))
                }

                5 => {
                    assert_len(3)?;
                    let a = d.decode_with(ctx)?;
                    let b = d.decode_with(ctx)?;
                    Ok(Self::NewConstitution(a, b))
                }

                6 => {
                    assert_len(1)?;
                    Ok(Self::Information)
                }
                _ => Err(cbor::decode::Error::message("unknown variant id for governance action")),
            }
        })
    }
}

impl cbor::encode::Encode<cbor::Storage> for GovernanceAction {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        match self {
            Self::ParameterChange(a, b, c) => {
                e.array(4)?;
                e.u16(0)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
                e.encode_stored(c, storage)?;
            }

            Self::HardForkInitiation(a, b) => {
                e.array(3)?;
                e.u16(1)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
            }

            Self::TreasuryWithdrawals(a, b) => {
                e.array(3)?;
                e.u16(2)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
            }

            Self::NoConfidence(a) => {
                e.array(2)?;
                e.u16(3)?;
                e.encode_stored(a, storage)?;
            }

            Self::UpdateCommittee(a, b, c, d) => {
                e.array(5)?;
                e.u16(4)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
                e.encode_stored(c, storage)?;
                e.encode_stored(d, storage)?;
            }

            Self::NewConstitution(a, b) => {
                e.array(3)?;
                e.u16(5)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
            }

            Self::Information => {
                e.array(1)?;
                e.u16(6)?;
            }
        }

        Ok(())
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for GovernanceAction {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        let parameter_change =
            (any::<Option<ProposalId>>(), any::<ProtocolParamUpdate>(), any::<Option<Hash<{ hash::size::SCRIPT }>>>())
                .prop_map(|(parent, update, guardrails)| {
                    GovernanceAction::ParameterChange(parent, Box::new(update), guardrails)
                });

        let hard_fork_initiation = (any::<Option<ProposalId>>(), any::<ProtocolVersion>())
            .prop_map(|(parent, version)| GovernanceAction::HardForkInitiation(parent, version));

        let treasury_withdrawals = (
            collection::btree_map(any::<RewardAccount>(), any::<Lovelace>(), 0..3),
            any::<Option<Hash<{ hash::size::SCRIPT }>>>(),
        )
            .prop_map(|(withdrawals, guardrails)| GovernanceAction::TreasuryWithdrawals(withdrawals, guardrails));

        let no_confidence = any::<Option<ProposalId>>().prop_map(GovernanceAction::NoConfidence);

        let update_committee = (
            any::<Option<ProposalId>>(),
            collection::btree_set(any::<Credential>(), 0..3),
            collection::btree_map(any::<Credential>(), any::<Epoch>(), 0..3),
            any::<UnitRationalNumber>(),
        )
            .prop_map(|(parent, to_remove, to_add, quorum)| {
                GovernanceAction::UpdateCommittee(
                    parent,
                    to_remove.into_iter().collect(),
                    KeyValuePairs::from(to_add),
                    quorum,
                )
            });

        let new_constitution = (any::<Option<ProposalId>>(), any::<Constitution>())
            .prop_map(|(parent, constitution)| GovernanceAction::NewConstitution(parent, constitution));

        prop_oneof![
            parameter_change,
            hard_fork_initiation,
            treasury_withdrawals,
            no_confidence,
            update_committee,
            new_constitution,
            Just(GovernanceAction::Information),
        ]
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;
    use crate::BytesExt;

    #[test_case(&[0x81, 0x06] => matches Ok(GovernanceAction::Information))]
    #[test_case(&[0x9f, 0x06, 0xff] => matches Ok(GovernanceAction::Information))]
    #[test_case(&[0x82, 0x06, 0x00] => matches Err(e) if e.to_string().contains("array length mismatch"))]
    #[test_case(&[0x9f, 0x06, 0x00, 0xff] => matches Err(e) if e.to_string().contains("excess terms"))]
    #[test_case(&[0x82, 0x03, 0xf6] => matches Ok(GovernanceAction::NoConfidence(None)))]
    #[test_case(&[0x83, 0x03, 0xf6, 0xf6] => matches Err(e) if e.to_string().contains("array length mismatch"))]
    fn decode_checks_array_length(bytes: &[u8]) -> Result<GovernanceAction, cbor::decode::Error> {
        bytes.decode_versioned_default_no_leftovers()
    }
}
