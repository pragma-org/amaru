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

use crate::{Ed25519Signature, KesPeriod, cardano::fixed_bytes::FixedBytes, cbor};

/// This data type requires an [EncodingContext](crate::cbor::HasEncodingContext):
/// - To encode data given a protocol version: as the issuer's certificate in a forged header.
/// - To encode data stored in the database: as part of a header in the chain store.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, cbor::Encode)]
#[cbor(context_bound = "crate::cbor::HasEncodingContext")]
pub struct OperationalCert {
    #[n(0)]
    // TODO: Should use kes::PublicKey
    //
    // This requires moving the kes module to the kernel. As well as probably the other
    // crypto-related modules.
    pub operational_cert_kes_verification_key: FixedBytes<32>,

    #[n(1)]
    pub operational_cert_sequence_number: u64,

    #[n(2)]
    pub operational_cert_kes_period: KesPeriod,

    #[n(3)]
    pub operational_cert_sigma: Ed25519Signature,
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as the issuer's certificate in a peer's header.
/// - To decode data stored in the database: as the operational certificate in a stored header.
impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for OperationalCert {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(4)?;
            Ok(Self {
                operational_cert_kes_verification_key: d.decode_with(ctx)?,
                operational_cert_sequence_number: d.decode_with(ctx)?,
                operational_cert_kes_period: d.decode_with(ctx)?,
                operational_cert_sigma: d.decode_with(ctx)?,
            })
        })
    }
}
