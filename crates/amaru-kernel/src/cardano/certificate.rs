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

#[cfg(any(test, feature = "test-utils"))]
use crate::cbor::EncoderExt;
pub use crate::{
    Anchor, Credential, DRep, Epoch, Hash, Lovelace, PoolId, PoolMetadata, RationalNumber, Relay, RewardAccount, cbor,
    size::{KEY, VRF_KEY},
};
use crate::{PoolParams, ProtocolVersion, cbor::DecoderExt};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Certificate {
    StakeRegistration(Credential),
    StakeDeregistration(Credential),
    StakeDelegation(Credential, PoolId),
    PoolRegistration(Box<PoolParams>),
    PoolRetirement(PoolId, Epoch),
    Reg(Credential, Lovelace),
    UnReg(Credential, Lovelace),
    VoteDeleg(Credential, DRep),
    StakeVoteDeleg(Credential, PoolId, DRep),
    StakeRegDeleg(Credential, PoolId, Lovelace),
    VoteRegDeleg(Credential, DRep, Lovelace),
    StakeVoteRegDeleg(Credential, PoolId, DRep, Lovelace),
    AuthCommitteeHot(Credential, Credential),
    ResignCommitteeCold(Credential, Option<Box<Anchor>>),
    RegDRepCert(Credential, Lovelace, Option<Box<Anchor>>),
    UnRegDRepCert(Credential, Lovelace),
    UpdateDRepCert(Credential, Option<Box<Anchor>>),
}

#[cfg(any(test, feature = "test-utils"))]
impl cbor::encode::Encode<cbor::Storage> for Certificate {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        match self {
            Self::StakeRegistration(a) => {
                e.array(2)?;
                e.u16(0)?;
                e.encode_stored(a, storage)?;
            }

            Self::StakeDeregistration(a) => {
                e.array(2)?;
                e.u16(1)?;
                e.encode_stored(a, storage)?;
            }

            Self::StakeDelegation(a, b) => {
                e.array(3)?;
                e.u16(2)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
            }

            Self::PoolRegistration(params) => {
                let PoolParams { id: operator, vrf, pledge, cost, margin, reward_account, owners, relays, metadata } =
                    params.as_ref();

                e.array(10)?;
                e.u16(3)?;

                e.encode_stored(operator, storage)?;
                e.encode_stored(vrf, storage)?;
                e.encode_stored(pledge, storage)?;
                e.encode_stored(cost, storage)?;
                e.encode_stored(margin, storage)?;
                e.encode_stored(reward_account, storage)?;
                e.encode_stored(owners, storage)?;
                e.encode_stored(relays, storage)?;
                e.encode_stored(metadata, storage)?;
            }

            Self::PoolRetirement(a, b) => {
                e.array(3)?;
                e.u16(4)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
            }

            // 5 and 6 removed since the Conway era
            Self::Reg(a, b) => {
                e.array(3)?;
                e.u16(7)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
            }

            Self::UnReg(a, b) => {
                e.array(3)?;
                e.u16(8)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
            }

            Self::VoteDeleg(a, b) => {
                e.array(3)?;
                e.u16(9)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
            }

            Self::StakeVoteDeleg(a, b, c) => {
                e.array(4)?;
                e.u16(10)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
                e.encode_stored(c, storage)?;
            }

            Self::StakeRegDeleg(a, b, c) => {
                e.array(4)?;
                e.u16(11)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
                e.encode_stored(c, storage)?;
            }

            Self::VoteRegDeleg(a, b, c) => {
                e.array(4)?;
                e.u16(12)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
                e.encode_stored(c, storage)?;
            }

            Self::StakeVoteRegDeleg(a, b, c, d) => {
                e.array(5)?;
                e.u16(13)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
                e.encode_stored(c, storage)?;
                e.encode_stored(d, storage)?;
            }

            Self::AuthCommitteeHot(a, b) => {
                e.array(3)?;
                e.u16(14)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
            }

            Self::ResignCommitteeCold(a, b) => {
                e.array(3)?;
                e.u16(15)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
            }

            Self::RegDRepCert(a, b, c) => {
                e.array(4)?;
                e.u16(16)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
                e.encode_stored(c, storage)?;
            }

            Self::UnRegDRepCert(a, b) => {
                e.array(3)?;
                e.u16(17)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
            }

            Self::UpdateDRepCert(a, b) => {
                e.array(3)?;
                e.u16(18)?;
                e.encode_stored(a, storage)?;
                e.encode_stored(b, storage)?;
            }
        }

        Ok(())
    }
}

impl<'b> cbor::decode::Decode<'b, ProtocolVersion> for Certificate {
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            let variant = d.u16()?;

            match variant {
                0 => {
                    assert_len(2)?;
                    let a = d.decode_versioned(version)?;
                    Ok(Self::StakeRegistration(a))
                }

                1 => {
                    assert_len(2)?;
                    let a = d.decode_versioned(version)?;
                    Ok(Self::StakeDeregistration(a))
                }

                2 => {
                    assert_len(3)?;
                    let a = d.decode_versioned(version)?;
                    let b = d.decode_versioned(version)?;
                    Ok(Self::StakeDelegation(a, b))
                }

                3 => {
                    assert_len(10)?;
                    let id = d.decode_versioned(version)?;
                    let vrf = d.decode_versioned(version)?;
                    let pledge = d.decode_versioned(version)?;
                    let cost = d.decode_versioned(version)?;
                    let margin = d.decode_versioned(version)?;
                    let reward_account = d.decode_versioned(version)?;
                    let owners = d.decode_versioned(version)?;
                    let relays = d.decode_versioned(version)?;
                    let metadata = d.decode_versioned(version)?;

                    Ok(Self::PoolRegistration(Box::new(PoolParams {
                        id,
                        vrf,
                        pledge,
                        cost,
                        margin,
                        reward_account,
                        owners,
                        relays,
                        metadata,
                    })))
                }

                4 => {
                    assert_len(3)?;
                    let a = d.decode_versioned(version)?;
                    let b = d.decode_versioned(version)?;
                    Ok(Self::PoolRetirement(a, b))
                }

                // 5 and 6 removed since the Conway era
                7 => {
                    assert_len(3)?;
                    let a = d.decode_versioned(version)?;
                    let b = d.decode_versioned(version)?;
                    Ok(Self::Reg(a, b))
                }

                8 => {
                    assert_len(3)?;
                    let a = d.decode_versioned(version)?;
                    let b = d.decode_versioned(version)?;
                    Ok(Self::UnReg(a, b))
                }

                9 => {
                    assert_len(3)?;
                    let a = d.decode_versioned(version)?;
                    let b = d.decode_versioned(version)?;
                    Ok(Self::VoteDeleg(a, b))
                }

                10 => {
                    assert_len(4)?;
                    let a = d.decode_versioned(version)?;
                    let b = d.decode_versioned(version)?;
                    let c = d.decode_versioned(version)?;
                    Ok(Self::StakeVoteDeleg(a, b, c))
                }

                11 => {
                    assert_len(4)?;
                    let a = d.decode_versioned(version)?;
                    let b = d.decode_versioned(version)?;
                    let c = d.decode_versioned(version)?;
                    Ok(Self::StakeRegDeleg(a, b, c))
                }

                12 => {
                    assert_len(4)?;
                    let a = d.decode_versioned(version)?;
                    let b = d.decode_versioned(version)?;
                    let c = d.decode_versioned(version)?;
                    Ok(Self::VoteRegDeleg(a, b, c))
                }

                13 => {
                    assert_len(5)?;
                    let a = d.decode_versioned(version)?;
                    let b = d.decode_versioned(version)?;
                    let c = d.decode_versioned(version)?;
                    let d = d.decode_versioned(version)?;
                    Ok(Self::StakeVoteRegDeleg(a, b, c, d))
                }

                14 => {
                    assert_len(3)?;
                    let a = d.decode_versioned(version)?;
                    let b = d.decode_versioned(version)?;
                    Ok(Self::AuthCommitteeHot(a, b))
                }

                15 => {
                    assert_len(3)?;
                    let a = d.decode_versioned(version)?;
                    let b = d.decode_versioned(version)?;
                    Ok(Self::ResignCommitteeCold(a, b))
                }

                16 => {
                    assert_len(4)?;
                    let a = d.decode_versioned(version)?;
                    let b = d.decode_versioned(version)?;
                    let c = d.decode_versioned(version)?;
                    Ok(Self::RegDRepCert(a, b, c))
                }

                17 => {
                    assert_len(3)?;
                    let a = d.decode_versioned(version)?;
                    let b = d.decode_versioned(version)?;
                    Ok(Self::UnRegDRepCert(a, b))
                }

                18 => {
                    assert_len(3)?;
                    let a = d.decode_versioned(version)?;
                    let b = d.decode_versioned(version)?;
                    Ok(Self::UpdateDRepCert(a, b))
                }

                _ => Err(cbor::decode::Error::message("unknown variant id for certificate")),
            }
        })
    }
}
