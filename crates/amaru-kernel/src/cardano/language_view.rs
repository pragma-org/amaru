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

use std::cmp::Ordering;

use crate::{CostModels, PlutusVersion, cbor};

/// A language-dependent view of protocol parameters used when computing the script integrity hash
/// (`script_data_hash` field on the transaction body).
///
/// Each Plutus language version used by a transaction contributes one `LanguageView`, which pairs
/// the language with its cost model parameters from the protocol parameters. These views are
/// CBOR-encoded and included in the script integrity hash.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct LanguageView {
    pub language: PlutusVersion,
    /// `None` when the protocol parameters carry no cost model for this language.
    /// Encoded as CBOR null (`0xf6`) — matches Haskell's `maybe encodeNull encodeCostModel`.
    pub cost_model: Option<Vec<i64>>,
}

/// Ordering follows the canonical CBOR "shortLex" rule on the encoded language tag:
/// shorter tags sort first, ties broken lexicographically. Concretely:
/// PlutusV2 (tag `0x01`, 1 byte) < PlutusV3 (tag `0x02`, 1 byte) < PlutusV1 (tag `0x41 0x00`, 2 bytes)
///
/// Reference: <https://github.com/IntersectMBO/cardano-ledger/blob/ca9b8c285e4493f2d25354914f8aae5483595507/eras/alonzo/impl/src/Cardano/Ledger/Alonzo/PParams.hs#L587-L597>
impl Ord for LanguageView {
    fn cmp(&self, other: &Self) -> Ordering {
        let tag_a = self.encoded_tag();
        let tag_b = other.encoded_tag();
        tag_a.len().cmp(&tag_b.len()).then_with(|| tag_a.cmp(tag_b))
    }
}

impl PartialOrd for LanguageView {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl LanguageView {
    // TODO: hidden cloning of cost models
    //
    // This function should likely return a reference instead of cloning the cost models.
    // It is not satisfactory to also let the caller clone the whole `CostModels`, because
    // it may lead to cloning way more than necessary.
    pub fn from_cost_models(language: PlutusVersion, cost_models: &CostModels) -> Self {
        let cost_model = match language {
            PlutusVersion::V1 => cost_models.plutus_v1.clone(),
            PlutusVersion::V2 => cost_models.plutus_v2.clone(),
            PlutusVersion::V3 => cost_models.plutus_v3.clone(),
        };
        Self { language, cost_model }
    }

    /// The encoding has important version-specific quirks preserved for backward compatibility:
    ///
    /// **Plutus V1 (language id 0):**
    /// - The cost model parameters are encoded as an **indefinite-length** CBOR list, then wrapped
    ///   in a CBOR bytestring. This was a bug in the original implementation that is now part of the
    ///   specification.
    /// - The language id tag is **double-encoded**: first as a CBOR uint (0x00), then that encoding
    ///   is wrapped in a CBOR bytestring, producing `0x41 0x00`.
    ///
    /// **Plutus V2 (language id 1) and Plutus V3 (language id 2):**
    /// - The cost model parameters are encoded as a **definite-length** CBOR list.
    /// - The language id tag is encoded normally as a single CBOR uint.
    ///
    /// The language views map must be encoded canonically per RFC 7049 section 3.9:
    /// - Definite-length encoding for maps, strings, and bytestrings
    /// - Minimal integer encoding
    /// - Keys sorted by length first (shorter before longer), then lexicographically
    ///
    /// This means Plutus V2 (tag `0x01`, 1 byte) sorts before Plutus V1 (tag `0x41 0x00`, 2 bytes).
    ///
    /// Reference: <https://github.com/IntersectMBO/cardano-ledger/blob/master/eras/conway/impl/cddl/data/conway.cddl#L509>
    fn encoded_tag(&self) -> &'static [u8] {
        match self.language {
            PlutusVersion::V1 => &[0x41, 0x00],
            PlutusVersion::V2 => &[0x01],
            PlutusVersion::V3 => &[0x02],
        }
    }
}

/// Encodes a single key-value pair for the language views map.
///
/// The key is the language tag and the value is the cost model parameters list. See the
/// [`LanguageView`] documentation for the version-specific encoding rules.
///
/// Corresponds to the Haskell's `getLanguageView` + `encodeCostModel`:
/// <https://github.com/IntersectMBO/cardano-ledger/blob/0cfbf861cfb456660a7b73281c6fb714a53d40f9/eras/alonzo/impl/src/Cardano/Ledger/Alonzo/PParams.hs>
impl<C> cbor::Encode<C> for LanguageView {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.writer_mut().write_all(self.encoded_tag()).map_err(cbor::encode::Error::write)?;

        match (&self.language, self.cost_model.as_ref()) {
            // PlutusV1: the cost model params are encoded as an indefinite-length list,
            // then the result is wrapped in a CBOR bytestring.
            #[expect(clippy::expect_used)]
            (PlutusVersion::V1, Some(params)) => {
                let mut inner = Vec::new();
                {
                    let mut sub = cbor::Encoder::new(&mut inner);
                    sub.begin_array().expect("infallible: writing to Vec");
                    for &param in params {
                        sub.i64(param).expect("infallible: writing to Vec");
                    }
                    sub.end().expect("infallible: writing to Vec");
                }
                e.bytes(&inner)?;
            }
            // PlutusV1 with no cost model: bytestring containing CBOR null, matching Haskell's
            // `serialize' version (serialize' version encodeNull)` double-bagging.
            (PlutusVersion::V1, None) => {
                e.bytes(&[0xf6])?;
            }
            (PlutusVersion::V2 | PlutusVersion::V3, Some(params)) => {
                e.array(params.len() as u64)?;
                for &param in params {
                    e.i64(param)?;
                }
            }
            (PlutusVersion::V2 | PlutusVersion::V3, None) => {
                e.null()?;
            }
        };

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;
    use crate::{PlutusVersion::*, ToCbor};

    #[test_case(V1, &[0x41, 0x00, 0x41, 0xf6] ; "v1 null params")]
    #[test_case(V2, &[0x01, 0xf6] ; "v2 null params")]
    #[test_case(V3, &[0x02, 0xf6] ; "v3 null params")]
    fn language_view_encodes_null_when_cost_model_missing(language: PlutusVersion, expected: &[u8]) {
        let view = LanguageView { language, cost_model: None };
        assert_eq!(view.encode(), expected);
    }
}
