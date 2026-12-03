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

use crate::{Hash, HeaderVersionInfo, OperationalCert, VerificationKey, VrfCert, cbor, vrf};

/// The header body of Dijkstra: the ten Praos fields followed by two fields for Leios.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DijkstraHeaderBody {
    pub block_number: u64,

    pub slot: u64,

    pub prev_hash: Option<Hash<32>>,

    pub issuer_verification_key: VerificationKey,

    pub vrf_verification_key: vrf::PublicKey,

    pub vrf_result: VrfCert,

    pub block_body_size: u32,

    pub block_body_hash: Hash<32>,

    pub operational_cert: OperationalCert,

    pub header_version_info: HeaderVersionInfo,

    pub block_body_contains_leios_cert: bool,

    pub eb_references_announcement: Option<EbReferencesAnnouncement>,
}

impl DijkstraHeaderBody {
    /// Number of top-level CBOR fields in a serialized header body.
    pub const CBOR_FIELD_COUNT: u64 = 12;
}

/// An announced endorser block: `[eb_hash : hash32, eb_size : uint .size 4]`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EbReferencesAnnouncement {
    pub eb_hash: Hash<32>,

    pub eb_size: u32,
}

impl<C: cbor::HasProtocolVersion> cbor::Encode<C> for DijkstraHeaderBody {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(Self::CBOR_FIELD_COUNT)?;
        e.encode_with(self.block_number, ctx)?;
        e.encode_with(self.slot, ctx)?;
        e.encode_with(self.prev_hash, ctx)?;
        e.encode_with(self.issuer_verification_key, ctx)?;
        e.encode_with(self.vrf_verification_key, ctx)?;
        e.encode_with(&self.vrf_result, ctx)?;
        e.encode_with(self.block_body_size, ctx)?;
        e.encode_with(self.block_body_hash, ctx)?;
        e.encode_with(&self.operational_cert, ctx)?;
        e.encode_with(self.header_version_info, ctx)?;
        e.encode_with(self.block_body_contains_leios_cert, ctx)?;
        match &self.eb_references_announcement {
            Some(announcement) => e.encode_with(announcement, ctx)?,
            None => e.null()?,
        };
        Ok(())
    }
}

impl<'b, C: cbor::HasProtocolVersion> cbor::Decode<'b, C> for DijkstraHeaderBody {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(Self::CBOR_FIELD_COUNT)?;
            Ok(Self {
                block_number: d.decode_with(ctx)?,
                slot: d.decode_with(ctx)?,
                prev_hash: d.decode_with(ctx)?,
                issuer_verification_key: d.decode_with(ctx)?,
                vrf_verification_key: d.decode_with(ctx)?,
                vrf_result: d.decode_with(ctx)?,
                block_body_size: d.decode_with(ctx)?,
                block_body_hash: d.decode_with(ctx)?,
                operational_cert: d.decode_with(ctx)?,
                header_version_info: d.decode_with(ctx)?,
                block_body_contains_leios_cert: d.decode_with(ctx)?,
                eb_references_announcement: d.decode_with(ctx)?,
            })
        })
    }
}

impl<C: cbor::HasProtocolVersion> cbor::Encode<C> for EbReferencesAnnouncement {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?;
        e.encode_with(self.eb_hash, ctx)?;
        e.u32(self.eb_size)?;
        Ok(())
    }
}

impl<'b, C: cbor::HasProtocolVersion> cbor::Decode<'b, C> for EbReferencesAnnouncement {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(2)?;
            Ok(Self { eb_hash: d.decode_with(ctx)?, eb_size: d.u32()? })
        })
    }
}
