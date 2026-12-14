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
use proptest::prelude::{Arbitrary, BoxedStrategy, Just, Strategy, any, prop_oneof};

use crate::{Credential, cbor, cbor::EncoderExt, utils::cbor::SerialisedAsArray};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum ConstitutionalCommitteeMemberStatus {
    DelegatedToHotCredential(Credential),

    // NOTE: ignored anchor on 'Resigned' status
    //
    // This contains an anchor on-the-wire. We ignore it entirely in the decoded version, although
    // we make sure it is properly decoded if present. This is because the anchor:
    //
    // 1. is completely useless to the ledger
    // 2. prevents the type from being `Copy`
    Resigned,
}

impl fmt::Display for ConstitutionalCommitteeMemberStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DelegatedToHotCredential(hot_credential) => write!(f, "delegated={hot_credential}"),
            Self::Resigned => write!(f, "resigned"),
        }
    }
}

impl TryFrom<ConstitutionalCommitteeMemberStatus> for Credential {
    type Error = ();
    fn try_from(status: ConstitutionalCommitteeMemberStatus) -> Result<Self, Self::Error> {
        match status {
            ConstitutionalCommitteeMemberStatus::DelegatedToHotCredential(hot_credential) => Ok(hot_credential),
            ConstitutionalCommitteeMemberStatus::Resigned => Err(()),
        }
    }
}

impl From<Credential> for ConstitutionalCommitteeMemberStatus {
    fn from(hot_credential: Credential) -> Self {
        Self::DelegatedToHotCredential(hot_credential)
    }
}

impl ConstitutionalCommitteeMemberStatus {
    /// Extract the hot credential from a status, if any is set.
    pub fn as_hot_credential(&self) -> Option<&Credential> {
        match self {
            Self::DelegatedToHotCredential(hot_credential) => Some(hot_credential),
            Self::Resigned => None,
        }
    }
}

impl cbor::encode::Encode<cbor::Storage> for ConstitutionalCommitteeMemberStatus {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?;

        match self {
            Self::DelegatedToHotCredential(hot_credential) => {
                e.u8(0)?;
                e.encode_stored(hot_credential, storage)?;
            }
            Self::Resigned => {
                e.u8(1)?;
                e.encode_stored(SerialisedAsArray(None::<crate::Anchor>), storage)?;
            }
        }

        Ok(())
    }
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as a committee member's status in a ledger snapshot.
/// - To decode data stored in the database: as the status field of a committee member row.
impl<'d, C: cbor::HasDecodingContext> cbor::decode::Decode<'d, C> for ConstitutionalCommitteeMemberStatus {
    fn decode(d: &mut cbor::Decoder<'d>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| match d.u8()? {
            0 => {
                assert_len(2)?;

                // NOTE: Legacy encoding of ConstitutionalCommitteeMemberStatus
                //
                // In the past, we would only encode the hot credential which share most of their
                // encoding with this type up-to-this point. Here we allow decoding Credential
                // directly.
                if matches!(d.datatype()?, cbor::Type::Bytes | cbor::Type::BytesIndef) {
                    return Ok(Self::DelegatedToHotCredential(Credential::KeyHash(d.decode_with(ctx)?)));
                }

                Ok(Self::DelegatedToHotCredential(d.decode_with(ctx)?))
            }
            1 => {
                assert_len(2)?;

                // NOTE: Legacy encoding of ConstitutionalCommitteeMemberStatus
                //
                // Same as above, but the variant '1', corresponding to a script hash.
                if matches!(d.datatype()?, cbor::Type::Bytes | cbor::Type::BytesIndef) {
                    return Ok(Self::DelegatedToHotCredential(Credential::ScriptHash(d.decode_with(ctx)?)));
                }

                d.decode_with::<_, SerialisedAsArray<Option<crate::Anchor>>>(ctx)?;

                Ok(Self::Resigned)
            }
            t => Err(cbor::decode::Error::message(format!(
                "unexpected ConstitutionalCommitteeMemberStatus variant: {t}; expected 0 or 1."
            ))),
        })
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for ConstitutionalCommitteeMemberStatus {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        prop_oneof![
            any::<Credential>().prop_map(ConstitutionalCommitteeMemberStatus::DelegatedToHotCredential),
            Just(ConstitutionalCommitteeMemberStatus::Resigned),
        ]
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use crate::{ConstitutionalCommitteeMemberStatus, Credential};

    proptest! {
        // ensure compatibility with legacy format.
        #[test]
        fn decode_from_stake_credential(stake_credential in any::<Credential>()) {
            use crate::{BytesExt, ToStoredCbor};

            let bytes = stake_credential.encode_stored_default();
            let status = bytes.decode_stored_default::<ConstitutionalCommitteeMemberStatus>().unwrap();

            assert_eq!(status, ConstitutionalCommitteeMemberStatus::DelegatedToHotCredential(stake_credential));
        }

        #[test]
        fn decode_with_anchor(anchor in any::<crate::Anchor>()) {
            use crate::{BytesExt, ToStoredCbor, utils::cbor::SerialisedAsArray};

            let bytes = (1, SerialisedAsArray(Some(anchor))).encode_stored_default();
            let status = bytes.decode_stored_default::<ConstitutionalCommitteeMemberStatus>().unwrap();

            assert_eq!(status, ConstitutionalCommitteeMemberStatus::Resigned)
        }
    }
}
