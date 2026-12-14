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

use thiserror::Error;

use crate::{
    Ed25519Signature, ProtocolVersion, VerificationKey, cbor,
    cbor::{DecoderExt, EncoderExt},
    ed25519,
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VerificationKeyWitness {
    pub verification_key: VerificationKey,
    pub signature: Ed25519Signature,
}

impl cbor::Encode<ProtocolVersion> for VerificationKeyWitness {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        version: &mut ProtocolVersion,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.encode_versioned((&self.verification_key, &self.signature), version)?.ok()
    }
}

impl<'b> cbor::Decode<'b, ProtocolVersion> for VerificationKeyWitness {
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(2)?;
            Ok(Self { verification_key: d.decode_versioned(version)?, signature: d.decode_versioned(version)? })
        })
    }
}

#[derive(Debug, Error)]
#[error("invalid signature for given key")]
pub struct InvalidEd25519Signature;

pub fn verify_ed25519_signature(
    verification_key: &VerificationKey,
    signature: &Ed25519Signature,
    message: &[u8],
) -> Result<(), InvalidEd25519Signature> {
    let public_key =
        ed25519::VerifyingKey::try_from(verification_key.as_slice()).map_err(|_| InvalidEd25519Signature)?;

    let signature = ed25519::Signature::from_bytes(signature.as_array());

    public_key.verify_strict(message, &signature).map_err(|_| InvalidEd25519Signature)
}
