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

use crate::{
    ConwayHeaderBody, DijkstraHeaderBody, Hash, OperationalCert, ProtocolVersion, VerificationKey, VrfCert, cbor,
    protocol_version::PROTOCOL_VERSION_12, vrf,
};

/// The body of a block header, in the layout of the era that produced the block.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HeaderBody {
    Conway(ConwayHeaderBody),
    Dijkstra(DijkstraHeaderBody),
}

/// Read a field that both layouts have.
macro_rules! common_field {
    ($self:ident, $field:ident) => {
        match $self {
            HeaderBody::Conway(body) => &body.$field,
            HeaderBody::Dijkstra(body) => &body.$field,
        }
    };
}

/// Write a field that both layouts have.
#[cfg(any(test, feature = "test-utils"))]
macro_rules! set_common_field {
    ($self:ident, $field:ident, $value:expr) => {
        match $self {
            HeaderBody::Conway(body) => body.$field = $value,
            HeaderBody::Dijkstra(body) => body.$field = $value,
        }
    };
}

impl HeaderBody {
    pub fn block_number(&self) -> u64 {
        *common_field!(self, block_number)
    }

    pub fn slot(&self) -> u64 {
        *common_field!(self, slot)
    }

    pub fn prev_hash(&self) -> Option<Hash<32>> {
        *common_field!(self, prev_hash)
    }

    pub fn issuer_verification_key(&self) -> &VerificationKey {
        common_field!(self, issuer_verification_key)
    }

    pub fn vrf_verification_key(&self) -> &vrf::PublicKey {
        common_field!(self, vrf_verification_key)
    }

    pub fn vrf_result(&self) -> &VrfCert {
        common_field!(self, vrf_result)
    }

    pub fn block_body_size(&self) -> u32 {
        *common_field!(self, block_body_size)
    }

    pub fn block_body_hash(&self) -> Hash<32> {
        *common_field!(self, block_body_hash)
    }

    pub fn operational_cert(&self) -> &OperationalCert {
        common_field!(self, operational_cert)
    }

    /// The major protocol version that the header reports.
    ///
    /// A Conway header reports the version of its block. A Dijkstra header reports the highest major version that
    /// its producer supports.
    pub fn header_major_version(&self) -> u32 {
        match self {
            HeaderBody::Conway(body) => body.protocol_version.major(),
            HeaderBody::Dijkstra(body) => body.header_version_info.highest_supported_major_version,
        }
    }

    /// The protocol version that the header reports.
    ///
    /// A Dijkstra header only reports the highest major version its producer supports, so the minor number is zero.
    pub fn protocol_version(&self) -> ProtocolVersion {
        match self {
            HeaderBody::Conway(body) => body.protocol_version,
            HeaderBody::Dijkstra(body) => {
                ProtocolVersion::new(body.header_version_info.highest_supported_major_version, 0)
            }
        }
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_block_number(&mut self, block_number: u64) {
        set_common_field!(self, block_number, block_number)
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_slot(&mut self, slot: u64) {
        set_common_field!(self, slot, slot)
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_prev_hash(&mut self, prev_hash: Option<Hash<32>>) {
        set_common_field!(self, prev_hash, prev_hash)
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_block_body_size(&mut self, block_body_size: u32) {
        set_common_field!(self, block_body_size, block_body_size)
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_vrf_output(&mut self, output: crate::Bytes) {
        match self {
            HeaderBody::Conway(body) => body.vrf_result.output = output,
            HeaderBody::Dijkstra(body) => body.vrf_result.output = output,
        }
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_block_body_hash(&mut self, block_body_hash: Hash<32>) {
        set_common_field!(self, block_body_hash, block_body_hash)
    }
}

impl<C: cbor::HasProtocolVersion> cbor::Encode<C> for HeaderBody {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        match self {
            HeaderBody::Conway(body) => body.encode(e, ctx),
            HeaderBody::Dijkstra(body) => body.encode(e, ctx),
        }
    }
}

impl<'b, C: cbor::HasProtocolVersion> cbor::Decode<'b, C> for HeaderBody {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        let is_dijkstra = match d.probe().array()? {
            Some(len) => len == DijkstraHeaderBody::CBOR_FIELD_COUNT,
            None => ctx.protocol_version() >= PROTOCOL_VERSION_12,
        };
        if is_dijkstra {
            Ok(HeaderBody::Dijkstra(d.decode_with(ctx)?))
        } else {
            Ok(HeaderBody::Conway(d.decode_with(ctx)?))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        EbReferencesAnnouncement, HeaderVersionInfo,
        cardano::vrf_cert::VRF_OUTPUT,
        cbor,
        protocol_version::{PROTOCOL_VERSION_11, PROTOCOL_VERSION_12},
    };

    fn conway_body() -> ConwayHeaderBody {
        match crate::make_header(7, 42, Some(Hash::new([1; 32]))).body() {
            HeaderBody::Conway(body) => body.clone(),
            HeaderBody::Dijkstra(_) => unreachable!("test headers are Conway headers"),
        }
    }

    fn dijkstra_body(eb_references_announcement: Option<EbReferencesAnnouncement>) -> HeaderBody {
        let ConwayHeaderBody {
            block_number,
            slot,
            prev_hash,
            issuer_verification_key,
            vrf_verification_key,
            vrf_result,
            block_body_size,
            block_body_hash,
            operational_cert,
            ..
        } = conway_body();
        let vrf_result = VrfCert { output: crate::Bytes::from(vec![0; VRF_OUTPUT]), ..vrf_result };
        HeaderBody::Dijkstra(DijkstraHeaderBody {
            block_number,
            slot,
            prev_hash,
            issuer_verification_key,
            vrf_verification_key,
            vrf_result,
            block_body_size,
            block_body_hash,
            operational_cert,
            header_version_info: HeaderVersionInfo {
                highest_supported_major_version: 12,
                self_reported_software_tag: 3,
            },
            block_body_contains_leios_cert: true,
            eb_references_announcement,
        })
    }

    fn round_trip(body: &HeaderBody, protocol_version: ProtocolVersion) -> HeaderBody {
        let mut version = protocol_version;
        let bytes = cbor::to_cbor_with(body, &mut version);
        cbor::decode_with(&bytes, &mut version).unwrap()
    }

    #[test]
    fn conway_header_body_has_ten_fields() {
        let body = HeaderBody::Conway(conway_body());
        let bytes = cbor::to_cbor_with(&body, &mut { PROTOCOL_VERSION_11 });
        assert_eq!(bytes[0], 0x8a);
        assert_eq!(round_trip(&body, PROTOCOL_VERSION_11), body);
    }

    #[test]
    fn dijkstra_header_body_has_twelve_fields() {
        for announcement in [None, Some(EbReferencesAnnouncement { eb_hash: Hash::new([9; 32]), eb_size: 1234 })] {
            let body = dijkstra_body(announcement);
            let bytes = cbor::to_cbor_with(&body, &mut { PROTOCOL_VERSION_12 });
            assert_eq!(bytes[0], 0x8c);
            assert_eq!(round_trip(&body, PROTOCOL_VERSION_12), body);
        }
    }

    #[test]
    fn dijkstra_header_body_is_recognised_by_its_length_at_any_version() {
        let body = dijkstra_body(None);
        assert_eq!(round_trip(&body, PROTOCOL_VERSION_11), body);
    }

    #[test]
    fn other_field_counts_are_rejected() {
        let mut bytes = cbor::to_cbor_with(&HeaderBody::Conway(conway_body()), &mut { PROTOCOL_VERSION_11 });
        bytes[0] = 0x8b;
        assert!(cbor::decode_with::<_, HeaderBody>(&bytes, &mut { PROTOCOL_VERSION_11 }).is_err());
    }
}
