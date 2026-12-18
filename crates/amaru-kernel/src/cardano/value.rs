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

use std::{
    borrow::Cow,
    collections::{BTreeMap, btree_map::Entry},
    fmt::{self, Display, Formatter},
    ops::{AddAssign, SubAssign},
};

use dashu_int::IBig;

use crate::{
    AssetName, Assets, Hash, Lovelace, Multiasset, NonZeroInt, PositiveCoin, ProtocolVersion, cbor,
    cbor::DecoderExt,
    size::{CREDENTIAL, SCRIPT},
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Value {
    Coin(Lovelace),
    Multiasset(Lovelace, Multiasset<PositiveCoin>),
}

impl Value {
    /// Partially decode a Value to only extract the lovelace amount, skipping the rest.
    #[expect(clippy::wildcard_enum_match_arm)]
    pub fn decode_lovelace<C>(d: &mut cbor::Decoder<'_>, ctx: &mut C) -> Result<Lovelace, cbor::decode::Error> {
        use cbor::data::Type::*;

        match d.datatype()? {
            U8 | U16 | U32 | U64 => Ok(d.decode_with(ctx)?),
            Array | ArrayIndef => cbor::heterogeneous_array(d, |d, _| {
                let lovelace = d.decode_with(ctx)?;
                d.skip()?;
                Ok(lovelace)
            }),
            _ => Err(cbor::decode::Error::message("unknown cbor data type for Value")),
        }
    }
}

/// This data type requires an [EncodingContext](crate::cbor::HasEncodingContext):
/// - To encode data given a protocol version: to check the ledger's maximum value size.
/// - To encode data stored in the database: as the coin and assets in a UTxO entry.
impl<C: cbor::HasEncodingContext> cbor::encode::Encode<C> for Value {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        match self {
            Value::Multiasset(coin, assets) if !assets.is_empty() => {
                e.array(2)?;
                e.encode_with(coin, ctx)?;
                e.encode_with(assets, ctx)?;
            }
            Value::Coin(coin) | Value::Multiasset(coin, _) => {
                e.encode_with(coin, ctx)?;
            }
        };

        Ok(())
    }
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as the coin and assets in a transaction output.
/// - To decode data stored in the database: as the value of a UTxO entry, including older empty asset bundles.
impl<'b, C: cbor::HasDecodingContext> cbor::decode::Decode<'b, C> for Value {
    #[expect(clippy::wildcard_enum_match_arm)]
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        match d.datatype()? {
            cbor::data::Type::U8 | cbor::data::Type::U16 | cbor::data::Type::U32 | cbor::data::Type::U64 => {
                Ok(Value::Coin(d.decode_with(ctx)?))
            }
            cbor::data::Type::Array | cbor::data::Type::ArrayIndef => {
                cbor::heterogeneous_array_v12(d, ctx, 2, |d, ctx| {
                    let coin = d.decode_with(ctx)?;
                    let multiasset: Multiasset<PositiveCoin> = d.decode_with(ctx)?;
                    // In the Haskell code this normalization of a bare coin only occurs in the
                    // encoder, but arguably it makes more sense to model a multiasset value with
                    // assets only when they are not empty. Storage also accepts older empty bundles.
                    Ok(if multiasset.is_empty() { Value::Coin(coin) } else { Value::Multiasset(coin, multiasset) })
                })
            }
            _ => Err(cbor::decode::Error::message("unknown cbor data type for Value enum")),
        }
    }
}

/// An identifier for a currency in a [`Value`].
///
///
/// This identifier is specifically used to enforce canonical ordering in a PlutusData representation of [`Value`].
/// Lovelace is encoded as the empty bytestring and, always sorts ahead of native assets.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CurrencySymbol {
    Lovelace,
    Native(Hash<CREDENTIAL>),
}

/// The assets minted and burned by a transaction.
///
/// A map from minting-policy [`struct@Hash`] to that policy's assets, each carrying a signed
/// quantity: positive mints, negative burns. Unlike [`Value`], amounts are signed and
/// there is no ada entry; only native assets can be minted or burned.
#[derive(Debug, Default)]
pub struct PlutusMint<'a>(pub BTreeMap<Hash<CREDENTIAL>, BTreeMap<Cow<'a, AssetName>, i64>>);

/// Signed multi-asset bundle used in the transaction body.
///
/// It is its own type, rather than a plain [`Multiasset`], because a mint may not be empty while a
/// bundle carried by a [`Value`] may.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Mint(Multiasset<NonZeroInt>);

impl Mint {
    /// Iterate the policies and their assets, in policy order.
    pub fn iter(&self) -> impl Iterator<Item = (&Hash<{ SCRIPT }>, &Assets<NonZeroInt>)> {
        self.0.iter()
    }

    /// The policies of the bundle, in the order a redeemer indexes them by.
    pub fn policies(&self) -> impl Iterator<Item = &Hash<{ SCRIPT }>> {
        self.0.keys()
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl cbor::Encode<cbor::Storage> for Mint {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        self.0.encode(e, storage)
    }
}

#[cfg(test)]
pub(super) fn any_mint() -> impl proptest::strategy::Strategy<Value = Mint> {
    use proptest::{
        collection::{btree_map, vec},
        prelude::*,
    };

    let name = vec(any::<u8>(), 0..=32).prop_map(|bytes| AssetName::try_from(bytes.as_slice()).unwrap());
    let quantity = any::<i64>().prop_filter_map("nonzero quantity", |n| NonZeroInt::try_from(n).ok());
    let assets = btree_map(name, quantity, 1..5).prop_map(|assets| Assets::try_from(assets).unwrap());
    btree_map(any::<Hash<SCRIPT>>(), assets, 1..5).prop_map(|policies| Mint(policies.into()))
}

impl<'d> cbor::Decode<'d, ProtocolVersion> for Mint {
    fn decode(d: &mut cbor::Decoder<'d>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        let position = d.position();
        let policies: Multiasset<NonZeroInt> = d.decode_versioned(version)?;

        if policies.is_empty() {
            return Err(cbor::decode::Error::message("a mint must carry at least one policy").at(position));
        }

        Ok(Self(policies))
    }
}

impl<'a> From<&'a Mint> for PlutusMint<'a> {
    fn from(value: &'a Mint) -> Self {
        let mints = value
            .iter()
            .map(|(policy, multiasset)| {
                (
                    *policy,
                    multiasset
                        .iter()
                        .map(|(asset_name, amount)| (Cow::Borrowed(asset_name), (*amount).into()))
                        .collect(),
                )
            })
            .collect();

        Self(mints)
    }
}

/// A signed representation of a value, including a multiasset and lovelace.
///
/// Unlike [`Value`], entries here may be negative; allowing it to be used in value comparisons.
/// Multiasset entires cannot be zero.
#[derive(Default, Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct Balance {
    coin: IBig,
    multiasset: BTreeMap<(Hash<{ SCRIPT }>, AssetName), IBig>,
}

impl Display for Balance {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "({}, [{}])",
            self.coin,
            self.multiasset
                .iter()
                .map(|((policy, asset_name), value)| format!(
                    "{}: {}",
                    hex::encode([policy.as_ref(), asset_name.as_ref()].concat()),
                    value
                ))
                .collect::<Vec<String>>()
                .join(", ")
        )
    }
}

impl Balance {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn coin(&self) -> &IBig {
        &self.coin
    }

    pub fn has_assets(&self) -> bool {
        !self.multiasset.is_empty()
    }
    pub fn is_zero(&self) -> bool {
        self.coin == IBig::ZERO && !self.has_assets()
    }

    fn add_coin(&mut self, amount: u64) {
        self.coin += IBig::from(amount);
    }

    fn sub_coin(&mut self, amount: u64) {
        self.coin -= IBig::from(amount);
    }

    /// Apply a signed `delta` to the multi-asset entry at `key`. A delta of zero is a no-op; an
    /// entry that nets to zero is removed.
    fn apply_delta(&mut self, key: (Hash<{ SCRIPT }>, AssetName), delta: &IBig) {
        if delta == &IBig::ZERO {
            return;
        }
        match self.multiasset.entry(key) {
            Entry::Vacant(v) => {
                v.insert(delta.clone());
            }
            Entry::Occupied(mut o) => {
                let new = o.get() + delta;
                if new == IBig::ZERO {
                    o.remove();
                } else {
                    *o.get_mut() = new;
                }
            }
        }
    }
}

/// Accumulate another `Balance`. Multi-asset entries that net to zero are removed from the map.
impl AddAssign<&Balance> for Balance {
    fn add_assign(&mut self, other: &Balance) {
        self.coin += &other.coin;
        for (key, qty) in &other.multiasset {
            self.apply_delta(*key, qty);
        }
    }
}

/// Subtract another `Balance`. Multi-asset entries that net to zero are removed from the map.
impl SubAssign<&Balance> for Balance {
    fn sub_assign(&mut self, other: &Balance) {
        self.coin -= &other.coin;
        for (key, qty) in &other.multiasset {
            self.apply_delta(*key, &-qty);
        }
    }
}

/// Accumulate a `Value` into the balance. Multi-asset entries that net to zero are removed from the map.
impl AddAssign<&Value> for Balance {
    fn add_assign(&mut self, value: &Value) {
        let (coin, multiasset) = split_value(value);
        self.add_coin(coin);
        if let Some(ma) = multiasset {
            for (policy, assets) in ma.iter() {
                for (name, qty) in assets.iter() {
                    let quantity = IBig::from(u64::from(qty));
                    self.apply_delta((*policy, *name), &quantity);
                }
            }
        }
    }
}

/// Subtract a `Value` from the balance. Multi-asset entries that net to zero are removed from the map.
impl SubAssign<&Value> for Balance {
    fn sub_assign(&mut self, value: &Value) {
        let (coin, multiasset) = split_value(value);
        self.sub_coin(coin);
        if let Some(ma) = multiasset {
            for (policy, assets) in ma.iter() {
                for (name, qty) in assets.iter() {
                    let quantity = -IBig::from(u64::from(qty));
                    self.apply_delta((*policy, *name), &quantity);
                }
            }
        }
    }
}

/// Apply a signed `Mint`: each `(policy, asset, signed_qty)` entry is added to the balance with
/// its sign preserved. Positive mints require outputs, negative mints require inputs.
impl AddAssign<&Mint> for Balance {
    fn add_assign(&mut self, mint: &Mint) {
        for (policy, assets) in mint.iter() {
            for (name, qty) in assets.iter() {
                let quantity = IBig::from(i64::from(qty));
                self.apply_delta((*policy, *name), &quantity);
            }
        }
    }
}

impl From<&Value> for Balance {
    fn from(value: &Value) -> Self {
        let mut balance = Balance::default();
        balance += value;
        balance
    }
}

fn split_value(value: &Value) -> (u64, Option<&Multiasset<PositiveCoin>>) {
    match value {
        Value::Coin(c) => (*c, None),
        Value::Multiasset(c, ma) => (*c, Some(ma)),
    }
}

#[cfg(test)]
mod tests {

    use test_case::test_case;

    use super::*;
    use crate::{BytesExt, PROTOCOL_VERSION_11, ToStoredCbor, ToVersionedCbor, protocol_version::PROTOCOL_VERSION_12};

    #[test]
    fn empty_multiasset_encodes_as_coin_for_protocol_and_storage() {
        let value = Value::Multiasset(1, Multiasset::new());
        for version in [PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            assert_eq!(value.encode_versioned(&version), [0x01]);
        }
        assert_eq!(value.encode_stored_default(), [0x01]);
    }

    /// A value with no assets is the same value as a bare coin, and the ledger re-encodes it as one.
    #[test_case(&[0x82, 0x01, 0xa0]             ; "definite empty multiasset")]
    #[test_case(&[0x82, 0x01, 0xbf, 0xff]       ; "indefinite empty multiasset")]
    fn empty_multiasset_collapses_to_coin(bytes: &[u8]) {
        let value: Value = bytes.decode_versioned_no_leftovers(&PROTOCOL_VERSION_11).unwrap();
        assert_eq!(value, Value::Coin(1));

        assert_eq!(value.encode_versioned(&PROTOCOL_VERSION_11), vec![0x01]);

        // Storage is lenient with decoding empty multi-assets
        assert_eq!(bytes.decode_stored_default_no_leftovers::<Value>().unwrap(), Value::Coin(1));

        // V12 forbids receiving empty multiassets
        assert!(bytes.decode_versioned_no_leftovers::<Value>(&PROTOCOL_VERSION_12).is_err());
    }
}
