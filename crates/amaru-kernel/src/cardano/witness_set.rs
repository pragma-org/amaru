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

use amaru_minicbor_extra::encode_optional;

use crate::{
    BootstrapWitness, NativeScript, NonEmptyUniqueVec, NonEmptyVec, PlutusDataSet, PlutusScript, ProtocolVersion,
    Redeemers, VerificationKeyWitness, cbor, cbor::DecoderExt,
};

/// FIXME(cbor): Accidentally not a set
///
///   NonEmptyVec below are supposed to be a NonEmptySet where duplicates would fail to decode. But it isn't.
///   In the Haskell's codebsae, the default decoder for Set fails on duplicate starting from
///   v9 and above:
///
///   <https://github.com/IntersectMBO/cardano-ledger/blob/fe0af09c8667bf8ffdd17dd1a387515b9b0533bf/libs/cardano-ledger-binary/src/Cardano/Ledger/Binary/Decoding/Decoder.hs#L906-L928>.
///
///   However, the decoders for witnesses fields were (accidentally) overridden and did not use the
///   default `Set` implementation. So, duplicates were silently ignored instead of leading to
///   decoder failure (while still allowing a set tag, and still expecting at least one element):
///
///   <https://github.com/IntersectMBO/cardano-ledger/blob/fe0af09c8667bf8ffdd17dd1a387515b9b0533bf/eras/alonzo/impl/src/Cardano/Ledger/Alonzo/TxWits.hs#L610-L624>
///
///   Importantly, this behaviour is changing again in v12, back to being a non-empty set / maps.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct WitnessSet {
    pub verification_key_witness: Option<NonEmptyVec<VerificationKeyWitness>>,
    pub native_script: Option<NonEmptyVec<NativeScript>>,

    /// FIXME(cbor): Accidentally not a set
    ///
    /// See note on verification_key_witness.
    pub bootstrap_witness: Option<NonEmptyVec<BootstrapWitness>>,
    pub plutus_v1_script: Option<NonEmptyUniqueVec<PlutusScript<1>>>,
    pub plutus_data: Option<PlutusDataSet>,
    pub redeemer: Option<Redeemers>,
    pub plutus_v2_script: Option<NonEmptyUniqueVec<PlutusScript<2>>>,
    pub plutus_v3_script: Option<NonEmptyUniqueVec<PlutusScript<3>>>,
}

impl cbor::Encode<ProtocolVersion> for WitnessSet {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        version: &mut ProtocolVersion,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        let len = u64::from(self.verification_key_witness.is_some())
            + u64::from(self.native_script.is_some())
            + u64::from(self.bootstrap_witness.is_some())
            + u64::from(self.plutus_v1_script.is_some())
            + u64::from(self.plutus_data.is_some())
            + u64::from(self.redeemer.is_some())
            + u64::from(self.plutus_v2_script.is_some())
            + u64::from(self.plutus_v3_script.is_some());
        e.map(len)?;
        encode_optional(e, version, 0, &self.verification_key_witness)?;
        encode_optional(e, version, 1, &self.native_script)?;
        encode_optional(e, version, 2, &self.bootstrap_witness)?;
        encode_optional(e, version, 3, &self.plutus_v1_script)?;
        encode_optional(e, version, 4, &self.plutus_data)?;
        encode_optional(e, version, 5, &self.redeemer)?;
        encode_optional(e, version, 6, &self.plutus_v2_script)?;
        encode_optional(e, version, 7, &self.plutus_v3_script)?;
        Ok(())
    }
}

impl<'b> cbor::Decode<'b, ProtocolVersion> for WitnessSet {
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_map_unique_keys(
            d,
            WitnessSet::default(),
            |d| d.u64(),
            |d, st, k| {
                match k {
                    0 => st.verification_key_witness = Some(d.decode_versioned(version)?),
                    1 => st.native_script = Some(d.decode_versioned(version)?),
                    2 => st.bootstrap_witness = Some(d.decode_versioned(version)?),
                    3 => st.plutus_v1_script = Some(d.decode_versioned(version)?),
                    4 => st.plutus_data = Some(d.decode_versioned(version)?),
                    5 => st.redeemer = Some(d.decode_versioned(version)?),
                    6 => st.plutus_v2_script = Some(d.decode_versioned(version)?),
                    7 => st.plutus_v3_script = Some(d.decode_versioned(version)?),
                    _ => {
                        let position = d.position();
                        return Err(cbor::decode::Error::message(format!("unrecognised field key: {k}")).at(position));
                    }
                };

                Ok(())
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::WitnessSet;
    use crate::{BytesExt, ToVersionedCbor, cbor};

    const KEY: &str = "0000000000000000000000000000000000000000000000000000000000000000";
    const SIGNATURE: &str = "00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";

    #[test_case("81", ""; "bare definite array")]
    #[test_case("9f", "ff"; "indefinite-length array")]
    #[test_case("d9010281", ""; "tagged set")]
    fn verification_key_witnesses_re_encode_compactly(prefix: &str, suffix: &str) {
        let input = hex::decode(format!("a100{prefix}825820{KEY}5840{SIGNATURE}{suffix}")).unwrap();
        let expected = hex::decode(format!("a10081825820{KEY}5840{SIGNATURE}")).unwrap();

        for version in [crate::PROTOCOL_VERSION_11, crate::protocol_version::PROTOCOL_VERSION_12] {
            let witnesses: WitnessSet = input.decode_versioned_no_leftovers(&version).unwrap();
            let encoded = witnesses.encode_versioned(&version);
            assert_eq!(encoded, expected);
            let re_decoded: WitnessSet = encoded.decode_versioned_no_leftovers(&version).unwrap();
            assert_eq!(re_decoded.encode_versioned(&version), encoded, "encoding is not a fixed point");
        }
    }

    #[test_case("a0")]
    #[test_case("a3038141010681410207814103")]
    fn encoding_preserves_the_map_length_and_script_keys(input: &str) {
        let bytes = hex::decode(input).unwrap();
        let witnesses: WitnessSet = bytes.decode_versioned_default_no_leftovers().unwrap();
        assert_eq!(witnesses.encode_versioned_default(), bytes);
    }

    /// The ledger reads this map with `decodeSparseKeyed`, which fails on a key it does not know
    /// and on a key it has already seen; neither is something to skip or overwrite.
    #[test_case("a0"                              => matches Ok(_)  ; "empty witness set")]
    #[test_case("a10481182a"                      => matches Ok(_)  ; "one known key")]
    #[test_case("a2038141000481182a"              => matches Ok(_)  ; "two distinct known keys")]
    #[test_case("a20481182a0481182a"              => matches Err(_) ; "the same key twice")]
    #[test_case("a1186380"                        => matches Err(_) ; "an unknown key")]
    #[test_case("a20481182a186380"                => matches Err(_) ; "a known key and an unknown one")]
    fn decode_rejects_unknown_and_duplicate_keys(input: &str) -> Result<WitnessSet, cbor::decode::Error> {
        hex::decode(input).unwrap().decode_versioned_default_no_leftovers()
    }

    /// The ledger reads the scripts of one language into a map keyed by script hash, and fails on a repeated script.
    #[test_case("a1038241004101"         => matches Ok(_)  ; "two distinct V1 scripts")]
    #[test_case("a1038241004100"         => matches Err(_) ; "a repeated V1 script")]
    #[test_case("a1068241004100"         => matches Err(_) ; "a repeated V2 script")]
    #[test_case("a1078241004100"         => matches Err(_) ; "a repeated V3 script")]
    #[test_case("a107d901028241004100"   => matches Err(_) ; "a repeated V3 script in a tagged set")]
    fn decode_rejects_repeated_plutus_scripts(input: &str) -> Result<WitnessSet, cbor::decode::Error> {
        hex::decode(input).unwrap().decode_versioned_default_no_leftovers()
    }
}
