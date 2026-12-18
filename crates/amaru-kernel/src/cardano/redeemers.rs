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

use std::{borrow::Cow, collections::BTreeMap, ops::Deref};

use crate::{
    BorrowedScript, Bytes, BytesExt, ExUnits, PlutusData, ProtocolVersion, Redeemer, RedeemerKey, RedeemerValue,
    ScriptPurpose, cbor,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redeemers {
    original_bytes: Bytes,
    inner: RedeemersInner,
}

impl serde::Serialize for Redeemers {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        crate::utils::serde::bytes::serialize(self.original_bytes(), serializer)
    }
}

impl<'de> serde::Deserialize<'de> for Redeemers {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let bytes = crate::utils::serde::bytes::deserialize(deserializer)?;
        bytes.decode_stored_no_leftovers(&cbor::Storage).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RedeemersInner {
    Array(Vec<Redeemer>),
    Map(BTreeMap<RedeemerKey, RedeemerValue>),
}

impl cbor::Encode<ProtocolVersion> for Redeemers {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut ProtocolVersion,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.writer_mut().write_all(self.original_bytes()).map_err(cbor::encode::Error::write)
    }
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as the redeemers in a transaction's witness set.
/// - To decode data stored in a Serde trace: as the original list or map in a saved witness set.
impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for Redeemers {
    #[expect(clippy::wildcard_enum_match_arm)]
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        let (inner, bytes) = cbor::tee(d, |d| match d.datatype()? {
            minicbor::data::Type::Array | minicbor::data::Type::ArrayIndef => {
                // The list encoding was dropped from protocol version 12 onwards; only the map
                // encoding survives, and the ledger refuses the list form outright rather than
                // translating it.
                if ctx.requires_redeemer_map() {
                    return Err(minicbor::decode::Error::message(
                        "list encoding of redeemers is not supported from protocol version 12",
                    ));
                }
                let redeemers: Vec<Redeemer> = d.decode_with(ctx)?;
                if redeemers.is_empty() {
                    return Err(minicbor::decode::Error::message("expected redeemers array to be non-empty"));
                }
                Ok(RedeemersInner::Array(redeemers))
            }
            minicbor::data::Type::Map | minicbor::data::Type::MapIndef => {
                if cbor::is_map_len64(d) {
                    return Err(minicbor::decode::Error::message(
                        "redeemers map length must not be written on 8 bytes",
                    ));
                }
                let redeemers = decode_redeemers_map(d, ctx)?;
                if redeemers.is_empty() {
                    return Err(minicbor::decode::Error::message("expected redeemers map to be non-empty"));
                }
                Ok(RedeemersInner::Map(redeemers))
            }
            _ => Err(minicbor::decode::Error::message("invalid type for redeemers struct")),
        })?;

        Ok(Self { original_bytes: Bytes::from(bytes.to_vec()), inner })
    }
}

fn decode_redeemers_map<C: cbor::HasDecodingContext>(
    d: &mut cbor::Decoder<'_>,
    ctx: &mut C,
) -> Result<BTreeMap<RedeemerKey, RedeemerValue>, cbor::decode::Error> {
    if !ctx.requires_redeemer_map() {
        return d.decode_with(ctx);
    }
    let mut redeemers = BTreeMap::new();
    let position = d.position();
    for entry in d.map_iter_with::<C, RedeemerKey, RedeemerValue>(ctx)? {
        let (key, value) = entry?;
        if redeemers.insert(key, value).is_some() {
            return Err(cbor::decode::Error::message("found a repeated key in the redeemers map").at(position));
        }
    }
    Ok(redeemers)
}

impl Redeemers {
    pub fn original_bytes(&self) -> &[u8] {
        &self.original_bytes
    }

    /// Stream the deduplicated redeemers without forcing the caller to materialize the full
    /// [`BTreeMap`]. Dedup semantics match Haskell's `Map.fromList`: last value wins.
    pub fn iter_unique(&self) -> Box<dyn Iterator<Item = (Cow<'_, RedeemerKey>, &ExUnits, &PlutusData)> + '_> {
        // Flatten all redeemers kind into a map; This mimicks the Haskell's implementation and
        // automatically perform de-duplication of redeemers.
        //
        // Indeed, it's possible that a list could have a (tag, index) tuple present more than once, with different data.
        // The haskell node removes duplicates, keeping the last value present.
        //
        // See also <https://github.com/IntersectMBO/cardano-ledger/blob/607a7fdad352eb72041bb79f37bc1cf389432b1d/eras/alonzo/impl/src/Cardano/Ledger/Alonzo/TxWits.hs#L626>:
        //
        // - The Map.fromList behavior is documented here: <https://hackage.haskell.org/package/containers-0.6.6/docs/Data-Map-Strict.html#v:fromList>
        //
        // In this case, we don't care about the data provided in the redeemer (we're returning just the keys), so it doesn't matter.
        // But this will come up during Phase 2 validation, so keep in mind that BTreeSet always keeps the first occurance based on the `PartialEq` result:
        //
        // <https://doc.rust-lang.org/std/collections/btree_set/struct.BTreeSet.html#method.insert>
        match &self.inner {
            RedeemersInner::Array(array) => Box::new(
                array
                    .iter()
                    .map(|redeemer| {
                        (
                            Cow::Owned(RedeemerKey { tag: redeemer.tag, index: redeemer.index }),
                            (&redeemer.ex_units, redeemer.data.data()),
                        )
                    })
                    .collect::<BTreeMap<_, _>>()
                    .into_iter()
                    .map(|(k, (ex, data))| (k, ex, data)),
            ),

            RedeemersInner::Map(map) => Box::new(
                map.iter().map(|(key, redeemer)| (Cow::Borrowed(key), &redeemer.ex_units, redeemer.data.data())),
            ),
        }
    }
}

/// A redeemer resolved against the transaction and UTxO set.
///
/// An on-chain redeemer carries only a pointer ([`RedeemerKey`]: tag + index)
/// alongside its `data` and `ex_units`. Resolving that pointer yields the concrete
/// [`ScriptPurpose`] it acts on and the [`BorrowedScript`] it dispatches to, both captured
/// in a `RedeemerEntry`. Each entry is therefore the unit of a single Plutus script execution.
#[derive(Debug)]
pub struct RedeemerEntry<'a> {
    pub purpose: ScriptPurpose<'a>,
    pub data: &'a PlutusData,
    pub ex_units: ExUnits,
    pub script: BorrowedScript<'a>,
}

/// A transaction's redeemers, each resolved and indexed by its pointer.
///
/// Maps every [`RedeemerKey`] (tag + index) to its [`RedeemerEntry`].
/// Unlike [`Redeemers`], which may arrive as either a list or a map,
/// this is always a deduplicated map: duplicate keys collapse last-wins, matching the ledger's `Map.fromList` semantics.
#[derive(Debug)]
pub struct PlutusRedeemers<'a>(BTreeMap<RedeemerKey, RedeemerEntry<'a>>);

impl<'a> PlutusRedeemers<'a> {
    pub fn new(inner: BTreeMap<RedeemerKey, RedeemerEntry<'a>>) -> Self {
        Self(inner)
    }
}

impl<'a> Deref for PlutusRedeemers<'a> {
    type Target = BTreeMap<RedeemerKey, RedeemerEntry<'a>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl PlutusRedeemers<'_> {
    pub fn iter_from<'a>(
        redeemers: &'a Redeemers,
    ) -> Box<dyn Iterator<Item = (RedeemerKey, &'a PlutusData, ExUnits)> + 'a> {
        match &redeemers.inner {
            RedeemersInner::Array(array) => {
                Box::new(array.iter().map(|r| (RedeemerKey { tag: r.tag, index: r.index }, r.data.data(), r.ex_units)))
            }
            RedeemersInner::Map(map) => {
                Box::new(map.iter().map(|(key, value)| (*key, value.data.data(), value.ex_units)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;
    use crate::{
        Bytes, BytesExt, MemoizedPlutusData, PROTOCOL_VERSION_10, PlutusData, Redeemer, RedeemerTag,
        protocol_version::PROTOCOL_VERSION_12,
    };

    /// Empty redeemers must be rejected in both forms, from protocol version 9 onwards:
    /// both in the map branch and in the list branch.
    #[test_case(&[0xa0]              ; "empty definite map")]
    #[test_case(&[0xbf, 0xff]        ; "empty indefinite map")]
    #[test_case(&[0x80]              ; "empty definite list")]
    #[test_case(&[0x9f, 0xff]        ; "empty indefinite list")]
    fn rejects_empty_redeemers(bytes: &[u8]) {
        let version = PROTOCOL_VERSION_10;
        assert!(bytes.decode_versioned_no_leftovers::<Redeemers>(&version).is_err());
    }

    /// The same key twice in a map, with different data: `{[0, 0] => [0, [0, 0]], [0, 0] => [1, [0, 0]]}`.
    const MAP_WITH_A_REPEATED_KEY: &[u8] =
        &[0xa2, 0x82, 0x00, 0x00, 0x82, 0x00, 0x82, 0x00, 0x00, 0x82, 0x00, 0x00, 0x82, 0x01, 0x82, 0x00, 0x00];

    /// Before protocol version 12 the last value of a repeated key wins. From then on a repeated key is refused.
    #[test_case(PROTOCOL_VERSION_10 => matches Ok(_)  ; "a repeated key before v12")]
    #[test_case(PROTOCOL_VERSION_12 => matches Err(_) ; "a repeated key from v12")]
    fn repeated_keys_are_refused_from_version_12(
        version: crate::ProtocolVersion,
    ) -> Result<Redeemers, cbor::decode::Error> {
        MAP_WITH_A_REPEATED_KEY.decode_versioned_no_leftovers(&version)
    }

    /// One redeemer `[tag, index, data, ex_units]`, in the list form.
    const LIST_WITH_ONE_REDEEMER: &[u8] = &[0x81, 0x84, 0x00, 0x00, 0x00, 0x82, 0x00, 0x00];

    /// The same redeemer, in the map form `{[tag, index] => [data, ex_units]}`.
    const MAP_WITH_ONE_REDEEMER: &[u8] = &[0xa1, 0x82, 0x00, 0x00, 0x82, 0x00, 0x82, 0x00, 0x00];

    #[test_case(PROTOCOL_VERSION_10, LIST_WITH_ONE_REDEEMER ; "legacy list")]
    #[test_case(PROTOCOL_VERSION_12, MAP_WITH_ONE_REDEEMER ; "map")]
    #[test_case(PROTOCOL_VERSION_12, &[0xa1, 0x82, 0, 0, 0x9f, 0, 0x82, 0, 0, 0xff] ; "indefinite map value")]
    fn serde_preserves_original_bytes(version: ProtocolVersion, bytes: &[u8]) {
        let redeemers: Redeemers = bytes.decode_versioned_no_leftovers(&version).unwrap();
        crate::utils::serde::bytes::assert_json_hex_and_cbor_bstr(&redeemers, bytes);
    }

    /// The ledger drops the list encoding of redeemers at protocol version 12 and refuses it
    /// outright rather than translating it to the map form.
    #[test_case(PROTOCOL_VERSION_10, LIST_WITH_ONE_REDEEMER => matches Ok(_)  ; "list form before v12")]
    #[test_case(PROTOCOL_VERSION_12, LIST_WITH_ONE_REDEEMER => matches Err(_) ; "list form from v12")]
    #[test_case(PROTOCOL_VERSION_10, MAP_WITH_ONE_REDEEMER  => matches Ok(_)  ; "map form before v12")]
    #[test_case(PROTOCOL_VERSION_12, MAP_WITH_ONE_REDEEMER  => matches Ok(_)  ; "map form from v12")]
    fn rejects_the_list_encoding_from_version_12(
        version: ProtocolVersion,
        bytes: &[u8],
    ) -> Result<Redeemers, cbor::decode::Error> {
        bytes.decode_versioned_no_leftovers(&version)
    }

    /// The ledger picks the map encoding of redeemers only when cborg reports `TypeMapLen` or
    /// `TypeMapLenIndef`. A map length written on 8 bytes is `TypeMapLen64`, so it is read as a list
    /// and rejected, while 1, 2 and 4-byte length heads are accepted.
    #[test_case(&[0xb8, 0x01] => true                           ; "1-byte length")]
    #[test_case(&[0xb9, 0x00, 0x01] => true                     ; "2-byte length")]
    #[test_case(&[0xba, 0x00, 0x00, 0x00, 0x01] => true         ; "4-byte length")]
    #[test_case(&[0xbb, 0, 0, 0, 0, 0, 0, 0, 0x01] => false     ; "8-byte length")]
    fn decode_map_length_heads(map_head: &[u8]) -> bool {
        let bytes = [map_head, &MAP_WITH_ONE_REDEEMER[1..]].concat();
        let version = PROTOCOL_VERSION_10;
        bytes.decode_versioned_no_leftovers::<Redeemers>(&version).is_ok()
    }

    #[test]
    fn iter_from_into_btreemap_keeps_last_for_duplicate_redeemers() {
        // Pins the property the bug fix is for: when two redeemers share (tag, index) but
        // carry different data/ex_units, the last occurrence wins, matching Haskell's
        // Map.fromList. The property holds because RedeemerKey is primitive: BTreeMap::insert
        // on Ord-equal keys replaces the value, and the value carries everything that varies.
        let make_redeemer = |mem: u64, steps: u64, payload: u8| Redeemer {
            tag: RedeemerTag::Spend,
            index: 0,
            data: MemoizedPlutusData::new(PlutusData::bytes(vec![payload])),
            ex_units: ExUnits { mem, steps },
        };

        let r1 = make_redeemer(100, 200, 0xAA);
        let r2 = make_redeemer(999, 888, 0xBB);

        let redeemers =
            Redeemers { original_bytes: Bytes::default(), inner: RedeemersInner::Array(vec![r1, r2.clone()]) };

        let map: BTreeMap<RedeemerKey, (&PlutusData, ExUnits)> =
            PlutusRedeemers::iter_from(&redeemers).map(|(k, data, ex_units)| (k, (data, ex_units))).collect();

        assert_eq!(map.len(), 1, "duplicate (tag, index) should collapse to one entry");

        let (key, (data, ex_units)) = map.iter().next().unwrap();
        assert_eq!(key.tag, RedeemerTag::Spend);
        assert_eq!(key.index, 0);
        assert_eq!(*ex_units, r2.ex_units, "last redeemer's ex_units must win");
        assert_eq!(*data, r2.data.data(), "last redeemer's data must win");
    }
}
