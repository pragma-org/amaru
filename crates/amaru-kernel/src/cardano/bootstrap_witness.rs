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
    Bytes, ChainCode, Ed25519Signature, ProtocolVersion, VerificationKey, cbor,
    cbor::{DecoderExt, EncoderExt},
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BootstrapWitness {
    pub public_key: VerificationKey,
    pub signature: Ed25519Signature,
    pub chain_code: ChainCode,
    pub attributes: Bytes,
}

impl cbor::Encode<ProtocolVersion> for BootstrapWitness {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        version: &mut ProtocolVersion,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.encode_versioned((&self.public_key, &self.signature, &self.chain_code, &self.attributes), version)?.ok()
    }
}

impl<'b> cbor::Decode<'b, ProtocolVersion> for BootstrapWitness {
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(4)?;
            Ok(Self {
                public_key: d.decode_versioned(version)?,
                signature: d.decode_versioned(version)?,
                chain_code: d.decode_versioned(version)?,
                attributes: d.decode_versioned(version)?,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;
    use crate::{ByronAddress, BytesExt, Hash, ToVersionedCbor, hash, include_cbor};

    macro_rules! fixture {
        ($hash:literal) => {
            (include_cbor!(concat!("bootstrap_witnesses/", $hash, ".cbor"), crate::PROTOCOL_VERSION_11), hash!($hash))
        };
    }

    #[test_case(fixture!("232b6238656c07529e08b152f669507e58e2cb7491d0b586d9dbe425"))]
    #[test_case(fixture!("323ea3dd5b510b1bd5380b413477179df9a6de89027fd817207f32c6"))]
    #[test_case(fixture!("59f44fd32ee319bcea9a51e7b84d7c4cb86f7b9b12f337f6ca9e9c85"))]
    #[test_case(fixture!("65b1fe57f0ed455254aacf1486c448d7f34038c4c445fa905de33d8e"))]
    #[test_case(fixture!("a5a8b29a838ce9525ce6c329c99dc89a31a7d8ae36a844eef55d7eb9"))]
    fn to_root_key_hash((bootstrap_witness, root): (BootstrapWitness, Hash<28>)) {
        assert_eq!(ByronAddress::root(&bootstrap_witness), root)
    }

    #[test]
    fn rejects_an_array_with_more_than_four_elements() {
        let (witness, _): (BootstrapWitness, Hash<28>) =
            fixture!("232b6238656c07529e08b152f669507e58e2cb7491d0b586d9dbe425");

        let mut bytes = witness.encode_versioned_default();
        assert_eq!(bytes[0], 0x84, "the witness encodes as a four-element array");
        bytes[0] = 0x85;
        bytes.push(0x00);

        assert!(
            bytes.decode_versioned_default_no_leftovers::<BootstrapWitness>().is_err(),
            "a fifth element must be rejected"
        );
    }
}
