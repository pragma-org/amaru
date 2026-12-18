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
    Hash, Hasher, KeyValuePairs, Metadatum, NativeScript, NonEmptyBytes, PlutusScript, ProtocolVersion, cbor,
    cbor::DecoderExt,
};

/// Transaction metadata, keyed by label.
pub type Metadata = KeyValuePairs<u64, Metadatum>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AuxiliaryData {
    hash: Hash<{ AuxiliaryData::HASH_SIZE }>,

    /// The original bytes are part of the transaction-body commitment and must survive a
    /// round-trip even when the decoded value admits a different CBOR encoding.
    original_bytes: NonEmptyBytes,

    body: AuxiliaryDataBody,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct AuxiliaryDataBody {
    metadata: Option<Metadata>,
    native_scripts: Vec<NativeScript>,
    plutus_v1_scripts: Vec<PlutusScript<1>>,
    plutus_v2_scripts: Vec<PlutusScript<2>>,
    plutus_v3_scripts: Vec<PlutusScript<3>>,
}

impl AuxiliaryData {
    /// Hash digest size, in bytes.
    pub const HASH_SIZE: usize = 32;

    /// Obtain the blake2b-256 hash digest of the serialised AuxiliaryData.
    pub fn hash(&self) -> Hash<{ Self::HASH_SIZE }> {
        self.hash
    }

    #[allow(clippy::len_without_is_empty)]
    /// Size of the bytes that will be emitted when the auxiliary data is serialized.
    pub fn len(&self) -> u64 {
        self.original_bytes.len().get() as u64
    }

    /// Obtain the transaction metadata key-value pairs, when the value carries any.
    pub fn metadata(&self) -> Option<&Metadata> {
        self.body.metadata.as_ref()
    }

    /// Obtain the native scripts embedded in the auxiliary data.
    pub fn native_scripts(&self) -> &[NativeScript] {
        &self.body.native_scripts
    }

    /// Obtain the Plutus V1 scripts embedded in the auxiliary data.
    pub fn plutus_v1_scripts(&self) -> &[PlutusScript<1>] {
        &self.body.plutus_v1_scripts
    }

    /// Obtain the Plutus V2 scripts embedded in the auxiliary data.
    pub fn plutus_v2_scripts(&self) -> &[PlutusScript<2>] {
        &self.body.plutus_v2_scripts
    }

    /// Obtain the Plutus V3 scripts embedded in the auxiliary data.
    pub fn plutus_v3_scripts(&self) -> &[PlutusScript<3>] {
        &self.body.plutus_v3_scripts
    }
}

/// The Conway form of auxiliary data carrying neither metadata nor scripts: `#6.259({})`.
#[cfg(any(test, feature = "test-utils"))]
const EMPTY_AUXILIARY_DATA: &[u8] = &[0xd9, 0x01, 0x03, 0xa0];

#[cfg(any(test, feature = "test-utils"))]
impl Default for AuxiliaryData {
    fn default() -> Self {
        Self {
            hash: Hasher::<256>::hash(EMPTY_AUXILIARY_DATA),
            #[expect(clippy::expect_used)]
            original_bytes: NonEmptyBytes::from_slice(EMPTY_AUXILIARY_DATA).expect("a tagged CBOR map is non-empty"),
            body: AuxiliaryDataBody::default(),
        }
    }
}

// ```cddl
// auxiliary_data = metadata / auxiliary_data_array / auxiliary_data_map
//
// metadata = {* metadatum_label => metadatum}
//
// metadatum_label = uint .size 8
//
// auxiliary_data_array =
//   [ transaction_metadata : metadata
//   , auxiliary_scripts : auxiliary_scripts
//   ]
//
// auxiliary_scripts = [* native_script]
//
// auxiliary_data_map =
//   #6.259(
//     { ? 0 : metadata
//     , ? 1 : [* native_script]
//     , ? 2 : [* plutus_v1_script]
//     , ? 3 : [* plutus_v2_script]
//     , ? 4 : [* plutus_v3_script]
//     }
//
//   )
// ```
impl<'b> cbor::Decode<'b, ProtocolVersion> for AuxiliaryData {
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        let (body, bytes) = cbor::tee(d, |d| d.decode_versioned(version))?;
        let original_bytes = NonEmptyBytes::from_slice(bytes).map_err(cbor::decode::Error::message)?;
        Ok(Self { hash: Hasher::<256>::hash(bytes), original_bytes, body })
    }
}

/// Auxiliary data preserves the original CBOR encoding because its bytes are committed by the
/// transaction body hash.
impl<C> cbor::Encode<C> for AuxiliaryData {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.writer_mut().write_all(&self.original_bytes).map_err(cbor::encode::Error::write)
    }
}

impl<'b> cbor::Decode<'b, ProtocolVersion> for AuxiliaryDataBody {
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        use cbor::data::Type::*;

        #[allow(clippy::wildcard_enum_match_arm)]
        match d.datatype()? {
            Map | MapIndef => Ok(Self { metadata: Some(d.decode_versioned(version)?), ..Self::default() }),
            Array | ArrayIndef => cbor::heterogeneous_array(d, |d, assert_len| {
                assert_len(2)?;
                Ok(Self {
                    metadata: Some(d.decode_versioned(version)?),
                    native_scripts: d.decode_versioned(version)?,
                    ..Self::default()
                })
            }),
            Tag => Self::decode_conway(d, version),
            any => Err(cbor::decode::Error::message(format!("unexpected type {any} when decoding auxiliary data"))),
        }
    }
}

impl AuxiliaryDataBody {
    fn decode_conway(d: &mut cbor::Decoder<'_>, version: &ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        if d.tag()? != cbor::TAG_MAP_259 {
            return Err(cbor::decode::Error::tag_mismatch(cbor::TAG_MAP_259));
        }

        cbor::heterogeneous_map_unique_keys(
            d,
            Self::default(),
            |d| d.u64(),
            |d, entries, k| {
                match k {
                    0 => entries.metadata = Some(d.decode_versioned(version)?),
                    1 => entries.native_scripts = d.decode_versioned(version)?,
                    2 => entries.plutus_v1_scripts = d.decode_versioned(version)?,
                    3 => entries.plutus_v2_scripts = d.decode_versioned(version)?,
                    4 => entries.plutus_v3_scripts = d.decode_versioned(version)?,
                    _ => {
                        return Err(cbor::decode::Error::message(format!(
                            "unexpected field key {k} in auxiliary data"
                        ))
                        .at(d.position()));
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

    use super::AuxiliaryData;
    use crate::{BytesExt, Hasher, ToCbor};

    // metadata = {721: 42}
    const METADATA: &str = "a11902d1182a";

    #[test_case("a11902d1182a" ; "shelley bare metadata map")]
    #[test_case("a0" ; "shelley empty metadata map")]
    #[test_case("bfff" ; "shelley indefinite empty metadata map")]
    #[test_case("82a11902d1182a80" ; "allegra without scripts")]
    #[test_case("82a080" ; "allegra with neither metadata nor scripts")]
    #[test_case("d90103a100a11902d1182a" ; "conway")]
    #[test_case("d90103a500a11902d1182a0180028003800480" ; "conway keeps entries that are present but empty")]
    #[test_case("d90103a3028003800480" ; "conway omits the keys the writer left out")]
    #[test_case(
        "82a11902d1182a818200581c00000000000000000000000000000000000000000000000000000000" ;
        "allegra with a native script"
    )]
    fn re_encodes_in_the_form_it_was_decoded_from(input: &str) {
        let bytes = hex::decode(input).unwrap();
        let aux: AuxiliaryData = bytes.decode_versioned_default_no_leftovers().unwrap();

        assert_eq!(hex::encode(aux.encode()), input, "the era's own form must survive a round-trip");
    }

    #[test]
    fn hash_and_size_come_from_the_original_bytes() {
        let original = hex::decode(METADATA).unwrap();
        let aux: AuxiliaryData = original.decode_versioned_default_no_leftovers().unwrap();

        assert_eq!(aux.hash(), Hasher::<256>::hash(&original));
        assert_eq!(aux.len(), original.len() as u64);
    }

    #[test]
    fn decodes_auxiliary_data_fields() {
        let shelley: AuxiliaryData = hex::decode(METADATA).unwrap().decode_versioned_default_no_leftovers().unwrap();
        assert_eq!(shelley.metadata().map(|m| m.len()), Some(1));

        let allegra: AuxiliaryData =
            hex::decode("82a11902d1182a818200581c00000000000000000000000000000000000000000000000000000000")
                .unwrap()
                .decode_versioned_default_no_leftovers()
                .unwrap();
        assert_eq!(allegra.native_scripts().len(), 1);

        let conway: AuxiliaryData =
            hex::decode("d90103a3028141010381410204814103").unwrap().decode_versioned_default_no_leftovers().unwrap();
        assert_eq!(conway.plutus_v1_scripts()[0].0.as_slice(), &[1]);
        assert_eq!(conway.plutus_v2_scripts()[0].0.as_slice(), &[2]);
        assert_eq!(conway.plutus_v3_scripts()[0].0.as_slice(), &[3]);
    }
}
