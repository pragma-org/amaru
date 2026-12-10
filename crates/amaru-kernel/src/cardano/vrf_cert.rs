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

use crate::{Bytes, cardano::fixed_bytes::FixedBytes, cbor, protocol_version::PROTOCOL_VERSION_12};

pub const VRF_PROOF: usize = 80;

/// Size of the output of a VRF certificate.
pub const VRF_OUTPUT: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, cbor::Encode)]
#[cbor(context_bound = "crate::cbor::HasProtocolVersion")]
pub struct VrfCert {
    #[n(0)]
    pub output: Bytes,
    #[n(1)]
    pub proof: FixedBytes<VRF_PROOF>,
}

/// Up to protocol version 11 the ledger reads this record with `enforceSize`, which asks for the array
/// length outright, so an indefinite-length encoding is rejected. From protocol version 12 both forms
/// are accepted.
impl<'b, C: cbor::HasProtocolVersion> cbor::Decode<'b, C> for VrfCert {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        let protocol_version = ctx.protocol_version();
        cbor::heterogeneous_array_v12(d, ctx, 2, |d, ctx| {
            let output: Bytes = d.decode_with(ctx)?;
            if protocol_version >= PROTOCOL_VERSION_12 && output.len() != VRF_OUTPUT {
                return Err(cbor::decode::Error::message(format!(
                    "the output of a VRF certificate must have {VRF_OUTPUT} bytes, not {}",
                    output.len()
                )));
            }
            Ok(Self { output, proof: d.decode_with(ctx)? })
        })
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;
    use crate::protocol_version::{PROTOCOL_VERSION_10, PROTOCOL_VERSION_12};

    /// Before protocol version 12 the ledger reads this record with `enforceSize`, which asks for the
    /// array length outright, so indefinite-length encodings are rejected. Any extra element is rejected
    /// at every version.
    #[test_case(PROTOCOL_VERSION_10, definite()   => matches Ok(_)  ; "definite before v12")]
    #[test_case(PROTOCOL_VERSION_12, definite()   => matches Ok(_)  ; "definite from v12")]
    #[test_case(PROTOCOL_VERSION_10, indefinite() => matches Err(_) ; "indefinite before v12")]
    #[test_case(PROTOCOL_VERSION_12, indefinite() => matches Ok(_)  ; "indefinite from v12")]
    #[test_case(PROTOCOL_VERSION_10, too_long()   => matches Err(_) ; "three elements")]
    fn decode_requires_a_definite_two_element_array(
        mut version: crate::ProtocolVersion,
        bytes: Vec<u8>,
    ) -> Result<VrfCert, cbor::decode::Error> {
        cbor::from_cbor_no_leftovers_with(&bytes, &mut version)
    }

    /// Starting from v12 the output of the certificate must be exactly 64 bytes.
    #[test_case(PROTOCOL_VERSION_10, certificate(63) => matches Ok(_)  ; "63 bytes before v12")]
    #[test_case(PROTOCOL_VERSION_10, certificate(65) => matches Ok(_)  ; "65 bytes before v12")]
    #[test_case(PROTOCOL_VERSION_12, certificate(63) => matches Err(_) ; "63 bytes from v12")]
    #[test_case(PROTOCOL_VERSION_12, certificate(65) => matches Err(_) ; "65 bytes from v12")]
    #[test_case(PROTOCOL_VERSION_12, certificate(0)  => matches Err(_) ; "no bytes from v12")]
    fn the_output_has_64_bytes_from_protocol_version_12(
        mut version: crate::ProtocolVersion,
        bytes: Vec<u8>,
    ) -> Result<VrfCert, cbor::decode::Error> {
        cbor::from_cbor_no_leftovers_with(&bytes, &mut version)
    }

    // HELPERS

    /// `[h'00..00', h'00..00']`, a well-formed certificate.
    fn definite() -> Vec<u8> {
        certificate(VRF_OUTPUT)
    }

    /// A definite-length certificate with an output of `output_size` bytes.
    fn certificate(output_size: usize) -> Vec<u8> {
        [
            vec![0x82, 0x58, output_size as u8],
            vec![0x00; output_size],
            vec![0x58, VRF_PROOF as u8],
            vec![0x00; VRF_PROOF],
        ]
        .concat()
    }

    /// The same two elements in an indefinite-length array.
    fn indefinite() -> Vec<u8> {
        let mut bytes = definite();
        bytes[0] = 0x9f;
        bytes.push(0xff);
        bytes
    }

    /// A third element appended to the definite form.
    fn too_long() -> Vec<u8> {
        let mut bytes = definite();
        bytes[0] = 0x83;
        bytes.push(0x00);
        bytes
    }
}
